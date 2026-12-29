//! Traits.

use std::sync::LazyLock;

use ploke_core::ItemKind;
use syn_parser::parser::expect::{ExpectedGenericParam, HashOf, Src};
use syn_parser::parser::nodes::{ExpectedTraitNode, TraitNode};
use syn_parser::parser::types::VisibilityKind::{self, *};

use super::parts::{
    attribute, default_const, lifetime_param, outlives, type_param, value_attribute,
    where_predicate,
};
use crate::ParanoidArgs;
use crate::table::{Row, Table, row};

/// The items without a row, see [`crate::ledger`]. This number only goes down.
const MISSING: [&str; 0] = [];

pub static TRAITS: LazyLock<Table<TraitNode>> = LazyLock::new(|| Table::new(&MISSING, rows()));

/// A trait of `fixture_nodes/src/traits.rs`. The rows of other files write out what differs.
const TRAITS_FILE: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_nodes",
    relative_file_path: "src/traits.rs",
    ident: "",
    expected_path: &["crate", "traits"],
    item_kind: ItemKind::Trait,
    expected_cfg: None,
};
const INNER: ParanoidArgs = ParanoidArgs {
    expected_path: &["crate", "traits", "inner"],
    ..TRAITS_FILE
};
const IMPLS: ParanoidArgs = ParanoidArgs {
    relative_file_path: "src/impls.rs",
    expected_path: &["crate", "impls"],
    ..TRAITS_FILE
};
const TYPES: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_types",
    relative_file_path: "src/lib.rs",
    expected_path: &["crate"],
    ..TRAITS_FILE
};
const RARE: ParanoidArgs = ParanoidArgs {
    fixture: "fixture_rare_items",
    ..TRAITS_FILE
};

/// A trait with nothing in it, and without generic parameters, supertraits, attributes, a doc comment and conditions.
/// A row writes out what differs.
fn plain(name: &'static str, visibility: VisibilityKind, span: Src) -> ExpectedTraitNode {
    ExpectedTraitNode {
        name,
        span,
        visibility,
        is_unsafe: false,
        is_auto: false,
        methods: vec![],
        assoc_consts: vec![],
        assoc_types: vec![],
        generic_params: vec![],
        where_predicates: vec![],
        super_traits_count: 0,
        attributes: vec![],
        docstring: None,
        tracking_hash: Some(HashOf::Source),
        cfgs: vec![],
    }
}

