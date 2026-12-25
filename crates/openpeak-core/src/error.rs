use serde::{Deserialize, Serialize};

/// Error codes shared by every client. Messages never contain imported content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    InvalidInput,
    NotFound,
    Unauthorized,
    Locked,
    UnsupportedCapability,
    PermissionRequired,
    SourceLocked,
    StaleState,
    Timeout,
    Conflict,
    IntegrityFailure,
    Internal,
}

#[derive(Debug, thiserror::Error, Serialize, Deserialize)]
#[error("{message}")]
pub struct Error {
    pub code: Code,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn err<T>(code: Code, message: impl Into<String>) -> Result<T> {
    Err(Error {
        code,
        message: message.into(),
    })
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        let (code, message) = match &e {
            rusqlite::Error::QueryReturnedNoRows => (Code::NotFound, "Not found".into()),
            rusqlite::Error::SqliteFailure(f, _) => match f.code {
                rusqlite::ErrorCode::OperationInterrupted => (Code::Timeout, "The search was canceled or took too long".into()),
                rusqlite::ErrorCode::NotADatabase => {
                    (Code::IntegrityFailure, "The vault could not be opened with this key".into())
                }
                // The code only: SQLite's own text can quote SQL and values.
                other => (Code::Internal, format!("Database error: {other:?}")),
            },
            _ => (Code::Internal, "Database error".into()),
        };
        Error { code, message }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        let code = match e.kind() {
            std::io::ErrorKind::NotFound => Code::NotFound,
            std::io::ErrorKind::PermissionDenied => Code::PermissionRequired,
            _ => Code::Internal,
        };
        Error {
            code,
            message: format!("File error: {}", e.kind()),
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Error {
            code: Code::InvalidInput,
            message: "Invalid JSON".into(),
        }
    }
}
