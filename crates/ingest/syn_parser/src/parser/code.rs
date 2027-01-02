//! The code of a function, or the value of a const or static, as a tree: `design-call-graph.md`.
//!
//! It is made while the file is parsed ([`lower`]), since the graph keeps the code only as text, and says what is written:
//! no name is looked up, and nothing is left out. What cannot be read is there as `Unread`. The parts refer to each other
//! by ID, as in `hir_def::expr_store` of rust-analyzer.
//!
//! Items, types and code are three worlds of IDs: no ID here is a `NodeId` or `TypeId`. Only the lowering can make one, when
//! it has seen that syntax, so a [`MethodCallId`] is proof of a method call. How they are made is in [`ids`] alone.
//!
//! Each walk over the tree is a `match` without a last arm for the rest, so that a new kind cannot be forgotten.

#[cfg(test)]
mod every_token;
mod ids;
pub(crate) mod lower;

use std::ops::Index;

pub use ploke_mbe::BuiltValue;
use ploke_mbe::{Edition, Piece};

use super::bodies::{BodyOwnerId, BodyPlace};
use super::nodes::MacroNodeId;
pub use ids::{
    BlockId, CallId, ExprId, ForId, LocalId, MacroCallId, MacroRulesId, MethodCallId, Name,
    OperatorId, Part, PatId, PathId, TypeRefId,
};

/// All code that can run other code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CallSiteId {
    Call(CallId),
    Method(MethodCallId),
    Operator(OperatorId),
    For(ForId),
    Macro(MacroCallId),
}

/// All parts of one kind in the code of one owner, in the order of the text. What macro calls have made comes last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List<I, T, P = ()> {
    ids: Vec<I>,
    all: Vec<T>,
    places: Vec<P>,
    /// The numbers of the parts, by their IDs. Empty until all parts are there.
    order: Box<[u32]>,
}

impl<I, T, P> Default for List<I, T, P> {
    fn default() -> Self {
        Self {
            ids: Vec::new(),
            all: Vec::new(),
            places: Vec::new(),
            order: Box::default(),
        }
    }
}

impl<I: Copy + Ord, T, P> List<I, T, P> {
    fn push(&mut self, id: I, one: T, place: P) {
        self.ids.push(id);
        self.all.push(one);
        self.places.push(place);
    }

    fn finish(&mut self) {
        self.ids.shrink_to_fit();
        self.all.shrink_to_fit();
        self.places.shrink_to_fit();
        let count = u32::try_from(self.ids.len()).expect("code has fewer than 2^32 parts");
        self.order = (0..count).collect();
        self.order.sort_unstable_by_key(|&at| self.ids[at as usize]);
        let mut pairs = self.order.windows(2);
        let is_unique = pairs.all(|two| self.ids[two[0] as usize] != self.ids[two[1] as usize]);
        assert!(is_unique, "two parts of a body have one ID");
    }

    fn find(&self, id: I) -> Option<usize> {
        let by_id = |&at: &u32| self.ids[at as usize].cmp(&id);
        let found = self.order.binary_search_by(by_id).ok()?;
        Some(self.order[found] as usize)
    }