fn rows() -> Vec<Row<TraitNode>> {
    vec![
        row(
            "crate::traits::SimpleTrait",
            ParanoidArgs {
                ident: "SimpleTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["required_method"],
                ..plain(
                    "SimpleTrait",
                    Public,
                    Src::Whole("pub trait SimpleTrait {\n    fn required_method(&self) -> i32;\n}"),
                )
            },
        ),
        row(
            "crate::traits::InternalTrait",
            ParanoidArgs {
                ident: "InternalTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["default_method"],
                ..plain(
                    "InternalTrait",
                    Inherited,
                    Src::Whole(
                        "trait InternalTrait {\n    fn default_method(&self) -> String {\n        \"Default implementation\".to_string()\n    }\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::CrateTrait",
            ParanoidArgs {
                ident: "CrateTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["crate_method"],
                ..plain(
                    "CrateTrait",
                    Crate,
                    Src::Whole("pub(crate) trait CrateTrait {\n    fn crate_method(&self);\n}"),
                )
            },
        ),
        row(
            "crate::traits::DocumentedTrait",
            ParanoidArgs {
                ident: "DocumentedTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["documented_method"],
                docstring: Some("Documented public trait"),
                ..plain(
                    "DocumentedTrait",
                    Public,
                    Src::Whole(
                        "/// Documented public trait\npub trait DocumentedTrait {\n    /// Required method documentation\n    fn documented_method(&self);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::GenericTrait",
            ParanoidArgs {
                ident: "GenericTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["process"],
                generic_params: vec![type_param("T", 0)],
                ..plain(
                    "GenericTrait",
                    Public,
                    Src::Whole(
                        "pub trait GenericTrait<T> {\n    fn process(&self, item: T) -> T;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::LifetimeTrait",
            ParanoidArgs {
                ident: "LifetimeTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["get_ref"],
                generic_params: vec![lifetime_param("a", vec![])],
                ..plain(
                    "LifetimeTrait",
                    Public,
                    Src::Whole(
                        "pub trait LifetimeTrait<'a> {\n    fn get_ref(&'a self) -> &'a str;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::ComplexGenericTrait",
            ParanoidArgs {
                ident: "ComplexGenericTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["complex_process"],
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    type_param("T", 2),
                    type_param("S", 2),
                ],
                // `T: 'a`.
                where_predicates: vec![where_predicate(1)],
                ..plain(
                    "ComplexGenericTrait",
                    Public,
                    Src::Whole(
                        "pub trait ComplexGenericTrait<'a, T: Debug + Clone, S: Send + Sync>\nwhere\n    T: 'a,\n{\n    fn complex_process(&'a self, item: T, other: S) -> &'a T;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::AssocTypeTrait",
            ParanoidArgs {
                ident: "AssocTypeTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["generate"],
                assoc_types: vec!["Output"],
                ..plain(
                    "AssocTypeTrait",
                    Public,
                    Src::Whole(
                        "pub trait AssocTypeTrait {\n    type Output;\n    fn generate(&self) -> Self::Output;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::AssocTypeWithBounds",
            ParanoidArgs {
                ident: "AssocTypeWithBounds",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["generate_bounded"],
                assoc_types: vec!["BoundedOutput"],
                ..plain(
                    "AssocTypeWithBounds",
                    Public,
                    Src::Whole(
                        "pub trait AssocTypeWithBounds {\n    type BoundedOutput: Debug + Clone;\n    fn generate_bounded(&self) -> Self::BoundedOutput;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::AssocConstTrait",
            ParanoidArgs {
                ident: "AssocConstTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["get_id"],
                assoc_consts: vec!["ID"],
                ..plain(
                    "AssocConstTrait",
                    Public,
                    Src::Whole(
                        "pub trait AssocConstTrait {\n    const ID: u32;\n    fn get_id(&self) -> u32 {\n        Self::ID\n    }\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::SuperTrait",
            ParanoidArgs {
                ident: "SuperTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["super_method"],
                super_traits_count: 1,
                ..plain(
                    "SuperTrait",
                    Public,
                    Src::Whole(
                        "pub trait SuperTrait: SimpleTrait {\n    fn super_method(&self);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::MultiSuperTrait",
            ParanoidArgs {
                ident: "MultiSuperTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["multi_super_method"],
                super_traits_count: 3,
                ..plain(
                    "MultiSuperTrait",
                    Public,
                    Src::Whole(
                        "pub trait MultiSuperTrait: SimpleTrait + InternalTrait + Debug {\n    fn multi_super_method(&self);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::GenericSuperTrait",
            ParanoidArgs {
                ident: "GenericSuperTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["generic_super_method"],
                generic_params: vec![type_param("T", 0)],
                super_traits_count: 1,
                ..plain(
                    "GenericSuperTrait",
                    Public,
                    Src::Whole(
                        "pub trait GenericSuperTrait<T>: GenericTrait<T> {\n    fn generic_super_method(&self, item: T);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::AttributedTrait",
            ParanoidArgs {
                ident: "AttributedTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["calculate"],
                attributes: vec![value_attribute("must_use", "Trait results should be used")],
                ..plain(
                    "AttributedTrait",
                    Public,
                    Src::Whole(
                        "#[must_use = \"Trait results should be used\"]\npub trait AttributedTrait {\n    fn calculate(&self) -> f64;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::UnsafeTrait",
            ParanoidArgs {
                ident: "UnsafeTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                is_unsafe: true,
                methods: vec!["unsafe_method"],
                ..plain(
                    "UnsafeTrait",
                    Public,
                    Src::Whole(
                        "pub unsafe trait UnsafeTrait {\n    unsafe fn unsafe_method(&self);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::inner::InnerSecretTrait",
            ParanoidArgs {
                ident: "InnerSecretTrait",
                ..INNER
            },
            ExpectedTraitNode {
                methods: vec!["secret_op"],
                ..plain(
                    "InnerSecretTrait",
                    Inherited,
                    Src::Whole("trait InnerSecretTrait {\n        fn secret_op(&self);\n    }"),
                )
            },
        ),
        row(
            "crate::traits::inner::InnerPublicTrait",
            ParanoidArgs {
                ident: "InnerPublicTrait",
                ..INNER
            },
            ExpectedTraitNode {
                methods: vec!["public_inner_op"],
                ..plain(
                    "InnerPublicTrait",
                    Public,
                    Src::Whole(
                        "pub trait InnerPublicTrait {\n        fn public_inner_op(&self);\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::traits::inner::SuperGraphNodeTrait",
            ParanoidArgs {
                ident: "SuperGraphNodeTrait",
                ..INNER
            },
            ExpectedTraitNode {
                methods: vec!["super_visible_op"],
                super_traits_count: 1,
                ..plain(
                    "SuperGraphNodeTrait",
                    Restricted(vec!["super".to_string()]),
                    Src::Whole(
                        "pub(super) trait SuperGraphNodeTrait: super::SimpleTrait {\n        fn super_visible_op(&self);\n    }",
                    ),
                )
            },
        ),
        row(
            "crate::traits::SelfUsageTrait",
            ParanoidArgs {
                ident: "SelfUsageTrait",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["returns_self", "takes_self"],
                ..plain(
                    "SelfUsageTrait",
                    Public,
                    Src::Whole(
                        "pub trait SelfUsageTrait {\n    fn returns_self(self) -> Self\n    where\n        Self: Sized;\n    fn takes_self(&self, other: &Self);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::traits::SelfInAssocBound",
            ParanoidArgs {
                ident: "SelfInAssocBound",
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["get_related"],
                assoc_types: vec!["Related"],
                ..plain(
                    "SelfInAssocBound",
                    Public,
                    Src::Whole(
                        "pub trait SelfInAssocBound {\n    type Related: SimpleTrait; // Related type must implement SimpleTrait\n    fn get_related(&self) -> Self::Related;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::impls::SimpleTrait",
            ParanoidArgs {
                ident: "SimpleTrait",
                ..IMPLS
            },
            ExpectedTraitNode {
                methods: vec!["trait_method"],
                ..plain(
                    "SimpleTrait",
                    Public,
                    Src::Whole("pub trait SimpleTrait {\n    fn trait_method(&self) -> i32;\n}"),
                )
            },
        ),
        row(
            "crate::impls::PrivateTrait",
            ParanoidArgs {
                ident: "PrivateTrait",
                ..IMPLS
            },
            ExpectedTraitNode {
                methods: vec!["private_trait_method"],
                ..plain(
                    "PrivateTrait",
                    Inherited,
                    Src::Whole("trait PrivateTrait {\n    fn private_trait_method(&self);\n}"),
                )
            },
        ),
        row(
            "crate::impls::GenericTrait",
            ParanoidArgs {
                ident: "GenericTrait",
                ..IMPLS
            },
            ExpectedTraitNode {
                methods: vec!["generic_trait_method"],
                generic_params: vec![type_param("T", 0)],
                ..plain(
                    "GenericTrait",
                    Public,
                    Src::Whole(
                        "pub trait GenericTrait<T> {\n    fn generic_trait_method(&self, value: T);\n}",
                    ),
                )
            },
        ),
        row(
            "crate::impls::AssocTrait",
            ParanoidArgs {
                ident: "AssocTrait",
                ..IMPLS
            },
            ExpectedTraitNode {
                methods: vec!["create_output"],
                assoc_consts: vec!["ID"],
                assoc_types: vec!["Output"],
                ..plain(
                    "AssocTrait",
                    Public,
                    Src::Whole(
                        "pub trait AssocTrait {\n    type Output;\n    const ID: u32;\n\n    fn create_output(&self) -> Self::Output;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::const_static::ExampleTrait",
            ParanoidArgs {
                ident: "ExampleTrait",
                relative_file_path: "src/const_static.rs",
                expected_path: &["crate", "const_static"],
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                assoc_consts: vec!["TRAIT_REQ_CONST"],
                ..plain(
                    "ExampleTrait",
                    Inherited,
                    Src::Whole(
                        "trait ExampleTrait {\n    /// An associated constant required by a trait.\n    const TRAIT_REQ_CONST: bool;\n}",
                    ),
                )
            },
        ),
        row(
            "crate::new_test_module::NewTestTrait",
            ParanoidArgs {
                ident: "NewTestTrait",
                relative_file_path: "src/new_test_module.rs",
                expected_path: &["crate", "new_test_module"],
                ..TRAITS_FILE
            },
            ExpectedTraitNode {
                methods: vec!["process", "summary"],
                docstring: Some("A new trait for testing trait implementation patterns"),
                ..plain(
                    "NewTestTrait",
                    Public,
                    Src::Ends {
                        first: "/// A new trait for testing trait implementation patterns\npub trait NewTestTrait {",
                        last: "}",
                        lines: 10,
                    },
                )
            },
        ),
        row(
            "crate::Drawable",
            ParanoidArgs {
                ident: "Drawable",
                ..TYPES
            },
            ExpectedTraitNode {
                methods: vec!["draw"],
                ..plain(
                    "Drawable",
                    Public,
                    Src::Whole("pub trait Drawable {\n    fn draw(&self);\n}"),
                )
            },
        ),
        row(
            "crate::duplicate_names::Drawable",
            ParanoidArgs {
                ident: "Drawable",
                expected_path: &["crate", "duplicate_names"],
                ..TYPES
            },
            ExpectedTraitNode {
                methods: vec!["draw"],
                ..plain(
                    "Drawable",
                    Public,
                    Src::Whole("pub trait Drawable {\n        fn draw(&self);\n    }"),
                )
            },
        ),
        row(
            "fixture_rare_items::Full",
            ParanoidArgs {
                ident: "Full",
                expected_cfg: Some(&["not (feature = \"absent\")"]),
                ..RARE
            },
            ExpectedTraitNode {
                is_unsafe: true,
                methods: vec!["first", "second"],
                assoc_consts: vec!["FIRST", "SECOND"],
                assoc_types: vec!["One", "Two"],
                generic_params: vec![
                    lifetime_param("a", vec![]),
                    lifetime_param("b", vec!["a"]),
                    ExpectedGenericParam::Type {
                        name: "T",
                        // `Clone + 'a`.
                        bounds_count: 2,
                        default_is_some: true,
                    },
                    default_const("N", "2"),
                ],
                // `T: Debug + Display`, `Option<T>: Clone` and `'b: 'a`.
                where_predicates: vec![
                    where_predicate(2),
                    where_predicate(1),
                    outlives("b", vec!["a"]),
                ],
                // `Debug + Send + 'a`.
                super_traits_count: 3,
                attributes: vec![attribute("must_use", &[]), attribute("allow", &["unused"])],
                docstring: Some(
                    "Every kind of generic parameter and of item, attributes and a condition.",
                ),
                cfgs: vec!["not (feature = \"absent\")"],
                ..plain(
                    "Full",
                    Restricted(vec!["crate".to_string(), "traits".to_string()]),
                    Src::Ends {
                        first: "/// Every kind of generic parameter and of item, attributes and a condition.",
                        last: "}",
                        lines: 26,
                    },
                )
            },
        ),
        row(
            "fixture_rare_items::Marker",
            ParanoidArgs {
                ident: "Marker",
                ..RARE
            },
            plain("Marker", Inherited, Src::Whole("trait Marker {}")),
        ),
        row(
            "fixture_rare_items::Quiet",
            ParanoidArgs {
                relative_file_path: "src/qualifiers.rs",
                ident: "Quiet",
                expected_path: &["crate", "qualifiers"],
                expected_cfg: Some(&["test"]),
                ..RARE
            },
            ExpectedTraitNode {
                is_auto: true,
                cfgs: vec!["test"],
                ..plain(
                    "Quiet",
                    Inherited,
                    Src::Whole("#[cfg(test)]\nauto trait Quiet {}"),
                )
            },
        ),
    ]
}
