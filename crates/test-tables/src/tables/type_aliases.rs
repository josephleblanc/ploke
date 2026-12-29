//! Type aliases outside of impls and traits.

use std::sync::LazyLock;

use syn_parser::parser::nodes::TypeAliasNode;

use crate::table::{Row, Table};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 38] = [
    "fixture_types/src/lib.rs crate::NamedType",
    "fixture_types/src/lib.rs crate::QualifiedPath",
    "fixture_types/src/lib.rs crate::Point",
    "fixture_types/src/lib.rs crate::Buffer",
    "fixture_types/src/lib.rs crate::MathOperation",
    "fixture_types/src/lib.rs crate::DrawableRef",
    "fixture_types/src/lib.rs crate::ParenType",
    "fixture_types/src/lib.rs crate::duplicate_names::NamedType",
    "fixture_types/src/lib.rs crate::duplicate_names::QualifiedPath",
    "fixture_types/src/lib.rs crate::duplicate_names::Point",
    "fixture_types/src/lib.rs crate::duplicate_names::Buffer",
    "fixture_types/src/lib.rs crate::duplicate_names::MathOperation",
    "fixture_types/src/lib.rs crate::duplicate_names::DrawableRef",
    "fixture_types/src/lib.rs crate::duplicate_names::ParenType",
    "fixture_nodes/src/const_static.rs crate::const_static::MyInt",
    "fixture_nodes/src/type_alias.rs crate::type_alias::SimpleId",
    "fixture_nodes/src/type_alias.rs crate::type_alias::InternalCounter",
    "fixture_nodes/src/type_alias.rs crate::type_alias::CrateBuffer",
    "fixture_nodes/src/type_alias.rs crate::type_alias::Point",
    "fixture_nodes/src/type_alias.rs crate::type_alias::GenericContainer",
    "fixture_nodes/src/type_alias.rs crate::type_alias::DisplayableContainer",
    "fixture_nodes/src/type_alias.rs crate::type_alias::Mapping",
    "fixture_nodes/src/type_alias.rs crate::type_alias::MathOperation",
    "fixture_nodes/src/type_alias.rs crate::type_alias::OldId",
    "fixture_nodes/src/type_alias.rs crate::type_alias::IdAlias",
    "fixture_nodes/src/type_alias.rs crate::type_alias::ComplexGeneric",
    "fixture_nodes/src/type_alias.rs crate::type_alias::inner::InnerSecret",
    "fixture_nodes/src/type_alias.rs crate::type_alias::inner::InnerPublic",
    "fixture_nodes/src/type_alias.rs crate::type_alias::inner::OuterPoint",
    "fixture_nodes/src/type_alias.rs crate::type_alias::UseInner",
    "fixture_nodes/src/type_alias.rs crate::type_alias::UseOuterPoint",
    "fixture_nodes/src/type_alias.rs crate::type_alias::StrSlice",
    "fixture_nodes/src/type_alias.rs crate::type_alias::MutStrSlice",
    "fixture_nodes/src/type_alias.rs crate::type_alias::ConstRawPtr",
    "fixture_nodes/src/type_alias.rs crate::type_alias::MutRawPtr",
    "fixture_nodes/src/type_alias.rs crate::type_alias::ByteArray",
    "fixture_nodes/src/type_alias.rs crate::type_alias::DynDrawable",
    "fixture_nodes/src/unions.rs crate::unions::UseInnerUnion",
];

pub static TYPE_ALIASES: LazyLock<Table<TypeAliasNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<TypeAliasNode>> {
    vec![]
}
