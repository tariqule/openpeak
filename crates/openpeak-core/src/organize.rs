//! Groups conversations into projects, categories and topics. A person's choice always wins over ours.
use std::{collections::HashMap, path::Path};

use rusqlite::{Connection, OptionalExtension, Transaction, params, types::Value as Sql};
use serde_json::{Value, json};

use crate::{
    error::{Code, Result, err},
    git, now,
};

/// Assigns repositories, projects, categories and topics to whatever is not organized yet.
pub fn organize(db: &mut Connection) -> Result<()> {
    link_repos(db)?;
    let tx = db.transaction()?;
    let todo: Vec<(i64, Option<String>)> = tx
        .prepare("SELECT id, start_cwd FROM conversation WHERE project_by_user=0 AND deleted_at IS NOT 'purged'")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, cwd) in todo {
        let Some(cwd) = cwd else { continue };
        let repo: Option<(String, String)> = tx
            .prepare_cached("SELECT r.common_dir, r.root FROM conversation_path cp JOIN repo r ON r.id=cp.repo_id WHERE cp.conversation_id=? AND cp.path=?")?
            .query_row(params![id, cwd], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        // Started above its repositories: use the one that most of the touched files belong to.
        let repo = match repo {
            Some(r) => Some(r),
            None => tx
                .prepare_cached(
                    "SELECT r.common_dir, r.root FROM conversation_path cp JOIN repo r ON r.id=cp.repo_id WHERE cp.conversation_id=?1
                     GROUP BY r.id HAVING count(*) * 2 > (SELECT count(*) FROM conversation_path WHERE conversation_id=?1 AND repo_id IS NOT NULL)",
                )?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?,
        };
        let (key, root) = repo.unwrap_or_else(|| (cwd.clone(), cwd));
        let name = Path::new(&root).file_name().and_then(|n| n.to_str()).unwrap_or(&root);
        tx.prepare_cached("INSERT OR IGNORE INTO project(name, auto_key) VALUES (?,?)")?
            .execute([name, &key])?;
        let project = resolve(
            &tx,
            tx.query_row("SELECT id FROM project WHERE auto_key=?", [&key], |r| r.get(0))?,
        )?;
        tx.prepare_cached("UPDATE conversation SET project_id=? WHERE id=?")?
            .execute([project, id])?;
    }
    classify(&tx)?;
    tx.commit()?;
    Ok(())
}

fn resolve(db: &Connection, mut id: i64) -> Result<i64> {
    for _ in 0..32 {
        match db.query_row("SELECT merged_into FROM project WHERE id=?", [id], |r| {
            r.get::<_, Option<i64>>(0)
        })? {
            Some(next) => id = next,
            None => break,
        }
    }
    Ok(id)
}

fn link_repos(db: &mut Connection) -> Result<()> {
    let paths: Vec<String> = db
        .prepare("SELECT DISTINCT path FROM conversation_path WHERE repo_id IS NULL")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    // Files in one folder share a repository, so ask Git once per folder. Git runs before the
    // write starts, to keep the database free.
    let mut seen: HashMap<std::path::PathBuf, Option<git::Identity>> = HashMap::new();
    let mut found = vec![];
    for p in paths {
        let path = Path::new(&p);
        let Some(dir) = (if path.is_dir() {
            Some(path)
        } else {
            path.parent().filter(|d| d.is_dir())
        }) else {
            continue;
        };
        seen.entry(dir.into()).or_insert_with(|| git::identity(dir));
        found.push((p.clone(), dir.to_owned()));
    }
    let tx = db.transaction()?;
    for (path, dir) in found {
        let Some(Some(r)) = seen.get(&dir) else { continue };
        tx.prepare_cached(
            "INSERT INTO repo(common_dir, root, remote, observed_at) VALUES (?,?,?,?)
             ON CONFLICT(common_dir) DO UPDATE SET root=excluded.root, remote=excluded.remote, observed_at=excluded.observed_at",
        )?
        .execute(params![r.common_dir, r.root, r.remote, now()])?;
        tx.prepare_cached(
            "UPDATE conversation_path SET repo_id=(SELECT id FROM repo WHERE common_dir=?) WHERE path=? AND repo_id IS NULL",
        )?
        .execute([&r.common_dir, &path])?;
    }
    tx.commit()?;
    Ok(())
}

