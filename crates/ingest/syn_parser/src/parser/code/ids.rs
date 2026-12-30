//! The IDs of the parts of a body, and the only way to make them.
//!
//! As the ID of a type, each is made from what is written: the owner, the kind, the IDs of the parts in it, every token
//! that is in none of them, and its number among equals in that owner. So an ID from before an edit means the same code
//! or nothing: if `send(x)` becomes `receive(x)`, no part has the ID of `send(x)`. If the first of two equal calls goes,
//! the other one takes its ID. Whatever is stored with such IDs has to be replaced together with all others of the body.
//!
//! The same text gives the same IDs. Only places, the layout and comments are not in them. An attribute, and `( .. )` around
//! an expression, are in the ID of what is around the expression.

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
use std::fmt::{self, Debug, Display, Formatter, Write as _};

use proc_macro2::{Delimiter, Spacing, Span, TokenStream, TokenTree};
use uuid::Uuid;

use super::*;
use crate::parser::nodes::{AnyNodeId, MacroCallNodeId};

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
    /// `macro_rules! name { .. }`. It is in no other ID: what is around it has its tokens.
    13 MacroRulesId: macro_rules, MacroRules, ();
}

/// A call around the code, which has made the item.
impl From<MacroCallNodeId> for MacroCallId {
    fn from(call: MacroCallNodeId) -> Self {
        Self(AnyNodeId::from(call).uuid())
    }
}

/// These calls are expressions, and have the ID of their expression.
pub(super) trait IsExpr: Part<Place = ()> {
    fn of(id: ExprId) -> Self;
}

macro_rules! are_expressions {
    ($($name:ident)+) => {$(
        impl IsExpr for $name {
            fn of(id: ExprId) -> Self {
                Self(id.0)
            }
        }

        impl $name {
            pub fn expr(self) -> ExprId {
                ExprId(self.0)
            }
        }
    )+};
}
are_expressions!(CallId MethodCallId OperatorId ForId);

/// Makes the IDs of one body. The parts of a part have to come before it, and equal ones in the order of the text.
pub(super) struct Maker {
    owner: Uuid,
    /// What the IDs of parts are made in: the owner, or the macro call that made the text.
    around: Uuid,
    tokens: Tokens,
    /// What has an ID so far and is not inside of something else that has one, in the order of the text.
    parts: Vec<(BodyPlace, Uuid)>,
    /// How many equal ones there are so far.
    equals: HashMap<Uuid, u32>,
}

impl Maker {
    /// `start` is where the item starts that has the `code`.
    pub(super) fn new(owner: BodyOwnerId, start: usize, code: TokenStream) -> Self {
        let owner = AnyNodeId::from(owner).uuid();
        Self {
            owner,
            around: owner,
            tokens: Tokens::new(start, code),
            parts: Vec::new(),
            equals: HashMap::new(),
        }
    }

    /// For what a macro call has made. The ID of the call is in each ID, so none of them is that of written code.
    pub(super) fn of_call(owner: BodyOwnerId, call: MacroCallId, made: TokenStream) -> Self {
        Self {
            around: call.0,
            ..Self::new(owner, 0, made)
        }
    }

    /// The ID of all that is written at `place`: the IDs of the parts there, and each token that is in none of them. So
    /// nothing has to be known about a token for it to count.
    pub(super) fn part<I: Made>(&mut self, place: BodyPlace) -> I {
        self.part_with(place, None)
    }

    /// A name also has the ID of the expression that its value comes from.
    pub(super) fn part_with<I: Made>(&mut self, place: BodyPlace, from: Option<ExprId>) -> I {
        let first = self
            .parts
            .partition_point(|(own, _)| own.end <= place.start);
        let last = self.parts.partition_point(|(own, _)| own.start < place.end);
        let inside = first..last.max(first);
        let mut place = place;
        if let [(one, _), ..] = self.parts[inside.clone()] {
            place.start = place.start.min(one.start);
        }
        if let [.., (one, _)] = self.parts[inside.clone()] {
            place.end = place.end.max(one.end);
        }

        let mut input = vec![RECIPE, I::TAG];
        input.push(from.is_some().into());
        input.extend(from.iter().flat_map(|id| id.0.as_bytes()));
        let mut at = place.start;
        for (own, id) in &self.parts[inside.clone()] {
            self.tokens.write(at, own.start, &mut input);
            input.push(PART);
            input.extend(id.as_bytes());
            at = own.end;
        }
        self.tokens.write(at, place.end, &mut input);

        let id = self.number(Uuid::new_v5(&self.around, &input));
        if place.start < place.end {
            self.parts.splice(inside, [(place, id)]);
        }
        I::new(id)
    }

