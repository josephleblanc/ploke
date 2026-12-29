//! Exhaustive [`MethodNode`] paranoid tests for `tests/fixture_crates/fixture_nodes` (modules
//! wired from `fixture_nodes/src/lib.rs` only). Impl blocks are keyed by [`ImplNode::span`];
//! updating source lines above an `impl` can change spans and require test updates.
//!
//! **Inventory:** 16 methods from `impl` blocks, 4 trait-definition methods in `impls.rs`, and
//! 21 trait items in `traits.rs` (**41** total). Inner `impl` blocks inside `imports.rs` are not
//! represented as top-level graph items in the current visitor (0 methods); see
//! `fixture_assoc_method_node_total_matches_graph`.

#![cfg(test)]

use ploke_test_tables::tables::METHODS;
use ploke_test_tables::{paranoid_test_fields_and_values, parsed_fixture};
use syn_parser::parser::graph::GraphAccess;

#[test]
fn fixture_assoc_method_node_total_matches_graph() {
    let mut total = 0usize;
    for g in parsed_fixture("fixture_nodes") {
        let p = g.file_path.display().to_string();
        if !p.ends_with("src/impls.rs") && !p.ends_with("src/traits.rs") {
            continue;
        }
        total += g
            .graph
            .impls()
            .iter()
            .map(|i| i.methods.len())
            .sum::<usize>();
        total += g
            .graph
            .traits()
            .iter()
            .map(|t| t.methods.len())
            .sum::<usize>();
    }
    assert_eq!(
        total, 41,
        "Update the table METHODS and this assert when fixture_nodes method inventory changes"
    );
}

paranoid_test_fields_and_values!(
    assoc_impls_inherent_simple_struct_new,
    "crate::impls::inherent_SimpleStruct::new",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inherent_simple_struct_private_method,
    "crate::impls::inherent_SimpleStruct::private_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inherent_simple_struct_public_method,
    "crate::impls::inherent_SimpleStruct::public_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inherent_private_struct_get_secret_len,
    "crate::impls::inherent_PrivateStruct::get_secret_len",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inherent_generic_struct_get_value_ref,
    "crate::impls::inherent_GenericStruct_T::get_value_ref",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inherent_generic_struct_print_value,
    "crate::impls::inherent_GenericStruct_T_Debug::print_value",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inherent_generic_struct_str_get_str_len,
    "crate::impls::inherent_GenericStruct_str::get_str_len",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_impl_simple_trait_simple_struct_trait_method,
    "crate::impls::impl_SimpleTrait_for_SimpleStruct::trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_impl_private_trait_simple_struct,
    "crate::impls::impl_PrivateTrait_for_SimpleStruct::private_trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_impl_simple_trait_generic_struct,
    "crate::impls::impl_SimpleTrait_for_GenericStruct::trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_impl_generic_trait_generic_struct,
    "crate::impls::impl_GenericTrait_for_GenericStruct::generic_trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_impl_simple_trait_i32,
    "crate::impls::impl_SimpleTrait_for_i32::trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_impl_assoc_trait_simple_struct,
    "crate::impls::impl_AssocTrait_for_SimpleStruct::create_output",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_impl_simple_trait_ref_simple_struct,
    "crate::impls::impl_SimpleTrait_for_ref_SimpleStruct::trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inner_inherent_method_in_module,
    "crate::impls::inner::inherent_SimpleStruct::method_in_module",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_inner_trait_impl_simple_trait_inner_struct,
    "crate::impls::inner::impl_SimpleTrait_for_InnerStruct::trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_def_simple_trait_trait_method,
    "crate::impls::trait_SimpleTrait::trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_def_private_trait,
    "crate::impls::trait_PrivateTrait::private_trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_def_generic_trait,
    "crate::impls::trait_GenericTrait::generic_trait_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_impls_trait_def_assoc_trait,
    "crate::impls::trait_AssocTrait::create_output",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_simple_trait_required_method,
    "crate::traits::SimpleTrait::required_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_internal_trait_default_method,
    "crate::traits::InternalTrait::default_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_crate_trait,
    "crate::traits::CrateTrait::crate_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_documented_trait,
    "crate::traits::DocumentedTrait::documented_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_generic_trait_process,
    "crate::traits::GenericTrait::process",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_lifetime_trait,
    "crate::traits::LifetimeTrait::get_ref",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_complex_generic_trait,
    "crate::traits::ComplexGenericTrait::complex_process",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_assoc_type_trait,
    "crate::traits::AssocTypeTrait::generate",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_assoc_type_with_bounds,
    "crate::traits::AssocTypeWithBounds::generate_bounded",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_assoc_const_trait,
    "crate::traits::AssocConstTrait::get_id",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_super_trait,
    "crate::traits::SuperTrait::super_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_multi_super_trait,
    "crate::traits::MultiSuperTrait::multi_super_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_generic_super_trait,
    "crate::traits::GenericSuperTrait::generic_super_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_attributed_trait,
    "crate::traits::AttributedTrait::calculate",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_unsafe_trait,
    "crate::traits::UnsafeTrait::unsafe_method",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_self_usage_returns_self,
    "crate::traits::SelfUsageTrait::returns_self",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_self_usage_takes_self,
    "crate::traits::SelfUsageTrait::takes_self",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_root_self_in_assoc_bound,
    "crate::traits::SelfInAssocBound::get_related",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_inner_secret,
    "crate::traits::inner::InnerSecretTrait::secret_op",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_inner_public,
    "crate::traits::inner::InnerPublicTrait::public_inner_op",
    METHODS
);

paranoid_test_fields_and_values!(
    assoc_traits_inner_super_graph,
    "crate::traits::inner::SuperGraphNodeTrait::super_visible_op",
    METHODS
);
