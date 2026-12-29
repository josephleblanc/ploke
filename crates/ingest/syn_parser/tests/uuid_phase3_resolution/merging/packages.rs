//! What merging changes in each fixture, by hand from the source.

/// All of it is empty for a fixture that is not in [`package`].
#[derive(Clone, Copy)]
pub struct Package {
    pub name: &'static str,
    /// Files that a `#[path]` leads to, or that such a file declares, with the module path that they get.
    pub moved: &'static [(&'static str, &'static str)],
    /// `mod name;` with a `#[path]` to a file that already has the path of another one.
    pub again: &'static [(&'static str, &'static str)],
    /// Files that no `mod name;` leads to.
    pub unused: &'static [&'static str],
    /// `mod name;` without a file, with the reason.
    pub fileless: &'static [(&'static str, &'static str)],
    pub imports: Imports,
    /// Where the parser is wrong. The lists of `imports` are right.
    pub faults: &'static [Fault],
}

/// An import and the items that it brings in. An import that is not in a list has no item in the package.
///
/// The name of an item is the path of its module and what the source says, as in `crate::a fn b`. In a package with several
/// targets, the root file of the first target that uses the file comes before it. The name of a file is its module path.
type Links = &'static [(&'static str, &'static [&'static str])];

#[derive(Clone, Copy)]
pub enum Imports {
    Listed(&'static [Links]),
    /// The tests that compare them.
    CheckedIn(#[allow(dead_code)] &'static str),
}

/// An import with the wrong sources.
#[derive(Clone, Copy)]
pub struct Fault {
    pub import: &'static str,
    pub missing: &'static [&'static str],
    pub extra: &'static [&'static str],
    pub reason: &'static str,
}

const EXPORTED_MACRO: &[Fault] = &[
    Fault {
        import: "crate::macros use crate::documented_macro",
        missing: &["crate::macros macro documented_macro"],
        extra: &[],
        reason: "a macro with `#[macro_export]` is not known by its path in the root of the crate",
    },
    Fault {
        import: "crate::imports use crate::macros::documented_macro",
        missing: &[],
        extra: &["crate::macros macro documented_macro"],
        reason: "a macro is taken for an item of its module, which only its re-export is",
    },
];

const UNCHANGED: Package = Package {
    name: "",
    moved: &[],
    again: &[],
    unused: &[],
    fileless: &[],
    imports: Imports::Listed(&[]),
    faults: &[],
};

pub fn package(name: &str) -> Package {
    let package = PACKAGES.iter().find(|package| package.name == name);
    package.copied().unwrap_or(Package {
        name: String::leak(name.to_string()),
        ..UNCHANGED
    })
}

