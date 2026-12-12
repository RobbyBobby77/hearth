use std::path::PathBuf;

/// Failure while moving bytes to disk or talking to a mirror.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("no download url was provided")]
    NoUrl,
    #[error("The mirror sent an invalid byte range. Retry the download.")]
    InvalidContentRange,
    #[error("could not access {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{url}: {message}")]
    Mirror { url: String, message: String },
    #[error("{0}")]
    Message(String),
}

impl DownloadError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

impl From<DownloadError> for hearth_core::Error {
    fn from(err: DownloadError) -> Self {
        match err {
            DownloadError::Io { path, source } => hearth_core::Error::io(path, source),
            other => hearth_core::Error::Other(other.to_string()),
        }
    }
}
