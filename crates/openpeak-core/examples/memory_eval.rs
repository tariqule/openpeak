//! Scores local intelligence on labeled conversations, through the real import code.
//! cargo run --release --example memory_eval -- crates/openpeak-core/tests/data/dev.json [--show] [--half odd|even]
//!   [--home <folder that holds models/>] [--chat <model id>] [--embed <model id>]
//! Without --chat, the keyword rules are scored.
use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

use openpeak_core::{
    agents, infer, ingest, memory,
    model::Runtime,
    organize,
    search::{self, Filter},
    vault::Vault,
};
use serde_json::{Value, json};

fn words(t: &str) -> HashSet<String> {
    t.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let mut data: Value = serde_json::from_slice(&fs::read(&args[0]).unwrap()).unwrap();
    // Exercise redaction with a generated dummy value, never a stored credential.
    let dummy = format!("ghp_{}", "fake".repeat(9));
    for chat in data["conversations"].as_array_mut().unwrap() {
        for message in chat["messages"].as_array_mut().unwrap() {
            if let Some(text) = message["text"].as_str().filter(|t| t.contains("[SYNTHETIC_GITHUB_TOKEN]")) {
                message["text"] = json!(text.replace("[SYNTHETIC_GITHUB_TOKEN]", &dummy));
            }
        }
    }
    let show = args.iter().any(|a| a == "--show");
    let half = option("--half").map(|h| u32::from(h == "odd"));
    let mine = |id: &str| half.is_none_or(|h| id[1..3].parse::<u32>().unwrap() % 2 == h);
    // Search is scored with every conversation present; the rest only on the chosen half.
    let all = data["conversations"].clone();
    if let Some(only) = option("--only") {
        data["conversations"]
            .as_array_mut()
            .unwrap()
            .retain(|c| only.split(',').any(|o| c["id"] == o));
    } else if option("--embed").is_none() {
        data["conversations"]
            .as_array_mut()
            .unwrap()
            .retain(|c| mine(c["id"].as_str().unwrap()));
    }
    let runtime = Runtime::new(std::path::Path::new(&option("--home").unwrap_or_default()));
    let config = infer::Config {
        url: infer::BUILT_IN.into(),
        embed_model: option("--embed"),
        chat_model: option("--chat"),
    };
    let home = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    for (n, c) in data["conversations"].as_array().unwrap().iter().enumerate() {
        let id = c["id"].as_str().unwrap();
        let log: String = (c["messages"].as_array().unwrap().iter().enumerate())
            .map(|(i, m)| {
                json!({"type": m["role"], "uuid": format!("{id}-{i}"), "cwd": format!("/work/{}", c["project"].as_str().unwrap()),
                    "timestamp": format!("2026-{:02}-{:02}T10:00:{i:02}Z", 1 + n / 28, 1 + n % 28), "message": {"role": m["role"], "content": m["text"]}})
                .to_string()
                    + "\n"
            })
            .collect();
        fs::write(src.path().join(format!("{id}.jsonl")), log).unwrap();
    }
    let mut v = Vault::create(home.path(), "Eval", Some("evaluation only")).unwrap();
    let s = ingest::enable(&v.db, ingest::Provider::ClaudeCode, src.path()).unwrap();
    ingest::scan(&mut v.db, s, &Default::default(), |_, _| {}).unwrap();
    organize::organize(&mut v.db).unwrap();
    let projects: Vec<i64> = (v.db.prepare("SELECT id FROM project").unwrap())
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let start = std::time::Instant::now();
    let stop = Default::default();
    if let Some(id) = &config.embed_model {
        let t = infer::Target::new(&runtime, &config, id, None).unwrap();
        println!("loaded in {:.1?}", start.elapsed());
        let n = infer::index(&mut v.db, &t, &stop, |_, _| true).unwrap();
        println!("embedded {n} messages in {:.1?}", start.elapsed());
        find(&v.db, &runtime, &config, &data, &mine);
        alike(&v.db, &data, &mine);
        for q in [
            "banana bread recipe",
            "who won the football match",
            "best holiday beaches in spain",
            "tax advice for my grandmother",
        ] {
            let vector = infer::embed_query(&runtime, &config, None, q).unwrap();
            let f = Filter {
                query: q.into(),
                vector: Some(vector.clone()),
                ..Default::default()
            };
            let near: f64 = (v.db.query_row(
                "SELECT min(vec_distance_cosine(vector, ?)) FROM embedding",
                [&vector.1],
                |r| r.get(0),
            ))
            .unwrap();
            println!(
                "unrelated query: {} hits, nearest message at {near:.2}",
                search::search(&v.db, &f).unwrap().hits.len()
            );
        }
        return;
    }
    if let Some(id) = &config.chat_model {
        for c in agents::pending(&v.db, None).unwrap().into_iter().rev() {
            let t = infer::Target::new(&runtime, &config, id, None).unwrap();
            agents::study(&mut v.db, &t, c, &stop).unwrap();
        }
    } else {
        for p in projects {
            memory::extract(&mut v.db, p).unwrap();
        }
    }
    let took = start.elapsed();
    let right = (data["conversations"].as_array().unwrap().iter())
        .filter(|c| {
            let sql = "SELECT category FROM conversation WHERE external_id=?";
            let got: Option<String> = v.db.query_row(sql, [c["id"].as_str()], |r| r.get(0)).unwrap();
            got.as_deref() == c["category"].as_str()
        })
        .count();
    println!("category right {right}/{}", data["conversations"].as_array().unwrap().len());
    conflicts(&v.db, &data, &all);

    // A suggestion counts if it cites the labeled message and shares at least half of the shorter quote's words.
    let mut gold: Vec<(String, &str, HashSet<String>, bool, bool)> = vec![];
    for c in data["conversations"].as_array().unwrap() {
        for g in c["gold"].as_array().unwrap() {
            let key = format!("{}-{}", c["id"].as_str().unwrap(), g["message"]);
            gold.push((
                key,
                g["kind"].as_str().unwrap(),
                words(g["quote"].as_str().unwrap()),
                false,
                false,
            ));
        }
    }
    let (mut good, mut bad, mut quoted) = (0, 0, 0);
    let found = (v.db.prepare(
        "SELECT m.kind, m.statement, x.quote, e.key, e.text FROM memory m JOIN memory_evidence x ON x.memory_id=m.id JOIN event e ON e.id=x.event_id ORDER BY m.id",
    ))
    .unwrap()
    .query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect::<Vec<_>>();
    for (kind, statement, quote, key, text) in &found {
        quoted += usize::from(text.contains(quote.as_str()));
        let q = words(quote);
        let hit = gold
            .iter_mut()
            .filter(|g| g.0 == *key)
            .max_by_key(|g| g.2.intersection(&q).count() * 100 / g.2.len());
        let hit = hit.filter(|g| g.2.intersection(&q).count() * 2 >= g.2.len().min(q.len()));
        let ok = hit.is_some();
        if let Some(g) = hit {
            g.3 = true;
            g.4 |= g.1 == kind;
        }
        good += usize::from(ok);
        bad += usize::from(!ok);
        if show {
            println!("{} {key} [{kind}] {statement} <= {quote}", if ok { "ok " } else { "BAD" });
        }
    }
    if show {
        for g in gold.iter().filter(|g| !g.3) {
            println!("miss {} [{}]", g.0, g.1);
        }
    }
    let n = gold.iter().filter(|g| g.3).count();
    let p = good as f64 / (good + bad).max(1) as f64;
    let r = n as f64 / gold.len() as f64;
    let mut kinds: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for g in &gold {
        let k = kinds.entry(g.1).or_default();
        k.0 += usize::from(g.3);
        k.1 += 1;
    }
    println!(
        "suggested {} | precision {p:.2} | recall {r:.2} ({n}/{}) | F1 {:.2} | right type {}/{n} | exact quote {quoted}/{} | {took:.1?}",
        good + bad,
        gold.len(),
        2.0 * p * r / (p + r).max(1e-9),
        gold.iter().filter(|g| g.4).count(),
        found.len(),
    );
    println!("found by type {kinds:?}");
}

