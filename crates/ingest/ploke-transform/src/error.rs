use std::path::PathBuf;

use ploke_error::InternalError;
use thiserror::Error;

impl From<TransformError> for ploke_error::Error {
    fn from(value: TransformError) -> Self {
        ploke_error::Error::TransformError(value.to_string())
    }
}

#[derive(Error, Debug)]
pub enum TransformError {
    #[error(transparent)]
    Internal(#[from] InternalError),

    #[error("Database operation failed: {0}")]
    Database(String),

    #[error("Schema validation failed: {0}")]
    SchemaValidation(String),

    #[error("both a crate and something else would write to the table `{0}`")]
    TableWrittenTwice(String),

    #[error("`{0}` is contained in two modules")]
    ItemInTwoModules(String),

    #[error("no module contains `{0}`")]
    ItemOutsideModules(String),

    #[error("Data transformation failed: {0}")]
    Transformation(String),

    #[error(
        "crate `{name}` is already loaded from {}, so it cannot be loaded from {} at the same time",
        stored.display(),
        parsed.display()
    )]
    CrateInTwoPlaces {
        name: String,
        stored: PathBuf,
        parsed: PathBuf,
    },
}

impl From<cozo::Error> for TransformError {
    fn from(err: cozo::Error) -> Self {
        TransformError::Database(err.to_string())
    }
}
