//! Definitions of macros.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{BodyOf, HashOf, Src};
use syn_parser::parser::nodes::{ExpectedMacroNode, MacroKind, MacroNode, ProcMacroKind};
use syn_parser::parser::types::VisibilityKind::{self, *};

use super::parts::attribute;
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static MACROS: LazyLock<Table<MacroNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

/// An item of `fixture_nodes/src/macros.rs`. The rows of other files write out what differs.
const NODES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_nodes",
    relative_file_path: "src/macros.rs",
    ident: "",
    expected_path: &["crate", "macros"],
    item_kind: ItemKind::Macro,
    expected_cfg: None,
};
/// A procedural macro is only allowed in the root of its package.
const RARE: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_rare_items",
    relative_file_path: "src/lib.rs",
    expected_path: &["crate"],
    ..NODES
};

/// `macro_rules!` without attributes, a doc comment and conditions. A row writes out what differs.
fn plain(name: &'static str, visibility: VisibilityKind, text: &'static str) -> ExpectedMacroNode {
    ExpectedMacroNode {
        name,
        span: Src::Whole(text),
        visibility,
        kind: MacroKind::DeclarativeMacro,
        attributes: vec![],
        docstring: None,
        body: Some(BodyOf::Source),
        tracking_hash: Some(HashOf::Source),
        cfgs: vec![],
    }
}

fn rows() -> Vec<Row<MacroNode>> {
    vec![
        row(
            "crate::macros::exported_macro",
            ParanoidArgs {
                ident: "exported_macro",
                ..NODES
            },
            ExpectedMacroNode {
                attributes: vec![attribute("macro_export", &[])],
                docstring: Some("A simple exported macro_rules macro."),
                ..plain(
                    "exported_macro",
                    Public,
                    "/// A simple exported macro_rules macro.\n#[macro_export]\nmacro_rules! exported_macro {\n    () => {\n        println!(\"Exported!\")\n    };\n}",
                )
            },
        ),
        row(
            "crate::macros::local_macro",
            ParanoidArgs {
                ident: "local_macro",
                ..NODES
            },
            plain(
                "local_macro",
                Inherited,
                "macro_rules! local_macro {\n    ($x:expr) => {\n        $x * 2\n    };\n}",
            ),
        ),
        row(
            "crate::macros::documented_macro",
            ParanoidArgs {
                ident: "documented_macro",
                ..NODES
            },
            ExpectedMacroNode {
                attributes: vec![attribute("macro_export", &[])],
                docstring: Some("A documented macro_rules macro."),
                ..plain(
                    "documented_macro",
                    Public,
                    "/// A documented macro_rules macro.\n#[macro_export]\nmacro_rules! documented_macro {\n    ($($tts:tt)*) => {\n        stringify!($($tts)*)\n    };\n}",
                )
            },
        ),
        row(
            "crate::macros::attributed_macro",
            ParanoidArgs {
                ident: "attributed_macro",
                ..NODES
            },
            ExpectedMacroNode {
                attributes: vec![
                    attribute("macro_export", &[]),
                    attribute("allow", &["clippy :: empty_loop"]),
                ],
                docstring: Some("A macro_rules macro with other attributes."),
                ..plain(
                    "attributed_macro",
                    Public,
                    "/// A macro_rules macro with other attributes.\n#[macro_export]\n#[allow(clippy::empty_loop)]\nmacro_rules! attributed_macro {\n    () => {\n        loop {}\n    };\n}",
                )
            },
        ),
        row(
            "fixture_rare_items::call_like",
            ParanoidArgs {
                ident: "call_like",
                ..RARE
            },
            ExpectedMacroNode {
                kind: MacroKind::ProcedureMacro {
                    kind: ProcMacroKind::Function,
                },
                attributes: vec![attribute("proc_macro", &[])],
                ..plain(
                    "call_like",
                    Public,
                    "#[proc_macro]\npub fn call_like(input: TokenStream) -> TokenStream {\n    input\n}",
                )
            },
        ),
        row(
            "fixture_rare_items::attribute",
            ParanoidArgs {
                ident: "attribute",
                ..RARE
            },
            ExpectedMacroNode {
                kind: MacroKind::ProcedureMacro {
                    kind: ProcMacroKind::Attribute,
                },
                attributes: vec![attribute("proc_macro_attribute", &[])],
                ..plain(
                    "attribute",
                    Public,
                    "#[proc_macro_attribute]\npub fn attribute(_arguments: TokenStream, item: TokenStream) -> TokenStream {\n    item\n}",
                )
            },
        ),
        // The name is that of the function. The macro is called `Derived`.
        row(
            "fixture_rare_items::derive",
            ParanoidArgs {
                ident: "derive",
                ..RARE
            },
            ExpectedMacroNode {
                kind: MacroKind::ProcedureMacro {
                    kind: ProcMacroKind::Derive,
                },
                attributes: vec![attribute("proc_macro_derive", &["Derived"])],
                ..plain(
                    "derive",
                    Public,
                    "#[proc_macro_derive(Derived)]\npub fn derive(_item: TokenStream) -> TokenStream {\n    TokenStream::new()\n}",
                )
            },
        ),
        row(
            "fixture_rare_items::nothing",
            ParanoidArgs {
                ident: "nothing",
                relative_file_path: "src/macro_calls.rs",
                expected_path: &["crate", "macro_calls"],
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedMacroNode {
                attributes: vec![attribute("rustfmt :: skip", &[])],
                docstring: Some("Takes anything, and expands to nothing."),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    "nothing",
                    Inherited,
                    "/// Takes anything, and expands to nothing.\n#[cfg(not(feature = \"absent\"))]\n#[rustfmt::skip]\nmacro_rules! nothing {\n    ($($token:tt)*) => {};\n}",
                )
            },
        ),
    ]
}
