//! Tokens as a flat list, with the place each one comes from.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use proc_macro2::Spacing;

/// One token. A group is not one token but many: its opening delimiter, what is inside, and its closing one.
///
/// Only this crate makes tokens, because `syn` must be able to read every one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token(pub(crate) Form);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Form {
    Written(TokenKind, Origin),
    /// The start of a group without a visible delimiter, which a transcriber puts around a fragment such as
    /// `$e:expr`. It stands in no file, so it has no origin.
    FragmentStart,
    FragmentEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// Also keywords and `_`. A raw identifier keeps its `r#`.
    Ident(Arc<str>),
    /// With its quote.
    Lifetime(Arc<str>),
    /// As it is written. A doc comment is `#[doc = "text"]`, and only that text is not as written.
    Literal(Arc<str>),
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
    pub fn fragment(inside: &[Token]) -> Vec<Token> {
        let start = std::iter::once(Token(Form::FragmentStart));
        let end = std::iter::once(Token(Form::FragmentEnd));
        start.chain(inside.iter().cloned()).chain(end).collect()
    }

    /// `None` for the ends of an invisible group.
    pub fn kind(&self) -> Option<&TokenKind> {
        match &self.0 {
            Form::Written(kind, _) => Some(kind),
            Form::FragmentStart | Form::FragmentEnd => None,
        }
    }

    /// `None` for the ends of an invisible group.
    pub fn origin(&self) -> Option<Origin> {
        match &self.0 {
            Form::Written(_, origin) => Some(*origin),
            Form::FragmentStart | Form::FragmentEnd => None,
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
        matches!(
            self.0,
            Form::Written(TokenKind::Open(_), _) | Form::FragmentStart
        )
    }

    pub(crate) fn closes(&self) -> bool {
        matches!(
            self.0,
            Form::Written(TokenKind::Close(_), _) | Form::FragmentEnd
        )
    }

    /// The same token, wherever it stands and whatever comes after it.
    pub(crate) fn same_text(&self, other: &Self) -> bool {
        match (self.kind(), other.kind()) {
            (Some(TokenKind::Punct(one, _)), Some(TokenKind::Punct(two, _))) => one == two,
            (Some(one), Some(two)) => one == two,
            _ => self.0 == other.0,
        }
    }
}

impl TokenKind {
    fn is_word(&self) -> bool {
        matches!(self, Self::Ident(_) | Self::Lifetime(_) | Self::Literal(_))
    }
}

impl fmt::Display for TokenKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ident(text) | Self::Lifetime(text) | Self::Literal(text) => f.write_str(text),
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
pub(crate) fn is_joined(token: &Token, next: Option<&Token>) -> bool {
    let (Form::Written(TokenKind::Punct(_, Spacing::Joint), origin), Some(next)) = (&token.0, next)
    else {
        return false;
    };
    matches!(&next.0, Form::Written(TokenKind::Punct(..), after) if origin.is_before(*after))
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
