//! Reads VS Code chat files. A chat is either one JSON object or a log: its first state, then edits to
//! replay. These files can hold hundreds of megabytes in one line, so they are streamed and only the
//! fields we use are kept in memory.
use std::{
    fmt,
    io::Read,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Map, Value};

use crate::error::{Code, Result, err};

const KEEP: &[&str] = &[
    // The log itself: what kind of edit, where, the new value, and where to cut a list.
    "kind",
    "k",
    "v",
    "i",
    // The chat.
    "requests",
    "customTitle",
    "requestId",
    "timestamp",
    "message",
    "text",
    "response",
    "value",
    "content",
    "isSystemInitiated",
    "hiddenFromTranscript",
    "isHidden",
    // Tools, and links to files.
    "toolId",
    "invocationMessage",
    "pastTenseMessage",
    "toolSpecificData",
    "commandLine",
    "original",
    "inlineReference",
    "name",
    "location",
    "uri",
    "scheme",
    "path",
];

/// A JSON value without the fields that are not in KEEP.
struct Kept(Value);

impl<'de> Deserialize<'de> for Kept {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(KeptVisitor).map(Kept)
    }
}

struct KeptVisitor;

impl<'de> Visitor<'de> for KeptVisitor {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("JSON")
    }
    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_str<E>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(v.into())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut out = vec![];
        while let Some(Kept(v)) = a.next_element()? {
            out.push(v);
        }
        Ok(out.into())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Value, A::Error> {
        let mut out = Map::new();
        while let Some(k) = a.next_key::<String>()? {
            if KEEP.contains(&k.as_str()) {
                out.insert(k, a.next_value::<Kept>()?.0);
            } else {
                a.next_value::<IgnoredAny>()?;
            }
        }
        Ok(out.into())
    }
}

/// The chat as it is after every edit in the file.
pub fn replay(r: impl Read, cancel: &AtomicBool) -> Result<Value> {
    let mut chat = None;
    for entry in serde_json::Deserializer::from_reader(r).into_iter::<Kept>() {
        if cancel.load(Ordering::Relaxed) {
            return err(Code::Timeout, "Import canceled");
        }
        let mut entry = match entry {
            Ok(Kept(v)) => v,
            // The editor may still be writing the last edit.
            Err(e) if e.is_eof() && chat.is_some() => break,
            Err(e) => return Err(e.into()),
        };
        match (entry["kind"].as_u64(), &mut chat) {
            (None, None) => return Ok(entry),
            (Some(0), _) => chat = Some(entry["v"].take()),
            (Some(kind), Some(chat)) => edit(chat, kind, &mut entry),
            _ => return err(Code::InvalidInput, "This chat file does not start with a chat"),
        }
    }
    chat.map_or_else(|| err(Code::InvalidInput, "This chat file is empty"), Ok)
}

/// Edits are 1 set, 2 append (after cutting the list at `i`) and 3 remove. Edits inside skipped fields find nothing to change.
fn edit(chat: &mut Value, kind: u64, entry: &mut Value) {
    let (new, cut) = (entry["v"].take(), entry["i"].as_u64());
    let Some((last, path)) = entry["k"].as_array().and_then(|k| k.split_last()) else {
        return;
    };
    let mut at = chat;
    for step in path {
        let next = match step {
            Value::String(k) => at.get_mut(k),
            n => n.as_u64().and_then(|n| at.get_mut(n as usize)),
        };
        let Some(next) = next else { return };
        at = next;
    }
    match (last, at) {
        (Value::String(k), Value::Object(o)) if KEEP.contains(&k.as_str()) => match kind {
            1 => drop(o.insert(k.clone(), new)),
            2 => {
                let list = o.entry(k.clone()).or_insert_with(|| Value::Array(vec![]));
                if let Value::Array(list) = list {
                    list.truncate(cut.map_or(usize::MAX, |i| i as usize));
                    if let Value::Array(new) = new {
                        list.extend(new);
                    }
                }
            }
            _ => drop(o.remove(k)),
        },
        (n, Value::Array(list)) => {
            if let Some(slot) = n.as_u64().and_then(|n| list.get_mut(n as usize)) {
                *slot = if kind == 1 { new } else { Value::Null };
            }
        }
        _ => {}
    }
}

/// The folder that was open, from the small file VS Code keeps next to its chats.
pub fn folder(chat: &Path) -> Option<String> {
    let f = chat.parent()?.parent()?.join("workspace.json");
    let small = std::fs::symlink_metadata(&f).is_ok_and(|m| m.is_file() && m.len() < 64 * 1024);
    let v: Value = serde_json::from_slice(&std::fs::read(f).ok().filter(|_| small)?).ok()?;
    let path = url::Url::parse(v["folder"].as_str()?).ok()?.to_file_path().ok()?;
    path.to_str().map(str::to_owned)
}
