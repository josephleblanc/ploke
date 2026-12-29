//! Type aliases outside of impls and traits.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{ExpectedGenericParam, HashOf, Src};
use syn_parser::parser::nodes::{ExpectedTypeAliasNode, TypeAliasNode};
use syn_parser::parser::types::VisibilityKind::{self, *};

use super::parts::{
    attribute, default_const, lifetime_param, outlives, type_param, where_predicate,
};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static TYPE_ALIASES: LazyLock<Table<TypeAliasNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

/// An alias of `fixture_nodes/src/type_alias.rs`. The rows of other files write out what differs.
const ALIASES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_nodes",
    relative_file_path: "src/type_alias.rs",
    ident: "",
    expected_path: &["crate", "type_alias"],
    item_kind: ItemKind::TypeAlias,
    expected_cfg: None,
};
const INNER: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "type_alias", "inner"],
    ..ALIASES
};
const TYPES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_types",
    relative_file_path: "src/lib.rs",
    expected_path: &["crate"],
    ..ALIASES
};
const TYPES_INNER: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "duplicate_names"],
    ..TYPES
};

/// An alias without generic parameters, attributes, a doc comment and conditions. A row writes out what differs.
fn plain(
    name: &'static str,
    visibility: VisibilityKind,
    text: &'static str,
) -> ExpectedTypeAliasNode {
    ExpectedTypeAliasNode {
        name,
        span: Src::Whole(text),
        visibility,
        generic_params: vec![],
        where_predicates: vec![],
        attributes: vec![],
        docstring: None,
        tracking_hash: Some(HashOf::Source),
        cfgs: vec![],
    }
}

