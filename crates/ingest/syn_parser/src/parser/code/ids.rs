//! The IDs of the parts of a body, and the only way to make them.
//!
//! As the ID of a type, each is made from what is written: the owner, the kind, the part itself with the IDs of the parts in
//! it, and its number among equals in that owner. So an ID from before an edit means the same code or nothing: if
//! `send(x)` becomes `receive(x)`, no part has the ID of `send(x)`. If the first of two equal calls goes, the other one
//! takes its ID. Whatever is stored with such IDs has to be replaced together with all others of the body.
//!
//! The same text gives the same IDs. Places and the layout are not in them, nor are lifetimes, and attributes on
//! expressions, which run nothing.
//!
//! An ID cannot be made anywhere else, or be another kind of ID:
//! ```compile_fail,E0423
//! let id = syn_parser::parser::code::ExprId(todo!());
//! ```
//! ```compile_fail,E0308
//! use syn_parser::parser::code::{Code, ExprId, Pat};
//! fn look_up(code: &Code, id: ExprId) -> &Pat { &code[id] }
//! ```

use std::collections::HashMap;
use std::fmt::{self, Debug, Formatter};

use uuid::Uuid;

use super::*;
use crate::parser::nodes::AnyNodeId;

/// A kind of ID, and what it stands for. No other module can add one: `Made` cannot be named outside.
pub trait Part: Made {
    type Of: 'static;
    type Place: Copy + 'static;
    #[doc(hidden)]
    fn list(code: &Code) -> &List<Self, Self::Of, Self::Place>;
    #[doc(hidden)]
    fn list_mut(code: &mut Code) -> &mut List<Self, Self::Of, Self::Place>;
}

pub trait Made: Copy + Ord + Debug + 'static {
    /// The number of the kind, which goes into each ID.
    const TAG: u8;
    fn new(id: Uuid) -> Self;
}

macro_rules! parts {
    ($($(#[$doc:meta])* $tag:literal $name:ident: $list:ident, $of:ty, $place:ty;)+) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(Uuid);

        impl Debug for $name {
            fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.0)
            }
        }

        impl Made for $name {
            const TAG: u8 = $tag;
            fn new(id: Uuid) -> Self {
                Self(id)
            }
        }

        impl Part for $name {
            type Of = $of;
            type Place = $place;
            fn list(code: &Code) -> &List<Self, $of, $place> {
                &code.$list
            }
            fn list_mut(code: &mut Code) -> &mut List<Self, $of, $place> {
                &mut code.$list
            }
        }

        impl Written for $name {
            fn write(&self, input: &mut Input) {
                input.0.extend(self.0.as_bytes());
            }
        }
    )+};
}
parts! {
    /// An expression.
    1 ExprId: exprs, Expr, ExprPlace;
    /// A pattern. Its place is the word or sign that says what it is.
    2 PatId: pats, Pat, BodyPlace;
    /// A name that a pattern can make, such as `x` in `let x`.
    3 LocalId: locals, Local, ();
    /// A type that is written in the code.
    4 TypeRefId: types, TypeRef, ();
    /// The inside of `{ .. }`. Its place is the `}`, where the values of the block are dropped.
    5 BlockId: blocks, Block, BodyPlace;
    /// A word of the code. The same word has the same ID.
    6 Name: names, Box<str>, ();
    /// Each place where a path is written: in an expression, a pattern, a type, a bound or a macro call.
    7 PathId: paths, Path, BodyPlace;
    /// `f(..)`
    8 CallId: calls, Call, ();
    /// `x.f(..)`
    9 MethodCallId: method_calls, MethodCall, ();
    /// `a + b`, `*x`, `x[i]`, `x?` or `x.await`: a call of a trait of `std` that nobody writes as one.
    10 OperatorId: operators, Operator, ();
    /// `for x in y { .. }`
    11 ForId: loops, For, ();
    /// `name!(..)`, also in patterns and types.
    12 MacroCallId: macro_calls, MacroCall, BodyPlace;
}

/// These calls are expressions, and have the ID of their expression.
macro_rules! are_expressions {
    ($($name:ident)+) => {$(
        impl $name {
            pub fn expr(self) -> ExprId {
                ExprId(self.0)
            }
        }
    )+};
}
are_expressions!(CallId MethodCallId OperatorId ForId);

/// Stands for words that the tree does not keep, so that an ID changes with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Text(Uuid);

