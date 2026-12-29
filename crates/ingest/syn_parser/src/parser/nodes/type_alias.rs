use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, TypeWherePredicate};
use derive_test_helpers::ExpectedData;
// Removed define_node_info_struct import
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Type Alias Node ---

// Removed the macro invocation for TypeAliasNodeInfo

// Represents a type alias (type NewType = OldType)
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive ExpectedData
pub struct TypeAliasNode {
    #[expected(checked_by = IdRegenerated)]
    pub id: TypeAliasNodeId, // Use typed ID
    pub name: String,
    #[expected(todo = ignored)]
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    #[expected(checked_by = TypeSlots)]
    pub type_id: OrdinaryTypeUseId, // The ID of the aliased type
    #[expected(todo = outline)]
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    #[expected(todo = ignored)]
    pub where_predicates: Vec<TypeWherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(todo = outline)]
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

impl TypeAliasNode {
    /// Returns the typed ID for this type alias node.
    pub fn type_alias_id(&self) -> TypeAliasNodeId {
        self.id
    }
}

impl GraphNode for TypeAliasNode {
    fn any_id(&self) -> AnyNodeId {
        self.id.into() // Return base NodeId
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

    fn as_type_alias(&self) -> Option<&TypeAliasNode> {
        Some(self)
    }
}

impl HasAttributes for TypeAliasNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}
