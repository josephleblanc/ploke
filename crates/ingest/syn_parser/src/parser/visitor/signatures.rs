//! What a function or method says before its block, for the visitors of both `syn` versions.
//!
//! Each part is taken apart without `..`, so that a new field of `syn` does not compile until it is stored here.

use super::attribute_processing::{fn_arg_attributes, should_include_item};
use super::state::VisitorState;
use super::type_processing::get_or_create_type;
use crate::parser::nodes::{Abi, FnHeader, ParamData, Variadic};
use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, WherePredicate};

/// rustc: `FnSig`.
pub(super) struct Signature {
    pub header: FnHeader,
    pub parameters: Vec<ParamData>,
    pub variadic: Option<Variadic>,
    pub return_type: Option<OrdinaryTypeUseId>,
    pub generic_params: Vec<GenericParamNode>,
    pub where_predicates: Vec<WherePredicate>,
}

/// The `extern` block around a function.
#[derive(Clone, Copy)]
pub(super) struct ExternBlock<'a> {
    /// The conditions on the block.
    pub cfgs: &'a [String],
    pub abi: &'a Abi,
    /// Whether the function is marked `safe`.
    pub is_safe: bool,
}

impl ExternBlock<'_> {
    /// Puts what the block says about a function into its header.
    pub(super) fn complete(&self, header: &mut FnHeader) {
        header.is_unsafe = !self.is_safe;
        header.abi = self.abi.clone();
    }
}

impl From<Option<&syn::Abi>> for Abi {
    fn from(written: Option<&syn::Abi>) -> Self {
        match written {
            None => Self::Rust,
            Some(syn::Abi { name: None, .. }) => Self::ExternDefault,
            Some(syn::Abi { name: Some(n), .. }) => Self::Named(n.value()),
        }
    }
}

impl VisitorState {
    /// Call this while the function is the current scope.
    pub(super) fn signature(&mut self, signature: &syn::Signature) -> Signature {
        let syn::Signature {
            constness,
            asyncness,
            unsafety,
            abi,
            fn_token: _,
            // The visitor has made the ID with it.
            ident: _,
            generics,
            paren_token: _,
            inputs,
            variadic,
            output,
        } = signature;
        let mut parameters = Vec::new();
        for argument in inputs {
            if should_include_item(fn_arg_attributes(argument), &self.active_cfg) {
                parameters.extend(self.process_fn_arg(argument));
            }
        }
        let return_type = match output {
            syn::ReturnType::Default => None,
            syn::ReturnType::Type(_, ty) => Some(get_or_create_type(self, ty)),
        };
        let variadic = variadic.as_ref().and_then(|variadic| {
            let syn::Variadic {
                attrs,
                pat,
                dots: _,
                comma: _,
            } = variadic;
            let name = pat.as_ref().and_then(|(pattern, _)| match &**pattern {
                syn::Pat::Ident(pattern) => Some(pattern.ident.to_string()),
                syn::Pat::Wild(_) => Some("_".to_string()),
                _ => None,
            });
            should_include_item(attrs, &self.active_cfg).then_some(Variadic { name })
        });
        Signature {
            header: FnHeader {
                is_const: constness.is_some(),
                is_async: asyncness.is_some(),
                is_unsafe: unsafety.is_some(),
                abi: abi.as_ref().into(),
            },
            parameters,
            variadic,
            return_type,
            generic_params: self.process_generics(generics),
            where_predicates: self.process_where_predicates(generics),
        }
    }
}