    pub fn iter(&self) -> impl Iterator<Item = (I, &T)> {
        self.ids.iter().copied().zip(&self.all)
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

/// The code of one owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub owner: BodyOwnerId,
    /// The parameters of the function. Their types are in the graph.
    pub params: Box<[Param]>,
    pub root: Root,
    /// Of `default fn` in an impl: an impl for fewer types can have another one in its place. Read by `syn` 2 only.
    pub is_default: bool,
    /// What is written in a way that `syn` does not read, wherever it stands. It can name and run anything.
    pub unread: Vec<BodyPlace>,
    /// All attributes in the code but comments, also in code that a `cfg` leaves out.
    pub attributes: Vec<Attribute>,
    /// What a `cfg` leaves out of the build that is read. Another build can have it.
    pub left_out: Vec<LeftOut>,
    /// Where a `cfg` stands under which only one of two builds has something: the normal one, or that of the unit tests. The
    /// tree has the code of both, so nothing that a name or a type in it leads to is all.
    pub in_one: Vec<BodyPlace>,
    pub exprs: List<ExprId, Expr, ExprPlace>,
    pub pats: List<PatId, Pat, BodyPlace>,
    pub locals: List<LocalId, Local>,
    pub types: List<TypeRefId, TypeRef>,
    pub blocks: List<BlockId, Block, BodyPlace>,
    pub paths: List<PathId, Path, BodyPlace>,
    pub calls: List<CallId, Call>,
    pub method_calls: List<MethodCallId, MethodCall>,
    pub operators: List<OperatorId, Operator>,
    pub loops: List<ForId, For>,
    pub macro_calls: List<MacroCallId, MacroCall, BodyPlace>,
    pub macro_rules: List<MacroRulesId, MacroRules>,
    names: List<Name, Box<str>>,
    /// The local names and labels that macros have made. Each has the text of the one that it hides from.
    hidden: List<Name, Hidden>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    Code(ExprId),
    /// The value is a block, and the items in it are in the graph, with code of their own. They are not in the tree.
    ItemsInGraph(ExprId),
    /// The code cannot be read, or its places are not known.
    Unread,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub place: BodyPlace,
    /// `a::b`
    pub path: Box<str>,
    /// It can change the code in a way that is not in the tree: a macro, one of nightly Rust, or one that nothing here knows.
    pub is_open: bool,
    /// It calls a macro, a derive too, that can make an impl beside what it stands on, for any type: for rustc the impl counts in
    /// the whole crate. What is known of the macro is no such call.
    pub can_make_impl: bool,
    /// It can make a trait beside what it stands on, or give a trait there more items. Code in the same block sees that, and
    /// nobody else does.
    pub can_make_trait: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// Of its first `cfg`.
    pub place: BodyPlace,
    /// What stands in each `cfg(..)`. All have to hold.
    pub conditions: Box<[Box<str>]>,
}

impl Code {
    /// For code that cannot be read, or whose places are not known.
    pub(crate) fn unread(owner: BodyOwnerId) -> Self {
        Self {
            owner,
            params: Box::default(),
            root: Root::Unread,
            is_default: false,
            unread: Vec::new(),
            attributes: Vec::new(),
            left_out: Vec::new(),
            in_one: Vec::new(),
            exprs: List::default(),
            pats: List::default(),
            locals: List::default(),
            types: List::default(),
            blocks: List::default(),
            paths: List::default(),
            calls: List::default(),
            method_calls: List::default(),
            operators: List::default(),
            loops: List::default(),
            macro_calls: List::default(),
            macro_rules: List::default(),
            names: List::default(),
            hidden: List::default(),
        }
    }

    /// `None` for an ID of other code, also of this body before an edit. Where the part has to be there, `code[id]` says so.
    pub fn get<I: Part>(&self, id: I) -> Option<&I::Of> {
        let list = I::list(self);
        list.find(id).map(|at| &list.all[at])
    }

    /// The place of the part among all of its kind, for tables beside the tree.
    pub fn number_of<I: Part>(&self, id: I) -> usize {
        let at = I::list(self).find(id);
        at.unwrap_or_else(|| self.has_no(id))
    }

    pub fn place_of<I: Part>(&self, id: I) -> I::Place {
        let list = I::list(self);
        let at = list.find(id);
        list.places[at.unwrap_or_else(|| self.has_no(id))]
    }

    #[cold]
    #[inline(never)]
    fn has_no<I: Part>(&self, id: I) -> ! {
        panic!("{id:?} is not in the code of {:?}", self.owner)
    }

    pub fn text(&self, name: Name) -> &str {
        &self[name]
    }

    /// `None` for a name that is written in this code, or that anyone can see.
    pub fn hidden(&self, name: Name) -> Option<&Hidden> {
        self.hidden.find(name).map(|at| &self.hidden.all[at])
    }

    /// The word or sign that says what the expression does: the path of a name, `name` in `x.name()`, the `(` of a call,
    /// or an operator.
    pub fn sign(&self, id: ExprId) -> BodyPlace {
        self.place_of(id).sign
    }

    /// All of the expression, as rustc has it: with the parentheses around it.
    pub fn whole(&self, id: ExprId) -> BodyPlace {
        self.place_of(id).whole
    }
}

impl<I: Part> Index<I> for Code {
    type Output = I::Of;
    fn index(&self, id: I) -> &I::Of {
        self.get(id).unwrap_or_else(|| self.has_no(id))
    }
}

/// See [`Code::sign`] and [`Code::whole`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExprPlace {
    pub sign: BodyPlace,
    pub whole: BodyPlace,
}

