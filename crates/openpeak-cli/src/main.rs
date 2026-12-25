mod mcp;

use std::{
    io::{IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use clap::{Parser, Subcommand};
use openpeak_core::{
    api::default_home,
    error::{Code, Result, err},
};
use openpeak_daemon::{Client, serve};
use serde_json::{Value, json};

/// Find and continue your past AI conversations. Everything stays on this computer.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Print raw JSON
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show the service, workspace and sources
    Status,
    /// Create an encrypted workspace and open it
    Create {
        name: String,
        /// Protect it with a passphrase instead of the system keychain. Asks for it, or reads it from standard input
        #[arg(long)]
        passphrase: bool,
    },
    /// Open a workspace by name or ID
    Unlock { workspace: String },
    /// Close the workspace and forget its key
    Lock,
    /// List known agents on this computer without running them
    Agents,
    /// Show what importing a source would read
    Preview { provider: String, path: PathBuf },
    /// Approve a source: claude_code, codex, copilot, copilot_vscode, cursor, gemini_cli, opencode, chatgpt or claude_ai
    Add { provider: String, path: PathBuf },
    /// Import new conversations from approved sources
    Scan,
    /// Search everything. With no words, lists recent conversations
    Search {
        words: Vec<String>,
        #[arg(long)]
        provider: Option<String>,
        /// Project ID from `openpeak projects`
        #[arg(long)]
        project: Option<i64>,
        #[arg(long, default_value_t = 10)]
        limit: u32,
    },
    /// Print one conversation
    Show { id: i64 },
    /// Print a checked command that reopens a conversation in its own tool
    Resume { id: i64 },
    /// Print a brief that another agent can continue from
    Handoff { id: i64 },
    /// List projects
    Projects,
    /// List project knowledge, optionally looking for new candidates first
    Memory {
        #[arg(long)]
        project: Option<i64>,
        #[arg(long, requires = "project")]
        extract: bool,
    },
    /// List the local models OpenPeak can run, download one, or remove one
    Models {
        /// Model ID from the list. Downloads from huggingface.co and github.com
        #[arg(long)]
        install: Option<String>,
        #[arg(long, conflicts_with = "install")]
        remove: Option<String>,
    },
    /// Let the local model read conversations it has not read yet
    Study {
        #[arg(long)]
        project: Option<i64>,
        /// Stop it instead
        #[arg(long, conflicts_with = "project")]
        stop: bool,
    },
    /// Use a model server that already runs on this computer, or turn it off
    Model {
        /// For example http://127.0.0.1:11434 for Ollama
        #[arg(long, required_unless_present = "off")]
        url: Option<String>,
        /// Model for searching by meaning
        #[arg(long)]
        embed: Option<String>,
        /// Model for summaries
        #[arg(long)]
        chat: Option<String>,
        #[arg(long, conflicts_with = "url")]
        off: bool,
    },
    /// Summarize a conversation with the local model
    Summarize { id: i64 },
    /// Show CPU, memory and running agents
    Resources,
    /// Save an encrypted backup to a new folder
    Backup { path: PathBuf },
    /// Let another agent look up past work over MCP. What it reads goes to that agent's provider
    #[command(group(clap::ArgGroup::new("scope").required(true)))]
    Mcp {
        /// Allow one project, by ID from `openpeak projects`
        #[arg(long, group = "scope")]
        project: Option<i64>,
        /// Allow every project in the open workspace
        #[arg(long, group = "scope")]
        all: bool,
    },
    /// Run the background service (started automatically)
    #[command(hide = true)]
    Daemon,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if cli.json {
                eprintln!("{}", json!({"error": e}));
            } else {
                eprintln!("Error: {e}");
                if e.code == Code::Locked {
                    eprintln!("Run `openpeak unlock <name>`, or `openpeak create <name>` for a new workspace.");
                }
            }
            ExitCode::FAILURE
        }
    }
}

fn read_passphrase() -> Result<String> {
    if std::io::stdin().is_terminal() {
        return Ok(rpassword::prompt_password("Passphrase: ")?);
    }
    let mut s = String::new();
    std::io::stdin().take(4096).read_to_string(&mut s)?;
    Ok(s.trim_end_matches(['\r', '\n']).into())
}

/// Imported text could contain terminal control codes; print it without them.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

fn text(v: &Value) -> String {
    v.as_str().map(clean).unwrap_or_else(|| "–".into())
}

fn mb(v: &Value) -> String {
    v.as_u64()
        .map_or("unknown".into(), |b| format!("{:.0} MB", b as f64 / 1048576.0))
}

