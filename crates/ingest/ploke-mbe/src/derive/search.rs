//! The types in a field that begin with a type parameter, such as `T::Item`.

use quote::ToTokens;
use syn::ext::IdentExt;
use syn::visit::{Visit, visit_trait_bound, visit_type};

use super::read::error_at;
use super::{DeriveError, Projection};
use crate::error::DeriveFault;

/// Follows `find_type_parameters` of rustc, so it finds `T::Item` and not `<T as Trait>::Item`, whose path begins with
/// the trait.
pub(super) struct Search<'p> {
    params: &'p [String],
    lifetimes: Vec<String>,
    pub(super) found: Vec<Projection>,
    /// The first thing that prevents the search.
    pub(super) fault: Option<DeriveError>,
}

impl<'p> Search<'p> {
    pub(super) fn new(params: &'p [String]) -> Self {
        Self {
            params,
            lifetimes: Vec::new(),
            found: Vec::new(),
            fault: None,
        }
    }

    /// Runs `work` with these lifetimes added to those around it.
    fn within(&mut self, bound: Option<&syn::BoundLifetimes>, work: impl FnOnce(&mut Self)) {
        let outside = self.lifetimes.len();
        let params = bound.iter().flat_map(|bound| &bound.lifetimes);
        let params = params.map(|param| param.to_token_stream().to_string());
        self.lifetimes.extend(params);
        work(self);
        self.lifetimes.truncate(outside);
    }
}

impl<'ast> Visit<'ast> for Search<'_> {
    fn visit_type(&mut self, ty: &'ast syn::Type) {
        let bound = match ty {
            syn::Type::BareFn(function) => function.lifetimes.as_ref(),
            _ => None,
        };
        self.within(bound, |search| {
            if let syn::Type::Path(syn::TypePath { path, .. }) = ty
                && path.leading_colon.is_none()
                && let Some(first) = path.segments.first()
                && search.params.contains(&first.ident.unraw().to_string())
                // A bound for the parameter itself is made anyway.
                && path.segments.len() > 1
            {
                search.found.push(Projection {
                    lifetimes: search.lifetimes.clone(),
                    ty: ty.to_token_stream().to_string(),
                });
            }
            visit_type(search, ty);
        });
    }

    fn visit_trait_bound(&mut self, bound: &'ast syn::TraitBound) {
        self.within(bound.lifetimes.as_ref(), |search| {
            visit_trait_bound(search, bound);
        });
    }

    fn visit_macro(&mut self, call: &'ast syn::Macro) {
        let fault = || error_at(&call.path, DeriveFault::MacroInField);
        self.fault.get_or_insert_with(fault);
    }

    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        let path = attribute.path();
        if path.is_ident("cfg") || path.is_ident("cfg_attr") {
            let fault = || error_at(attribute, DeriveFault::ConditionInField);
            self.fault.get_or_insert_with(fault);
        }
    }
}
