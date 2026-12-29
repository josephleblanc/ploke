//! Definitions of macros.

use std::sync::LazyLock;

use syn_parser::parser::nodes::MacroNode;

use crate::table::{Row, Table};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 4] = [
    "fixture_nodes/src/macros.rs crate::macros::exported_macro",
    "fixture_nodes/src/macros.rs crate::macros::local_macro",
    "fixture_nodes/src/macros.rs crate::macros::documented_macro",
    "fixture_nodes/src/macros.rs crate::macros::attributed_macro",
];

pub static MACROS: LazyLock<Table<MacroNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<MacroNode>> {
    vec![]
}
