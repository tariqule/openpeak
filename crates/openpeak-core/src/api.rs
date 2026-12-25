//! The one entry point for every client. The CLI and the desktop app can do exactly what is listed in `call`.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rusqlite::{Connection, InterruptHandle};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    agents,
    error::{Code, Result, err},
    handoff, infer, ingest, memory,
    model::{self, Runtime},
    organize,
    redact::redact,
    resource,
    search::{self, Filter},
    vault::{Vault, audit, private_dir, verify_audit},
};

#[derive(Default)]
struct Job {
    running: bool,
    done: usize,
    total: usize,
    result: Value,
}

/// Work of the local models. It runs beside imports and searches and gives way to them.
#[derive(Default)]
struct Study {
    running: bool,
    task: &'static str,
    done: usize,
    total: usize,
    found: usize,
    /// Why it stopped or waits, in words for the user.
    note: Option<String>,
}

struct Open {
    vault: Vault,
    /// Searches use their own connection so that a newer one can stop an older one.
    reader: Arc<Mutex<Connection>>,
    interrupt: Arc<InterruptHandle>,
    cancel: Arc<AtomicBool>,
    job: Arc<Mutex<Job>>,
    study: Arc<Mutex<Study>>,
    stop_study: Arc<AtomicBool>,
}

pub struct Engine {
    home: PathBuf,
    open: Mutex<Option<Open>>,
    monitor: resource::Monitor,
    models: Arc<Runtime>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn args<T: DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).or_else(|_| err(Code::InvalidInput, "Missing or invalid parameters"))
}

#[derive(Deserialize)]
struct Id {
    id: i64,
}

impl Engine {
    pub fn new(home: PathBuf) -> Result<Self> {
        private_dir(&home)?;
        Ok(Engine {
            models: Runtime::new(&home),
            home,
            open: Mutex::default(),
            monitor: resource::Monitor::new()?,
        })
    }

    pub fn busy(&self) -> bool {
        lock(&self.open)
            .as_ref()
            .is_some_and(|o| lock(&o.job).running || lock(&o.study).running)
            || lock(&self.models.downloading).is_some()
    }

    /// Stops running work and drops the key and every database handle.
    pub fn lock(&self) {
        let open = lock(&self.open).take();
        if let Some(o) = open {
            o.cancel.store(true, Ordering::Relaxed);
            o.stop_study.store(true, Ordering::Relaxed);
            o.interrupt.interrupt();
        }
        // Their memory may hold parts of conversations.
        self.models.stop();
    }

    fn unlock(&self, vault: Vault) -> Result<Value> {
        self.lock();
        let reader = vault.connect()?;
        reader.pragma_update(None, "query_only", true)?;
        let info = json!(vault.info);
        audit(&vault.db, "user", "workspace.unlock", &vault.info.id)?;
        *lock(&self.open) = Some(Open {
            interrupt: Arc::new(reader.get_interrupt_handle()),
            reader: Arc::new(Mutex::new(reader)),
            vault,
            cancel: Arc::default(),
            job: Arc::default(),
            study: Arc::default(),
            stop_study: Arc::default(),
        });
        Ok(info)
    }

    fn with<T>(&self, f: impl FnOnce(&mut Open) -> Result<T>) -> Result<T> {
        match lock(&self.open).as_mut() {
            Some(o) => f(o),
            None => err(Code::Locked, "Unlock a workspace first"),
        }
    }

