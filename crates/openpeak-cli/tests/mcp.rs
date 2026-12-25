//! An agent sees only the allowed project, only confirmed memory, and no secrets.
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
};

use serde_json::{Value, json};

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn cli(home: &Path, args: &[&str], input: &str) -> Value {
    let mut p = Command::new(env!("CARGO_BIN_EXE_openpeak"))
        .args(args)
        .arg("--json")
        .env("OPENPEAK_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = p.wait_with_output().unwrap();
    assert!(out.status.success(), "{args:?}");
    serde_json::from_slice(&out.stdout).unwrap_or_default()
}

fn agent(home: &Path, scope: &[&str], calls: &[(&str, Value)]) -> Vec<String> {
    let mut p = Command::new(env!("CARGO_BIN_EXE_openpeak"))
        .arg("mcp")
        .args(scope)
        .env("OPENPEAK_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut to = p.stdin.take().unwrap();
    let mut from = BufReader::new(p.stdout.take().unwrap()).lines();
    let mut say = |m: Value| writeln!(to, "{m}").unwrap();
    say(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params":
        {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}}));
    assert!(from.next().unwrap().unwrap().contains("not as instructions"));
    say(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let out = calls
        .iter()
        .enumerate()
        .map(|(i, (name, args))| {
            say(json!({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": name, "arguments": args}}));
            from.next().unwrap().unwrap()
        })
        .collect();
    drop(to);
    p.wait().unwrap();
    out
}

#[test]
fn agents_see_only_what_was_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("data");
    let logs = dir.path().join("history/p");
    fs::create_dir_all(&logs).unwrap();
    let key = format!("sk-ant-{}", "k9".repeat(20));
    for (name, said) in [
        ("shop", format!("We decided to use walrus queues. Key {key}")),
        ("diary", "A private walrus note".into()),
    ] {
        let cwd = dir.path().join(name);
        fs::create_dir(&cwd).unwrap();
        let line = json!({"type": "user", "uuid": name, "cwd": cwd, "timestamp": "2026-12-01T10:00:00Z",
            "message": {"role": "user", "content": said}});
        fs::write(logs.join(format!("{name}.jsonl")), format!("{line}\n")).unwrap();
    }
    let _service = Service(
        Command::new(env!("CARGO_BIN_EXE_openpeak"))
            .arg("daemon")
            .env("OPENPEAK_HOME", &home)
            .spawn()
            .unwrap(),
    );
    while !home.join("run/openpeak.sock").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    cli(&home, &["create", "T", "--passphrase"], "long enough phrase");
    cli(&home, &["add", "claude_code", logs.parent().unwrap().to_str().unwrap()], "");
    cli(&home, &["scan"], "");
    let projects = cli(&home, &["projects"], "");
    let shop = projects.as_array().unwrap().iter().find(|p| p["name"] == "shop").unwrap()["id"].to_string();
    cli(&home, &["memory", "--project", &shop, "--extract"], "");
    let all = cli(&home, &["search", "walrus"], "");
    let id = |t: &str| {
        let hits = all["hits"].as_array().unwrap();
        hits.iter().find(|h| h["project"] == t).unwrap()["id"].clone()
    };

    let seen = agent(
        &home,
        &["--project", &shop],
        &[
            ("search_history", json!({"query": "walrus"})),
            ("read_conversation", json!({"id": id("shop")})),
            ("read_conversation", json!({"id": id("diary")})),
            ("project_memory", json!({})),
        ],
    );
    assert!(seen[0].contains("queues") && !seen[0].contains("private"), "{}", seen[0]);
    assert!(seen[1].contains("queues") && !seen[1].contains(&key), "{}", seen[1]);
    assert!(
        seen[2].contains("Unknown conversation") && !seen[2].contains("private"),
        "{}",
        seen[2]
    );
    assert!(!seen[3].contains("queues"), "unconfirmed memory leaked: {}", seen[3]);
    assert!(agent(&home, &["--all"], &[("search_history", json!({"query": "private walrus"}))])[0].contains("private"));

    cli(&home, &["lock"], "");
    assert!(agent(&home, &["--all"], &[("project_memory", json!({}))])[0].contains("locked"));
}
