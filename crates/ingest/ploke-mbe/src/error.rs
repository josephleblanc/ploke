use thiserror::Error;

use crate::fragment::Fragment;

/// Why the definition of a macro cannot be used.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DefinitionError {
    #[error("expected {expected} in the definition, found `{found}`")]
    Expected {
        expected: &'static str,
        found: String,
    },
    #[error("`${name}` has no kind, or one that does not exist: `{kind}`")]
    NoSuchFragment { name: String, kind: String },
    #[error("`${name}` is bound twice in one rule")]
    BoundTwice { name: String },
    #[error("a repetition can match nothing, so it would never end")]
    RepeatsNothing,
    /// Syntax that is not stable Rust.
    #[error("`{0}` in a definition is not supported")]
    Unsupported(String),
}

/// Why a call has no result. In a crate that compiles, only `Definition` and `Unparsable` can happen.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExpandError {
    #[error("no rule matches; the best one stops at `{found}`")]
    NoRule { found: String },
    #[error("the call can be read in more than one way at `{found}`")]
    TwoWays { found: String },
    #[error("`{found}` is no {kind:?}: {message}")]
    Unparsable {
        kind: Fragment,
        found: String,
        message: String,
    },
    #[error("`${name}` still repeats where it is used")]
    StillRepeats { name: String },
    #[error("a repetition has no name that repeats")]
    NothingRepeats,
    #[error("names in one repetition repeat {0} and {1} times")]
    DifferentLengths(usize, usize),
    #[error("a repetition with `+` is empty")]
    EmptyRepetition,
}