    fn search(&self, mut f: Filter) -> Result<Value> {
        if f.offset == 0 && !f.query.trim().is_empty() {
            // Any failure here just means keyword results only.
            let (model, limit) =
                self.with(|o| Ok((infer::config(&o.vault.db)?, infer::preferences(&o.vault.db)?.memory_limit)))?;
            // Starting the model can take seconds. It goes on starting while this search answers with words only.
            if let Some(m) = model {
                let (tx, rx) = std::sync::mpsc::channel();
                let (models, query) = (self.models.clone(), f.query.clone());
                std::thread::spawn(move || tx.send(infer::embed_query(&models, &m, limit, &query)));
                f.vector = rx.recv_timeout(Duration::from_secs(1)).ok().and_then(Result::ok);
            }
        }
        let semantic = f.vector.is_some();
        let (reader, interrupt) = self.with(|o| Ok((o.reader.clone(), o.interrupt.clone())))?;
        // Typing starts a new search before the last one ends; the old one is no longer wanted.
        interrupt.interrupt();
        let mut db = lock(&reader);
        db.progress_handler(10_000, Some(timeout(Duration::from_secs(10))))?;
        let mut page = json!(search::search(&db, &f)?);
        page["semantic"] = json!(semantic);
        Ok(page)
    }

    fn start_scan(&self) -> Result<Value> {
        self.with(|o| {
            let mut job = lock(&o.job);
            if job.running {
                return err(Code::Conflict, "An import is already running");
            }
            *job = Job {
                running: true,
                ..Default::default()
            };
            drop(job);
            o.cancel = Arc::default();
            let mut db = o.vault.connect()?;
            let (cancel, job) = (o.cancel.clone(), o.job.clone());
            let (models, study, stop) = (self.models.clone(), o.study.clone(), o.stop_study.clone());
            std::thread::spawn(move || {
                let result = scan_all(&mut db, &cancel, &job);
                let wanted = infer::preferences(&db).is_ok_and(|p| p.background)
                    && matches!(infer::config(&db), Ok(Some(_)))
                    && !cancel.load(Ordering::Relaxed)
                    && !stop.load(Ordering::Relaxed)
                    && begin(&study);
                {
                    let mut j = lock(&job);
                    j.running = false;
                    j.result = result.unwrap_or_else(|e| json!({"error": e}));
                }
                if wanted {
                    study_all(&mut db, &models, &study, &stop, None, true);
                }
            });
            Ok(json!({"started": true}))
        })
    }

    /// Lets the local models read what they have not read yet, now and without the pauses of background work.
    fn start_study(&self, project: Option<i64>) -> Result<Value> {
        self.with(|o| {
            if infer::config(&o.vault.db)?.is_none() {
                return err(Code::UnsupportedCapability, "Choose a local model in Settings first");
            }
            let mut db = o.vault.connect()?;
            if !begin(&o.study) {
                return err(Code::Conflict, "The local model is already working");
            }
            o.stop_study = Arc::default();
            let (models, study, stop) = (self.models.clone(), o.study.clone(), o.stop_study.clone());
            std::thread::spawn(move || study_all(&mut db, &models, &study, &stop, project, false));
            Ok(json!({"started": true}))
        })
    }

    fn stop_study(&self) -> Result<Value> {
        self.with(|o| {
            o.stop_study.store(true, Ordering::Relaxed);
            Ok(())
        })?;
        // Ends the answer that is being written, too.
        self.models.stop();
        Ok(Value::Null)
    }

    fn intelligence(&self) -> Result<Value> {
        let memory = self.monitor.memory();
        let models: Vec<Value> = model::MODELS
            .iter()
            .map(|m| {
                let mut v = json!(m);
                v["installed"] = json!(self.models.installed(m));
                v["to_download"] = json!(self.models.to_download(m));
                v["recommended"] = json!(model::recommended(m.job, memory).is_some_and(|r| r.id == m.id));
                v
            })
            .collect();
        let downloading = *lock(&self.models.downloading);
        let (config, preferences, study, waiting) = self.with(|o| {
            let s = lock(&o.study);
            let study =
                json!({"running": s.running, "task": s.task, "done": s.done, "total": s.total, "found": s.found, "note": s.note});
            let config = infer::config(&o.vault.db)?;
            let chat = config.as_ref().is_some_and(|c| c.chat_model.is_some());
            let waiting = if chat { agents::pending(&o.vault.db, None)?.len() } else { 0 };
            Ok((config, infer::preferences(&o.vault.db)?, study, waiting))
        })?;
        Ok(json!({
            "supported": model::ENGINE.is_some(),
            "models": models,
            "config": config,
            "preferences": preferences,
            "study": study,
            "waiting": waiting,
            "loaded": self.models.loaded(),
            "download": downloading.map(|id| json!({"id": id, "bytes": self.models.progress.load(Ordering::Relaxed)})),
            "memory_total": memory,
        }))
    }

