//! Tokens as a flat list, with the place each one comes from.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use proc_macro2::Spacing;

use crate::ir::FragmentKind;
use crate::piece::Piece;

/// One token. A group is not one token but many: its opening delimiter, what is inside, and its closing one.
///
/// Only this crate makes tokens, because `syn` must be able to read every one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token(pub(crate) Form);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Form {
    Written(TokenKind, Origin),
    /// Made by a macro from no one token: `$crate`, what `${..}` gives, and all that a derive adds.
    Made(TokenKind),
    /// The start of a group without a visible delimiter, which a transcriber puts around a fragment such as
    /// `$e:expr`. It stands in no file, so it has no origin.
    FragmentStart(FragmentKind),
    FragmentEnd(FragmentKind),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// Also keywords and `_`. A raw identifier keeps its `r#`.
    Ident(Arc<str>),
    /// With its quote.
    Lifetime(Arc<str>),
    /// As it is written.
    Literal(Arc<str>),
    /// The text of a doc comment, as a raw literal. The comment is `#[doc = r"text"]`, and only this is not as written.
    DocText(Arc<str>),
    /// `$crate`
    Crate(CrateName),
    /// One character. `Joint` if the next character of the file is one too, so `=>` is two of these.
    Punct(char, Spacing),
    Open(Bracket),
    Close(Bracket),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bracket {
    Round,
    Square,
    Curly,
}

/// The package that `$crate` in the rules of a macro stands for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CrateName(Arc<str>);

impl CrateName {
    /// The package that is being read. `syn` gets `crate`.
    pub fn home() -> Self {
        Self("crate".into())
    }

