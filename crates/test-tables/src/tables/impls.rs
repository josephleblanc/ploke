//! Impls.

use std::sync::LazyLock;

use syn_parser::parser::nodes::ImplNode;

use crate::table::{Row, Table};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 20] = [
    "fixture_nodes/src/const_static.rs crate::const_static::<impl Container>",
    "fixture_nodes/src/const_static.rs crate::const_static::<impl ExampleTrait for Container>",
    "fixture_nodes/src/impls.rs crate::impls::<impl SimpleStruct>",
    "fixture_nodes/src/impls.rs crate::impls::<impl PrivateStruct>",
    "fixture_nodes/src/impls.rs crate::impls::<impl<T> GenericStruct<T>>",
    "fixture_nodes/src/impls.rs crate::impls::<impl<T: Debug> GenericStruct<T>>",
    "fixture_nodes/src/impls.rs crate::impls::<impl<'a> GenericStruct<&'a str>>",
    "fixture_nodes/src/impls.rs crate::impls::<impl SimpleTrait for SimpleStruct>",
    "fixture_nodes/src/impls.rs crate::impls::<impl PrivateTrait for SimpleStruct>",
    "fixture_nodes/src/impls.rs crate::impls::<impl<T> SimpleTrait for GenericStruct<T> where T: Default + Copy + Into<i32>,>",
    "fixture_nodes/src/impls.rs crate::impls::<impl<T: Clone> GenericTrait<T> for GenericStruct<T>>",
    "fixture_nodes/src/impls.rs crate::impls::<impl SimpleTrait for i32>",
    "fixture_nodes/src/impls.rs crate::impls::<impl AssocTrait for SimpleStruct>",
    "fixture_nodes/src/impls.rs crate::impls::<impl<'a> SimpleTrait for &'a SimpleStruct>",
    "fixture_nodes/src/impls.rs crate::impls::inner::<impl SimpleStruct>",
    "fixture_nodes/src/impls.rs crate::impls::inner::<impl SimpleTrait for InnerStruct>",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::<impl NewTestStruct>",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::<impl NewTestEnum>",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::<impl NewTestTrait for NewTestStruct>",
    "fixture_nodes/src/traits.rs crate::traits::<impl dyn inner::InnerPublicTrait>",
];

pub static IMPLS: LazyLock<Table<ImplNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<ImplNode>> {
    vec![]
}