/// Word lists per category. The most frequent match in what the user typed wins.
pub const CATEGORIES: &[(&str, &[&str])] = &[
    (
        "Debugging",
        &[
            "bug", "error", "fix", "broken", "crash", "fails", "failing", "issue", "debug", "wrong",
        ],
    ),
    (
        "Feature",
        &["add", "build", "create", "implement", "feature", "support", "new"],
    ),
    ("Review", &["review", "audit", "feedback", "pr"]),
    (
        "Refactoring",
        &["refactor", "clean", "simplify", "rename", "restructure", "migrate"],
    ),
    ("Testing", &["test", "tests", "coverage", "e2e", "playwright"]),
    (
        "Documentation",
        &["docs", "readme", "document", "documentation", "blog", "write"],
    ),
    (
        "Infrastructure",
        &[
            "deploy",
            "docker",
            "ci",
            "pipeline",
            "server",
            "terraform",
            "kubernetes",
            "dns",
            "vercel",
        ],
    ),
    ("Design", &["design", "ui", "ux", "css", "layout", "figma", "color"]),
    (
        "Research",
        &["explain", "why", "compare", "research", "idea", "understand", "should"],
    ),
];

fn words(text: &str) -> impl Iterator<Item = String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.len() > 1 && w.len() < 30)
        .map(str::to_lowercase)
}

fn classify(tx: &Transaction) -> Result<()> {
    let mut docs: Vec<(i64, HashMap<String, u32>)> = vec![];
    {
        let mut q = tx.prepare(
            "SELECT c.id, substr(group_concat(substr(e.text, 1, 1500), ' '), 1, 12000) FROM conversation c JOIN event e ON e.conversation_id=c.id
             WHERE e.role='user' AND e.kind='text' AND c.category_by_user=0 GROUP BY c.id",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let mut n = HashMap::new();
            for w in words(&r.get::<_, String>(1)?) {
                *n.entry(w).or_default() += 1;
            }
            docs.push((r.get(0)?, n));
        }
    }
    let mut in_docs: HashMap<&str, u32> = HashMap::new();
    for (_, n) in &docs {
        for w in n.keys() {
            *in_docs.entry(w).or_default() += 1;
        }
    }
    let mut category = tx.prepare("UPDATE conversation SET category=? WHERE id=? AND studied_to IS NULL")?;
    let mut clear = tx.prepare("DELETE FROM tag WHERE conversation_id=? AND by_user=0")?;
    let mut tag = tx.prepare("INSERT OR IGNORE INTO tag(conversation_id, name) VALUES (?,?)")?;
    for (id, n) in &docs {
        let best = CATEGORIES
            .iter()
            .map(|(name, list)| (list.iter().filter_map(|w| n.get(*w)).sum::<u32>(), *name))
            .rev()
            .max_by_key(|(score, _)| *score)
            .filter(|(score, _)| *score > 0);
        category.execute(params![best.map(|b| b.1), id])?;
        clear.execute([id])?;
        // Topics: words used often here but in few other conversations.
        let mut top: Vec<(f64, &String)> = n
            .iter()
            .filter(|(w, c)| **c >= 2 && w.len() > 3 && in_docs[w.as_str()] >= 2 && !w.bytes().any(|b| b.is_ascii_digit()))
            .map(|(w, c)| (f64::from(*c) * (docs.len() as f64 / f64::from(in_docs[w.as_str()])).ln(), w))
            .filter(|(s, _)| *s > 1.0)
            .collect();
        top.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
        for (_, w) in top.iter().take(3) {
            tag.execute(params![id, w])?;
        }
    }
    Ok(())
}

