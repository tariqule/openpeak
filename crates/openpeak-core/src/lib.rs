pub mod agents;
pub mod api;
mod cursor;
pub mod error;
mod gemini;
pub mod git;
pub mod handoff;
pub mod infer;
pub mod ingest;
pub mod memory;
pub mod model;
mod opencode;
pub mod organize;
pub mod record;
pub mod redact;
pub mod resource;
pub mod search;
pub mod vault;
mod vscode;

/// Current time as an RFC 3339 UTC string.
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
