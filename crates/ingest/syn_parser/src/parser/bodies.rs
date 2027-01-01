//! What has code, where something stands in it, and how it is used there. The code itself is in [`super::code`].

use serde::{Deserialize, Serialize};

use super::nodes::{
    AnyNodeId, AssocConstNodeId, ConstNodeId, FunctionNodeId, InitializerId, MacroNodeId,
    MethodNodeId, ModuleNodeId, PrimaryNodeId, StaticNodeId,
};

/// What has code of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BodyOwnerId {
    Function(FunctionNodeId),
    Method(MethodNodeId),
    Const(ConstNodeId),
    AssocConst(AssocConstNodeId),
    Static(StaticNodeId),
    /// The function of a procedural macro.
    Macro(MacroNodeId),
}

macro_rules! body_owner {
    ($($kind:ident: $id:ty),+ $(,)?) => {
        impl BodyOwnerId {
            pub fn kind_str(self) -> &'static str {
                match self {
                    $(Self::$kind(_) => stringify!($kind),)+
                }
            }
        }
        impl From<BodyOwnerId> for AnyNodeId {
            fn from(id: BodyOwnerId) -> Self {
                match id {
                    $(BodyOwnerId::$kind(id) => id.into(),)+
                }
            }
        }
        $(impl From<$id> for BodyOwnerId {
            fn from(id: $id) -> Self {
                Self::$kind(id)
            }
        })+
    };
}
body_owner!(
    Function: FunctionNodeId,
    Method: MethodNodeId,
    Const: ConstNodeId,
    AssocConst: AssocConstNodeId,
    Static: StaticNodeId,
    Macro: MacroNodeId,
);

impl From<InitializerId> for BodyOwnerId {
    fn from(id: InitializerId) -> Self {
        match id {
            InitializerId::Const(id) => id.into(),
            InitializerId::Static(id) => id.into(),
        }
    }
}

/// A block in code, or around code, whose items are in the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BlockKey {
    pub owner: BodyOwnerId,
    /// 0 for the block that is the value of a const or static. In the code they are counted from 1 on.
    pub number: u32,
}

impl From<InitializerId> for BlockKey {
    fn from(id: InitializerId) -> Self {
        Self {
            owner: id.into(),
            number: 0,
        }
    }
}

impl BlockKey {
    /// The const or static whose value the block is.
    pub(crate) fn initializer(self) -> Option<InitializerId> {
        match self.owner {
            _ if self.number > 0 => None,
            BodyOwnerId::Const(id) => Some(InitializerId::Const(id)),
            BodyOwnerId::Static(id) => Some(InitializerId::Static(id)),
            _ => None,
        }
    }
}

/// A block in code with items that are in the graph, or with such a block inside of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeBlock {
    pub key: BlockKey,
    /// The next one around it. `None` if that is the module.
    pub around: Option<BlockKey>,
    pub module: ModuleNodeId,
    pub items: Vec<PrimaryNodeId>,
    /// What it also has or can have and the graph has not: what macro calls have made.
    pub others: Vec<String>,
    /// Whether it can also have items with any other name.
    pub has_unread: bool,
    /// Whether a part of the code may not be there, as in `Code::in_one`. Which items stand in it is not kept.
    pub in_one: bool,
}

/// What is around an item: another item, or a block in the code of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DefnScope {
    Item(PrimaryNodeId),
    Code(BlockKey),
}

impl From<PrimaryNodeId> for DefnScope {
    fn from(id: PrimaryNodeId) -> Self {
        Self::Item(id)
    }
}

impl DefnScope {
    pub(crate) fn item(self) -> Option<PrimaryNodeId> {
        match self {
            Self::Item(id) => Some(id),
            Self::Code(_) => None,
        }
    }

    /// The block whose names an item here has in scope, if it is not in a module.
    pub(crate) fn block(self) -> Option<BlockKey> {
        match self {
            Self::Item(id) => InitializerId::try_from(id).ok().map(BlockKey::from),
            Self::Code(block) => Some(block),
        }
    }

    pub(crate) fn as_any(self) -> AnyNodeId {
        match self {
            Self::Item(id) => id.into(),
            Self::Code(block) => block.owner.into(),
        }
    }
}

/// Bytes from the start of the item that has the code, so that an edit further up in the file changes none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyPlace {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum UseKind {
    /// `helper(1)`, also for `Lamp(1)`, which rustc sees as a call too.
    Call,
    /// `helper` without a call, or a const, static, or struct or variant without fields.
    Value,
    /// `Lamp { .. }`
    Literal,
    Pattern,
    /// `x.glow()`
    MethodCall,
    /// `name!(..)`, which is not expanded in code.
    MacroCall,
    /// `a + b`, `x?`, `for` and the like, which can call an item of a trait of `std`.
    Operator,
    /// A `*` that the compiler adds, and that calls a `deref`: `&string` for a `&str`, or `x.f` with the field behind it.
    Deref,
    /// A value that the code can drop, by how it is written: whether it was moved away before is not looked at. So nothing of
    /// this is certain to run here.
    Drop,
    /// A type or trait that is written in the code.
    Type,
    /// The type or trait that an `impl` in the code is for. It can run wherever that is used.
    Impl,
}

impl UseKind {
    pub const ALL: [Self; 11] = [
        Self::Call,
        Self::Value,
        Self::Literal,
        Self::Pattern,
        Self::MethodCall,
        Self::MacroCall,
        Self::Operator,
        Self::Deref,
        Self::Drop,
        Self::Type,
        Self::Impl,
    ];

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Call => "Call",
            Self::Value => "Value",
            Self::Literal => "Literal",
            Self::Pattern => "Pattern",
            Self::MethodCall => "MethodCall",
            Self::MacroCall => "MacroCall",
            Self::Operator => "Operator",
            Self::Deref => "Deref",
            Self::Drop => "Drop",
            Self::Type => "Type",
            Self::Impl => "Impl",
        }
    }
}