type Step = (String, Vec<Sql>);

fn step(sql: &str, args: Vec<Sql>) -> Step {
    (sql.into(), args)
}

/// Applies a change and stores how to reverse it.
fn change(db: &mut Connection, label: &str, apply: &[Step], reverse: Vec<Step>) -> Result<()> {
    let tx = db.transaction()?;
    for (sql, args) in apply {
        if tx.execute(sql, rusqlite::params_from_iter(args))? == 0 && !sql.starts_with("UPDATE conversation SET project_id") {
            return err(Code::NotFound, "That item no longer exists");
        }
    }
    let enc = |v: &Sql| match v {
        Sql::Integer(i) => json!(i),
        Sql::Text(t) => json!(t),
        _ => Value::Null,
    };
    let steps: Vec<Value> = reverse
        .iter()
        .map(|(s, a)| json!([s, a.iter().map(enc).collect::<Vec<_>>()]))
        .collect();
    tx.execute(
        "INSERT INTO undo(label, sql_json) VALUES (?,?)",
        params![label, Value::from(steps).to_string()],
    )?;
    tx.execute("DELETE FROM undo WHERE id <= (SELECT max(id) FROM undo) - 100", [])?;
    tx.commit()?;
    Ok(())
}

/// Reverses the latest change and returns its label.
pub fn undo(db: &mut Connection) -> Result<Option<String>> {
    let tx = db.transaction()?;
    let last: Option<(i64, String, String)> = tx
        .query_row("SELECT id, label, sql_json FROM undo ORDER BY id DESC LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((id, label, steps)) = last else { return Ok(None) };
    for (sql, args) in serde_json::from_str::<Vec<(String, Vec<Value>)>>(&steps)? {
        let args = args.into_iter().map(|v| match v {
            Value::Number(n) => Sql::Integer(n.as_i64().unwrap_or(0)),
            Value::String(t) => Sql::Text(t),
            _ => Sql::Null,
        });
        tx.execute(&sql, rusqlite::params_from_iter(args))?;
    }
    tx.execute("DELETE FROM undo WHERE id=?", [id])?;
    tx.commit()?;
    Ok(Some(label))
}

fn name(text: &str) -> Result<String> {
    let t = text.trim();
    if t.is_empty() || t.chars().count() > 200 {
        return err(Code::InvalidInput, "Names need 1 to 200 characters");
    }
    Ok(t.into())
}

/// Changes one field of a conversation. `None` clears a title or category back to automatic.
pub fn set(db: &mut Connection, id: i64, field: &str, value: &Value) -> Result<()> {
    let (columns, label): (&[&str], _) = match field {
        "title" => (&["user_title"], "Rename conversation"),
        "category" => (&["category", "category_by_user"], "Change category"),
        "unfinished" => (&["unfinished"], "Clear unfinished work"),
        "pinned" => (&["pinned"], "Pin conversation"),
        "archived" => (&["archived"], "Archive conversation"),
        "deleted" => (&["deleted_at"], "Delete conversation"),
        "project" => (&["project_id", "project_by_user"], "Move conversation"),
        _ => return err(Code::InvalidInput, "Unknown field"),
    };
    let invalid = || err(Code::InvalidInput, "Invalid value");
    let new: Vec<Sql> = match (field, value) {
        ("title" | "unfinished", Value::Null) => vec![Sql::Null],
        ("title", Value::String(t)) => vec![name(t)?.into()],
        ("category", Value::String(t)) => vec![name(t)?.into(), 1.into()],
        ("category", Value::Null) => vec![Sql::Null, 0.into()],
        ("project", Value::Number(n)) if n.is_i64() => vec![n.as_i64().unwrap_or(0).into(), 1.into()],
        ("pinned" | "archived", Value::Bool(b)) => vec![i64::from(*b).into()],
        ("deleted", Value::Bool(b)) => vec![if *b { now().into() } else { Sql::Null }],
        _ => return invalid(),
    };
    if field == "project"
        && !db.query_row("SELECT EXISTS (SELECT 1 FROM project WHERE id=?)", [&new[0]], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return err(Code::NotFound, "Unknown project");
    }
    let old: Vec<Sql> = db.query_row(
        &format!(
            "SELECT {} FROM conversation WHERE id=? AND deleted_at IS NOT 'purged'",
            columns.join(", ")
        ),
        [id],
        |r| (0..columns.len()).map(|i| r.get(i)).collect(),
    )?;
    let sql = format!(
        "UPDATE conversation SET {} WHERE id=?",
        columns.iter().map(|c| format!("{c}=?")).collect::<Vec<_>>().join(", ")
    );
    let with_id = |mut v: Vec<Sql>| {
        v.push(id.into());
        v
    };
    change(db, label, &[step(&sql, with_id(new))], vec![step(&sql, with_id(old))])
}

pub fn create_project(db: &Connection, title: &str) -> Result<i64> {
    db.execute("INSERT INTO project(name, renamed) VALUES (?, 1)", [name(title)?])?;
    Ok(db.last_insert_rowid())
}

pub fn rename_project(db: &mut Connection, id: i64, title: &str) -> Result<()> {
    let (old, was): (String, i64) = db.query_row("SELECT name, renamed FROM project WHERE id=?", [id], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    let sql = "UPDATE project SET name=?, renamed=? WHERE id=?";
    let new = name(title)?;
    change(
        db,
        "Rename project",
        &[step(sql, vec![new.into(), 1.into(), id.into()])],
        vec![step(sql, vec![old.into(), was.into(), id.into()])],
    )
}

/// Moves everything in `from` to `into`, including conversations imported later.
pub fn merge_projects(db: &mut Connection, from: i64, into: i64) -> Result<()> {
    if from == into || resolve(db, into)? != into {
        return err(Code::InvalidInput, "Choose two different projects");
    }
    let members: Vec<i64> = db
        .prepare("SELECT id FROM conversation WHERE project_id=?")?
        .query_map([from], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let ids = json!(members).to_string();
    let to_members = "UPDATE conversation SET project_id=? WHERE id IN (SELECT value FROM json_each(?))";
    let point = "UPDATE project SET merged_into=? WHERE id=?";
    change(
        db,
        "Merge projects",
        &[
            step(point, vec![into.into(), from.into()]),
            step(to_members, vec![into.into(), ids.clone().into()]),
        ],
        vec![
            step(point, vec![Sql::Null, from.into()]),
            step(to_members, vec![from.into(), ids.into()]),
        ],
    )
}

/// Permanently removes a conversation's content. A bare marker stays so the next scan does not import it again.
pub fn purge(db: &mut Connection, id: i64) -> Result<()> {
    let tx = db.transaction()?;
    let n = tx.execute(
        "UPDATE conversation SET deleted_at='purged', title=NULL, user_title=NULL, start_cwd=NULL, last_cwd=NULL, branch=NULL,
         revision=NULL, summary=NULL, url=NULL, category=NULL, project_id=NULL, started_at=NULL, last_at=NULL WHERE id=?",
        [id],
    )?;
    if n == 0 {
        return err(Code::NotFound, "Not found");
    }
    for table in ["event", "conversation_path", "tag", "usage"] {
        tx.execute(&format!("DELETE FROM {table} WHERE conversation_id=?"), [id])?;
    }
    // Undo steps may hold the old title.
    tx.execute("DELETE FROM undo", [])?;
    crate::memory::drop_unsupported(&tx)?;
    crate::vault::audit(&tx, "user", "conversation.purge", &format!("conversation {id}"))?;
    tx.commit()?;
    Ok(())
}
