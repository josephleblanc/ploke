use std::borrow::Cow;

use derive_test_helpers::ExpectedData;
use ploke_core::TrackingHash;
use serde::{Deserialize, Serialize};
// removed GenerateNodeInfo

use super::*; // Keep for other node types, VisibilityKind etc.

// --- Macro Node ---

// Removed the macro invocation for MacroNodeInfo

// Represents a macro definition
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, ExpectedData)]
pub struct MacroNode {
    #[expected(skip = "made again from the path of the row, and used to find the node")]
    pub id: MacroNodeId, // Use typed ID
    pub name: String,
    #[expected(text)]
    pub span: ItemSpan,
    pub visibility: VisibilityKind,
    pub kind: MacroKind,
    pub attributes: Vec<Attribute>,
    pub docstring: Option<String>,
    pub body: Option<String>,
    #[expected(hash)]
    pub tracking_hash: Option<TrackingHash>,
    pub cfgs: Vec<String>,
}

/// A macro call where an item could stand, or an entry of a `#[derive(..)]` or an attribute macro on one.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct MacroCall {
    pub id: MacroCallNodeId,
    /// The macro, as written: `["std", "thread_local"]`.
    pub path: Vec<String>,
    pub owner: MacroCallOwner,
    pub form: CallForm,
    /// The whole call. Of a derive its name, and of an attribute what is in its brackets. An attribute without a node
    /// has the item with it.
    pub span: ItemSpan,
    pub cfgs: Vec<String>,
    /// The call that made this one.
    pub outer: Option<MacroCallNodeId>,
    /// What the name means at this place, if it is a macro of this package.
    pub definition: Option<MacroNodeId>,
    /// The package that has the definition, if it is another one, with the version that was read:
    /// `bitflags 2.9.1`.
    pub package: Option<String>,
    /// If ploke knows what a procedural macro makes by rules of its own: the package and version whose source they were
    /// taken from, such as `serde_derive 1.0.230`. The version in `package` can differ.
    pub modelled_on: Option<String>,
    /// What the call made, if some of it is not in the file.
    pub made_text: Option<String>,
    pub outcome: CallOutcome,
}

/// How a macro is called.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallForm {
    /// `name! { .. }`
    Bang,
    /// An entry of the `#[derive(..)]` on this item. The impl that it makes follows from the item.
    Derive(DeriveInputId),
    /// `#[name(..)]` on this item. The macro replaces the item, and nobody but the macro knows with what. The node is
    /// the item as it is written. `None`: there is no node. That is so for an `extern` block, for another
    /// macro call, and for an item whose name occurs twice until the macro gives it another one.
    Attribute(Option<AttributeInputId>),
}

impl CallForm {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Bang => "Bang",
            Self::Derive(_) => "Derive",
            Self::Attribute(_) => "Attribute",
        }
    }

    /// The item that has the derive.
    pub fn derives_on(self) -> Option<DeriveInputId> {
        match self {
            Self::Derive(on) => Some(on),
            Self::Bang | Self::Attribute(_) => None,
        }
    }

    /// The item that has the attribute.
    pub fn attribute_on(self) -> Option<AttributeInputId> {
        match self {
            Self::Attribute(on) => on,
            Self::Bang | Self::Derive(_) => None,
        }
    }
}

/// What became of a macro call.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub enum CallOutcome {
    /// The items that it makes are in the graph, but for those in `CodeGraph::unread_items`.
    Expanded,
    Gap(CallGap),
    /// The items are those for the first `mod` line that leads to the file. For another one, of another
    /// target or for tests only, the name means another macro or none. The graph has one set of nodes for a
    /// file.
    ExpandedForFirstMount,
    /// Between the call and the definition above it is a `#[macro_use]` file that is not read. If that defines
    /// a macro of the same name, the items are not the right ones.
    ExpandedUnsure,
    /// No `Cargo.lock` names the version of the package that has the macro, or the one that it names is not on
    /// disk. The items are those of the highest version on disk that the manifest takes.
    ExpandedVersionGuess,
}

