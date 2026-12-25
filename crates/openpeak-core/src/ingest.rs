//! Read-only discovery and incremental import. Source files are never written,
//! and nothing is read before its folder is approved.
use std::{
    cell::Cell,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize, de::DeserializeSeed};
use serde_json::Value;

use crate::{
    cursor,
    error::{Code, Result, err},
    gemini, now, opencode,
    record::{self, Archived, Event, Record},
    vault::{audit, sha256},
    vscode,
};

const PARSER_VERSION: i64 = 3;
const MAX_LINE: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 200_000;
/// Decompressed bytes accepted from one compressed file or archive.
const MAX_EXPANDED: u64 = 4 * 1024 * 1024 * 1024;
const CHUNK_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    ClaudeCode,
    Codex,
    /// Copilot's command line tool.
    Copilot,
    /// Copilot Chat inside Visual Studio Code.
    CopilotVscode,
    Cursor,
    GeminiCli,
    #[serde(rename = "opencode")]
    OpenCode,
    Chatgpt,
    ClaudeAi,
}

impl Provider {
    pub fn id(self) -> &'static str {
        match self {
            Provider::ClaudeCode => "claude_code",
            Provider::Codex => "codex",
            Provider::Copilot => "copilot",
            Provider::CopilotVscode => "copilot_vscode",
            Provider::Cursor => "cursor",
            Provider::GeminiCli => "gemini_cli",
            Provider::OpenCode => "opencode",
            Provider::Chatgpt => "chatgpt",
            Provider::ClaudeAi => "claude_ai",
        }
    }
    /// Read from a folder that keeps growing, not from one exported file.
    fn is_folder(self) -> bool {
        !matches!(self, Provider::Chatgpt | Provider::ClaudeAi)
    }
    fn parse(id: &str) -> Result<Self> {
        serde_json::from_value(Value::String(id.into())).or_else(|_| err(Code::UnsupportedCapability, "Unsupported source type"))
    }
}

#[derive(Debug, Serialize)]
pub struct Agent {
    pub name: &'static str,
    pub provider: Option<Provider>,
    /// Where its program was found. It is never run to find this out.
    pub program: Option<PathBuf>,
    pub history: Option<PathBuf>,
    pub can_import: bool,
    pub can_resume: bool,
}

#[cfg(target_os = "macos")]
const VSCODE_USER: &str = "Library/Application Support/Code/User";
#[cfg(not(target_os = "macos"))]
const VSCODE_USER: &str = ".config/Code/User";

/// Looks for known tools by file name only. Does not run or read anything.
pub fn detect(home: &Path, path_var: &str) -> Vec<Agent> {
    let known = [
        ("Claude Code", Some(Provider::ClaudeCode), "claude", ".claude/projects"),
        ("Codex", Some(Provider::Codex), "codex", ".codex"),
        ("Cursor", Some(Provider::Cursor), "cursor-agent", ".cursor"),
        (
            "GitHub Copilot CLI",
            Some(Provider::Copilot),
            "copilot",
            ".copilot/session-state",
        ),
        (
            "GitHub Copilot in VS Code",
            Some(Provider::CopilotVscode),
            "code",
            VSCODE_USER,
        ),
        ("Gemini CLI", Some(Provider::GeminiCli), "gemini", ".gemini"),
        ("OpenCode", Some(Provider::OpenCode), "opencode", ".local/share/opencode"),
    ];
    known
        .into_iter()
        .map(|(name, provider, program, history)| Agent {
            name,
            provider,
            program: find_program(program, home, path_var),
            history: Some(home.join(history)).filter(|p| match provider {
                Some(provider) => list(provider, p).is_ok_and(|(files, _)| !files.is_empty()),
                None => p.is_dir(),
            }),
            can_import: provider.is_some(),
            can_resume: provider.is_some_and(|p| p != Provider::CopilotVscode),
        })
        .collect()
}