/// `a::b::<T>`, `::a::b`, `<Lamp>::new` or `<Lamp as Shape>::new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub start: PathStart,
    pub names: Box<[Name]>,
    /// The number of a name, and what stands in `<..>` after it.
    pub args: Option<Box<[(u32, Args)]>>,
    /// Whether a lifetime is written in one of these, as in `Shelf::<'static>`.
    pub has_lifetime: bool,
}

/// The word in front of a path that starts with `$crate`, in each list of names. The library of that package comes after it.
pub const DOLLAR_CRATE: &str = "$crate";
/// The words of [`Front::Root`], [`Front::Packages`] and [`Front::Scope`]. No name can be one of these.
const ROOT: &str = "$root";
const PACKAGES: &str = "$packages";
const SCOPE: &str = "$scope";

/// What stands in front of the first name of a path.
///
/// Where `::a`, and `a` in a `use`, start to be looked up depends on the edition of the `::`, or of the `a` if there is none
/// (`build_reduced_graph_for_use_tree` and `resolve_path_with_ribs` in `rustc_resolve`). That is the edition of who wrote it. If
/// a macro did, of a package whose edition says another thing than that of the package where the path stands, one of the last
/// three is in front. So [`Self::Nothing`] and [`Self::Colons`] always mean what they mean in the edition of this package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Front {
    /// `a::b`, and `$crate::b` of the crate where it stands, which is `crate::b`.
    Nothing,
    /// `::a::b`, with an empty word.
    Colons,
    /// `$crate::b` of another crate, with [`DOLLAR_CRATE`] and the name of its library. That is the library whatever else has
    /// this name here: a module, a glob import, or `extern crate other as a;` (`resolve_crate_root` in
    /// `rustc_resolve/src/lib.rs`).
    Crate,
    /// `::a::b` or `use a::b;` of edition 2015 in a later package: the root of this package, and then the packages.
    Root,
    /// `::a::b` of a later edition in a package of 2015: only packages.
    Packages,
    /// `use a::b;` of a later edition in a package of 2015: what the place of the `use` has in scope.
    Scope,
}

/// What is known of the token with which a path starts: its `::`, or the first name of a `use` without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FirstToken {
    /// Whether it is a `$crate` of another crate, or of this one. Its text is `::` and the name of the library, or `crate`
    /// (`Tokens::with_crate_names`).
    pub(crate) is_crate: bool,
    /// Whether who wrote it has edition 2015.
    pub(crate) is_2015: bool,
    /// Whether the package has it where the path stands.
    pub(crate) in_2015: bool,
}

/// Where the first name of a path is looked up, if it is not `crate`, `self` or `super`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Begin {
    /// What is in scope where the path stands.
    Scope,
    /// The root of the package, and nothing else: another package has a name there by `extern crate`.
    Root,
    /// The root of the package, and then the packages.
    RootAndPackages,
    Packages,
    /// The package with the library of this name.
    Crate,
}

impl Front {
    /// Of a path whose text has a `::` in front, if there is one.
    pub(crate) fn read(colons: Option<FirstToken>) -> Self {
        let Some(FirstToken {
            is_crate,
            is_2015,
            in_2015,
        }) = colons
        else {
            return Self::Nothing;
        };
        match (is_crate, is_2015, in_2015) {
            (true, _, _) => Self::Crate,
            (false, true, false) => Self::Root,
            (false, false, true) => Self::Packages,
            (false, true, true) | (false, false, false) => Self::Colons,
        }
    }

    /// The same for a `use` without `::`, or for a part of `use {$crate::a, b::c}`, where the text has the name of the library
    /// alone: `syn` takes no `::` there.
    pub(crate) fn read_in_use(first: &str, token: FirstToken) -> Self {
        if is_path_word(first) {
            return Self::Nothing;
        }
        let FirstToken {
            is_crate,
            is_2015,
            in_2015,
        } = token;
        match (is_crate, is_2015, in_2015) {
            (true, _, _) => Self::Crate,
            (false, true, false) => Self::Root,
            (false, false, true) => Self::Scope,
            (false, true, true) | (false, false, false) => Self::Nothing,
        }
    }

