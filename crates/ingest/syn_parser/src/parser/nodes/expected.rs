//! What tests expect of parsed nodes.
//!
//! `derive(ExpectedData)` makes a type of table rows for a node, such as [`super::ExpectedStructNode`]. A row
//! has every field of the node, and the type of a field says how it is compared. So a new field stops the
//! compiler until its type has a rule here and each row has a value. The exceptions are written on the field:
//!
//! - `#[expected(skip = "why, or where it is tested")]`: not in the row.
//! - `#[expected(fields_count: usize = Vec::len)]`: the row has `fields_count`, compared with
//!   `Vec::len(&node.fields)`.

use std::fmt;
use std::path::PathBuf;

use super::{Attribute, ImportKind, ModuleKind};
use crate::parser::types::VisibilityKind;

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

written_as_is!(bool, usize, VisibilityKind, Attribute, ImportKind);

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
        file_attrs_count: usize,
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
                    file_attrs_count,
                    file_docs_is_some,
                },
            ) => {
                file_path.compare(path_end, &place("file_path"), found);
                let docs = file_docs.is_some();
                items
                    .len()
                    .compare(items_count, &place("items_count"), found);
                let attrs = file_attrs.len();
                attrs.compare(file_attrs_count, &place("file_attrs_count"), found);
                docs.compare(file_docs_is_some, &place("file_docs_is_some"), found);
            }
            (Self::Inline { items, span: _ }, Row::Inline { items_count }) => {
                items
                    .len()
                    .compare(items_count, &place("items_count"), found);
            }
            (
                Self::Declaration {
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
