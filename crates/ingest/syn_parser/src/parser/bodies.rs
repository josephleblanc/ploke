//! What the code of a function, or the value of a const or static, names.
//!
//! Read while the file is parsed, since the graph keeps the code only as text. What a name leads to is worked out later,
//! in `resolve`, when all files are known. Here only the scopes inside the code count, which rustc calls ribs: a `let`, a
//! parameter, a closure, an arm, an item or a `use` in a block. A name that is surely a local one is not kept.

use std::ops::Range;

use ploke_mbe::Piece;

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
}

impl UseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Call => "Call",
            Self::Value => "Value",
            Self::Literal => "Literal",
            Self::Pattern => "Pattern",
            Self::MethodCall => "MethodCall",
            Self::MacroCall => "MacroCall",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStart {
    /// `a::b`, `::a::b` with an empty first name, and `<Lamp>::new`, which means the same as `Lamp::new`.
    Names,
    /// `<T as Tr>::f`, as `Tr::f`.
    OfTrait,
    /// `<[u8]>::len`: the names are those after the type.
    OfType,
    /// A call of what a value holds: `run()` for a parameter `run`, or `(self.run)()` with the name of the field. Without a
    /// name for `make()()`.
    OfValue,
}

/// A name in the code that may lead to an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyUse {
    pub place: BodyPlace,
    pub kind: UseKind,
    pub start: PathStart,
    /// See [`Body::path`].
    pub(crate) names: Range<u32>,
    pub(crate) wanted: Wanted,
    pub(crate) scope: usize,
    /// The local name that is meant if no scope further in has an item of this name.
    pub(crate) local: Option<LocalName>,
}

/// What the last name of a path has to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wanted {
    Value,
    /// As in `Lamp { .. }`.
    Type,
    /// `OFF` as a pattern, which makes a local name if there is no constant of this name.
    Constant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LocalName {
    pub(crate) scope: usize,
    /// The pattern, by its number in `uses`, if it makes a name only when there is no constant of this name.
    pub(crate) pattern: Option<usize>,
}

/// A scope inside the code. The first is that of the owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BodyScope {
    pub(crate) around: Option<usize>,
    /// Items of a block, by name. The graph has no nodes for them.
    pub(crate) items: Vec<(String, ItemNames)>,
    pub(crate) imports: Vec<BodyImport>,
    /// The generic parameters of a function in the code.
    pub(crate) params: Vec<String>,
    /// Whether `Self` is that of an impl or trait in the code.
    pub(crate) has_self: bool,
}

/// The namespaces that an item is in, except that of macros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemNames {
    pub(crate) types: bool,
    pub(crate) values: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BodyImport {
    pub(crate) path: Vec<String>,
    /// The name that it makes. `None` for `*`, and an empty text for `as _`.
    pub(crate) name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Body {
    pub owner: BodyOwnerId,
    pub uses: Vec<BodyUse>,
    /// The names in the paths of `uses`. Each path is a part of the list, which more than one can share.
    pub(crate) names: Vec<String>,
    pub(crate) scopes: Vec<BodyScope>,
    /// Whether the value is a block, whose items are in the graph.
    pub(crate) has_block: bool,
    /// Code of edition 2015 that `syn` 2 cannot read.
    pub is_unread: bool,
}

impl Body {
    /// The path of one of `uses`, as written.
    pub fn path(&self, one: &BodyUse) -> &[String] {
        &self.names[one.names.start as usize..one.names.end as usize]
    }

    /// For code that cannot be read, or whose places are not known.
    pub(crate) fn unread(owner: BodyOwnerId) -> Self {
        Self {
            is_unread: true,
            ..Self::new(owner)
        }
    }

    pub(crate) fn new(owner: BodyOwnerId) -> Self {
        Self {
            owner,
            uses: Vec::new(),
            names: Vec::new(),
            scopes: vec![BodyScope::default()],
            has_block: false,
            is_unread: false,
        }
    }

    /// The places in the file, for code that a macro call has word for word. `made` and `file` are where the owner
    /// starts in what the call made and in the file.
    pub(crate) fn move_to_file(&mut self, made: usize, file: usize, words: &[Piece]) {
        for one in &mut self.uses {
            let place = one.place;
            let (start, end) = (place.start as usize + made, place.end as usize + made);
            let first = words.binary_search_by_key(&start, |word| word.made.start);
            let last = words.binary_search_by_key(&end, |word| word.made.end);
            let (first, last) = first.ok().zip(last.ok()).expect("a name is whole words");
            one.place = BodyPlace {
                start: (words[first].file.start - file) as u32,
                end: (words[last].file.end - file) as u32,
            };
        }
    }
}
