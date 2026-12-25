//! T-D02, T-D03, T-D05, T-D06 and part of T-S03, on synthetic data only.
use std::{
    fs,
    io::Write,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use openpeak_core::{
    error::Code,
    ingest::{self, Provider, Report},
    vault::Vault,
};
use serde_json::{Value, json};
use tempfile::TempDir;

struct T {
    _home: TempDir,
    src: TempDir,
    v: Vault,
}

fn setup() -> T {
    let home = tempfile::tempdir().unwrap();
    let v = Vault::create(home.path(), "Test", Some("test passphrase")).unwrap();
    T {
        _home: home,
        src: tempfile::tempdir().unwrap(),
        v,
    }
}

fn claude(uuid: &str, role: &str, text: &str, sec: u32) -> String {
    json!({"type": role, "uuid": uuid, "sessionId": "s", "cwd": "/work/shop", "gitBranch": "main", "version": "2.1.0",
           "timestamp": format!("2026-01-01T00:00:{sec:02}Z"), "message": {"role": role, "content": text}})
    .to_string()
        + "\n"
}

impl T {
    fn write(&self, name: &str, text: &str) {
        let p = self.src.path().join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn append(&self, name: &str, text: &str) {
        fs::OpenOptions::new()
            .append(true)
            .open(self.src.path().join(name))
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }
    fn scan_as(&mut self, p: Provider, root: &Path) -> Report {
        let id = ingest::enable(&self.v.db, p, root).unwrap();
        ingest::scan(&mut self.v.db, id, &AtomicBool::new(false), |_, _| {}).unwrap()
    }
    fn scan(&mut self) -> Report {
        let root = self.src.path().to_owned();
        self.scan_as(Provider::ClaudeCode, &root)
    }
    fn texts(&self) -> Vec<String> {
        let mut q = self.v.db.prepare("SELECT text FROM event ORDER BY id").unwrap();
        q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }
    fn one<X: rusqlite::types::FromSql>(&self, sql: &str) -> X {
        self.v.db.query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

#[test]
fn appended_and_partial_records_import_once() {
    let mut t = setup();
    t.write(
        "p/a.jsonl",
        &(claude("1", "user", "one", 1) + &claude("2", "assistant", "two", 2)),
    );
    assert_eq!(t.scan().events, 2);
    let again = t.scan();
    assert_eq!((again.events, again.unchanged), (0, 1));
    let last = claude("4", "assistant", "four", 4);
    t.append("p/a.jsonl", &(claude("3", "user", "three", 3) + &last[..40]));
    let r = t.scan();
    assert_eq!((r.events, r.pending), (1, 1));
    assert!(t.one::<i64>("SELECT pending_bytes FROM source_file") > 0);
    t.append("p/a.jsonl", &last[40..]);
    assert_eq!(t.scan().events, 1);
    assert_eq!(t.texts(), ["one", "two", "three", "four"]);
    assert_eq!(t.one::<i64>("SELECT pending_bytes FROM source_file"), 0);
}

#[test]
fn rewritten_and_shorter_files_neither_duplicate_nor_lose_events() {
    let mut t = setup();
    let (a, b) = (claude("1", "user", "one", 1), claude("2", "assistant", "two", 2));
    t.write("p/a.jsonl", &(a.clone() + &b));
    t.scan();
    t.write("p/a.jsonl", &a);
    assert_eq!(t.scan().events, 0);
    // Same length, different content for ID 1: both versions are kept.
    t.write(
        "p/a.jsonl",
        &(claude("1", "user", "ONE", 1) + &b + &claude("3", "user", "three", 3)),
    );
    assert_eq!(t.scan().events, 2);
    assert_eq!(t.texts(), ["one", "two", "ONE", "three"]);
}

#[test]
fn a_bad_record_is_set_aside_and_the_source_is_untouched() {
    let mut t = setup();
    let text = claude("1", "user", "one", 1) + "{broken\n[1,2]\n" + &claude("2", "user", "two", 2);
    t.write("p/a.jsonl", &text);
    let r = t.scan();
    assert_eq!((r.events, r.quarantined, r.failed), (2, 2, 0));
    assert_eq!(fs::read_to_string(t.src.path().join("p/a.jsonl")).unwrap(), text);
}

#[test]
fn links_and_unapproved_folders_are_never_read() {
    let mut t = setup();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("x.jsonl"), claude("9", "user", "outside", 1)).unwrap();
    t.write("p/a.jsonl", &claude("1", "user", "inside", 1));
    std::os::unix::fs::symlink(outside.path().join("x.jsonl"), t.src.path().join("p/link.jsonl")).unwrap();
    std::os::unix::fs::symlink(outside.path(), t.src.path().join("dir")).unwrap();
    let p = ingest::preview(Provider::ClaudeCode, t.src.path()).unwrap();
    assert_eq!((p.files, p.skipped), (1, 1));
    t.scan();
    assert_eq!(t.texts(), ["inside"]);
    ingest::revoke(&mut t.v.db, 1, false).unwrap();
    let e = ingest::scan(&mut t.v.db, 1, &AtomicBool::new(false), |_, _| {}).unwrap_err();
    assert_eq!(e.code, Code::PermissionRequired);
}

#[test]
fn canceled_import_resumes() {
    let mut t = setup();
    for i in 0..5 {
        t.write(&format!("p/{i}.jsonl"), &claude("1", "user", &format!("t{i}"), 1));
    }
    let id = ingest::enable(&t.v.db, Provider::ClaudeCode, t.src.path()).unwrap();
    let stop = AtomicBool::new(false);
    let r = ingest::scan(&mut t.v.db, id, &stop, |i, _| stop.store(i == 2, Ordering::Relaxed)).unwrap();
    assert!(r.canceled && r.events < 5);
    t.scan();
    assert_eq!(t.one::<i64>("SELECT count(*) FROM event"), 5);
}

#[test]
fn removed_source_keeps_data_until_purged() {
    let mut t = setup();
    t.write("p/a.jsonl", &claude("1", "user", "kept", 1));
    t.scan();
    fs::remove_file(t.src.path().join("p/a.jsonl")).unwrap();
    t.scan();
    assert_eq!(t.one::<i64>("SELECT missing FROM source_file"), 1);
    assert_eq!(t.texts(), ["kept"]);
    ingest::revoke(&mut t.v.db, 1, true).unwrap();
    assert!(t.texts().is_empty());
    assert_eq!(t.one::<i64>("SELECT count(*) FROM event_fts WHERE event_fts MATCH 'kept'"), 0);
}

fn codex_lines() -> String {
    let l = |ty: &str, p: Value, s: u32| {
        json!({"timestamp": format!("2026-01-01T00:00:{s:02}Z"), "type": ty, "payload": p}).to_string() + "\n"
    };
    l(
        "session_meta",
        json!({"id": "x", "cwd": "/work/api", "cli_version": "0.106.0", "git": {"branch": "fix", "commit_hash": "abc"}}),
        0,
    ) + &l("event_msg", json!({"type": "user_message", "message": "Fix it"}), 1)
        + &l(
            "response_item",
            json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>x</environment_context>"}]}),
            1,
        )
        + &l(
            "response_item",
            json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Fix it"}]}),
            2,
        )
        + &l(
            "response_item",
            json!({"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"ls\"],\"workdir\":\"/work/web\"}"}),
            3,
        )
        + &l("response_item", json!({"type": "function_call_output", "output": "a.rs"}), 4)
        + &l(
            "event_msg",
            json!({"type": "token_count", "info": {"last_token_usage": {"input_tokens": 100, "cached_input_tokens": 40, "output_tokens": 5}}}),
            5,
        )
        + &l("response_item", json!({"type": "additional_tools", "tools": []}), 5)
        + &l("response_item", json!({"type": "hologram", "x": 1}), 6)
}

#[test]
fn codex_plain_then_compressed_is_one_conversation() {
    let mut t = setup();
    let name = "sessions/2026/01/01/rollout-2026-01-01T00-00-00-019b2ea4-aaaa-bbbb-cccc-58208e1f0000.jsonl";
    t.write(name, &codex_lines());
    let root = t.src.path().to_owned();
    assert_eq!(t.scan_as(Provider::Codex, &root).events, 6);
    let packed = zstd::encode_all(codex_lines().as_bytes(), 3).unwrap();
    fs::write(root.join(format!("{name}.zst")), packed).unwrap();
    fs::remove_file(root.join(name)).unwrap();
    let r = t.scan_as(Provider::Codex, &root);
    assert_eq!((r.events, r.failed), (0, 0));
    let row: (String, String, String, String, String) =
        t.v.db
            .query_row(
                "SELECT external_id, title, branch, revision, start_cwd FROM conversation",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
    assert_eq!(
        row,
        (
            "019b2ea4-aaaa-bbbb-cccc-58208e1f0000".into(),
            "Fix it".into(),
            "fix".into(),
            "abc".into(),
            "/work/api".into()
        )
    );
    assert_eq!(t.one::<i64>("SELECT count(*) FROM event WHERE kind='unknown'"), 1);
    assert_eq!(
        t.one::<i64>("SELECT count(*) FROM conversation_path WHERE path='/work/web'"),
        1
    );
    assert_eq!(t.one::<i64>("SELECT input FROM usage"), 100);
}

#[test]
fn chat_archive_keeps_branches_and_missing_attachments() {
    let mut t = setup();
    let msg = |role: &str, text: &str, at: f64| json!({"author": {"role": role}, "create_time": at, "content": {"parts": [text]}, "metadata": {}});
    let mut with_file = msg("assistant", "second answer", 3.0);
    with_file["metadata"] = json!({"attachments": [{"name": "a.pdf"}]});
    let export = json!([{"conversation_id": "c1", "title": "Branches", "mapping": {
        "root": {"message": null},
        "q": {"parent": "root", "message": msg("user", "question", 1.0)},
        "a1": {"parent": "q", "message": msg("assistant", "first answer", 2.0)},
        "a2": {"parent": "q", "message": with_file}}}, {"nonsense": true}]);
    let zip = t.src.path().join("export.zip");
    let mut z = zip::ZipWriter::new(fs::File::create(&zip).unwrap());
    let opt = zip::write::SimpleFileOptions::default();
    z.start_file("../../escape.txt", opt).unwrap();
    z.write_all(b"never written").unwrap();
    z.start_file("conversations.json", opt).unwrap();
    z.write_all(export.to_string().as_bytes()).unwrap();
    z.finish().unwrap();
    let r = t.scan_as(Provider::Chatgpt, &zip);
    assert_eq!((r.events, r.quarantined, r.failed), (4, 1, 0));
    assert_eq!(t.one::<i64>("SELECT count(*) FROM event WHERE parent_key='q'"), 2);
    assert_eq!(t.one::<i64>("SELECT count(*) FROM event WHERE kind='attachment'"), 1);
    assert_eq!(t.one::<String>("SELECT url FROM conversation"), "https://chatgpt.com/c/c1");
    assert!(!t.src.path().parent().unwrap().parent().unwrap().join("escape.txt").exists());
    // Reading the same export again adds nothing.
    t.v.db.execute("UPDATE source_file SET size=0", []).unwrap();
    assert_eq!(t.scan_as(Provider::Chatgpt, &zip).events, 0);
}

#[test]
fn subagent_history_links_to_its_parent() {
    let mut t = setup();
    t.write("p/main.jsonl", &claude("1", "user", "delegate", 1));
    t.write("p/main/subagents/agent-7.jsonl", &claude("1", "user", "search files", 1));
    t.scan();
    assert_eq!(
        t.one::<String>("SELECT external_id FROM conversation WHERE parent_external_id='main'"),
        "main/agent-7"
    );
}

#[test]
fn a_newer_parser_corrects_old_events_in_place() {
    let mut t = setup();
    t.write(
        "p/a.jsonl",
        &claude("1", "user", "<ide_opened_file>notes.md</ide_opened_file>real question", 1),
    );
    t.scan();
    assert_eq!(t.texts(), ["real question"]);
    t.v.db
        .execute_batch("UPDATE event SET text='badly parsed'; UPDATE source_file SET parser_version=0;")
        .unwrap();
    t.scan();
    assert_eq!(t.texts(), ["real question"]);
    let found = |w: &str| t.one::<i64>(&format!("SELECT count(*) FROM event_fts WHERE event_fts MATCH '{w}'"));
    assert_eq!((found("real"), found("badly")), (1, 0));
}

/// Found by using OpenPeak on its own history: messages typed while the agent worked were missing.
#[test]
fn messages_typed_while_the_agent_works_are_recovered_in_order() {
    let queued = |uuid: &str, extra: serde_json::Value| {
        let mut a = json!({"type": "queued_command", "commandMode": "prompt", "prompt": [{"type": "text", "text": uuid}]});
        a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        json!({"type": "attachment", "uuid": uuid, "timestamp": "2026-01-01T00:00:03Z", "attachment": a}).to_string() + "\n"
    };
    let mut t = setup();
    let log = [
        claude("first", "user", "first", 1),
        claude("edit", "user", "draft", 2),
        claude("edit", "user", "final", 2),
        queued("also do this", json!({"origin": {"kind": "human"}, "humanTurn": true})),
        queued("from an older version", json!({})),
        queued(
            "from another agent",
            json!({"origin": {"kind": "peer"}, "isMeta": true, "prompt": "from another agent"}),
        ),
        queued(
            "a notice",
            json!({"commandMode": "task-notification", "origin": {"kind": "task-notification"}}),
        ),
        claude("last", "assistant", "last", 4),
    ];
    t.write("p/a.jsonl", &log.concat());
    t.scan();
    let said = "SELECT group_concat(text, '|' ORDER BY id) FROM event WHERE kind='text'";
    let all = "first|draft|final|also do this|from an older version|last";
    assert_eq!(t.one::<String>(said), all);

    // An import made by the old parser, with a fact and an embedding that point at its last message.
    t.v.db
        .execute_batch(
            "DELETE FROM event WHERE key IN ('also do this', 'from an older version', 'from another agent', 'a notice');
             UPDATE source_file SET parser_version=1;
             INSERT INTO memory(id, kind, statement, extractor, created_at) VALUES (1, 'decision', 'x', 'user', 'now');
             INSERT INTO memory_evidence SELECT 1, id, 'last' FROM event WHERE key='last';
             INSERT INTO embedding SELECT id, 'm', x'00' FROM event WHERE key='last';",
        )
        .unwrap();
    t.scan();
    assert_eq!(t.one::<String>(said), all);
    for link in ["memory_evidence", "embedding"] {
        assert_eq!(
            t.one::<String>(&format!("SELECT key FROM event JOIN {link} ON event_id=id")),
            "last"
        );
    }
    let found = |w: &str| t.one::<i64>(&format!("SELECT count(*) FROM event_fts WHERE event_fts MATCH '{w}'"));
    assert_eq!((found("also"), found("last"), found("notice")), (1, 1, 0));
    t.v.db
        .execute_batch("INSERT INTO event_fts(event_fts, rank) VALUES ('integrity-check', 0)")
        .unwrap();
    assert_eq!(t.scan().unchanged, 1);
}

/// Copilot on the command line: only what the person typed is theirs, and only session logs are read.
#[test]
fn copilot_cli_sessions() {
    let mut t = setup();
    let line = |id: &str, kind: &str, data: serde_json::Value| {
        json!({"id": id, "type": kind, "timestamp": "2026-01-01T00:00:01Z", "data": data}).to_string() + "\n"
    };
    let helper =
        json!({"id": "h", "agentId": "a", "type": "assistant.message", "data": {"content": "helper words"}}).to_string() + "\n";
    let log = [
        line(
            "s",
            "session.start",
            json!({"copilotVersion": "1.2", "context": {"cwd": "/work/shop", "branch": "main"}}),
        ),
        line(
            "1",
            "user.message",
            json!({"content": "fix the cart", "parentAgentTaskId": "x"}),
        ),
        line("2", "user.message", json!({"content": "keep going", "source": "autopilot"})),
        line(
            "3",
            "assistant.message",
            json!({"content": "Fixed.", "reasoningText": "It was rounding"}),
        ),
        line(
            "4",
            "tool.execution_start",
            json!({"toolName": "edit", "arguments": {"path": "/work/shop/cart.js"}}),
        ),
        line("5", "tool.execution_complete", json!({"result": {"content": "ok"}})),
        line("6", "hook.start", json!({"input": {"prompt": "fix the cart"}})),
        helper,
    ];
    t.write("11111111-2222/events.jsonl", &log.concat());
    t.write(
        "11111111-2222/files/events.jsonl",
        &line("x", "user.message", json!({"content": "a file the agent made"})),
    );
    let root = t.src.path().to_owned();
    assert_eq!(t.scan_as(Provider::Copilot, &root).files, 1);
    let all = "SELECT group_concat(role || ':' || kind || ':' || text, '|' ORDER BY id) FROM event WHERE kind <> 'meta' AND kind NOT LIKE 'tool_u%'";
    assert_eq!(
        t.one::<String>(all),
        "user:text:fix the cart|assistant:thinking:It was rounding|assistant:text:Fixed.|tool:tool_result:ok|tool:tool_result:helper words"
    );
    assert_eq!(
        t.one::<String>("SELECT external_id || ' ' || title || ' ' || start_cwd || ' ' || branch FROM conversation"),
        "11111111-2222 fix the cart /work/shop main"
    );
}

/// Copilot Chat in VS Code keeps a log of edits. The result must be the chat as the editor shows it.
#[test]
fn copilot_chats_in_vscode() {
    let mut t = setup();
    let ask = |id: &str, text: &str, more: serde_json::Value| {
        let mut q = json!({"requestId": id, "timestamp": 1767225600000i64, "message": {"text": text}, "response": [],
            "result": {"metadata": {"value": "must not be kept"}}});
        q.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        q
    };
    let log = [
        json!({"kind": 0, "v": {"sessionId": "s", "requests": [ask("q1", "why is it slow", json!({}))]}}),
        json!({"kind": 2, "k": ["requests", 0, "response"], "v": [{"value": "Because of "}, {"value": "a draft"}]}),
        json!({"kind": 2, "k": ["requests", 0, "response"], "i": 1, "v": [
            {"kind": "inlineReference", "inlineReference": {"path": "/work/my shop/cart.js", "scheme": "file"}},
            {"value": "."},
            {"kind": "toolInvocationSerialized", "toolId": "run", "toolSpecificData": {"commandLine": {"original": "npm test"}}},
            {"kind": "textEditGroup", "uri": {"scheme": "file", "path": "/work/my shop/cart.js"}}]}),
        json!({"kind": 1, "k": ["requests", 0, "result", "metadata"], "v": {"value": "skipped"}}),
        json!({"kind": 1, "k": ["customTitle"], "v": "Slow cart"}),
        json!({"kind": 2, "k": ["requests"], "v": [ask("q2", "a terminal finished", json!({"isSystemInitiated": true}))]}),
    ];
    let text: String = log.iter().map(|l| format!("{l}\n")).collect();
    let file = "workspaceStorage/abc/chatSessions/s.jsonl";
    t.write(file, &(text + "{\"kind\": 2, \"k\": [\"req"));
    t.write(
        "workspaceStorage/abc/workspace.json",
        r#"{"folder": "file:///work/my%20shop"}"#,
    );
    t.write("workspaceStorage/abc/other/secrets.json", "{}");
    t.write(
        "globalStorage/emptyWindowChatSessions/e.json",
        &json!({"requests": [ask("q3", "old format", json!({}))]}).to_string(),
    );
    t.write("globalStorage/emptyWindowChatSessions/none.json", r#"{"requests": []}"#);
    t.write(
        "workspaceStorage/abc/chatSessions/damaged.jsonl",
        r#"{"kind": 1, "k": ["customTitle"], "v": "no start"}"#,
    );
    let root = t.src.path().to_owned();
    let r = t.scan_as(Provider::CopilotVscode, &root);
    assert_eq!((r.files, r.failed, r.quarantined), (4, 0, 1));
    let all = "SELECT group_concat(text, '|' ORDER BY e.id) FROM event e JOIN conversation c ON c.id=conversation_id WHERE external_id='s' AND kind <> 'meta'";
    assert_eq!(t.one::<String>(all), "why is it slow|Because of cart.js.|npm test");
    assert_eq!(
        t.one::<String>("SELECT title || ' ' || start_cwd || ' ' || last_at FROM conversation WHERE external_id='s'"),
        "Slow cart /work/my shop 2026-01-01T00:00:00.000Z"
    );
    assert_eq!(t.one::<i64>("SELECT count(*) FROM conversation"), 2);

    // The chat goes on: the last message grows and nothing is repeated.
    let more = json!({"kind": 2, "k": ["requests", 0, "response"], "v": [{"value": "Fixed"}]});
    let log: String = log.iter().chain([&more]).map(|l| format!("{l}\n")).collect();
    t.write(file, &log);
    t.scan_as(Provider::CopilotVscode, &root);
    assert_eq!(t.one::<String>(all), "why is it slow|Because of cart.js.|npm test|Fixed");
}

/// An app opened from the Finder has a short PATH, and an editor without chats has no history.
#[test]
fn agents_are_found_where_version_managers_put_them() {
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".nvm/versions/node/v20.0.0/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("codex"), "").unwrap();
    fs::set_permissions(bin.join("codex"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    fs::create_dir_all(home.path().join("Library/Application Support/Code/User/workspaceStorage/a")).unwrap();
    let agents = ingest::detect(home.path(), "/usr/bin");
    let find = |n: &str| agents.iter().find(|a| a.name == n).unwrap();
    assert!(find("Codex").program.is_some() && find("Codex").history.is_none());
    assert!(find("GitHub Copilot in VS Code").history.is_none());
}

/// Cursor writes no IDs and few times, and keeps only a shortened folder name.
#[test]
fn cursor_transcripts() {
    let mut t = setup();
    let work = tempfile::tempdir().unwrap();
    let shop = work.path().canonicalize().unwrap().join("my shop.app");
    fs::create_dir(&shop).unwrap();
    let slug = |p: &Path| {
        let p = p.to_str().unwrap().split(|c: char| !c.is_ascii_alphanumeric());
        p.filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-")
    };
    let say = |role: &str, content: Value| json!({"role": role, "message": {"content": content}}).to_string() + "\n";
    let text = |t: &str| json!([{"type": "text", "text": t}]);
    let log = say(
        "user",
        text(
            "<timestamp>Thursday, Dec 24, 2026, 9:05 PM (UTC-5)</timestamp>\n<attached_files>secret noise</attached_files>\n<user_query>\nfix the cart\n</user_query>",
        ),
    ) + &say(
        "assistant",
        json!([{"type": "text", "text": "Looking.\n\n[REDACTED]"}, {"type": "tool_use", "name": "Read", "input": {"path": shop.join("cart.js")}}]),
    ) + &say("assistant", text("[REDACTED]"))
        + &say("user", text("continue"))
        + &say("user", text("continue"))
        + "{\"type\":\"turn_ended\",\"status\":\"success\"}\n";
    let chat = format!("projects/{}/agent-transcripts/c1/c1.jsonl", slug(&shop));
    t.write(&chat, &log);
    t.write(
        &format!("projects/{}/agent-transcripts/c1/subagents/h1.jsonl", slug(&shop)),
        &say("user", text("look around")),
    );
    t.write(
        "projects/12345/agent-transcripts/c2/c2.jsonl",
        &say("user", text("no folder open")),
    );
    t.write("projects/12345/canvases/other.jsonl", "{}");
    t.write("chats/hash/c2/store.db", "");
    let root = t.src.path().to_owned();
    let r = t.scan_as(Provider::Cursor, &root);
    assert_eq!((r.files, r.failed, r.quarantined), (3, 0, 0));
    let all = "SELECT group_concat(text, '|' ORDER BY e.id) FROM event e JOIN conversation c ON c.id=conversation_id WHERE external_id='c1' AND kind='text'";
    assert_eq!(t.one::<String>(all), "fix the cart|Looking.|continue|continue");
    let c1 = "FROM conversation WHERE external_id='c1'";
    assert_eq!(
        t.one::<String>(&format!("SELECT title || ' ' || start_cwd || ' ' || started_at {c1}")),
        format!("fix the cart {} 2026-12-25T02:05:00.000Z", shop.display())
    );
    assert_eq!(
        t.one::<String>("SELECT parent_external_id FROM conversation WHERE external_id='c1/h1'"),
        "c1"
    );
    let c2 = "FROM conversation WHERE external_id='c2'";
    assert!(t.one::<bool>(&format!(
        "SELECT start_cwd IS NULL AND started_at IS NULL AND last_at IS NOT NULL {c2}"
    )));
    // Only a chat that Cursor's own command keeps can be reopened by it.
    let problems = |id: &str| {
        let id = t.one(&format!("SELECT id FROM conversation WHERE external_id='{id}'"));
        openpeak_core::handoff::resume(&t.v.db, id).unwrap().problems.join(" ")
    };
    assert!(problems("c1").contains("held in the Cursor editor"));
    assert!(!problems("c2").contains("held in the Cursor editor"));

    t.append(&chat, &say("assistant", text("Done")));
    assert_eq!(t.scan_as(Provider::Cursor, &root).events, 1);

    // Two folders fit the shortened name: use neither.
    fs::create_dir(work.path().join("my-shop-app")).unwrap();
    t.write(
        &format!("projects/{}/agent-transcripts/c3/c3.jsonl", slug(&shop)),
        &say("user", text("which one")),
    );
    t.scan_as(Provider::Cursor, &root);
    assert!(t.one::<bool>("SELECT start_cwd IS NULL FROM conversation WHERE external_id='c3'"));
}

/// Gemini writes a message again as it grows, and a file for every start even if nothing is said.
#[test]
fn gemini_cli_sessions() {
    let mut t = setup();
    let msg = |id: &str, kind: &str, content: Value| json!({"id": id, "type": kind, "timestamp": "2026-01-01T00:00:00Z", "content": content});
    let context = msg("m0", "user", json!([{"text": "<session_context>Today is…"}]));
    let start = json!({"sessionId": "11-22", "projectHash": "x", "startTime": "2026-01-01T00:00:00Z", "kind": "main"});
    let mut answer = msg("m2", "gemini", json!("It rounds"));
    let draft = answer.clone();
    answer["content"] = json!("It rounds twice.");
    answer["thoughts"] = json!([{"subject": "Rounding", "description": "Check tax"}]);
    answer["model"] = json!("gemini-3");
    answer["tokens"] = json!({"input": 100, "output": 5, "cached": 40, "thoughts": 7, "total": 112});
    answer["toolCalls"] = json!([{"id": "t", "name": "read_file", "args": {"file_path": "/work/shop/tax.js"},
        "result": [{"functionResponse": {"response": {"output": "round(x)"}}}]}]);
    let mut asked = msg("m1", "user", json!([{"text": "why @tax.js\n--- file text ---"}]));
    asked["displayContent"] = json!([{"text": "why @tax.js"}]);
    let lines = |l: &[Value]| l.iter().map(|l| format!("{l}\n")).collect::<String>();
    let log = [
        start.clone(),
        json!({"$set": {"messages": [context.clone()], "lastUpdated": "x"}}),
        asked,
        draft,
        answer,
        json!({"$rewindTo": "m2"}),
        json!({"$set": {"summary": "Tax rounding"}}),
    ];
    t.write("tmp/shop/chats/session-1.jsonl", &(lines(&log) + "{\"id\": \"m3\", \"ty"));
    t.write(
        "tmp/shop/chats/session-2.jsonl",
        &lines(&[start, json!({"$set": {"messages": [context]}})]),
    );
    t.write(
        "tmp/shop/chats/11-22/helper.jsonl",
        &lines(&[
            json!({"sessionId": "helper", "kind": "subagent"}),
            msg("h", "user", json!("look")),
        ]),
    );
    let old = json!({"sessionId": "old", "messages": [msg("o", "user", json!("older format"))]});
    t.write("tmp/shop/chats/session-0.json", &serde_json::to_string_pretty(&old).unwrap());
    t.write("tmp/shop/chats/session-bad.jsonl", "{\"id\": nonsense}\n7\n");
    t.write("tmp/shop/.project_root", "/work/shop");
    t.write("oauth_creds.json", "{}");
    t.write("tmp/shop/logs.json", "[]");
    let root = t.src.path().to_owned();
    let r = t.scan_as(Provider::GeminiCli, &root);
    assert_eq!((r.files, r.failed, r.quarantined), (5, 0, 1));
    let all = "SELECT group_concat(kind || ' ' || text, '|' ORDER BY e.id) FROM event e JOIN conversation c ON c.id=conversation_id WHERE external_id='11-22' AND kind<>'meta'";
    assert_eq!(
        t.one::<String>(all),
        "text why @tax.js|thinking Rounding\nCheck tax|text It rounds twice.|tool_use {\"file_path\":\"/work/shop/tax.js\"}|tool_result round(x)"
    );
    assert_eq!(
        t.one::<String>("SELECT title || ' ' || start_cwd FROM conversation WHERE external_id='11-22'"),
        "Tax rounding /work/shop"
    );
    assert_eq!(
        t.one::<String>("SELECT input || ' ' || cached || ' ' || output FROM usage"),
        "100 40 12"
    );
    // The empty start is not a conversation.
    assert_eq!(
        t.one::<String>("SELECT group_concat(external_id || ':' || coalesce(parent_external_id, ''), ' ' ORDER BY external_id) FROM conversation"),
        "11-22: helper:11-22 old:"
    );
}

/// OpenCode's database is read while OpenCode may have it open, and is never changed.
#[test]
fn opencode_sessions() {
    let mut t = setup();
    let path = t.src.path().join("opencode.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=wal;
         CREATE TABLE session_v2 (id TEXT, parent_id TEXT, title TEXT, directory TEXT, version TEXT, time_created INT, time_updated INT);
         CREATE TABLE session_message (id TEXT, session_id TEXT, type TEXT, seq INT, time_created INT, time_updated INT, data TEXT);
         CREATE TABLE session_part (message_id TEXT, session_id TEXT, ordinal INT, time_updated INT, data TEXT);
         INSERT INTO session_v2 VALUES ('ses_1', NULL, 'Cart totals', '/work/shop', '1.9', 1767225600000, 1767225600000),
           ('ses_2', 'ses_1', 'New session - 2026', '/work/shop', '1.9', 1767225600000, 1767225600000);",
    )
    .unwrap();
    let say = |id: &str, session: &str, kind: &str, seq: i64, data: Value, parts: &[Value]| {
        let at = 1767225600000 + seq * 1000;
        db.execute(
            "INSERT INTO session_message VALUES (?1,?2,?3,?4,?5,?5,?6)",
            (id, session, kind, seq, at, data.to_string()),
        )
        .unwrap();
        for (i, p) in parts.iter().enumerate() {
            db.execute(
                "INSERT INTO session_part VALUES (?,?,?,?,?)",
                (id, session, i as i64, at, p.to_string()),
            )
            .unwrap();
        }
    };
    say("m1", "ses_1", "user", 1, json!({"text": "totals are wrong"}), &[]);
    let tokens = json!({"input": 10, "output": 3, "reasoning": 2, "cache": {"read": 50, "write": 5}});
    say(
        "m2",
        "ses_1",
        "assistant",
        2,
        json!({"model": {"id": "m"}, "tokens": tokens}),
        &[
            json!({"type": "reasoning", "text": "hm"}),
            json!({"type": "tool", "name": "read", "state": {"input": {"path": "/work/shop/a.js"}, "content": [{"type": "text", "text": "code"}]}}),
            json!({"type": "text", "text": "Fixed."}),
        ],
    );
    say("m3", "ses_2", "user", 1, json!({"text": "helper task"}), &[]);
    t.write("snapshot/opencode.db", "someone's code");
    let root = t.src.path().to_owned();
    let before = fs::read(&path).unwrap();
    let r = t.scan_as(Provider::OpenCode, &root);
    assert_eq!((r.files, r.failed, r.quarantined, r.events), (1, 0, 0, 6));
    let all = "SELECT group_concat(kind || ' ' || text, '|' ORDER BY e.id) FROM event e JOIN conversation c ON c.id=conversation_id WHERE external_id='ses_1'";
    let first = "text totals are wrong|thinking hm|tool_use {\"path\":\"/work/shop/a.js\"}|tool_result code|text Fixed.";
    assert_eq!(t.one::<String>(all), first);
    assert_eq!(
        t.one::<String>("SELECT group_concat(title || ' ' || start_cwd, '|' ORDER BY external_id) FROM conversation"),
        "Cart totals /work/shop|helper task /work/shop"
    );
    assert_eq!(
        t.one::<String>("SELECT input || ' ' || cached || ' ' || output FROM usage"),
        "65 50 5"
    );

    // New messages are only in the log until OpenCode closes.
    assert_eq!(t.scan_as(Provider::OpenCode, &root).unchanged, 1);
    say("m4", "ses_1", "user", 3, json!({"text": "thanks"}), &[]);
    assert_eq!(t.scan_as(Provider::OpenCode, &root).events, 1);
    assert_eq!(t.one::<String>(all), format!("{first}|text thanks"));
    assert_eq!(fs::read(&path).unwrap(), before);

    // Closed: reading leaves no files behind.
    drop(db);
    let names = || {
        fs::read_dir(&root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect::<Vec<_>>()
    };
    let closed = names();
    assert_eq!(closed.len(), 2);
    assert_eq!(t.scan_as(Provider::OpenCode, &root).events, 0);
    assert_eq!(names(), closed);

    // A layout this version does not know is reported, not guessed.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE session_v2 RENAME TO session_v3").unwrap();
    drop(db);
    let r = t.scan_as(Provider::OpenCode, &root);
    assert_eq!((r.quarantined, r.failed), (1, 0));
    assert_eq!(t.one::<i64>("SELECT count(*) FROM conversation"), 2);
}
