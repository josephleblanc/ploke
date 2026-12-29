//! Constants in impls and traits.

use std::sync::LazyLock;

use syn_parser::parser::nodes::AssocConstNode;

use crate::table::{Row, Table};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 6] = [
    "fixture_nodes/src/const_static.rs crate::const_static::<impl Container>::IMPL_CONST",
    "fixture_nodes/src/const_static.rs crate::const_static::ExampleTrait::TRAIT_REQ_CONST",
    "fixture_nodes/src/const_static.rs crate::const_static::<impl ExampleTrait for Container>::TRAIT_REQ_CONST",
    "fixture_nodes/src/impls.rs crate::impls::AssocTrait::ID",
    "fixture_nodes/src/impls.rs crate::impls::<impl AssocTrait for SimpleStruct>::ID",
    "fixture_nodes/src/traits.rs crate::traits::AssocConstTrait::ID",
];

pub static ASSOC_CONSTS: LazyLock<Table<AssocConstNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<AssocConstNode>> {
    vec![]
}
