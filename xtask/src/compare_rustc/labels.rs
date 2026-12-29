//! How an impl is named: `<Trait for Type>` or `<Type>`, by the last names only, since rustc may
//! print a path in another way than the source has it. Impls with equal labels are counted together.
//!
//! The same label is made from rustc's expanded source and from the types in ploke's graph. So it
//! holds nothing that the graph lacks: no lifetimes and no `?Sized` in `dyn Trait + 'a`.

use std::collections::HashMap;

use itertools::Itertools;
use quote::ToTokens;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{AnyTypeId, ImplNode};
use syn_parser::parser::type_nodes::{TypeNode, TypePath};

use super::failed;
use crate::error::XtaskError;

/// The label of an impl in rustc's expanded source.
pub fn of_source(item: &syn::ItemImpl) -> String {
    let implemented = item.trait_.as_ref();
    let implemented = implemented.map(|(not, path, _)| (not.is_some(), last(path)));
    label(implemented, of_type(&item.self_ty))
}

fn label(implemented: Option<(bool, String)>, on: String) -> String {
    match implemented {
        Some((negative, name)) => format!("<{}{name} for {on}>", if negative { "!" } else { "" }),
        None => format!("<{on}>"),
    }
}

fn last(path: &syn::Path) -> String {
    let segment = path.segments.last();
    segment.map(|s| s.ident.to_string()).unwrap_or_default()
}

fn of_type(ty: &syn::Type) -> String {
    let traits = |bounds: &syn::punctuated::Punctuated<syn::TypeParamBound, _>| {
        let paths = bounds.iter().filter_map(|bound| match bound {
            syn::TypeParamBound::Trait(bound) => Some(last(&bound.path)),
            _ => None,
        });
        paths.collect_vec().join(" + ")
    };
    match ty {
        syn::Type::Path(path) => last(&path.path),
        syn::Type::Reference(inner) => format!("&{}", of_type(&inner.elem)),
        syn::Type::Ptr(inner) => format!("*{}", of_type(&inner.elem)),
        syn::Type::Slice(inner) => format!("[{}]", of_type(&inner.elem)),
        syn::Type::Array(inner) => format!("[{}; _]", of_type(&inner.elem)),
        syn::Type::Paren(inner) => of_type(&inner.elem),
        syn::Type::Group(inner) => of_type(&inner.elem),
        syn::Type::Tuple(inner) => format!("({})", inner.elems.iter().map(of_type).join(", ")),
        syn::Type::TraitObject(object) => format!("dyn {}", traits(&object.bounds)),
        syn::Type::ImplTrait(some) => format!("impl {}", traits(&some.bounds)),
        syn::Type::BareFn(function) => {
            let inputs = function.inputs.iter().map(|input| of_type(&input.ty));
            let output = match &function.output {
                syn::ReturnType::Type(_, ty) => format!(" -> {}", of_type(ty)),
                syn::ReturnType::Default => String::new(),
            };
            format!("fn({}){output}", inputs.collect_vec().join(", "))
        }
        other => other.to_token_stream().to_string(),
    }
}

/// The types of a graph by ID.
pub struct Types<'a>(HashMap<AnyTypeId, &'a TypeNode>);

impl<'a> Types<'a> {
    pub fn of(graph: &'a impl GraphAccess) -> Self {
        Self(graph.type_graph().iter().map(|n| (n.id(), n)).collect())
    }

    /// The label of an impl in ploke's graph. The graph does not say whether an impl is negative.
    pub fn impl_label(&self, node: &ImplNode, negative: bool) -> Result<String, XtaskError> {
        let implemented = node.trait_type.map(|id| self.label(id.into()));
        let implemented = implemented.transpose()?.map(|name| (negative, name));
        Ok(label(implemented, self.label(node.self_type.into())?))
    }

    fn label(&self, id: AnyTypeId) -> Result<String, XtaskError> {
        let node = self.0.get(&id);
        let node = node.ok_or_else(|| failed(format!("{id:?}"), "a type that has no node"))?;
        let one = |id: AnyTypeId| self.label(id);
        let traits = |bounds: Vec<AnyTypeId>| -> Result<String, XtaskError> {
            let names: Vec<_> = bounds.into_iter().map(one).collect::<Result<_, _>>()?;
            Ok(names.join(" + "))
        };
        let name = |path: &TypePath| {
            let last = path.segments.last();
            last.map(|segment| segment.name.clone()).unwrap_or_default()
        };
        Ok(match node {
            TypeNode::Named(node) => name(&node.path),
            TypeNode::TraitBound(node) => name(&node.path),
            TypeNode::Reference(node) => format!("&{}", one(node.referenced.into())?),
            TypeNode::RawPointer(node) => format!("*{}", one(node.pointee.into())?),
            TypeNode::Slice(node) => format!("[{}]", one(node.element.into())?),
            TypeNode::Array(node) => format!("[{}; _]", one(node.element.into())?),
            TypeNode::Paren(node) => one(node.inner.into())?,
            TypeNode::Tuple(node) => {
                let parts = node.elements.iter().map(|id| one((*id).into()));
                format!("({})", parts.collect::<Result<Vec<_>, _>>()?.join(", "))
            }
            TypeNode::TraitObject(node) => {
                let bounds = node.bounds.iter().map(|id| (*id).into()).collect();
                format!("dyn {}", traits(bounds)?)
            }
            TypeNode::ImplTrait(node) => {
                let bounds = node.bounds.iter().map(|id| (*id).into()).collect();
                format!("impl {}", traits(bounds)?)
            }
            TypeNode::Function(node) => {
                let inputs = node.parameters.iter().map(|id| one((*id).into()));
                let inputs = inputs.collect::<Result<Vec<_>, _>>()?.join(", ");
                let output = node.return_type.map(|id| one(id.into())).transpose()?;
                let output = output.map(|ty| format!(" -> {ty}")).unwrap_or_default();
                format!("fn({inputs}){output}")
            }
            TypeNode::Never(_) => "!".to_string(),
            TypeNode::Inferred(_) => "_".to_string(),
            TypeNode::Macro(node) => format!("{} ! ({})", node.name, node.tokens),
        })
    }
}
