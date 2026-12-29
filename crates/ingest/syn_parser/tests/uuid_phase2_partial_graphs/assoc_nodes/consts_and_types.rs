//! Every associated const and type of `fixture_nodes`.

use crate::common::assoc_paranoid_test_fields_and_values;
use crate::common::rows::*;
use crate::common::{AssocOwner, AssocParanoidArgs};
use lazy_static::lazy_static;
use std::collections::HashMap;
use syn_parser::parser::nodes::{
    AssocConstNode, AssocTypeNode, ExpectedAssocConstNode, ExpectedAssocTypeNode,
};
use syn_parser::parser::types::VisibilityKind;

pub const LOG_TEST_ASSOC: &str = "log_test_assoc";

const IMPLS: (&str, &[&str]) = ("src/impls.rs", &["crate", "impls"]);
const CONSTS: (&str, &[&str]) = ("src/const_static.rs", &["crate", "const_static"]);
const TRAITS: (&str, &[&str]) = ("src/traits.rs", &["crate", "traits"]);

const CONTAINER: AssocOwner = AssocOwner::Impl { span: (2241, 2480) };
const EXAMPLE_FOR_CONTAINER: AssocOwner = AssocOwner::Impl { span: (2591, 2725) };
const ASSOC_FOR_SIMPLE: AssocOwner = AssocOwner::Impl { span: (2487, 2666) };

fn item(
    (relative_file_path, expected_path): (&'static str, &'static [&'static str]),
    owner: AssocOwner<'static>,
    ident: &'static str,
) -> AssocParanoidArgs<'static> {
    AssocParanoidArgs {
        fixture: "fixture_nodes",
        relative_file_path,
        expected_path,
        owner,
        ident,
        expected_cfg: None,
    }
}

fn in_trait(trait_name: &'static str) -> AssocOwner<'static> {
    AssocOwner::Trait { trait_name }
}

/// Without attributes or a doc comment. An item of a trait is as visible as the trait, as in rustc.
fn constant(
    name: &'static str,
    first: &'static str,
    value: Option<&'static str>,
) -> ExpectedAssocConstNode {
    ExpectedAssocConstNode {
        name,
        text: whole(first),
        visibility: VisibilityKind::Inherited,
        value,
        attributes: vec![],
        docstring: None,
        cfgs: vec![],
    }
}

fn type_row(name: &'static str, first: &'static str, has_type: bool) -> ExpectedAssocTypeNode {
    ExpectedAssocTypeNode {
        lifetimes: vec![],
        name,
        text: whole(first),
        visibility: VisibilityKind::Inherited,
        has_type,
        generic_params: vec![],
        where_bounds: vec![],
        attributes: vec![],
        docstring: None,
        cfgs: vec![],
    }
}

lazy_static! {
    pub static ref EXPECTED_CONST_ARGS: HashMap<&'static str, AssocParanoidArgs<'static>> = HashMap::from([
        ("Container::IMPL_CONST", item(CONSTS, CONTAINER, "IMPL_CONST")),
        ("ExampleTrait::TRAIT_REQ_CONST", item(CONSTS, in_trait("ExampleTrait"), "TRAIT_REQ_CONST")),
        ("<Container as ExampleTrait>::TRAIT_REQ_CONST", item(CONSTS, EXAMPLE_FOR_CONTAINER, "TRAIT_REQ_CONST")),
        ("impls::AssocTrait::ID", item(IMPLS, in_trait("AssocTrait"), "ID")),
        ("<SimpleStruct as AssocTrait>::ID", item(IMPLS, ASSOC_FOR_SIMPLE, "ID")),
        ("AssocConstTrait::ID", item(TRAITS, in_trait("AssocConstTrait"), "ID")),
    ]);
    static ref EXPECTED_CONST_DATA: HashMap<&'static str, ExpectedAssocConstNode> = HashMap::from([
        (
            "Container::IMPL_CONST",
            ExpectedAssocConstNode {
                visibility: VisibilityKind::Public,
                docstring: Some("An associated constant within an impl block."),
                ..constant(
                    "IMPL_CONST",
                    "/// An associated constant within an impl block.\n    pub const IMPL_CONST: usize = 1024;",
                    Some("1024"),
                )
            },
        ),
        (
            "ExampleTrait::TRAIT_REQ_CONST",
            ExpectedAssocConstNode {
                docstring: Some("An associated constant required by a trait."),
                ..constant(
                    "TRAIT_REQ_CONST",
                    "/// An associated constant required by a trait.\n    const TRAIT_REQ_CONST: bool;",
                    None,
                )
            },
        ),
        (
            "<Container as ExampleTrait>::TRAIT_REQ_CONST",
            ExpectedAssocConstNode {
                docstring: Some("Implementation of the trait's associated constant."),
                ..constant(
                    "TRAIT_REQ_CONST",
                    "/// Implementation of the trait's associated constant.\n    const TRAIT_REQ_CONST: bool = true;",
                    Some("true"),
                )
            },
        ),
        ("impls::AssocTrait::ID", ExpectedAssocConstNode { visibility: VisibilityKind::Public, ..constant("ID", "const ID: u32;", None) }),
        ("<SimpleStruct as AssocTrait>::ID", constant("ID", "const ID: u32 = 123;", Some("123"))),
        ("AssocConstTrait::ID", ExpectedAssocConstNode { visibility: VisibilityKind::Public, ..constant("ID", "const ID: u32;", None) }),
    ]);
    pub static ref EXPECTED_TYPE_ARGS: HashMap<&'static str, AssocParanoidArgs<'static>> = HashMap::from([
        ("impls::AssocTrait::Output", item(IMPLS, in_trait("AssocTrait"), "Output")),
        ("<SimpleStruct as AssocTrait>::Output", item(IMPLS, ASSOC_FOR_SIMPLE, "Output")),
        ("AssocTypeTrait::Output", item(TRAITS, in_trait("AssocTypeTrait"), "Output")),
        ("AssocTypeWithBounds::BoundedOutput", item(TRAITS, in_trait("AssocTypeWithBounds"), "BoundedOutput")),
        ("SelfInAssocBound::Related", item(TRAITS, in_trait("SelfInAssocBound"), "Related")),
    ]);
    // The bounds of a type in a trait are in the row of the trait.
    static ref EXPECTED_TYPE_DATA: HashMap<&'static str, ExpectedAssocTypeNode> = HashMap::from([
        ("impls::AssocTrait::Output", ExpectedAssocTypeNode { visibility: VisibilityKind::Public, ..type_row("Output", "type Output;", false) }),
        ("<SimpleStruct as AssocTrait>::Output", type_row("Output", "type Output = String;", true)),
        ("AssocTypeTrait::Output", ExpectedAssocTypeNode { visibility: VisibilityKind::Public, ..type_row("Output", "type Output;", false) }),
        (
            "AssocTypeWithBounds::BoundedOutput",
            ExpectedAssocTypeNode { visibility: VisibilityKind::Public, ..type_row("BoundedOutput", "type BoundedOutput: Debug + Clone;", false) },
        ),
        ("SelfInAssocBound::Related", ExpectedAssocTypeNode { visibility: VisibilityKind::Public, ..type_row("Related", "type Related: SimpleTrait;", false) }),
    ]);
}

