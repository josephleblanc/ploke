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
    #[error("`${name}` has the kind {kind:?}, which `{next}` must not follow")]
    MayNotFollow {
        name: String,
        kind: Fragment,
        next: String,
    },
    /// Syntax that rustc does not know either, or only where it stands in another place.
    #[error("`{0}` in a definition is not supported")]
    Unsupported(String),
    /// The stable rustc refuses the whole definition, also if a call needs only another rule.
    #[error("{0} in a definition is unstable")]
    Unstable(String),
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
    #[error("a `${{..}}` asks for depth {0}, and there are not so many repetitions")]
    NoSuchDepth(usize),
    #[error("`${name}` does not repeat where it is counted")]
    NothingToCount { name: String },
    #[error("`${name}` cannot be a part of a name")]
    NoPartOfName { name: String },
    #[error("`{text}` is no name")]
    NoName { text: String },
}

/// What is wrong with an item that has a derive.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DeriveFault {
    /// Of a modelled derive: the rules do not say what it means.
    #[error("the attribute `{name}` is not known")]
    Attribute { name: String },
    #[error("`#[error(transparent)]` needs exactly one field")]
    Transparent,
    /// Of a modelled derive: it stops with an error, or writes something that is none of Rust.
    #[error("`{name}` does not take such an item")]
    Refused { name: String },
    /// `syn` cannot read the item. rustc may, if the syntax is older or newer than `syn` knows.
    #[error("cannot parse the item: {message}")]
    Syntax { message: String },
    #[error("a derive needs a list in ()")]
    NoList,
    #[error("a derive must be the path of a trait")]
    NoPath,
    #[error("the entries of a derive take no arguments")]
    Arguments,
    /// Unstable, and not built.
    #[error("`derive_const` is not supported")]
    Const,
    #[error("this trait cannot be derived for a union")]
    Union,
    #[error("an enum cannot be `packed`")]
    PackedEnum,
    #[error("no derive can be on an item with type parameters and a macro in the type of a field")]
    MacroInField,
    /// rustc would remove what the `cfg` excludes, such as a statement in the length of an array. Not built.
    #[error("a `cfg` inside the type of a field is not supported")]
    ConditionInField,
    #[error("no variant is marked with `#[default]`")]
    NoDefault,
    #[error("a second variant is marked with `#[default]`")]
    TwoDefaults,
    #[error("the variant with `#[default]` must have no fields, and no brackets")]
    DefaultFields,
    #[error("the variant with `#[default]` must not be `#[non_exhaustive]`")]
    DefaultOpen,
    #[error("a variant has `#[default]` twice")]
    DefaultRepeated,
    #[error("`#[default]` takes no arguments")]
    DefaultArguments,
    #[error("only a variant of an enum can have `#[default]`")]
    DefaultPlace,
    #[error("only a struct, an enum or a union can have a derive")]
    Place,
    /// Found by rustc as two impls of the same trait for a type.
    #[error("the item has this derive a second time")]
    Repeated,
}
