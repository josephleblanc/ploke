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

    #[error(
        "package `{package}`: two items have one key in the table `{table}`, {key}: one with {}, the other with {}. \
         This is a fault in ploke; storing the package would lose one of them",
        contents[0],
        contents[1]
    )]
    TwoContents {
        package: String,
        table: String,
        /// The columns of the key, with the name of an item beside its ID where it is known.
        key: String,
        /// Of both rows, the name and what differs.
        contents: [String; 2],
    },

    #[error(
        "`{0}` has to be stored together with the packages that it depends on and those that depend on it"
    )]
    HasNeighbours(String),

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