impl CallOutcome {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Expanded => "Expanded",
            Self::Gap(_) => "Gap",
            Self::ExpandedForFirstMount => "ExpandedForFirstMount",
            Self::ExpandedUnsure => "ExpandedUnsure",
            Self::ExpandedVersionGuess => "ExpandedVersionGuess",
        }
    }
}

/// What tells more about a [`CallGap`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GapDetail<'a> {
    /// The package that is meant.
    pub package: Option<&'a str>,
    /// The name in the package, the error or the limit.
    pub detail: Option<Cow<'a, str>>,
}

impl CallGap {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::TurnedOff => "TurnedOff",
            Self::NotReached => "NotReached",
            Self::Circular => "Circular",
            Self::NotFound => "NotFound",
            Self::OtherPackage(_) => "OtherPackage",
            Self::NotOnDisk(_) => "NotOnDisk",
            Self::NotInPackage(_) => "NotInPackage",
            Self::Unreadable { .. } => "Unreadable",
            Self::Procedural { .. } => "Procedural",
            Self::Late => "Late",
            Self::Definition(_) => "Definition",
            Self::Call(_) => "Call",
            Self::Derive(_) => "Derive",
            Self::Items(_) => "Items",
            Self::TooDeep(_) => "TooDeep",
            Self::TooLarge(_) => "TooLarge",
        }
    }

    pub fn detail(&self) -> GapDetail<'_> {
        let (package, detail) = match self {
            Self::TurnedOff | Self::NotReached | Self::Circular | Self::NotFound | Self::Late => {
                (None, None)
            }
            Self::OtherPackage(package)
            | Self::NotOnDisk(package)
            | Self::NotInPackage(package) => (Some(package.as_str()), None),
            Self::Procedural { package, name } => (Some(package.as_str()), Some(name.into())),
            Self::Unreadable { package, error } => (Some(package.as_str()), Some(error.into())),
            Self::Definition(error)
            | Self::Call(error)
            | Self::Derive(error)
            | Self::Items(error) => (None, Some(error.into())),
            Self::TooDeep(limit) | Self::TooLarge(limit) => (None, Some(limit.to_string().into())),
        };
        GapDetail { package, detail }
    }
}

/// Why the items that a macro call makes are not in the graph.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallGap {
    #[error("macro calls are not expanded in this build of ploke")]
    TurnedOff,
    #[error("no target of the package leads to the file")]
    NotReached,
    #[error("files of the package wait for the macros of each other")]
    Circular,
    #[error("no macro with this name is in scope")]
    NotFound,
    #[error("the macro is from the package `{0}`, which is not read")]
    OtherPackage(String),
    #[error("the source of the package `{0}`, which can have the macro, is not on disk")]
    NotOnDisk(String),
    #[error("the package `{0}` has no macro with this name")]
    NotInPackage(String),
    /// The manifest, or a file that can have the macro.
    #[error("the package `{package}`, which can have the macro, cannot be read: {error}")]
    Unreadable { package: String, error: String },
    /// Only running it would tell what it makes, and ploke never does that.
    #[error("the output of `{name}`, a procedural macro of the package `{package}`, is not known")]
    Procedural { package: String, name: String },
    #[error("the macro is made by a call that waits for this one")]
    Late,
    #[error("the definition of the macro cannot be read: {0}")]
    Definition(String),
    #[error("the call does not fit the macro: {0}")]
    Call(String),
    #[error("the derive makes no impl: {0}")]
    Derive(String),
    #[error("what the macro makes is not a list of items: {0}")]
    Items(String),
    #[error("more than {0} calls inside of each other")]
    TooDeep(usize),
    #[error("one call in the file makes more than {0} tokens")]
    TooLarge(usize),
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
