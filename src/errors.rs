use std::fmt::{self, Debug};

use tokio::sync::AcquireError;

/// Represents errors that can occur during worker pool operations.
#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    /// The pool has been shut down and cannot accept new jobs.
    PoolAlreadyShutdown,
    /// An unexpected internal error.
    InternalError(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PoolAlreadyShutdown => write!(f, "pool already shutdown"),
            Self::InternalError(msg) => write!(f, "internal error. msg: {}", msg),
        }
    }
}

impl From<AcquireError> for Error {
    fn from(value: AcquireError) -> Self {
        Self::InternalError(value.to_string())
    }
}
