#![allow(unused_must_use, unused_imports)]
// Needed to get rid of proc-macro induced warning for `ExpectedData`

use crate::parser::graph::GraphAccess;
use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, WherePredicate};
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
    #[expected(text)]
    pub span: ItemSpan,
    pub visibility: VisibilityKind,
    pub header: FnHeader,
    pub parameters: Vec<ParamData>,
    /// `...` after the parameters. A pattern that is not just a name gives no name, as in [`ParamData`].
    pub variadic: Option<Variadic>,
    #[expected(return_type_is_some: bool = Option::is_some)]
    pub return_type: Option<OrdinaryTypeUseId>,
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    #[expected(where_bounds: Vec<usize> = expected::bound_counts)]
    pub where_predicates: Vec<WherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(body_is_some: bool = Option::is_some)]
    pub body: Option<String>,
    #[expected(hash)]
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

/// What stands before `fn`. rustc: `FnHeader`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct FnHeader {
    pub is_const: bool,
    pub is_async: bool,
    /// Whether a call needs `unsafe`, as for `unsafe fn`, and for each function of an `extern` block that is not
    /// `safe`.
    pub is_unsafe: bool,
    /// A function of an `extern` block has that of the block.
    pub abi: Abi,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub enum Abi {
    Rust,
    /// `extern` alone, which means `extern "C"`.
    ExternDefault,
    Named(String),
}

/// The `...` of `fn f(_: u8, ...)` or `fn f(_: u8, rest: ...)`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct Variadic {
    pub name: Option<String>,
}

// Represents a parameter in a function
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct ParamData {
    pub name: Option<String>,
    #[expected(skip = "checked in type_relations_v2")]
    pub type_id: OrdinaryTypeUseId, // The ID of the parameter's type
    pub is_mutable: bool,
    pub is_self: bool,
}
