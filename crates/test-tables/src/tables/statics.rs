//! Statics.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{HashOf, Src};
use syn_parser::parser::nodes::{ExpectedStaticNode, StaticNode};
use syn_parser::parser::types::VisibilityKind::{self, *};

use super::parts::{attribute, value_attribute};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static STATICS: LazyLock<Table<StaticNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

/// An item of `fixture_nodes/src/const_static.rs`. The rows of other files write out what differs.
const NODES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_nodes",
    relative_file_path: "src/const_static.rs",
    ident: "",
    expected_path: &["crate", "const_static"],
    item_kind: ItemKind::Static,
    expected_cfg: None,
};
const INNER: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "const_static", "inner_mod"],
    ..NODES
};
const NEW_MODULE: ParanoidArgs = ParanoidArgs {
    relative_file_path: "src/new_test_module.rs",
    expected_path: &["crate", "new_test_module"],
    ..NODES
};
const RARE: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_rare_items",
    relative_file_path: "src/values.rs",
    expected_path: &["crate", "values"],
    ..NODES
};

/// A static that is not `mut`, without attributes, a doc comment and conditions. A row writes out what differs. `value`
/// has a space between any two tokens.
fn plain(
    name: &'static str,
    visibility: VisibilityKind,
    value: &'static str,
    text: &'static str,
) -> ExpectedStaticNode {
    ExpectedStaticNode {
        name,
        span: Src::Whole(text),
        visibility,
        is_mutable: false,
        value: Some(value),
        attributes: vec![],
        docstring: None,
        tracking_hash: Some(HashOf::Source),
        cfgs: vec![],
    }
}

fn rows() -> Vec<Row<StaticNode>> {
    vec![
        row(
            "crate::const_static::TOP_LEVEL_COUNTER",
            ParanoidArgs {
                ident: "TOP_LEVEL_COUNTER",
                ..NODES
            },
            ExpectedStaticNode {
                is_mutable: true,
                docstring: Some("A top-level public mutable static counter."),
                ..plain(
                    "TOP_LEVEL_COUNTER",
                    Public,
                    "0",
                    "/// A top-level public mutable static counter.\npub static mut TOP_LEVEL_COUNTER: u32 = 0;",
                )
            },
        ),
        row(
            "crate::const_static::DOC_ATTR_STATIC",
            ParanoidArgs {
                ident: "DOC_ATTR_STATIC",
                expected_cfg: Some(&["target_os = \"linux\""]),
                ..NODES
            },
            ExpectedStaticNode {
                docstring: Some("This is a documented static variable."),
                cfgs: vec!["target_os = \"linux\""],
                ..plain(
                    "DOC_ATTR_STATIC",
                    Inherited,
                    "\"Linux specific\"",
                    "/// This is a documented static variable.\n#[cfg(target_os = \"linux\")] // Example attribute\nstatic DOC_ATTR_STATIC: &str = \"Linux specific\";",
                )
            },
        ),
        row(
            "crate::const_static::inner_mod::INNER_MUT_STATIC",
            ParanoidArgs {
                ident: "INNER_MUT_STATIC",
                ..INNER
            },
            ExpectedStaticNode {
                is_mutable: true,
                attributes: vec![attribute("allow", &["dead_code"])],
                ..plain(
                    "INNER_MUT_STATIC",
                    Restricted(vec!["super".to_string()]),
                    "false",
                    "#[allow(dead_code)] // Allow unused for fixture simplicity\n    pub(super) static mut INNER_MUT_STATIC: bool = false;",
                )
            },
        ),
        row(
            "crate::const_static::TOP_LEVEL_STR",
            ParanoidArgs {
                ident: "TOP_LEVEL_STR",
                ..NODES
            },
            plain(
                "TOP_LEVEL_STR",
                Inherited,
                "\"hello world\"",
                "static TOP_LEVEL_STR: &str = \"hello world\";",
            ),
        ),
        row(
            "crate::const_static::TOP_LEVEL_CRATE_STATIC",
            ParanoidArgs {
                ident: "TOP_LEVEL_CRATE_STATIC",
                ..NODES
            },
            ExpectedStaticNode {
                docstring: Some("A top-level crate-visible static string."),
                ..plain(
                    "TOP_LEVEL_CRATE_STATIC",
                    Crate,
                    "\"crate visible\"",
                    "/// A top-level crate-visible static string.\npub(crate) static TOP_LEVEL_CRATE_STATIC: &str = \"crate visible\";",
                )
            },
        ),
        row(
            "crate::const_static::TUPLE_STATIC",
            ParanoidArgs {
                ident: "TUPLE_STATIC",
                ..NODES
            },
            plain(
                "TUPLE_STATIC",
                Inherited,
                "(5 , false)",
                "static TUPLE_STATIC: (i32, bool) = (5, false);",
            ),
        ),
        row(
            "crate::new_test_module::NEW_MODULE_COUNTER",
            ParanoidArgs {
                ident: "NEW_MODULE_COUNTER",
                ..NEW_MODULE
            },
            ExpectedStaticNode {
                docstring: Some("A new static item in the module"),
                ..plain(
                    "NEW_MODULE_COUNTER",
                    Public,
                    "std :: sync :: atomic :: AtomicU32 :: new (0)",
                    "/// A new static item in the module\npub static NEW_MODULE_COUNTER: std::sync::atomic::AtomicU32 = \n    std::sync::atomic::AtomicU32::new(0);",
                )
            },
        ),
        // In an `extern` block. Its conditions come before those of the static.
        row(
            "fixture_rare_items::CURRENT",
            ParanoidArgs {
                ident: "CURRENT",
                expected_cfg: Some(&["not (feature = \"absent\")", "not (feature = \"missing\")"]),
                ..RARE
            },
            ExpectedStaticNode {
                is_mutable: true,
                value: None,
                attributes: vec![value_attribute("link_name", "current_value")],
                docstring: Some("A condition of its own, besides that of the block."),
                cfgs: vec!["not (feature = \"absent\")", "not (feature = \"missing\")"],
                ..plain(
                    "CURRENT",
                    Public,
                    "",
                    "/// A condition of its own, besides that of the block.\n    #[cfg(not(feature = \"missing\"))]\n    #[link_name = \"current_value\"]\n    pub static mut CURRENT: u8;",
                )
            },
        ),
        // That it is `safe` is not in the node.
        row(
            "fixture_rare_items::LIMIT",
            ParanoidArgs {
                ident: "LIMIT",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedStaticNode {
                value: None,
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain("LIMIT", Inherited, "", "safe static LIMIT: i32;")
            },
        ),
    ]
}
