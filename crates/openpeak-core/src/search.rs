use std::collections::HashMap;

use rusqlite::{Connection, ToSql};
use serde::{Deserialize, Serialize};

use crate::error::{Code, Result, err};

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub query: String,
    pub provider: Option<String>,
    pub project: Option<i64>,
    pub branch: Option<String>,
    pub category: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub archived: bool,
    pub offset: u32,
    pub limit: Option<u32>,
    /// Meaning of the query, filled in by the engine when a local model is set up.
    #[serde(skip)]
    pub vector: Option<(String, Vec<u8>)>,
}

#[derive(Debug, Serialize)]
pub struct Hit {
    pub id: i64,
    pub title: String,
    pub provider: String,
    pub project_id: Option<i64>,
    pub project: Option<String>,
    pub category: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub started_at: Option<String>,
    pub last_at: Option<String>,
    pub pinned: bool,
    pub archived: bool,
    pub subagent: bool,
    pub matches: i64,
    /// Best matching message, with matches between \u{1} and \u{2}.
    pub event_id: Option<i64>,
    pub snippet: Option<String>,
    /// Shape of the conversation: message sizes from start to end, each 0 to 9.
    pub ridge: Vec<u8>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub next: Option<u32>,
    /// False when no message had every word, so any word was accepted.
    pub exact: bool,
}

const STOP: &[&str] = &[
    "a",
    "an",
    "and",
    "about",
    "are",
    "as",
    "at",
    "be",
    "did",
    "discuss",
    "discussed",
    "do",
    "does",
    "find",
    "for",
    "from",
    "how",
    "i",
    "in",
    "is",
    "it",
    "me",
    "my",
    "of",
    "on",
    "or",
    "show",
    "talk",
    "talked",
    "that",
    "the",
    "this",
    "to",
    "was",
    "we",
    "were",
    "what",
    "when",
    "where",
    "which",
    "who",
    "why",
    "with",
    "you",
];

/// Turns free text into a safe FTS5 query. Every word is quoted, so search operators in it do nothing.
fn fts(query: &str, any: bool) -> Option<String> {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .take(24)
        .map(str::to_lowercase)
        .collect();
    let useful: Vec<&String> = words.iter().filter(|w| !STOP.contains(&w.as_str())).collect();
    let words = if useful.is_empty() { words.iter().collect() } else { useful };
    let quoted: Vec<String> = words.iter().map(|w| format!("\"{w}\"")).collect();
    // The last word may still be being typed.
    (!quoted.is_empty()).then(|| quoted.join(if any { " OR " } else { " AND " }) + "*")
}

const HIT: &str =
    "c.id, coalesce(c.user_title, c.suggested_title, c.title, 'Untitled'), c.provider, c.project_id, p.name, c.category,
    c.start_cwd, c.branch, c.started_at, c.last_at, c.pinned, c.archived, c.parent_external_id IS NOT NULL";

fn hit(r: &rusqlite::Row) -> rusqlite::Result<Hit> {
    Ok(Hit {
        id: r.get(0)?,
        title: r.get(1)?,
        provider: r.get(2)?,
        project_id: r.get(3)?,
        project: r.get(4)?,
        category: r.get(5)?,
        cwd: r.get(6)?,
        branch: r.get(7)?,
        started_at: r.get(8)?,
        last_at: r.get(9)?,
        pinned: r.get(10)?,
        archived: r.get(11)?,
        subagent: r.get(12)?,
        matches: r.get(13)?,
        event_id: r.get(14)?,
        snippet: None,
        ridge: vec![],
    })
}

