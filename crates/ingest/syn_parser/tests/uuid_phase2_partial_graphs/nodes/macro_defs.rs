//! The `macro_rules!` of `fixture_nodes`, and the procedural macros of `fixture_proc_macros`.

use crate::common::ParanoidArgs;
use crate::common::paranoid_test_fields_and_values;
use crate::common::rows::*;
use lazy_static::lazy_static;
use ploke_core::ItemKind;
use std::collections::HashMap;
use syn_parser::parser::nodes::{
    Attribute, ExpectedMacroNode, MacroKind, MacroNode, ProcMacroKind,
};
use syn_parser::parser::types::VisibilityKind;

pub const LOG_TEST_MACRO: &str = "log_test_macro";

fn rules(ident: &'static str) -> ParanoidArgs<'static> {
    ParanoidArgs {
        fixture: "fixture_nodes",
        relative_file_path: "src/macros.rs",
        expected_path: &["crate", "macros"],
        ident,
        item_kind: ItemKind::Macro,
        expected_cfg: None,
    }
}

fn procedural(ident: &'static str) -> ParanoidArgs<'static> {
    ParanoidArgs {
        fixture: "fixture_proc_macros",
        relative_file_path: "src/lib.rs",
        expected_path: &["crate"],
        ..rules(ident)
    }
}

fn attribute(name: &str, args: &[&str]) -> Attribute {
    Attribute {
        name: name.to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        value: None,
    }
}

lazy_static! {
    pub static ref EXPECTED_MACRO_ARGS: HashMap<&'static str, ParanoidArgs<'static>> = HashMap::from([
        ("exported_macro", rules("exported_macro")),
        ("local_macro", rules("local_macro")),
        ("documented_macro", rules("documented_macro")),
        ("attributed_macro", rules("attributed_macro")),
        ("same", procedural("same")),
        ("derive_nothing", procedural("derive_nothing")),
        ("unchanged", procedural("unchanged")),
    ]);
    // Bodies are written as `proc_macro2` prints them.
    static ref EXPECTED_MACRO_DATA: HashMap<&'static str, ExpectedMacroNode> = HashMap::from([
        (
            "exported_macro",
            ExpectedMacroNode {
                name: "exported_macro",
                text: text("/// A simple exported macro_rules macro.\n", "\n}"),
                visibility: VisibilityKind::Public,
                kind: MacroKind::DeclarativeMacro,
                attributes: vec![attribute("macro_export", &[])],
                docstring: Some("A simple exported macro_rules macro."),
                body: Some("() => { println ! (\"Exported!\") } ;"),
                cfgs: vec![],
            },
        ),
        (
            "local_macro",
            ExpectedMacroNode {
                name: "local_macro",
                text: text("macro_rules! local_macro {", "\n}"),
                visibility: VisibilityKind::Inherited,
                kind: MacroKind::DeclarativeMacro,
                attributes: vec![],
                docstring: None,
                body: Some("($ x : expr) => { $ x * 2 } ;"),
                cfgs: vec![],
            },
        ),
        (
            "documented_macro",
            ExpectedMacroNode {
                name: "documented_macro",
                text: text("/// A documented macro_rules macro.\n", "\n}"),
                visibility: VisibilityKind::Public,
                kind: MacroKind::DeclarativeMacro,
                attributes: vec![attribute("macro_export", &[])],
                docstring: Some("A documented macro_rules macro."),
                body: Some("($ ($ tts : tt) *) => { stringify ! ($ ($ tts) *) } ;"),
                cfgs: vec![],
            },
        ),
        (
            "attributed_macro",
            ExpectedMacroNode {
                name: "attributed_macro",
                text: text("/// A macro_rules macro with other attributes.\n", "\n}"),
                visibility: VisibilityKind::Public,
                kind: MacroKind::DeclarativeMacro,
                attributes: vec![
                    attribute("macro_export", &[]),
                    attribute("allow", &["clippy :: empty_loop"]),
                ],
                docstring: Some("A macro_rules macro with other attributes."),
                body: Some("() => { loop { } } ;"),
                cfgs: vec![],
            },
        ),
        (
            "same",
            ExpectedMacroNode {
                name: "same",
                text: text("/// Called as `same!(..)`.\n", "\n}"),
                visibility: VisibilityKind::Public,
                kind: MacroKind::ProcedureMacro {
                    kind: ProcMacroKind::Function,
                },
                attributes: vec![attribute("proc_macro", &[])],
                docstring: Some("Called as `same!(..)`."),
                body: Some("{ input }"),
                cfgs: vec![],
            },
        ),
        (
            "derive_nothing",
            ExpectedMacroNode {
                name: "derive_nothing",
                text: text("#[proc_macro_derive(Nothing", "\n}"),
                visibility: VisibilityKind::Public,
                kind: MacroKind::ProcedureMacro {
                    kind: ProcMacroKind::Derive,
                },
                attributes: vec![attribute(
                    "proc_macro_derive",
                    &["Nothing", "attributes (helper)"],
                )],
                docstring: None,
                body: Some("{ TokenStream :: new () }"),
                cfgs: vec![],
            },
        ),
        (
            "unchanged",
            ExpectedMacroNode {
                name: "unchanged",
                text: text("#[proc_macro_attribute]", "\n}"),
                visibility: VisibilityKind::Public,
                kind: MacroKind::ProcedureMacro {
                    kind: ProcMacroKind::Attribute,
                },
                attributes: vec![attribute("proc_macro_attribute", &[])],
                docstring: None,
                body: Some("{ item }"),
                cfgs: vec![],
            },
        ),
    ]);
}

macro_rules! macro_def_rows {
    ($($test:ident: $key:literal),* $(,)?) => {$(
        paranoid_test_fields_and_values!(
            $test,
            $key,
            EXPECTED_MACRO_ARGS,
            EXPECTED_MACRO_DATA,
            MacroNode,
            ExpectedMacroNode,
            as_macro,
            LOG_TEST_MACRO
        );
    )*};
}

macro_def_rows! {
    exported_rules: "exported_macro",
    local_rules: "local_macro",
    documented_rules: "documented_macro",
    rules_with_attributes: "attributed_macro",
    function_like_proc_macro: "same",
    derive_proc_macro: "derive_nothing",
    attribute_proc_macro: "unchanged",
}
