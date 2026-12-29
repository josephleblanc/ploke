#![allow(unused_imports)]

use crate::parser::type_slots::OrdinaryTypeUseId;
use crate::parser::types::{GenericParamNode, TypeWherePredicate};
use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};

use super::*;

/// Represents an associated function or method within an `impl` or `trait`.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct MethodNode {
    #[expected(checked_by = IdRegenerated)]
    pub id: MethodNodeId,
    pub name: String,
    #[expected(todo = ignored)]
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    #[expected(todo = outline)]
    pub parameters: Vec<ParamData>,
    #[expected(checked_by = TypeSlots)]
    pub return_type: Option<OrdinaryTypeUseId>,
    #[expected(todo = outline)]
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    #[expected(todo = ignored)]
    pub where_predicates: Vec<TypeWherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(todo = outline)]
    pub body: Option<String>,
    #[expected(todo = outline)]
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