/// Finds an executable by name without running it.
pub fn find_program(name: &str, home: &Path, path_var: &str) -> Option<PathBuf> {
    // Apps opened from the Finder get a short PATH without the folders that shells and version managers add.
    let node = fs::read_dir(home.join(".nvm/versions/node")).into_iter().flatten().flatten();
    let extra = [".local/bin", ".volta/bin", ".bun/bin", ".npm-global/bin"]
        .map(|d| home.join(d))
        .into_iter()
        .chain(["/opt/homebrew/bin".into(), "/usr/local/bin".into()])
        .chain(node.map(|v| v.path().join("bin")));
    std::env::split_paths(path_var)
        .filter(|p| p.is_absolute())
        .chain(extra)
        .map(|d| d.join(name))
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

#[derive(Debug, Serialize)]
pub struct Preview {
    pub provider: Provider,
    pub root: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub skipped: usize,
}

/// Counts what an import would read, using file names and sizes only.
pub fn preview(provider: Provider, root: &Path) -> Result<Preview> {
    let root = root.canonicalize()?;
    let (files, skipped) = list(provider, &root)?;
    Ok(Preview {
        provider,
        files: files.len(),
        bytes: files.iter().map(|f| f.1).sum(),
        skipped,
        root,
    })
}

/// Lists history files under `root`. Links are skipped so a scan cannot leave the approved folder.
fn list(provider: Provider, root: &Path) -> Result<(Vec<(PathBuf, u64)>, usize)> {
    let meta = fs::metadata(root)?;
    let wants_dir = provider.is_folder();
    if wants_dir != meta.is_dir() {
        return err(
            Code::InvalidInput,
            if wants_dir {
                "Choose a folder"
            } else {
                "Choose the exported file"
            },
        );
    }
    if !wants_dir {
        return Ok((vec![(root.into(), meta.len())], 0));
    }
    // `inner` in every folder of `base`, without following links.
    let inside = |base: PathBuf, inner: &'static str| {
        fs::read_dir(base)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(move |e| e.path().join(inner))
    };
    let mut stack: Vec<PathBuf> = match provider {
        Provider::Codex => ["sessions", "archived_sessions"]
            .map(|d| root.join(d))
            .into_iter()
            .filter(|p| p.is_dir())
            .collect(),
        // Only the folders that hold chats: the rest of the editor's data is none of our business.
        Provider::CopilotVscode => inside(root.join("workspaceStorage"), "chatSessions")
            .chain([root.join("globalStorage/emptyWindowChatSessions")])
            .collect(),
        Provider::Cursor => inside(root.join("projects"), "agent-transcripts").collect(),
        // Sign-in details are kept beside these folders and are never opened.
        Provider::GeminiCli => inside(root.join("tmp"), "chats").collect(),
        _ => vec![root.into()],
    };
    if provider != Provider::Codex {
        stack.retain(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));
    }
    let wanted = |name: &str, dir: &Path| match provider {
        // A session folder can also hold files the agent made, so only its own log counts.
        Provider::Copilot => name == "events.jsonl" && dir.parent() == Some(root),
        Provider::CopilotVscode | Provider::GeminiCli => name.ends_with(".json") || name.ends_with(".jsonl"),
        Provider::OpenCode => name == "opencode.db",
        _ => name.ends_with(".jsonl") || name.ends_with(".jsonl.zst"),
    };
    let (mut files, mut skipped) = (vec![], 0);
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            skipped += 1;
            continue;
        };
        for entry in entries.flatten() {
            // file_type and metadata here do not follow links.
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                skipped += 1;
                continue;
            };
            if kind.is_dir() {
                // OpenCode's database is at the top; the folders below hold copies of people's code.
                if provider != Provider::OpenCode {
                    stack.push(entry.path());
                }
            } else if wanted(name, &dir) {
                if !kind.is_file() {
                    skipped += 1;
                } else if let Ok(m) = entry.metadata() {
                    files.push((entry.path(), m.len()));
                }
                if files.len() > MAX_FILES {
                    return err(Code::InvalidInput, "This folder has too many files to import");
                }
            }
        }
    }
    files.sort();
    Ok((files, skipped))
}

/// Records the user's approval to read `root`.
pub fn enable(db: &Connection, provider: Provider, root: &Path) -> Result<i64> {
    let root = preview(provider, root)?.root;
    let root = root
        .to_str()
        .map_or_else(|| err(Code::InvalidInput, "This path is not valid text"), Ok)?;
    db.execute(
        "INSERT INTO source(provider, root, consent_at) VALUES (?,?,?)
         ON CONFLICT(root) DO UPDATE SET state='enabled', consent_at=excluded.consent_at",
        (provider.id(), root, now()),
    )?;
    let id = db.query_row("SELECT id FROM source WHERE root=?", [root], |r| r.get(0))?;
    audit(db, "user", "source.enable", &format!("source {id}"))?;
    Ok(id)
}