    /// Downloads one model the user picked, and uses it if nothing is chosen for its task yet.
    fn install(&self, id: &str) -> Result<Value> {
        let m = model::find(id)?;
        let local_only = self.with(|o| Ok(infer::preferences(&o.vault.db)?.local_only))?;
        if local_only && self.models.to_download(m) > 0 {
            return err(
                Code::PermissionRequired,
                "Local-only mode is on, so nothing can be downloaded. Turn it off first",
            );
        }
        self.with(|o| audit(&o.vault.db, "user", "model.install", m.id))?;
        self.models.install(m)?;
        self.with(|o| {
            let old = infer::config(&o.vault.db)?.filter(|c| c.url == infer::BUILT_IN);
            let mut c = old.unwrap_or(infer::Config {
                url: infer::BUILT_IN.into(),
                embed_model: None,
                chat_model: None,
            });
            let slot = match m.job {
                model::Job::Embed => &mut c.embed_model,
                model::Job::Chat => &mut c.chat_model,
            };
            slot.get_or_insert(m.id.into());
            infer::set(&o.vault.db, Some(&c))
        })?;
        Ok(Value::Null)
    }

    pub fn call(&self, method: &str, p: Value) -> Result<Value> {
        match method {
            "status" => {
                let open = lock(&self.open);
                Ok(json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "workspace": open.as_ref().map(|o| &o.vault.info),
                    "workspaces": Vault::list(&self.home)?,
                }))
            }
            "workspace.create" => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                    passphrase: Option<String>,
                }
                let p: P = args(p)?;
                self.unlock(Vault::create(&self.home, &p.name, p.passphrase.as_deref())?)
            }
            "workspace.unlock" => {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                    passphrase: Option<String>,
                }
                let p: P = args(p)?;
                self.unlock(Vault::open(&self.home, &p.id, p.passphrase.as_deref())?)
            }
            "workspace.lock" => {
                self.lock();
                Ok(Value::Null)
            }
            "workspace.backup" => {
                #[derive(Deserialize)]
                struct P {
                    path: PathBuf,
                    passphrase: String,
                }
                let p: P = args(p)?;
                self.with(|o| o.vault.backup(&p.path, &p.passphrase))?;
                Ok(Value::Null)
            }
            "workspace.restore" => {
                #[derive(Deserialize)]
                struct P {
                    path: PathBuf,
                    passphrase: String,
                }
                let p: P = args(p)?;
                self.unlock(Vault::restore(&self.home, &p.path, &p.passphrase)?)
            }
            "agent.detect" => {
                let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
                Ok(json!(ingest::detect(&home, &std::env::var("PATH").unwrap_or_default())))
            }
            "source.preview" | "source.enable" => {
                #[derive(Deserialize)]
                struct P {
                    provider: ingest::Provider,
                    path: PathBuf,
                }
                let P { provider, path } = args(p)?;
                if method == "source.preview" {
                    return Ok(json!(ingest::preview(provider, &path)?));
                }
                self.with(|o| Ok(json!({"id": ingest::enable(&o.vault.db, provider, &path)?})))
            }
            "source.list" => self.with(|o| sources(&o.vault.db)),
            "source.revoke" => {
                #[derive(Deserialize)]
                struct P {
                    id: i64,
                    #[serde(default)]
                    purge: bool,
                }
                let p: P = args(p)?;
                self.with(|o| ingest::revoke(&mut o.vault.db, p.id, p.purge))?;
                Ok(Value::Null)
            }
            "scan.start" => self.start_scan(),
            "scan.status" => self.with(|o| {
                let j = lock(&o.job);
                Ok(json!({"running": j.running, "done": j.done, "total": j.total, "result": j.result}))
            }),
            "scan.cancel" => self.with(|o| {
                o.cancel.store(true, Ordering::Relaxed);
                Ok(Value::Null)
            }),
            "search" => self.search(args(p)?),
            "conversation.get" => {
                #[derive(Deserialize)]
                struct P {
                    id: i64,
                    #[serde(default)]
                    after: i64,
                }
                let p: P = args(p)?;
                self.with(|o| conversation(&o.vault.db, p.id, p.after))
            }
            "conversation.set" => {
                #[derive(Deserialize)]
                struct P {
                    id: i64,
                    field: String,
                    value: Value,
                }
                let p: P = args(p)?;
                self.with(|o| organize::set(&mut o.vault.db, p.id, &p.field, &p.value))?;
                Ok(Value::Null)
            }
            "conversation.purge" => {
                let p: Id = args(p)?;
                self.with(|o| organize::purge(&mut o.vault.db, p.id))?;
                Ok(Value::Null)
            }
            "conversation.resume" => {
                let p: Id = args(p)?;
                self.with(|o| Ok(json!(handoff::resume(&o.vault.db, p.id)?)))
            }
            "conversation.handoff" => {
                let p: Id = args(p)?;
                self.with(|o| Ok(json!(handoff::handoff(&o.vault.db, p.id)?)))
            }
            "conversation.export" => {
                let p: Id = args(p)?;
                self.with(|o| export(&o.vault.db, p.id))
            }
            "undo" => self.with(|o| Ok(json!({"undone": organize::undo(&mut o.vault.db)?}))),
            "project.list" => self.with(|o| projects(&o.vault.db)),
            "project.create" => {
                #[derive(Deserialize)]
                struct P {
                    name: String,
                }
                let p: P = args(p)?;
                self.with(|o| Ok(json!({"id": organize::create_project(&o.vault.db, &p.name)?})))
            }
            "project.rename" => {
                #[derive(Deserialize)]
                struct P {
                    id: i64,
                    name: String,
                }
                let p: P = args(p)?;
                self.with(|o| organize::rename_project(&mut o.vault.db, p.id, &p.name))?;
                Ok(Value::Null)
            }
            "project.merge" => {
                #[derive(Deserialize)]
                struct P {
                    from: i64,
                    into: i64,
                }
                let p: P = args(p)?;
                self.with(|o| organize::merge_projects(&mut o.vault.db, p.from, p.into))?;
                Ok(Value::Null)
            }
            "conversation.similar" => {
                let p: Id = args(p)?;
                self.with(|o| Ok(json!(search::similar(&o.vault.db, p.id)?)))
            }
            "conversation.unfinished" => self.with(|o| {
                let sql = "SELECT json_object('id', c.id, 'title', coalesce(c.user_title, c.suggested_title, c.title, 'Untitled'), 'unfinished', c.unfinished,
                     'provider', c.provider, 'project', p.name, 'last_at', c.last_at)
                   FROM conversation c LEFT JOIN project p ON p.id=c.project_id
                   WHERE c.unfinished IS NOT NULL AND c.deleted_at IS NULL AND c.archived=0 ORDER BY c.last_at DESC LIMIT 5";
                Ok(Value::from(rows(&o.vault.db, sql, [])?))
            }),
            "insights" => {
                #[derive(Deserialize)]
                struct P {
                    project: i64,
                }
                let p: P = args(p)?;
                self.with(|o| Ok(json!(agents::insights(&o.vault.db, p.project)?)))
            }
            "memory.list" => {
                #[derive(Deserialize)]
                struct P {
                    project: Option<i64>,
                    status: Option<String>,
                }
                let p: P = args(p)?;
                self.with(|o| Ok(json!(memory::list(&o.vault.db, p.project, p.status.as_deref())?)))
            }
            "memory.extract" => {
                let p: Id = args(p)?;
                self.with(|o| Ok(json!({"added": memory::extract(&mut o.vault.db, p.id)?})))
            }
            "memory.add" => {
                #[derive(Deserialize)]
                struct P {
                    project: Option<i64>,
                    kind: String,
                    statement: String,
                }
                let p: P = args(p)?;
                self.with(|o| Ok(json!({"id": memory::add(&o.vault.db, p.project, &p.kind, &p.statement)?})))
            }
            "memory.review" => {
                #[derive(Deserialize)]
                struct P {
                    id: i64,
                    status: String,
                    statement: Option<String>,
                }
                let p: P = args(p)?;
                self.with(|o| memory::review(&o.vault.db, p.id, &p.status, p.statement.as_deref()))?;
                Ok(Value::Null)
            }
            "memory.forget" => {
                let p: Id = args(p)?;
                self.with(|o| memory::forget(&o.vault.db, p.id))?;
                Ok(Value::Null)
            }
            "inference.get" => self.with(|o| {
                let c = infer::config(&o.vault.db)?;
                let notes = c.as_ref().and_then(|c| c.chat_model.as_deref()).is_some_and(infer::notes);
                let mut v = json!(c);
                if c.is_some() {
                    v["suggests_notes"] = json!(notes);
                }
                Ok(v)
            }),
            "inference.models" => {
                #[derive(Deserialize)]
                struct P {
                    url: String,
                }
                Ok(json!(infer::models(&args::<P>(p)?.url)?))
            }
            "inference.set" => {
                let c: Option<infer::Config> = args(p["config"].clone())?;
                self.with(|o| infer::set(&o.vault.db, c.as_ref()))?;
                Ok(Value::Null)
            }
            "intelligence.get" => self.intelligence(),
            "intelligence.set" => {
                let p: infer::Preferences = args(p)?;
                self.with(|o| infer::set_preferences(&o.vault.db, &p))?;
                Ok(Value::Null)
            }
            "intelligence.start" => {
                #[derive(Deserialize)]
                struct P {
                    project: Option<i64>,
                }
                self.start_study(args::<P>(p)?.project)
            }
            "intelligence.stop" => self.stop_study(),
            "intelligence.clear" => {
                self.stop_study()?;
                self.with(|o| agents::clear(&mut o.vault.db))?;
                Ok(Value::Null)
            }
            "model.install" | "model.remove" => {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                }
                let p: P = args(p)?;
                if method == "model.install" {
                    return self.install(&p.id);
                }
                self.models.remove(model::find(&p.id)?)?;
                self.with(|o| {
                    let Some(mut c) = infer::config(&o.vault.db)?.filter(|c| c.url == infer::BUILT_IN) else {
                        return Ok(());
                    };
                    for slot in [&mut c.embed_model, &mut c.chat_model] {
                        slot.take_if(|m| *m == p.id);
                    }
                    let any = c.embed_model.is_some() || c.chat_model.is_some();
                    infer::set(&o.vault.db, any.then_some(&c))
                })?;
                Ok(Value::Null)
            }
            "model.cancel" => {
                self.models.cancel.store(true, Ordering::Relaxed);
                Ok(Value::Null)
            }
            "conversation.summarize" => {
                let p: Id = args(p)?;
                // The model can take a while, so the workspace is not held while it runs.
                let (c, text) = self.with(|o| infer::summary_input(&o.vault.db, p.id))?;
                let limit = self.with(|o| Ok(infer::preferences(&o.vault.db)?.memory_limit))?;
                let target = infer::Target::new(&self.models, &c, c.chat_model.as_deref().unwrap_or(""), limit)?;
                let summary = infer::summarize(&target, &text)?;
                self.with(|o| infer::save_summary(&o.vault.db, p.id, &summary))?;
                Ok(json!({"summary": summary, "model": c.chat_model}))
            }
            "usage" => self.with(|o| usage(&o.vault.db)),
            "resource.snapshot" => Ok(json!(self.monitor.snapshot())),
            "audit.verify" => self.with(|o| Ok(json!({"first_altered": verify_audit(&o.vault.db)?}))),
            _ => err(Code::UnsupportedCapability, "Unknown method"),
        }
    }
}

