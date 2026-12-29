//! Modules: files, `mod name { .. }` and `mod name;`.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{ExpectedModuleDef, HashOf, Src};
use syn_parser::parser::nodes::{Attribute, ExpectedModuleNode, ModuleNode};
use syn_parser::parser::types::VisibilityKind::{self, *};

use super::parts::{attribute, value_attribute};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static MODULES: LazyLock<Table<ModuleNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

/// The row of a module in `file`, which is `{fixture}/{file in it}`. `path` is that of the module itself, and gives its
/// name and its parent. `want` comes from [`declared`], [`inline`] or [`whole_file`], with what differs.
fn module(
    key: &'static str,
    file: &'static str,
    path: &'static [&'static str],
    want: ExpectedModuleNode,
) -> Row<ModuleNode> {
    module_if(key, file, path, None, want)
}

/// The same with the conditions on the module and around it.
fn module_if(
    key: &'static str,
    file: &'static str,
    path: &'static [&'static str],
    expected_cfg: Option<&'static [&'static str]>,
    want: ExpectedModuleNode,
) -> Row<ModuleNode> {
    let (fixture, relative_file_path) = file.split_once('/').expect("a fixture and a file");
    let (name, parent) = path.split_last().expect("a module has a name");
    let args = ParanoidArgs {
        fixture,
        relative_file_path,
        ident: name,
        expected_path: parent,
        item_kind: ItemKind::Module,
        expected_cfg,
    };
    let want = ExpectedModuleNode {
        name,
        path: path.to_vec(),
        ..want
    };
    row(key, args, want)
}

/// `mod name;`, without attributes, a doc comment and conditions.
fn declared(visibility: VisibilityKind, text: &'static str) -> ExpectedModuleNode {
    ExpectedModuleNode {
        // From `path`, in `module_if`.
        name: "",
        path: vec![],
        visibility,
        attributes: vec![],
        docstring: None,
        imports: vec![],
        exports_count: 0,
        span: Src::Whole(text),
        tracking_hash: Some(HashOf::Source),
        module_def: ExpectedModuleDef::Declaration,
        cfgs: vec![],
    }
}

/// `mod name { .. }`, without imports, attributes, a doc comment and conditions. `items` are named as in
/// [`crate::ledger::names`], in the order of the source.
fn inline(visibility: VisibilityKind, span: Src, items: Vec<&'static str>) -> ExpectedModuleNode {
    ExpectedModuleNode {
        span,
        module_def: ExpectedModuleDef::Inline { items },
        ..declared(visibility, "")
    }
}

/// A file, without imports, attributes, docs and conditions. How visible it is stands at its `mod name;`, so the parser
/// cannot know it yet.
fn whole_file(path: &'static str, items: Vec<&'static str>) -> ExpectedModuleNode {
    whole_file_with(path, items, vec![], None)
}

/// The same with `#![..]` and `//!`.
fn whole_file_with(
    path: &'static str,
    items: Vec<&'static str>,
    attributes: Vec<Attribute>,
    docs: Option<&'static str>,
) -> ExpectedModuleNode {
    ExpectedModuleNode {
        span: Src::File,
        tracking_hash: Some(HashOf::File),
        module_def: ExpectedModuleDef::File {
            path,
            items,
            attributes,
            docs,
        },
        ..declared(Inherited, "")
    }
}

fn lines(first: &'static str, last: &'static str, lines: usize) -> Src {
    Src::Ends { first, last, lines }
}

