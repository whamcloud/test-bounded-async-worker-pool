use std::fmt::{self, Debug};

use tokio::sync::AcquireError;

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    PoolAlreadyShutdown,
    InternalError(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PoolAlreadyShutdown => {
                let _ = write!(f, "pool already shutdown");
            }
            Self::InternalError(msg) => {
                let _ = write!(f, "{}", format!("internal error. msg: {}", msg));
            }
        }

        Ok(())
    }
}

impl From<AcquireError> for Error {
    fn from(value: AcquireError) -> Self {
        return Self::InternalError(value.to_string());
    }
}