    /// `in_2015`: whether the package has edition 2015.
    pub(crate) fn begin(self, is_use: bool, in_2015: bool) -> Begin {
        match self {
            Self::Nothing if is_use && in_2015 => Begin::Root,
            Self::Nothing | Self::Scope => Begin::Scope,
            Self::Colons if in_2015 => Begin::Root,
            Self::Colons | Self::Packages => Begin::Packages,
            Self::Root => Begin::RootAndPackages,
            Self::Crate => Begin::Crate,
        }
    }

    /// What the path of a `use` whose first name is `first` has in front if it stands in code without the `use`.
    pub(crate) fn outside_of_use(self, first: Option<&str>, in_2015: bool) -> Self {
        match self {
            Self::Nothing if in_2015 && !first.is_some_and(is_path_word) => Self::Colons,
            Self::Scope => Self::Nothing,
            Self::Nothing | Self::Colons | Self::Crate | Self::Root | Self::Packages => self,
        }
    }

    /// And the names behind it.
    pub fn of(path: &[String]) -> (Self, &[String]) {
        let front = path
            .first()
            .map_or(Self::Nothing, |first| Self::of_word(first));
        match front {
            Self::Nothing => (front, path),
            _ => (front, &path[1..]),
        }
    }

    /// [`Self::Nothing`] for a name.
    pub fn of_word(word: &str) -> Self {
        match word {
            "" => Self::Colons,
            DOLLAR_CRATE => Self::Crate,
            ROOT => Self::Root,
            PACKAGES => Self::Packages,
            SCOPE => Self::Scope,
            _ => Self::Nothing,
        }
    }

    pub fn word(self) -> Option<&'static str> {
        match self {
            Self::Nothing => None,
            Self::Colons => Some(""),
            Self::Crate => Some(DOLLAR_CRATE),
            Self::Root => Some(ROOT),
            Self::Packages => Some(PACKAGES),
            Self::Scope => Some(SCOPE),
        }
    }

    /// The start of a list of names.
    pub fn words(self) -> Vec<String> {
        self.word().into_iter().map(str::to_string).collect()
    }
}

