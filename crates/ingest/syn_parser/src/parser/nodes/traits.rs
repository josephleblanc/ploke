use crate::parser::type_nodes::Bound;
use crate::parser::types::{GenericParamNode, WherePredicate};
use derive_test_helpers::ExpectedData;
// Removed define_node_info_struct import
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Trait Node ---

// Removed the macro invocation for TraitNodeInfo

// Represents a trait definition
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive ExpectedData
pub struct TraitNode {
    #[expected(checked_by = IdRegenerated)]
    pub id: TraitNodeId, // Use typed ID
    pub name: String,
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    /// `unsafe trait Tr`: an impl of it needs `unsafe`.
    pub is_unsafe: bool,
    /// `auto trait Tr`, which only nightly Rust has.
    pub is_auto: bool,
    #[expected(checked_by = OwnRow)]
    pub methods: Vec<MethodNode>, // Changed from FunctionNode
    #[expected(checked_by = OwnRow)]
    pub assoc_consts: Vec<AssocConstNode>,
    #[expected(checked_by = OwnRow)]
    pub assoc_types: Vec<AssocTypeNode>,
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    pub where_predicates: Vec<WherePredicate>,
    // TODO: Update super_traits to use a Vec of TraitNodeId
    #[expected(checked_by = TypeSlots)]
    pub super_traits: Vec<Bound>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

impl TraitNode {
    /// Returns the typed ID for this trait node.
    pub fn trait_id(&self) -> TraitNodeId {
        self.id
    }

    /// The methods, consts and types in the braces.
    pub fn associated_items(&self) -> impl Iterator<Item = &dyn GraphNode> {
        let methods = self.methods.iter().map(|n| n as &dyn GraphNode);
        let consts = self.assoc_consts.iter().map(|n| n as &dyn GraphNode);
        let types = self.assoc_types.iter().map(|n| n as &dyn GraphNode);
        methods.chain(consts).chain(types)
    }
}

impl GraphNode for TraitNode {
    fn visibility(&self) -> &VisibilityKind {
        &self.visibility
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn any_id(&self) -> AnyNodeId {
        self.id.into() // Return base NodeId
    }
    fn cfgs(&self) -> &[String] {
        &self.cfgs
    }

    fn as_trait(&self) -> Option<&TraitNode> {
        Some(self)
    }
}

impl HasAttributes for TraitNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}
