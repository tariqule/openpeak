//! Gemini CLI sessions, as described by its own source (Apache-2.0, `chatRecordingTypes`, version 0.74.1).
use std::{collections::HashMap, io::Read, path::Path};

use serde_json::Value;

use crate::record::{Event, Record, Usage, finish, injected, plain, s, time, tool_paths};

#[derive(Default)]
pub struct Session {
    pub id: Option<String>,
    pub title: Option<String>,
    pub messages: Vec<Value>,
    /// The file has something after this point that cannot be read.
    pub damaged: bool,
}

/// Reads the log, or the single object older versions wrote. A message is written again when it grows, so the last
/// copy counts. Rewinds and patches are not applied: they only take away text, and OpenPeak keeps what was said.
pub fn read(r: impl Read) -> Session {
    let mut out = Session::default();
    let mut place: HashMap<String, usize> = HashMap::new();
    for entry in serde_json::Deserializer::from_reader(r).into_iter::<Value>() {
        let mut entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                // An unfinished end only means that Gemini is still writing.
                out.damaged = !e.is_eof();
                break;
            }
        };
        if !entry.is_object() {
            continue;
        }
        let mut put = |m: Value| {
            let Some(id) = s(&m, "id") else { return };
            let at = *place.entry(id).or_insert(out.messages.len());
            if at == out.messages.len() {
                out.messages.push(m);
            } else {
                out.messages[at] = m;
            }
        };
        if entry["id"].is_string() {
            put(entry);
            continue;
        }
        let checkpoint = entry["$set"].is_object();
        let about = if checkpoint { &mut entry["$set"] } else { &mut entry };
        if let Value::Array(list) = about["messages"].take() {
            list.into_iter().for_each(&mut put);
        }
        out.id = s(about, "sessionId").or(out.id);
        out.title = s(about, "summary").or(out.title);
    }
    out
}

/// Text of Gemini's content: a string, one part, or a list of both.
fn text(v: &Value) -> String {
    let parts = v.as_array().map_or(std::slice::from_ref(v), Vec::as_slice);
    let one = |p: &Value| match p {
        Value::String(t) => t.clone(),
        p if p["thought"] == true => String::new(),
        p if !p["inlineData"].is_null() || !p["fileData"].is_null() => "[attachment stored only in the original file]".into(),
        p => {
            let answer = &p["functionResponse"]["response"];
            [&p["text"], &answer["output"], &answer["error"]]
                .into_iter()
                .find(|t| !t.is_null())
                .map(plain)
                .unwrap_or_default()
        }
    };
    parts.iter().map(one).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
}

pub fn message(m: &Value) -> Record {
    let key = s(m, "id").unwrap_or_default();
    let at = time(&m["timestamp"]);
    let mut r = Record {
        at: at.clone(),
        model: s(m, "model"),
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
    match m["type"].as_str() {
        Some("user") => {
            // What was typed, before Gemini put the contents of named files into it.
            let shown = if m["displayContent"].is_null() {
                &m["content"]
            } else {
                &m["displayContent"]
            };
            let text = text(shown);
            let kind = if injected(&text) { "meta" } else { "text" };
            r.events.push(event(key, "user", kind, text));
        }
        Some("gemini") => {
            let thoughts = m["thoughts"].as_array().into_iter().flatten();
            let thoughts: Vec<_> = thoughts
                .map(|t| format!("{}\n{}", plain(&t["subject"]), plain(&t["description"])))
                .collect();
            r.events
                .push(event(format!("{key}#t"), "assistant", "thinking", thoughts.join("\n\n")));
            r.events.push(event(key.clone(), "assistant", "text", text(&m["content"])));
            for (i, c) in m["toolCalls"].as_array().into_iter().flatten().enumerate() {
                tool_paths(&c["args"], &mut r.paths);
                let mut call = event(format!("{key}#{i}"), "tool", "tool_use", plain(&c["args"]));
                call.tool = s(c, "name");
                r.events.push(call);
                r.events
                    .push(event(format!("{key}#{i}r"), "tool", "tool_result", text(&c["result"])));
            }
            if m["tokens"].is_object() {
                let n = |k: &str| m["tokens"][k].as_i64().unwrap_or(0);
                r.usage = Some(Usage {
                    key,
                    at: at.clone(),
                    model: r.model.clone(),
                    input: n("input"),
                    cached: n("cached"),
                    output: n("output") + n("thoughts"),
                });
            }
        }
        _ => r.events.push(event(key, "system", "meta", text(&m["content"]))),
    }
    finish(r)
}

/// The project folder, from the small file Gemini keeps next to its chats.
pub fn folder(chat: &Path) -> Option<String> {
    let chats = chat.ancestors().find(|d| d.ends_with("chats"))?;
    let f = chats.parent()?.join(".project_root");
    let small = std::fs::symlink_metadata(&f).is_ok_and(|m| m.is_file() && m.len() < 64 * 1024);
    let path = std::fs::read_to_string(f).ok().filter(|_| small)?;
    Some(path.trim().to_owned()).filter(|p| p.starts_with('/'))
}
