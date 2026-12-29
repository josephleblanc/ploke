//! Unions.

use std::sync::LazyLock;

use syn_parser::parser::nodes::UnionNode;

use crate::table::{Row, Table};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 9] = [
    "fixture_nodes/src/unions.rs crate::unions::IntOrFloat",
    "fixture_nodes/src/unions.rs crate::unions::SecretData",
    "fixture_nodes/src/unions.rs crate::unions::CrateUnion",
    "fixture_nodes/src/unions.rs crate::unions::DocumentedUnion",
    "fixture_nodes/src/unions.rs crate::unions::GenericUnion",
    "fixture_nodes/src/unions.rs crate::unions::ReprCUnion",
    "fixture_nodes/src/unions.rs crate::unions::UnionWithFieldAttr",
    "fixture_nodes/src/unions.rs crate::unions::inner::InnerSecret",
    "fixture_nodes/src/unions.rs crate::unions::inner::InnerPublic",
];

pub static UNIONS: LazyLock<Table<UnionNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<UnionNode>> {
    vec![]
}