fn rows() -> Vec<Row<ModuleNode>> {
    vec![
        module(
            "file::main_rs::crate",
            "file_dir_detection/src/main.rs",
            &["crate"],
            ExpectedModuleNode {
                visibility: Public,
                imports: vec!["Path", "reexported_func"],
                ..whole_file_with(
                    "file_dir_detection/src/main.rs",
                    vec![
                        "use std::path::Path",
                        "mod example_mod",
                        "mod top_pub_mod",
                        "mod top_priv_mod",
                        "mod crate_visible_mod",
                        "mod logical_name",
                        "mod inline_pub_mod",
                        "mod inline_priv_mod",
                        "fn main_pub_func",
                        "fn main_priv_func",
                        "use crate::top_pub_mod::top_pub_func as reexported_func",
                        "fn duplicate_name",
                        "fn main",
                    ],
                    vec![attribute("allow", &["unused"])],
                    Some("This is the crate root doc comment."),
                )
            },
        ),
        module(
            "decl::main_rs::example_mod",
            "file_dir_detection/src/main.rs",
            &["crate", "example_mod"],
            declared(Public, "pub mod example_mod;"),
        ),
        module(
            "decl::main_rs::top_pub_mod",
            "file_dir_detection/src/main.rs",
            &["crate", "top_pub_mod"],
            declared(Public, "pub mod top_pub_mod;"),
        ),
        module(
            "decl::main_rs::top_priv_mod",
            "file_dir_detection/src/main.rs",
            &["crate", "top_priv_mod"],
            declared(Inherited, "mod top_priv_mod;"),
        ),
        module(
            "decl::main_rs::crate_visible_mod",
            "file_dir_detection/src/main.rs",
            &["crate", "crate_visible_mod"],
            declared(Crate, "pub(crate) mod crate_visible_mod;"),
        ),
        module(
            "decl::main_rs::logical_name",
            "file_dir_detection/src/main.rs",
            &["crate", "logical_name"],
            ExpectedModuleNode {
                attributes: vec![value_attribute("path", "custom_path/real_file.rs")],
                ..declared(
                    Public,
                    "#[path = \"custom_path/real_file.rs\"]\npub mod logical_name;",
                )
            },
        ),
        module_if(
            "inline::main_rs::inline_pub_mod",
            "file_dir_detection/src/main.rs",
            &["crate", "inline_pub_mod"],
            Some(&["test"]),
            ExpectedModuleNode {
                docstring: Some("An inline public module doc comment."),
                imports: vec!["HashMap"],
                cfgs: vec!["test"],
                ..inline(
                    Public,
                    lines(
                        "/// An inline public module doc comment.\n#[cfg(test)] // Add module-level attribute\npub mod inline_pub_mod {",
                        "}",
                        27,
                    ),
                    vec![
                        "use std::collections::HashMap",
                        "fn inline_pub_func",
                        "fn duplicate_name",
                        "mod inline_nested_priv",
                        "mod super_visible_inline",
                    ],
                )
            },
        ),
        // The condition of the next three is that of `inline_pub_mod`.
        module_if(
            "inline::main_rs::inline_nested_priv",
            "file_dir_detection/src/main.rs",
            &["crate", "inline_pub_mod", "inline_nested_priv"],
            Some(&["test"]),
            inline(
                Inherited,
                lines("mod inline_nested_priv {", "}", 8),
                vec![
                    "fn inline_nested_priv_func",
                    "mod inline_nested_pub_in_priv",
                ],
            ),
        ),
        module_if(
            "inline::main_rs::inline_nested_pub_in_priv",
            "file_dir_detection/src/main.rs",
            &[
                "crate",
                "inline_pub_mod",
                "inline_nested_priv",
                "inline_nested_pub_in_priv",
            ],
            Some(&["test"]),
            inline(
                Public,
                Src::Whole(
                    "pub mod inline_nested_pub_in_priv {\n            pub fn deep_inline_pub_func() {}\n        }",
                ),
                vec!["fn deep_inline_pub_func"],
            ),
        ),
        module_if(
            "inline::main_rs::super_visible_inline",
            "file_dir_detection/src/main.rs",
            &["crate", "inline_pub_mod", "super_visible_inline"],
            Some(&["test"]),
            inline(
                Restricted(vec!["super".to_string()]),
                Src::Whole(
                    "pub(super) mod super_visible_inline {\n        pub fn super_visible_func() {}\n    }",
                ),
                vec!["fn super_visible_func"],
            ),
        ),
        module(
            "inline::main_rs::inline_priv_mod",
            "file_dir_detection/src/main.rs",
            &["crate", "inline_priv_mod"],
            inline(
                Inherited,
                lines("mod inline_priv_mod {", "}", 8),
                vec!["fn inline_priv_func", "mod inline_nested_pub"],
            ),
        ),
        module(
            "inline::main_rs::inline_nested_pub",
            "file_dir_detection/src/main.rs",
            &["crate", "inline_priv_mod", "inline_nested_pub"],
            inline(
                Public,
                Src::Whole(
                    "pub mod inline_nested_pub {\n        pub fn inline_nested_pub_func() {}\n    }",
                ),
                vec!["fn inline_nested_pub_func"],
            ),
        ),
        module(
            "file::crate_visible_mod_rs::crate_visible_mod",
            "file_dir_detection/src/crate_visible_mod.rs",
            &["crate", "crate_visible_mod"],
            whole_file(
                "file_dir_detection/src/crate_visible_mod.rs",
                vec![
                    "fn crate_vis_func",
                    "mod nested_priv",
                    "mod nested_crate_vis",
                ],
            ),
        ),
        module(
            "inline::crate_visible_mod_rs::nested_priv",
            "file_dir_detection/src/crate_visible_mod.rs",
            &["crate", "crate_visible_mod", "nested_priv"],
            inline(
                Inherited,
                Src::Whole("mod nested_priv {\n    fn func() {}\n}"),
                vec!["fn func"],
            ),
        ),
        module(
            "inline::crate_visible_mod_rs::nested_crate_vis",
            "file_dir_detection/src/crate_visible_mod.rs",
            &["crate", "crate_visible_mod", "nested_crate_vis"],
            inline(
                Crate,
                Src::Whole("pub(crate) mod nested_crate_vis {\n    pub fn func() {}\n}"),
                vec!["fn func"],
            ),
        ),
        // Mounted as `crate::logical_name`. A file alone does not show that, so the path follows the folders.
        module(
            "file::custom_path_real_file_rs::real_file",
            "file_dir_detection/src/custom_path/real_file.rs",
            &["crate", "custom_path", "real_file"],
            whole_file(
                "file_dir_detection/src/custom_path/real_file.rs",
                vec!["fn item_in_real_file", "mod nested_in_real_file"],
            ),
        ),
        module(
            "inline::custom_path_real_file_rs::nested_in_real_file",
            "file_dir_detection/src/custom_path/real_file.rs",
            &["crate", "custom_path", "real_file", "nested_in_real_file"],
            inline(
                Inherited,
                Src::Whole("mod nested_in_real_file {\n    pub fn nested_item() {}\n}"),
                vec!["fn nested_item"],
            ),
        ),
        module(
            "file::example_mod_mod_rs::example_mod",
            "file_dir_detection/src/example_mod/mod.rs",
            &["crate", "example_mod"],
            whole_file(
                "file_dir_detection/src/example_mod/mod.rs",
                vec![
                    "mod example_submod",
                    "mod example_private_submod",
                    "mod mod_sibling_one",
                    "mod mod_sibling_two",
                    "mod mod_sibling_private",
                    "fn item_in_example_mod",
                ],
            ),
        ),
        module(
            "decl::example_mod_mod_rs::example_submod",
            "file_dir_detection/src/example_mod/mod.rs",
            &["crate", "example_mod", "example_submod"],
            declared(Public, "pub mod example_submod;"),
        ),
        module(
            "decl::example_mod_mod_rs::example_private_submod",
            "file_dir_detection/src/example_mod/mod.rs",
            &["crate", "example_mod", "example_private_submod"],
            declared(Inherited, "mod example_private_submod;"),
        ),
        module(
            "decl::example_mod_mod_rs::mod_sibling_one",
            "file_dir_detection/src/example_mod/mod.rs",
            &["crate", "example_mod", "mod_sibling_one"],
            declared(Public, "pub mod mod_sibling_one;"),
        ),
        module(
            "decl::example_mod_mod_rs::mod_sibling_two",
            "file_dir_detection/src/example_mod/mod.rs",
            &["crate", "example_mod", "mod_sibling_two"],
            declared(Public, "pub mod mod_sibling_two;"),
        ),
        module(
            "decl::example_mod_mod_rs::mod_sibling_private",
            "file_dir_detection/src/example_mod/mod.rs",
            &["crate", "example_mod", "mod_sibling_private"],
            declared(Inherited, "mod mod_sibling_private;"),
        ),
        module(
            "file::example_mod_mod_sibling_one_rs::mod_sibling_one",
            "file_dir_detection/src/example_mod/mod_sibling_one.rs",
            &["crate", "example_mod", "mod_sibling_one"],
            whole_file(
                "file_dir_detection/src/example_mod/mod_sibling_one.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_mod_sibling_two_rs::mod_sibling_two",
            "file_dir_detection/src/example_mod/mod_sibling_two.rs",
            &["crate", "example_mod", "mod_sibling_two"],
            whole_file(
                "file_dir_detection/src/example_mod/mod_sibling_two.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_mod_sibling_private_rs::mod_sibling_private",
            "file_dir_detection/src/example_mod/mod_sibling_private.rs",
            &["crate", "example_mod", "mod_sibling_private"],
            whole_file(
                "file_dir_detection/src/example_mod/mod_sibling_private.rs",
                vec![],
            ),
        ),
        // No `mod` names this file.
        module(
            "file::example_mod_not_in_mod_rs::not_in_mod",
            "file_dir_detection/src/example_mod/not_in_mod.rs",
            &["crate", "example_mod", "not_in_mod"],
            whole_file("file_dir_detection/src/example_mod/not_in_mod.rs", vec![]),
        ),
        module(
            "file::example_mod_example_submod_mod_rs::example_submod",
            "file_dir_detection/src/example_mod/example_submod/mod.rs",
            &["crate", "example_mod", "example_submod"],
            whole_file(
                "file_dir_detection/src/example_mod/example_submod/mod.rs",
                vec![
                    "mod submod_sibling_one",
                    "mod submod_sibling_private",
                    "mod submod_sibling_two",
                    "fn item_in_example_submod",
                ],
            ),
        ),
        module(
            "decl::example_mod_example_submod_mod_rs::submod_sibling_one",
            "file_dir_detection/src/example_mod/example_submod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_submod",
                "submod_sibling_one",
            ],
            declared(Public, "pub mod submod_sibling_one;"),
        ),
        module(
            "decl::example_mod_example_submod_mod_rs::submod_sibling_private",
            "file_dir_detection/src/example_mod/example_submod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_submod",
                "submod_sibling_private",
            ],
            declared(Public, "pub mod submod_sibling_private;"),
        ),
        module(
            "decl::example_mod_example_submod_mod_rs::submod_sibling_two",
            "file_dir_detection/src/example_mod/example_submod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_submod",
                "submod_sibling_two",
            ],
            declared(Inherited, "mod submod_sibling_two;"),
        ),
        module(
            "file::example_mod_example_submod_submod_sibling_one_rs::submod_sibling_one",
            "file_dir_detection/src/example_mod/example_submod/submod_sibling_one.rs",
            &[
                "crate",
                "example_mod",
                "example_submod",
                "submod_sibling_one",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_submod/submod_sibling_one.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_example_submod_submod_sibling_private_rs::submod_sibling_private",
            "file_dir_detection/src/example_mod/example_submod/submod_sibling_private.rs",
            &[
                "crate",
                "example_mod",
                "example_submod",
                "submod_sibling_private",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_submod/submod_sibling_private.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_example_submod_submod_sibling_two_rs::submod_sibling_two",
            "file_dir_detection/src/example_mod/example_submod/submod_sibling_two.rs",
            &[
                "crate",
                "example_mod",
                "example_submod",
                "submod_sibling_two",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_submod/submod_sibling_two.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_example_private_submod_mod_rs::example_private_submod",
            "file_dir_detection/src/example_mod/example_private_submod/mod.rs",
            &["crate", "example_mod", "example_private_submod"],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/mod.rs",
                vec![
                    "mod public_submod_private_parent",
                    "mod very_private_submod",
                    "mod subsubmod",
                    "fn item_in_example_private_submod",
                ],
            ),
        ),
        module(
            "decl::example_mod_example_private_submod_mod_rs::public_submod_private_parent",
            "file_dir_detection/src/example_mod/example_private_submod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "public_submod_private_parent",
            ],
            declared(Public, "pub mod public_submod_private_parent;"),
        ),
        module(
            "decl::example_mod_example_private_submod_mod_rs::very_private_submod",
            "file_dir_detection/src/example_mod/example_private_submod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "very_private_submod",
            ],
            declared(Inherited, "mod very_private_submod;"),
        ),
        module(
            "decl::example_mod_example_private_submod_mod_rs::subsubmod",
            "file_dir_detection/src/example_mod/example_private_submod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
            ],
            declared(Public, "pub mod subsubmod;"),
        ),
        module(
            "file::example_mod_example_private_submod_public_submod_private_parent_rs::public_submod_private_parent",
            "file_dir_detection/src/example_mod/example_private_submod/public_submod_private_parent.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "public_submod_private_parent",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/public_submod_private_parent.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_example_private_submod_very_private_submod_rs::very_private_submod",
            "file_dir_detection/src/example_mod/example_private_submod/very_private_submod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "very_private_submod",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/very_private_submod.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_example_private_submod_subsubmod_mod_rs::subsubmod",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/subsubmod/mod.rs",
                vec!["mod subsubsubmod", "fn item_in_subsubmod"],
            ),
        ),
        module(
            "decl::example_mod_example_private_submod_subsubmod_mod_rs::subsubsubmod",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
                "subsubsubmod",
            ],
            declared(Public, "pub mod subsubsubmod;"),
        ),
        module(
            "file::example_mod_example_private_submod_subsubmod_subsubsubmod_mod_rs::subsubsubmod",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
                "subsubsubmod",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/mod.rs",
                vec!["mod deeply_nested_mod", "fn item_in_subsubsubmod"],
            ),
        ),
        module(
            "decl::example_mod_example_private_submod_subsubmod_subsubsubmod_mod_rs::deeply_nested_mod",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
                "subsubsubmod",
                "deeply_nested_mod",
            ],
            declared(Public, "pub mod deeply_nested_mod;"),
        ),
        // No `mod` names this file.
        module(
            "file::example_mod_example_private_submod_subsubmod_subsubsubmod_not_in_mod_deep_rs::not_in_mod_deep",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/not_in_mod_deep.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
                "subsubsubmod",
                "not_in_mod_deep",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/not_in_mod_deep.rs",
                vec![],
            ),
        ),
        module(
            "file::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs::deeply_nested_mod",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
                "subsubsubmod",
                "deeply_nested_mod",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/mod.rs",
                vec!["mod deeply_nested_file", "fn item_in_deeply_nested_mod"],
            ),
        ),
        module(
            "decl::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_mod_rs::deeply_nested_file",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/mod.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
                "subsubsubmod",
                "deeply_nested_mod",
                "deeply_nested_file",
            ],
            declared(Public, "pub mod deeply_nested_file;"),
        ),
        module(
            "file::example_mod_example_private_submod_subsubmod_subsubsubmod_deeply_nested_mod_deeply_nested_file_rs::deeply_nested_file",
            "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/deeply_nested_file.rs",
            &[
                "crate",
                "example_mod",
                "example_private_submod",
                "subsubmod",
                "subsubsubmod",
                "deeply_nested_mod",
                "deeply_nested_file",
            ],
            whole_file(
                "file_dir_detection/src/example_mod/example_private_submod/subsubmod/subsubsubmod/deeply_nested_mod/deeply_nested_file.rs",
                vec!["fn item_in_deeply_nested_file"],
            ),
        ),
        // No `mod` names this file.
        module(
            "file::second_sibling_rs::second_sibling",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling"],
            whole_file(
                "file_dir_detection/src/second_sibling.rs",
                vec![
                    "struct SampleStruct",
                    "trait SampleTrait",
                    "trait AnotherTrait",
                    "trait DefaultTrait",
                    "impl<T> SampleTrait<T> for SampleStruct<T> where T: Clone,",
                    "fn scope_check_func",
                    "mod not_child_of_main_dir",
                    "mod not_child_of_main_dir_with_imports",
                    "impl<T> AnotherTrait<T> for SampleStruct<T> where T: PartialEq,",
                    "impl<T> DefaultTrait for SampleStruct<T>",
                    "impl<T> SampleStruct<T>",
                    "struct NestedStruct",
                    "fn sample_function",
                    "enum SampleEnum",
                    "mod private_module",
                    "mod public_module",
                    "mod outer",
                    "mod intermediate",
                    "struct TupleStruct",
                    "struct UnitStruct",
                    "struct DocumentedStruct",
                    "struct DocInheritanceStruct",
                    "fn hidden_function",
                    "type StringVec",
                    "type PrivateTypeAlias",
                    "type ModuleTypeAlias",
                    "type GenericAlias",
                    "mod alias_module",
                    "struct ConditionalVisibilityStruct",
                    "fn multi_attr_function",
                    "struct ConditionalPrivateStruct",
                    "type Result",
                    "union IntOrFloat",
                    "const MAX_ITEMS",
                    "const MIN_ITEMS",
                    "static GLOBAL_COUNTER",
                    "static MUTABLE_COUNTER",
                    "macro test_macro",
                ],
            ),
        ),
        module(
            "inline::second_sibling_rs::not_child_of_main_dir",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "not_child_of_main_dir"],
            inline(
                Inherited,
                lines("mod not_child_of_main_dir {", "}", 11),
                vec!["fn cross_module_scope_check_func"],
            ),
        ),
        // The `use` in the body of a function is not in the graph.
        module(
            "inline::second_sibling_rs::not_child_of_main_dir_with_imports",
            "file_dir_detection/src/second_sibling.rs",
            &[
                "crate",
                "second_sibling",
                "not_child_of_main_dir_with_imports",
            ],
            inline(
                Inherited,
                lines("mod not_child_of_main_dir_with_imports {", "}", 30),
                vec![
                    "fn cross_module_scope_check_func_has_import",
                    "fn cross_module_with_func_and_trait_import",
                    "fn corred_sibling_file_imports",
                ],
            ),
        ),
        module(
            "inline::second_sibling_rs::private_module",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "private_module"],
            inline(
                Inherited,
                lines("mod private_module {", "}", 67),
                vec![
                    "struct PrivateStruct",
                    "impl PrivateStruct",
                    "fn public_function_in_private_module",
                    "fn private_function",
                    "struct PrivateStruct2",
                    "enum PrivateEnum",
                    "type PrivateTypeAlias",
                    "union PrivateUnion",
                    "trait PrivateTrait",
                    "impl PrivateTrait for PrivateStruct",
                    "const PRIVATE_CONST",
                    "static PRIVATE_STATIC",
                    "macro private_macro",
                ],
            ),
        ),
        module(
            "inline::second_sibling_rs::public_module",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "public_module"],
            ExpectedModuleNode {
                imports: vec!["super::*"],
                ..inline(
                    Public,
                    lines("pub mod public_module {", "}", 14),
                    vec!["use super::*", "struct ModuleStruct", "macro module_macro"],
                )
            },
        ),
        module(
            "inline::second_sibling_rs::outer",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "outer"],
            inline(
                Inherited,
                lines("mod outer {", "}", 15),
                vec!["mod middle", "fn outer_function"],
            ),
        ),
        module(
            "inline::second_sibling_rs::middle",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "outer", "middle"],
            inline(
                Public,
                lines("pub mod middle {", "}", 11),
                vec!["mod inner", "fn middle_function"],
            ),
        ),
        module(
            "inline::second_sibling_rs::inner",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "outer", "middle", "inner"],
            inline(
                Public,
                Src::Whole("pub mod inner {\n            pub fn deep_function() {}\n        }"),
                vec!["fn deep_function"],
            ),
        ),
        module(
            "inline::second_sibling_rs::intermediate",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "intermediate"],
            ExpectedModuleNode {
                imports: vec!["re_exported_fn", "nested_export_fn", "DefaultTrait"],
                ..inline(
                    Inherited,
                    lines("mod intermediate {", "}", 22),
                    vec![
                        "use super::outer::middle::inner::deep_function as re_exported_fn",
                        "use super::outer::middle::inner::deep_function as nested_export_fn",
                        "use super::DefaultTrait",
                        "struct ModuleStruct",
                        "impl DefaultTrait for ModuleStruct",
                        "enum ModuleEnum",
                    ],
                )
            },
        ),
        module(
            "inline::second_sibling_rs::alias_module",
            "file_dir_detection/src/second_sibling.rs",
            &["crate", "second_sibling", "alias_module"],
            inline(
                Inherited,
                Src::Whole("mod alias_module {\n    pub type ModulePrivateAlias = f64;\n}"),
                vec!["type ModulePrivateAlias"],
            ),
        ),
        module(
            "file::top_priv_mod_rs::top_priv_mod",
            "file_dir_detection/src/top_priv_mod.rs",
            &["crate", "top_priv_mod"],
            whole_file(
                "file_dir_detection/src/top_priv_mod.rs",
                vec![
                    "mod nested_pub_in_priv",
                    "mod nested_priv_in_priv",
                    "fn top_priv_func",
                    "fn top_priv_priv_func",
                ],
            ),
        ),
        module(
            "decl::top_priv_mod_rs::nested_pub_in_priv",
            "file_dir_detection/src/top_priv_mod.rs",
            &["crate", "top_priv_mod", "nested_pub_in_priv"],
            declared(Public, "pub mod nested_pub_in_priv;"),
        ),
        module(
            "decl::top_priv_mod_rs::nested_priv_in_priv",
            "file_dir_detection/src/top_priv_mod.rs",
            &["crate", "top_priv_mod", "nested_priv_in_priv"],
            declared(Inherited, "mod nested_priv_in_priv;"),
        ),
        module(
            "file::top_priv_mod_nested_priv_in_priv_rs::nested_priv_in_priv",
            "file_dir_detection/src/top_priv_mod/nested_priv_in_priv.rs",
            &["crate", "top_priv_mod", "nested_priv_in_priv"],
            whole_file(
                "file_dir_detection/src/top_priv_mod/nested_priv_in_priv.rs",
                vec!["fn nested_priv_pub_func", "fn nested_priv_priv_func"],
            ),
        ),
        module(
            "file::top_priv_mod_nested_pub_in_priv_rs::nested_pub_in_priv",
            "file_dir_detection/src/top_priv_mod/nested_pub_in_priv.rs",
            &["crate", "top_priv_mod", "nested_pub_in_priv"],
            whole_file(
                "file_dir_detection/src/top_priv_mod/nested_pub_in_priv.rs",
                vec!["fn nested_pub_func"],
            ),
        ),
        module(
            "file::top_pub_mod_rs::top_pub_mod",
            "file_dir_detection/src/top_pub_mod.rs",
            &["crate", "top_pub_mod"],
            whole_file(
                "file_dir_detection/src/top_pub_mod.rs",
                vec![
                    "mod nested_pub",
                    "mod nested_priv",
                    "fn top_pub_func",
                    "mod path_visible_mod",
                    "fn top_pub_priv_func",
                    "fn duplicate_name",
                ],
            ),
        ),
        module(
            "decl::top_pub_mod_rs::nested_pub",
            "file_dir_detection/src/top_pub_mod.rs",
            &["crate", "top_pub_mod", "nested_pub"],
            declared(Public, "pub mod nested_pub;"),
        ),
        module(
            "decl::top_pub_mod_rs::nested_priv",
            "file_dir_detection/src/top_pub_mod.rs",
            &["crate", "top_pub_mod", "nested_priv"],
            declared(Inherited, "mod nested_priv;"),
        ),
        module(
            "decl::top_pub_mod_rs::path_visible_mod",
            "file_dir_detection/src/top_pub_mod.rs",
            &["crate", "top_pub_mod", "path_visible_mod"],
            declared(
                Restricted(vec!["crate".to_string(), "top_pub_mod".to_string()]),
                "pub(in crate::top_pub_mod) mod path_visible_mod;",
            ),
        ),
        module(
            "file::top_pub_mod_nested_priv_rs::nested_priv",
            "file_dir_detection/src/top_pub_mod/nested_priv.rs",
            &["crate", "top_pub_mod", "nested_priv"],
            whole_file(
                "file_dir_detection/src/top_pub_mod/nested_priv.rs",
                vec!["fn nested_priv_pub_func", "fn nested_priv_priv_func"],
            ),
        ),
        module(
            "file::top_pub_mod_nested_pub_rs::nested_pub",
            "file_dir_detection/src/top_pub_mod/nested_pub.rs",
            &["crate", "top_pub_mod", "nested_pub"],
            whole_file(
                "file_dir_detection/src/top_pub_mod/nested_pub.rs",
                vec!["fn nested_pub_func"],
            ),
        ),
        module(
            "file::top_pub_mod_path_visible_mod_rs::path_visible_mod",
            "file_dir_detection/src/top_pub_mod/path_visible_mod.rs",
            &["crate", "top_pub_mod", "path_visible_mod"],
            whole_file(
                "file_dir_detection/src/top_pub_mod/path_visible_mod.rs",
                vec!["fn path_vis_func"],
            ),
        ),
        module(
            "file::fixture_types::lib_rs::crate",
            "fixture_types/src/lib.rs",
            &["crate"],
            ExpectedModuleNode {
                visibility: Public,
                imports: vec!["Debug"],
                ..whole_file_with(
                    "fixture_types/src/lib.rs",
                    vec![
                        "use std::fmt::Debug",
                        "mod func",
                        "type NamedType",
                        "type QualifiedPath",
                        "type Point",
                        "fn process_tuple",
                        "fn process_slice",
                        "type Buffer",
                        "fn process_array",
                        "fn process_ref",
                        "fn process_mut_ref",
                        "fn process_const_ptr",
                        "fn process_mut_ptr",
                        "type MathOperation",
                        "fn apply_op",
                        "trait Drawable",
                        "fn draw_object",
                        "type DrawableRef",
                        "fn process_impl_trait_arg",
                        "fn create_impl_trait_return",
                        "fn inferred_type_example",
                        "type ParenType",
                        "mod duplicate_names",
                    ],
                    vec![attribute("allow", &["dead_code", "unused_variables"])],
                    None,
                )
            },
        ),
        module(
            "decl::fixture_types::lib_rs::func",
            "fixture_types/src/lib.rs",
            &["crate", "func"],
            declared(Inherited, "mod func;"),
        ),
        module(
            "inline::fixture_types::lib_rs::duplicate_names",
            "fixture_types/src/lib.rs",
            &["crate", "duplicate_names"],
            ExpectedModuleNode {
                imports: vec!["Debug"],
                ..inline(
                    Inherited,
                    lines("mod duplicate_names {", "}", 91),
                    vec![
                        "use std::fmt::Debug",
                        "type NamedType",
                        "type QualifiedPath",
                        "type Point",
                        "fn process_tuple",
                        "fn process_slice",
                        "type Buffer",
                        "fn process_array",
                        "fn process_ref",
                        "fn process_mut_ref",
                        "fn process_const_ptr",
                        "fn process_mut_ptr",
                        "type MathOperation",
                        "fn apply_op",
                        "trait Drawable",
                        "fn draw_object",
                        "type DrawableRef",
                        "fn process_impl_trait_arg",
                        "fn create_impl_trait_return",
                        "fn inferred_type_example",
                        "type ParenType",
                        "mod duplicate_names",
                    ],
                )
            },
        ),
        module(
            "inline::fixture_types::lib_rs::duplicate_names::duplicate_names",
            "fixture_types/src/lib.rs",
            &["crate", "duplicate_names", "duplicate_names"],
            inline(Inherited, Src::Whole("mod duplicate_names {}"), vec![]),
        ),
        module(
            "file::fixture_types::func_mod_rs::func",
            "fixture_types/src/func/mod.rs",
            &["crate", "func"],
            whole_file("fixture_types/src/func/mod.rs", vec!["mod return_types"]),
        ),
        module(
            "decl::fixture_types::func_mod_rs::return_types",
            "fixture_types/src/func/mod.rs",
            &["crate", "func", "return_types"],
            declared(Inherited, "mod return_types;"),
        ),
        module(
            "file::fixture_types::func_return_types_rs::return_types",
            "fixture_types/src/func/return_types.rs",
            &["crate", "func", "return_types"],
            ExpectedModuleNode {
                imports: vec!["Display", "MathOperation", "Point"],
                ..whole_file(
                    "fixture_types/src/func/return_types.rs",
                    vec![
                        "use std::fmt::Display",
                        "use crate::MathOperation",
                        "use crate::Point",
                        "fn consumes_point",
                        "fn generic_func",
                        "fn math_operation_consumer",
                        "fn math_operation_producer",
                        "mod restricted_duplicate",
                    ],
                )
            },
        ),
        module(
            "inline::fixture_types::func_return_types_rs::restricted_duplicate",
            "fixture_types/src/func/return_types.rs",
            &["crate", "func", "return_types", "restricted_duplicate"],
            ExpectedModuleNode {
                imports: vec!["Display", "MathOperation", "Point"],
                ..inline(
                    Restricted(vec!["crate".to_string(), "func".to_string()]),
                    lines("pub(in crate::func) mod restricted_duplicate {", "}", 22),
                    vec![
                        "use std::fmt::Display",
                        "use crate::MathOperation",
                        "use crate::Point",
                        "fn consumes_point",
                        "fn generic_func",
                        "fn math_operation_consumer",
                        "fn math_operation_producer",
                    ],
                )
            },
        ),
        module(
            "file::fixture_nodes::lib_rs::crate",
            "fixture_nodes/src/lib.rs",
            &["crate"],
            ExpectedModuleNode {
                visibility: Public,
                ..whole_file(
                    "fixture_nodes/src/lib.rs",
                    vec![
                        "mod const_static",
                        "mod enums",
                        "mod impls",
                        "mod imports",
                        "mod macros",
                        "mod structs",
                        "mod traits",
                        "mod type_alias",
                        "mod unions",
                    ],
                )
            },
        ),
        module(
            "decl::fixture_nodes::lib_rs::const_static",
            "fixture_nodes/src/lib.rs",
            &["crate", "const_static"],
            declared(Public, "pub mod const_static;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::enums",
            "fixture_nodes/src/lib.rs",
            &["crate", "enums"],
            declared(Public, "pub mod enums;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::impls",
            "fixture_nodes/src/lib.rs",
            &["crate", "impls"],
            declared(Public, "pub mod impls;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::imports",
            "fixture_nodes/src/lib.rs",
            &["crate", "imports"],
            declared(Public, "pub mod imports;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::macros",
            "fixture_nodes/src/lib.rs",
            &["crate", "macros"],
            declared(Public, "pub mod macros;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::structs",
            "fixture_nodes/src/lib.rs",
            &["crate", "structs"],
            declared(Public, "pub mod structs;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::traits",
            "fixture_nodes/src/lib.rs",
            &["crate", "traits"],
            declared(Public, "pub mod traits;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::type_alias",
            "fixture_nodes/src/lib.rs",
            &["crate", "type_alias"],
            declared(Public, "pub mod type_alias;"),
        ),
        module(
            "decl::fixture_nodes::lib_rs::unions",
            "fixture_nodes/src/lib.rs",
            &["crate", "unions"],
            declared(Public, "pub mod unions;"),
        ),
        module(
            "file::fixture_nodes::const_static_rs::const_static",
            "fixture_nodes/src/const_static.rs",
            &["crate", "const_static"],
            whole_file_with(
                "fixture_nodes/src/const_static.rs",
                vec![
                    "const TOP_LEVEL_INT",
                    "const TOP_LEVEL_BOOL",
                    "static TOP_LEVEL_STR",
                    "static TOP_LEVEL_COUNTER",
                    "static TOP_LEVEL_CRATE_STATIC",
                    "const ARRAY_CONST",
                    "static TUPLE_STATIC",
                    "struct SimpleStruct",
                    "const STRUCT_CONST",
                    "type MyInt",
                    "const ALIASED_CONST",
                    "const EXPR_CONST",
                    "fn five",
                    "const FN_CALL_CONST",
                    "const doc_attr_const",
                    "static DOC_ATTR_STATIC",
                    "struct Container",
                    "impl Container",
                    "trait ExampleTrait",
                    "impl ExampleTrait for Container",
                    "mod inner_mod",
                    "fn use_all_const_static",
                ],
                vec![
                    attribute("allow", &["dead_code"]),
                    attribute("allow", &["unused_mut"]),
                ],
                Some("Test fixture for parsing const and static items."),
            ),
        ),
        module(
            "inline::fixture_nodes::const_static_rs::inner_mod",
            "fixture_nodes/src/const_static.rs",
            &["crate", "const_static", "inner_mod"],
            inline(
                Inherited,
                lines("mod inner_mod {", "}", 8),
                vec!["const INNER_CONST", "static INNER_MUT_STATIC"],
            ),
        ),
        // Without `CfgEnum`: its feature is off.
        module(
            "file::fixture_nodes::enums_rs::enums",
            "fixture_nodes/src/enums.rs",
            &["crate", "enums"],
            whole_file(
                "fixture_nodes/src/enums.rs",
                vec![
                    "enum SampleEnum1",
                    "enum EnumWithData",
                    "enum DocumentedEnum",
                    "enum SampleEnum",
                    "enum PrivateEnum",
                    "enum CrateEnum",
                    "enum GenericEnum",
                    "enum EnumWithAttributesAndDiscriminants",
                    "enum EnumWithMixedVariants",
                    "fn ensure_features",
                    "enum JustTypeGeneric",
                    "enum JustLifetimeGeneric",
                    "enum JustConstGeneric",
                    "enum JustWhereClause",
                    "enum OnlyTupleVariants",
                    "enum OnlyStructVariants",
                ],
            ),
        ),
        module(
            "file::fixture_nodes::impls_rs::impls",
            "fixture_nodes/src/impls.rs",
            &["crate", "impls"],
            ExpectedModuleNode {
                imports: vec!["Debug"],
                ..whole_file(
                    "fixture_nodes/src/impls.rs",
                    vec![
                        "use std::fmt::Debug",
                        "struct SimpleStruct",
                        "struct PrivateStruct",
                        "trait SimpleTrait",
                        "trait PrivateTrait",
                        "trait GenericTrait",
                        "trait AssocTrait",
                        "impl SimpleStruct",
                        "impl PrivateStruct",
                        "struct GenericStruct",
                        "impl<T> GenericStruct<T>",
                        "impl<T: Debug> GenericStruct<T>",
                        "impl<'a> GenericStruct<&'a str>",
                        "impl SimpleTrait for SimpleStruct",
                        "impl PrivateTrait for SimpleStruct",
                        "impl<T> SimpleTrait for GenericStruct<T> where T: Default + Copy + Into<i32>,",
                        "impl<T: Clone> GenericTrait<T> for GenericStruct<T>",
                        "impl SimpleTrait for i32",
                        "impl AssocTrait for SimpleStruct",
                        "impl<'a> SimpleTrait for &'a SimpleStruct",
                        "mod inner",
                    ],
                )
            },
        ),
        module(
            "inline::fixture_nodes::impls_rs::inner",
            "fixture_nodes/src/impls.rs",
            &["crate", "impls", "inner"],
            ExpectedModuleNode {
                imports: vec!["SimpleStruct", "SimpleTrait"],
                ..inline(
                    Inherited,
                    lines("mod inner {", "}", 18),
                    vec![
                        "use super::SimpleStruct",
                        "use super::SimpleTrait",
                        "impl SimpleStruct",
                        "struct InnerStruct",
                        "impl SimpleTrait for InnerStruct",
                    ],
                )
            },
        ),
        module(
            "file::fixture_nodes::imports_rs::imports",
            "fixture_nodes/src/imports.rs",
            &["crate", "imports"],
            ExpectedModuleNode {
                imports: vec![
                    "TupleStruct",
                    "UnitStruct",
                    "HashMap",
                    "fmt",
                    "Arc",
                    "MySimpleStruct",
                    "IoResult",
                    "EnumVariant1",
                    "TOP_LEVEL_BOOL",
                    "TOP_LEVEL_COUNTER",
                    "IntOrFloat",
                    "documented_macro",
                    "EnumWithData",
                    "SampleEnum1",
                    "MyGenTrait",
                    "SimpleTrait",
                    "fs",
                    "File",
                    "Path",
                    "PathBuf",
                    "TraitsMod",
                    "CrateVisibleStruct",
                    "CfgStructAlias",
                    "CfgTraitAlias",
                    "crate::traits::*",
                    "std::env::*",
                    "SubItem",
                    "AttributedStruct",
                    "SimpleId",
                    "Duration",
                    "serde",
                    "SerdeAlias",
                ],
                ..whole_file_with(
                    "fixture_nodes/src/imports.rs",
                    vec![
                        "use crate::structs::TupleStruct",
                        "use crate::structs::UnitStruct",
                        "use std::collections::HashMap",
                        "use std::fmt",
                        "use std::sync::Arc",
                        "use crate::structs::SampleStruct as MySimpleStruct",
                        "use std::io::Result as IoResult",
                        "use crate::enums::SampleEnum1::Variant1 as EnumVariant1",
                        "use crate::const_static::TOP_LEVEL_BOOL",
                        "use crate::const_static::TOP_LEVEL_COUNTER",
                        "use crate::unions::IntOrFloat",
                        "use crate::macros::documented_macro",
                        "use crate::enums::EnumWithData",
                        "use crate::enums::SampleEnum1",
                        "use crate::traits::GenericTrait as MyGenTrait",
                        "use crate::traits::SimpleTrait",
                        "use std::fs",
                        "use std::fs::File",
                        "use std::path::Path",
                        "use std::path::PathBuf",
                        "use crate::traits as TraitsMod",
                        "use crate::structs::SampleStruct as CrateVisibleStruct",
                        "use crate::structs::CfgOnlyStruct as CfgStructAlias",
                        "use crate::traits::SimpleTrait as CfgTraitAlias",
                        "use crate::traits::*",
                        "mod trait_chain",
                        "mod trait_chain_stage",
                        "use std::env::*",
                        "use self::sub_imports::SubItem",
                        "use super::structs::AttributedStruct",
                        "use crate::type_alias::SimpleId",
                        "use ::std::time::Duration",
                        "extern crate serde",
                        "extern crate serde as SerdeAlias",
                        "mod sub_imports",
                        "fn renamed_local_struct_import_param",
                        "fn glob_imported_documented_trait_bound",
                        "fn multi_hop_reexport_trait_bound",
                        "fn crate_boundary_type_alias_param",
                        "fn use_imported_items",
                    ],
                    vec![
                        attribute("allow", &["unused_imports"]),
                        attribute("allow", &["clippy :: single_component_path_imports"]),
                    ],
                    Some("Test fixture for parsing import (`use` and `extern crate`) statements."),
                )
            },
        ),
        module(
            "inline::fixture_nodes::imports_rs::trait_chain",
            "fixture_nodes/src/imports.rs",
            &["crate", "imports", "trait_chain"],
            ExpectedModuleNode {
                imports: vec!["ChainPublicTraitAlias"],
                ..inline(
                    Public,
                    Src::Whole(
                        "pub mod trait_chain {\n    pub use super::trait_chain_stage::StageOneTraitAlias as ChainPublicTraitAlias;\n}",
                    ),
                    vec![
                        "use super::trait_chain_stage::StageOneTraitAlias as ChainPublicTraitAlias",
                    ],
                )
            },
        ),
        module(
            "inline::fixture_nodes::imports_rs::trait_chain_stage",
            "fixture_nodes/src/imports.rs",
            &["crate", "imports", "trait_chain_stage"],
            ExpectedModuleNode {
                imports: vec!["StageOneTraitAlias"],
                ..inline(
                    Public,
                    Src::Whole(
                        "pub mod trait_chain_stage {\n    pub use crate::traits::SimpleTrait as StageOneTraitAlias;\n}",
                    ),
                    vec!["use crate::traits::SimpleTrait as StageOneTraitAlias"],
                )
            },
        ),
        module(
            "inline::fixture_nodes::imports_rs::sub_imports",
            "fixture_nodes/src/imports.rs",
            &["crate", "imports", "sub_imports"],
            ExpectedModuleNode {
                imports: vec!["fmt", "DocumentedEnum", "Arc", "NestedItem", "TupleStruct"],
                ..inline(
                    Public,
                    lines("pub mod sub_imports {", "}", 24),
                    vec![
                        "use super::fmt",
                        "use crate::enums::DocumentedEnum",
                        "use std::sync::Arc",
                        "use self::nested_sub::NestedItem",
                        "use super::super::structs::TupleStruct",
                        "struct SubItem",
                        "fn tuple_struct_from_grandparent_import",
                        "mod nested_sub",
                        "mod restricted_scope",
                    ],
                )
            },
        ),
        module(
            "inline::fixture_nodes::imports_rs::nested_sub",
            "fixture_nodes/src/imports.rs",
            &["crate", "imports", "sub_imports", "nested_sub"],
            inline(
                Public,
                Src::Whole("pub mod nested_sub {\n        pub struct NestedItem;\n    }"),
                vec!["struct NestedItem"],
            ),
        ),
        module(
            "inline::fixture_nodes::imports_rs::restricted_scope",
            "fixture_nodes/src/imports.rs",
            &["crate", "imports", "sub_imports", "restricted_scope"],
            ExpectedModuleNode {
                imports: vec!["RestrictedTraitAlias"],
                ..inline(
                    Public,
                    lines("pub mod restricted_scope {", "}", 3),
                    vec!["use crate::traits::SimpleTrait as RestrictedTraitAlias"],
                )
            },
        ),
        module(
            "file::fixture_nodes::macros_rs::macros",
            "fixture_nodes/src/macros.rs",
            &["crate", "macros"],
            ExpectedModuleNode {
                imports: vec!["documented_macro"],
                ..whole_file_with(
                    "fixture_nodes/src/macros.rs",
                    vec![
                        "macro exported_macro",
                        "macro local_macro",
                        "macro documented_macro",
                        "macro attributed_macro",
                        "use crate::documented_macro",
                    ],
                    vec![attribute("allow", &["unused_macros"])],
                    Some(
                        "Test fixture for parsing macro definitions (`macro_rules!` and procedural).",
                    ),
                )
            },
        ),
        module(
            "file::fixture_nodes::structs_rs::structs",
            "fixture_nodes/src/structs.rs",
            &["crate", "structs"],
            whole_file(
                "fixture_nodes/src/structs.rs",
                vec![
                    "struct SampleStruct",
                    "struct TupleStruct",
                    "struct UnitStruct",
                    "struct GenericStruct",
                    "struct AttributedStruct",
                    "struct DocumentedStruct",
                    "struct CfgOnlyStruct",
                ],
            ),
        ),
        module(
            "file::fixture_nodes::traits_rs::traits",
            "fixture_nodes/src/traits.rs",
            &["crate", "traits"],
            ExpectedModuleNode {
                imports: vec!["Debug"],
                ..whole_file(
                    "fixture_nodes/src/traits.rs",
                    vec![
                        "use std::fmt::Debug",
                        "trait SimpleTrait",
                        "trait InternalTrait",
                        "trait CrateTrait",
                        "trait DocumentedTrait",
                        "trait GenericTrait",
                        "trait LifetimeTrait",
                        "trait ComplexGenericTrait",
                        "trait AssocTypeTrait",
                        "trait AssocTypeWithBounds",
                        "trait AssocConstTrait",
                        "trait SuperTrait",
                        "trait MultiSuperTrait",
                        "trait GenericSuperTrait",
                        "trait AttributedTrait",
                        "trait UnsafeTrait",
                        "mod inner",
                        "impl dyn inner::InnerPublicTrait",
                        "trait SelfUsageTrait",
                        "trait SelfInAssocBound",
                    ],
                )
            },
        ),
        module(
            "inline::fixture_nodes::traits_rs::inner",
            "fixture_nodes/src/traits.rs",
            &["crate", "traits", "inner"],
            inline(
                Inherited,
                lines("mod inner {", "}", 16),
                vec![
                    "trait InnerSecretTrait",
                    "trait InnerPublicTrait",
                    "trait SuperGraphNodeTrait",
                ],
            ),
        ),
        module(
            "file::fixture_nodes::type_alias_rs::type_alias",
            "fixture_nodes/src/type_alias.rs",
            &["crate", "type_alias"],
            whole_file(
                "fixture_nodes/src/type_alias.rs",
                vec![
                    "type SimpleId",
                    "type InternalCounter",
                    "type CrateBuffer",
                    "type Point",
                    "type GenericContainer",
                    "type DisplayableContainer",
                    "type Mapping",
                    "type MathOperation",
                    "type OldId",
                    "type IdAlias",
                    "type ComplexGeneric",
                    "mod inner",
                    "type UseInner",
                    "type UseOuterPoint",
                    "type StrSlice",
                    "type MutStrSlice",
                    "type ConstRawPtr",
                    "type MutRawPtr",
                    "type ByteArray",
                    "type DynDrawable",
                ],
            ),
        ),
        module(
            "inline::fixture_nodes::type_alias_rs::inner",
            "fixture_nodes/src/type_alias.rs",
            &["crate", "type_alias", "inner"],
            inline(
                Inherited,
                lines("mod inner {", "}", 10),
                vec!["type InnerSecret", "type InnerPublic", "type OuterPoint"],
            ),
        ),
        module(
            "file::fixture_nodes::unions_rs::unions",
            "fixture_nodes/src/unions.rs",
            &["crate", "unions"],
            whole_file(
                "fixture_nodes/src/unions.rs",
                vec![
                    "union IntOrFloat",
                    "union SecretData",
                    "union CrateUnion",
                    "union DocumentedUnion",
                    "union GenericUnion",
                    "union ReprCUnion",
                    "union UnionWithFieldAttr",
                    "mod inner",
                    "type UseInnerUnion",
                ],
            ),
        ),
        module(
            "inline::fixture_nodes::unions_rs::inner",
            "fixture_nodes/src/unions.rs",
            &["crate", "unions", "inner"],
            inline(
                Inherited,
                lines("mod inner {", "}", 13),
                vec!["union InnerSecret", "union InnerPublic"],
            ),
        ),
        // No `mod` names this file.
        module(
            "file::fixture_nodes::new_test_module_rs::new_test_module",
            "fixture_nodes/src/new_test_module.rs",
            &["crate", "new_test_module"],
            whole_file_with(
                "fixture_nodes/src/new_test_module.rs",
                vec![
                    "struct NewTestStruct",
                    "impl NewTestStruct",
                    "const NEW_MODULE_CONSTANT",
                    "static NEW_MODULE_COUNTER",
                    "enum NewTestEnum",
                    "impl NewTestEnum",
                    "trait NewTestTrait",
                    "impl NewTestTrait for NewTestStruct",
                    "fn demonstrate_new_module",
                    "mod tests",
                ],
                vec![],
                Some(
                    "A new test module to validate file creation and editing capabilities\nwithin the ploke fixture crate.",
                ),
            ),
        ),
        module_if(
            "inline::fixture_nodes::new_test_module_rs::tests",
            "fixture_nodes/src/new_test_module.rs",
            &["crate", "new_test_module", "tests"],
            Some(&["test"]),
            ExpectedModuleNode {
                imports: vec!["super::*"],
                cfgs: vec!["test"],
                ..inline(
                    Inherited,
                    lines("#[cfg(test)]\nmod tests {", "}", 28),
                    vec![
                        "use super::*",
                        "fn test_struct_creation",
                        "fn test_enum_description",
                        "fn test_trait_implementation",
                    ],
                )
            },
        ),
        module_if(
            "file::fixture_rare_items::modules_rs::modules",
            "fixture_rare_items/src/modules.rs",
            &["crate", "modules"],
            Some(&["not (feature = \"absent\")"]),
            ExpectedModuleNode {
                cfgs: vec!["not (feature = \"absent\")"],
                ..whole_file_with(
                    "fixture_rare_items/src/modules.rs",
                    vec!["mod inline"],
                    vec![attribute("allow", &["dead_code"])],
                    Some(
                        "Rare forms of modules. This file has a condition.\n\nA second paragraph.",
                    ),
                )
            },
        ),
        // What is written inside of the braces with `#!` and `//!` belongs to the module too.
        module_if(
            "inline::fixture_rare_items::modules_rs::inline",
            "fixture_rare_items/src/modules.rs",
            &["crate", "modules", "inline"],
            Some(&["not (feature = \"absent\")", "not (feature = \"missing\")"]),
            ExpectedModuleNode {
                attributes: vec![
                    attribute("allow", &["unused"]),
                    attribute("allow", &["clippy :: all"]),
                ],
                docstring: Some("Attributes and conditions outside,\nand docs inside."),
                cfgs: vec!["not (feature = \"missing\")"],
                ..inline(
                    Restricted(vec!["crate".to_string(), "modules".to_string()]),
                    lines(
                        "/// Attributes and conditions outside,\n#[allow(unused)]\n#[cfg(not(feature = \"missing\"))]\npub(in crate::modules) mod inline {",
                        "}",
                        8,
                    ),
                    vec!["const INSIDE"],
                )
            },
        ),
    ]
}