fn timeout(limit: Duration) -> impl FnMut() -> bool {
    let start = std::time::Instant::now();
    move || start.elapsed() > limit
}

fn scan_all(db: &mut Connection, cancel: &AtomicBool, job: &Mutex<Job>) -> Result<Value> {
    let ids: Vec<i64> = db
        .prepare("SELECT id FROM source WHERE state <> 'revoked' ORDER BY id")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = vec![];
    for id in ids {
        let r = ingest::scan(db, id, cancel, |done, total| {
            let mut j = lock(job);
            (j.done, j.total) = (done, total);
        });
        out.push(match r {
            Ok(r) => json!({"source": id, "report": r}),
            Err(e) => json!({"source": id, "error": e}),
        });
    }
    if !cancel.load(Ordering::Relaxed) {
        organize::organize(db)?;
    }
    Ok(Value::from(out))
}

fn begin(study: &Mutex<Study>) -> bool {
    let mut s = lock(study);
    if s.running {
        return false;
    }
    *s = Study {
        running: true,
        ..Default::default()
    };
    true
}

/// One worker does everything in turn, so a queue can never pile up: what is left to do is read from the database.
fn study_all(
    db: &mut Connection,
    models: &Arc<Runtime>,
    study: &Mutex<Study>,
    stop: &AtomicBool,
    project: Option<i64>,
    background: bool,
) {
    let r = study_steps(db, models, study, stop, project, background);
    let mut s = lock(study);
    s.running = false;
    if let Err(e) = r
        && !stop.load(Ordering::Relaxed)
    {
        s.note = Some(e.message);
    }
}

