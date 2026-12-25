//! Project knowledge. Every extracted item quotes its source and stays a candidate until a person confirms it.
use std::sync::LazyLock;

use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::{
    error::{Code, Result, err},
    now,
    redact::redact,
};

pub const KINDS: &[&str] = &[
    "decision",
    "solution",
    "preference",
    "convention",
    "constraint",
    "correction",
    "failed_attempt",
    "open_task",
    "test_result",
    "context",
];
const EXTRACTOR: &str = "rules/1";

/// (kind, who must have said it, pattern). Deliberately narrow: a missed fact costs less than a wrong one.
static RULES: LazyLock<Vec<(&str, Option<&str>, Regex)>> = LazyLock::new(|| {
    [
        ("decision", None, r"(?i)\b(we (decided|agreed|chose)|i('ve| have) decided|decision:|let's go with|we('ll| will) (use|go with)|going with)\b"),
        ("preference", Some("user"), r"(?i)(^|[.!] )(always|never|don't|do not|please don't|from now on|prefer|i prefer|avoid|make sure)\b"),
        ("solution", Some("assistant"), r"(?i)\b(root cause (was|is)|the (fix|solution|cause) (was|is)|fixed (it )?by|this was caused by)\b"),
        ("failed_attempt", None, r"(?i)\b(didn't work|did not work|doesn't work because|failed because|that approach (fails|failed)|had to revert|dead end)\b"),
        ("open_task", None, r"(?i)\b(todo:|still (need|needs|have) to|remaining work|follow-up:|not yet (done|implemented|tested)|left to do)\b"),
    ]
    .map(|(k, who, re)| (k, who, Regex::new(re).expect("valid pattern")))
    .into()
});

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut code = false;
    text.lines()
        .filter(move |l| {
            if l.trim_start().starts_with("```") {
                code = !code;
                return false;
            }
            !code && !l.trim_start().starts_with(['|', '>', '<', '{'])
        })
        .flat_map(|l| l.split_inclusive(". "))
        .map(|s| s.trim().trim_start_matches(['-', '*', '#', ' ']).trim_end_matches('*'))
        .filter(|s| (20..=300).contains(&s.len()))
}

