use std::fmt;
use std::sync::Arc;

use thiserror::Error;

use crate::token::Token;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MbeError {
    #[error("macro `{name}` has no rules")]
    NoRules { name: Arc<str> },

    #[error("failed to parse expanded items: {message}")]
    StructuralParse { message: String },
}

/// Why a rule cannot be read, and at which token. The token has the place in the file.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("{fault} at `{}`", Shown(at))]
pub struct RuleError {
    pub at: Token,
    pub fault: RuleFault,
}

struct Shown<'t>(&'t Token);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::token::show(std::slice::from_ref(self.0), f)
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RuleFault {
    #[error("a group has only one end")]
    Unbalanced,
    #[error("the pattern of a rule must be in (), [] or {{}}")]
    NoMatcher,
    #[error("`=>` is missing after the pattern")]
    NoArrow,
    #[error("the output of a rule must be in (), [] or {{}}")]
    NoTranscriber,
    #[error("`;` is missing after a rule")]
    NoSemicolon,
    #[error("the arguments of an `attr` or `derive` rule must be in ()")]
    NoArguments,
    #[error("a `derive` rule takes no arguments")]
    DeriveArguments,
    #[error("`$` must be followed by a name or a repetition")]
    LoneDollar,
    #[error("`${name}` in a pattern has no kind")]
    NoKind { name: Arc<str> },
    #[error("`${name}` has the kind `{kind}`, which does not exist")]
    BadKind { name: Arc<str>, kind: Arc<str> },
    #[error("`${name}` is bound twice")]
    BoundTwice { name: Arc<str> },
    #[error("a repetition must end in `*`, `+` or `?`")]
    NoCount,
    #[error("a repetition with `?` takes no separator")]
    OptionalSeparator,
    #[error("a repetition can match nothing, and would do so forever")]
    EmptyRepeat,
    #[error("`${{..}}` does not have the form of a known expression")]
    BadExpression,
}