impl Text {
    const TAG: u8 = 0;
}

/// Makes the IDs of one body, whose parts have to come in the order of the text.
pub(super) struct Maker {
    owner: Uuid,
    /// How many equal ones there are so far.
    equals: HashMap<Uuid, u32>,
}

impl Maker {
    pub(super) fn new(owner: BodyOwnerId) -> Self {
        Self {
            owner: AnyNodeId::from(owner).uuid(),
            equals: HashMap::new(),
        }
    }

    pub(super) fn part<I: Part<Of: Written>>(&mut self, part: &I::Of) -> I {
        let first = self.id(I::TAG, part);
        let before = self.equals.entry(first).or_insert(0);
        let id = match *before {
            0 => first,
            number => Uuid::new_v5(&first, &number.to_le_bytes()),
        };
        *before += 1;
        I::new(id)
    }

    pub(super) fn text(&self, text: &str) -> Text {
        Text(self.id(Text::TAG, text))
    }

    fn id(&self, tag: u8, written: &(impl Written + ?Sized)) -> Uuid {
        let mut input = Input(vec![Input::RECIPE, tag]);
        written.write(&mut input);
        Uuid::new_v5(&self.owner, &input.0)
    }
}

/// The bytes that an ID is made from. As for types (`TypeIdInput`), each part has its length or a fixed number of bytes, and
/// `std::hash::Hash` is not used, since Rust does not promise that a derived one stays the same.
pub(super) struct Input(Vec<u8>);

impl Input {
    /// To be raised when the bytes for the same code change.
    const RECIPE: u8 = 1;

    fn count(&mut self, count: usize) {
        let count = u32::try_from(count).expect("source text is shorter than 4 GiB");
        self.0.extend(count.to_le_bytes());
    }
}

pub(super) trait Written {
    fn write(&self, input: &mut Input);
}

impl Written for str {
    fn write(&self, input: &mut Input) {
        input.count(self.len());
        input.0.extend(self.as_bytes());
    }
}

impl Written for Text {
    fn write(&self, input: &mut Input) {
        input.0.extend(self.0.as_bytes());
    }
}

impl Written for bool {
    fn write(&self, input: &mut Input) {
        input.0.push((*self).into());
    }
}

impl Written for u8 {
    fn write(&self, input: &mut Input) {
        input.0.push(*self);
    }
}

impl Written for u32 {
    fn write(&self, input: &mut Input) {
        input.0.extend(self.to_le_bytes());
    }
}

impl Written for char {
    fn write(&self, input: &mut Input) {
        u32::from(*self).write(input);
    }
}

impl<T: Written + ?Sized> Written for Box<T> {
    fn write(&self, input: &mut Input) {
        (**self).write(input);
    }
}

impl<T: Written> Written for [T] {
    fn write(&self, input: &mut Input) {
        input.count(self.len());
        self.iter().for_each(|one| one.write(input));
    }
}

impl<T: Written> Written for Option<T> {
    fn write(&self, input: &mut Input) {
        self.is_some().write(input);
        self.iter().for_each(|one| one.write(input));
    }
}

impl<A: Written, B: Written> Written for (A, B) {
    fn write(&self, input: &mut Input) {
        self.0.write(input);
        self.1.write(input);
    }
}