/// Finds candidates in one project's conversations. Returns how many are new.
pub fn extract(db: &mut Connection, project: i64) -> Result<usize> {
    let tx = db.transaction()?;
    let mut added = 0;
    {
        let mut q = tx.prepare(
            "SELECT e.id, e.role, e.text FROM event e JOIN conversation c ON c.id=e.conversation_id
             WHERE c.project_id=? AND c.deleted_at IS NULL AND c.parent_external_id IS NULL AND e.kind='text' AND e.role IN ('user','assistant')
             ORDER BY e.id",
        )?;
        let mut rows = q.query([project])?;
        while let Some(r) = rows.next()? {
            let (event, role, text): (i64, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            // Long pasted documents are not things the user said.
            if role == "user" && text.len() > 4000 {
                continue;
            }
            for s in sentences(&text) {
                let Some((kind, ..)) = RULES
                    .iter()
                    .find(|(_, who, re)| who.is_none_or(|w| w == role) && re.is_match(s))
                else {
                    continue;
                };
                let (statement, _) = redact(s);
                added += tx
                    .prepare_cached(
                        "INSERT OR IGNORE INTO memory(project_id, kind, statement, extractor, created_at) VALUES (?,?,?,?,?)",
                    )?
                    .execute(params![project, kind, statement, EXTRACTOR, now()])?;
                tx.prepare_cached(
                    "INSERT OR IGNORE INTO memory_evidence SELECT id, ?1, ?2 FROM memory WHERE project_id=?3 AND kind=?4 AND statement=?5",
                )?
                .execute(params![event, statement, project, kind, statement])?;
            }
        }
    }
    tx.commit()?;
    Ok(added)
}

#[derive(Debug, Serialize)]
pub struct Evidence {
    pub conversation_id: i64,
    pub event_id: i64,
    pub quote: String,
    pub at: Option<String>,
    /// Who said it: user or assistant.
    pub role: String,
}

/// A later statement that seems to replace this one.
#[derive(Debug, Serialize)]
pub struct Later {
    pub id: i64,
    pub statement: String,
}

#[derive(Debug, Serialize)]
pub struct Memory {
    pub id: i64,
    pub project_id: Option<i64>,
    pub kind: String,
    pub statement: String,
    pub status: String,
    pub extractor: String,
    pub created_at: String,
    pub reviewed_at: Option<String>,
    /// The model's own estimate, 0 to 1. None for keyword matches and for what the user wrote.
    pub confidence: Option<f64>,
    /// The commit the conversation started from.
    pub revision: Option<String>,
    pub conflict: Option<Later>,
    pub evidence: Vec<Evidence>,
}

pub fn list(db: &Connection, project: Option<i64>, status: Option<&str>) -> Result<Vec<Memory>> {
    let mut q = db.prepare_cached(
        "SELECT m.id, m.project_id, m.kind, m.statement, m.status, m.extractor, m.created_at, m.reviewed_at, m.confidence, m.revision, n.id, n.statement
         FROM memory m LEFT JOIN memory n ON n.id=m.conflicts_with AND n.status IN ('candidate', 'confirmed')
         WHERE (?1 IS NULL OR m.project_id=?1) AND (?2 IS NULL OR m.status=?2 OR (?2='conflicting' AND n.id IS NOT NULL AND m.status IN ('candidate', 'confirmed')))
         ORDER BY m.status='confirmed' DESC, m.id DESC LIMIT 500",
    )?;
    let mut out: Vec<Memory> = q
        .query_map(params![project, status], |r| {
            Ok(Memory {
                id: r.get(0)?,
                project_id: r.get(1)?,
                kind: r.get(2)?,
                statement: r.get(3)?,
                status: r.get(4)?,
                extractor: r.get(5)?,
                created_at: r.get(6)?,
                reviewed_at: r.get(7)?,
                confidence: r.get(8)?,
                revision: r.get(9)?,
                conflict: match r.get(10)? {
                    Some(id) => Some(Later {
                        id,
                        statement: r.get(11)?,
                    }),
                    None => None,
                },
                evidence: vec![],
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut ev = db.prepare_cached(
        "SELECT e.conversation_id, e.id, m.quote, e.at, e.role FROM memory_evidence m JOIN event e ON e.id=m.event_id WHERE m.memory_id=? ORDER BY e.at DESC LIMIT 5",
    )?;
    for m in &mut out {
        m.evidence = ev
            .query_map([m.id], |r| {
                Ok(Evidence {
                    conversation_id: r.get(0)?,
                    event_id: r.get(1)?,
                    quote: r.get(2)?,
                    at: r.get(3)?,
                    role: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(out)
}

/// Adds something the user states directly. It needs no other evidence.
pub fn add(db: &Connection, project: Option<i64>, kind: &str, statement: &str) -> Result<i64> {
    let statement = statement.trim();
    if !KINDS.contains(&kind) || statement.is_empty() || statement.len() > 4000 {
        return err(Code::InvalidInput, "Choose a type and write up to 4,000 characters");
    }
    let old: Option<i64> = db
        .query_row(
            "SELECT id FROM memory WHERE project_id IS ? AND kind=? AND statement=?",
            params![project, kind, statement],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = old {
        review(db, id, "confirmed", None)?;
        return Ok(id);
    }
    db.execute(
        "INSERT INTO memory(project_id, kind, statement, status, extractor, created_at, reviewed_at) VALUES (?1,?2,?3,'confirmed','user',?4,?4)",
        params![project, kind, statement, now()],
    )?;
    Ok(db.last_insert_rowid())
}

pub fn review(db: &Connection, id: i64, status: &str, statement: Option<&str>) -> Result<()> {
    if !["confirmed", "rejected", "stale", "candidate"].contains(&status)
        || statement.is_some_and(|s| s.trim().is_empty() || s.len() > 4000)
    {
        return err(Code::InvalidInput, "Invalid review");
    }
    let taken = "SELECT EXISTS (SELECT 1 FROM memory a JOIN memory b ON b.project_id IS a.project_id AND b.kind=a.kind AND b.id<>a.id WHERE a.id=? AND b.statement=?)";
    if db.query_row(taken, params![id, statement.map(str::trim)], |r| r.get(0))? {
        return err(Code::Conflict, "This project already has an item with these words");
    }
    let n = db.execute(
        "UPDATE memory SET status=?, statement=coalesce(?, statement), reviewed_at=? WHERE id=?",
        params![status, statement.map(str::trim), now(), id],
    )?;
    if n == 0 {
        err(Code::NotFound, "Unknown memory")
    } else {
        Ok(())
    }
}

pub fn forget(db: &Connection, id: i64) -> Result<()> {
    if db.execute("DELETE FROM memory WHERE id=?", [id])? == 0 {
        err(Code::NotFound, "Unknown memory")
    } else {
        Ok(())
    }
}

/// Removes unreviewed memories whose evidence is gone, and marks reviewed ones stale.
pub fn drop_unsupported(db: &Connection) -> Result<()> {
    let orphan = "extractor <> 'user' AND NOT EXISTS (SELECT 1 FROM memory_evidence WHERE memory_id = memory.id)";
    db.execute(
        &format!("DELETE FROM memory WHERE status IN ('candidate', 'conflict', 'rejected') AND {orphan}"),
        [],
    )?;
    db.execute(
        &format!("UPDATE memory SET status='stale' WHERE status='confirmed' AND {orphan}"),
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opinions_are_not_solutions() {
        let kind = |s: &str| RULES.iter().find(|(.., re)| re.is_match(s)).map(|r| r.0);
        assert_eq!(kind("The problem is real, but I would not build this plan."), None);
        assert_eq!(kind("The root cause was a missing index."), Some("solution"));
        assert_eq!(
            sentences("**The fix was a new index on orders**").next(),
            Some("The fix was a new index on orders")
        );
    }
}
