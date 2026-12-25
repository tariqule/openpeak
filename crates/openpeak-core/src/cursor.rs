//! Cursor's agent transcripts. The format is not documented; learned from the structure of real files, checked December 2026.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use chrono::{FixedOffset, NaiveDateTime, SecondsFormat, TimeZone};
use regex::Regex;
use serde_json::Value;

use crate::record::{Event, Record, finish, plain, s, tool_paths, typed};

/// One line. Lines carry no ID, and people do type the same thing twice, so the position is the key.
pub fn message(v: &Value, offset: i64) -> Record {
    let mut r = Record::default();
    let role = match v["role"].as_str() {
        Some("user") => "user",
        Some("assistant") => "assistant",
        _ => {
            // The only other record says how a turn ended.
            r.events.push(Event {
                key: offset.to_string(),
                role: "system",
                kind: "meta",
                text: plain(&v["error"]),
                ..Default::default()
            });
            return finish(r);
        }
    };
    let content = &v["message"]["content"];
    for (i, b) in content
        .as_array()
        .map_or(std::slice::from_ref(content), Vec::as_slice)
        .iter()
        .enumerate()
    {
        let mut e = Event {
            key: format!("{offset}#{i}"),
            ..Default::default()
        };
        (e.role, e.kind, e.text) = match b["type"].as_str() {
            None | Some("text") => {
                let text = b.as_str().map_or_else(|| plain(&b["text"]), str::to_owned);
                if role == "user" {
                    e.at = sent(&text);
                    let (text, person) = asked(text);
                    (role, if person { "text" } else { "meta" }, text)
                } else {
                    // Cursor puts this where it leaves out the model's thinking.
                    (role, "text", text.trim_end().trim_end_matches("[REDACTED]").trim_end().into())
                }
            }
            Some("tool_use") => {
                e.tool = s(b, "name");
                tool_paths(&b["input"], &mut r.paths);
                ("tool", "tool_use", b["input"].to_string())
            }
            Some("tool_result") => ("tool", "tool_result", plain(&b["content"])),
            _ => ("unknown", "unknown", b.to_string()),
        };
        r.at = e.at.clone().or(r.at);
        r.events.push(e);
    }
    finish(r)
}

/// What the person typed, without the context Cursor puts around it. False if nothing was typed.
fn asked(text: String) -> (String, bool) {
    if let Some((_, rest)) = text.split_once("<user_query>") {
        let query = rest.rsplit_once("</user_query>").map_or(rest, |(q, _)| q);
        return (query.trim().into(), true);
    }
    const ADDED: [&str; 8] = [
        "<timestamp>",
        "<attached_files>",
        "<agent_transcripts>",
        "<agent_skills>",
        "<cursor_commands>",
        "<git_status>",
        "<manually_attached_skills>",
        "<image_files>",
    ];
    let person = !ADDED.iter().any(|t| text.trim_start().starts_with(t));
    (typed(text), person)
}

/// Such as "Thursday, Dec 24, 2026, 9:05 PM (UTC-5)". Only some messages have it.
fn sent(text: &str) -> Option<String> {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"<timestamp>\w+, (\w+ \d+, \d+, \d+:\d+ [AP]M) \(UTC(?:([+-]\d{1,2})(?::(\d\d))?)?\)</timestamp>")
            .expect("valid pattern")
    });
    let c = STAMP.captures(text)?;
    let local = NaiveDateTime::parse_from_str(&c[1], "%b %d, %Y, %I:%M %p").ok()?;
    let hours = c.get(2).map_or("+0", |h| h.as_str());
    let minutes: i32 = c.get(3).map_or(Ok(0), |m| m.as_str().parse()).ok()?;
    let seconds = hours.parse::<i32>().ok()? * 3600 + if hours.starts_with('-') { -60 } else { 60 } * minutes;
    let at = FixedOffset::east_opt(seconds)?.from_local_datetime(&local).single()?;
    Some(at.to_utc().to_rfc3339_opts(SecondsFormat::Millis, true))
}

/// The project folder of a transcript. Cursor keeps only a name such as `Users-me-my-shop`, which is matched with the
/// folders that exist. If two fit, neither is used: a guess could continue work in the wrong repository.
pub fn folder(transcript: &Path) -> Option<String> {
    let mut up = transcript.ancestors().skip_while(|d| !d.ends_with("agent-transcripts"));
    let name = up.nth(1)?.file_name()?.to_str()?;
    let mut found = vec![];
    matching(Path::new("/"), name, &mut found);
    match found.as_slice() {
        [one] => one.to_str().map(str::to_owned),
        _ => None,
    }
}

fn matching(dir: &Path, name: &str, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let own = entry.file_name();
        let own = own.to_string_lossy();
        let slug = own
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        if slug.is_empty() {
            continue;
        }
        match name.strip_prefix(&slug) {
            Some("") => found.push(entry.path()),
            Some(rest) => {
                if let Some(rest) = rest.strip_prefix('-') {
                    matching(&entry.path(), rest, found);
                }
            }
            None => {}
        }
    }
}

/// Cursor's command line tool can reopen only the chats it keeps itself, not those held in the editor.
pub fn can_reopen(transcript: &Path, id: &str) -> bool {
    let root = transcript
        .ancestors()
        .find(|d| d.ends_with("projects"))
        .and_then(Path::parent);
    root.and_then(|r| fs::read_dir(r.join("chats")).ok())
        .is_some_and(|dirs| dirs.flatten().any(|d| d.path().join(id).is_dir()))
}

#[test]
fn times_become_utc() {
    let at = |zone: &str| sent(&format!("<timestamp>Thursday, Dec 24, 2026, 9:05 PM (UTC{zone})</timestamp>"));
    assert_eq!(at("-5").unwrap(), "2026-12-25T02:05:00.000Z");
    assert_eq!(at("+5:30").unwrap(), "2026-12-24T15:35:00.000Z");
    assert_eq!(at("-3:30").unwrap(), "2026-12-25T00:35:00.000Z");
    assert_eq!(at("").unwrap(), "2026-12-24T21:05:00.000Z");
    assert_eq!(sent("<timestamp>soon</timestamp>"), None);
}
