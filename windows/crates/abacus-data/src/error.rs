use thiserror::Error;

#[derive(Debug, Error)]
pub enum DataError {
    #[error(transparent)]
    Core(#[from] abacus_core::CoreError),

    #[error("SQLCipher error: {0}")]
    SqlCipher(#[from] rusqlite::Error),

    #[error("invalid key or corrupted encrypted data")]
    InvalidKeyOrCorrupt,

    #[error("invalid key envelope: {0}")]
    InvalidEnvelope(String),

    #[error("crypto error: {0}")]
    Crypto(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid input: {0}")]
    InvalidInput(String),
}