/// Pairs of labeled facts where the later reverses the earlier: how many of those whose notes were both found are linked.
fn conflicts(db: &rusqlite::Connection, data: &Value, all: &Value) {
    let label = |r: &str| {
        let (c, n) = r.split_once(':').unwrap();
        let c = all.as_array().unwrap().iter().find(|x| x["id"] == c).unwrap();
        format!(
            "{}-{}",
            c["id"].as_str().unwrap(),
            c["gold"][n.parse::<usize>().unwrap()]["message"]
        )
    };
    let wanted: Vec<(String, String)> = (data["conflicts"].as_array().unwrap().iter())
        .map(|p| (label(p[0].as_str().unwrap()), label(p[1].as_str().unwrap())))
        .collect();
    let of = "SELECT group_concat(e.key, ' ') FROM memory_evidence x JOIN event e ON e.id=x.event_id WHERE x.memory_id=";
    let linked: Vec<(String, String)> = (db.prepare(&format!(
        "SELECT ({of}m.id), ({of}m.conflicts_with) FROM memory m WHERE conflicts_with IS NOT NULL"
    )))
    .unwrap()
    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
    .unwrap()
    .map(Result::unwrap)
    .collect();
    let right = wanted
        .iter()
        .filter(|w| linked.iter().any(|l| l.0.contains(&w.0) && l.1.contains(&w.1)))
        .count();
    println!(
        "contradictions linked {right} of {} labeled, {} links in all",
        wanted.len(),
        linked.len()
    );
}