pub fn search(db: &Connection, f: &Filter) -> Result<Page> {
    if f.query.len() > 2000 {
        return err(Code::InvalidInput, "This search is too long");
    }
    let limit = f.limit.unwrap_or(30).clamp(1, 200);
    let mut wheres = String::from("c.deleted_at IS NULL AND c.archived = ?");
    let mut args: Vec<&dyn ToSql> = vec![&f.archived];
    for (sql, v) in [
        (" AND c.provider = ?", f.provider.as_ref().map(|v| v as &dyn ToSql)),
        (" AND c.project_id = ?", f.project.as_ref().map(|v| v as _)),
        (" AND c.branch = ?", f.branch.as_ref().map(|v| v as _)),
        (" AND c.category = ?", f.category.as_ref().map(|v| v as _)),
        (" AND c.last_at >= ?", f.since.as_ref().map(|v| v as _)),
        (" AND c.last_at < ?", f.until.as_ref().map(|v| v as _)),
    ] {
        if let Some(v) = v {
            wheres.push_str(sql);
            args.push(v);
        }
    }
    let more = limit + 1;
    let page = |mut hits: Vec<Hit>, exact| {
        let next = (hits.len() > limit as usize).then_some(f.offset + limit);
        hits.truncate(limit as usize);
        Page { hits, next, exact }
    };

    let Some(all) = fts(&f.query, false) else {
        args.extend([&more as &dyn ToSql, &f.offset]);
        let mut q = db.prepare_cached(&format!(
            "SELECT {HIT}, 0, NULL FROM conversation c LEFT JOIN project p ON p.id = c.project_id
             WHERE {wheres} AND c.parent_external_id IS NULL AND EXISTS (SELECT 1 FROM event e WHERE e.conversation_id = c.id)
             ORDER BY c.pinned DESC, c.last_at DESC, c.id DESC LIMIT ? OFFSET ?"
        ))?;
        let hits = q.query_map(args.as_slice(), hit)?.collect::<rusqlite::Result<_>>()?;
        let mut page = page(hits, true);
        for h in &mut page.hits {
            h.ridge = ridge(db, h.id)?;
        }
        return Ok(page);
    };

    // Lower scores are better. Tool text counts for little: it is noisy, and it includes past searches for the same words.
    let sql = format!(
        "WITH m AS MATERIALIZED (
           SELECT e.conversation_id cid, e.id eid, bm25(event_fts) * CASE e.role WHEN 'user' THEN 1.5 WHEN 'assistant' THEN 1.2 ELSE 0.1 END s
           FROM event_fts JOIN event e ON e.id = event_fts.rowid WHERE event_fts MATCH ?),
         best AS (SELECT cid, eid, min(s) s, count(*) n FROM m GROUP BY cid)
         SELECT {HIT}, b.n, b.eid FROM best b JOIN conversation c ON c.id = b.cid LEFT JOIN project p ON p.id = c.project_id
         WHERE {wheres} ORDER BY b.s, c.id LIMIT ? OFFSET ?"
    );
    let mut q = db.prepare_cached(&sql)?;
    let mut run = |m: &String| -> Result<Vec<Hit>> {
        let mut a: Vec<&dyn ToSql> = vec![m];
        a.extend(&args);
        a.extend([&more as &dyn ToSql, &f.offset]);
        Ok(q.query_map(a.as_slice(), hit)?.collect::<rusqlite::Result<_>>()?)
    };
    let (mut query, mut exact) = (all, true);
    let mut hits = run(&query)?;
    // The choice must not depend on the page, or paging would switch queries halfway.
    if !said(db, &query, f.query.split_whitespace().count() > 3)? {
        exact = false;
        query = fts(&f.query, true).unwrap_or(query);
        hits = run(&query)?;
    }
    if let Some((model, vector)) = &f.vector {
        // Fused order exists only for the best results, so deeper pages continue with keyword results.
        if f.offset == 0 {
            fuse(db, &wheres, &args, model, vector, exact, &mut hits)?;
        }
    }
    let mut page = page(hits, exact);
    let mut snip = db.prepare_cached(
        "SELECT snippet(event_fts, 0, char(1), char(2), '…', 28) FROM event_fts WHERE event_fts MATCH ? AND rowid = ?",
    )?;
    for h in &mut page.hits {
        h.ridge = ridge(db, h.id)?;
        h.snippet = snip.query_row((&query, h.event_id), |r| r.get(0)).ok();
        if h.snippet.is_none() {
            h.snippet = db
                .query_row("SELECT substr(text, 1, 200) FROM event WHERE id=?", [h.event_id], |r| {
                    r.get(0)
                })
                .ok();
        }
    }
    Ok(page)
}

fn ridge(db: &Connection, id: i64) -> Result<Vec<u8>> {
    // octet_length reads sizes without loading the text.
    let mut q =
        db.prepare_cached("SELECT octet_length(text) FROM event WHERE conversation_id=? AND kind <> 'meta' ORDER BY id")?;
    let sizes: Vec<f64> = q
        .query_map([id], |r| r.get::<_, i64>(0).map(|n| (n as f64).ln_1p()))?
        .collect::<rusqlite::Result<_>>()?;
    let n = sizes.len().min(24);
    let average = |s: &[f64]| s.iter().sum::<f64>() / s.len() as f64;
    let peaks: Vec<f64> = (0..n)
        .map(|i| average(&sizes[i * sizes.len() / n..(i + 1) * sizes.len() / n]))
        .collect();
    let (low, high) = peaks.iter().fold((f64::MAX, 0.0f64), |(l, h), p| (l.min(*p), h.max(*p)));
    Ok(peaks
        .iter()
        .map(|p| {
            if high > low {
                ((p - low) / (high - low) * 9.0).round() as u8
            } else {
                4
            }
        })
        .collect())
}

/// How far apart meanings may be for this model. Models in other servers get cautious middle values.
fn reach(model: &str) -> (f64, f64) {
    crate::model::find(model).map_or((0.6, 0.3), |m| (m.far, m.alike))
}

