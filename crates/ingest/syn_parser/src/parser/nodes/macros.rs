use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Macro Node ---

// Removed the macro invocation for MacroNodeInfo

// Represents a macro definition
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)] // Add derive
pub struct MacroNode {
    #[expected(checked_by = IdRegenerated)]
    pub id: MacroNodeId, // Use typed ID
    pub name: String,
    pub span: (usize, usize),
    pub visibility: VisibilityKind,
    pub kind: MacroKind,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    #[expected(rule = BodyOf)]
    pub body: Option<String>,
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

/// A macro call where an item could stand. What it expands to is not in the graph.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, ExpectedData)]
pub struct MacroCall {
    /// The macro, as written: `["std", "thread_local"]`.
    pub path: Vec<String>,
    #[expected(rule = NameOf)]
    pub owner: MacroCallOwner,
    pub span: (usize, usize),
    pub cfgs: Vec<String>,
}

/// Where the items that a macro call defines belong.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacroCallOwner {
    Module(ModuleNodeId),
    Impl(ImplNodeId),
    Trait(TraitNodeId),
    /// The call is in the block of a const or static.
    Initializer(InitializerId),
}

impl MacroCallOwner {
    /// The narrowest item around a macro call, if the call is in the place of an item there.
    pub(crate) fn in_scope(scope: PrimaryNodeId) -> Option<Self> {
        match scope {
            PrimaryNodeId::Module(id) => Some(Self::Module(id)),
            PrimaryNodeId::Impl(id) => Some(Self::Impl(id)),
            PrimaryNodeId::Trait(id) => Some(Self::Trait(id)),
            _ => InitializerId::try_from(scope).ok().map(Self::Initializer),
        }
    }
}

impl From<MacroCallOwner> for AnyNodeId {
    fn from(owner: MacroCallOwner) -> Self {
        match owner {
            MacroCallOwner::Module(id) => id.into(),
            MacroCallOwner::Impl(id) => id.into(),
            MacroCallOwner::Trait(id) => id.into(),
            MacroCallOwner::Initializer(id) => PrimaryNodeId::from(id).into(),
        }
    }
}

impl MacroNode {
    /// Returns the typed ID for this macro node.
    pub fn macro_id(&self) -> MacroNodeId {
        self.id
    }

    /// Whether this is a `macro_rules!` with `#[macro_export]`, which makes it an item of the root of its crate.
    pub fn is_exported(&self) -> bool {
        self.kind == MacroKind::DeclarativeMacro && self.visibility == VisibilityKind::Public
    }
}

impl GraphNode for MacroNode {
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
        &self.cfgs // Simply return a slice reference to the stored cfgs
    }

    fn as_macro(&self) -> Option<&MacroNode> {
        Some(self)
    }
}

impl HasAttributes for MacroNode {
    fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }
}

// Removed MacroRuleNode for now (complex to implement)

// Different kinds of macros
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
pub enum MacroKind {
    DeclarativeMacro,
    ProcedureMacro { kind: ProcMacroKind },
}

// Different kinds of procedural macros
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
pub enum ProcMacroKind {
    Derive,
    Attribute,
    Function,
}
