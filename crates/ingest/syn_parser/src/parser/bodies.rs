//! What has code, where something stands in it, and how it is used there. The code itself is in [`super::code`].

use super::nodes::{
    AnyNodeId, AssocConstNodeId, ConstNodeId, FunctionNodeId, MacroNodeId, MethodNodeId,
    StaticNodeId,
};

/// What has code of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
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