/// Stops reading a source. With `purge`, also removes everything imported from it.
pub fn revoke(db: &mut Connection, source: i64, purge: bool) -> Result<()> {
    let tx = db.transaction()?;
    let n = if purge {
        tx.execute("DELETE FROM source WHERE id=?", [source])?
    } else {
        tx.execute("UPDATE source SET state='revoked' WHERE id=?", [source])?
    };
    if n == 0 {
        return err(Code::NotFound, "Unknown source");
    }
    if purge {
        crate::memory::drop_unsupported(&tx)?;
    }
    audit(
        &tx,
        "user",
        if purge { "source.purge" } else { "source.revoke" },
        &format!("source {source}"),
    )?;
    tx.commit()?;
    Ok(())
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Report {
    pub files: usize,
    pub unchanged: usize,
    pub events: usize,
    pub quarantined: usize,
    pub pending: usize,
    pub failed: usize,
    pub canceled: bool,
}

/// Imports what is new in one approved source. Safe to stop and repeat at any point.
pub fn scan(db: &mut Connection, source: i64, cancel: &AtomicBool, mut progress: impl FnMut(usize, usize)) -> Result<Report> {
    let (provider, root, state): (String, String, String) =
        db.query_row("SELECT provider, root, state FROM source WHERE id=?", [source], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if state == "revoked" {
        return err(Code::PermissionRequired, "This source is not approved");
    }
    let (provider, root) = (Provider::parse(&provider)?, PathBuf::from(root));
    let files = match list(provider, &root) {
        Ok((files, _)) => files,
        Err(e) => {
            // Keep what was imported; the source may only be unplugged.
            db.execute("UPDATE source SET state='unavailable' WHERE id=?", [source])?;
            return Err(e);
        }
    };
    db.execute(
        "INSERT INTO import_batch(source_id, started_at) VALUES (?,?)",
        (source, now()),
    )?;
    let batch = db.last_insert_rowid();
    db.execute("UPDATE source_file SET missing=1 WHERE source_id=?", [source])?;
    let mut report = Report::default();
    for (i, (path, _)) in files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.canceled = true;
            break;
        }
        progress(i, files.len());
        report.files += 1;
        let ctx = Import {
            provider,
            source,
            batch,
            path,
            cancel,
            reparse: Cell::new(false),
        };
        // One unreadable file must not stop the others.
        if ctx.file(db, &root, &mut report).is_err() {
            report.failed += 1;
        }
    }
    let tx = db.transaction()?;
    if report.canceled {
        tx.execute("UPDATE source_file SET missing=0 WHERE source_id=?", [source])?;
    }
    if report.events == 0 {
        tx.execute("DELETE FROM import_batch WHERE id=?", [batch])?;
    } else {
        tx.execute(
            "UPDATE import_batch SET finished_at=?, events=? WHERE id=?",
            (now(), report.events as i64, batch),
        )?;
    }
    tx.execute("UPDATE source SET state='enabled', last_scan=? WHERE id=?", (now(), source))?;
    tx.commit()?;
    progress(files.len(), files.len());
    Ok(report)
}

struct Import<'a> {
    provider: Provider,
    source: i64,
    batch: i64,
    path: &'a Path,
    cancel: &'a AtomicBool,
    /// Set when an older parser read this file: its events are corrected in place.
    reparse: Cell<bool>,
}

/// Session identity comes from the file name, as the tools' own resume commands use it.
fn identity(provider: Provider, path: &Path) -> (String, Option<String>) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let stem = name.trim_end_matches(".zst").trim_end_matches(".jsonl");
    if provider == Provider::Copilot {
        let session = path.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str());
        return (session.unwrap_or(stem).into(), None);
    }
    if provider == Provider::Codex {
        // rollout-<date>-<uuid>
        let id = stem
            .len()
            .checked_sub(36)
            .and_then(|i| stem.get(i..))
            .filter(|u| u.bytes().filter(|b| *b == b'-').count() == 4);
        return (id.unwrap_or(stem).into(), None);
    }
    let mut dirs = path.iter().rev().skip(1).filter_map(|d| d.to_str());
    if dirs.any(|d| d == "subagents")
        && let Some(parent) = dirs.next()
    {
        return (format!("{parent}/{stem}"), Some(parent.into()));
    }
    (stem.into(), None)
}

