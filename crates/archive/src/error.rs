use std::io;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("ZIP error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("unsafe entry path {0:?}")]
    UnsafePath(String),
    #[error("duplicate entry {0:?}")]
    DuplicateEntry(String),
    #[error("entry {0:?} not found")]
    NotFound(String),
    #[error("limit exceeded: {0}")]
    LimitExceeded(String),
    #[error("destination already exists: {0}")]
    AlreadyExists(String),
    #[error("{0:?} is reserved for KnowZIP metadata")]
    ReservedPath(String),
}
