//! The code of a function, or the value of a const or static, as a tree: `design-call-graph.md`.
//!
//! It is made while the file is parsed ([`lower`]), since the graph keeps the code only as text, and says what is written:
//! no name is looked up, and nothing is left out. What cannot be read is there as `Unread`. The parts refer to each other
//! by number, as in `hir_def::expr_store` of rust-analyzer.
//!
//! Items, types and code are three worlds of IDs: no number here is a `NodeId` or `TypeId`. Only the lowering can make one,
//! when it has seen that syntax, so a [`MethodCallId`] is proof of a method call. A number holds within one tree, and the
//! same source gives the same numbers, so the owner and a number name a piece of code outside of it.
//!
//! Each walk over the tree is a `match` without a last arm for the rest, so that a new kind cannot be forgotten.

pub(crate) mod lower;

use std::marker::PhantomData;
use std::ops::Index;

use ploke_mbe::Piece;

use super::bodies::{BodyOwnerId, BodyPlace};

macro_rules! numbers {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(u32);

        impl Number for $name {
            fn at(self) -> usize {
                self.0 as usize
            }
            fn new(at: usize) -> Self {
                Self(at.try_into().expect("code has fewer than 2^32 parts"))
            }
        }
    )+};
}
numbers!(
    /// An expression.
    ExprId,
    /// A pattern.
    PatId,
    /// A name that a pattern can make, such as `x` in `let x`.
    LocalId,
    /// A type that is written in the code.
    TypeRefId,
    /// The inside of `{ .. }`.
    BlockId,
    /// A word of the code. The same word has the same number.
    Name,
    /// Each place where a path is written: in an expression, a pattern, a type, a bound or a macro call.
    PathId,
    /// `f(..)`
    CallId,
    /// `x.f(..)`
    MethodCallId,
    /// `a + b`, `*x`, `x[i]`, `x?` or `x.await`: a call of a trait of `std` that nobody writes as one.
    OperatorId,
    /// `for x in y { .. }`
    ForId,
    /// `name!(..)`, also in patterns and types.
    MacroCallId,
);

/// All code that can run other code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CallSiteId {
    Call(CallId),
    Method(MethodCallId),
    Operator(OperatorId),
    For(ForId),
    Macro(MacroCallId),
}

/// Private, so that no one else can make a number.
trait Number: Copy {
    fn at(self) -> usize;
    fn new(at: usize) -> Self;
}

/// What the numbers of the type `I` stand for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List<I, T> {
    all: Vec<T>,
    of: PhantomData<I>,
}

impl<I, T> Default for List<I, T> {
    fn default() -> Self {
        Self {
            all: Vec::new(),
            of: PhantomData,
        }
    }
}