    /// An ID for a part that is not in the IDs around it.
    pub(super) fn apart<I: Made>(&mut self, place: BodyPlace) -> I {
        let mut input = vec![RECIPE, I::TAG];
        self.tokens.write(place.start, place.end, &mut input);
        I::new(self.number(Uuid::new_v5(&self.around, &input)))
    }

    /// The same word as `inside`, made by this call.
    pub(super) fn hidden(&self, inside: Name, call: MacroCallId) -> Name {
        Name(Uuid::new_v5(&call.0, inside.0.as_bytes()))
    }

    /// The same word always has the same ID.
    pub(super) fn word(&self, word: &str) -> Name {
        let mut input = vec![RECIPE, Name::TAG];
        input.extend(word.as_bytes());
        Name(Uuid::new_v5(&self.owner, &input))
    }

    fn number(&mut self, first: Uuid) -> Uuid {
        let before = self.equals.entry(first).or_insert(0);
        let id = match *before {
            0 => first,
            number => Uuid::new_v5(&first, &number.to_le_bytes()),
        };
        *before += 1;
        id
    }
}

/// The first byte of what an ID is made from. To be raised when the bytes for the same code change.
const RECIPE: u8 = 1;

/// Stand before a part, a token, and a sign that touches the next one.
const PART: u8 = 0;
const TOKEN: u8 = 1;
const TOUCHING: u8 = 2;

/// All tokens of the code.
struct Tokens {
    text: String,
    /// Where each starts in the item, and its end in `text`.
    all: Vec<(u32, usize)>,
    /// Whether a sign touches the next one, as in `&&`. In a macro call this says what is written, not what it means.
    touching: Vec<bool>,
}

impl Tokens {
    fn new(start: usize, code: TokenStream) -> Self {
        let mut tokens = Self {
            text: String::new(),
            all: Vec::new(),
            touching: Vec::new(),
        };
        tokens.read(start, code);
        tokens
    }

    fn read(&mut self, start: usize, code: TokenStream) {
        for token in code {
            match token {
                TokenTree::Group(group) => {
                    let (open, close) = match group.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::None => ("", ""),
                    };
                    self.add(start, group.span_open(), open, false);
                    self.read(start, group.stream());
                    self.add(start, group.span_close(), close, false);
                }
                TokenTree::Ident(word) => self.add(start, word.span(), word, false),
                TokenTree::Punct(sign) => {
                    let is_touching = sign.spacing() == Spacing::Joint;
                    self.add(start, sign.span(), sign, is_touching);
                }
                TokenTree::Literal(literal) => self.add(start, literal.span(), literal, false),
            }
        }
    }

    fn add(&mut self, start: usize, span: Span, token: impl Display, is_touching: bool) {
        let before = self.text.len();
        write!(self.text, "{token}").expect("a string takes all");
        if self.text.len() == before {
            return;
        }
        let last = self.all.last().map_or(0, |(at, _)| *at);
        // What a `cfg_attr` adds stands inside of it, which comes before
        let at = span.byte_range().start.checked_sub(start);
        let at = at.map_or(last, |at| last.max(at as u32));
        self.all.push((at, self.text.len()));
        self.touching.push(is_touching);
    }

    /// Those that start in this part of the text.
    fn write(&self, start: u32, end: u32, input: &mut Vec<u8>) {
        let first = self.all.partition_point(|(at, _)| *at < start);
        let tokens = self.all.iter().enumerate().skip(first);
        for (number, (_, to)) in tokens.take_while(|(_, (at, _))| *at < end) {
            let from = number.checked_sub(1).map_or(0, |before| self.all[before].1);
            let text = &self.text[from..*to];
            input.push(if self.touching[number] {
                TOUCHING
            } else {
                TOKEN
            });
            input.extend((text.len() as u32).to_le_bytes());
            input.extend(text.as_bytes());
        }
    }
}
