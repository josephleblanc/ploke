#![allow(unused_must_use, unused_imports)]
// Needed to get rid of proc-macro induced warning for `ExpectedData`

use crate::parser::graph::GraphAccess;
use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, TypeWherePredicate}; // Removed define_node_info_struct import
use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Function Node ---

// Removed the macro invocation for FunctionNodeInfo

/// Represents a standalone function item (`fn`).
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive
pub struct FunctionNode {
    #[expected(skip = "made again from the path of the row, and used to find the node")]
    pub id: FunctionNodeId, // Use typed ID
    pub name: String,
    #[expected(skip = "not compared yet")]
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    #[expected(parameter_count: usize = Vec::len)]
    pub parameters: Vec<ParamData>,
    #[expected(return_type_is_some: bool = Option::is_some)]
    pub return_type: Option<OrdinaryTypeUseId>,
    #[expected(generic_params_count: usize = Vec::len)]
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    #[expected(skip = "not compared yet")]
    pub where_predicates: Vec<TypeWherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(body_is_some: bool = Option::is_some)]
    pub body: Option<String>,
    #[expected(tracking_hash_check: bool = Option::is_some)]
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

impl FunctionNode {
    /// Returns the typed ID for this function node.
    pub fn function_id(&self) -> FunctionNodeId {
        self.id
    }
    pub fn validate(&self) -> Result<(), super::NodeError> {
        // TODO: Implement validation logic if needed
        Ok(())
        // ... validation logic
    }
}

impl GraphNode for FunctionNode {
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
    fn as_function(&self) -> Option<&FunctionNode> {
        Some(self)
    }
}

impl HasAttributes for FunctionNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}

// impl FunctionNode {
//     /// Validates the function node structure
// }

// Represents a parameter in a function
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
pub struct ParamData {
    pub name: Option<String>,
    pub type_id: OrdinaryTypeUseId, // The ID of the parameter's type
    pub is_mutable: bool,
    pub is_self: bool,
}