fn study_steps(
    db: &mut Connection,
    models: &Arc<Runtime>,
    study: &Mutex<Study>,
    stop: &AtomicBool,
    project: Option<i64>,
    background: bool,
) -> Result<()> {
    let Some(c) = infer::config(db)? else { return Ok(()) };
    let p = infer::preferences(db)?;
    let may_go = || {
        if matches!(resource::pressure(), Some("warning" | "critical")) {
            return err(
                Code::Conflict,
                "Paused because the computer is short of memory. It continues after the next import",
            );
        }
        if background && !p.on_battery && resource::on_battery() {
            return err(Code::Conflict, "Paused while on battery. It continues after the next import");
        }
        Ok(())
    };
    // In the background, rest as long as the last step took, so that the computer stays cool and quick.
    let rest = |since: std::time::Instant| {
        let until = since + since.elapsed() * 2;
        while background && std::time::Instant::now() < until && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    if let Some(id) = &c.embed_model {
        lock(study).task = "Learning what messages mean";
        may_go()?;
        let t = infer::Target::new(models, &c, id, p.memory_limit)?;
        let mut since = std::time::Instant::now();
        let mut halt = None;
        infer::index(db, &t, stop, |done, total| {
            {
                let mut s = lock(study);
                (s.done, s.total) = (done, total);
            }
            rest(since);
            halt = may_go().err();
            since = std::time::Instant::now();
            halt.is_none()
        })?;
        if let Some(e) = halt {
            return Err(e);
        }
    }
    let Some(id) = &c.chat_model else { return Ok(()) };
    let todo = agents::pending(db, project)?;
    {
        let mut s = lock(study);
        (s.task, s.done, s.total) = ("Reading conversations", 0, todo.len());
    }
    let mut failed = 0;
    for conversation in todo {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        may_go()?;
        let since = std::time::Instant::now();
        // Asked for each time: this also restarts a model that crashed.
        let t = infer::Target::new(models, &c, id, p.memory_limit)?;
        match agents::study(db, &t, conversation, stop) {
            Ok(n) => {
                failed = 0;
                lock(study).found += n;
            }
            // One conversation the model cannot handle must not stop the others. It is tried again next time.
            Err(e) if stop.load(Ordering::Relaxed) || failed == 2 => return Err(e),
            Err(_) => failed += 1,
        }
        lock(study).done += 1;
        rest(since);
    }
    Ok(())
}

/// Runs a query whose rows are already JSON objects. Nested lists need json((SELECT …)):
/// without it SQLite returns them as text.
fn rows(db: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<Value>> {
    let mut q = db.prepare_cached(sql)?;
    let texts = q
        .query_map(p, |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    texts.iter().map(|t| Ok(serde_json::from_str(t)?)).collect()
}

fn sources(db: &Connection) -> Result<Value> {
    Ok(Value::from(rows(
        db,
        "SELECT json_object('id', s.id, 'provider', s.provider, 'root', s.root, 'state', s.state, 'last_scan', s.last_scan,
           'files', (SELECT count(*) FROM source_file f WHERE f.source_id=s.id),
           'missing', (SELECT count(*) FROM source_file f WHERE f.source_id=s.id AND f.missing),
           'conversations', (SELECT count(*) FROM conversation c WHERE c.source_id=s.id AND c.deleted_at IS NULL),
           'quarantined', (SELECT count(*) FROM quarantine q JOIN source_file f ON f.id=q.file_id WHERE f.source_id=s.id))
         FROM source s ORDER BY s.id",
        [],
    )?))
}

fn projects(db: &Connection) -> Result<Value> {
    Ok(Value::from(rows(
        db,
        "SELECT json_object('id', p.id, 'name', p.name, 'path', coalesce(r.root, p.auto_key), 'remote', r.remote, 'is_repo', r.id IS NOT NULL,
           'conversations', count(c.id), 'last_at', max(c.last_at),
           'providers', json((SELECT json_group_array(DISTINCT provider) FROM conversation x WHERE x.project_id=p.id AND x.deleted_at IS NULL)))
         FROM project p LEFT JOIN repo r ON r.common_dir=p.auto_key
         LEFT JOIN conversation c ON c.project_id=p.id AND c.deleted_at IS NULL AND c.parent_external_id IS NULL
         WHERE p.merged_into IS NULL GROUP BY p.id HAVING count(c.id) > 0 OR p.auto_key IS NULL ORDER BY max(c.last_at) DESC",
        [],
    )?))
}

fn usage(db: &Connection) -> Result<Value> {
    Ok(Value::from(rows(
        db,
        "SELECT json_object('provider', c.provider, 'day', substr(u.at, 1, 10), 'input', sum(u.input), 'cached', sum(u.cached), 'output', sum(u.output))
         FROM usage u JOIN conversation c ON c.id=u.conversation_id WHERE u.at IS NOT NULL GROUP BY c.provider, substr(u.at, 1, 10)
         ORDER BY substr(u.at, 1, 10) DESC LIMIT 60",
        [],
    )?))
}

const PAGE: i64 = 200;

fn conversation(db: &Connection, id: i64, after: i64) -> Result<Value> {
    let head = rows(
        db,
        "SELECT json_object('id', c.id, 'provider', c.provider, 'external_id', c.external_id, 'title', coalesce(c.user_title, c.suggested_title, c.title, 'Untitled'),
           'original_title', iif(c.user_title IS NULL AND c.suggested_title IS NOT NULL, c.title, NULL), 'unfinished', c.unfinished,
           'cwd', c.start_cwd, 'last_cwd', c.last_cwd, 'branch', c.branch, 'revision', c.revision, 'tool_version', c.tool_version, 'url', c.url,
           'started_at', c.started_at, 'last_at', c.last_at, 'project_id', c.project_id, 'project', p.name, 'category', c.category, 'summary', c.summary,
           'pinned', json(iif(c.pinned, 'true', 'false')), 'archived', json(iif(c.archived, 'true', 'false')),
           'source_path', f.path, 'source_missing', json(iif(f.missing IS 0, 'false', 'true')),
           'tags', json((SELECT json_group_array(name) FROM tag WHERE conversation_id=c.id)),
           'paths', json((SELECT json_group_array(json_object('path', cp.path, 'repo', r.root)) FROM conversation_path cp LEFT JOIN repo r ON r.id=cp.repo_id WHERE cp.conversation_id=c.id)),
           'subagents', json((SELECT json_group_array(json_object('id', s.id, 'title', s.title)) FROM conversation s WHERE s.source_id=c.source_id AND s.parent_external_id=c.external_id)))
         FROM conversation c LEFT JOIN project p ON p.id=c.project_id LEFT JOIN source_file f ON f.id=c.file_id WHERE c.id=? AND c.deleted_at IS NULL",
        [id],
    )?;
    let Some(mut head) = head.into_iter().next() else {
        return err(Code::NotFound, "Unknown conversation");
    };
    let mut events = rows(
        db,
        "SELECT json_object('id', id, 'key', key, 'parent', parent_key, 'role', role, 'kind', kind, 'tool', tool, 'text', text, 'at', at)
         FROM event WHERE conversation_id=? AND id > ? ORDER BY id LIMIT ?",
        (id, after, PAGE + 1),
    )?;
    let more = events.len() as i64 > PAGE;
    events.truncate(PAGE as usize);
    head["next"] = if more {
        events.last().map_or(Value::Null, |e| e["id"].clone())
    } else {
        Value::Null
    };
    head["related"] = Value::from(related(db, id)?);
    head["events"] = Value::from(events);
    Ok(head)
}