    /// Another package. `syn` gets this name, so it must be one that no code has. `None` if it is no identifier.
    pub fn foreign(name: &str) -> Option<Self> {
        let token = Token::made_ident(name)?;
        let read = |input: syn::parse::ParseStream| input.parse::<syn::Ident>().map(drop);
        crate::bridge::parse_tokens(&[token], read).ok()?;
        Some(Self(name.into()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where a token was written: token `index` of one [`Piece`](crate::Piece) of a file. Copies keep it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Origin {
    pub(crate) piece: PieceId,
    pub(crate) index: u32,
}

/// Different for every piece that this process lexes, so an origin cannot be looked up in the wrong one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PieceId(u64);

impl PieceId {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl Origin {
    pub fn piece(self) -> PieceId {
        self.piece
    }

    /// The number of the token in its piece.
    pub fn index(self) -> usize {
        self.index as usize
    }

    fn is_before(self, next: Self) -> bool {
        self.piece == next.piece && self.index + 1 == next.index
    }
}

impl Token {
    /// These tokens as one group without visible delimiters, as a transcriber hands on `$e:expr`. `syn` then reads them
    /// as one part: `$e * 2` with `1 + 2` is a product.
    pub fn fragment(kind: FragmentKind, inside: &[Token]) -> Vec<Token> {
        let start = std::iter::once(Token(Form::FragmentStart(kind)));
        let end = std::iter::once(Token(Form::FragmentEnd(kind)));
        start.chain(inside.iter().cloned()).chain(end).collect()
    }

    /// An identifier or a keyword that a macro puts together. `None` if the text is no such thing.
    pub(crate) fn made_ident(text: &str) -> Option<Self> {
        let piece = Piece::lex(text, 0).ok()?;
        match piece.tokens() {
            [token] if token.ident().is_some_and(|ident| **ident == *text) => {
                Some(Self(Form::Made(TokenKind::Ident(text.into()))))
            }
            _ => None,
        }
    }

    pub(crate) fn made_number(value: usize) -> Self {
        Self(Form::Made(TokenKind::Literal(value.to_string().into())))
    }

    pub(crate) fn made_crate(name: CrateName) -> Self {
        Self(Form::Made(TokenKind::Crate(name)))
    }

    /// `None` for the ends of an invisible group.
    pub fn kind(&self) -> Option<&TokenKind> {
        match &self.0 {
            Form::Written(kind, _) | Form::Made(kind) => Some(kind),
            Form::FragmentStart(_) | Form::FragmentEnd(_) => None,
        }
    }

    /// `None` if it is written nowhere: `$crate`, what `${..}` gives, what a derive adds, and the ends of an invisible
    /// group.
    pub fn origin(&self) -> Option<Origin> {
        match &self.0 {
            Form::Written(_, origin) => Some(*origin),
            Form::Made(_) | Form::FragmentStart(_) | Form::FragmentEnd(_) => None,
        }
    }

    pub(crate) fn is_punct(&self, wanted: char) -> bool {
        matches!(self.kind(), Some(TokenKind::Punct(found, _)) if *found == wanted)
    }

    pub(crate) fn ident(&self) -> Option<&Arc<str>> {
        match self.kind() {
            Some(TokenKind::Ident(text)) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn opens(&self) -> bool {
        matches!(self.0, Form::FragmentStart(_)) || matches!(self.kind(), Some(TokenKind::Open(_)))
    }

    pub(crate) fn closes(&self) -> bool {
        matches!(self.0, Form::FragmentEnd(_)) || matches!(self.kind(), Some(TokenKind::Close(_)))
    }

    /// The same token, wherever it stands and whatever comes after it. As in rustc, `$crate` is the same as that of
    /// another package, but not as `crate`, and no end of an invisible group is the same as anything.
    pub(crate) fn same_text(&self, other: &Self) -> bool {
        match (self.kind(), other.kind()) {
            (Some(TokenKind::Punct(one, _)), Some(TokenKind::Punct(two, _))) => one == two,
            (Some(TokenKind::Crate(_)), Some(TokenKind::Crate(_))) => true,
            (Some(TokenKind::DocText(one)), Some(TokenKind::Literal(two)))
            | (Some(TokenKind::Literal(one)), Some(TokenKind::DocText(two))) => one == two,
            (Some(one), Some(two)) => one == two,
            _ => false,
        }
    }
}

impl TokenKind {
    fn is_word(&self) -> bool {
        matches!(
            self,
            Self::Ident(_)
                | Self::Lifetime(_)
                | Self::Literal(_)
                | Self::DocText(_)
                | Self::Crate(_)
        )
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ident(text)
            | Self::Lifetime(text)
            | Self::Literal(text)
            | Self::DocText(text) => f.write_str(text),
            Self::Crate(_) => f.write_str("$crate"),
            Self::Punct(char, _) => write!(f, "{char}"),
            Self::Open(Bracket::Round) => f.write_str("("),
            Self::Open(Bracket::Square) => f.write_str("["),
            Self::Open(Bracket::Curly) => f.write_str("{"),
            Self::Close(Bracket::Round) => f.write_str(")"),
            Self::Close(Bracket::Square) => f.write_str("]"),
            Self::Close(Bracket::Curly) => f.write_str("}"),
        }
    }
}

/// As [`show`]. Lexed again, it gives the same tokens, except that `= =` becomes `==`.
pub(crate) fn text(tokens: &[Token]) -> String {
    struct Shown<'t>(&'t [Token]);
    impl fmt::Display for Shown<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            show(self.0, f)
        }
    }
    Shown(tokens).to_string()
}

/// The text of some tokens, to show them. Invisible groups are left out.
pub(crate) fn show(tokens: &[Token], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut after_word = false;
    for kind in tokens.iter().filter_map(Token::kind) {
        if after_word && kind.is_word() {
            f.write_str(" ")?;
        }
        write!(f, "{kind}")?;
        after_word = kind.is_word();
    }
    Ok(())
}

/// How many tokens the group has that starts here, with its two ends.
pub(crate) fn group_len<'t>(tokens: impl Iterator<Item = &'t Token>) -> Option<usize> {
    let mut depth = 0usize;
    for (index, token) in tokens.enumerate() {
        if token.opens() {
            depth += 1;
        } else if token.closes() {
            depth = depth.checked_sub(1)?;
        }
        if depth == 0 {
            return Some(index + 1);
        }
    }
    None
}

/// Whether this punctuation and the next token were written as one, like the parts of `=>`.
///
/// `Joint` alone does not say so: in `=$x` the `=` is joint with the `$`, and a transcriber puts another token there.
/// Only a derive makes punctuation, and there it does.
pub(crate) fn is_joined(token: &Token, next: Option<&Token>) -> bool {
    match (&token.0, next.map(|next| &next.0)) {
        (
            Form::Written(TokenKind::Punct(_, Spacing::Joint), origin),
            Some(Form::Written(TokenKind::Punct(..), after)),
        ) => origin.is_before(*after),
        (
            Form::Made(TokenKind::Punct(_, Spacing::Joint)),
            Some(Form::Made(TokenKind::Punct(..))),
        ) => true,
        _ => false,
    }
}

/// What rustc's lexer makes one token of. Every one with three characters starts with one that has two.
const OPERATORS: [&str; 25] = [
    "==", "!=", "<=", ">=", "&&", "||", "<<", ">>", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=",
    "..", "->", "<-", "=>", "::", "<<=", ">>=", "...", "..=",
];

/// How many tokens from `at` on are one token for rustc, which is what `$x:tt`, a separator and a comparison need.
pub(crate) fn joined_len(tokens: &[Token], at: usize) -> usize {
    let mut text = String::new();
    let mut len = 0;
    while let Some(token) = tokens.get(at + len) {
        if let Some(TokenKind::Punct(char, _)) = token.kind() {
            text.push(*char);
        }
        if len > 0 && !OPERATORS.contains(&text.as_str()) {
            break;
        }
        len += 1;
        if !is_joined(token, tokens.get(at + len)) {
            break;
        }
    }
    len
}

/// The number of a token that opens or closes a group without another end.
pub(crate) fn unclosed(tokens: &[Token]) -> Option<usize> {
    // `None` for an invisible one
    let bracket = |token: &Token| match token.kind() {
        Some(TokenKind::Open(bracket) | TokenKind::Close(bracket)) => Some(*bracket),
        _ => None,
    };
    let mut open: Vec<usize> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.opens() {
            open.push(index);
        } else if token.closes() {
            let start = open.pop().map(|at| bracket(&tokens[at]));
            if start != Some(bracket(token)) {
                return Some(index);
            }
        }
    }
    open.pop()
}
