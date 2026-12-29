//! Consts and types that belong to an `impl` or a `trait`. rustc: `DefKind::AssocConst`, `DefKind::AssocTy`.

use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, WherePredicate};
use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};

use super::*;

/// `const NAME: Type = value;` in an `impl` or a `trait`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct AssocConstNode {
    #[expected(skip = "made again from the owner and the name, and used to find the node")]
    pub id: AssocConstNodeId,
    pub name: String,
    #[expected(text)]
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    #[expected(skip = "checked in type_relations_v2")]
    pub type_id: OrdinaryTypeUseId,
    /// `None` in a trait that gives no default.
    pub value: Option<String>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(hash)]
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

/// `type Name = Type;` in an `impl` or a `trait`. A trait has its bounds in `associated_type_bounds`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct AssocTypeNode {
    #[expected(skip = "made again from the owner and the name, and used to find the node")]
    pub id: AssocTypeNodeId,
    pub name: String,
    #[expected(text)]
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    /// `None` in a trait that gives no default.
    #[expected(has_type: bool = Option::is_some)]
    pub type_id: Option<OrdinaryTypeUseId>,
    pub generic_params: Vec<GenericParamNode>,
    /// `type Name: 'a`.
    pub lifetimes: Vec<String>,
    #[expected(where_bounds: Vec<usize> = expected::bound_counts)]
    pub where_predicates: Vec<WherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(hash)]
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
