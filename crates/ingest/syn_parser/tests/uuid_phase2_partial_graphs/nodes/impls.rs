//! Every `impl` of `fixture_nodes`. The name of an impl is its header as `syn` prints it, and its ID is made from that.

use crate::common::ParanoidArgs;
use crate::common::paranoid_test_fields_and_values;
use crate::common::rows::*;
use lazy_static::lazy_static;
use ploke_core::ItemKind;
use std::collections::HashMap;
use syn_parser::parser::nodes::{ExpectedImplNode, ImplNode};

pub const LOG_TEST_IMPL: &str = "log_test_impl";

const IMPLS: (&str, &[&str]) = ("src/impls.rs", &["crate", "impls"]);
const INNER: (&str, &[&str]) = ("src/impls.rs", &["crate", "impls", "inner"]);
const CONSTS: (&str, &[&str]) = ("src/const_static.rs", &["crate", "const_static"]);
const TRAITS: (&str, &[&str]) = ("src/traits.rs", &["crate", "traits"]);

fn header(
    (relative_file_path, expected_path): (&'static str, &'static [&'static str]),
    ident: &'static str,
) -> ParanoidArgs<'static> {
    ParanoidArgs {
        fixture: "fixture_nodes",
        relative_file_path,
        expected_path,
        ident,
        item_kind: ItemKind::Impl,
        expected_cfg: None,
    }
}

/// `impl Type { .. }` with only methods. `first` is the header as in the file.
fn inherent(first: &'static str, methods: Vec<&'static str>) -> ExpectedImplNode {
    ExpectedImplNode {
        is_unsafe: false,
        attributes: vec![],
        docstring: None,
        text: text(first, "\n}"),
        has_trait: false,
        methods,
        assoc_consts: vec![],
        assoc_types: vec![],
        generic_params: vec![],
        where_bounds: vec![],
        cfgs: vec![],
    }
}

/// `impl Trait for Type { .. }` with only methods.
fn of_trait(first: &'static str, methods: Vec<&'static str>) -> ExpectedImplNode {
    ExpectedImplNode {
        is_unsafe: false,
        has_trait: true,
        ..inherent(first, methods)
    }
}

lazy_static! {
    pub static ref EXPECTED_IMPL_ARGS: HashMap<&'static str, ParanoidArgs<'static>> = HashMap::from(
        [
            ("SimpleStruct", header(IMPLS, "impl SimpleStruct")),
            ("PrivateStruct", header(IMPLS, "impl PrivateStruct")),
            (
                "GenericStruct<T>",
                header(IMPLS, "impl <T> GenericStruct < T >")
            ),
            (
                "GenericStruct<T: Debug>",
                header(IMPLS, "impl <T : Debug> GenericStruct < T >")
            ),
            (
                "GenericStruct<&str>",
                header(IMPLS, "impl <'a> GenericStruct < & 'a str >")
            ),
            (
                "SimpleTrait for SimpleStruct",
                header(IMPLS, "impl SimpleTrait for SimpleStruct")
            ),
            (
                "PrivateTrait for SimpleStruct",
                header(IMPLS, "impl PrivateTrait for SimpleStruct")
            ),
            (
                "SimpleTrait for GenericStruct<T>",
                header(
                    IMPLS,
                    "impl <T> where T : Default + Copy + Into < i32 > , SimpleTrait for GenericStruct < T >",
                ),
            ),
            (
                "GenericTrait<T> for GenericStruct<T>",
                header(
                    IMPLS,
                    "impl <T : Clone> GenericTrait < T > for GenericStruct < T >"
                ),
            ),
            (
                "SimpleTrait for i32",
                header(IMPLS, "impl SimpleTrait for i32")
            ),
            (
                "AssocTrait for SimpleStruct",
                header(IMPLS, "impl AssocTrait for SimpleStruct")
            ),
            (
                "SimpleTrait for &SimpleStruct",
                header(IMPLS, "impl <'a> SimpleTrait for & 'a SimpleStruct")
            ),
            ("inner::SimpleStruct", header(INNER, "impl SimpleStruct")),
            (
                "inner::SimpleTrait for InnerStruct",
                header(INNER, "impl SimpleTrait for InnerStruct")
            ),
            ("Container", header(CONSTS, "impl Container")),
            (
                "ExampleTrait for Container",
                header(CONSTS, "impl ExampleTrait for Container")
            ),
            (
                "dyn InnerPublicTrait",
                header(TRAITS, "impl dyn inner :: InnerPublicTrait")
            ),
        ]
    );
    static ref EXPECTED_IMPL_DATA: HashMap<&'static str, ExpectedImplNode> = HashMap::from([
        (
            "SimpleStruct",
            inherent(
                "impl SimpleStruct {",
                vec!["new", "private_method", "public_method"]
            ),
        ),
        (
            "PrivateStruct",
            inherent("impl PrivateStruct {", vec!["get_secret_len"])
        ),
        (
            "GenericStruct<T>",
            ExpectedImplNode {
                generic_params: vec![type_param("T", 0)],
                ..inherent("impl<T> GenericStruct<T> {", vec!["get_value_ref"])
            },
        ),
        (
            "GenericStruct<T: Debug>",
            ExpectedImplNode {
                generic_params: vec![type_param("T", 1)],
                ..inherent("impl<T: Debug> GenericStruct<T> {", vec!["print_value"])
            },
        ),
        (
            "GenericStruct<&str>",
            ExpectedImplNode {
                generic_params: vec![lifetime_param("a")],
                ..inherent("impl<'a> GenericStruct<&'a str> {", vec!["get_str_len"])
            },
        ),
        (
            "SimpleTrait for SimpleStruct",
            of_trait("impl SimpleTrait for SimpleStruct {", vec!["trait_method"]),
        ),
        (
            "PrivateTrait for SimpleStruct",
            of_trait(
                "impl PrivateTrait for SimpleStruct {",
                vec!["private_trait_method"]
            ),
        ),
        (
            "SimpleTrait for GenericStruct<T>",
            ExpectedImplNode {
                generic_params: vec![type_param("T", 0)],
                where_bounds: vec![3],
                ..of_trait(
                    "impl<T> SimpleTrait for GenericStruct<T>\nwhere",
                    vec!["trait_method"]
                )
            },
        ),
        (
            "GenericTrait<T> for GenericStruct<T>",
            ExpectedImplNode {
                generic_params: vec![type_param("T", 1)],
                ..of_trait(
                    "impl<T: Clone> GenericTrait<T> for GenericStruct<T> {",
                    vec!["generic_trait_method"],
                )
            },
        ),
        (
            "SimpleTrait for i32",
            of_trait("impl SimpleTrait for i32 {", vec!["trait_method"])
        ),
        (
            "AssocTrait for SimpleStruct",
            ExpectedImplNode {
                assoc_consts: vec!["ID"],
                assoc_types: vec!["Output"],
                ..of_trait("impl AssocTrait for SimpleStruct {", vec!["create_output"])
            },
        ),
        (
            "SimpleTrait for &SimpleStruct",
            ExpectedImplNode {
                generic_params: vec![lifetime_param("a")],
                ..of_trait(
                    "impl<'a> SimpleTrait for &'a SimpleStruct {",
                    vec!["trait_method"]
                )
            },
        ),
        (
            "inner::SimpleStruct",
            ExpectedImplNode {
                text: text("impl SimpleStruct {", "\n    }").after("mod inner {"),
                ..inherent("", vec!["method_in_module"])
            },
        ),
        (
            "inner::SimpleTrait for InnerStruct",
            ExpectedImplNode {
                text: text("impl SimpleTrait for InnerStruct {", "\n    }"),
                ..of_trait("", vec!["trait_method"])
            },
        ),
        (
            "Container",
            ExpectedImplNode {
                assoc_consts: vec!["IMPL_CONST"],
                ..inherent("impl Container {", vec![])
            },
        ),
        (
            "ExampleTrait for Container",
            ExpectedImplNode {
                assoc_consts: vec!["TRAIT_REQ_CONST"],
                ..of_trait("impl ExampleTrait for Container {", vec![])
            },
        ),
        (
            "dyn InnerPublicTrait",
            ExpectedImplNode {
                text: whole("impl dyn inner::InnerPublicTrait {}"),
                ..inherent("", vec![])
            },
        ),
    ]);
}

