//! Associated consts and types, for the visitors of both `syn` versions.

use ploke_core::{ItemKind, TrackingHash};
use syn::punctuated::Punctuated;
use syn::{Token, TypeParamBound};

use super::calculate_cfg_hash_bytes;
use super::state::VisitorState;
use super::type_processing::{get_or_create_type, split_bounds};
use crate::parser::nodes::{
    AssocConstNode, AssocConstNodeId, AssocTypeNode, AssocTypeNodeId, AssociatedItemNodeId,
    Attribute, GeneratesAnyNodeId, ImplNodeId, ItemSpan, MethodNode, TraitNodeId,
};
use crate::parser::relations::SyntacticRelation;
use crate::parser::type_nodes::Bound;
use crate::parser::types::{AssociatedTypeBound, VisibilityKind};

/// What an associated const and an associated type have in common.
pub(super) struct AssocItem {
    pub name: String,
    pub span: ItemSpan,
    pub visibility: VisibilityKind,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub cfgs: Vec<String>,
    pub tracking_hash: TrackingHash,
}

/// Items of an impl or a trait.
pub(super) struct AssocItems {
    pub(super) methods: Vec<MethodNode>,
    pub(super) consts: Vec<AssocConstNode>,
    pub(super) types: Vec<AssocTypeNode>,
    pub(super) type_bounds: Vec<AssociatedTypeBound>,
}

impl AssocItems {
    fn ids(&self) -> impl Iterator<Item = AssociatedItemNodeId> {
        let methods = self.methods.iter().map(|node| node.id.into());
        let consts = self.consts.iter().map(|node| node.id.into());
        let types = self.types.iter().map(|node| node.id.into());
        methods.chain(consts).chain(types)
    }
}

/// The bounds of the type with this number in a trait, for the list of the trait.
pub(super) fn listed_bounds(
    index: usize,
    name: &str,
    bounds: Vec<Bound>,
) -> impl Iterator<Item = AssociatedTypeBound> {
    let bounds = bounds.into_iter().enumerate();
    bounds.map(move |(bound_index, bound)| AssociatedTypeBound {
        associated_type_index: index,
        associated_type_name: name.to_string(),
        bound_index,
        bound,
    })
}

impl VisitorState {
    /// Adds items to an impl that is in the graph.
    pub(super) fn add_impl_items(&mut self, id: ImplNodeId, items: AssocItems) {
        let relations = items
            .ids()
            .map(|target| SyntacticRelation::ImplAssociatedItem { source: id, target });
        self.code_graph.relations.extend(relations);
        let mut impls = self.code_graph.impls.iter_mut().rev();
        let node = impls
            .find(|node| node.id == id)
            .expect("the visitor made it");
        node.methods.extend(items.methods);
        node.assoc_consts.extend(items.consts);
        node.assoc_types.extend(items.types);
    }

    /// Adds items to a trait that is in the graph.
    pub(super) fn add_trait_items(&mut self, id: TraitNodeId, items: AssocItems) {
        let relations = items
            .ids()
            .map(|target| SyntacticRelation::TraitAssociatedItem { source: id, target });
        self.code_graph.relations.extend(relations);
        let mut traits = self.code_graph.traits.iter_mut().rev();
        let node = traits
            .find(|node| node.id == id)
            .expect("the visitor made it");
        node.methods.extend(items.methods);
        node.assoc_consts.extend(items.consts);
        node.assoc_types.extend(items.types);
        node.associated_type_bounds.extend(items.type_bounds);
    }

    fn assoc_id(&mut self, item: &AssocItem, kind: ItemKind) -> crate::parser::nodes::AnyNodeId {
        let cfgs = self.current_scope_cfgs.iter().chain(&item.cfgs).cloned();
        let cfg_bytes = calculate_cfg_hash_bytes(&cfgs.collect::<Vec<_>>());
        self.generate_synthetic_node_id(&item.name, kind, cfg_bytes.as_deref())
    }

    /// Call this while the `impl` or `trait` is the current scope.
    pub(super) fn assoc_const(
        &mut self,
        item: AssocItem,
        ty: &syn::Type,
        value: Option<String>,
    ) -> AssocConstNode {
        let id = self.assoc_id(&item, ItemKind::AssocConst);
        let id: AssocConstNodeId = id.try_into().expect("the kind gives the type of the ID");
        self.current_assoc_defn_scope.push(id.into());
        let type_id = get_or_create_type(self, ty);
        self.current_assoc_defn_scope.pop();
        AssocConstNode {
            id,
            name: item.name,
            span: item.span,
            visibility: item.visibility,
            type_id,
            value,
            attributes: item.attributes,
            docstring: item.docstring,
            tracking_hash: Some(item.tracking_hash),
            cfgs: item.cfgs,
        }
    }

    /// Call this while the `impl` or `trait` is the current scope. Also returns the traits in `bounds`, which see the
    /// parameters of the type: `U` in `type Out<U>: Into<U>`.
    pub(super) fn assoc_type(
        &mut self,
        item: AssocItem,
        generics: &syn::Generics,
        bounds: &Punctuated<TypeParamBound, Token![+]>,
        ty: Option<&syn::Type>,
    ) -> (AssocTypeNode, Vec<Bound>) {
        let id = self.assoc_id(&item, ItemKind::AssocType);
        let id: AssocTypeNodeId = id.try_into().expect("the kind gives the type of the ID");
        self.current_assoc_defn_scope.push(id.into());
        let bounds = split_bounds(self, bounds);
        let type_id = ty.map(|ty| get_or_create_type(self, ty));
        let generic_params = self.process_generics(generics);
        let where_predicates = self.process_where_predicates(generics);
        self.current_assoc_defn_scope.pop();
        let node = AssocTypeNode {
            id,
            name: item.name,
            span: item.span,
            visibility: item.visibility,
            type_id,
            generic_params,
            lifetimes: bounds.lifetimes,
            where_predicates,
            attributes: item.attributes,
            docstring: item.docstring,
            tracking_hash: Some(item.tracking_hash),
            cfgs: item.cfgs,
        };
        (node, bounds.traits)
    }
}