/// Conversations that used the same files, across every agent.
fn related(db: &Connection, id: i64) -> Result<Vec<Value>> {
    rows(
        db,
        "SELECT json_object('id', c.id, 'title', coalesce(c.user_title, c.suggested_title, c.title, 'Untitled'), 'provider', c.provider, 'last_at', c.last_at, 'shared', count(*))
         FROM conversation_path a JOIN conversation_path b ON b.path=a.path AND b.conversation_id<>a.conversation_id
         JOIN conversation me ON me.id=a.conversation_id JOIN conversation c ON c.id=b.conversation_id
         WHERE a.conversation_id=? AND a.path IS NOT me.start_cwd AND a.path IS NOT c.start_cwd AND c.deleted_at IS NULL AND c.parent_external_id IS NULL
         GROUP BY c.id ORDER BY count(*) DESC, c.last_at DESC LIMIT 6",
        [id],
    )
}

fn export(db: &Connection, id: i64) -> Result<Value> {
    let c = conversation(db, id, i64::MAX)?;
    let s = |k: &str| c[k].as_str().unwrap_or("not recorded").to_owned();
    let mut md = format!(
        "# {}\n\n- Source: {} {}\n- Folder: {}\n- Branch: {}\n- Started: {}\n- Exported by OpenPeak\n",
        s("title"),
        s("provider"),
        s("external_id"),
        s("cwd"),
        s("branch"),
        s("started_at")
    );
    let mut q = db.prepare(
        "SELECT role, kind, text, at FROM event WHERE conversation_id=? AND kind NOT IN ('meta','thinking') ORDER BY id",
    )?;
    let mut r = q.query([id])?;
    while let Some(e) = r.next()? {
        let (role, kind, text, at): (String, String, String, Option<String>) = (e.get(0)?, e.get(1)?, e.get(2)?, e.get(3)?);
        md += &format!("\n## {role} ({kind}, {})\n\n{text}\n", at.as_deref().unwrap_or("no time"));
    }
    let (markdown, hidden) = redact(&md);
    audit(db, "user", "conversation.export", &format!("conversation {id}"))?;
    Ok(json!({"markdown": markdown, "hidden_secrets": hidden}))
}

/// Where OpenPeak keeps its data. `OPENPEAK_HOME` overrides it.
pub fn default_home() -> Result<PathBuf> {
    if let Some(h) = std::env::var_os("OPENPEAK_HOME").filter(|h| Path::new(h).is_absolute()) {
        return Ok(h.into());
    }
    match std::env::var_os("HOME") {
        Some(h) if cfg!(target_os = "macos") => Ok(Path::new(&h).join("Library/Application Support/OpenPeak")),
        Some(h) => Ok(Path::new(&h).join(".local/share/openpeak")),
        None => err(Code::Internal, "No home folder"),
    }
}
