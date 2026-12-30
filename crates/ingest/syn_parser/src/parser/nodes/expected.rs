//! What tests expect of parsed nodes.
//!
//! `derive(ExpectedData)` makes a type of table rows for a node, such as [`super::ExpectedStructNode`]. A row
//! has every field of the node, and the type of a field says how it is compared. So a new field stops the
//! compiler until its type has a rule here and each row has a value. The exceptions are written on the field:
//!
//! - `#[expected(skip = "why, or where it is tested")]`: not in the row.
//! - `#[expected(fields_count: usize = Vec::len)]`: the row has `fields_count`, compared with
//!   `Vec::len(&node.fields)`.
//! - `#[expected(text)]` on the span: the row has `text`, an [`ItemText`].
//! - `#[expected(hash)]` on the tracking hash, which a test makes again from that text.

use std::fmt;
use std::path::PathBuf;

use ploke_core::TrackingHash;

use super::{
    Abi, AssocConstNode, AssocTypeNode, Attribute, ImportKind, ImportNode, ItemSpan, MacroKind,
    MethodNode, ModuleKind,
};
use crate::parser::types::{
    AssociatedTypeBound, GenericParamKind, GenericParamNode, VisibilityKind, WherePredicate,
};

/// A value of a node that differs from the row of a test table.
#[derive(Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// Place in the node, such as `fields[0].visibility`.
    pub at: String,
    pub expected: String,
    pub found: String,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            at,
            expected,
            found,
        } = self;
        write!(f, "{at}: expected {expected}, found {found}")
    }
}

/// `assert_eq!` prints this.
impl fmt::Debug for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A type whose values can be compared with what a test table says.
pub trait HasExpected {
    type Expected;

    /// Adds what differs to `found`. `at` is the place of this value in the node.
    fn compare(&self, expected: &Self::Expected, at: &str, found: &mut Vec<Mismatch>);
}

/// Where an item stands in its file: from the next `first` after `after`, to the end of the next `last`. A text that is
/// found in a wrong place cannot hide a mistake: it gives another span than the node has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemText {
    /// Empty if the first `first` of the file is meant.
    pub after: &'static str,
    pub first: &'static str,
    /// Empty if the item ends with `first`.
    pub last: &'static str,
}

impl ItemText {
    /// For the module of a file.
    pub const FILE: Self = Self {
        after: "",
        first: "",
        last: "",
    };

    /// For a `first` that the file has before the item too.
    pub fn after(self, after: &'static str) -> Self {
        Self { after, ..self }
    }

    pub fn find(&self, file: &str) -> Result<(usize, usize), String> {
        if *self == Self::FILE {
            return Ok((0, file.len()));
        }
        let find = |text: &str, from: usize| {
            let place = file[from..].find(text).map(|place| from + place);
            place.ok_or_else(|| format!("{text:?} does not follow"))
        };
        let from = find(self.after, 0)? + self.after.len();
        let start = find(self.first, from)?;
        let rest = start + self.first.len();
        Ok((start, find(self.last, rest)? + self.last.len()))
    }
}

/// A node that stands for a piece of its file.
pub trait InFile: HasExpected {
    fn span(&self) -> ItemSpan;
    /// `None` for a kind of node without a field for it.
    fn hash(&self) -> Option<&Option<TrackingHash>>;
    fn text(row: &Self::Expected) -> ItemText;
}

/// The place of a field inside the value at `at`.
pub fn field_at(at: &str, field: &str) -> String {
    match at {
        "" => field.to_string(),
        _ => format!("{at}.{field}"),
    }
}

fn differs(at: &str, expected: impl fmt::Debug, actual: impl fmt::Debug) -> Mismatch {
    Mismatch {
        at: at.to_string(),
        expected: format!("{expected:?}"),
        found: format!("{actual:?}"),
    }
}

/// Types that a table writes as they are.
macro_rules! written_as_is {
    ($($name:ty),*) => {$(
        impl HasExpected for $name {
            type Expected = Self;

            fn compare(&self, expected: &Self, at: &str, found: &mut Vec<Mismatch>) {
                if self != expected {
                    found.push(differs(at, expected, self));
                }
            }
        }
    )*};
}

written_as_is!(
    Abi,
    bool,
    usize,
    VisibilityKind,
    Attribute,
    ImportKind,
    MacroKind
);

impl HasExpected for String {
    type Expected = &'static str;

    fn compare(&self, expected: &&'static str, at: &str, found: &mut Vec<Mismatch>) {
        if self != expected {
            found.push(differs(at, expected, self));
        }
    }
}

/// A table gives the end of a path, since the start depends on the machine.
impl HasExpected for PathBuf {
    type Expected = &'static str;

    fn compare(&self, expected: &&'static str, at: &str, found: &mut Vec<Mismatch>) {
        if !self.ends_with(expected) {
            found.push(differs(at, expected, self));
        }
    }
}

impl<T: HasExpected<Expected: fmt::Debug> + fmt::Debug> HasExpected for Option<T> {
    type Expected = Option<T::Expected>;

    fn compare(&self, expected: &Self::Expected, at: &str, found: &mut Vec<Mismatch>) {
        match (self, expected) {
            (Some(actual), Some(expected)) => actual.compare(expected, at, found),
            (None, None) => {}
            _ => found.push(differs(at, expected, self)),
        }
    }
}

impl<T: HasExpected<Expected: fmt::Debug> + fmt::Debug> HasExpected for Vec<T> {
    type Expected = Vec<T::Expected>;

