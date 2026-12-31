#![allow(unused_must_use)]
// Needed to get rid of proc-macro induced warning for `ExpectedData`

use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, WherePredicate};
use derive_test_helpers::ExpectedData;
// Removed define_node_info_struct import
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Struct Node ---

// Removed the macro invocation for StructNodeInfo

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive ExpectedData
pub struct StructNode {
    #[expected(skip = "made again from the path of the row, and used to find the node")]
    pub id: StructNodeId, // Use typed ID
    pub name: String,
    #[expected(text)]
    pub span: ItemSpan,
    pub visibility: VisibilityKind,
    pub fields: Vec<FieldNode>,
    /// `struct Lamp {}`. Else the name is a value too: `struct Lamp;`, `struct Lamp(u8);`.
    #[expected(skip = "what follows from it is tested with names")]
    pub has_braces: bool,
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    #[expected(where_bounds: Vec<usize> = expected::bound_counts)]
    pub where_predicates: Vec<WherePredicate>,
    pub attributes: Vec<Attribute>, // Replace Vec<String>
    pub docstring: Option<String>,
    #[expected(hash)]
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

impl StructNode {
    /// Returns the typed ID for this struct node.
    pub fn struct_id(&self) -> StructNodeId {
        self.id
    }
}

// --- Field Node ---

// Removed the macro invocation for FieldNodeInfo

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive
pub struct FieldNode {
    #[expected(skip = "rows of an item give its fields by place")]
    pub id: FieldNodeId, // Use typed ID
    pub name: Option<String>,
    #[expected(skip = "checked in type_relations_v2")]
    pub type_id: OrdinaryTypeUseId,
    pub visibility: VisibilityKind,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub cfgs: Vec<String>,
}

impl FieldNode {
    /// Returns the typed ID for this field node.
    pub fn field_id(&self) -> FieldNodeId {
        self.id
    }
}

impl HasAttributes for FieldNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}

impl GraphNode for StructNode {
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

    fn as_struct(&self) -> Option<&StructNode> {
        Some(self)
    }
}

impl HasAttributes for StructNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}
