//! Reads facts from Git. Never changes a repository.
use std::{path::Path, process::Command};

use serde::Serialize;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        // A repository's own config could name a program to run; this turns that off.
        .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"])
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

#[derive(Debug, PartialEq)]
pub struct Identity {
    /// Shared by every worktree of a repository, so it identifies the repository itself.
    pub common_dir: String,
    pub root: String,
    pub remote: Option<String>,
}

pub fn identity(dir: &Path) -> Option<Identity> {
    let out = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir", "--show-toplevel"],
    )?;
    let (common, top) = out.split_once('\n')?;
    let common = Path::new(common).canonicalize().ok()?;
    // A linked worktree reports its own folder; name the repository after the main one.
    let root = match common.file_name().is_some_and(|n| n == ".git") {
        true => common.parent()?.to_owned(),
        false => top.into(),
    };
    Some(Identity {
        root: root.to_str()?.into(),
        common_dir: common.to_str()?.into(),
        remote: git(dir, &["remote", "get-url", "origin"]).map(|u| strip_login(&u)),
    })
}

/// Remote addresses can contain a password or token.
fn strip_login(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            format!("{scheme}://{}/{path}", host.rsplit('@').next().unwrap_or(host))
        }
        None => url.into(),
    }
}

#[derive(Debug, Serialize)]
pub struct State {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub dirty: Vec<String>,
}

pub fn state(dir: &Path) -> Option<State> {
    let status = git(dir, &["status", "--porcelain=v1", "--untracked-files=normal"])?;
    Some(State {
        branch: git(dir, &["branch", "--show-current"]).filter(|b| !b.is_empty()),
        head: git(dir, &["rev-parse", "HEAD"]),
        dirty: status.lines().take(200).map(|l| l.get(3..).unwrap_or(l).to_owned()).collect(),
    })
}

pub fn has_commit(dir: &Path, rev: &str) -> bool {
    rev.len() >= 7
        && rev.bytes().all(|b| b.is_ascii_hexdigit())
        && git(dir, &["cat-file", "-e", &format!("{rev}^{{commit}}")]).is_some()
}

#[cfg(test)]
mod tests {
    #[test]
    fn remote_login_is_removed() {
        assert_eq!(
            super::strip_login("https://me:tok@github.com/a/b.git"),
            "https://github.com/a/b.git"
        );
        assert_eq!(super::strip_login("git@github.com:a/b.git"), "git@github.com:a/b.git");
    }
}
