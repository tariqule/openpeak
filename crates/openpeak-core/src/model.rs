//! Optional local models, run by OpenPeak itself with llama.cpp's server (MIT).
//! Nothing is downloaded or started unless the user chose a model. Each model runs in its own process: a crash
//! cannot reach the vault, and unloading gives all of its memory back.
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    error::{Code, Result, err},
    resource,
    vault::{hex, private_dir, random},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    Embed,
    Chat,
}

/// A file with a fixed address, size and checksum.
#[derive(Debug, Serialize)]
pub struct Download {
    pub file: &'static str,
    #[serde(skip)]
    pub url: &'static str,
    #[serde(skip)]
    pub sha256: &'static str,
    pub bytes: u64,
}

#[derive(Debug, Serialize)]
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    pub job: Job,
    pub license: &'static str,
    #[serde(flatten)]
    pub download: Download,
    /// Memory seen while it worked, on an Apple M5 Pro in December 2026.
    pub memory: u64,
    /// The least computer memory it is recommended for.
    pub needs: u64,
    pub about: &'static str,
    #[serde(skip)]
    pub query_prefix: &'static str,
    #[serde(skip)]
    pub text_prefix: &'static str,
    /// Longer messages are cut here before they are embedded.
    #[serde(skip)]
    pub max_chars: usize,
    /// How many numbers of each embedding to store. These models are trained so that the first ones say the most.
    #[serde(skip)]
    pub numbers: usize,
    /// Whether its notes about projects were good enough in the evaluation to show them to people.
    #[serde(skip)]
    pub notes: bool,
    /// Cosine distances measured on labeled conversations: up to `far` a message can answer a question, and up to
    /// `alike` two conversations are about the same thing.
    #[serde(skip)]
    pub far: f64,
    #[serde(skip)]
    pub alike: f64,
}

const GB: u64 = 1024 * 1024 * 1024;
const MB: u64 = 1024 * 1024;

/// Chosen by measurement; see docs/intelligence-evaluation.md. The larger model of a kind comes first.
pub static MODELS: &[Model] = &[
    Model {
        id: "qwen3.5-4b",
        name: "Qwen3.5 4B",
        job: Job::Chat,
        license: "Apache-2.0",
        download: Download {
            file: "Qwen3.5-4B-Q4_K_M.gguf",
            url: "https://huggingface.co/ggml-org/Qwen3.5-4B-GGUF/resolve/8d43d974efc48399cb58957ad49c8b26bf5a109c/Qwen3.5-4B-Q4_K_M.gguf",
            sha256: "217002fa8008ef4fc6d548353a3aebef055a96e6ff8e0e2c0953ef8254a89c14",
            bytes: 3_032_091_584,
        },
        memory: 3580 * MB,
        needs: 16 * GB,
        about: "Finds project knowledge, titles and summaries. The best of the small models tested.",
        query_prefix: "",
        text_prefix: "",
        max_chars: 1500,
        numbers: 0,
        notes: true,
        far: 0.00,
        alike: 0.00,
    },
    Model {
        id: "qwen3.5-2b",
        name: "Qwen3.5 2B",
        job: Job::Chat,
        license: "Apache-2.0",
        download: Download {
            file: "Qwen3.5-2B-Q4_K_M.gguf",
            url: "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf",
            sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
            bytes: 1_280_835_840,
        },
        memory: 1580 * MB,
        needs: 8 * GB,
        about: "For computers with little memory. Suggests titles and unfinished work, but no project knowledge: most of its notes were wrong in our tests.",
        query_prefix: "",
        text_prefix: "",
        max_chars: 1500,
        numbers: 0,
        notes: false,
        far: 0.00,
        alike: 0.00,
    },
    Model {
        id: "qwen3-embedding-0.6b",
        name: "Qwen3 Embedding 0.6B",
        job: Job::Embed,
        license: "Apache-2.0",
        download: Download {
            file: "Qwen3-Embedding-0.6B-Q8_0.gguf",
            url: "https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF/resolve/370f27d7550e0def9b39c1f16d3fbaa13aa67728/Qwen3-Embedding-0.6B-Q8_0.gguf",
            sha256: "06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439",
            bytes: 639_150_592,
        },
        memory: 990 * MB,
        needs: 16 * GB,
        about: "The best search results in our tests.",
        query_prefix: "Instruct: Given a question, find past conversations that discuss it\nQuery: ",
        text_prefix: "",
        max_chars: 1500,
        numbers: 256,
        notes: false,
        far: 0.65,
        alike: 0.30,
    },
    Model {
        id: "embeddinggemma-2",
        name: "EmbeddingGemma 2",
        job: Job::Embed,
        license: "Apache-2.0",
        download: Download {
            file: "embeddinggemma-2-Q8_0.gguf",
            url: "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/6ea3e3a309d12a4779cfda98b8c19800d2d5da71/embeddinggemma-2-Q8_0.gguf",
            sha256: "2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135",
            bytes: 309_855_456,
        },
        memory: 510 * MB,
        needs: 8 * GB,
        about: "Half the size, and nearly as good.",
        query_prefix: "task: search result | query: ",
        text_prefix: "title: none | text: ",
        max_chars: 1500,
        numbers: 512,
        notes: false,
        far: 0.33,
        alike: 0.14,
    },
    Model {
        id: "minilm-l6-v2",
        name: "MiniLM L6 v2",
        job: Job::Embed,
        license: "Apache-2.0",
        download: Download {
            file: "all-MiniLM-L6-v2-ggml-model-f16.gguf",
            url: "https://huggingface.co/second-state/All-MiniLM-L6-v2-Embedding-GGUF/resolve/544f204f2eaa2d71361ffc74d6df7170285b286a/all-MiniLM-L6-v2-ggml-model-f16.gguf",
            sha256: "797b70c4edf85907fe0a49eb85811256f65fa0f7bf52166b147fd16be2be4662",
            bytes: 45_949_216,
        },
        memory: 145 * MB,
        needs: 4 * GB,
        about: "Search by meaning, small and quick.",
        query_prefix: "",
        text_prefix: "",
        max_chars: 1000,
        numbers: 384,
        notes: false,
        far: 0.70,
        alike: 0.40,
    },
];

