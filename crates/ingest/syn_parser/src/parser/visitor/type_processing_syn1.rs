use super::state::VisitorState;
use super::type_processing::Bounds;
use crate::parser::type_slots::{OrdinaryTypeUseId, TraitTypeUseId};
use crate::parser::utils::{convert_path_syn1_to_syn2, convert_type_syn1_to_syn2};
use quote::ToTokens;
use syn::parse::Parser as _;
use syn::punctuated::Punctuated;

/// Gets or creates a TypeId for a given syn1::Type.
///
/// This function converts the syn1::Type to syn::Type and delegates to the
/// shared type processing logic in type_processing.rs.
///
/// # Arguments
/// * `state` - Mutable visitor state containing the type cache and code graph.
/// * `ty` - The syn1::Type to get an ID for.
///
/// # Returns
/// The `TypeId` (Synthetic variant in Phase 2) for the given type.
pub(crate) fn get_or_create_type(state: &mut VisitorState, ty: &syn1::Type) -> OrdinaryTypeUseId {
    // Convert syn1::Type to syn::Type, then delegate to shared processing
    let syn2_ty = convert_type_syn1_to_syn2(ty);
    super::type_processing::get_or_create_type(state, &syn2_ty)
}

pub(crate) fn split_bounds(
    state: &mut VisitorState,
    bounds: &syn1::punctuated::Punctuated<syn1::TypeParamBound, syn1::Token![+]>,
) -> Bounds {
    super::type_processing::split_bounds(state, &convert_bounds(bounds))
}

pub(crate) fn lifetimes_in(
    bounds: &syn1::punctuated::Punctuated<syn1::TypeParamBound, syn1::Token![+]>,
) -> Vec<String> {
    super::type_processing::lifetimes_in(&convert_bounds(bounds))
}

fn convert_bounds(
    bounds: &syn1::punctuated::Punctuated<syn1::TypeParamBound, syn1::Token![+]>,
) -> Punctuated<syn::TypeParamBound, syn::Token![+]> {
    Punctuated::parse_terminated
        .parse2(bounds.to_token_stream())
        .expect("`supported_syntax` checks that bounds convert")
}

/// The trait of an `impl`.
pub(crate) fn get_or_create_trait_ref(
    state: &mut VisitorState,
    path: &syn1::Path,
) -> TraitTypeUseId {
    super::type_processing::get_or_create_trait_ref(state, &convert_path_syn1_to_syn2(path))
}
