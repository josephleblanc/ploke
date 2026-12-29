//! Impls.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::Src;
use syn_parser::parser::nodes::{ExpectedImplNode, ImplNode};

use super::parts::{const_param, lifetime_param, type_param, where_predicate};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static IMPLS: LazyLock<Table<ImplNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

fn rows() -> Vec<Row<ImplNode>> {
    vec![
        row(
            "crate::const_static::inherent_Container",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "impl Container",
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl Container {\n    /// An associated constant within an impl block.\n    pub const IMPL_CONST: usize = 1024;\n\n    // Note: Static items are not allowed directly in inherent impls.\n    // static IMPL_STATIC: bool = true; // Compile Error\n}",
                ),
                trait_type_is_some: false,
                methods: vec![],
                assoc_consts: vec!["IMPL_CONST"],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::const_static::impl_ExampleTrait_for_Container",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/const_static.rs",
                ident: "impl ExampleTrait for Container",
                expected_path: &["crate", "const_static"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl ExampleTrait for Container {\n    /// Implementation of the trait's associated constant.\n    const TRAIT_REQ_CONST: bool = true;\n}",
                ),
                trait_type_is_some: true,
                methods: vec![],
                assoc_consts: vec!["TRAIT_REQ_CONST"],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inherent_SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl SimpleStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Ends {
                    first: "impl SimpleStruct {",
                    last: "}",
                    lines: 13,
                },
                trait_type_is_some: false,
                methods: vec!["new", "private_method", "public_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inherent_PrivateStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl PrivateStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl PrivateStruct {\n    fn get_secret_len(&self) -> usize {\n        self.secret.len()\n    }\n}",
                ),
                trait_type_is_some: false,
                methods: vec!["get_secret_len"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inherent_GenericStruct_T",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl <T> GenericStruct < T >",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl<T> GenericStruct<T> {\n    pub fn get_value_ref(&self) -> &T {\n        &self.value\n    }\n}",
                ),
                trait_type_is_some: false,
                methods: vec!["get_value_ref"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![type_param("T", 0)],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inherent_GenericStruct_T_Debug",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl <T : Debug> GenericStruct < T >",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl<T: Debug> GenericStruct<T> {\n    pub fn print_value(&self) {\n        println!(\"{:?}\", self.value);\n    }\n}",
                ),
                trait_type_is_some: false,
                methods: vec!["print_value"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![type_param("T", 1)],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inherent_GenericStruct_str",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl <'a> GenericStruct < & 'a str >",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl<'a> GenericStruct<&'a str> {\n    fn get_str_len(&self) -> usize {\n        self.value.len()\n    }\n}",
                ),
                trait_type_is_some: false,
                methods: vec!["get_str_len"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![lifetime_param("a", vec![])],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_SimpleTrait_for_SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl SimpleTrait for SimpleStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl SimpleTrait for SimpleStruct {\n    fn trait_method(&self) -> i32 {\n        self.data\n    }\n}",
                ),
                trait_type_is_some: true,
                methods: vec!["trait_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_PrivateTrait_for_SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl PrivateTrait for SimpleStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl PrivateTrait for SimpleStruct {\n    fn private_trait_method(&self) {\n        println!(\"Private trait impl: {}\", self.data);\n    }\n}",
                ),
                trait_type_is_some: true,
                methods: vec!["private_trait_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_SimpleTrait_for_GenericStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl <T> where T : Default + Copy + Into < i32 > , SimpleTrait for GenericStruct < T >",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl<T> SimpleTrait for GenericStruct<T>\nwhere\n    T: Default + Copy + Into<i32>,\n{\n    fn trait_method(&self) -> i32 {\n        self.value.into()\n    }\n}",
                ),
                trait_type_is_some: true,
                methods: vec!["trait_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![type_param("T", 0)],
                where_predicates: vec![where_predicate(3)],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_GenericTrait_for_GenericStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl <T : Clone> GenericTrait < T > for GenericStruct < T >",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl<T: Clone> GenericTrait<T> for GenericStruct<T> {\n    fn generic_trait_method(&self, value: T) {\n        // Method uses T from both trait and struct generics\n    }\n}",
                ),
                trait_type_is_some: true,
                methods: vec!["generic_trait_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![type_param("T", 1)],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_SimpleTrait_for_i32",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl SimpleTrait for i32",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl SimpleTrait for i32 {\n    fn trait_method(&self) -> i32 {\n        *self\n    }\n}",
                ),
                trait_type_is_some: true,
                methods: vec!["trait_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_AssocTrait_for_SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl AssocTrait for SimpleStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl AssocTrait for SimpleStruct {\n    type Output = String;\n    const ID: u32 = 123;\n\n    fn create_output(&self) -> Self::Output {\n        format!(\"Data: {}\", self.data)\n    }\n}",
                ),
                trait_type_is_some: true,
                methods: vec!["create_output"],
                assoc_consts: vec!["ID"],
                assoc_types: vec!["Output"],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::impl_SimpleTrait_for_ref_SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl <'a> SimpleTrait for & 'a SimpleStruct",
                expected_path: &["crate", "impls"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl<'a> SimpleTrait for &'a SimpleStruct {\n    fn trait_method(&self) -> i32 {\n        self.data\n    }\n}",
                ),
                trait_type_is_some: true,
                methods: vec!["trait_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![lifetime_param("a", vec![])],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inner::inherent_SimpleStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl SimpleStruct",
                expected_path: &["crate", "impls", "inner"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl SimpleStruct {\n        pub(super) fn method_in_module(&self) -> i32 {\n            self.data + 1\n        }\n    }",
                ),
                trait_type_is_some: false,
                methods: vec!["method_in_module"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::impls::inner::impl_SimpleTrait_for_InnerStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/impls.rs",
                ident: "impl SimpleTrait for InnerStruct",
                expected_path: &["crate", "impls", "inner"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole(
                    "impl SimpleTrait for InnerStruct {\n        fn trait_method(&self) -> i32 {\n            42\n        }\n    }",
                ),
                trait_type_is_some: true,
                methods: vec!["trait_method"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::new_test_module::inherent_NewTestStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/new_test_module.rs",
                ident: "impl NewTestStruct",
                expected_path: &["crate", "new_test_module"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Ends {
                    first: "impl NewTestStruct {",
                    last: "}",
                    lines: 19,
                },
                trait_type_is_some: false,
                methods: vec!["new", "uppercase_content", "is_high_priority"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::new_test_module::inherent_NewTestEnum",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/new_test_module.rs",
                ident: "impl NewTestEnum",
                expected_path: &["crate", "new_test_module"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Ends {
                    first: "impl NewTestEnum {",
                    last: "}",
                    lines: 11,
                },
                trait_type_is_some: false,
                methods: vec!["describe"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::new_test_module::impl_NewTestTrait_for_NewTestStruct",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/new_test_module.rs",
                ident: "impl NewTestTrait for NewTestStruct",
                expected_path: &["crate", "new_test_module"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Ends {
                    first: "/// Implement the new trait for NewTestStruct",
                    last: "}",
                    lines: 14,
                },
                trait_type_is_some: true,
                methods: vec!["process", "summary"],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::traits::inherent_dyn_InnerPublicTrait",
            ParanoidArgs {
                fixture: "fixture_nodes",
                relative_file_path: "src/traits.rs",
                ident: "impl dyn inner :: InnerPublicTrait",
                expected_path: &["crate", "traits"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Whole("impl dyn inner::InnerPublicTrait {}"),
                trait_type_is_some: false,
                methods: vec![],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
        row(
            "crate::parts::impl_Shape_for_Holder",
            ParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                ident: "impl <'a, T : Debug, const N : usize> where T : Clone , Vec < T > : Clone , Shape for Holder < 'a , T , N >",
                expected_path: &["crate", "parts"],
                item_kind: ItemKind::Impl,
                expected_cfg: Some(&["not (feature = \"absent\")"]),
            },
            ExpectedImplNode {
                span: Src::Ends {
                    first: "#[cfg(not(feature = \"absent\"))]",
                    last: "}",
                    lines: 19,
                },
                trait_type_is_some: true,
                methods: vec!["part"],
                assoc_consts: vec!["CORNERS"],
                assoc_types: vec!["Part"],
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    type_param("T", 1),
                    const_param("N"),
                ],
                where_predicates: vec![where_predicate(1), where_predicate(1)],
                cfgs: vec!["not (feature = \"absent\")"],
            },
        ),
        row(
            "crate::parts::inherent_Holder",
            ParanoidArgs {
                fixture: "fixture_rare_items",
                relative_file_path: "src/parts.rs",
                ident: "impl <'a, T, const N : usize> Holder < 'a , T , N >",
                expected_path: &["crate", "parts"],
                item_kind: ItemKind::Impl,
                expected_cfg: None,
            },
            ExpectedImplNode {
                span: Src::Ends {
                    first: "impl<'a, T, const N: usize> Holder<'a, T, N> {",
                    last: "}",
                    lines: 37,
                },
                trait_type_is_some: false,
                methods: vec![
                    "generic", "patterns", "by_value", "boxed", "short", "in_full",
                ],
                assoc_consts: vec![],
                assoc_types: vec![],
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    type_param("T", 0),
                    const_param("N"),
                ],
                where_predicates: vec![],
                cfgs: vec![],
            },
        ),
    ]
}