fn rows() -> Vec<Row<TypeAliasNode>> {
    vec![
        row(
            "crate::type_alias::SimpleId",
            ParanoidArgs {
                ident: "SimpleId",
                ..ALIASES
            },
            plain("SimpleId", Public, "pub type SimpleId = u64;"),
        ),
        row(
            "crate::type_alias::InternalCounter",
            ParanoidArgs {
                ident: "InternalCounter",
                ..ALIASES
            },
            plain("InternalCounter", Inherited, "type InternalCounter = i32;"),
        ),
        row(
            "crate::type_alias::CrateBuffer",
            ParanoidArgs {
                ident: "CrateBuffer",
                ..ALIASES
            },
            plain(
                "CrateBuffer",
                Crate,
                "pub(crate) type CrateBuffer = Vec<u8>;",
            ),
        ),
        row(
            "crate::type_alias::Point",
            ParanoidArgs {
                ident: "Point",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                docstring: Some("Documented public alias for a tuple type"),
                ..plain(
                    "Point",
                    Public,
                    "/// Documented public alias for a tuple type\npub type Point = (i32, i32);",
                )
            },
        ),
        row(
            "crate::type_alias::GenericContainer",
            ParanoidArgs {
                ident: "GenericContainer",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![type_param("T", 0)],
                ..plain(
                    "GenericContainer",
                    Public,
                    "pub type GenericContainer<T> = Vec<T>;",
                )
            },
        ),
        row(
            "crate::type_alias::DisplayableContainer",
            ParanoidArgs {
                ident: "DisplayableContainer",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![type_param("T", 1)],
                ..plain(
                    "DisplayableContainer",
                    Public,
                    "pub type DisplayableContainer<T: std::fmt::Display> = Vec<T>;",
                )
            },
        ),
        row(
            "crate::type_alias::Mapping",
            ParanoidArgs {
                ident: "Mapping",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![type_param("K", 0), type_param("V", 0)],
                ..plain(
                    "Mapping",
                    Public,
                    "pub type Mapping<K, V> = std::collections::HashMap<K, V>;",
                )
            },
        ),
        row(
            "crate::type_alias::MathOperation",
            ParanoidArgs {
                ident: "MathOperation",
                ..ALIASES
            },
            plain(
                "MathOperation",
                Inherited,
                "type MathOperation = fn(i32, i32) -> i32;",
            ),
        ),
        row(
            "crate::type_alias::OldId",
            ParanoidArgs {
                ident: "OldId",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                attributes: vec![attribute("deprecated", &["note = \"Use NewId instead\""])],
                ..plain(
                    "OldId",
                    Public,
                    "#[deprecated(note = \"Use NewId instead\")]\npub type OldId = String;",
                )
            },
        ),
        row(
            "crate::type_alias::IdAlias",
            ParanoidArgs {
                ident: "IdAlias",
                ..ALIASES
            },
            plain("IdAlias", Public, "pub type IdAlias = SimpleId;"),
        ),
        row(
            "crate::type_alias::ComplexGeneric",
            ParanoidArgs {
                ident: "ComplexGeneric",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![type_param("T", 0)],
                // `Clone + Send + 'static`.
                where_predicates: vec![where_predicate(3)],
                ..plain(
                    "ComplexGeneric",
                    Public,
                    "pub type ComplexGeneric<T>\nwhere\n    T: Clone + Send + 'static,\n= Option<T>;",
                )
            },
        ),
        row(
            "crate::type_alias::inner::InnerSecret",
            ParanoidArgs {
                ident: "InnerSecret",
                ..INNER
            },
            plain("InnerSecret", Inherited, "type InnerSecret = bool;"),
        ),
        row(
            "crate::type_alias::inner::InnerPublic",
            ParanoidArgs {
                ident: "InnerPublic",
                ..INNER
            },
            plain("InnerPublic", Public, "pub type InnerPublic = f64;"),
        ),
        row(
            "crate::type_alias::inner::OuterPoint",
            ParanoidArgs {
                ident: "OuterPoint",
                ..INNER
            },
            plain(
                "OuterPoint",
                Restricted(vec!["super".to_string()]),
                "pub(super) type OuterPoint = super::Point;",
            ),
        ),
        row(
            "crate::type_alias::UseInner",
            ParanoidArgs {
                ident: "UseInner",
                ..ALIASES
            },
            plain("UseInner", Inherited, "type UseInner = inner::InnerPublic;"),
        ),
        row(
            "crate::type_alias::UseOuterPoint",
            ParanoidArgs {
                ident: "UseOuterPoint",
                ..ALIASES
            },
            plain(
                "UseOuterPoint",
                Inherited,
                "type UseOuterPoint = inner::OuterPoint;",
            ),
        ),
        row(
            "crate::type_alias::StrSlice",
            ParanoidArgs {
                ident: "StrSlice",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![lifetime_param("a", vec![])],
                ..plain("StrSlice", Public, "pub type StrSlice<'a> = &'a str;")
            },
        ),
        row(
            "crate::type_alias::MutStrSlice",
            ParanoidArgs {
                ident: "MutStrSlice",
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![lifetime_param("a", vec![])],
                ..plain(
                    "MutStrSlice",
                    Public,
                    "pub type MutStrSlice<'a> = &'a mut str;",
                )
            },
        ),
        row(
            "crate::type_alias::ConstRawPtr",
            ParanoidArgs {
                ident: "ConstRawPtr",
                ..ALIASES
            },
            plain("ConstRawPtr", Inherited, "type ConstRawPtr = *const u8;"),
        ),
        row(
            "crate::type_alias::MutRawPtr",
            ParanoidArgs {
                ident: "MutRawPtr",
                ..ALIASES
            },
            plain("MutRawPtr", Inherited, "type MutRawPtr = *mut u8;"),
        ),
        row(
            "crate::type_alias::ByteArray",
            ParanoidArgs {
                ident: "ByteArray",
                ..ALIASES
            },
            plain("ByteArray", Public, "pub type ByteArray = [u8; 256];"),
        ),
        row(
            "crate::type_alias::DynDrawable",
            ParanoidArgs {
                ident: "DynDrawable",
                ..ALIASES
            },
            plain(
                "DynDrawable",
                Public,
                "pub type DynDrawable = dyn std::fmt::Debug;",
            ),
        ),
        row(
            "crate::const_static::MyInt",
            ParanoidArgs {
                ident: "MyInt",
                relative_file_path: "src/const_static.rs",
                expected_path: &["crate", "const_static"],
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                docstring: Some("Type alias used in a constant."),
                ..plain(
                    "MyInt",
                    Inherited,
                    "/// Type alias used in a constant.\ntype MyInt = i32;",
                )
            },
        ),
        row(
            "crate::unions::UseInnerUnion",
            ParanoidArgs {
                ident: "UseInnerUnion",
                relative_file_path: "src/unions.rs",
                expected_path: &["crate", "unions"],
                ..ALIASES
            },
            plain(
                "UseInnerUnion",
                Inherited,
                "type UseInnerUnion = inner::InnerPublic;",
            ),
        ),
        // These seven are there twice, with the same text. The ID of a row says which one is meant, and the module that
        // contains the alias is checked too. The span is either of the two.
        row(
            "crate::NamedType",
            ParanoidArgs {
                ident: "NamedType",
                ..TYPES
            },
            plain("NamedType", Public, "pub type NamedType = i32;"),
        ),
        row(
            "crate::QualifiedPath",
            ParanoidArgs {
                ident: "QualifiedPath",
                ..TYPES
            },
            plain(
                "QualifiedPath",
                Public,
                "pub type QualifiedPath = std::collections::HashMap<String, i32>;",
            ),
        ),
        row(
            "crate::Point",
            ParanoidArgs {
                ident: "Point",
                ..TYPES
            },
            plain("Point", Public, "pub type Point = (i32, i32);"),
        ),
        row(
            "crate::Buffer",
            ParanoidArgs {
                ident: "Buffer",
                ..TYPES
            },
            plain("Buffer", Public, "pub type Buffer = [u8; 1024];"),
        ),
        row(
            "crate::MathOperation",
            ParanoidArgs {
                ident: "MathOperation",
                ..TYPES
            },
            plain(
                "MathOperation",
                Public,
                "pub type MathOperation = fn(i32, i32) -> i32;",
            ),
        ),
        row(
            "crate::DrawableRef",
            ParanoidArgs {
                ident: "DrawableRef",
                ..TYPES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![lifetime_param("a", vec![])],
                ..plain(
                    "DrawableRef",
                    Public,
                    "pub type DrawableRef<'a> = &'a dyn Drawable;",
                )
            },
        ),
        row(
            "crate::ParenType",
            ParanoidArgs {
                ident: "ParenType",
                ..TYPES
            },
            plain("ParenType", Public, "pub type ParenType = (i32);"),
        ),
        row(
            "crate::duplicate_names::NamedType",
            ParanoidArgs {
                ident: "NamedType",
                ..TYPES_INNER
            },
            plain("NamedType", Public, "pub type NamedType = i32;"),
        ),
        row(
            "crate::duplicate_names::QualifiedPath",
            ParanoidArgs {
                ident: "QualifiedPath",
                ..TYPES_INNER
            },
            plain(
                "QualifiedPath",
                Public,
                "pub type QualifiedPath = std::collections::HashMap<String, i32>;",
            ),
        ),
        row(
            "crate::duplicate_names::Point",
            ParanoidArgs {
                ident: "Point",
                ..TYPES_INNER
            },
            plain("Point", Public, "pub type Point = (i32, i32);"),
        ),
        row(
            "crate::duplicate_names::Buffer",
            ParanoidArgs {
                ident: "Buffer",
                ..TYPES_INNER
            },
            plain("Buffer", Public, "pub type Buffer = [u8; 1024];"),
        ),
        row(
            "crate::duplicate_names::MathOperation",
            ParanoidArgs {
                ident: "MathOperation",
                ..TYPES_INNER
            },
            plain(
                "MathOperation",
                Public,
                "pub type MathOperation = fn(i32, i32) -> i32;",
            ),
        ),
        row(
            "crate::duplicate_names::DrawableRef",
            ParanoidArgs {
                ident: "DrawableRef",
                ..TYPES_INNER
            },
            ExpectedTypeAliasNode {
                generic_params: vec![lifetime_param("a", vec![])],
                ..plain(
                    "DrawableRef",
                    Public,
                    "pub type DrawableRef<'a> = &'a dyn Drawable;",
                )
            },
        ),
        row(
            "crate::duplicate_names::ParenType",
            ParanoidArgs {
                ident: "ParenType",
                ..TYPES_INNER
            },
            plain("ParenType", Public, "pub type ParenType = (i32);"),
        ),
        row(
            "fixture_rare_items::Pair",
            ParanoidArgs {
                ident: "Pair",
                fixture: "fixture_rare_items",
                relative_file_path: "src/traits.rs",
                expected_path: &["crate", "traits"],
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..ALIASES
            },
            ExpectedTypeAliasNode {
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    lifetime_param("b", vec!["a"]),
                    ExpectedGenericParam::Type {
                        name: "T",
                        // `Clone + 'a`.
                        bounds_count: 2,
                        default_is_some: true,
                    },
                    default_const("N", "2"),
                ],
                // `T: Debug + Display`, `Option<T>: Clone` and `'b: 'a`.
                where_predicates: vec![
                    where_predicate(2),
                    where_predicate(1),
                    outlives("b", vec!["a"]),
                ],
                attributes: vec![attribute("deprecated", &[])],
                docstring: Some("Every kind of generic parameter, an attribute and a condition."),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    "Pair",
                    Restricted(vec!["crate".to_string(), "traits".to_string()]),
                    "/// Every kind of generic parameter, an attribute and a condition.\n#[deprecated]\n#[cfg(not(feature = \"absent\"))]\npub(in crate::traits) type Pair<'a, 'b: 'a, T: Clone + 'a = u8, const N: usize = 2>\nwhere\n    T: Debug + Display,\n    Option<T>: Clone,\n    'b: 'a,\n= (&'a [T; N], &'b str);",
                )
            },
        ),
    ]
}