const PACKAGES: &[Package] = &[
    Package {
        name: "example_crate",
        imports: Imports::Listed(&[&[(
            "crate::tests use super::*",
            &[
                "crate mod module_one",
                "crate mod module_two",
                "crate fn add",
                "crate mod tests",
            ],
        )]]),
        ..UNCHANGED
    },
    Package {
        name: "file_dir_detection",
        moved: &[("src/custom_path/real_file.rs", "crate::logical_name")],
        unused: &[
            "src/second_sibling.rs",
            "src/example_mod/not_in_mod.rs",
            "src/example_mod/example_private_submod/subsubmod/subsubsubmod/not_in_mod_deep.rs",
        ],
        imports: Imports::Listed(&[&[(
            "crate use crate::top_pub_mod::top_pub_func as reexported_func",
            &["crate::top_pub_mod fn top_pub_func"],
        )]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_conflation",
        unused: &["src/cfg_file_not_a.rs"],
        imports: Imports::Listed(&[&[(
            "crate::inner_mod use super::TopLevelTrait",
            &["crate trait TopLevelTrait"],
        )]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_edge_cases",
        imports: Imports::Listed(&[&[
            (
                "crate::internal use utils::Helper as UtilityHelper",
                &["crate::internal::utils struct Helper"],
            ),
            (
                "crate::internal use restricted::RestrictedItem",
                &["crate::internal::restricted struct RestrictedItem"],
            ),
            (
                "crate use crate::internal::utils::Helper",
                &["crate::internal::utils struct Helper"],
            ),
            (
                "crate use crate::internal::UtilityHelper",
                &["crate::internal use utils::Helper as UtilityHelper"],
            ),
            (
                "crate use crate::scope1::*",
                &["crate::scope1 struct Item", "crate::scope1 fn process"],
            ),
            (
                "crate use crate::scope2::Item as ItemScope2",
                &["crate::scope2 struct Item"],
            ),
            (
                "crate use self::internal::RestrictedItem",
                &["crate::internal use restricted::RestrictedItem"],
            ),
            // The `Item` of `scope1::*` does not count beside that of the module itself.
            ("crate use self::Item as RootItem", &["crate struct Item"]),
        ]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_impls",
        imports: Imports::Listed(&[&[
            (
                "crate::impl_in_file_module use super::TestImplStruct",
                &["crate struct TestImplStruct"],
            ),
            (
                "crate::nested_impl_block use crate::TestImplStruct",
                &["crate struct TestImplStruct"],
            ),
        ]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_multi_target_cu",
        imports: Imports::Listed(&[&[
            (
                "src/main.rs: crate use fixture_multi_target_cu::BinOrLib",
                &["src/lib.rs: crate struct BinOrLib"],
            ),
            (
                "src/main.rs: crate use fixture_multi_target_cu::lib_only",
                &["src/lib.rs: crate fn lib_only"],
            ),
            (
                "src/main.rs: crate::private use crate::BinOrLib",
                &["src/main.rs: crate use fixture_multi_target_cu::BinOrLib"],
            ),
        ]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_nodes",
        unused: &["src/new_test_module.rs"],
        imports: Imports::Listed(&[NODES, NODES_WITH_FEATURE]),
        faults: EXPORTED_MACRO,
        ..UNCHANGED
    },
    // The same files without the feature.
    Package {
        name: "fixture_nodes_copy",
        unused: &["src/new_test_module.rs"],
        imports: Imports::Listed(&[NODES]),
        faults: EXPORTED_MACRO,
        ..UNCHANGED
    },
    Package {
        name: "fixture_path_resolution",
        moved: &[("src/renamed_path/actual_file.rs", "crate::logical_path_mod")],
        fileless: &[(
            "crate::common_import_mod",
            "its `#[path]` leaves the package",
        )],
        imports: Imports::Listed(&[&[
            (
                "crate::inline_mod use super::local_mod::nested::deep_func as deep_reexport_inline",
                &["crate::local_mod::nested fn deep_func"],
            ),
            (
                "crate::local_mod::nested use super::local_func as parent_local_func_reexport",
                &["crate::local_mod fn local_func"],
            ),
            (
                "crate use crate::local_mod::nested as PrivateNestedAlias",
                &["crate::local_mod mod nested"],
            ),
            (
                "crate use local_mod::local_func",
                &["crate::local_mod fn local_func"],
            ),
            (
                "crate use local_mod::nested::deep_func",
                &["crate::local_mod::nested fn deep_func"],
            ),
            (
                "crate use local_mod::nested::deep_func as renamed_deep_func",
                &["crate::local_mod::nested fn deep_func"],
            ),
            (
                "crate use local_mod::nested as reexported_nested_mod",
                &["crate::local_mod mod nested"],
            ),
            (
                "crate use logical_path_mod::item_in_actual_file",
                &["crate::logical_path_mod fn item_in_actual_file"],
            ),
            (
                "crate use self::generics::GenStruct as PublicGenStruct",
                &["crate::generics struct GenStruct"],
            ),
            (
                "crate use self::generics::GenTrait as PublicGenTrait",
                &["crate::generics trait GenTrait"],
            ),
            (
                "crate::generics use super::NodeId",
                &["crate use ploke_core::NodeId"],
            ),
            // A module inside sees everything of the root, also its private imports.
            (
                "crate::tests use super::*",
                &[
                    "crate use log::debug",
                    "crate use log::info",
                    "crate use ploke_core::IdTrait",
                    "crate use ploke_core::ItemKind",
                    "crate use ploke_core::NodeId",
                    "crate use ploke_core::TypeId",
                    "crate use regex::Regex",
                    "crate use serde::Serialize",
                    "crate use std::fmt::Debug",
                    "crate use thiserror::Error",
                    "crate mod local_mod",
                    "crate mod inline_mod",
                    "crate mod private_inline_mod",
                    "crate mod logical_path_mod",
                    "crate mod crate_mod",
                    "crate mod restricted_vis_mod",
                    "crate mod common_import_mod",
                    "crate use crate::local_mod::nested as PrivateNestedAlias",
                    "crate use regex::Regex as PrivateRegexAlias",
                    "crate use local_mod::local_func",
                    "crate use local_mod::nested::deep_func",
                    "crate use log::debug as log_debug_reexport",
                    "crate use local_mod::nested::deep_func as renamed_deep_func",
                    "crate use local_mod::nested as reexported_nested_mod",
                    "crate use logical_path_mod::item_in_actual_file",
                    "crate use self::generics::GenStruct as PublicGenStruct",
                    "crate use self::generics::GenTrait as PublicGenTrait",
                    "crate struct RootStruct",
                    "crate enum RootError",
                    "crate fn root_func",
                    "crate mod generics",
                    "crate macro simple_macro",
                    "crate fn func_without_feature_b",
                    "crate mod tests",
                ],
            ),
        ]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_rare_items",
        moved: &[
            ("src/placed/elsewhere.rs", "crate::mounted"),
            ("src/placed/beside.rs", "crate::mounted::beside"),
            ("src/placed/around/deep.rs", "crate::mounted::around::deep"),
        ],
        unused: &["src/stray.rs"],
        imports: Imports::Listed(&[&[("crate::imports extern crate self as own", &["crate"])]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_spp_edge_cases",
        moved: MOVED_SPP,
        again: &[("crate::logical_mod_2", "src/shared_target.rs")],
        unused: &["src/inline_path_target.rs"],
        imports: Imports::CheckedIn("backlink_imports_spp_cfg.rs"),
        ..UNCHANGED
    },
    Package {
        name: "fixture_spp_edge_cases_no_cfg",
        moved: MOVED_SPP,
        again: &[("crate::logical_mod_2", "src/shared_target.rs")],
        unused: &["src/inline_path_target.rs"],
        imports: Imports::CheckedIn("backlink_imports_spp.rs"),
        ..UNCHANGED
    },
    Package {
        name: "fixture_types",
        imports: Imports::Listed(&[&[
            (
                "crate::func::return_types use crate::MathOperation",
                &["crate type MathOperation"],
            ),
            (
                "crate::func::return_types use crate::Point",
                &["crate type Point"],
            ),
            (
                "crate::func::return_types::restricted_duplicate use crate::MathOperation",
                &["crate type MathOperation"],
            ),
            (
                "crate::func::return_types::restricted_duplicate use crate::Point",
                &["crate type Point"],
            ),
        ]]),
        ..UNCHANGED
    },
    Package {
        name: "fixture_unusual_lib",
        // `weird_lib` is a default feature.
        moved: &[("src/mod.rs", "crate::common_file")],
        imports: Imports::Listed(&[&[
            (
                "lib.rs: crate use common_file::*",
                &[
                    "lib.rs: crate::common_file fn function_in_uncommon_file",
                    "lib.rs: crate::common_file struct WeirdLibStruct",
                ],
            ),
            (
                "lib.rs: crate::tests use super::*",
                &[
                    "lib.rs: crate fn add",
                    "lib.rs: crate fn in_lib",
                    "lib.rs: crate mod tests",
                    "lib.rs: crate mod common_file",
                    "lib.rs: crate use common_file::*",
                ],
            ),
            (
                "src/main.rs: crate use fixture_unusual_lib::function_in_uncommon_file",
                &["lib.rs: crate::common_file fn function_in_uncommon_file"],
            ),
        ]]),
        ..UNCHANGED
    },
    Package {
        name: "simple_crate",
        imports: Imports::Listed(&[&[(
            "crate::tests use super::*",
            &["crate fn add", "crate mod tests"],
        )]]),
        ..UNCHANGED
    },
];

const MOVED_SPP: &[(&str, &str)] = &[
    ("src/shared_target.rs", "crate::logical_mod_1"),
    (
        "src/glob_target/sub_path.rs",
        "crate::glob_target::glob_sub_path",
    ),
    ("src/nested_path_target_1.rs", "crate::nested_path_1"),
    (
        "src/nested_path_target_2.rs",
        "crate::nested_path_1::nested_target_2",
    ),
];

const NODES: Links = &[
    (
        "crate::macros use crate::documented_macro",
        &["crate::macros macro documented_macro"],
    ),
    (
        "crate::impls::inner use super::SimpleStruct",
        &["crate::impls struct SimpleStruct"],
    ),
    (
        "crate::impls::inner use super::SimpleTrait",
        &["crate::impls trait SimpleTrait"],
    ),
    (
        "crate::imports use crate::structs::TupleStruct",
        &["crate::structs struct TupleStruct"],
    ),
    (
        "crate::imports use crate::structs::UnitStruct",
        &["crate::structs struct UnitStruct"],
    ),
    (
        "crate::imports use crate::structs::SampleStruct as MySimpleStruct",
        &["crate::structs struct SampleStruct"],
    ),
    (
        "crate::imports use crate::const_static::TOP_LEVEL_BOOL",
        &["crate::const_static const TOP_LEVEL_BOOL"],
    ),
    (
        "crate::imports use crate::const_static::TOP_LEVEL_COUNTER",
        &["crate::const_static static TOP_LEVEL_COUNTER"],
    ),
    (
        "crate::imports use crate::unions::IntOrFloat",
        &["crate::unions union IntOrFloat"],
    ),
    (
        "crate::imports use crate::macros::documented_macro",
        &["crate::macros use crate::documented_macro"],
    ),
    (
        "crate::imports use crate::enums::EnumWithData",
        &["crate::enums enum EnumWithData"],
    ),
    (
        "crate::imports use crate::enums::SampleEnum1",
        &["crate::enums enum SampleEnum1"],
    ),
    (
        "crate::imports use crate::traits::GenericTrait as MyGenTrait",
        &["crate::traits trait GenericTrait"],
    ),
    (
        "crate::imports use crate::traits::SimpleTrait",
        &["crate::traits trait SimpleTrait"],
    ),
    (
        "crate::imports use crate::traits as TraitsMod",
        &["crate mod traits"],
    ),
    (
        "crate::imports use crate::structs::SampleStruct as CrateVisibleStruct",
        &["crate::structs struct SampleStruct"],
    ),
    // Not `InternalTrait` and `mod inner`, which are private.
    (
        "crate::imports use crate::traits::*",
        &[
            "crate::traits trait SimpleTrait",
            "crate::traits trait CrateTrait",
            "crate::traits trait DocumentedTrait",
            "crate::traits trait GenericTrait",
            "crate::traits trait LifetimeTrait",
            "crate::traits trait ComplexGenericTrait",
            "crate::traits trait AssocTypeTrait",
            "crate::traits trait AssocTypeWithBounds",
            "crate::traits trait AssocConstTrait",
            "crate::traits trait SuperTrait",
            "crate::traits trait MultiSuperTrait",
            "crate::traits trait GenericSuperTrait",
            "crate::traits trait AttributedTrait",
            "crate::traits trait UnsafeTrait",
            "crate::traits trait SelfUsageTrait",
            "crate::traits trait SelfInAssocBound",
        ],
    ),
    (
        "crate::imports::trait_chain use super::trait_chain_stage::StageOneTraitAlias as ChainPublicTraitAlias",
        &["crate::imports::trait_chain_stage use crate::traits::SimpleTrait as StageOneTraitAlias"],
    ),
    (
        "crate::imports::trait_chain_stage use crate::traits::SimpleTrait as StageOneTraitAlias",
        &["crate::traits trait SimpleTrait"],
    ),
    (
        "crate::imports use self::sub_imports::SubItem",
        &["crate::imports::sub_imports struct SubItem"],
    ),
    (
        "crate::imports use super::structs::AttributedStruct",
        &["crate::structs struct AttributedStruct"],
    ),
    (
        "crate::imports use crate::type_alias::SimpleId",
        &["crate::type_alias type SimpleId"],
    ),
    (
        "crate::imports::sub_imports use super::fmt",
        &["crate::imports use std::fmt"],
    ),
    (
        "crate::imports::sub_imports use crate::enums::DocumentedEnum",
        &["crate::enums enum DocumentedEnum"],
    ),
    (
        "crate::imports::sub_imports use self::nested_sub::NestedItem",
        &["crate::imports::sub_imports::nested_sub struct NestedItem"],
    ),
    (
        "crate::imports::sub_imports use super::super::structs::TupleStruct",
        &["crate::structs struct TupleStruct"],
    ),
    (
        "crate::imports::sub_imports::restricted_scope use crate::traits::SimpleTrait as RestrictedTraitAlias",
        &["crate::traits trait SimpleTrait"],
    ),
];

const NODES_WITH_FEATURE: Links = &[
    (
        "crate::imports use crate::structs::CfgOnlyStruct as CfgStructAlias",
        &["crate::structs struct CfgOnlyStruct"],
    ),
    (
        "crate::imports use crate::traits::SimpleTrait as CfgTraitAlias",
        &["crate::traits trait SimpleTrait"],
    ),
];