fn run(cli: &Cli) -> Result<()> {
    let home = default_home()?;
    if let Cmd::Daemon = cli.command {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        return rt.block_on(serve(home, Duration::from_secs(30 * 60)));
    }
    if let Cmd::Mcp { project, .. } = cli.command {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        return rt
            .block_on(mcp::run(home, project))
            .or_else(|e| err(Code::Internal, e.to_string()));
    }
    let mut c = Client::connect_or_start(&home, &std::env::current_exe()?)?;
    let v = match &cli.command {
        Cmd::Status => {
            let mut s = c.call("status", Value::Null)?;
            if !s["workspace"].is_null() {
                s["sources"] = c.call("source.list", Value::Null)?;
            }
            s
        }
        Cmd::Create { name, passphrase } => {
            let p = if *passphrase { Some(read_passphrase()?) } else { None };
            c.call("workspace.create", json!({"name": name, "passphrase": p}))?
        }
        Cmd::Unlock { workspace } => {
            let s = c.call("status", Value::Null)?;
            let found: Vec<&Value> = s["workspaces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|w| w["id"] == *workspace || w["name"] == *workspace)
                .collect();
            let [w] = found[..] else {
                return err(
                    Code::NotFound,
                    if found.is_empty() {
                        "No workspace has that name"
                    } else {
                        "Several workspaces have that name; use the ID"
                    },
                );
            };
            let p = if w["protection"] == "passphrase" {
                Some(read_passphrase()?)
            } else {
                None
            };
            c.call("workspace.unlock", json!({"id": w["id"], "passphrase": p}))?
        }
        Cmd::Lock => c.call("workspace.lock", Value::Null)?,
        Cmd::Agents => c.call("agent.detect", Value::Null)?,
        Cmd::Preview { provider, path } => c.call(
            "source.preview",
            json!({"provider": provider, "path": std::path::absolute(path)?}),
        )?,
        Cmd::Add { provider, path } => c.call(
            "source.enable",
            json!({"provider": provider, "path": std::path::absolute(path)?}),
        )?,
        Cmd::Scan => {
            c.call("scan.start", Value::Null)?;
            loop {
                let s = c.call("scan.status", Value::Null)?;
                if s["running"] != true {
                    break s["result"].clone();
                }
                if std::io::stderr().is_terminal() {
                    eprint!("\r{} of {} files ", s["done"], s["total"]);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        Cmd::Search {
            words,
            provider,
            project,
            limit,
        } => c.call(
            "search",
            json!({"query": words.join(" "), "provider": provider, "project": project, "limit": limit}),
        )?,
        Cmd::Show { id } => {
            let mut first = c.call("conversation.get", json!({"id": id}))?;
            while let Some(after) = first["next"].as_i64() {
                let mut more = c.call("conversation.get", json!({"id": id, "after": after}))?;
                if let (Some(a), Some(b)) = (first["events"].as_array_mut(), more["events"].as_array_mut()) {
                    a.append(b);
                }
                first["next"] = more["next"].clone();
            }
            first
        }
        Cmd::Resume { id } => c.call("conversation.resume", json!({"id": id}))?,
        Cmd::Handoff { id } => c.call("conversation.handoff", json!({"id": id}))?,
        Cmd::Projects => c.call("project.list", Value::Null)?,
        Cmd::Memory { project, extract } => {
            if *extract {
                c.call("memory.extract", json!({"id": project}))?;
            }
            c.call("memory.list", json!({"project": project}))?
        }
        Cmd::Models { install, remove } => {
            if let Some(id) = install {
                c.call("model.install", json!({"id": id}))?;
            }
            if let Some(id) = remove {
                c.call("model.remove", json!({"id": id}))?;
            }
            c.call("intelligence.get", Value::Null)?
        }
        Cmd::Study { stop: true, .. } => c.call("intelligence.stop", Value::Null)?,
        Cmd::Study { project, .. } => c.call("intelligence.start", json!({"project": project}))?,
        Cmd::Model { url, embed, chat, .. } => {
            let config = url
                .as_ref()
                .map(|u| json!({"url": u, "embed_model": embed, "chat_model": chat}));
            c.call("inference.set", json!({"config": config}))?
        }
        Cmd::Summarize { id } => c.call("conversation.summarize", json!({"id": id}))?,
        Cmd::Resources => {
            c.call("resource.snapshot", Value::Null)?;
            std::thread::sleep(Duration::from_millis(500));
            c.call("resource.snapshot", Value::Null)?
        }
        Cmd::Backup { path } => c.call(
            "workspace.backup",
            json!({"path": std::path::absolute(path)?, "passphrase": read_passphrase()?}),
        )?,
        Cmd::Daemon | Cmd::Mcp { .. } => unreachable!("handled above"),
    };
    let mut out = std::io::stdout().lock();
    let done = if cli.json {
        writeln!(out, "{v:#}")
    } else {
        print(&mut out, &cli.command, &v)
    };
    match done {
        // `openpeak show 1 | head` closes the pipe early; that is not an error.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        other => Ok(other?),
    }
}

fn print(out: &mut impl Write, cmd: &Cmd, v: &Value) -> std::io::Result<()> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    match cmd {
        Cmd::Search { .. } => {
            if v["exact"] == false {
                writeln!(out, "No conversation has all of these words. Closest matches:\n")?;
            }
            for h in list(&v["hits"]) {
                let day: String = text(&h["last_at"]).chars().take(10).collect();
                writeln!(
                    out,
                    "{:>5}  {day}  {}  [{}]",
                    h["id"],
                    text(&h["title"]),
                    text(&h["provider"])
                )?;
                writeln!(out, "       {}  branch {}", text(&h["cwd"]), text(&h["branch"]))?;
                if let Some(s) = h["snippet"].as_str() {
                    let bold = std::io::stdout().is_terminal();
                    let s = clean(&s.replace('\n', " ").replace('\u{1}', "⟦").replace('\u{2}', "⟧"));
                    let s = if bold {
                        s.replace('⟦', "\x1b[1m").replace('⟧', "\x1b[0m")
                    } else {
                        s
                    };
                    writeln!(out, "       {s}")?;
                }
            }
            if list(&v["hits"]).is_empty() {
                writeln!(out, "Nothing found.")?;
            }
        }
        Cmd::Show { .. } => {
            writeln!(
                out,
                "{}\n{}  {}  branch {}\n",
                text(&v["title"]),
                text(&v["provider"]),
                text(&v["cwd"]),
                text(&v["branch"])
            )?;
            for e in list(&v["events"]) {
                if e["kind"] != "meta" {
                    writeln!(
                        out,
                        "── {} {} {}\n{}\n",
                        text(&e["role"]),
                        text(&e["kind"]),
                        text(&e["at"]),
                        text(&e["text"])
                    )?;
                }
            }
        }
        Cmd::Resume { .. } => {
            for p in list(&v["problems"]) {
                writeln!(out, "Cannot resume: {}", text(&p))?;
            }
            for w in list(&v["warnings"]) {
                writeln!(out, "Note: {}", text(&w))?;
            }
            if let Some(c) = v["command"].as_str() {
                writeln!(out, "{}", clean(c))?;
            }
        }
        Cmd::Handoff { .. } => {
            writeln!(out, "{}", text(&v["markdown"]))?;
            if v["hidden_secrets"] != 0 {
                eprintln!(
                    "{} likely secrets were hidden. Check the text before sharing it.",
                    v["hidden_secrets"]
                );
            }
        }
        Cmd::Projects => {
            for p in list(v) {
                writeln!(
                    out,
                    "{:>5}  {:<28} {:>4} conversations  {}",
                    p["id"],
                    text(&p["name"]),
                    p["conversations"],
                    text(&p["path"])
                )?;
            }
        }
        Cmd::Memory { .. } => {
            for m in list(v) {
                writeln!(
                    out,
                    "{:>5}  {:<10} {:<14} {}",
                    m["id"],
                    text(&m["status"]),
                    text(&m["kind"]),
                    text(&m["statement"])
                )?;
            }
        }
        Cmd::Models { .. } => {
            for m in list(&v["models"]) {
                let id = &m["id"];
                let state = if v["config"]["chat_model"] == *id || v["config"]["embed_model"] == *id {
                    "in use"
                } else if m["installed"] == true {
                    "installed"
                } else if m["recommended"] == true {
                    "recommended"
                } else {
                    ""
                };
                let job = if m["job"] == "chat" { "understanding" } else { "search" };
                writeln!(
                    out,
                    "{:<22} {:<14} {:>9} to download, {:>9} of memory  {state}",
                    text(id),
                    job,
                    mb(&m["to_download"]),
                    mb(&m["memory"])
                )?;
            }
        }
        Cmd::Agents => {
            for a in list(v) {
                let state = match (a["program"].as_str(), a["history"].as_str()) {
                    (Some(_), Some(_)) => "installed, history found",
                    (Some(_), None) => "installed, no history",
                    (None, Some(_)) => "history found, program not found",
                    _ => "not found",
                };
                let import = if a["can_import"] == true {
                    ""
                } else {
                    " (import not supported yet)"
                };
                writeln!(out, "{:<16} {state}{import}", text(&a["name"]))?;
            }
        }
        Cmd::Resources => {
            writeln!(
                out,
                "CPU {:.0}% of {} cores",
                v["cpu_percent"].as_f64().unwrap_or(0.0),
                v["cores"]
            )?;
            writeln!(
                out,
                "Memory {} used of {}, pressure {}",
                mb(&v["memory_used"]),
                mb(&v["memory_total"]),
                v["pressure"].as_str().unwrap_or("unknown")
            )?;
            writeln!(out, "OpenPeak service {}", mb(&v["openpeak_memory"]))?;
            for p in list(&v["agents"]) {
                writeln!(out, "  {:<14} pid {:<7} {}", text(&p["name"]), p["pid"], mb(&p["memory"]))?;
            }
        }
        Cmd::Summarize { .. } => writeln!(out, "{}\n({}, unverified)", text(&v["summary"]), text(&v["model"]))?,
        Cmd::Lock | Cmd::Backup { .. } | Cmd::Model { .. } => writeln!(out, "Done.")?,
        _ => writeln!(out, "{v:#}")?,
    }
    Ok(())
}
