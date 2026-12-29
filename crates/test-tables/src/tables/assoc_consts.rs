//! Constants in impls and traits.

use std::sync::LazyLock;

use syn_parser::parser::expect::{HashOf, Src};
use syn_parser::parser::nodes::{AssocConstNode, Attribute, ExpectedAssocConstNode};
use syn_parser::parser::types::VisibilityKind::*;

use crate::assoc_args::{AssocOwner, AssocParanoidArgs};
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static ASSOC_CONSTS: LazyLock<Table<AssocConstNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<AssocConstNode>> {
    vec![
        row(
            "crate::const_static::inherent_Container::IMPL_CONST",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                expected_path: &["crate", "const_static"],
                owner: AssocOwner::Impl { span: (2241, 2480) },
                ident: "IMPL_CONST",
                expected_cfg: None,
            },
            ExpectedAssocConstNode {
                name: "IMPL_CONST",
                span: Src::Whole(
                    "/// An associated constant within an impl block.\n    pub const IMPL_CONST: usize = 1024;",
                ),
                visibility: Public,
                value: Some("1024"),
                attributes: vec![],
                docstring: Some("An associated constant within an impl block."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::ExampleTrait::TRAIT_REQ_CONST",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                expected_path: &["crate", "const_static"],
                owner: AssocOwner::Trait {
                    trait_name: "ExampleTrait",
                },
                ident: "TRAIT_REQ_CONST",
                expected_cfg: None,
            },
            ExpectedAssocConstNode {
                name: "TRAIT_REQ_CONST",
                span: Src::Whole(
                    "/// An associated constant required by a trait.\n    const TRAIT_REQ_CONST: bool;",
                ),
                visibility: Inherited,
                value: None,
                attributes: vec![],
                docstring: Some("An associated constant required by a trait."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::impl_ExampleTrait_for_Container::TRAIT_REQ_CONST",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                expected_path: &["crate", "const_static"],
                owner: AssocOwner::Impl { span: (2591, 2725) },
                ident: "TRAIT_REQ_CONST",
                expected_cfg: None,
            },
            ExpectedAssocConstNode {
                name: "TRAIT_REQ_CONST",
                span: Src::Whole(
                    "/// Implementation of the trait's associated constant.\n    const TRAIT_REQ_CONST: bool = true;",
                ),
                visibility: Inherited,
                value: Some("true"),
                attributes: vec![],
                docstring: Some("Implementation of the trait's associated constant."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::trait_AssocTrait::ID",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                expected_path: &["crate", "impls"],
                owner: AssocOwner::Trait {
                    trait_name: "AssocTrait",
                },
                ident: "ID",
                expected_cfg: None,
            },
            ExpectedAssocConstNode {
                name: "ID",
                span: Src::Whole("const ID: u32;"),
                visibility: Public,
                value: None,
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_AssocTrait_for_SimpleStruct::ID",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                expected_path: &["crate", "impls"],
                owner: AssocOwner::Impl { span: (2487, 2666) },
                ident: "ID",
                expected_cfg: None,
            },
            ExpectedAssocConstNode {
                name: "ID",
                span: Src::Whole("const ID: u32 = 123;"),
                visibility: Inherited,
                value: Some("123"),
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::traits::AssocConstTrait::ID",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/traits.rs",
                expected_path: &["crate", "traits"],
                owner: AssocOwner::Trait {
                    trait_name: "AssocConstTrait",
                },
                ident: "ID",
                expected_cfg: None,
            },
            ExpectedAssocConstNode {
                name: "ID",
                span: Src::Whole("const ID: u32;"),
                visibility: Public,
                value: None,
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_rare_items::Shape::CORNERS",
            AssocParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                expected_path: &["crate", "parts"],
                owner: AssocOwner::Trait {
                    trait_name: "Shape",
                },
                ident: "CORNERS",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
            },
            ExpectedAssocConstNode {
                name: "CORNERS",
                span: Src::Whole(
                    "/// With a default.\n    #[allow(unused)]\n    #[cfg(not(feature = \"absent\"))]\n    const CORNERS: u32 = 2 + 2;",
                ),
                visibility: Public,
                value: Some("2 + 2"),
                attributes: vec![Attribute {
                    name: "allow".to_string(),
                    args: vec!["unused".to_string()],
                    value: None,
                }],
                docstring: Some("With a default."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec!["not (feature = \"absent\")"],
            },
        ),
        row(
            "fixture_rare_items::impl_Shape_for_Holder::CORNERS",
            AssocParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                expected_path: &["crate", "parts"],
                owner: AssocOwner::Impl { span: (1929, 2338) },
                ident: "CORNERS",
                expected_cfg: Some(&["not (feature = \"absent\")", "not (feature = \"absent\")"]),
            },
            ExpectedAssocConstNode {
                name: "CORNERS",
                span: Src::Whole("#[cfg(not(feature = \"absent\"))]\n    const CORNERS: u32 = 3;"),
                visibility: Inherited,
                value: Some("3"),
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec!["not (feature = \"absent\")"],
            },
        ),
    ]
}
