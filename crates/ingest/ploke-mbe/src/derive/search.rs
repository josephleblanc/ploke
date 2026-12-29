//! The types in a field that begin with a type parameter, such as `T::Item`.

use std::ops::Range;

use syn::ext::IdentExt;
use syn::visit::{Visit, visit_trait_bound, visit_type};

use crate::bridge::token_range;
use crate::error::DeriveFault;

/// A type and the lifetimes of the `for<..>` around it, as token numbers.
pub(super) struct Found {
    pub lifetimes: Vec<Option<Range<usize>>>,
    pub ty: Option<Range<usize>>,
}

/// Follows `find_type_parameters` of rustc, so it finds `T::Item` and not `<T as Trait>::Item`, whose path begins with
/// the trait.
pub(super) struct Search<'p> {
    params: &'p [String],
    lifetimes: Vec<Option<Range<usize>>>,
    pub found: Vec<Found>,
    /// The first thing that prevents the search.
    pub fault: Option<(Option<Range<usize>>, DeriveFault)>,
}

impl<'p> Search<'p> {
    pub fn new(params: &'p [String]) -> Self {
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
        self.lifetimes.extend(params.map(token_range));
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
                search.found.push(Found {
                    lifetimes: search.lifetimes.clone(),
                    ty: token_range(ty),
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
        let fault = || (token_range(&call.path), DeriveFault::MacroInField);
        self.fault.get_or_insert_with(fault);
    }

    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        let path = attribute.path();
        if path.is_ident("cfg") || path.is_ident("cfg_attr") {
            let fault = || (token_range(attribute), DeriveFault::ConditionInField);
            self.fault.get_or_insert_with(fault);
        }
    }
}