/// Whether a path that starts with this word starts in a module of its package, in each edition.
pub(crate) fn is_path_word(name: &str) -> bool {
    matches!(name, "crate" | "self" | "super")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStart {
    /// No type is in front.
    Names(Front),
    /// `<[u8]>::len`
    Type(TypeRefId),
    /// `<Lamp as a::Shape>::new`, where the first `names` are the path of the trait, with this in front.
    Trait {
        of: TypeRefId,
        front: Front,
        names: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub callee: ExprId,
    pub args: Box<[ExprId]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodCall {
    pub of: ExprId,
    pub name: Name,
    /// Of whoever has written `name`, if that is a macro. `None`: the edition of the target.
    pub edition: Option<Edition>,
    pub types: Option<Box<[Arg]>>,
    /// Whether a lifetime is written there.
    pub has_lifetime: bool,
    pub args: Box<[ExprId]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Operator {
    pub kind: OperatorKind,
    pub of: ExprId,
    /// The right side, or the index.
    pub other: Option<ExprId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct For {
    pub label: Option<Name>,
    pub pat: PatId,
    pub over: ExprId,
    pub body: ExprId,
}

/// The names it takes from around it are those of its paths that lead to a local name outside of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closure {
    pub params: Box<[Param]>,
    pub output: Option<TypeRefId>,
    pub is_async: bool,
    pub is_move: bool,
    pub body: ExprId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacroCall {
    pub path: PathId,
    /// Whether `impl` or another call stands in the brackets. If not, a macro that makes no impl itself passes none on.
    pub has_impl: bool,
    pub made: Expanded,
}

/// What a macro call became. Its parts have IDs that are made from the one of the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expanded {
    Expr(ExprId),
    Pat(PatId),
    Type(TypeRefId),
    /// They stand in the block, right after the call. Its items and imports are among those of the block.
    Statements,
    /// It is not expanded, so it can do anything.
    Not(NotExpanded),
}

/// Why a macro call in code is not expanded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NotExpanded {
    /// No target of the package leads to the code, or it is not known which macros hold there.
    NotReached,
    /// No macro of this name is known.
    NotFound,
    /// Something here can give the name another meaning, or targets differ in it.
    Unsure,
    /// The package of the macro is not on disk or cannot be read.
    Package,
    /// A `use` says the name and can bring a macro that nobody has read, which goes before all that is further out.
    BehindUse,
    /// The build can have another version of the package.
    VersionGuess,
    /// Only running it would tell, which ploke never does.
    Procedural,
    /// A macro of the standard library whose rules are not known, or not for this toolchain. It only passes on what stands in
    /// its brackets.
    Standard,
    /// `include!`: what it makes stands in another file.
    Include,
    /// The definition cannot be read.
    Definition,
    /// The call does not fit the macro.
    Call,
    /// What it makes cannot be read as what stands here.
    Result,
    /// It makes too much, or calls itself too often.
    TooLarge,
}

/// A `macro_rules!` in the code. It holds from its statement on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacroRules {
    pub name: Name,
}

/// Whose word a name is that a macro of the code around has made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidden {
    /// `None` for a macro that stands outside of this code: nothing around the call can be meant.
    pub definition: Option<MacroRulesId>,
    /// The macro outside of this code, if it is one of the package.
    pub home: Option<MacroNodeId>,
    /// The name as it stands in the definition. There it can mean what holds at that place.
    pub inside: Name,
}

/// The arguments of a name in a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args {
    Angles(Box<[Arg]>),
    /// `Fn(A) -> B`
    Function {
        params: Box<[TypeRefId]>,
        output: Option<TypeRefId>,
        /// Whether a lifetime in it has a name.
        has_names: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arg {
    /// Also a constant that is a single name, which only the lookup can tell from a type.
    Type(TypeRefId),
    Const(ExprId),
    /// `Item = u8`
    IsType(Name, TypeRefId),
    /// `LEN = 1`
    IsConst(Name, ExprId),
    /// `Item: Shape`
    Has(Name, Box<[PathId]>),
    Unread,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Path(PathId),
    Literal(Literal),
    Block(BlockKind, BlockId),
    If {
        condition: ExprId,
        then: ExprId,
        other: Option<ExprId>,
    },
    /// `let Some(x) = y` in a condition.
    Let {
        pat: PatId,
        value: ExprId,
    },
    Loop {
        label: Option<Name>,
        body: ExprId,
    },
    While {
        label: Option<Name>,
        condition: ExprId,
        body: ExprId,
    },
    For(ForId),
    Match {
        of: ExprId,
        arms: Box<[Arm]>,
    },
    Call(CallId),
    MethodCall(MethodCallId),
    Operator(OperatorId),
    /// `&&` and `||`, which are part of the language and call nothing.
    Lazy(LazyOp, ExprId, ExprId),
    /// `Lamp { on: true, ..rest }`
    Struct {
        path: PathId,
        fields: Box<[(Name, ExprId)]>,
        rest: Option<ExprId>,
    },
    /// `of.name`, also `of.0`.
    Field {
        of: ExprId,
        name: Name,
    },
    Assign {
        to: ExprId,
        value: ExprId,
    },
    Ref {
        is_mut: bool,
        is_raw: bool,
        of: ExprId,
    },
    Cast {
        of: ExprId,
        to: TypeRefId,
    },
    Closure(Box<Closure>),
    Tuple(Box<[ExprId]>),
    Array(Box<[ExprId]>),
    /// `[value; len]`
    Repeat {
        value: ExprId,
        len: ExprId,
    },
    Range {
        start: Option<ExprId>,
        end: Option<ExprId>,
        has_end: bool,
    },
    Return(Option<ExprId>),
    Break {
        label: Option<Name>,
        value: Option<ExprId>,
    },
    Continue {
        label: Option<Name>,
    },
    Yield(Option<ExprId>),
    Macro(MacroCallId),
    /// `_`
    Underscore,
    /// Syntax that `syn` does not read.
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LazyOp {
    And,
    Or,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Plain,
    Labeled(Name),
    Unsafe,
    Async { is_move: bool },
    Const,
    Try,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorKind {
    Deref,
    Not,
    Neg,
    Index,
    /// `x?`
    Try,
    Await,
    Math(MathOp),
    /// `a += b`
    MathAssign(MathOp),
    /// `==`, or `!=` for `false`.
    Equal(bool),
    /// `<`, `<=`, `>` and `>=`.
    Order(OrderOp),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MathOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitXor,
    BitAnd,
    BitOr,
    Shl,
    Shr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderOp {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Literal {
    Text(Name),
    /// How many.
    Bytes(usize),
    CText,
    Byte(u8),
    Char(char),
    /// `0x10u8` has the digits `16`.
    Int {
        digits: Name,
        suffix: Option<Name>,
    },
    Float {
        digits: Name,
        suffix: Option<Name>,
    },
    Bool(bool),
    /// `line!()` or `env!(..)`. What it is, depends on the place or the build.
    Built(BuiltValue),
    Unread,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arm {
    pub pat: PatId,
    pub guard: Option<ExprId>,
    pub body: ExprId,
}

/// A parameter of a function or closure. `self` is a local name like the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Param {
    pub pat: PatId,
    pub ty: Option<TypeRefId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pat {
    /// `ref mut x @ inner`. A plain `X` can mean a constant instead, which only the lookup can tell.
    Bind {
        local: LocalId,
        is_plain: bool,
        inner: Option<PatId>,
    },
    Path(PathId),
    /// `Some(x)`
    TupleStruct(PathId, Box<[PatId]>),
    Struct(PathId, Box<[(Name, PatId)]>),
    Tuple(Box<[PatId]>),
    Slice(Box<[PatId]>),
    Or(Box<[PatId]>),
    Ref(PatId),
    /// A literal or a block `const { .. }`.
    Value(ExprId),
    Range {
        start: Option<ExprId>,
        end: Option<ExprId>,
        has_end: bool,
    },
    Typed(PatId, TypeRefId),
    /// `_`
    Wild,
    /// `..`
    Rest,
    Macro(MacroCallId),
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Local {
    pub name: Name,
    pub is_ref: bool,
    pub is_mut: bool,
    pub from: Origin,
}

/// Where the value comes from that a pattern takes apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// A parameter of a function or closure.
    Param,
    /// All of this value: `let`, `match`, `if let`.
    Value(ExprId),
    /// Each part of this one: `for`.
    PartOf(ExprId),
    /// `let x;`
    Later,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRef {
    Path(PathId),
    Ref {
        is_mut: bool,
        of: TypeRefId,
        /// Without the `'`. `None` for `&'_ u8` too.
        lifetime: Option<Name>,
    },
    Pointer {
        is_mut: bool,
        of: TypeRefId,
    },
    Tuple(Box<[TypeRefId]>),
    Slice(TypeRefId),
    Array {
        of: TypeRefId,
        len: ExprId,
    },
    Function {
        params: Box<[TypeRefId]>,
        output: Option<TypeRefId>,
        kind: PointerKind,
    },
    /// The traits, without lifetimes.
    Dyn(Box<[PathId]>),
    Impl(Box<[PathId]>),
    Never,
    /// `_`
    Infer,
    Macro(MacroCallId),
    Unread,
}

/// What `unsafe extern "C" fn(&'a u8, ...)` says besides the types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointerKind {
    pub is_unsafe: bool,
    pub is_variadic: bool,
    /// `C` also for a plain `extern`.
    pub abi: Option<Name>,
    /// Whether a lifetime in it has a name.
    pub has_names: bool,
}

/// The inside of `{ .. }`. Its items and imports hold in all of it, as in a small module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub items: Box<[Item]>,
    pub imports: Box<[Import]>,
    pub statements: Box<[Statement]>,
    /// The words in macro calls and macros here that can make items: any of them can be the name of one.
    pub made_names: Box<[Name]>,
    /// See [`super::bodies::BlockKey`]. `None` if no item here or deeper is in the graph.
    pub number: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Statement {
    Let {
        pat: PatId,
        ty: Option<TypeRefId>,
        value: Option<ExprId>,
        /// `else { .. }`
        other: Option<ExprId>,
    },
    Expr {
        code: ExprId,
        end: StatementEnd,
    },
    /// `macro_rules! name { .. }`
    Macro(MacroRulesId),
}

/// How an expression ends that is a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementEnd {
    /// The last one, without a `;`: the value of the block.
    Value,
    /// Something comes after it without a `;`: `if a { b(); }`. rustc takes only `()` there.
    Block,
    Semicolon,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub front: Front,
    pub path: Box<[Name]>,
    pub brings: Brings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brings {
    /// The last name of the path, or the one after `as`.
    Name(Name),
    /// The same for `a::{self}`, `a::self` and `a::{self as b}`, which bring the module or type `a` and no function or macro of
    /// that name. The path ends with `a`.
    OnlyType(Name),
    /// `as _`
    Nameless,
    /// `*`
    All,
}

impl Brings {
    /// The one name that it brings, in any namespace.
    pub fn name(self) -> Option<Name> {
        match self {
            Self::Name(name) | Self::OnlyType(name) => Some(name),
            Self::Nameless | Self::All => None,
        }
    }
}

/// An item in the code. But for [`ItemKind::InGraph`] there is no node for it, and its code counts for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: Option<Name>,
    /// Each adds an impl.
    pub derives: Box<[PathId]>,
    pub generics: Generics,
    pub kind: ItemKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    Function(Function),
    /// A const or static.
    Value {
        ty: TypeRefId,
        value: Option<ExprId>,
    },
    /// `is_value`: `struct Lamp;` and `struct Lamp(u8);`, whose name is also a value.
    Struct {
        fields: Box<[Field]>,
        is_value: bool,
    },
    Enum(Box<[Variant]>),
    Union(Box<[Field]>),
    /// A type alias, also in a trait or impl, where it can have no type.
    Type {
        ty: Option<TypeRefId>,
    },
    Trait {
        above: Box<[PathId]>,
        items: Box<[Item]>,
    },
    Impl {
        of_trait: Option<PathId>,
        of: TypeRefId,
        items: Box<[Item]>,
    },
    /// `extern crate a as b`
    ExternCrate {
        path: Name,
    },
    /// The names in `extern { .. }`. `None` for an item that `syn` does not read.
    Foreign(Box<[Option<Name>]>),
    /// `mod m { .. }`. It sees no name of the code around it.
    Module(BlockId),
    /// It has a node, which has all else: the one of this name in the block. Whether its name is that of a type, and whether
    /// it is that of a value.
    InGraph {
        is_type: bool,
        is_value: bool,
    },
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    /// `0` for the first one of `Lamp(u8)`.
    pub name: Name,
    pub ty: TypeRefId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub name: Name,
    pub fields: Box<[Field]>,
    /// As for a struct.
    pub is_value: bool,
    /// `1` in `A = 1`.
    pub value: Option<ExprId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
    pub is_async: bool,
    pub is_unsafe: bool,
    pub params: Box<[Param]>,
    pub output: Option<TypeRefId>,
    pub body: Option<ExprId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Generics {
    /// Types and constants.
    pub params: Box<[Name]>,
    /// What stands before each `:`, and one of the traits after it.
    pub bounds: Box<[(TypeRefId, PathId)]>,
    /// The same with no trait after it: `T: 'static`.
    pub without_traits: Box<[TypeRefId]>,
}

impl Code {
    /// The places in the file, for code that a macro call has word for word. `made` and `file` are where the owner
    /// starts in what the call made and in the file.
    pub(crate) fn move_to_file(&mut self, made: usize, file: usize, words: &[Piece]) {
        // Not always the start of a word: `&&x` is one word and two expressions
        let moved = |byte: usize, word: &Piece| {
            assert!(word.made.start <= byte && byte <= word.made.end);
            (word.file.start + (byte - word.made.start) - file) as u32
        };
        self.move_places(&Counts::default(), |place| {
            let (start, end) = (place.start as usize + made, place.end as usize + made);
            if start == end {
                return place;
            }
            let first = words.partition_point(|word| word.made.end <= start);
            let last = words.partition_point(|word| word.made.end < end);
            BodyPlace {
                start: moved(start, &words[first]),
                end: moved(end, &words[last]),
            }
        });
    }

    fn counts(&self) -> Counts {
        Counts {
            unread: self.unread.len(),
            attributes: self.attributes.len(),
            left_out: self.left_out.len(),
            in_one: self.in_one.len(),
            exprs: self.exprs.len(),
            pats: self.pats.len(),
            blocks: self.blocks.len(),
            paths: self.paths.len(),
            macro_calls: self.macro_calls.len(),
        }
    }

    /// Moves the places of all parts after the first ones.
    fn move_places(&mut self, first: &Counts, moved: impl Fn(BodyPlace) -> BodyPlace) {
        let Self {
            owner: _,
            params: _,
            root: _,
            is_default: _,
            unread,
            attributes,
            left_out,
            in_one,
            exprs,
            pats,
            locals: _,
            types: _,
            blocks,
            paths,
            calls: _,
            method_calls: _,
            operators: _,
            loops: _,
            macro_calls,
            macro_rules: _,
            names: _,
            hidden: _,
        } = self;
        let places = [
            &mut unread[first.unread..],
            &mut in_one[first.in_one..],
            &mut pats.places[first.pats..],
            &mut blocks.places[first.blocks..],
            &mut paths.places[first.paths..],
            &mut macro_calls.places[first.macro_calls..],
        ];
        let attributes = attributes[first.attributes..].iter_mut();
        let left_out = left_out[first.left_out..].iter_mut();
        let places = places.into_iter().flatten();
        let places = places.chain(attributes.map(|one| &mut one.place));
        for place in places.chain(left_out.map(|one| &mut one.place)) {
            *place = moved(*place);
        }
        for place in &mut exprs.places[first.exprs..] {
            *place = ExprPlace {
                sign: moved(place.sign),
                whole: moved(place.whole),
            };
        }
    }
}

/// How many parts with a place some code has.
#[derive(Default)]
struct Counts {
    unread: usize,
    attributes: usize,
    left_out: usize,
    in_one: usize,
    exprs: usize,
    pats: usize,
    blocks: usize,
    paths: usize,
    macro_calls: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rule 4 of `design-names.md`: the edition of the token says where a path starts (`resolve_path_with_ribs` and
    /// `build_reduced_graph_for_use_tree` in `rustc_resolve`), and the package gives what "its root" is.
    #[test]
    fn a_path_starts_as_the_edition_of_its_first_token_says() {
        for (is_2015, in_2015) in [(true, true), (true, false), (false, true), (false, false)] {
            let token = FirstToken {
                is_crate: false,
                is_2015,
                in_2015,
            };
            let colons = Front::read(Some(token));
            let wanted = match (is_2015, in_2015) {
                (true, true) => Begin::Root,
                (true, false) => Begin::RootAndPackages,
                (false, _) => Begin::Packages,
            };
            for is_use in [false, true] {
                assert_eq!(colons.begin(is_use, in_2015), wanted, "{token:?}");
                assert_eq!(Front::Nothing.begin(false, in_2015), Begin::Scope);
            }
            let in_use = Front::read_in_use("a", token);
            let wanted = match (is_2015, in_2015) {
                (true, true) => Begin::Root,
                (true, false) => Begin::RootAndPackages,
                (false, _) => Begin::Scope,
            };
            assert_eq!(in_use.begin(true, in_2015), wanted, "{token:?}");
            // The same as the path of a name in code.
            let in_code = in_use.outside_of_use(Some("a"), in_2015);
            assert_eq!(in_code.begin(false, in_2015), wanted, "{token:?}");
            // Only what differs from the package has a word of its own.
            let has_word = |front: Front| front.word().is_some_and(|word| !word.is_empty());
            assert_eq!(has_word(colons), is_2015 != in_2015);
            assert_eq!(has_word(in_use), is_2015 != in_2015);
            for keyword in ["crate", "self", "super"] {
                assert_eq!(Front::read_in_use(keyword, token), Front::Nothing);
                let in_code = Front::Nothing.outside_of_use(Some(keyword), in_2015);
                assert_eq!(in_code, Front::Nothing);
            }
            let of_crate = FirstToken {
                is_crate: true,
                ..token
            };
            for front in [
                Front::read(Some(of_crate)),
                Front::read_in_use("a", of_crate),
            ] {
                assert_eq!(front.begin(true, in_2015), Begin::Crate, "{token:?}");
            }
        }
    }

    #[test]
    fn the_word_of_each_front_is_read_again() {
        for front in [
            Front::Nothing,
            Front::Colons,
            Front::Crate,
            Front::Root,
            Front::Packages,
            Front::Scope,
        ] {
            let path = [&front.words()[..], &["a".to_string()]].concat();
            assert_eq!(Front::of(&path), (front, &["a".to_string()][..]));
        }
    }
}
