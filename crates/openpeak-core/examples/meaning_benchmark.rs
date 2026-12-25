//! T-N02: speed of search by meaning on 10,000 generated conversations with 100,000 embedded messages.
//! Run: cargo run --release -p openpeak-core --example meaning_benchmark -- 1024
use std::time::Instant;

use openpeak_core::{
    search::{self, Filter},
    vault::Vault,
};

fn main() {
    let size: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(1024);
    let dir = tempfile::tempdir().unwrap();
    let mut v = Vault::create(dir.path(), "B", Some("benchmark phrase")).unwrap();
    let mut seed = 42u64;
    let mut vector = || -> Vec<u8> {
        (0..size)
            .flat_map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                ((seed % 2001) as f32 / 1000.0 - 1.0).to_le_bytes()
            })
            .collect()
    };
    let tx = v.db.transaction().unwrap();
    tx.execute(
        "INSERT INTO source(id, provider, root, consent_at) VALUES (1, 'claude_code', '/x', '')",
        [],
    )
    .unwrap();
    for c in 0..10_000 {
        tx.execute(
            "INSERT INTO conversation(id, source_id, provider, external_id) VALUES (?1, 1, 'claude_code', ?1)",
            [c],
        )
        .unwrap();
        for m in 0..10 {
            let id = c * 10 + m;
            let sql = "INSERT INTO event(id, conversation_id, key, role, kind, text, source_offset) VALUES (?1, ?2, ?1, 'user', 'text', 'word' || ?1, 0)";
            tx.execute(sql, [id, c]).unwrap();
            tx.execute("INSERT INTO embedding VALUES (?, 'm', ?)", (id, vector()))
                .unwrap();
        }
    }
    tx.commit().unwrap();
    let mut time = |label: &str, run: &mut dyn FnMut(Vec<u8>, i64)| {
        let mut ms: Vec<f64> = (0..20)
            .map(|i| {
                let v = vector();
                let t = Instant::now();
                run(v, i);
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("{size} numbers, {label}: p50 {:.0} ms, p95 {:.0} ms", ms[9], ms[18]);
    };
    time("search", &mut |v1, i| {
        let f = Filter {
            query: format!("word{i} other"),
            vector: Some(("m".into(), v1)),
            ..Default::default()
        };
        search::search(&v.db, &f).unwrap();
    });
    time("similar conversations", &mut |_, i| {
        search::similar(&v.db, i * 100).unwrap();
    });
}
