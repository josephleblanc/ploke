use std::sync::Arc;

#[derive(thiserror::Error, Debug, Clone)]
pub enum EmbedError {
    #[error("Snippet fetch failed: {0}")]
    SnippetFetch(#[from] ploke_io::IoError),

    #[error("Embedding computation failed: {0}")]
    Embedding(String),

    #[error("Database operation failed: {0}")]
    Database(#[from] ploke_db::DbError),

    #[error("Local model error: {0}")]
    LocalModel(String),

    #[error(
        "This build of ploke has no embedding models that run on this computer. Choose one over the network \
         (`/embedding search <model>`), or build ploke with the feature `local_models`"
    )]
    NoLocalModels,

    #[error("Network Error: {0}")]
    Network(String),

    #[error("Feature not implemented: {0}")]
    NotImplemented(String),

    #[error("Dimension mismatch: expected {expected}, got {actual}")]
    DimensionMismatch { expected: usize, actual: usize },

    #[error("Cancelled operation: {0}")]
    Cancelled(String),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("Query error: {0}")]
    QueryError(String),

    #[error("Ploke core error: {0}")]
    PlokeCore(#[from] ploke_error::Error),

    #[error("Broadcast send error: {0}")]
    BroadcastSendError(String),

    #[error("HTTP Error {status} at {url}: {body}")]
    HttpError {
        status: u16,
        body: String,
        url: String,
    },
    #[error("Join handle failed for thread: {0}")]
    JoinFailed(String),

    #[error("Runtime state error: {0}")]
    State(String),

    /// The run is not ended by this.
    #[error(
        "Indexing has no end after {} minutes. The run itself goes on: `/index cancel` ends it before its next batch",
        limit.as_secs() / 60
    )]
    NoEnd { limit: std::time::Duration },
}

impl From<tokio::sync::broadcast::error::SendError<crate::indexer::IndexingStatus>> for EmbedError {
    fn from(e: tokio::sync::broadcast::error::SendError<crate::indexer::IndexingStatus>) -> Self {
        EmbedError::BroadcastSendError(e.to_string())
    }
}

impl From<reqwest::Error> for EmbedError {
    fn from(e: reqwest::Error) -> Self {
        EmbedError::Network(e.to_string())
    }
}

impl From<EmbedError> for ploke_error::Error {
    fn from(e: EmbedError) -> Self {
        ploke_error::Error::Internal(ploke_error::InternalError::EmbedderError(Arc::new(e)))
    }
}

/// Helper to truncate strings for error display
pub fn truncate_string(s: &str, max_len: usize) -> String {
    if s.len() <= max_len {
        s.to_owned()
    } else {
        format!("{}…", &s[..max_len])
    }
}
