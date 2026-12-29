#![allow(unused_must_use, unused_imports)]
// Proc-macro `ExpectedData` expands `use` items at module scope; keep this file separate from
// `function.rs` (which also derives `ExpectedData`) to avoid duplicate imports.

use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, TypeWherePredicate};
use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};

use super::*;

/// Represents an associated function or method within an `impl` or `trait`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct MethodNode {
    #[expected(skip = "made again from the path of the row, and used to find the node")]
    pub id: MethodNodeId,
    pub name: String,
    #[expected(skip = "not compared yet")]
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    #[expected(parameter_count: usize = Vec::len)]
    pub parameters: Vec<ParamData>,
    #[expected(return_type_is_some: bool = Option::is_some)]
    pub return_type: Option<OrdinaryTypeUseId>,
    #[expected(generic_param_count: usize = Vec::len)]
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

impl MethodNode {
    /// Returns the typed ID for this method node.
    pub fn method_id(&self) -> MethodNodeId {
        self.id
    }
    pub fn validate(&self) -> Result<(), super::NodeError> {
        Ok(())
    }
}

impl GraphNode for MethodNode {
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

    fn as_method(&self) -> Option<&MethodNode> {
        Some(self)
    }
}

impl HasAttributes for MethodNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}