enum Line {
    Complete(Vec<u8>),
    TooLong,
    Partial(Vec<u8>),
    End,
}

/// Reads one line in bounded memory and reports how many bytes it used.
fn next_line(r: &mut impl BufRead, max: u64) -> std::io::Result<(Line, u64)> {
    let mut buf = vec![];
    let mut used = r.by_ref().take(max).read_until(b'\n', &mut buf)? as u64;
    if used == 0 {
        return Ok((Line::End, 0));
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        return Ok((Line::Complete(buf), used));
    }
    if used < max {
        return Ok((Line::Partial(buf), used));
    }
    drop(buf);
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            return Ok((Line::TooLong, used));
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let n = end.map_or(chunk.len(), |i| i + 1);
        r.consume(n);
        used += n as u64;
        if end.is_some() {
            return Ok((Line::TooLong, used));
        }
    }
}

impl Import<'_> {
    fn open(&self, root: &Path) -> Result<File> {
        // Checked again at time of use: a folder could have become a link since listing.
        if !self.path.canonicalize()?.starts_with(root) {
            return err(Code::PermissionRequired, "The file moved outside the approved folder");
        }
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.path)?;
        if !f.metadata()?.is_file() {
            return err(Code::InvalidInput, "Not a regular file");
        }
        Ok(f)
    }

    fn file(&self, db: &mut Connection, root: &Path, report: &mut Report) -> Result<()> {
        let mut f = self.open(root)?;
        let m = f.metadata()?;
        let modified = |m: &fs::Metadata| m.mtime() * 1000 + m.mtime_nsec() / 1_000_000;
        let (mut size, mut mtime) = (m.len() as i64, modified(&m));
        // A database in use changes in its log first.
        if self.provider == Provider::OpenCode
            && let Ok(log) = fs::symlink_metadata(self.path.with_file_name("opencode.db-wal"))
        {
            size += log.len() as i64;
            mtime = mtime.max(modified(&log));
        }
        let path = self
            .path
            .to_str()
            .map_or_else(|| err(Code::InvalidInput, "This path is not valid text"), Ok)?;
        db.execute(
            "INSERT INTO source_file(source_id, path, parser_version) VALUES (?,?,?) ON CONFLICT(path) DO UPDATE SET missing=0",
            (self.source, path, PARSER_VERSION),
        )?;
        let (id, old_offset, old_size, old_mtime, tail, version): (i64, i64, i64, i64, String, i64) = db.query_row(
            "SELECT id, offset, size, mtime, tail_hash, parser_version FROM source_file WHERE path=?",
            [path],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )?;
        if (old_size, old_mtime, version) == (size, mtime, PARSER_VERSION) {
            report.unchanged += 1;
            return Ok(());
        }
        self.reparse.set(version != PARSER_VERSION);
        if !matches!(
            self.provider,
            Provider::ClaudeCode | Provider::Codex | Provider::Copilot | Provider::Cursor
        ) {
            return self.archive(db, f, id, size, mtime, report);
        }
        if path.ends_with(".zst") {
            let reader = BufReader::new(zstd::Decoder::new(f)?.take(MAX_EXPANDED));
            return self.lines(db, reader, id, 0, size, mtime, None, report);
        }
        // Continue only if the text before the cursor is unchanged; otherwise read again from the
        // start. Stable event keys make a second read harmless.
        let mut offset = 0;
        if version == PARSER_VERSION && old_offset <= size && tail == tail_hash(&mut f, old_offset as u64)? {
            offset = old_offset;
        }
        f.seek(SeekFrom::Start(offset as u64))?;
        let check = self.open(root)?;
        self.lines(
            db,
            BufReader::with_capacity(256 * 1024, f),
            id,
            offset,
            size,
            mtime,
            Some(check),
            report,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn lines(
        &self,
        db: &mut Connection,
        mut r: impl BufRead,
        file: i64,
        mut offset: i64,
        size: i64,
        mtime: i64,
        mut raw: Option<File>,
        report: &mut Report,
    ) -> Result<()> {
        let (external, parent) = identity(self.provider, self.path);
        let mut done = false;
        while !done {
            // Events and cursor are saved together, so a crash can neither lose nor repeat a record.
            let tx = db.transaction()?;
            let conv = self.conversation(&tx, file, &external, parent.as_deref(), None)?;
            let start = offset;
            let mut pending = 0;
            while offset - start < CHUNK_BYTES as i64 {
                if self.cancel.load(Ordering::Relaxed) {
                    done = true;
                    break;
                }
                let (line, used) = next_line(&mut r, MAX_LINE)?;
                let mut quarantine = |reason: &str| -> Result<()> {
                    report.quarantined += 1;
                    tx.execute("INSERT OR REPLACE INTO quarantine VALUES (?,?,?)", (file, offset, reason))?;
                    Ok(())
                };
                match line {
                    Line::End => {
                        done = true;
                        break;
                    }
                    Line::TooLong => quarantine("record is too large")?,
                    Line::Complete(b) if b.iter().all(u8::is_ascii_whitespace) => {}
                    Line::Complete(b) => match serde_json::from_slice::<Value>(&b) {
                        Ok(v) if v.is_object() => {
                            report.events += self.store(&tx, conv, &self.normalize(&v, &b, offset), offset)?
                        }
                        _ => quarantine("not a valid record")?,
                    },
                    // The tool may still be writing. Accept it only if it is already a whole record.
                    Line::Partial(b) => match serde_json::from_slice::<Value>(&b) {
                        Ok(v) if v.is_object() => {
                            report.events += self.store(&tx, conv, &self.normalize(&v, &b, offset), offset)?
                        }
                        _ => {
                            pending = used as i64;
                            report.pending += 1;
                            done = true;
                            break;
                        }
                    },
                }
                offset += used as i64;
            }
            let tail = match &mut raw {
                Some(f) => tail_hash(f, offset as u64)?,
                None => String::new(),
            };
            // Only a finished read may be skipped next time.
            let finished = done && !self.cancel.load(Ordering::Relaxed);
            tx.execute(
                "UPDATE source_file SET offset=?, size=?, mtime=?, tail_hash=?, pending_bytes=?, parser_version=? WHERE id=?",
                params![
                    offset,
                    if finished { size } else { -1 },
                    mtime,
                    tail,
                    pending,
                    // An interrupted correction starts over; otherwise the rest would count as corrected.
                    if finished || !self.reparse.get() { PARSER_VERSION } else { 0 },
                    file
                ],
            )?;
            if finished && self.provider == Provider::Cursor {
                // Most messages have no time, so the file's own says when the chat was last used.
                let about = Record {
                    cwd: cursor::folder(self.path),
                    ..Default::default()
                };
                self.store(&tx, conv, &about, offset)?;
                tx.execute(
                    "UPDATE conversation SET last_at=max(coalesce(last_at, ?1), ?1) WHERE id=?2",
                    (record::time(&(mtime as f64 / 1000.0).into()), conv),
                )?;
            }
            self.tidy(&tx, conv)?;
            tx.commit()?;
        }
        Ok(())
    }

    fn normalize(&self, v: &Value, line: &[u8], offset: i64) -> Record {
        match self.provider {
            Provider::Cursor => cursor::message(v, offset),
            Provider::Codex => record::codex(v, line),
            Provider::Copilot => record::copilot(v, line),
            _ => record::claude(v, line),
        }
    }

    /// Finds or creates a conversation. Purged ones stay purged: their row remains as a marker.
    fn conversation(
        &self,
        tx: &Transaction,
        file: i64,
        external: &str,
        parent: Option<&str>,
        url: Option<&str>,
    ) -> Result<Option<i64>> {
        tx.prepare_cached(
            "INSERT INTO conversation(source_id, file_id, provider, external_id, parent_external_id, url) VALUES (?,?,?,?,?,?)
             ON CONFLICT(source_id, external_id) DO UPDATE SET file_id=excluded.file_id",
        )?
        .execute(params![self.source, file, self.provider.id(), external, parent, url])?;
        Ok(tx
            .prepare_cached("SELECT id FROM conversation WHERE source_id=? AND external_id=? AND deleted_at IS NOT 'purged'")?
            .query_row(params![self.source, external], |r| r.get(0))
            .optional()?)
    }

    fn store(&self, tx: &Transaction, conv: Option<i64>, r: &Record, offset: i64) -> Result<usize> {
        let Some(conv) = conv else { return Ok(0) };
        let mut added = 0;
        for e in &r.events {
            let mut insert = tx.prepare_cached(
                "INSERT INTO event(conversation_id, batch_id, key, parent_key, role, kind, tool, text, at, source_offset)
                 VALUES (?,?,?,?,?,?,?,?,?,?) ON CONFLICT DO NOTHING",
            )?;
            let mut put = |key: &str| {
                insert.execute(params![
                    conv, self.batch, key, e.parent, e.role, e.kind, e.tool, e.text, e.at, offset
                ])
            };
            let mut n = put(&e.key)?;
            if n == 0 {
                // Same ID with different text is a later edit. Keep both versions.
                let old: String = tx
                    .prepare_cached("SELECT text FROM event WHERE conversation_id=? AND key=?")?
                    .query_row(params![conv, e.key], |r| r.get(0))?;
                if self.reparse.get() {
                    correct(tx, conv, e)?;
                } else if old != e.text {
                    n = put(&edited(e))?;
                }
            }
            added += n;
        }
        if let Some(u) = &r.usage {
            tx.prepare_cached(
                "INSERT INTO usage VALUES (?,?,?,?,?,?,?) ON CONFLICT DO UPDATE SET
                 input=max(input, excluded.input), cached=max(cached, excluded.cached), output=max(output, excluded.output)",
            )?
            .execute(params![conv, u.key, u.at, u.model, u.input, u.cached, u.output])?;
        }
        if r.title.is_some()
            || r.cwd.is_some()
            || r.branch.is_some()
            || r.version.is_some()
            || r.at.is_some()
            || r.revision.is_some()
        {
            tx.prepare_cached(
                "UPDATE conversation SET title=coalesce(?2, title), start_cwd=coalesce(start_cwd, ?3), last_cwd=coalesce(?3, last_cwd),
                 branch=coalesce(?4, branch), revision=coalesce(revision, ?5), tool_version=coalesce(?6, tool_version),
                 started_at=min(coalesce(started_at, ?7), coalesce(?7, started_at)),
                 last_at=max(coalesce(last_at, ?7), coalesce(?7, last_at)) WHERE id=?1",
            )?
            .execute(params![conv, r.title, r.cwd, r.branch, r.revision, r.version, r.at])?;
        }
        for p in r.cwd.iter().chain(&r.paths) {
            tx.prepare_cached("INSERT OR IGNORE INTO conversation_path(conversation_id, path) VALUES (?,?)")?
                .execute(params![conv, p])?;
        }
        Ok(added)
    }

    /// Gives an untitled conversation its first typed message as a title, and drops empty ones.
    fn tidy(&self, tx: &Transaction, conv: Option<i64>) -> Result<()> {
        let Some(conv) = conv else { return Ok(()) };
        let first: Option<String> = tx
            .prepare_cached(
                "SELECT substr(text, 1, 400) FROM event WHERE conversation_id=? AND role='user' AND kind='text' ORDER BY id LIMIT 1",
            )?
            .query_row([conv], |r| r.get(0))
            .optional()?;
        if let Some(t) = first {
            let words = t.split_whitespace().collect::<Vec<_>>().join(" ");
            let title: String = words.chars().take(100).collect();
            tx.prepare_cached("UPDATE conversation SET title=coalesce(title, ?) WHERE id=?")?
                .execute(params![title, conv])?;
        }
        Ok(())
    }

    /// Stores a chat that is read again as a whole whenever it changes, so what is already stored is updated in place.
    fn chat(&self, tx: &Transaction, file: i64, id: &str, parent: Option<&str>, records: &[Record]) -> Result<usize> {
        // Some tools write a file for every start, even if nobody said anything.
        if records.iter().flat_map(|r| &r.events).all(|e| e.kind == "meta") {
            return Ok(0);
        }
        self.reparse.set(true);
        let conv = self.conversation(tx, file, id, parent, None)?;
        let mut added = 0;
        for r in records {
            if self.cancel.load(Ordering::Relaxed) {
                return err(Code::Timeout, "Import canceled");
            }
            added += self.store(tx, conv, r, 0)?;
        }
        self.tidy(tx, conv)?;
        Ok(added)
    }

    fn gemini(&self, tx: &Transaction, f: File, file: i64, report: &mut Report) -> Result<()> {
        let session = gemini::read(BufReader::new(f.take(MAX_EXPANDED)));
        tx.execute("DELETE FROM quarantine WHERE file_id=?", [file])?;
        if session.damaged {
            report.quarantined += 1;
            tx.execute("INSERT INTO quarantine VALUES (?,0,'part of this file is damaged')", [file])?;
        }
        let stem = self.path.file_stem().and_then(|n| n.to_str()).unwrap_or_default();
        // A helper's log is in a folder named after the session that started it.
        let parent = self.path.parent().filter(|d| !d.ends_with("chats"));
        let parent = parent.and_then(|d| d.file_name()).and_then(|n| n.to_str());
        let mut records = vec![Record {
            title: session.title,
            cwd: gemini::folder(self.path),
            ..Default::default()
        }];
        records.extend(session.messages.iter().map(gemini::message));
        report.events += self.chat(tx, file, session.id.as_deref().unwrap_or(stem), parent, &records)?;
        Ok(())
    }

    fn opencode(&self, tx: &Transaction, file: i64, report: &mut Report) -> Result<()> {
        tx.execute("DELETE FROM quarantine WHERE file_id=?", [file])?;
        let from = match opencode::open(self.path) {
            Err(e) if e.code == Code::UnsupportedCapability => {
                report.quarantined += 1;
                tx.execute("INSERT INTO quarantine VALUES (?,0,?)", (file, e.message))?;
                return Ok(());
            }
            other => other?,
        };
        let current = !self.reparse.get();
        for s in opencode::sessions(&from)? {
            let same: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM conversation WHERE source_id=? AND external_id=? AND last_at=?)",
                params![self.source, s.id, s.about.at],
                |r| r.get(0),
            )?;
            if same && current {
                continue;
            }
            let mut records = vec![s.about];
            records.extend(opencode::messages(&from, &s.id)?);
            report.events += self.chat(tx, file, &s.id, s.parent.as_deref(), &records)?;
        }
        Ok(())
    }

    fn archive(&self, db: &mut Connection, mut f: File, file: i64, size: i64, mtime: i64, report: &mut Report) -> Result<()> {
        let mut magic = [0; 4];
        let n = f.read(&mut magic)?;
        f.rewind()?;
        let tx = db.transaction()?;
        let mut each = |v: Value| -> Result<()> {
            if self.cancel.load(Ordering::Relaxed) {
                return err(Code::Timeout, "Import canceled");
            }
            let parsed = if self.provider == Provider::Chatgpt {
                record::chatgpt(&v)
            } else {
                record::claude_ai(&v)
            };
            let Some(Archived {
                external_id,
                url,
                record,
            }) = parsed
            else {
                report.quarantined += 1;
                return Ok(());
            };
            let conv = self.conversation(&tx, file, &external_id, None, url.as_deref())?;
            report.events += self.store(&tx, conv, &record, 0)?;
            if let Some(conv) = conv {
                tx.execute(
                    "UPDATE conversation SET started_at=(SELECT min(at) FROM event WHERE conversation_id=?1) WHERE id=?1",
                    [conv],
                )?;
            }
            self.tidy(&tx, conv)
        };
        if self.provider == Provider::CopilotVscode {
            let chat = match vscode::replay(BufReader::new(f), self.cancel) {
                Err(e) if e.code == Code::Timeout => return Err(e),
                Err(e) => {
                    report.quarantined += 1;
                    tx.execute("INSERT OR REPLACE INTO quarantine VALUES (?,0,?)", (file, e.message))?;
                    Value::Null
                }
                Ok(chat) => {
                    tx.execute("DELETE FROM quarantine WHERE file_id=?", [file])?;
                    chat
                }
            };
            let mut r = record::copilot_vscode(&chat);
            r.cwd = vscode::folder(self.path);
            let id = self.path.file_stem().and_then(|n| n.to_str()).unwrap_or_default();
            report.events += self.chat(&tx, file, id, None, &[r])?;
        } else if self.provider == Provider::GeminiCli {
            self.gemini(&tx, f, file, report)?;
        } else if self.provider == Provider::OpenCode {
            self.opencode(&tx, file, report)?;
        } else if n == 4 && &magic == b"PK\x03\x04" {
            // Entries are read in memory by exact name and never written to disk, so their paths cannot escape.
            let mut zip = zip::ZipArchive::new(f).or_else(|_| err(Code::InvalidInput, "This ZIP file is damaged"))?;
            let name = zip
                .file_names()
                .flatten()
                .filter(|n| n.rsplit('/').next() == Some("conversations.json"))
                .min_by_key(|n| n.len())
                .map(|n| n.into_owned());
            let Some(name) = name else {
                return err(Code::InvalidInput, "No conversations.json in this archive");
            };
            let entry = zip
                .by_name(&name)
                .or_else(|_| err(Code::InvalidInput, "This ZIP file is damaged"))?;
            each_item(BufReader::new(entry.take(MAX_EXPANDED)), &mut each)?;
        } else {
            each_item(BufReader::new(f.take(MAX_EXPANDED)), &mut each)?;
        }
        tx.execute(
            "UPDATE source_file SET offset=?1, size=?1, mtime=?2, parser_version=?3 WHERE id=?4",
            (size, mtime, PARSER_VERSION, file),
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Applies a newer parser's reading of a stored event and moves it after everything read so far, so events the
/// old parser missed end up where they happened. Links to the event move with it.
fn correct(tx: &Transaction, conv: i64, e: &Event) -> Result<()> {
    // The file may hold several versions of one message; each corrects its own copy.
    let (old, text): (i64, String) = tx
        .prepare_cached("SELECT id, text FROM event WHERE conversation_id=?1 AND key IN (?2, ?3) ORDER BY key=?3 DESC LIMIT 1")?
        .query_row(params![conv, e.key, edited(e)], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let new: i64 = tx
        .prepare_cached("SELECT max(id) + 1 FROM event")?
        .query_row([], |r| r.get(0))?;
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    tx.prepare_cached("UPDATE event SET id=?, text=?, kind=?, role=?, tool=? WHERE id=?")?
        .execute(params![new, e.text, e.kind, e.role, e.tool, old])?;
    tx.prepare_cached("UPDATE memory_evidence SET event_id=? WHERE event_id=?")?
        .execute([new, old])?;
    if text == e.text {
        tx.prepare_cached("UPDATE embedding SET event_id=? WHERE event_id=?")?
            .execute([new, old])?;
    } else {
        tx.prepare_cached("DELETE FROM embedding WHERE event_id=?")?.execute([old])?;
    }
    Ok(())
}

fn edited(e: &Event) -> String {
    format!("{}~{}", e.key, &sha256(e.text.as_bytes())[..16])
}

/// Hash of up to 1 KiB just before `offset`, to notice a rewritten file.
fn tail_hash(f: &mut File, offset: u64) -> Result<String> {
    let len = offset.min(1024);
    let mut buf = vec![0; len as usize];
    f.seek(SeekFrom::Start(offset - len))?;
    f.read_exact(&mut buf)?;
    Ok(sha256(&buf))
}

/// Streams a JSON array one item at a time, so a large export never sits in memory whole.
fn each_item(r: impl Read, f: &mut dyn FnMut(Value) -> Result<()>) -> Result<()> {
    struct Items<'a>(&'a mut dyn FnMut(Value) -> Result<()>, &'a mut Option<crate::error::Error>);
    impl<'de> serde::de::Visitor<'de> for Items<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of conversations")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
            while let Some(v) = seq.next_element::<Value>()? {
                if let Err(e) = (self.0)(v) {
                    *self.1 = Some(e);
                    return Err(serde::de::Error::custom("stopped"));
                }
            }
            Ok(())
        }
    }
    impl<'de> DeserializeSeed<'de> for Items<'_> {
        type Value = ();
        fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> std::result::Result<(), D::Error> {
            d.deserialize_seq(self)
        }
    }
    let mut stopped = None;
    let mut d = serde_json::Deserializer::from_reader(r);
    match Items(f, &mut stopped).deserialize(&mut d) {
        Ok(()) => Ok(()),
        Err(_) if stopped.is_some() => Err(stopped.unwrap()),
        Err(_) => err(Code::InvalidInput, "This is not a supported conversation export"),
    }
}