/// Merges conversations with a similar meaning into keyword results by reciprocal rank (k = 60).
/// When no message has every word, the meaning leads: loose word matches put unrelated conversations on top.
fn fuse(
    db: &Connection,
    wheres: &str,
    args: &[&dyn ToSql],
    model: &str,
    vector: &[u8],
    exact: bool,
    hits: &mut Vec<Hit>,
) -> Result<()> {
    let sql = format!(
        "WITH near AS (SELECT e.conversation_id cid, e.id eid, min(vec_distance_cosine(v.vector, ?)) d
           FROM embedding v JOIN event e ON e.id=v.event_id WHERE v.model=? AND length(v.vector)=? GROUP BY e.conversation_id)
         SELECT {HIT}, 0, n.eid FROM near n JOIN conversation c ON c.id=n.cid LEFT JOIN project p ON p.id=c.project_id
         WHERE {wheres} AND n.d < {} ORDER BY n.d LIMIT 30",
        reach(model).0
    );
    let len = vector.len() as i64;
    let mut a: Vec<&dyn ToSql> = vec![&vector, &model, &len];
    a.extend(args);
    let near: Vec<Hit> = db
        .prepare_cached(&sql)?
        .query_map(a.as_slice(), hit)?
        .collect::<rusqlite::Result<_>>()?;
    let score = |i: usize| 1.0 / (61.0 + i as f64);
    let rank = |id: i64| near.iter().position(|h| h.id == id).map_or(0.0, score);
    let words = if exact { 1.0 } else { 0.01 };
    let mut scored: Vec<(f64, Hit)> = std::mem::take(hits)
        .into_iter()
        .enumerate()
        .map(|(i, h)| (score(i) * words + rank(h.id), h))
        .collect();
    for (i, h) in near.into_iter().enumerate() {
        if !scored.iter().any(|(_, s)| s.id == h.id) {
            scored.push((score(i), h));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    *hits = scored.into_iter().map(|(_, h)| h).collect();
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct Similar {
    pub id: i64,
    pub title: String,
    pub provider: String,
    pub last_at: Option<String>,
    pub project_id: Option<i64>,
    pub project: Option<String>,
    pub distance: f64,
}

/// Conversations about the same thing: those whose first messages mean nearly the same on average.
/// Empty without an embedding model.
/// shortcut: compares with every conversation, about 16 KB each. Store the averages when that gets slow.
pub fn similar(db: &Connection, id: i64) -> Result<Vec<Similar>> {
    let mut q = db.prepare_cached(
        "SELECT conversation_id, model, vector FROM (SELECT e.conversation_id, v.model, v.vector,
             row_number() OVER (PARTITION BY e.conversation_id ORDER BY e.id) n
           FROM embedding v JOIN event e ON e.id=v.event_id JOIN conversation c ON c.id=e.conversation_id
           WHERE c.deleted_at IS NULL AND c.parent_external_id IS NULL) WHERE n <= 4",
    )?;
    let mut centres: HashMap<i64, Vec<f32>> = HashMap::new();
    let mut model = String::new();
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        model = r.get(1)?;
        let bytes: Vec<u8> = r.get(2)?;
        let v = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b));
        let v: Vec<f32> = v.collect();
        let length = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(f32::MIN_POSITIVE);
        let c = centres.entry(r.get(0)?).or_insert_with(|| vec![0.0; v.len()]);
        c.iter_mut().zip(&v).for_each(|(c, x)| *c += x / length);
    }
    let Some(me) = centres.remove(&id) else {
        return Ok(vec![]);
    };
    let dot = |a: &[f32], b: &[f32]| f64::from(a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>());
    let mut near: Vec<(f64, i64)> = centres
        .iter()
        .map(|(id, c)| (1.0 - dot(&me, c) / (dot(&me, &me) * dot(c, c)).sqrt(), *id))
        .filter(|(d, _)| *d < reach(&model).1)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut q = db.prepare_cached(
        "SELECT coalesce(c.user_title, c.suggested_title, c.title, 'Untitled'), c.provider, c.last_at, c.project_id, p.name
         FROM conversation c LEFT JOIN project p ON p.id=c.project_id WHERE c.id=?",
    )?;
    near.into_iter()
        .take(5)
        .map(|(distance, id)| {
            Ok(q.query_row([id], |r| {
                Ok(Similar {
                    id,
                    title: r.get(0)?,
                    provider: r.get(1)?,
                    last_at: r.get(2)?,
                    project_id: r.get(3)?,
                    project: r.get(4)?,
                    distance,
                })
            })?)
        })
        .collect()
}

/// Whether every word appears in one message. For a full question, tool logs do not count:
/// they often hold an earlier search for the same question.
fn said(db: &Connection, query: &str, question: bool) -> Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM event_fts JOIN event e ON e.id=event_fts.rowid WHERE event_fts MATCH ? AND (e.kind='text' OR NOT ?))";
    Ok(db.prepare_cached(sql)?.query_row((query, question), |r| r.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::fts;

    #[test]
    fn free_text_cannot_become_operators() {
        assert_eq!(
            fts("where did we fix the Stripe \"NEAR( OR webhook", false).unwrap(),
            r#""fix" AND "stripe" AND "near" AND "webhook"*"#
        );
        assert_eq!(fts("why did we reject CASS", true).unwrap(), r#""reject" OR "cass"*"#);
        assert_eq!(fts("the", false).unwrap(), "\"the\"*");
        assert_eq!(fts(" -*() ", false), None);
    }
}
