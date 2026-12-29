//! Types in impls and traits.

use std::sync::LazyLock;

use syn_parser::parser::nodes::AssocTypeNode;

use crate::table::{Row, Table};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 5] = [
    "fixture_nodes/src/impls.rs crate::impls::AssocTrait::Output",
    "fixture_nodes/src/impls.rs crate::impls::<impl AssocTrait for SimpleStruct>::Output",
    "fixture_nodes/src/traits.rs crate::traits::AssocTypeTrait::Output",
    "fixture_nodes/src/traits.rs crate::traits::AssocTypeWithBounds::BoundedOutput",
    "fixture_nodes/src/traits.rs crate::traits::SelfInAssocBound::Related",
];

pub static ASSOC_TYPES: LazyLock<Table<AssocTypeNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<AssocTypeNode>> {
    vec![]
}
