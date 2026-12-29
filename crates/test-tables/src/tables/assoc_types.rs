//! Types in impls and traits.

use std::sync::LazyLock;

use syn_parser::parser::expect::{HashOf, Src};
use syn_parser::parser::nodes::{AssocTypeNode, Attribute, ExpectedAssocTypeNode};
use syn_parser::parser::types::VisibilityKind::*;

use super::parts::{lifetime_param, type_param, where_predicate};
use crate::assoc_args::{AssocOwner, AssocParanoidArgs};
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static ASSOC_TYPES: LazyLock<Table<AssocTypeNode>> =
    LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<AssocTypeNode>> {
    vec![
        row(
            "crate::impls::trait_AssocTrait::Output",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                expected_path: &["crate", "impls"],
                owner: AssocOwner::Trait {
                    trait_name: "AssocTrait",
                },
                ident: "Output",
                expected_cfg: None,
            },
            ExpectedAssocTypeNode {
                name: "Output",
                span: Src::Whole("type Output;"),
                visibility: Public,
                bounds_count: 0,
                type_id_is_some: false,
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_AssocTrait_for_SimpleStruct::Output",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                expected_path: &["crate", "impls"],
                owner: AssocOwner::Impl { span: (2487, 2666) },
                ident: "Output",
                expected_cfg: None,
            },
            ExpectedAssocTypeNode {
                name: "Output",
                span: Src::Whole("type Output = String;"),
                visibility: Inherited,
                bounds_count: 0,
                type_id_is_some: true,
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::traits::AssocTypeTrait::Output",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/traits.rs",
                expected_path: &["crate", "traits"],
                owner: AssocOwner::Trait {
                    trait_name: "AssocTypeTrait",
                },
                ident: "Output",
                expected_cfg: None,
            },
            ExpectedAssocTypeNode {
                name: "Output",
                span: Src::Whole("type Output;"),
                visibility: Public,
                bounds_count: 0,
                type_id_is_some: false,
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::traits::AssocTypeWithBounds::BoundedOutput",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/traits.rs",
                expected_path: &["crate", "traits"],
                owner: AssocOwner::Trait {
                    trait_name: "AssocTypeWithBounds",
                },
                ident: "BoundedOutput",
                expected_cfg: None,
            },
            ExpectedAssocTypeNode {
                name: "BoundedOutput",
                span: Src::Whole("type BoundedOutput: Debug + Clone;"),
                visibility: Public,
                bounds_count: 2,
                type_id_is_some: false,
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "crate::traits::SelfInAssocBound::Related",
            AssocParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/traits.rs",
                expected_path: &["crate", "traits"],
                owner: AssocOwner::Trait {
                    trait_name: "SelfInAssocBound",
                },
                ident: "Related",
                expected_cfg: None,
            },
            ExpectedAssocTypeNode {
                name: "Related",
                span: Src::Whole("type Related: SimpleTrait;"),
                visibility: Public,
                bounds_count: 1,
                type_id_is_some: false,
                generic_params: vec![],
                where_predicates: vec![],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
        row(
            "fixture_rare_items::Shape::Part",
            AssocParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                expected_path: &["crate", "parts"],
                owner: AssocOwner::Trait {
                    trait_name: "Shape",
                },
                ident: "Part",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
            },
            ExpectedAssocTypeNode {
                name: "Part",
                span: Src::Whole(
                    "/// With parameters of its own.\n    #[allow(unused)]\n    #[cfg(not(feature = \"absent\"))]\n    type Part<'p, U: Clone>: Debug\n    where\n        Self: 'p,\n        U: Display;",
                ),
                visibility: Public,
                bounds_count: 1,
                type_id_is_some: false,
                generic_params: vec![lifetime_param("p", vec![]), type_param("U", 1)],
                // `Self: 'p` and `U: Display`.
                where_predicates: vec![where_predicate(1), where_predicate(1)],
                attributes: vec![Attribute {
                    name: "allow".to_string(),
                    args: vec!["unused".to_string()],
                    value: None,
                }],
                docstring: Some("With parameters of its own."),
                tracking_hash: Some(HashOf::Source),
                cfgs: vec!["not (feature = \"absent\")"],
            },
        ),
        row(
            "fixture_rare_items::impl_Shape_for_Holder::Part",
            AssocParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                expected_path: &["crate", "parts"],
                owner: AssocOwner::Impl { span: (1929, 2338) },
                ident: "Part",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
            },
            ExpectedAssocTypeNode {
                name: "Part",
                span: Src::Whole(
                    "type Part<'p, U: Clone>\n        = Option<&'p T>\n    where\n        Self: 'p,\n        U: Display;",
                ),
                visibility: Inherited,
                bounds_count: 0,
                type_id_is_some: true,
                generic_params: vec![lifetime_param("p", vec![]), type_param("U", 1)],
                // `Self: 'p` and `U: Display`.
                where_predicates: vec![where_predicate(1), where_predicate(1)],
                attributes: vec![],
                docstring: None,
                tracking_hash: Some(HashOf::Source),
                cfgs: vec![],
            },
        ),
    ]
}
