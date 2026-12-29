//! The rules of a `macro_rules!`.

use std::fmt;
use std::sync::Arc;

use crate::error::RuleError;
use crate::matcher::Matcher;
use crate::token::{Origin, Token, show};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclarativeMacro {
    pub name: Arc<str>,
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    Readable {
        kind: RuleKind,
        /// What is inside the outer delimiters, which match any others.
        matcher: Matcher,
        /// What is inside the outer delimiters, which do not appear in the output.
        transcriber: Vec<TemplateOp>,
    },
    /// Matching must stop here with this error: to go on could choose a later rule that rustc would not reach.
    Unreadable(RuleError),
}

/// How a rule is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleKind {
    /// `name!(..)`
    Bang,
    /// `#[name(..)]`, written `attr(..) (..) => {..}`. The first matcher is for the arguments.
    Attribute { arguments: Matcher },
    /// `#[derive(name)]`, written `derive() (..) => {..}`
    Derive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MatchOp {
    /// Also `$crate`.
    Token(Lexeme),
    Group(Group<MatchOp>),
    Repeat(Repeat<MatchOp>),
    /// `$name:kind`
    Fragment {
        name: Arc<str>,
        kind: FragmentKind,
        dollar: Token,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateOp {
    /// Also `$crate`, and the second `$` of `$$`.
    Token(Token),
    Group(Group<TemplateOp>),
    Repeat(Repeat<TemplateOp>),
    /// `$name`. If the matcher has no such name, `written` is the output, for a macro that defines another.
    Variable {
        name: Arc<str>,
        written: [Token; 2],
        at: Origin,
    },
    /// `${..}`
    Expression {
        value: MetaExpression,
        at: Origin,
    },
}

/// What rustc's lexer makes one token of. That is several of ours for `=>` and other operators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lexeme(pub(crate) Vec<Token>);

impl Lexeme {
    pub fn tokens(&self) -> &[Token] {
        &self.0
    }
}

impl fmt::Display for Lexeme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        show(&self.0, f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group<Op> {
    pub open: Token,
    pub ops: Vec<Op>,
    pub close: Token,
}

/// `$( ops ) separator count`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat<Op> {
    pub ops: Vec<Op>,
    pub separator: Option<Lexeme>,
    pub count: RepeatCount,
    pub at: Origin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatCount {
    ZeroOrMore,
    OneOrMore,
    ZeroOrOne,
}

/// The value of a `${..}`. A depth counts repetitions outwards from the innermost one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaExpression {
    Count {
        name: Arc<str>,
        depth: usize,
    },
    Ignore {
        name: Arc<str>,
    },
    Index {
        depth: usize,
    },
    Len {
        depth: usize,
    },
    /// One identifier made of these.
    Concat(Vec<ConcatPart>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConcatPart {
    /// An identifier, or what is between the quotes of a string.
    Text(Arc<str>),
    Variable(Arc<str>),
}

/// The edition of the package that defines the macro. It decides what `expr` and `pat` match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Edition {
    E2015,
    E2018,
    E2021,
    E2024,
}

/// What a `$name:kind` matches, with the edition already taken into account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FragmentKind {
    Block,
    /// `expr` since edition 2024: also `_` and `const { .. }`.
    Expr,
    /// `expr_2021`, and `expr` before edition 2024.
    Expr2021,
    Guard,
    Ident,
    Item,
    Lifetime,
    Literal,
    Meta,
    /// `pat` since edition 2021: also `A | B`.
    Pat,
    /// `pat_param`, and `pat` before edition 2021.
    PatParam,
    Path,
    Stmt,
    Tt,
    Ty,
    Vis,
}

impl FragmentKind {
    /// As it is written, where `expr` and `pat` stand for what they mean since editions 2024 and 2021.
    pub fn name(self) -> &'static str {
        match self {
            Self::Block => "block",
            Self::Expr => "expr",
            Self::Expr2021 => "expr_2021",
            Self::Guard => "guard",
            Self::Ident => "ident",
            Self::Item => "item",
            Self::Lifetime => "lifetime",
            Self::Literal => "literal",
            Self::Meta => "meta",
            Self::Pat => "pat",
            Self::PatParam => "pat_param",
            Self::Path => "path",
            Self::Stmt => "stmt",
            Self::Tt => "tt",
            Self::Ty => "ty",
            Self::Vis => "vis",
        }
    }

    pub(crate) fn from_name(name: &str, edition: Edition) -> Option<Self> {
        Some(match name {
            "block" => Self::Block,
            "expr" if edition >= Edition::E2024 => Self::Expr,
            "expr" | "expr_2021" => Self::Expr2021,
            "guard" => Self::Guard,
            "ident" => Self::Ident,
            "item" => Self::Item,
            "lifetime" => Self::Lifetime,
            "literal" => Self::Literal,
            "meta" => Self::Meta,
            "pat" if edition >= Edition::E2021 => Self::Pat,
            "pat" | "pat_param" => Self::PatParam,
            "path" => Self::Path,
            "stmt" => Self::Stmt,
            "tt" => Self::Tt,
            "ty" => Self::Ty,
            "vis" => Self::Vis,
            _ => return None,
        })
    }
}
