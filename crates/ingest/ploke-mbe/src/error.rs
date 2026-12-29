use std::fmt;
use std::sync::Arc;

use thiserror::Error;

use crate::bridge::BridgeError;
use crate::ir::FragmentKind;
use crate::token::{Origin, Token};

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
    #[error("`${name}` is a `{kind}`, which `{next}` must not follow")]
    MayNotFollow {
        name: Arc<str>,
        kind: &'static str,
        next: String,
    },
    #[error("`${{..}}` does not have the form of a known expression")]
    BadExpression,
}

/// Why a call has no expansion. rustc refuses it too, except as [`ExpandFault::Tokens`] says.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("`{name}!` cannot be expanded: {fault}")]
pub struct ExpandError {
    pub name: Arc<str>,
    pub fault: Box<ExpandFault>,
}

/// Rules are counted from 0 here, and from 1 in the text. A token of the call is `None` at the end of it.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExpandFault {
    #[error("more than {limit} calls are in each other")]
    TooDeep { limit: usize },
    #[error("a group has only one end, at `{}`", Shown(at))]
    Unbalanced { at: Token },
    #[error("{}", no_match(misses))]
    NoMatch { misses: Vec<Miss> },
    #[error("rule {} cannot be read: {error}", rule + 1)]
    Unreadable { rule: usize, error: RuleError },
    #[error("rule {} can go on in two ways at {}", rule + 1, Place(at))]
    Ambiguous { rule: usize, at: Option<Token> },
    /// The fragment can start there, but goes wrong at `at`. rustc then tries no other rule.
    #[error("rule {} has no `{}` for `${name}` at {}: {message}", rule + 1, kind.name(), Place(at))]
    Fragment {
        rule: usize,
        name: Arc<str>,
        kind: FragmentKind,
        at: Option<Token>,
        message: String,
    },
    /// The call matches, but the rule cannot make its output. `at` is the `$` in the rule.
    #[error("the output of rule {} cannot be made: {fault}", rule + 1)]
    Output {
        rule: usize,
        at: Origin,
        fault: OutputFault,
    },
    /// `syn` cannot take the tokens at all.
    #[error(transparent)]
    Tokens(BridgeError),
}

/// A rule that does not match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Miss {
    pub rule: usize,
    /// How many tokens of the call it matched.
    pub matched: usize,
    /// The token after them.
    pub at: Option<Token>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum OutputFault {
    #[error("`${name}` repeats deeper than it is used")]
    StillRepeats { name: Arc<str> },
    #[error("a repetition has no variable that repeats")]
    NoRepeat,
    #[error("a repetition with `+` has nothing to repeat")]
    Empty,
    #[error("`${}` repeats {} times, but `${}` {} times", names[0], lens[0], names[1], lens[1])]
    Lengths {
        names: [Arc<str>; 2],
        lens: [usize; 2],
    },
    #[error("`${name}` is in no pattern of the rule")]
    NoVariable { name: Arc<str> },
    #[error("the depth must be less than {limit}")]
    Depth { limit: usize },
    #[error("`${name}` does not repeat where it is counted")]
    CountInside { name: Arc<str> },
    #[error("`${name}` is no plain identifier, string or number to put into a name")]
    ConcatPart { name: Arc<str> },
    #[error("`{text}` is no identifier")]
    ConcatName { text: String },
}

struct Place<'t>(&'t Option<Token>);

impl fmt::Display for Place<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(token) => write!(f, "`{}`", Shown(token)),
            None => f.write_str("the end"),
        }
    }
}

/// Shows the rule that came furthest, as rustc does.
fn no_match(misses: &[Miss]) -> String {
    // The first of those that came equally far.
    let furthest = misses.iter().rev().max_by_key(|miss| miss.matched);
    match furthest {
        Some(Miss { rule, at, .. }) => {
            format!(
                "no rule matches, and rule {} stops at {}",
                rule + 1,
                Place(at)
            )
        }
        None => "it has no rule for `!`".to_owned(),
    }
}
