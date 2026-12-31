#![allow(unused_must_use)]
// Needed to get rid of proc-macro induced warning for `ExpectedData`

use crate::parser::types::{GenericParamNode, WherePredicate};
use derive_test_helpers::ExpectedData; // Import ExpectedData
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Enum Node ---

// Removed the macro invocation for EnumNodeInfo

// Represents an enum definition
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive ExpectedData
pub struct EnumNode {
    #[expected(skip = "made again from the path of the row, and used to find the node")]
    pub id: EnumNodeId, // Use typed ID
    pub name: String,
    #[expected(text)]
    pub span: ItemSpan,
    pub visibility: VisibilityKind,
    pub variants: Vec<VariantNode>,
    pub generic_params: Vec<GenericParamNode>,
    #[serde(default)]
    #[expected(where_bounds: Vec<usize> = expected::bound_counts)]
    pub where_predicates: Vec<WherePredicate>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(hash)]
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

impl EnumNode {
    /// Returns the typed ID for this enum node.
    pub fn enum_id(&self) -> EnumNodeId {
        self.id
    }
}

impl HasAttributes for EnumNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}

// --- Variant Node ---

// Removed the macro invocation for VariantNodeInfo

// Represents a variant in an enum
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive
pub struct VariantNode {
    #[expected(skip = "rows of an enum give its variants by place")]
    pub id: VariantNodeId, // Use typed ID
    pub name: String,
    pub fields: Vec<FieldNode>,
    /// As in `StructNode`.
    #[expected(skip = "what follows from it is tested with names")]
    pub has_braces: bool,
    pub discriminant: Option<String>,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub cfgs: Vec<String>,
}

impl VariantNode {
    /// Returns the typed ID for this variant node.
    pub fn variant_id(&self) -> VariantNodeId {
        self.id
    }
}

impl HasAttributes for VariantNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}

impl GraphNode for EnumNode {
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

    fn as_enum(&self) -> Option<&EnumNode> {
        Some(self)
    }
}
