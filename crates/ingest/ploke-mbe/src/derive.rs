//! The derives that rustc has built in: what impls they make for a struct, an enum or a union.
//!
//! The measure is `compiler/rustc_builtin_macros/src/deriving` of rustc 1.101. Other derives are macros of a package,
//! which only running them can expand.

mod make;
mod read;
mod search;

use std::fmt;

use crate::error::{DeriveError, DeriveFault};
use crate::token::{CrateName, Token, show};
use read::{Fault, Param, Projection};

/// A derive that this crate expands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BuiltinDerive {
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
}

impl BuiltinDerive {
    pub const ALL: [Self; 9] = [
        Self::Clone,
        Self::Copy,
        Self::Debug,
        Self::Default,
        Self::Eq,
        Self::Hash,
        Self::Ord,
        Self::PartialEq,
        Self::PartialOrd,
    ];

    /// Its name in `std` and `core`. In a file, that name may mean the macro of another package.
    pub fn name(self) -> &'static str {
        match self {
            Self::Clone => "Clone",
            Self::Copy => "Copy",
            Self::Debug => "Debug",
            Self::Default => "Default",
            Self::Eq => "Eq",
            Self::Hash => "Hash",
            Self::Ord => "Ord",
            Self::PartialEq => "PartialEq",
            Self::PartialOrd => "PartialOrd",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|derive| derive.name() == name)
    }
}

/// One entry of a `#[derive(..)]`, as it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivePath {
    tokens: Vec<Token>,
    /// The number of the attribute among the derives of the item.
    list: usize,
    /// In a `#[derive_const(..)]`.
    is_const: bool,
}

impl DerivePath {
    /// Never empty. They have the place in the file.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }
}

impl fmt::Display for DerivePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        show(&self.tokens, f)
    }
}

/// A struct, enum or union, as far as a derive needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeriveItem {
    kind: ItemKind,
    name: Vec<Token>,
    params: Vec<Param>,
    predicates: Vec<Vec<Token>>,
    /// The types in the fields that begin with a type parameter, or why they cannot be found.
    projections: Result<Vec<Projection>, Fault>,
    has_fields: bool,
    /// The `repr` that says `packed`.
    packed: Option<Token>,
    /// Whether a variant is marked with `#[default]`, or why `derive(Default)` refuses the item.
    default: Result<bool, Fault>,
    /// The attributes that its impls have as well, without `#[` and `]`.
    lints: Vec<Vec<Token>>,
    derives: Vec<DerivePath>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Struct,
    Enum,
    Union,
}

/// One entry of a `#[derive(..)]`, with what became of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub path: DerivePath,
    pub outcome: DeriveOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeriveOutcome {
    Made(Vec<DerivedImpl>),
    /// The path is no [`BuiltinDerive`], so it was not expanded, and the item has impls that nobody has listed.
    NotBuiltIn,
    Refused(DeriveError),
}

/// An impl as rustc makes it, except that **each method has an empty body**.
///
/// What is copied from the item has its origin there, and all that the derive adds has none. So
/// [`InCall::find`](crate::InCall::find) never takes one for text of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedImpl {
    tokens: Vec<Token>,
    is_internal: bool,
}

impl DerivedImpl {
    /// One `impl` item, with its attributes.
    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// Whether the trait is one that only the compiler and `core` may name: `StructuralPartialEq` or `TrivialClone`.
    pub fn is_internal(&self) -> bool {
        self.is_internal
    }
}

impl DeriveItem {
    /// Reads an item with all its attributes. `None` if a `cfg` on it is false.
    ///
    /// rustc removes what a `cfg` excludes before a derive sees the item. So `condition` gets the text inside each
    /// `cfg(..)`, and the first argument of each `cfg_attr(..)`, and says whether it holds.
    pub fn read(
        tokens: &[Token],
        condition: impl Fn(&str) -> Result<bool, String> + Sync,
    ) -> Result<Option<Self>, DeriveError> {
        read::read(tokens, &condition)
    }

    /// The entries of all `#[derive(..)]` on the item, in order.
    pub fn derives(&self) -> &[DerivePath] {
        &self.derives
    }

    /// Makes the impls, with a result for each of [`Self::derives`].
    ///
    /// `lookup` says which macro a path means where the item stands, and `None` for one of another package. `core` is
    /// the package that has the traits.
    pub fn expand(
        &self,
        core: &CrateName,
        lookup: impl Fn(&DerivePath) -> Option<BuiltinDerive>,
    ) -> Vec<Derived> {
        let found: Vec<_> = self.derives.iter().map(lookup).collect();
        // As in rustc, a `Clone` does not see a `Copy` in a later attribute.
        let copy = self.derives.iter().zip(&found);
        let copy = copy.filter(|(_, found)| **found == Some(BuiltinDerive::Copy));
        let copy = copy.map(|(path, _)| path.list).min();
        let expanded = self.derives.iter().zip(&found).map(|(path, found)| {
            let is_copy = copy.is_some_and(|list| list <= path.list);
            let outcome = match found {
                None => DeriveOutcome::NotBuiltIn,
                Some(_) if path.is_const => DeriveOutcome::Refused(DeriveError {
                    at: path.tokens.first().cloned(),
                    fault: DeriveFault::Const,
                }),
                Some(derive) => match self.make(*derive, is_copy, core) {
                    Ok(impls) => DeriveOutcome::Made(impls),
                    Err((at, fault)) => DeriveOutcome::Refused(DeriveError {
                        at: at.or_else(|| path.tokens.first().cloned()),
                        fault,
                    }),
                },
            };
            let path = path.clone();
            Derived { path, outcome }
        });
        expanded.collect()
    }
}
