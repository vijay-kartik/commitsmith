use thiserror::Error;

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
    ProviderUnavailable(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl Error {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Error::NotImplemented(_) | Error::Other(_) => ExitCode::Failure,
            Error::ProviderUnavailable(_) => ExitCode::ProviderUnavailable,
        }
    }
}