macro_rules! assoc_rows {
    ($args:ident, $data:ident, $node:ident, $row:ident, $as_node:ident; $($test:ident: $key:literal),* $(,)?) => {$(
        assoc_paranoid_test_fields_and_values!($test, $key, $args, $data, $node, $row, $as_node, LOG_TEST_ASSOC);
    )*};
}

assoc_rows! {
    EXPECTED_CONST_ARGS, EXPECTED_CONST_DATA, AssocConstNode, ExpectedAssocConstNode, as_assoc_const;
    const_of_inherent_impl: "Container::IMPL_CONST",
    documented_const_of_trait: "ExampleTrait::TRAIT_REQ_CONST",
    documented_const_of_trait_impl: "<Container as ExampleTrait>::TRAIT_REQ_CONST",
    const_of_trait: "impls::AssocTrait::ID",
    const_of_trait_impl: "<SimpleStruct as AssocTrait>::ID",
    const_of_trait_with_method: "AssocConstTrait::ID",
}

assoc_rows! {
    EXPECTED_TYPE_ARGS, EXPECTED_TYPE_DATA, AssocTypeNode, ExpectedAssocTypeNode, as_assoc_type;
    type_of_trait: "impls::AssocTrait::Output",
    type_of_trait_impl: "<SimpleStruct as AssocTrait>::Output",
    type_of_trait_with_method: "AssocTypeTrait::Output",
    type_with_bounds: "AssocTypeWithBounds::BoundedOutput",
    type_with_local_bound: "SelfInAssocBound::Related",
}
