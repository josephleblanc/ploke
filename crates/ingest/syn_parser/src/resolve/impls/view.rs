//! All that a solver has to know of the program, for `xtask compare-solvers`: a trial, which nothing else uses.

use std::cell::RefCell;

use super::{
    Arg, AssocOf, Doubt, Goal, ImplDef, ImplKey, Impls, ParamKey, TraitKey, TraitRef, Ty, TypeKey,
    lower::{own_args, params_of},
    ty::Leaf,
};
use crate::{
    error::SynParserError,
    parser::nodes::{GraphNode, TypeDefNode},
};

pub struct Program {
    pub types: Vec<TypeView>,
    pub traits: Vec<TraitView>,
    pub impls: Vec<ImplView>,
    /// Why the package can have an impl or a trait that has no node.
    pub unread: Option<Doubt>,
}

pub struct TypeView {
    pub key: TypeKey,
    pub path: String,
    pub params: Vec<Arg>,
    pub fields: Vec<Ty>,
    pub is_struct: bool,
    /// `std` has impls for it that are not listed.
    pub is_partial: bool,
}

/// Its goals are about `Self`, which is [`ParamKey::SelfOf`].
pub struct TraitView {
    pub key: TraitKey,
    pub path: String,
    pub params: Vec<Arg>,
    pub above: Vec<Goal>,
    pub assoc: Vec<AssocView>,
    pub is_auto: bool,
    /// Types have it that nothing names.
    pub is_partial: bool,
}

pub struct AssocView {
    pub name: String,
    /// About `<Self as Trait>::Name`.
    pub bounds: Vec<Goal>,
    pub default: Option<Ty>,
}

pub struct ImplView {
    pub key: ImplKey,
    pub params: Vec<Arg>,
    pub self_type: Ty,
    pub of_trait: TraitRef,
    pub is_negative: bool,
    pub asks: Vec<Goal>,
    pub assoc: Vec<(String, Ty)>,
}

impl ImplView {
    fn of(def: &ImplDef) -> Option<Self> {
        let assoc = def.assoc.iter();
        Some(Self {
            key: def.key,
            params: def.params.clone(),
            self_type: def.self_type.clone(),
            of_trait: def.of_trait.clone()?,
            is_negative: def.is_negative,
            asks: def.asks.clone(),
            assoc: assoc.map(|(name, ty)| (name.clone(), ty.clone())).collect(),
        })
    }
}

impl Impls<'_> {
    pub fn program(&self) -> Result<Program, SynParserError> {
        let known = self.links.known;
        let mut types = known.type_views();
        for (id, node) in &self.links.defs {
            if let TypeDefNode::TypeAlias(_) = node {
                continue;
            }
            let params = own_args(params_of(node));
            types.push(TypeView {
                key: TypeKey::Own(*id),
                path: node.name().to_string(),
                fields: self.parts_of(*id, &params)?,
                params,
                is_struct: matches!(node, TypeDefNode::Struct(_)),
                is_partial: false,
            });
        }
        let mut traits = Vec::new();
        for id in 0..known.traits.iter().count() {
            let (key, path, names, is_auto, is_partial) = known.trait_view(id);
            traits.push(self.trait_view((key, path), names, is_auto, is_partial)?);
        }
        for (id, node) in &self.links.trait_nodes {
            let names = node.assoc_types.iter().map(|own| own.name.clone());
            let name = (TraitKey::Own(*id), node.name.clone());
            traits.push(self.trait_view(name, names.collect(), node.is_auto, false)?);
        }
        let of_std = known.impls.iter().filter_map(ImplView::of);
        Ok(Program {
            types,
            traits,
            impls: of_std
                .chain(self.own.iter().filter_map(ImplView::of))
                .collect(),
            unread: self.without_node(),
        })
    }

    fn trait_view(
        &self,
        (key, path): (TraitKey, String),
        names: Vec<String>,
        is_auto: bool,
        is_partial: bool,
    ) -> Result<TraitView, SynParserError> {
        let params = match &key {
            TraitKey::Own(id) => own_args(&self.links.trait_node(*id)?.generic_params),
            TraitKey::Std(id) => self.links.known.params_of_trait(*id),
            TraitKey::Outside { .. } => Vec::new(),
        };
        let subject = Ty::Param(ParamKey::SelfOf(Box::new(key.clone())));
        let itself = TraitRef {
            key: key.clone(),
            args: params.clone(),
        };
        let mut assoc = Vec::new();
        for name in names {
            let of = AssocOf {
                subject: subject.clone(),
                of_trait: itself.clone(),
                name: name.clone(),
            };
            assoc.push(AssocView {
                bounds: self.links.assoc_bounds(&of)?,
                default: self.default_of(&name, &subject, &itself)?,
                name,
            });
        }
        Ok(TraitView {
            above: self.links.supertraits(&itself, &subject)?,
            key,
            path,
            params,
            assoc,
            is_auto,
            is_partial,
        })
    }
}

impl Goal {
    /// The parameters that it names.
    pub fn params(&self) -> Vec<Arg> {
        let found = RefCell::new(Vec::new());
        self.replace(&|leaf| {
            let arg = match leaf {
                Leaf::Param(ParamKey::Object) => return None,
                Leaf::Param(key) => Arg::Type(Ty::Param(key.clone())),
                _ => return None,
            };
            let mut found = found.borrow_mut();
            if !found.contains(&arg) {
                found.push(arg);
            }
            None
        });
        found.into_inner()
    }
}
