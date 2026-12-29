//! Which variants of an enum occur in the fixtures.
//!
//! [`variants!`](crate::variants!) names every variant of an enum, and does not compile when one is not listed.
//! [`Seen`] then finds those that no fixture has.

use std::collections::BTreeMap;

use ploke_core::ItemKind;

/// `variants!(TypeNodes: TypeNode { Named, Reference, .. })` makes `TypeNodes::ALL`, the names of all variants, and
/// `TypeNodes::name(&node)`. With `unit` in front, for an enum without fields, also `VALUES`.
#[macro_export]
macro_rules! variants {
    ($list:ident: $enum:ty { $($variant:ident),+ $(,)? }) => {
        pub struct $list;

        impl $list {
            pub const ALL: &'static [&'static str] = &[$(stringify!($variant)),+];

            pub fn name(value: &$enum) -> &'static str {
                type Listed = $enum;
                // Without a wildcard, so that a new variant does not compile until it is listed.
                match value {
                    $(Listed::$variant { .. } => stringify!($variant)),+
                }
            }
        }
    };
    (unit $list:ident: $enum:ty { $($variant:ident),+ $(,)? }) => {
        $crate::variants!($list: $enum { $($variant),+ });

        impl $list {
            pub const VALUES: &'static [$enum] = &[$(<$enum>::$variant),+];
        }
    };
}

variants!(unit ItemKinds: ItemKind {
    Function, Method, AssocConst, AssocType, Struct, Enum, Union, TypeAlias, Trait, Impl, Module, Field, Variant,
    GenericParam, Const, Static, Macro, Import, ExternCrate,
});

/// The names that occur, each with the first fixture that has it.
#[derive(Default)]
pub struct Seen(BTreeMap<String, String>);

impl Seen {
    pub fn add(&mut self, name: impl Into<String>, fixture: &str) {
        let first = self.0.entry(name.into());
        first.or_insert_with(|| fixture.to_string());
    }

    /// Fails if one of `all` occurs nowhere, unless `never_made` lists it. A listed one must not occur.
    pub fn assert_all<S: AsRef<str>>(&self, all: &[S], never_made: &[&str]) {
        let all: Vec<_> = all.iter().map(AsRef::as_ref).collect();
        let mut problems = Vec::new();
        for name in &all {
            match (self.0.get(*name), never_made.contains(name)) {
                (Some(_), false) | (None, true) => {}
                (None, false) => problems.push(format!("in no fixture: {name}")),
                (Some(fixture), true) => problems.push(format!(
                    "the pipeline makes it now, so it needs a case: {name}, in {fixture}"
                )),
            }
        }
        let known = never_made.iter().copied();
        let known = known.chain(self.0.keys().map(String::as_str));
        let unknown = known.filter(|name| !all.contains(name));
        problems.extend(unknown.map(|name| format!("no such variant: {name}")));
        assert!(problems.is_empty(), "\n{}\n", problems.join("\n"));
    }
}