macro_rules! impl_rows {
    ($($test:ident: $key:literal),* $(,)?) => {$(
        paranoid_test_fields_and_values!(
            $test,
            $key,
            EXPECTED_IMPL_ARGS,
            EXPECTED_IMPL_DATA,
            ImplNode,
            ExpectedImplNode,
            as_impl,
            LOG_TEST_IMPL
        );
    )*};
}

impl_rows! {
    inherent_impl: "SimpleStruct",
    inherent_impl_of_private_struct: "PrivateStruct",
    inherent_impl_with_type_param: "GenericStruct<T>",
    inherent_impl_with_bound: "GenericStruct<T: Debug>",
    inherent_impl_with_lifetime: "GenericStruct<&str>",
    trait_impl: "SimpleTrait for SimpleStruct",
    private_trait_impl: "PrivateTrait for SimpleStruct",
    trait_impl_with_where_clause: "SimpleTrait for GenericStruct<T>",
    generic_trait_impl: "GenericTrait<T> for GenericStruct<T>",
    trait_impl_for_primitive: "SimpleTrait for i32",
    trait_impl_with_const_and_type: "AssocTrait for SimpleStruct",
    trait_impl_for_reference: "SimpleTrait for &SimpleStruct",
    inherent_impl_in_inline_module: "inner::SimpleStruct",
    trait_impl_in_inline_module: "inner::SimpleTrait for InnerStruct",
    inherent_impl_with_const: "Container",
    trait_impl_with_const: "ExampleTrait for Container",
    empty_impl_of_trait_object: "dyn InnerPublicTrait",
}
