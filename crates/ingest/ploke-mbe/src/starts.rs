//! Whether a fragment can start with a token, as in `nonterminal_may_begin_with` of
//! `rustc_parse/src/parser/nonterminal.rs`, and the `can_begin_*` of `rustc_ast/src/token.rs`.
//!
//! This decides whether a rule goes on or a later one is tried, so it must say the same as rustc, not what is
//! sensible: `$x:expr` does not even look at `+ 1`, but tries to read `a +` and ends the call.

use crate::ir::FragmentKind as Kind;
use crate::token::{Bracket, Form, Token, TokenKind};

/// The next token, as rustc sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Start<'t> {
    /// An identifier or keyword. A raw one has its `r#`, and so is never a keyword.
    Word(&'t str),
    Crate,
    Lifetime,
    Literal,
    Operator(&'t [Token]),
    Open(Bracket),
    /// A fragment that another macro has read, and what is in it.
    Fragment(Kind, &'t [Token]),
    /// The end of a group or of the call.
    End,
}

/// Those of all editions. rustc goes by the edition of the token, so in edition 2015 it takes `async`, `await`, `dyn`
/// and `try` for names, and `gen` for a keyword since 2024.
const RESERVED: &[&str] = &[
    "_", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "Self", "static", "struct", "super", "trait", "true", "try", "type",
    "typeof", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// Keywords that can start a path.
const PATH: &[&str] = &["crate", "self", "Self", "super"];

const EXPRESSION: &[&str] = &[
    "async", "do", "box", "break", "const", "continue", "false", "for", "if", "let", "loop",
    "match", "move", "return", "true", "try", "unsafe", "while", "yield", "static",
];

const TYPE: &[&str] = &[
    "_", "for", "impl", "fn", "unsafe", "extern", "typeof", "dyn",
];

impl<'t> Start<'t> {
    /// `tokens` starts with the token, and holds all of it.
    pub(crate) fn of(tokens: &'t [Token]) -> Self {
        let Some(token) = tokens.first() else {
            return Self::End;
        };
        let kind = match &token.0 {
            Form::FragmentStart(kind) => return Self::Fragment(*kind, &tokens[1..]),
            Form::FragmentEnd(_) => return Self::End,
            Form::Written(kind, _) | Form::Made(kind) => kind,
        };
        match kind {
            TokenKind::Ident(text) => Self::Word(text),
            TokenKind::Crate(_) => Self::Crate,
            TokenKind::Lifetime(_) => Self::Lifetime,
            TokenKind::Literal(_) | TokenKind::DocText(_) => Self::Literal,
            TokenKind::Punct(..) => Self::Operator(&tokens[..crate::token::joined_len(tokens, 0)]),
            TokenKind::Open(bracket) => Self::Open(*bracket),
            TokenKind::Close(_) => Self::End,
        }
    }

    /// Whether it is one of these operators.
    pub(crate) fn is(&self, wanted: &[&str]) -> bool {
        let Self::Operator(tokens) = self else {
            return false;
        };
        let chars = || {
            tokens.iter().filter_map(|token| match token.kind() {
                Some(TokenKind::Punct(char, _)) => Some(*char),
                _ => None,
            })
        };
        wanted.iter().any(|text| text.chars().eq(chars()))
    }

    pub(crate) fn begins(&self, kind: Kind) -> bool {
        match kind {
            Kind::Expr => (self.expression() || *self == Self::Word("_")) && !self.word(&["let"]),
            Kind::Expr2021 => self.expression() && !self.word(&["const", "let"]),
            Kind::Ty => self.ty(),
            Kind::Ident => matches!(self, Self::Word(text) if *text != "_") || *self == Self::Crate,
            Kind::Lifetime => *self == Self::Lifetime,
            Kind::Literal => match self {
                Self::Literal | Self::Word("true" | "false") => true,
                Self::Fragment(Kind::Literal, _) => true,
                Self::Fragment(Kind::Expr | Kind::Expr2021, inside) => is_literal(inside),
                _ => self.is(&["-"]),
            },
            Kind::Vis => match self {
                Self::Word(_) | Self::Crate | Self::Fragment(..) => true,
                _ => self.is(&[","]) || self.ty(),
            },
            Kind::Block => matches!(
                self,
                Self::Open(Bracket::Curly)
                    | Self::Fragment(
                        Kind::Block | Kind::Stmt | Kind::Expr | Kind::Expr2021 | Kind::Literal,
                        _
                    )
            ),
            Kind::Path | Kind::Meta => match self {
                Self::Word(_) | Self::Crate => true,
                Self::Fragment(kind, _) => matches!(
                    kind,
                    Kind::Stmt
                        | Kind::Pat
                        | Kind::PatParam
                        | Kind::Expr
                        | Kind::Expr2021
                        | Kind::Ty
                        | Kind::Meta
                        | Kind::Path
                        | Kind::Literal
                ),
                _ => self.is(&["::"]),
            },
            Kind::Pat => self.pattern() || self.is(&["|"]),
            Kind::PatParam => self.pattern(),
            Kind::Guard => self.word(&["if"]) || matches!(self, Self::Fragment(Kind::Guard, _)),
            Kind::Item | Kind::Stmt | Kind::Tt => *self != Self::End,
        }
    }

    fn word(&self, wanted: &[&str]) -> bool {
        matches!(self, Self::Word(text) if wanted.contains(text))
    }

    /// `can_begin_expr`
    fn expression(&self) -> bool {
        match self {
            Self::Word(text) => {
                !RESERVED.contains(text) || PATH.contains(text) || EXPRESSION.contains(text)
            }
            Self::Crate | Self::Lifetime | Self::Literal | Self::Open(_) => true,
            Self::Fragment(kind, _) => matches!(
                kind,
                Kind::Block | Kind::Expr | Kind::Expr2021 | Kind::Literal | Kind::Path
            ),
            Self::Operator(_) => self.is(&[
                "!", "-", "*", "|", "||", "&", "&&", "..", "...", "..=", "<", "<<", "::", "#",
            ]),
            Self::End => false,
        }
    }

    /// `can_begin_type`
    fn ty(&self) -> bool {
        match self {
            Self::Word(text) => {
                !RESERVED.contains(text) || PATH.contains(text) || TYPE.contains(text)
            }
            Self::Crate | Self::Lifetime => true,
            Self::Open(bracket) => *bracket != Bracket::Curly,
            Self::Fragment(kind, _) => matches!(kind, Kind::Ty | Kind::Path),
            Self::Operator(_) => self.is(&["!", "*", "&", "&&", "?", "<", "<<", "::"]),
            Self::Literal | Self::End => false,
        }
    }

    /// `can_begin_pattern`, without a leading `|`
    fn pattern(&self) -> bool {
        match self {
            Self::Word(_) | Self::Crate | Self::Literal => true,
            Self::Open(bracket) => *bracket != Bracket::Curly,
            Self::Fragment(kind, _) => matches!(
                kind,
                Kind::Expr
                    | Kind::Expr2021
                    | Kind::Literal
                    | Kind::Meta
                    | Kind::Pat
                    | Kind::PatParam
                    | Kind::Path
                    | Kind::Ty
            ),
            Self::Operator(_) => self.is(&["&", "-", "&&", "..", "...", "::", "<", "<<"]),
            Self::Lifetime | Self::End => false,
        }
    }
}

/// Whether this expression is a literal, perhaps with a `-`. `inside` goes on after the end of the fragment.
fn is_literal(inside: &[Token]) -> bool {
    let end = Form::FragmentEnd;
    let ends = |rest: &[Token]| {
        rest.first()
            .is_some_and(|token| token.0 == end(Kind::Expr) || token.0 == end(Kind::Expr2021))
    };
    match Start::of(inside) {
        Start::Literal | Start::Word("true" | "false") => ends(&inside[1..]),
        start if start.is(&["-"]) => {
            matches!(Start::of(&inside[1..]), Start::Literal) && ends(&inside[2..])
        }
        Start::Fragment(Kind::Literal, _) => {
            crate::token::group_len(inside.iter()).is_some_and(|len| ends(&inside[len..]))
        }
        Start::Fragment(Kind::Expr | Kind::Expr2021, deeper) => {
            let len = crate::token::group_len(inside.iter());
            is_literal(deeper) && len.is_some_and(|len| ends(&inside[len..]))
        }
        _ => false,
    }
}