/// All fields of a type have to be named here, and all variants, each with a number that has to stay.
macro_rules! written {
    ($(struct $name:ident { $($field:ident),+ })+) => {$(
        impl Written for $name {
            fn write(&self, input: &mut Input) {
                let Self { $($field),+ } = self;
                $($field.write(input);)+
            }
        }
    )+};
    ($(enum $name:ident {
        $($tag:literal $kind:ident $(($($part:ident),+))? $({ $($field:ident),+ })?,)+
    })+) => {$(
        impl Written for $name {
            fn write(&self, input: &mut Input) {
                match self {
                    $(Self::$kind $(($($part),+))? $({ $($field),+ })? => {
                        input.0.push($tag);
                        $($($part.write(input);)+)?
                        $($($field.write(input);)+)?
                    })+
                }
            }
        }
    )+};
}
written! {
    struct Path { start, names, args }
    struct Call { callee, args }
    struct MethodCall { of, name, types, args }
    struct Operator { kind, of, other }
    struct For { label, pat, over, body }
    struct Closure { params, output, is_async, is_move, body }
    struct MacroCall { path, written }
    struct Arm { pat, guard, body }
    struct Param { pat, ty }
    struct Local { name, is_ref, is_mut, from }
    struct Block { items, imports, statements, made_names, written }
    struct Import { has_colons, path, brings }
    struct Item { name, generics, kind }
    struct Function { params, output, body }
    struct Generics { params, bounds }
}
written! {
    enum PathStart {
        0 Names,
        1 Colons,
        2 Type(ty),
        3 Trait { of, names },
    }
    enum Args {
        0 Angles(all),
        1 Function { params, output },
    }
    enum Arg {
        0 Type(ty),
        1 Const(value),
        2 IsType(name, ty),
        3 IsConst(name, value),
        4 Has(name, traits),
        5 Unread(text),
    }
    enum Expr {
        0 Path(path),
        1 Literal(literal),
        2 Block(kind, block),
        3 If { condition, then, other },
        4 Let { pat, value },
        5 Loop { label, body },
        6 While { label, condition, body },
        7 For(id),
        8 Match { of, arms },
        9 Call(id),
        10 MethodCall(id),
        11 Operator(id),
        12 Lazy(kind, left, right),
        13 Struct { path, fields, rest },
        14 Field { of, name },
        15 Assign { to, value },
        16 Ref { is_mut, is_raw, of },
        17 Cast { of, to },
        18 Closure(closure),
        19 Tuple(parts),
        20 Array(parts),
        21 Repeat { value, len },
        22 Range { start, end, has_end },
        23 Return(value),
        24 Break { label, value },
        25 Continue { label },
        26 Yield(value),
        27 Macro(id),
        28 Underscore,
        29 Unread(text),
    }
    enum LazyOp {
        0 And,
        1 Or,
    }
    enum BlockKind {
        0 Plain,
        1 Labeled(name),
        2 Unsafe,
        3 Async { is_move },
        4 Const,
        5 Try,
    }
    enum OperatorKind {
        0 Deref,
        1 Not,
        2 Neg,
        3 Index,
        4 Try,
        5 Await,
        6 Math(op),
        7 MathAssign(op),
        8 Equal(is_equal),
        9 Order(op),
    }
    enum MathOp {
        0 Add,
        1 Sub,
        2 Mul,
        3 Div,
        4 Rem,
        5 BitXor,
        6 BitAnd,
        7 BitOr,
        8 Shl,
        9 Shr,
    }
    enum OrderOp {
        0 Less,
        1 LessEqual,
        2 Greater,
        3 GreaterEqual,
    }
    enum Literal {
        0 Text(text),
        1 Bytes(text),
        2 CText(text),
        3 Byte(byte),
        4 Char(char),
        5 Int { digits, suffix },
        6 Float { digits, suffix },
        7 Bool(is_true),
        8 Unread(text),
    }
    enum Pat {
        0 Bind { local, is_plain, inner },
        1 Path(path),
        2 TupleStruct(path, parts),
        3 Struct(path, fields),
        4 Tuple(parts),
        5 Slice(parts),
        6 Or(cases),
        7 Ref(inner),
        8 Value(value),
        9 Range { start, end, has_end },
        10 Typed(inner, ty),
        11 Wild,
        12 Rest,
        13 Macro(id),
        14 Unread(text),
    }
    enum Origin {
        0 Param,
        1 Value(id),
        2 PartOf(id),
        3 Later,
    }
    enum TypeRef {
        0 Path(path),
        1 Ref { is_mut, of },
        2 Pointer { is_mut, of },
        3 Tuple(parts),
        4 Slice(of),
        5 Array { of, len },
        6 Function { params, output },
        7 Dyn(traits),
        8 Impl(traits),
        9 Never,
        10 Infer,
        11 Macro(id),
        12 Unread(text),
    }
    enum Statement {
        0 Let { pat, ty, value, other },
        1 Expr { code, is_value },
    }
    enum Brings {
        0 Name(name),
        1 Nameless,
        2 All,
    }
    enum ItemKind {
        0 Function(function),
        1 Value { ty, value },
        2 Struct { fields, is_value },
        3 Enum { variants, fields, values },
        4 Union { fields },
        5 Type { ty },
        6 Trait { above, items },
        7 Impl { of_trait, of, items },
        8 ExternCrate { path },
        9 Foreign(names),
        10 Module,
        11 Unread,
    }
}