#[allow(private_bounds)]
impl<I: Number, T> List<I, T> {
    fn push(&mut self, one: T) -> I {
        self.all.push(one);
        I::new(self.all.len() - 1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (I, &T)> {
        self.all
            .iter()
            .enumerate()
            .map(|(at, one)| (I::new(at), one))
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

#[allow(private_bounds)]
impl<I: Number, T> Index<I> for List<I, T> {
    type Output = T;
    fn index(&self, id: I) -> &T {
        &self.all[id.at()]
    }
}

/// The code of one owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub owner: BodyOwnerId,
    /// The parameters of the function. Their types are in the graph.
    pub params: Box<[Param]>,
    pub root: Root,
    /// What is written in a way that `syn` does not read, wherever it stands. It can name and run anything.
    pub unread: Vec<BodyPlace>,
    pub exprs: List<ExprId, Expr>,
    pub pats: List<PatId, Pat>,
    pub locals: List<LocalId, Local>,
    pub types: List<TypeRefId, TypeRef>,
    pub blocks: List<BlockId, Block>,
    pub paths: List<PathId, Path>,
    pub calls: List<CallId, Call>,
    pub method_calls: List<MethodCallId, MethodCall>,
    pub operators: List<OperatorId, Operator>,
    pub loops: List<ForId, For>,
    pub macro_calls: List<MacroCallId, MacroCall>,
    names: List<Name, Box<str>>,
    expr_places: List<ExprId, ExprPlace>,
    pat_places: List<PatId, BodyPlace>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Root {
    Code(ExprId),
    /// The value is a block, and the items in it are in the graph, with code of their own. They are not in the tree.
    ItemsInGraph(ExprId),
    /// The code cannot be read, or its places are not known.
    Unread,
}

impl Code {
    /// For code that cannot be read, or whose places are not known.
    pub(crate) fn unread(owner: BodyOwnerId) -> Self {
        Self {
            owner,
            params: Box::default(),
            root: Root::Unread,
            unread: Vec::new(),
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
            names: List::default(),
            expr_places: List::default(),
            pat_places: List::default(),
        }
    }

    pub fn text(&self, name: Name) -> &str {
        &self.names[name]
    }

    /// The word or sign that says what the expression does: the path of a name, `name` in `x.name()`, the `(` of a call,
    /// or an operator.
    pub fn sign(&self, id: ExprId) -> BodyPlace {
        self.expr_places[id].sign
    }

    /// All of the expression, as rustc has it: with the parentheses around it.
    pub fn whole(&self, id: ExprId) -> BodyPlace {
        self.expr_places[id].whole
    }

    /// The word or sign of a pattern.
    pub fn place_of(&self, id: PatId) -> BodyPlace {
        self.pat_places[id]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExprPlace {
    sign: BodyPlace,
    whole: BodyPlace,
}

/// `a::b::<T>`, `::a::b`, `<Lamp>::new` or `<Lamp as Shape>::new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Path {
    pub start: PathStart,
    pub names: Box<[Name]>,
    /// The number of a name, and what stands in `<..>` after it.
    pub args: Option<Box<[(u32, Args)]>>,
    pub place: BodyPlace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStart {
    Names,
    /// `::a::b`
    Colons,
    /// `<[u8]>::len`
    Type(TypeRefId),
    /// `<Lamp as a::Shape>::new`, where the first `names` are the path of the trait.
    Trait {
        of: TypeRefId,
        names: u32,
    },
}

/// Each has its own expression in `at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub at: ExprId,
    pub callee: ExprId,
    pub args: Box<[ExprId]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodCall {
    pub at: ExprId,
    pub of: ExprId,
    pub name: Name,
    pub types: Option<Box<[Arg]>>,
    pub args: Box<[ExprId]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Operator {
    pub at: ExprId,
    pub kind: OperatorKind,
    pub of: ExprId,
    /// The right side, or the index.
    pub other: Option<ExprId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct For {
    pub at: ExprId,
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

/// Not expanded yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacroCall {
    pub path: PathId,
    pub place: BodyPlace,
}

/// The arguments of a name in a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args {
    Angles(Box<[Arg]>),
    /// `Fn(A) -> B`
    Function {
        params: Box<[TypeRefId]>,
        output: Option<TypeRefId>,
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
    Lazy(ExprId, ExprId),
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
    Bytes,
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

/// The inside of `{ .. }`. Its items and imports hold in all of it, as in a small module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub items: Box<[Item]>,
    pub imports: Box<[Import]>,
    pub statements: Box<[Statement]>,
    /// The words in macro calls and macros here that can make items: any of them can be the name of one.
    pub made_names: Box<[Name]>,
    /// The `}`, where the values of the block are dropped.
    pub end: BodyPlace,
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
    /// `is_value`: the value of the block, as the last one without `;`.
    Expr { code: ExprId, is_value: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    pub has_colons: bool,
    pub path: Box<[Name]>,
    pub brings: Brings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Brings {
    /// The last name of the path, or the one after `as`.
    Name(Name),
    /// `as _`
    Nameless,
    /// `*`
    All,
}

/// An item in the code. The graph has no node for it, and its code counts for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: Option<Name>,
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
        fields: Box<[TypeRefId]>,
        is_value: bool,
    },
    /// Also with the values of `A = 1`.
    Enum {
        variants: Box<[Name]>,
        fields: Box<[TypeRefId]>,
        values: Box<[ExprId]>,
    },
    Union {
        fields: Box<[TypeRefId]>,
    },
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
    /// `mod m { .. }`, whose code is not read.
    Module,
    Unread,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Function {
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
        let move_one = |place: &mut BodyPlace| {
            let (start, end) = (place.start as usize + made, place.end as usize + made);
            if start == end {
                return;
            }
            let first = words.partition_point(|word| word.made.end <= start);
            let last = words.partition_point(|word| word.made.end < end);
            *place = BodyPlace {
                start: moved(start, &words[first]),
                end: moved(end, &words[last]),
            };
        };
        let Self {
            owner: _,
            params: _,
            root: _,
            unread,
            exprs: _,
            pats: _,
            locals: _,
            types: _,
            blocks,
            paths,
            calls: _,
            method_calls: _,
            operators: _,
            loops: _,
            macro_calls,
            names: _,
            expr_places,
            pat_places,
        } = self;
        unread.iter_mut().for_each(move_one);
        pat_places.all.iter_mut().for_each(move_one);
        let places = expr_places.all.iter_mut();
        places.for_each(|place| {
            [&mut place.sign, &mut place.whole]
                .into_iter()
                .for_each(move_one)
        });
        blocks
            .all
            .iter_mut()
            .for_each(|block| move_one(&mut block.end));
        paths
            .all
            .iter_mut()
            .for_each(|path| move_one(&mut path.place));
        let calls = macro_calls.all.iter_mut();
        calls.for_each(|call| move_one(&mut call.place));
    }
}
