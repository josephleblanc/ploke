//! Constants outside of impls and traits.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{HashOf, Src};
use syn_parser::parser::nodes::{ConstNode, ExpectedConstNode};
use syn_parser::parser::types::VisibilityKind::{self, *};

use super::parts::attribute;
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static CONSTS: LazyLock<Table<ConstNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

/// An item of `fixture_nodes/src/const_static.rs`. The rows of other files write out what differs.
const NODES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_nodes",
    relative_file_path: "src/const_static.rs",
    ident: "",
    expected_path: &["crate", "const_static"],
    item_kind: ItemKind::Const,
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

/// A const without attributes, a doc comment and conditions. A row writes out what differs. `value` has a space between
/// any two tokens.
fn plain(
    name: &'static str,
    visibility: VisibilityKind,
    value: &'static str,
    text: &'static str,
) -> ExpectedConstNode {
    ExpectedConstNode {
        name,
        span: Src::Whole(text),
        visibility,
        value: Some(value),
        attributes: vec![],
        docstring: None,
        tracking_hash: Some(HashOf::Source),
        cfgs: vec![],
    }
}

fn rows() -> Vec<Row<ConstNode>> {
    vec![
        row(
            "crate::const_static::TOP_LEVEL_INT",
            ParanoidArgs {
                ident: "TOP_LEVEL_INT",
                ..NODES
            },
            ExpectedConstNode {
                docstring: Some("A top-level private constant with a simple integer type."),
                ..plain(
                    "TOP_LEVEL_INT",
                    Inherited,
                    "10",
                    "/// A top-level private constant with a simple integer type.\nconst TOP_LEVEL_INT: i32 = 10;",
                )
            },
        ),
        row(
            "crate::const_static::doc_attr_const",
            ParanoidArgs {
                ident: "doc_attr_const",
                ..NODES
            },
            ExpectedConstNode {
                attributes: vec![
                    attribute("deprecated", &["note = \"Use NEW_DOC_ATTR_CONST instead\""]),
                    attribute(
                        "allow",
                        &["non_upper_case_globals", "clippy :: approx_constant"],
                    ),
                ],
                docstring: Some("This is a documented constant."),
                ..plain(
                    "doc_attr_const",
                    Public,
                    "3.14",
                    "/// This is a documented constant.\n#[deprecated(note = \"Use NEW_DOC_ATTR_CONST instead\")]\n#[allow(non_upper_case_globals, clippy::approx_constant)] // Example of more attributes\npub const doc_attr_const: f64 = 3.14;",
                )
            },
        ),
        row(
            "crate::const_static::TOP_LEVEL_BOOL",
            ParanoidArgs {
                ident: "TOP_LEVEL_BOOL",
                ..NODES
            },
            ExpectedConstNode {
                docstring: Some("A top-level public constant with a boolean type."),
                ..plain(
                    "TOP_LEVEL_BOOL",
                    Public,
                    "true",
                    "/// A top-level public constant with a boolean type.\npub const TOP_LEVEL_BOOL: bool = true;",
                )
            },
        ),
        row(
            "crate::const_static::inner_mod::INNER_CONST",
            ParanoidArgs {
                ident: "INNER_CONST",
                ..INNER
            },
            plain(
                "INNER_CONST",
                Crate,
                "1",
                "pub(crate) const INNER_CONST: u8 = 1;",
            ),
        ),
        row(
            "crate::const_static::ARRAY_CONST",
            ParanoidArgs {
                ident: "ARRAY_CONST",
                ..NODES
            },
            plain(
                "ARRAY_CONST",
                Inherited,
                "[1 , 2 , 3]",
                "const ARRAY_CONST: [u8; 3] = [1, 2, 3];",
            ),
        ),
        row(
            "crate::const_static::STRUCT_CONST",
            ParanoidArgs {
                ident: "STRUCT_CONST",
                ..NODES
            },
            ExpectedConstNode {
                docstring: Some("Constant struct instance."),
                ..plain(
                    "STRUCT_CONST",
                    Inherited,
                    "SimpleStruct { x : 99 , y : true }",
                    "/// Constant struct instance.\nconst STRUCT_CONST: SimpleStruct = SimpleStruct { x: 99, y: true };",
                )
            },
        ),
        row(
            "crate::const_static::ALIASED_CONST",
            ParanoidArgs {
                ident: "ALIASED_CONST",
                ..NODES
            },
            ExpectedConstNode {
                docstring: Some("Constant using a type alias."),
                ..plain(
                    "ALIASED_CONST",
                    Inherited,
                    "- 5",
                    "/// Constant using a type alias.\nconst ALIASED_CONST: MyInt = -5;",
                )
            },
        ),
        row(
            "crate::const_static::EXPR_CONST",
            ParanoidArgs {
                ident: "EXPR_CONST",
                ..NODES
            },
            plain(
                "EXPR_CONST",
                Inherited,
                "5 * 2 + 1",
                "const EXPR_CONST: i32 = 5 * 2 + 1;",
            ),
        ),
        row(
            "crate::const_static::FN_CALL_CONST",
            ParanoidArgs {
                ident: "FN_CALL_CONST",
                ..NODES
            },
            ExpectedConstNode {
                docstring: Some("Constant initialized with a call to a const function."),
                ..plain(
                    "FN_CALL_CONST",
                    Inherited,
                    "five ()",
                    "/// Constant initialized with a call to a const function.\nconst FN_CALL_CONST: i32 = five();",
                )
            },
        ),
        row(
            "crate::new_test_module::NEW_MODULE_CONSTANT",
            ParanoidArgs {
                ident: "NEW_MODULE_CONSTANT",
                ..NEW_MODULE
            },
            ExpectedConstNode {
                docstring: Some("A new constant specific to this module"),
                ..plain(
                    "NEW_MODULE_CONSTANT",
                    Public,
                    "\"hello from new module\"",
                    "/// A new constant specific to this module\npub const NEW_MODULE_CONSTANT: &str = \"hello from new module\";",
                )
            },
        ),
        row(
            "fixture_rare_items::LIST",
            ParanoidArgs {
                ident: "LIST",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedConstNode {
                attributes: vec![
                    attribute("deprecated", &[]),
                    attribute("allow", &["unused"]),
                ],
                docstring: Some("Attributes, a condition,\nand a value with a block."),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    "LIST",
                    Restricted(vec!["crate".to_string(), "values".to_string()]),
                    "& { let list = [1 , 2] ; list }",
                    "/// Attributes, a condition,\n/// and a value with a block.\n#[deprecated]\n#[allow(unused)]\n#[cfg(not(feature = \"absent\"))]\npub(in crate::values) const LIST: &[u8] = &{\n    let list = [1, 2]; // Not in the value.\n    list\n};",
                )
            },
        ),
        row(
            "fixture_rare_items::_",
            ParanoidArgs { ident: "_", ..RARE },
            plain("_", Inherited, "()", "const _: () = ();"),
        ),
    ]
}
