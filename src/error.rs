use thiserror::Error;

use crate::git::Operation;

/// Process exit codes, as listed in the design doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    Ok = 0,
    Failure = 1,
    Usage = 2,
    NothingToDo = 3,
    ProviderUnavailable = 4,
    ProviderOutput = 5,
    CommitFailed = 6,
    Cancelled = 130,
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        std::process::ExitCode::from(code as u8)
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    NotImplemented(&'static str),
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    NotARepo(String),
    #[error("{0}")]
    NothingToCommit(String),
    #[error(
        "a {0} is in progress; finish it with git (git writes its own message), or pass --force"
    )]
    OperationInProgress(Operation),
    #[error("{0}")]
    Git(String),
    #[error("{0}")]
    ProviderUnavailable(String),
    /// The provider failed, timed out, or returned output that couldn't be used.
    #[error("{0}")]
    ProviderOutput(String),
    /// `git commit` failed, for example because a hook rejected it (exit 6).
    #[error("{0}")]
    CommitFailed(String),
    /// The editor could not be started or failed.
    #[error("{0}")]
    Editor(String),
    /// The user quit the review loop or pressed Ctrl-C (exit 130).
    #[error("cancelled; nothing was committed")]
    Cancelled,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl Error {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Error::NotImplemented(_) | Error::Git(_) | Error::Editor(_) | Error::Other(_) => {
                ExitCode::Failure
            }
            Error::Usage(_) => ExitCode::Usage,
            Error::NotARepo(_) | Error::NothingToCommit(_) | Error::OperationInProgress(_) => {
                ExitCode::NothingToDo
            }
            Error::ProviderUnavailable(_) => ExitCode::ProviderUnavailable,
            Error::ProviderOutput(_) => ExitCode::ProviderOutput,
            Error::CommitFailed(_) => ExitCode::CommitFailed,
            Error::Cancelled => ExitCode::Cancelled,
        }
    }
}
