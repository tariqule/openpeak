//! T-S05: who may talk to the service, and what bad input does.
use std::{
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    time::Duration,
};

use openpeak_core::error::Code;
use openpeak_daemon::{Client, serve};
use serde_json::{Value, json};

fn raw(home: &std::path::Path, bytes: &[u8]) -> String {
    let mut s = UnixStream::connect(home.join("run/openpeak.sock")).unwrap();
    let _ = s.write_all(bytes);
    let _ = s.shutdown(std::net::Shutdown::Write);
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn only_authorized_well_formed_requests_work_and_idle_service_exits() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().to_owned();
    let service = tokio::spawn(serve(home.clone(), Duration::from_secs(2)));
    tokio::task::spawn_blocking(move || {
        let mut c = (0..100)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(20));
                Client::connect(&home).ok()
            })
            .unwrap();
        for f in ["run", "run/token"] {
            assert_eq!(std::fs::metadata(home.join(f)).unwrap().permissions().mode() & 0o077, 0);
        }
        assert!(c.call("status", Value::Null).unwrap()["workspace"].is_null());
        assert_eq!(c.call("search", json!({"query": "x"})).unwrap_err().code, Code::Locked);
        assert_eq!(
            c.call("shell.run", json!({"argv": ["id"]})).unwrap_err().code,
            Code::UnsupportedCapability
        );

        let forged = json!({"api": 1, "token": "0".repeat(64), "method": "status"}).to_string() + "\n";
        assert!(raw(&home, forged.as_bytes()).contains("UNAUTHORIZED"));
        assert!(raw(&home, b"{nope\n").contains("INVALID_INPUT"));
        let _ = raw(&home, &vec![b'a'; 2 * 1024 * 1024]);
        // A second service must not take over the first one's socket.
        let rt = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(
            rt.block_on(serve(home.clone(), Duration::from_secs(1))).unwrap_err().code,
            Code::Conflict
        );

        c.call("workspace.create", json!({"name": "W", "passphrase": "long enough phrase"}))
            .unwrap();
        assert_eq!(c.call("search", json!({"query": "x"})).unwrap()["hits"], json!([]));
        c.call("workspace.lock", Value::Null).unwrap();
        assert_eq!(c.call("project.list", Value::Null).unwrap_err().code, Code::Locked);
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(8), service)
        .await
        .expect("exits when idle")
        .unwrap()
        .unwrap();
    assert!(!dir.path().join("run/token").exists());
}
