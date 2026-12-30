//! The attributes in the source of the standard library.
//!
//! The list is closed. One that is not in it is an error, since it could change what an item is.

use ploke_mbe::DerivePath;

/// What an attribute does to an answer about types, traits, methods and what a function runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    Nothing,
    /// The answer can differ with it, so the item has to keep it.
    Matters,
}

/// Those that say something about an item to people, lints, the optimizer or the check of `std` itself.
const NOTHING: &[&str] = &[
    "alloc_error_handler",
    "allow",
    "allow_internal_unsafe",
    "allow_internal_unstable",
    "bench",
    "cfg",
    "cfg_attr",
    "cfi_encoding",
    "cold",
    "coverage",
    // The next two are of packages from crates.io, and Cargo says the same of them.
    "crate_name",
    "crate_type",
    "default_lib_allocator",
    // On the variant that `#[derive(Default)]` takes, which reads it.
    "default",
    "define_opaque",
    "deny",
    "deprecated",
    "derive",
    "doc",
    "expect",
    "feature",
    "forbid",
    "ignore",
    "inline",
    "macro_export",
    "macro_use",
    "may_dangle",
    "must_not_suspend",
    "must_use",
    "naked",
    "needs_allocator",
    "needs_panic_runtime",
    "no_core",
    "no_std",
    "non_exhaustive",
    "optimize",
    "path",
    "prelude_import",
    "register_tool",
    "repr",
    "rustc_allow_const_fn_unstable",
    "rustc_allowed_through_unstable_modules",
    "rustc_as_ptr",
    "rustc_assert_variance",
    "rustc_comptime",
    "rustc_confusables",
    "rustc_const_stable",
    "rustc_const_stable_indirect",
    "rustc_const_unstable",
    "rustc_conversion_suggestion",
    "rustc_default_body_unstable",
    "rustc_deprecated_safe_2024",
    "rustc_diagnostic_item",
    "rustc_diagnostic_opaque",
    "rustc_do_not_const_check",
    "rustc_doc_primitive",
    "rustc_force_inline",
    "rustc_inherit_overflow_checks",
    "rustc_insignificant_dtor",
    "rustc_intrinsic_const_stable_indirect",
    "rustc_legacy_const_generics",
    "rustc_lint_query_instability",
    "rustc_macro_transparency",
    "rustc_never_returns_null_ptr",
    "rustc_no_implicit_autorefs",
    "rustc_no_mir_inline",
    "rustc_no_writable",
    "rustc_non_const_trait_method",
    "rustc_nonnull_optimization_guaranteed",
    "rustc_nounwind",
    "rustc_objc_class",
    "rustc_objc_selector",
    "rustc_on_unimplemented",
    "rustc_panics_when_zero",
    "rustc_pass_indirectly_in_non_rustic_abis",
    "rustc_preserve_ub_checks",
    "rustc_promotable",
    "rustc_pub_transparent",
    "rustc_scalable_vector",
    "rustc_should_not_be_called_on_const_items",
    "rustc_simd_monomorphize_lane_limit",
    "rustc_trivial_field_reads",
    "rustdoc_skip_body",
    "should_panic",
    "simd_test",
    "stable",
    "target_feature",
    "test",
    "track_caller",
    "unstable_feature_bound",
    "unstable_removed",
    "used",
    "warn",
];

const MATTERS: &[&str] = &[
    // Which item the language itself means: `Sized`, `Fn`, `Drop`.
    "lang",
    // A stable method is found before an unstable one.
    "unstable",
    // Who can implement a trait, and for what.
    "fundamental",
    "marker",
    "rustc_allow_incoherent_impl",
    "rustc_coherence_is_core",
    "rustc_coinductive",
    "rustc_deny_explicit_impl",
    "rustc_dyn_incompatible_trait",
    "rustc_has_incoherent_inherent_impls",
    "rustc_must_implement_one_of",
    "rustc_paren_sugar",
    "rustc_skip_during_method_dispatch",
    "rustc_specialization_trait",
    "rustc_splat",
    "rustc_unsafe_specialization_marker",
    // The compiler has the body, or it is a symbol that others can define.
    "link",
    "link_name",
    "linkage",
    "no_mangle",
    "panic_handler",
    "rustc_allocator",
    "rustc_allocator_zeroed",
    "rustc_allocator_zeroed_variant",
    "rustc_builtin_macro",
    "rustc_canonical_symbol",
    "rustc_deallocator",
    "rustc_intrinsic",
    "rustc_reallocator",
    "rustc_std_internal_symbol",
    "thread_local",
    // `#[unsafe(no_mangle)]`
    "unsafe",
];

/// Tools and lints. None of their attributes changes an item.
const TOOLS: &[&str] = &["clippy", "diagnostic", "lint", "miri", "rustfmt"];

/// `None` if it is not known.
pub(crate) fn effect_of(path: &[String]) -> Option<Effect> {
    match path {
        [name] if NOTHING.contains(&name.as_str()) => Some(Effect::Nothing),
        [name] if MATTERS.contains(&name.as_str()) => Some(Effect::Matters),
        [tool, _] if TOOLS.contains(&tool.as_str()) => Some(Effect::Nothing),
        // `core::prelude::v1::derive`
        [.., name] if name == "derive" && DerivePath::is_list(path) => Some(Effect::Nothing),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_is_in_one_list() {
        let effect = |path: &[&str]| {
            let path: Vec<_> = path.iter().map(|name| name.to_string()).collect();
            effect_of(&path)
        };
        assert!(NOTHING.iter().all(|name| !MATTERS.contains(name)));
        assert_eq!(effect(&["inline"]), Some(Effect::Nothing));
        assert_eq!(effect(&["lang"]), Some(Effect::Matters));
        assert_eq!(effect(&["lint", "as_ptr"]), Some(Effect::Nothing));
        let derive = ["core", "prelude", "v1", "derive"];
        assert_eq!(effect(&derive), Some(Effect::Nothing));
        assert_eq!(effect(&["other", "derive"]), None);
        for unknown in [&["rustc_new"][..], &["frozen"], &["tokio", "main"], &[]] {
            assert_eq!(effect(unknown), None, "{unknown:?}");
        }
    }
}
