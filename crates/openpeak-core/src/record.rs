//! Turns one provider record into normalized events. Unknown input is kept as
//! `unknown`, never guessed. Formats were learned from the MIT-licensed
//! agent-sessions and sessions projects; see docs/dependency-evaluation.md.
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::vault::sha256;

/// Longer texts are cut here and marked. The original file stays the full record.
pub const MAX_TEXT: usize = 256 * 1024;

#[derive(Debug, Default, PartialEq)]
pub struct Event {
    pub key: String,
    pub parent: Option<String>,
    pub role: &'static str,
    pub kind: &'static str,
    pub tool: Option<String>,
    pub text: String,
    pub at: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Usage {
    pub key: String,
    pub at: Option<String>,
    pub model: Option<String>,
    /// All input tokens, including cached ones.
    pub input: i64,
    pub cached: i64,
    pub output: i64,
}

/// Everything one record can tell us. `None` means the record did not say.
#[derive(Debug, Default)]
pub struct Record {
    pub events: Vec<Event>,
    pub usage: Option<Usage>,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub revision: Option<String>,
    pub version: Option<String>,
    pub model: Option<String>,
    pub at: Option<String>,
    pub paths: Vec<String>,
}

pub(crate) fn s(v: &Value, key: &str) -> Option<String> {
    v[key].as_str().filter(|t| !t.is_empty()).map(str::to_owned)
}

/// Accepts only a real date-time, stored as UTC so that text order is time order.
pub fn time(v: &Value) -> Option<String> {
    let t = match v {
        Value::String(t) => chrono::DateTime::parse_from_rfc3339(t).ok()?.to_utc(),
        Value::Number(n) => chrono::DateTime::from_timestamp_millis((n.as_f64()? * 1000.0) as i64)?,
        _ => return None,
    };
    Some(t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

fn clip(mut text: String) -> String {
    if text.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[OpenPeak: text cut here; the original file has the rest]");
    }
    text
}

/// Readable text of a content value: a string, or a list of typed blocks.
pub(crate) fn plain(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(t) => t.clone(),
        Value::Array(items) => items
            .iter()
            .map(|b| match b["text"].as_str() {
                Some(t) => t.to_owned(),
                None if b["type"].as_str().is_some_and(|t| t.contains("image")) => "[image]".into(),
                None => plain(&b["content"]),
            })
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

/// Absolute paths named by a tool call, used to see which repositories were touched.
pub(crate) fn tool_paths(input: &Value, out: &mut Vec<String>) {
    for key in [
        "file_path",
        "filePath",
        "path",
        "dir_path",
        "target_directory",
        "working_directory",
        "notebook_path",
        "cwd",
        "workdir",
    ] {
        if let Some(p) = s(input, key).filter(|p| p.starts_with('/')) {
            out.push(p);
        }
    }
}

/// Text that the tool added around the conversation, not something a person typed.
pub(crate) fn injected(text: &str) -> bool {
    let t = text.trim_start();
    [
        "<environment_context>",
        "<session_context>",
        "<user_instructions>",
        "<INSTRUCTIONS>",
        "# AGENTS.md instructions",
        "<system-reminder>",
        "<command-",
        "<local-command",
        "<task-notification>",
        "<turn_aborted>",
        "Caveat: The messages below",
    ]
    .iter()
    .any(|p| t.starts_with(p))
}

/// Removes context that editors and hooks attach to a typed message.
pub(crate) fn typed(text: String) -> String {
    static ADDED: LazyLock<Regex> = LazyLock::new(|| {
        let tags = [
            "ide_opened_file",
            "ide_selection",
            "ide_diagnostics",
            "system-reminder",
            "browser_instruction",
        ];
        Regex::new(&tags.map(|t| format!("(?s:<{t}>.*?</{t}>)")).join("|")).expect("valid pattern")
    });
    if text.contains('<') {
        ADDED.replace_all(&text, "").trim().to_owned()
    } else {
        text
    }
}

pub fn claude(v: &Value, line: &[u8]) -> Record {
    let at = time(&v["timestamp"]);
    let mut r = Record {
        cwd: s(v, "cwd"),
        branch: s(v, "gitBranch").filter(|b| b != "HEAD"),
        version: s(v, "version"),
        at: at.clone(),
        ..Default::default()
    };
    let key = s(v, "uuid").unwrap_or_else(|| sha256(line));
    let base = || Event {
        key: key.clone(),
        parent: s(v, "parentUuid"),
        at: at.clone(),
        ..Default::default()
    };
    let kind = v["type"].as_str().unwrap_or("");
    match kind {
        "user" | "assistant" => {
            let role = if kind == "user" { "user" } else { "assistant" };
            let meta = v["isMeta"] == true || v["isCompactSummary"] == true;
            let msg = &v["message"];
            r.model = s(msg, "model").filter(|m| m != "<synthetic>");
            if let (Some(id), Some(u)) = (s(msg, "id"), msg["usage"].as_object()) {
                let n = |k: &str| u.get(k).and_then(Value::as_i64).unwrap_or(0);
                let cached = n("cache_read_input_tokens");
                // One response spans several records that repeat its usage, so the message ID is the key.
                r.usage = Some(Usage {
                    key: id,
                    at: at.clone(),
                    model: r.model.clone(),
                    input: n("input_tokens") + n("cache_creation_input_tokens") + cached,
                    cached,
                    output: n("output_tokens"),
                });
            }
            let single = [Value::Null];
            let blocks = match &msg["content"] {
                Value::Array(b) => b.as_slice(),
                _ => &single,
            };
            for (i, b) in blocks.iter().enumerate() {
                let mut e = base();
                if i > 0 {
                    e.key = format!("{key}#{i}");
                }
                (e.role, e.kind, e.text) = match b["type"].as_str() {
                    None if b.is_null() => (role, "text", plain(&msg["content"])),
                    Some("text") => (role, "text", plain(&b["text"])),
                    Some("thinking") => (role, "thinking", plain(&b["thinking"])),
                    Some("redacted_thinking") => (role, "thinking", "[hidden by the provider]".into()),
                    Some("tool_use" | "server_tool_use") => {
                        e.tool = s(b, "name");
                        tool_paths(&b["input"], &mut r.paths);
                        ("tool", "tool_use", b["input"].to_string())
                    }
                    Some("tool_result") => ("tool", "tool_result", plain(&b["content"])),
                    Some("image" | "document") => (role, "attachment", "[attachment stored only in the original file]".into()),
                    _ => ("unknown", "unknown", b.to_string()),
                };
                if e.kind == "text" && role == "user" {
                    e.text = typed(e.text);
                }
                if e.kind == "text" && (meta || injected(&e.text)) {
                    e.kind = "meta";
                }
                r.events.push(e);
            }
        }
        // Older versions wrote tool calls as records of their own.
        "tool_use" | "tool_result" => {
            let mut e = base();
            e.role = "tool";
            e.kind = if kind == "tool_use" { "tool_use" } else { "tool_result" };
            e.tool = s(v, "name");
            e.text = if kind == "tool_use" {
                v["input"].to_string()
            } else {
                plain(&v["output"])
            };
            tool_paths(&v["input"], &mut r.paths);
            r.events.push(e);
        }
        "summary" => r.title = s(v, "summary"),
        "custom-title" => r.title = s(v, "customTitle"),
        "ai-title" => r.title = s(v, "aiTitle"),
        "system" => {
            let mut e = base();
            (e.role, e.kind) = ("system", "meta");
            e.text = s(v, "content").or_else(|| s(v, "subtype")).unwrap_or_default();
            r.events.push(e);
        }
        // A message sent while the agent was still working. Other agents' messages and notices arrive the same way.
        "attachment" if v["attachment"]["type"] == "queued_command" => {
            let a = &v["attachment"];
            let mut e = base();
            e.role = "user";
            e.text = typed(plain(&a["prompt"]));
            let person = a["isMeta"] != true
                && a["commandMode"] == "prompt"
                && matches!(a["origin"]["kind"].as_str(), None | Some("human"));
            e.kind = if person && !injected(&e.text) { "text" } else { "meta" };
            r.events.push(e);
        }
        // Bookkeeping with no conversation content.
        "file-history-snapshot" | "permission-mode" | "mode" | "queue-operation" | "progress" | "last-prompt" | "attachment" => {}
        _ => {
            let mut e = base();
            (e.role, e.kind, e.text) = ("unknown", "unknown", v.to_string());
            r.events.push(e);
        }
    }
    finish(r)
}

pub fn codex(v: &Value, line: &[u8]) -> Record {
    let at = time(&v["timestamp"]).or_else(|| time(&v["created_at"]));
    let mut r = Record {
        at: at.clone(),
        ..Default::default()
    };
    let p = &v["payload"];
    let mut e = Event {
        key: sha256(line),
        at: at.clone(),
        ..Default::default()
    };
    let kind = v["type"].as_str().unwrap_or("");
    let item = p["type"].as_str().unwrap_or("");
    match (kind, item) {
        ("session_meta", _) => {
            r.cwd = s(p, "cwd");
            r.version = s(p, "cli_version");
            r.branch = s(&p["git"], "branch");
            r.revision = s(&p["git"], "commit_hash");
        }
        ("turn_context", _) => {
            r.cwd = s(p, "cwd");
            r.model = s(p, "model");
        }
        ("response_item", "message") => {
            e.role = match p["role"].as_str() {
                Some("user") => "user",
                Some("assistant") => "assistant",
                _ => "system",
            };
            e.text = plain(&p["content"]);
            e.kind = if e.role == "system" || injected(&e.text) {
                "meta"
            } else {
                "text"
            };
            r.events.push(e);
        }
        ("response_item", "reasoning") => {
            (e.role, e.kind, e.text) = ("assistant", "thinking", plain(&p["summary"]));
            r.events.push(e);
        }
        (
            "response_item",
            "function_call" | "custom_tool_call" | "local_shell_call" | "web_search_call" | "tool_search_call" | "tool_call",
        ) => {
            e.tool = s(p, "name")
                .or_else(|| s(&p["function"], "name"))
                .or_else(|| Some(item.trim_end_matches("_call").into()));
            // Arguments are usually JSON inside a string.
            let args = [&p["arguments"], &p["input"], &p["action"]]
                .into_iter()
                .find(|a| !a.is_null())
                .unwrap_or(&Value::Null);
            let parsed = args.as_str().and_then(|a| serde_json::from_str::<Value>(a).ok());
            tool_paths(parsed.as_ref().unwrap_or(args), &mut r.paths);
            (e.role, e.kind, e.text) = ("tool", "tool_use", plain(args));
            r.events.push(e);
        }
        (
            "response_item",
            "function_call_output" | "custom_tool_call_output" | "tool_search_output" | "tool_output" | "tool_result",
        ) => {
            e.tool = s(p, "name");
            let out = if p["output"].is_null() { &p["result"] } else { &p["output"] };
            (e.role, e.kind, e.text) = ("tool", "tool_result", plain(out));
            r.events.push(e);
        }
        ("event_msg", "token_count") => {
            let u = &p["info"]["last_token_usage"];
            if u.is_object() {
                let n = |k: &str| u[k].as_i64().unwrap_or(0);
                r.usage = Some(Usage {
                    key: sha256(line),
                    at,
                    model: None,
                    input: n("input_tokens"),
                    cached: n("cached_input_tokens"),
                    output: n("output_tokens"),
                });
            }
        }
        // Live progress that repeats response items, and state with no conversation content.
        ("event_msg" | "compacted" | "world_state", _) => {}
        // Newer bookkeeping. Kept hidden, not skipped, so that copies an older parser showed are corrected.
        ("token_usage_record", _) | ("response_item", "additional_tools") => {
            (e.role, e.kind, e.text) = ("system", "meta", format!("{kind} {item}"));
            r.events.push(e);
        }
        // Records from before the envelope format.
        ("" | "message", _) if v["role"].is_string() => {
            e.role = match v["role"].as_str() {
                Some("user") => "user",
                Some("assistant") => "assistant",
                _ => "system",
            };
            e.text = if v["content"].is_null() {
                plain(&v["message"])
            } else {
                plain(&v["content"])
            };
            e.kind = if e.role == "system" || injected(&e.text) {
                "meta"
            } else {
                "text"
            };
            r.events.push(e);
        }
        ("function_call", _) => {
            e.tool = s(v, "name").or_else(|| s(&v["function"], "name"));
            (e.role, e.kind, e.text) = ("tool", "tool_use", plain(&v["arguments"]));
            r.events.push(e);
        }
        ("function_result" | "function_call_output", _) => {
            let out = if v["output"].is_null() { &v["result"] } else { &v["output"] };
            (e.role, e.kind, e.text) = ("tool", "tool_result", plain(out));
            r.events.push(e);
        }
        _ => {
            (e.role, e.kind, e.text) = ("unknown", "unknown", v.to_string());
            r.events.push(e);
        }
    }
    finish(r)
}

pub(crate) fn finish(mut r: Record) -> Record {
    r.events.retain(|e| !e.text.trim().is_empty());
    for e in &mut r.events {
        e.text = clip(std::mem::take(&mut e.text));
    }
    r
}

/// One line of a Copilot CLI session. Learned from the structure of real sessions, checked December 2026.
pub fn copilot(v: &Value, line: &[u8]) -> Record {
    let at = time(&v["timestamp"]);
    let d = &v["data"];
    let mut r = Record {
        at: at.clone(),
        ..Default::default()
    };
    let key = s(v, "id").unwrap_or_else(|| sha256(line));
    let event = |role, kind, text: String| Event {
        key: key.clone(),
        parent: s(v, "parentId"),
        role,
        kind,
        text,
        at: at.clone(),
        tool: None,
    };
    let helper = !v["agentId"].is_null();
    match v["type"].as_str().unwrap_or("") {
        "session.start" | "session.resume" => {
            let c = &d["context"];
            r.cwd = s(c, "cwd");
            r.branch = s(c, "branch");
            r.revision = s(c, "headCommit");
            r.version = s(d, "copilotVersion");
        }
        "user.message" => {
            let text = typed(plain(&d["content"]));
            // A message with a source came from another agent or from autopilot, not from the person.
            let person = !helper && d["source"].is_null() && !injected(&text);
            r.events.push(event("user", if person { "text" } else { "meta" }, text));
        }
        "assistant.message" => {
            r.model = s(d, "model");
            let mut thought = event("assistant", "thinking", plain(&d["reasoningText"]));
            thought.key = format!("{key}#r");
            r.events.push(thought);
            r.events.push(if helper {
                event("tool", "tool_result", plain(&d["content"]))
            } else {
                event("assistant", "text", plain(&d["content"]))
            });
        }
        "tool.execution_start" => {
            tool_paths(&d["arguments"], &mut r.paths);
            let mut e = event("tool", "tool_use", plain(&d["arguments"]));
            e.tool = s(d, "toolName");
            r.events.push(e);
        }
        "tool.execution_complete" => {
            let result = if d["error"].is_null() {
                &d["result"]["content"]
            } else {
                &d["error"]["message"]
            };
            r.events.push(event("tool", "tool_result", plain(result)));
        }
        "system.message" => r.events.push(event("system", "meta", plain(&d["content"]))),
        // Hooks, timings, permissions and model bookkeeping repeat the above or say nothing about the work.
        _ => {}
    }
    finish(r)
}

/// A whole Copilot Chat conversation from VS Code, after its log was replayed.
pub fn copilot_vscode(chat: &Value) -> Record {
    let text = |v: &Value| v["value"].as_str().or(v.as_str()).unwrap_or_default().to_owned();
    let mut r = Record {
        title: s(chat, "customTitle"),
        ..Default::default()
    };
    for q in chat["requests"].as_array().into_iter().flatten() {
        let Some(id) = s(q, "requestId") else { continue };
        let at = time(&(q["timestamp"].as_f64().unwrap_or(f64::NAN) / 1000.0).into());
        r.at = at.clone().or(r.at);
        let automatic = ["isSystemInitiated", "hiddenFromTranscript", "isHidden"]
            .iter()
            .any(|k| q[k] == true);
        r.events.push(Event {
            key: id.clone(),
            role: "user",
            kind: if automatic { "meta" } else { "text" },
            text: text(&q["message"]["text"]),
            at: at.clone(),
            ..Default::default()
        });
        // The answer is a list of fragments; neighbouring ones of the same kind are one message.
        let mut parts: Vec<Event> = vec![];
        for p in q["response"].as_array().into_iter().flatten() {
            let (role, kind, tool, piece) = match p["kind"].as_str() {
                None | Some("markdownContent") => ("assistant", "text", None, text(p).to_owned() + &text(&p["content"])),
                Some("inlineReference") => {
                    let i = &p["inlineReference"];
                    let path = [&i["path"], &i["uri"]["path"], &i["location"]["uri"]["path"]]
                        .into_iter()
                        .find_map(Value::as_str);
                    let file = path.and_then(|p| p.rsplit('/').next()).map(str::to_owned);
                    (
                        "assistant",
                        "text",
                        None,
                        s(p, "name").or_else(|| s(i, "name")).or(file).unwrap_or_default(),
                    )
                }
                Some("thinking") => ("assistant", "thinking", None, text(p)),
                Some("toolInvocationSerialized") => {
                    let line = &p["toolSpecificData"]["commandLine"];
                    let command = s(line, "original").or_else(|| line.as_str().map(str::to_owned));
                    let said = [&p["pastTenseMessage"], &p["invocationMessage"]]
                        .into_iter()
                        .map(text)
                        .find(|t| !t.is_empty());
                    ("tool", "tool_use", s(p, "toolId"), command.or(said).unwrap_or_default())
                }
                Some("textEditGroup") => {
                    if p["uri"]["scheme"] == "file" {
                        r.paths.extend(s(&p["uri"], "path"));
                    }
                    continue;
                }
                _ => continue,
            };
            match parts.last_mut() {
                Some(last) if last.kind == kind && kind != "tool_use" => last.text += &piece,
                _ => parts.push(Event {
                    key: format!("{id}#{}", parts.len()),
                    parent: Some(id.clone()),
                    role,
                    kind,
                    tool,
                    text: piece,
                    at: at.clone(),
                }),
            }
        }
        r.events.extend(parts);
    }
    finish(r)
}

/// One conversation from a downloaded chat archive.
pub struct Archived {
    pub external_id: String,
    pub url: Option<String>,
    pub record: Record,
}

/// ChatGPT `conversations.json`: a tree of messages. Every branch is kept.
pub fn chatgpt(v: &Value) -> Option<Archived> {
    let id = s(v, "conversation_id").or_else(|| s(v, "id"))?;
    let mapping = v["mapping"].as_object()?;
    let mut r = Record {
        title: s(v, "title"),
        at: time(&v["update_time"]),
        ..Default::default()
    };
    for (node_id, node) in mapping {
        let m = &node["message"];
        if m.is_null() {
            continue;
        }
        let role = match m["author"]["role"].as_str() {
            Some("user") => "user",
            Some("assistant") => "assistant",
            Some("tool") => "tool",
            Some("system") => "system",
            _ => "unknown",
        };
        let c = &m["content"];
        let base = Event {
            key: node_id.clone(),
            parent: s(node, "parent"),
            role,
            at: time(&m["create_time"]),
            ..Default::default()
        };
        let mut texts = vec![];
        let mut missing = 0;
        for part in c["parts"].as_array().into_iter().flatten() {
            match part {
                Value::String(t) => texts.push(t.clone()),
                other => match other["text"].as_str() {
                    Some(t) => texts.push(t.into()),
                    None => missing += 1,
                },
            }
        }
        if let Some(t) = c["text"].as_str() {
            texts.push(t.into());
        }
        let hidden = role == "system" || m["metadata"]["is_visually_hidden_from_conversation"] == true;
        let kind = if hidden {
            "meta"
        } else if role == "tool" {
            "tool_result"
        } else {
            "text"
        };
        r.events.push(Event {
            kind,
            text: texts.join("\n"),
            ..base
        });
        for i in 0..missing + m["metadata"]["attachments"].as_array().map_or(0, Vec::len) {
            r.events.push(Event {
                key: format!("{node_id}#a{i}"),
                parent: Some(node_id.clone()),
                role,
                kind: "attachment",
                text: "[attachment not imported]".into(),
                at: time(&m["create_time"]),
                tool: None,
            });
        }
    }
    r.events.sort_by(|a, b| (a.at.is_none(), &a.at).cmp(&(b.at.is_none(), &b.at)));
    Some(Archived {
        url: Some(format!("https://chatgpt.com/c/{id}")),
        external_id: id,
        record: finish(r),
    })
}

/// Claude.ai `conversations.json`.
pub fn claude_ai(v: &Value) -> Option<Archived> {
    let id = s(v, "uuid")?;
    let mut r = Record {
        title: s(v, "name"),
        at: time(&v["updated_at"]),
        ..Default::default()
    };
    for (i, m) in v["chat_messages"].as_array()?.iter().enumerate() {
        let role = match m["sender"].as_str() {
            Some("human") => "user",
            Some("assistant") => "assistant",
            _ => "unknown",
        };
        let key = s(m, "uuid").unwrap_or_else(|| format!("{id}#{i}"));
        let at = time(&m["created_at"]);
        let parent = s(m, "parent_message_uuid");
        let text = s(m, "text").unwrap_or_else(|| plain(&m["content"]));
        for (j, f) in m["attachments"]
            .as_array()
            .into_iter()
            .chain(m["files"].as_array())
            .flatten()
            .enumerate()
        {
            let name = s(f, "file_name").unwrap_or_else(|| "unnamed".into());
            r.events.push(Event {
                key: format!("{key}#a{j}"),
                parent: Some(key.clone()),
                role,
                kind: "attachment",
                text: format!("[attachment not imported: {name}]"),
                at: at.clone(),
                tool: None,
            });
        }
        r.events.push(Event {
            key,
            parent,
            role,
            kind: "text",
            tool: None,
            text,
            at,
        });
    }
    Some(Archived {
        url: Some(format!("https://claude.ai/chat/{id}")),
        external_id: id,
        record: finish(r),
    })
}
