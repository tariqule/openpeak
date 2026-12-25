//! OpenCode keeps every session in one SQLite database. Learned from the structure of a real one, checked December 2026.
use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;

use crate::{
    error::{Code, Result, err},
    record::{Event, Record, Usage, finish, plain, s, time, tool_paths},
};

pub struct Session {
    pub id: String,
    pub parent: Option<String>,
    pub about: Record,
}

/// Opens the database so that nothing in it can change.
pub fn open(path: &Path) -> Result<Connection> {
    let Ok(mut url) = url::Url::from_file_path(path) else {
        return err(Code::InvalidInput, "This path cannot be opened");
    };
    // With nothing in the log, the database is complete. Saying so keeps SQLite from touching the files next to it.
    let log = path.with_file_name("opencode.db-wal");
    url.set_query(Some(if log.metadata().is_ok_and(|m| m.len() > 0) {
        "mode=ro"
    } else {
        "immutable=1"
    }));
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = Connection::open_with_flags(url.as_str(), flags)?;
    let known: i64 = db.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('session_v2', 'session_message', 'session_part')",
        [],
        |r| r.get(0),
    )?;
    if known != 3 {
        return err(
            Code::UnsupportedCapability,
            "This version of OpenCode stores its chats in a way that is not supported",
        );
    }
    Ok(db)
}

fn millis(n: i64) -> Option<String> {
    time(&(n as f64 / 1000.0).into())
}

pub fn sessions(db: &Connection) -> Result<Vec<Session>> {
    let mut q = db.prepare(
        "SELECT id, parent_id, title, directory, version, max(s.time_updated,
           coalesce((SELECT max(time_updated) FROM session_message WHERE session_id=s.id), 0),
           coalesce((SELECT max(time_updated) FROM session_part WHERE session_id=s.id), 0))
         FROM session_v2 s ORDER BY time_created",
    )?;
    let rows = q.query_map([], |r| {
        Ok(Session {
            id: r.get(0)?,
            parent: r.get(1)?,
            about: Record {
                // Until it has a real title, a session is called "New session" and its date.
                title: r.get::<_, Option<String>>(2)?.filter(|t| !t.starts_with("New session - ")),
                cwd: r.get(3)?,
                version: r.get(4)?,
                at: millis(r.get(5)?),
                ..Default::default()
            },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn messages(db: &Connection, session: &str) -> Result<Vec<Record>> {
    let mut q = db.prepare_cached("SELECT id, type, time_created, data FROM session_message WHERE session_id=? ORDER BY seq")?;
    let mut parts = db.prepare_cached("SELECT data FROM session_part WHERE message_id=? ORDER BY ordinal")?;
    let mut rows = q.query([session])?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        let (id, kind): (String, String) = (row.get(0)?, row.get(1)?);
        let data: Value = serde_json::from_str(row.get_ref(3)?.as_str().unwrap_or_default()).unwrap_or_default();
        let parts: Vec<Value> = parts
            .query_map(params![id], |r| r.get::<_, String>(0))?
            .map(|p| Ok(serde_json::from_str(&p?).unwrap_or_default()))
            .collect::<rusqlite::Result<_>>()?;
        out.push(message(id, &kind, millis(row.get(2)?), &data, &parts));
    }
    Ok(out)
}

fn message(id: String, kind: &str, at: Option<String>, d: &Value, parts: &[Value]) -> Record {
    let mut r = Record {
        at: at.clone(),
        model: s(&d["model"], "id"),
        ..Default::default()
    };
    let event = |key: String, role, kind, text| Event {
        key,
        role,
        kind,
        text,
        at: at.clone(),
        ..Default::default()
    };
    match kind {
        "user" => {
            r.events.push(event(id.clone(), "user", "text", plain(&d["text"])));
            for i in 0..d["files"].as_array().map_or(0, Vec::len) {
                let text = "[attachment stored only in the original file]".into();
                r.events.push(event(format!("{id}#a{i}"), "user", "attachment", text));
            }
        }
        "assistant" => {
            for (i, p) in parts.iter().enumerate() {
                let key = format!("{id}#{i}");
                match p["type"].as_str() {
                    Some("text") => r.events.push(event(key, "assistant", "text", plain(&p["text"]))),
                    Some("reasoning") => r.events.push(event(key, "assistant", "thinking", plain(&p["text"]))),
                    Some("tool") => {
                        let state = &p["state"];
                        tool_paths(&state["input"], &mut r.paths);
                        let mut call = event(key.clone(), "tool", "tool_use", plain(&state["input"]));
                        call.tool = s(p, "name");
                        r.events.push(call);
                        let result = if state["error"].is_null() {
                            plain(&state["content"])
                        } else {
                            s(&state["error"], "message").unwrap_or_else(|| plain(&state["error"]))
                        };
                        r.events.push(event(format!("{key}r"), "tool", "tool_result", result));
                    }
                    _ => r.events.push(event(key, "unknown", "unknown", p.to_string())),
                }
            }
            if d["tokens"].is_object() {
                let n = |v: &Value| v.as_i64().unwrap_or(0);
                let t = &d["tokens"];
                let cached = n(&t["cache"]["read"]);
                r.usage = Some(Usage {
                    key: id,
                    at: at.clone(),
                    model: r.model.clone(),
                    input: n(&t["input"]) + n(&t["cache"]["write"]) + cached,
                    cached,
                    output: n(&t["output"]) + n(&t["reasoning"]),
                });
            }
        }
        // Notes about the session itself.
        _ => r.events.push(event(id, "system", "meta", plain(&d["text"]))),
    }
    finish(r)
}
