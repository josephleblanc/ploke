//! Consts and types that belong to an `impl` or a `trait`. rustc: `DefKind::AssocConst`, `DefKind::AssocTy`.

use crate::parser::type_nodes::Bound;
use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, TypeWherePredicate};
use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};

use super::*;

/// `const NAME: Type = value;` in an `impl` or a `trait`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct AssocConstNode {
    #[expected(checked_by = IdRegenerated)]
    pub id: AssocConstNodeId,
    pub name: String,
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    #[expected(checked_by = TypeSlots)]
    pub type_id: OrdinaryTypeUseId,
    /// `None` in a trait that gives no default.
    pub value: Option<String>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

/// `type Name = Type;` in an `impl` or a `trait`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct AssocTypeNode {
    #[expected(checked_by = IdRegenerated)]
    pub id: AssocTypeNodeId,
    pub name: String,
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    /// Only in a trait.
    #[expected(checked_by = TypeSlots)]
    pub bounds: Vec<Bound>,
    /// `None` in a trait that gives no default.
    #[expected(checked_by = TypeSlots)]
    pub type_id: Option<OrdinaryTypeUseId>,
    pub generic_params: Vec<GenericParamNode>,
    pub where_predicates: Vec<TypeWherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

macro_rules! assoc_graph_node {
    ($node:ident, $as_node:ident) => {
        impl GraphNode for $node {
            fn any_id(&self) -> AnyNodeId {
                self.id.into()
            }
            fn visibility(&self) -> &VisibilityKind {
                &self.visibility
            }
            fn name(&self) -> &str {
                &self.name
            }
            fn cfgs(&self) -> &[String] {
                &self.cfgs
            }
            fn $as_node(&self) -> Option<&$node> {
                Some(self)
            }
        }

        impl HasAttributes for $node {
            fn attributes(&self) -> &[Attribute] {
                &self.attributes
            }
        }
    };
}

assoc_graph_node!(AssocConstNode, as_assoc_const);
assoc_graph_node!(AssocTypeNode, as_assoc_type);
