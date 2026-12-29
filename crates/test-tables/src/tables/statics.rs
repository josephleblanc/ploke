//! Statics.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::nodes::{Attribute, ExpectedStaticNode, StaticNode};
use syn_parser::parser::types::VisibilityKind;

use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 4] = [
    "fixture_nodes/src/const_static.rs crate::const_static::TOP_LEVEL_STR",
    "fixture_nodes/src/const_static.rs crate::const_static::TOP_LEVEL_CRATE_STATIC",
    "fixture_nodes/src/const_static.rs crate::const_static::TUPLE_STATIC",
    "fixture_nodes/src/new_test_module.rs crate::new_test_module::NEW_MODULE_COUNTER",
];

pub static STATICS: LazyLock<Table<StaticNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<StaticNode>> {
    vec![
        row(
            "crate::const_static::TOP_LEVEL_COUNTER",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "TOP_LEVEL_COUNTER",
                expected_cfg: None,
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Static,
            },
            ExpectedStaticNode {
                name: "TOP_LEVEL_COUNTER",
                visibility: VisibilityKind::Public,
                is_mutable: true,
                value: Some("0"),
                attributes: vec![],
                docstring: Some("A top-level public mutable static counter."),
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::DOC_ATTR_STATIC",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "DOC_ATTR_STATIC",
                expected_cfg: Some(&["target_os = \"linux\""]), // This one has a CFG
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Static,
            },
            ExpectedStaticNode {
                name: "DOC_ATTR_STATIC",
                visibility: VisibilityKind::Inherited,
                is_mutable: false,
                value: Some("\"Linux specific\""), // Correct value from fixture
                attributes: vec![],                // cfg is handled separately
                docstring: Some("This is a documented static variable."),
                tracking_hash_is_some: true,
                // Note: cfg string includes quotes as parsed by syn
                cfgs: vec!["target_os = \"linux\""], // Store expected cfgs here
            },
        ),
        row(
            "crate::const_static::inner_mod::INNER_MUT_STATIC",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs", // Defined in this file
                ident: "INNER_MUT_STATIC",
                expected_cfg: None,
                expected_path: &["crate", "const_static", "inner_mod"], // Path within the file
                item_kind: ItemKind::Static,
            },
            ExpectedStaticNode {
                name: "INNER_MUT_STATIC",
                visibility: VisibilityKind::Restricted(vec!["super".to_string()]),
                is_mutable: true,
                value: Some("false"),
                attributes: vec![Attribute {
                    name: "allow".to_string(),
                    args: vec!["dead_code".to_string()],
                    value: None,
                }],
                docstring: None,
                tracking_hash_is_some: true,
                cfgs: vec![],
            },
        ),
    ]
}