    fn compare(&self, expected: &Self::Expected, at: &str, found: &mut Vec<Mismatch>) {
        if self.len() != expected.len() {
            found.push(differs(at, expected, self));
            return;
        }
        for (index, (actual, expected)) in self.iter().zip(expected).enumerate() {
            actual.compare(expected, &format!("{at}[{index}]"), found);
        }
    }
}

/// [`ModuleKind`] in a test table.
#[derive(Debug, Clone, PartialEq)]
pub enum ExpectedModuleKind {
    FileBased {
        file_path: &'static str,
        items_count: usize,
        file_attrs: Vec<Attribute>,
        file_docs_is_some: bool,
    },
    Inline {
        items_count: usize,
    },
    Declaration,
}

impl HasExpected for ModuleKind {
    type Expected = ExpectedModuleKind;

    fn compare(&self, expected: &ExpectedModuleKind, at: &str, found: &mut Vec<Mismatch>) {
        use ExpectedModuleKind as Row;
        let place = |field| field_at(at, field);
        match (self, expected) {
            (
                Self::FileBased {
                    items,
                    file_path,
                    // Of the whole file, like the hash and the span of an item.
                    file_hash: _,
                    file_attrs,
                    file_docs,
                },
                Row::FileBased {
                    file_path: path_end,
                    items_count,
                    file_attrs: row_attrs,
                    file_docs_is_some,
                },
            ) => {
                file_path.compare(path_end, &place("file_path"), found);
                let docs = file_docs.is_some();
                items
                    .len()
                    .compare(items_count, &place("items_count"), found);
                file_attrs.compare(row_attrs, &place("file_attrs"), found);
                docs.compare(file_docs_is_some, &place("file_docs_is_some"), found);
            }
            // The span is that of the module, which its row gives.
            (Self::Inline { items, span: _ }, Row::Inline { items_count }) => {
                items
                    .len()
                    .compare(items_count, &place("items_count"), found);
            }
            (
                Self::Declaration {
                    // The same.
                    declaration_span: _,
                    // Set when the files are linked, after what these tables describe.
                    resolved_definition: _,
                },
                Row::Declaration,
            ) => {}
            _ => found.push(differs(at, expected, self)),
        }
    }
}

/// [`GenericParamNode`] in a test table. The types of bounds, defaults and constants are checked in
/// `type_relations_v2`.
#[derive(Debug, Clone, PartialEq)]
pub enum ExpectedGenericParam {
    Type {
        name: &'static str,
        bounds_count: usize,
        lifetimes: Vec<&'static str>,
        has_default: bool,
    },
    Lifetime {
        name: &'static str,
        bounds: Vec<&'static str>,
    },
    Const {
        name: &'static str,
        default: Option<&'static str>,
    },
}

impl HasExpected for GenericParamNode {
    type Expected = ExpectedGenericParam;

    fn compare(&self, expected: &ExpectedGenericParam, at: &str, found: &mut Vec<Mismatch>) {
        use ExpectedGenericParam as Row;
        let place = |field| field_at(at, field);
        match (&self.kind, expected) {
            (
                GenericParamKind::Type {
                    name,
                    bounds,
                    lifetimes,
                    default,
                },
                Row::Type {
                    name: row_name,
                    bounds_count,
                    lifetimes: row_lifetimes,
                    has_default,
                },
            ) => {
                name.compare(row_name, &place("name"), found);
                let count = bounds.len();
                count.compare(bounds_count, &place("bounds_count"), found);
                lifetimes.compare(row_lifetimes, &place("lifetimes"), found);
                let some = default.is_some();
                some.compare(has_default, &place("has_default"), found);
            }
            (
                GenericParamKind::Lifetime { name, bounds },
                Row::Lifetime {
                    name: row_name,
                    bounds: row_bounds,
                },
            ) => {
                name.compare(row_name, &place("name"), found);
                bounds.compare(row_bounds, &place("bounds"), found);
            }
            (
                GenericParamKind::Const {
                    name,
                    type_id: _,
                    default,
                },
                Row::Const {
                    name: row_name,
                    default: row_default,
                },
            ) => {
                name.compare(row_name, &place("name"), found);
                default.compare(row_default, &place("default"), found);
            }
            _ => found.push(differs(at, expected, &self.kind)),
        }
    }
}

// Functions for `#[expected(column: Type = function)]`.

/// The names of methods, which have rows of their own.
pub(super) fn method_names(methods: &[MethodNode]) -> Vec<String> {
    methods.iter().map(|method| method.name.clone()).collect()
}

pub(super) fn const_names(constants: &[AssocConstNode]) -> Vec<String> {
    let names = constants.iter().map(|constant| constant.name.clone());
    names.collect()
}

pub(super) fn type_names(types: &[AssocTypeNode]) -> Vec<String> {
    types.iter().map(|item| item.name.clone()).collect()
}

/// The names that imports give, which have rows of their own.
pub(super) fn visible_names(imports: &[ImportNode]) -> Vec<String> {
    let names = imports.iter().map(|import| import.visible_name.clone());
    names.collect()
}

/// How many bounds each `where` predicate has. Their types are checked in `type_relations_v2`.
pub(super) fn bound_counts(predicates: &[WherePredicate]) -> Vec<usize> {
    let counts = predicates.iter().map(|predicate| match predicate {
        WherePredicate::Type(predicate) => predicate.bounds.len() + predicate.lifetimes.len(),
        WherePredicate::Lifetime { bounds, .. } => bounds.len(),
    });
    counts.collect()
}

/// The associated type of each bound, whose own type is checked in `type_relations_v2`.
pub(super) fn bounded_types(bounds: &[AssociatedTypeBound]) -> Vec<String> {
    let names = bounds
        .iter()
        .map(|bound| bound.associated_type_name.clone());
    names.collect()
}
