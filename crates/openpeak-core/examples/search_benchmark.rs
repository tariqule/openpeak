//! T-N02: search speed on 10,000 generated conversations with 100,000 messages.
//! Run: cargo run --release -p openpeak-core --example search_benchmark
use std::{fmt::Write, fs, time::Instant};

use openpeak_core::{api::Engine, resource::Monitor};
use serde_json::{Value, json};

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = 42u64;
    let mut next = |n: usize| -> usize {
        // A fixed generator, so every run tests the same data.
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let vocab: Vec<String> = (0..5000)
        .map(|i| {
            format!(
                "{}{}",
                ["pay", "cart", "auth", "deploy", "cache", "render", "queue", "index"][i % 8],
                i
            )
        })
        .collect();
    for s in 0..10_000 {
        let d = dir.path().join(format!("h/{}", s % 50));
        fs::create_dir_all(&d).unwrap();
        let mut f = String::new();
        for m in 0..10 {
            let role = if m % 2 == 0 { "user" } else { "assistant" };
            // Squaring makes some words common and most rare, as in real text.
            let mut text: Vec<&str> = (0..40).map(|_| vocab[next(5000) * next(5000) / 5000].as_str()).collect();
            let marker = format!("marker{s}x");
            if m == 4 {
                text.push(&marker);
            }
            let line = json!({"type": role, "uuid": format!("{s}-{m}"), "cwd": "/w", "timestamp": "2026-01-01T00:00:00Z", "message": {"role": role, "content": text.join(" ")}});
            writeln!(f, "{line}").unwrap();
        }
        fs::write(d.join(format!("s{s}.jsonl")), f).unwrap();
    }
    let e = Engine::new(dir.path().join("home")).unwrap();
    e.call("workspace.create", json!({"name": "B", "passphrase": "benchmark phrase"}))
        .unwrap();
    e.call(
        "source.enable",
        json!({"provider": "claude_code", "path": dir.path().join("h")}),
    )
    .unwrap();
    let t = Instant::now();
    e.call("scan.start", Value::Null).unwrap();
    while e.call("scan.status", Value::Null).unwrap()["running"] == true {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    println!("import: {:.1} s", t.elapsed().as_secs_f64());
    let run = |label: &str, q: &mut dyn FnMut(usize) -> (String, Option<String>)| {
        let (mut ms, mut found) = (vec![], 0);
        for i in 0..100 {
            let (query, want) = q(i);
            let t = Instant::now();
            let r = e.call("search", json!({"query": query})).unwrap();
            ms.push(t.elapsed().as_secs_f64() * 1000.0);
            let hit = r["hits"][0]["snippet"].as_str().unwrap_or("");
            found += usize::from(want.is_none_or(|w| hit.replace(['\u{1}', '\u{2}'], "").contains(&w)));
        }
        ms.sort_by(f64::total_cmp);
        println!(
            "{label}: p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms, right answer {found}/100",
            ms[49], ms[94], ms[99]
        );
    };
    run("one exact match", &mut |i| {
        (format!("marker{}x", i * 97), Some(format!("marker{}x", i * 97)))
    });
    run("two words", &mut |i| (format!("{} {}", vocab[i * 3], vocab[i * 7 + 1]), None));
    run("most common word", &mut |_| (vocab[0].clone(), None));
    println!(
        "process memory: {} MB",
        Monitor::new().unwrap().snapshot().openpeak_memory.unwrap_or(0) / 1048576
    );
}
