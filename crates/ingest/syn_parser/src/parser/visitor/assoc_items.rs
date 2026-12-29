//! Associated consts and types, for the visitors of both `syn` versions.

use ploke_core::{ItemKind, TrackingHash};

use super::calculate_cfg_hash_bytes;
use super::state::VisitorState;
use super::type_processing::get_or_create_type;
use crate::parser::nodes::{
    AssocConstNode, AssocConstNodeId, AssocTypeNode, AssocTypeNodeId, Attribute,
    GeneratesAnyNodeId, ItemSpan,
};
use crate::parser::types::VisibilityKind;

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

impl VisitorState {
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

    /// Call this while the `impl` or `trait` is the current scope.
    pub(super) fn assoc_type(
        &mut self,
        item: AssocItem,
        generics: &syn::Generics,
        ty: Option<&syn::Type>,
        lifetimes: Vec<String>,
    ) -> AssocTypeNode {
        let id = self.assoc_id(&item, ItemKind::AssocType);
        let id: AssocTypeNodeId = id.try_into().expect("the kind gives the type of the ID");
        self.current_assoc_defn_scope.push(id.into());
        let type_id = ty.map(|ty| get_or_create_type(self, ty));
        let generic_params = self.process_generics(generics);
        let where_predicates = self.process_where_predicates(generics);
        self.current_assoc_defn_scope.pop();
        AssocTypeNode {
            id,
            name: item.name,
            span: item.span,
            visibility: item.visibility,
            type_id,
            generic_params,
            lifetimes,
            where_predicates,
            attributes: item.attributes,
            docstring: item.docstring,
            tracking_hash: Some(item.tracking_hash),
            cfgs: item.cfgs,
        }
    }
}
