use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("incorrect PIN")]
    WrongPin,
    #[error("incorrect recovery key")]
    WrongRecoveryKey,
    #[error("this profile is protected by a PIN")]
    PinRequired,
    #[error("profile has no PIN")]
    NoPin,
    #[error("not found: {0}")]
    NotFound(String),
    #[error("database: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("crypto: {0}")]
    Crypto(String),
    #[error("key store: {0}")]
    KeyStore(String),
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub(crate) fn crypto(msg: impl fmt::Display) -> Self {
        Error::Crypto(msg.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Other(format!("json: {e}"))
    }
}

impl From<Error> for gl_core::Error {
    fn from(e: Error) -> Self {
        match e {
            Error::NotFound(s) => gl_core::Error::NotFound(s),
            Error::WrongPin | Error::WrongRecoveryKey | Error::PinRequired => {
                gl_core::Error::Auth(e.to_string())
            }
            Error::Io(e) => gl_core::Error::Io(e.to_string()),
            other => gl_core::Error::Other(other.to_string()),
        }
    }
}