/// llama.cpp's own build. Downloaded with the first model, so people who want no models get none of this.
const ENGINE_NAME: &str = "llama-b13710";
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub static ENGINE: Option<Download> = Some(Download {
    file: "llama-b13710-bin-macos-arm64.tar.gz",
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13710/llama-b13710-bin-macos-arm64.tar.gz",
    sha256: "b7230e12bf630c17c6a152aed77c5c9f9e2e154203013c0e54d5c1be7febb55d",
    bytes: 17_924_224,
});
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub static ENGINE: Option<Download> = None;

pub fn find(id: &str) -> Result<&'static Model> {
    MODELS
        .iter()
        .find(|m| m.id == id)
        .map_or_else(|| err(Code::NotFound, "Unknown model"), Ok)
}

/// The best model of each kind for a computer with this much memory.
pub fn recommended(job: Job, memory: u64) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.job == job && m.needs <= memory)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_file(path: &Path, bytes: u64) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == bytes)
}

/// Fetches one file with the system's curl, which handles proxies and certificates as the user set them up.
/// An interrupted download continues where it stopped. The file gets its name only after its checksum matches.
fn fetch(d: &Download, dir: &Path, schemes: &str, cancel: &AtomicBool, progress: &AtomicUsize) -> Result<()> {
    let part = dir.join(format!("{}.part", d.file));
    let have = |p: &Path| fs::metadata(p).map_or(0, |m| m.len());
    if have(&part) > d.bytes {
        fs::remove_file(&part)?;
    }
    if have(&part) < d.bytes {
        let mut curl = Command::new("/usr/bin/curl")
            .args(["-q", "--fail", "--silent", "--location", "--continue-at", "-"])
            .args(["--proto", schemes, "--proto-redir", schemes, "--connect-timeout", "20"])
            .args(["--speed-limit", "1000", "--speed-time", "60"])
            .arg("--max-filesize")
            .arg(d.bytes.to_string())
            .arg("--output")
            .arg(&part)
            .arg(d.url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let done = loop {
            if let Some(status) = curl.try_wait()? {
                break status;
            }
            if cancel.load(Ordering::Relaxed) {
                let _ = curl.kill();
                curl.wait()?;
                return err(Code::Timeout, "Download stopped. It continues from here next time");
            }
            progress.store(have(&part) as usize, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(200));
        };
        if !done.success() {
            return err(
                Code::NotFound,
                "The download did not finish. Check your connection and try again; it continues where it stopped",
            );
        }
    }
    let mut hash = Sha256::new();
    let mut f = fs::File::open(&part)?;
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if hex(&hash.finalize()) != d.sha256 {
        fs::remove_file(&part)?;
        return err(
            Code::IntegrityFailure,
            "The downloaded file is not the expected one, so it was deleted",
        );
    }
    fs::rename(part, dir.join(d.file))?;
    Ok(())
}

/// Whether a model may start now. Models are optional, so everything else on the computer comes first.
pub fn fits(need: u64, available: u64, pressure: Option<&str>, limit: Option<u64>) -> Result<()> {
    if limit.is_some_and(|l| need > l) {
        return err(
            Code::Conflict,
            "This model needs more memory than you allow. Raise the limit or choose a smaller model",
        );
    }
    if matches!(pressure, Some("warning" | "critical")) || available < need + GB {
        return err(
            Code::Conflict,
            "Not enough free memory for the local model right now. Close something or choose a smaller model",
        );
    }
    Ok(())
}

struct Server {
    /// A shell that waits for the model. It stops the model as soon as our end of its input closes, even if we crash.
    child: Child,
    model: &'static str,
    base: String,
    key: String,
    used: Instant,
    busy: Arc<()>,
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

/// Where to send requests. While it exists, the model stays loaded.
pub struct Link {
    pub base: String,
    pub key: Option<String>,
    pub _busy: Option<Arc<()>>,
}

#[derive(Default)]
struct State {
    servers: HashMap<Job, Server>,
    watching: bool,
}

pub struct Runtime {
    home: PathBuf,
    state: Mutex<State>,
    /// Bytes of the current download.
    pub progress: AtomicUsize,
    pub cancel: AtomicBool,
    pub downloading: Mutex<Option<&'static str>>,
    pub idle: Duration,
}

const WAIT_FOR_PARENT: &str = r#"exec 3<&0; "$@" </dev/null & p=$!; { read -r _ <&3; kill $p; } & exec 3<&-; wait $p"#;

/// The model may answer us and use the graphics chip. It cannot open connections or write anywhere else.
#[cfg(target_os = "macos")]
fn sandbox() -> Vec<String> {
    let mut buf = [0u8; 1024];
    // SAFETY: the buffer is as long as stated; confstr writes a NUL-terminated path into it.
    let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_CACHE_DIR, buf.as_mut_ptr().cast(), buf.len()) };
    let cache = std::str::from_utf8(&buf[..n.saturating_sub(1).min(buf.len())]).unwrap_or_default();
    // macOS keeps compiled graphics programs here. Without it every start takes five seconds longer.
    let cache = fs::canonicalize(cache).unwrap_or_else(|_| "/nonexistent".into());
    let rules = format!(
        "(version 1)(allow default)(deny network-outbound)(deny file-write*)(allow file-write* (literal \"/dev/null\") (subpath {:?}))",
        cache
    );
    vec!["/usr/bin/sandbox-exec".into(), "-p".into(), rules]
}
#[cfg(not(target_os = "macos"))]
fn sandbox() -> Vec<String> {
    vec![]
}