/// For each labeled pair of similar conversations: is the other one listed, and how much else is?
fn alike(db: &rusqlite::Connection, data: &Value, mine: &dyn Fn(&str) -> bool) {
    let name = |id: i64| -> String {
        db.query_row("SELECT external_id FROM conversation WHERE id=?", [id], |r| r.get(0))
            .unwrap()
    };
    let id = |name: &str| -> i64 {
        db.query_row("SELECT id FROM conversation WHERE external_id=?", [name], |r| r.get(0))
            .unwrap()
    };
    let (mut found, mut n, mut first) = (0, 0, 0);
    for p in data["duplicates"].as_array().unwrap() {
        let (a, b) = (p[0].as_str().unwrap(), p[1].as_str().unwrap());
        if !mine(a) || !mine(b) {
            continue;
        }
        for (a, b) in [(a, b), (b, a)] {
            let s = search::similar(db, id(a)).unwrap();
            let at = s.iter().position(|s| name(s.id) == b);
            n += 1;
            found += usize::from(at.is_some());
            first += usize::from(at == Some(0));
            println!("{a} -> {b}: {at:?} {:.2?}", s.iter().map(|s| s.distance).collect::<Vec<_>>());
        }
    }
    println!("similar conversations: listed {found}/{n}, first {first}/{n}");
}

/// Search quality: how often a wanted conversation is first, and in the first five.
fn find(
    db: &rusqlite::Connection,
    runtime: &std::sync::Arc<Runtime>,
    c: &infer::Config,
    data: &Value,
    mine: &dyn Fn(&str) -> bool,
) {
    let half = !mine("h01") || !mine("h02");
    for meaning in [false, true] {
        let (mut first, mut five, mut rank, mut n) = (0, 0, 0.0, 0);
        let mut took = vec![];
        for (i, q) in data["queries"].as_array().unwrap().iter().enumerate() {
            if half && !mine(&format!("h{i:02}")) {
                continue;
            }
            n += 1;
            let text = q["q"].as_str().unwrap();
            let start = std::time::Instant::now();
            let project = q["project"].as_str().map(|p| {
                db.query_row("SELECT id FROM project WHERE name=?", [p], |r| r.get::<_, i64>(0))
                    .unwrap()
            });
            let f = Filter {
                query: text.into(),
                project,
                vector: meaning.then(|| infer::embed_query(runtime, c, None, text).unwrap()),
                ..Default::default()
            };
            let hits = search::search(db, &f).unwrap().hits;
            took.push(start.elapsed());
            let ids: Vec<String> = hits
                .iter()
                .map(|h| {
                    db.query_row("SELECT external_id FROM conversation WHERE id=?", [h.id], |r| r.get(0))
                        .unwrap()
                })
                .collect();
            let at = ids
                .iter()
                .position(|id| q["relevant"].as_array().unwrap().iter().any(|r| r == id.as_str()));
            first += usize::from(at == Some(0));
            five += usize::from(at.is_some_and(|a| a < 5));
            rank += at.map_or(0.0, |a| 1.0 / (a + 1) as f64);
        }
        took.sort();
        println!(
            "{} | first {first}/{n} | in five {five}/{n} | MRR {:.2} | median {:.1?}",
            if meaning { "words and meaning" } else { "words only      " },
            rank / n as f64,
            took[took.len() / 2]
        );
    }
}