impl Runtime {
    pub fn new(home: &Path) -> Arc<Self> {
        Arc::new(Runtime {
            home: home.into(),
            state: Mutex::default(),
            progress: AtomicUsize::new(0),
            cancel: AtomicBool::new(false),
            downloading: Mutex::default(),
            idle: Duration::from_secs(60),
        })
    }

    fn models(&self) -> PathBuf {
        self.home.join("models")
    }

    fn engine(&self) -> PathBuf {
        self.home.join("models").join(ENGINE_NAME).join("llama-server")
    }

    pub fn installed(&self, m: &Model) -> bool {
        is_file(&self.models().join(m.download.file), m.download.bytes)
    }

    pub fn loaded(&self) -> Vec<&'static str> {
        lock(&self.state).servers.values().map(|s| s.model).collect()
    }

    /// Bytes still to download for this model, with the engine if it is missing.
    pub fn to_download(&self, m: &Model) -> u64 {
        let engine = ENGINE.as_ref().filter(|_| !self.engine().is_file()).map_or(0, |e| e.bytes);
        engine + if self.installed(m) { 0 } else { m.download.bytes }
    }

    pub fn install(&self, m: &'static Model) -> Result<()> {
        let Some(engine) = &ENGINE else {
            return err(
                Code::UnsupportedCapability,
                "OpenPeak can run models itself only on Apple silicon Macs. Connect a model server instead",
            );
        };
        {
            let mut now = lock(&self.downloading);
            if now.is_some() {
                return err(Code::Conflict, "Another download is running");
            }
            *now = Some(m.id);
        }
        self.cancel.store(false, Ordering::Relaxed);
        self.progress.store(0, Ordering::Relaxed);
        let run = || {
            let dir = self.models();
            private_dir(&dir)?;
            if !self.engine().is_file() {
                fetch(engine, &dir, "=https", &self.cancel, &self.progress)?;
                let ok = Command::new("/usr/bin/tar")
                    .arg("-xzf")
                    .arg(dir.join(engine.file))
                    .arg("-C")
                    .arg(&dir)
                    .status()?;
                fs::remove_file(dir.join(engine.file))?;
                if !ok.success() || !self.engine().is_file() {
                    return err(Code::Internal, "The model engine could not be unpacked");
                }
            }
            if !self.installed(m) {
                fetch(&m.download, &dir, "=https", &self.cancel, &self.progress)?;
            }
            Ok(())
        };
        let r = run();
        *lock(&self.downloading) = None;
        r
    }

    pub fn remove(&self, m: &'static Model) -> Result<()> {
        lock(&self.state).servers.retain(|_, s| s.model != m.id);
        for f in [m.download.file.to_owned(), format!("{}.part", m.download.file)] {
            let _ = fs::remove_file(self.models().join(f));
        }
        Ok(())
    }

    /// Stops every model at once. A request that is waiting for an answer fails.
    pub fn stop(&self) {
        lock(&self.state).servers.clear();
    }

    /// Starts the model if needed and waits until it can answer. One model of each kind runs at a time, and every
    /// task shares it.
    pub fn link(self: &Arc<Self>, id: &str, limit: Option<u64>) -> Result<Link> {
        let m = find(id)?;
        let mut state = lock(&self.state);
        if let Some(s) = state.servers.get_mut(&m.job)
            && s.model == m.id
            && s.child.try_wait()?.is_none()
        {
            s.used = Instant::now();
            return Ok(Link {
                base: s.base.clone(),
                key: Some(s.key.clone()),
                _busy: Some(s.busy.clone()),
            });
        }
        // Another model of this kind, or one that crashed.
        state.servers.remove(&m.job);
        if !self.installed(m) || !self.engine().is_file() {
            return err(Code::NotFound, "This model is not installed");
        }
        fits(m.memory, resource::available(), resource::pressure(), limit)?;
        let s = self.start(m)?;
        let link = Link {
            base: s.base.clone(),
            key: Some(s.key.clone()),
            _busy: Some(s.busy.clone()),
        };
        state.servers.insert(m.job, s);
        if !std::mem::replace(&mut state.watching, true) {
            let me = Arc::downgrade(self);
            std::thread::spawn(move || unload_idle(&me));
        }
        Ok(link)
    }

    fn start(&self, m: &'static Model) -> Result<Server> {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let key = hex(&random::<32>());
        let mut args = sandbox();
        args.push(self.engine().to_string_lossy().into());
        let model = self.models().join(m.download.file);
        let (port_text, threads) = (port.to_string(), "4");
        let mut c = Command::new("/bin/sh");
        c.args(["-c", WAIT_FOR_PARENT, "sh"]).args(args).arg("-m").arg(model);
        c.args([
            "--host",
            "127.0.0.1",
            "--port",
            &port_text,
            "--offline",
            "--no-webui",
            "--no-slots",
        ]);
        // Four processor threads at most: with a graphics chip they mostly wait, and without one the computer stays usable.
        c.args(["--parallel", "1", "--cache-ram", "0", "--threads", threads]);
        match m.job {
            Job::Embed => c.args(["--embedding", "--ctx-size", "2048", "--ubatch-size", "2048"]),
            Job::Chat => c.args(["--ctx-size", &CONTEXT.to_string()]),
        };
        // The key goes through the environment, because other programs can see arguments.
        let child = c
            .env_clear()
            .env("LLAMA_API_KEY", &key)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut s = Server {
            child,
            model: m.id,
            base: format!("http://127.0.0.1:{port}"),
            key,
            used: Instant::now(),
            busy: Arc::default(),
        };
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(60) {
            if s.child.try_wait()?.is_some() {
                return err(Code::Internal, "The local model stopped while starting");
            }
            if healthy(port) {
                return Ok(s);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        err(Code::Timeout, "The local model took too long to start")
    }
}

/// Words the chat model can consider at once, in tokens.
pub const CONTEXT: usize = 8192;

fn healthy(port: u16) -> bool {
    let ask = || -> std::io::Result<bool> {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        s.write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut head = [0; 12];
        s.read_exact(&mut head)?;
        Ok(&head[9..] == b"200")
    };
    ask().unwrap_or(false)
}

/// Gives a model's memory back when nobody has needed it for a while, or at once when the computer runs short.
fn unload_idle(runtime: &Weak<Runtime>) {
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let Some(r) = runtime.upgrade() else { return };
        let short = matches!(resource::pressure(), Some("warning" | "critical"));
        let mut state = lock(&r.state);
        state.servers.retain(|_, s| {
            if Arc::strong_count(&s.busy) > 1 {
                s.used = Instant::now();
                return true;
            }
            !short && s.used.elapsed() < r.idle
        });
        if state.servers.is_empty() {
            state.watching = false;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leak(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }

    #[test]
    fn only_the_expected_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("source");
        fs::write(&from, "model").unwrap();
        let mut d = Download {
            file: "m.gguf",
            url: leak(format!("file://{}", from.display())),
            sha256: leak(crate::vault::sha256(b"model")),
            bytes: 5,
        };
        let get = |d: &Download, schemes| fetch(d, dir.path(), schemes, &AtomicBool::new(false), &AtomicUsize::new(0));
        assert!(get(&d, "=https").is_err(), "only https is allowed in the app");
        // Continues an interrupted download.
        fs::write(dir.path().join("m.gguf.part"), "mo").unwrap();
        get(&d, "=file").unwrap();
        assert_eq!(fs::read(dir.path().join("m.gguf")).unwrap(), b"model");
        fs::remove_file(dir.path().join("m.gguf")).unwrap();
        d.sha256 = leak(crate::vault::sha256(b"other"));
        assert_eq!(get(&d, "=file").unwrap_err().code, Code::IntegrityFailure);
        assert!(!dir.path().join("m.gguf").exists() && !dir.path().join("m.gguf.part").exists());
    }

    #[test]
    fn models_start_only_when_they_fit() {
        assert!(fits(3 * GB, 8 * GB, Some("normal"), None).is_ok());
        assert!(fits(3 * GB, 3 * GB, Some("normal"), None).is_err());
        assert!(fits(3 * GB, 8 * GB, Some("warning"), None).is_err());
        assert!(fits(3 * GB, 8 * GB, None, Some(2 * GB)).is_err());
        let best = |gb| recommended(Job::Chat, gb * GB).map(|m| m.id);
        assert_eq!((best(48), best(8), best(4)), (Some("qwen3.5-4b"), Some("qwen3.5-2b"), None));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_model_can_neither_connect_nor_write() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().canonicalize().unwrap().join("x");
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port().to_string();
        let run = |args: &[&str], boxed: bool| {
            let mut all = if boxed { sandbox() } else { vec![] };
            all.extend(args.iter().map(|a| (*a).to_owned()));
            let mut c = Command::new(&all[0]);
            c.args(&all[1..])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        let connect = ["/usr/bin/nc", "-z", "127.0.0.1", port.as_str()];
        let write = ["/usr/bin/touch", file.to_str().unwrap()];
        assert!(run(&connect, false) && !run(&connect, true));
        assert!(!run(&write, true) && !file.exists() && run(&write, false));
    }

    /// OPENPEAK_TEST_HOME=<folder with models/> cargo test -p openpeak-core real_engine -- --ignored
    #[test]
    #[ignore = "needs the engine and the MiniLM model"]
    fn real_engine_survives_a_crash_and_unloads() {
        let mut r = Runtime::new(Path::new(&std::env::var("OPENPEAK_TEST_HOME").unwrap()));
        Arc::get_mut(&mut r).unwrap().idle = Duration::from_secs(1);
        let port = |l: &Link| l.base.rsplit(':').next().unwrap().to_owned();
        let pid = |port: &str| {
            let o = Command::new("/usr/bin/pgrep")
                .args(["-f", &format!("^[^ ]*llama-server .*--port {port}")])
                .output()
                .unwrap();
            String::from_utf8(o.stdout).unwrap().trim().to_owned()
        };
        let first = r.link("minilm-l6-v2", None).unwrap();
        let at = port(&first);
        let code = Command::new("/usr/bin/curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "-d",
                "{\"input\":\"x\"}",
                &format!("{}/v1/embeddings", first.base),
            ])
            .output()
            .unwrap();
        assert_eq!(code.stdout, b"401", "other programs have no key");
        assert!(Command::new("/bin/kill").args(["-9", &pid(&at)]).status().unwrap().success());
        std::thread::sleep(Duration::from_millis(300));
        let second = r.link("minilm-l6-v2", None).unwrap();
        assert_ne!(at, port(&second), "a new process answers");
        std::thread::sleep(Duration::from_secs(4));
        assert_eq!(r.loaded(), ["minilm-l6-v2"], "in use, so it stays");
        let at = port(&second);
        drop((first, second));
        std::thread::sleep(Duration::from_secs(5));
        assert!(r.loaded().is_empty() && pid(&at).is_empty(), "idle, so it is gone");
        assert!(r.link("minilm-l6-v2", Some(1024 * 1024)).is_err(), "over the user's limit");
    }
}
