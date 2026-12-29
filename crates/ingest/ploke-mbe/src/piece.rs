//! From text to tokens.

use std::mem::replace;
use std::ops::Range;
use std::sync::Arc;

use proc_macro2::{Delimiter, LineColumn, Span, TokenStream, TokenTree, token_stream};
use thiserror::Error;

use crate::spans::with_own_spans;
use crate::token::{Bracket, Form, Origin, PieceId, Token, TokenKind};

/// An unbroken part of a file, as tokens: a whole file, the rules of a macro, or what a macro call holds.
///
/// It is `Send`, and keeps nothing else alive.
#[derive(Debug)]
pub struct Piece {
    id: PieceId,
    tokens: Vec<Token>,
    /// The bytes of each token in the text, and where the text starts in the file.
    ranges: Vec<Range<u32>>,
    start: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LexError {
    #[error("the text is not Rust tokens at byte {at}")]
    NoToken { at: usize },
    #[error("a text of {len} bytes is too long")]
    TooLong { len: usize },
}

impl Piece {
    /// Reads the tokens of a text that starts at byte `start` of its file.
    pub fn lex(text: &str, start: usize) -> Result<Self, LexError> {
        // `proc_macro2` counts characters with 32 bits, over all texts of a thread.
        if text.len() > (u32::MAX / 4) as usize {
            return Err(LexError::TooLong { len: text.len() });
        }
        with_own_spans(|| {
            let stream: TokenStream = text.parse().map_err(|error: proc_macro2::LexError| {
                let at = start + error.span().byte_range().start;
                LexError::NoToken { at }
            })?;
            let mut lexer = Lexer::new(text);
            lexer.read(stream);
            Ok(Self {
                id: lexer.id,
                tokens: lexer.tokens,
                ranges: lexer.ranges,
                start,
            })
        })
    }

    /// Reads a whole file, whose first line may be a shebang.
    pub fn lex_file(text: &str) -> Result<Self, LexError> {
        let start = shebang_len(text);
        Self::lex(&text[start..], start)
    }

    pub fn id(&self) -> PieceId {
        self.id
    }

    pub fn tokens(&self) -> &[Token] {
        &self.tokens
    }

    /// The bytes of a token in the file, or `None` if it comes from another piece. All tokens of a doc comment have
    /// the bytes of the whole comment.
    pub fn bytes(&self, origin: Origin) -> Option<Range<usize>> {
        (origin.piece == self.id).then(|| self.range(origin.index()))
    }

    pub(crate) fn range(&self, index: usize) -> Range<usize> {
        let range = &self.ranges[index];
        self.start + range.start as usize..self.start + range.end as usize
    }
}

struct Lexer<'t> {
    id: PieceId,
    place: Place<'t>,
    tokens: Vec<Token>,
    ranges: Vec<Range<u32>>,
}

/// Turns the lines and columns of `proc_macro2` into bytes, by walking once through the text.
///
/// `Span::byte_range` answers in any order, and for that keeps two entries in a tree for each token. Over the files
/// of 1,034 packages, lexing took 50 s with it, and 14 s and 23 s in two runs with this.
#[derive(Clone, Copy)]
struct Place<'t> {
    text: &'t str,
    byte: usize,
    at: LineColumn,
}

impl<'t> Place<'t> {
    /// The byte of a place that is not before the last one.
    fn go_to(&mut self, wanted: LineColumn) -> usize {
        let mut rest = self.text[self.byte..].chars();
        while self.at < wanted {
            let char = rest.next().expect("the place is in the text");
            self.byte += char.len_utf8();
            self.at.column += 1;
            if char == '\n' {
                self.at.line += 1;
                self.at.column = 0;
            }
        }
        self.byte
    }
}

impl<'t> Lexer<'t> {
    fn new(text: &'t str) -> Self {
        let at = LineColumn { line: 1, column: 0 };
        Self {
            id: PieceId::next(),
            place: Place { text, byte: 0, at },
            tokens: Vec::new(),
            ranges: Vec::new(),
        }
    }

    /// With a list of the open groups, as calling itself for each would overflow the stack on deep nesting.
    fn read(&mut self, stream: TokenStream) {
        let mut trees = stream.into_iter();
        let mut outer = Vec::new();
        loop {
            match trees.next() {
                Some(TokenTree::Group(group)) => {
                    let bracket = match group.delimiter() {
                        Delimiter::Parenthesis => Bracket::Round,
                        Delimiter::Bracket => Bracket::Square,
                        Delimiter::Brace => Bracket::Curly,
                        Delimiter::None => unreachable!("no text has an invisible group"),
                    };
                    self.push(TokenKind::Open(bracket), 1, group.span_open());
                    let inside = group.stream().into_iter();
                    outer.push((replace(&mut trees, inside), group.span_close(), bracket));
                }
                Some(leaf) => self.leaf(leaf, &mut trees),
                None => {
                    let Some((rest, close, bracket)) = outer.pop() else {
                        return;
                    };
                    self.push(TokenKind::Close(bracket), 1, close);
                    trees = rest;
                }
            }
        }
    }

    fn leaf(&mut self, leaf: TokenTree, rest: &mut token_stream::IntoIter) {
        let span = leaf.span();
        match leaf {
            TokenTree::Punct(quote) if quote.as_char() == '\'' => {
                let Some(TokenTree::Ident(name)) = rest.next() else {
                    unreachable!("`proc_macro2` gives a lone quote only before a name");
                };
                self.push_text(TokenKind::Lifetime, format!("'{name}"), span);
            }
            TokenTree::Punct(punct) => {
                let kind = TokenKind::Punct(punct.as_char(), punct.spacing());
                self.push(kind, 1, span);
            }
            TokenTree::Ident(ident) => self.push_text(TokenKind::Ident, ident.to_string(), span),
            TokenTree::Literal(literal) => {
                let text = literal.to_string();
                if text == "(/*ERROR*/)" {
                    // `proc_macro2` keeps this one for errors of rustc. In a file it is an empty group.
                    let start = self.place.go_to(span.start());
                    self.push_at(TokenKind::Open(Bracket::Round), start..start + 1);
                    let end = start + text.len();
                    self.push_at(TokenKind::Close(Bracket::Round), end - 1..end);
                } else {
                    self.push_text(TokenKind::Literal, text, span);
                }
            }
            TokenTree::Group(_) => unreachable!("a group is no leaf"),
        }
    }

    fn push_text(&mut self, kind: fn(Arc<str>) -> TokenKind, text: String, span: Span) {
        self.push(kind(text.as_str().into()), text.len(), span);
    }

    /// Adds a token whose text has `len` bytes, or which is a part of a doc comment.
    ///
    /// `proc_macro2` turns a doc comment into `#[doc = "text"]`. The places of all these are in the comment, so the
    /// `#` has another character there, and the others start before the token in front of them ends.
    fn push(&mut self, mut kind: TokenKind, len: usize, span: Span) {
        let start = self.place.go_to(span.start());
        let bytes = match self.ranges.last() {
            Some(last) if start < last.end as usize => {
                let comment = last.start as usize..last.end as usize;
                if matches!(kind, TokenKind::Literal(_)) {
                    kind = TokenKind::DocText(doc_text(&self.place.text[comment.clone()]).into());
                }
                comment
            }
            _ if matches!(kind, TokenKind::Punct('#', _))
                && !self.place.text[start..].starts_with('#') =>
            {
                let mut ahead = self.place;
                start..ahead.go_to(span.end())
            }
            _ => start..start + len,
        };
        self.push_at(kind, bytes);
    }

    fn push_at(&mut self, kind: TokenKind, bytes: Range<usize>) {
        let origin = Origin {
            piece: self.id,
            index: self.tokens.len() as u32,
        };
        self.tokens.push(Token(Form::Written(kind, origin)));
        self.ranges.push(bytes.start as u32..bytes.end as u32);
    }
}

/// The raw literal that rustc makes of a doc comment, which a pattern such as `#[doc = r" Text"]` can ask for. That of
/// `proc_macro2` has escapes instead.
fn doc_text(comment: &str) -> String {
    // After `///`, `//!`, `/**` or `/*!`.
    let text = &comment[3..];
    let text = match comment.starts_with("/*") {
        true => &text[..text.len() - 2],
        false => text.strip_suffix('\r').unwrap_or(text),
    };
    let text = text.replace("\r\n", "\n");
    // One more than follow any quote.
    let after_quote = text.split('"').skip(1);
    let hashes = after_quote.map(|rest| 1 + rest.len() - rest.trim_start_matches('#').len());
    let hashes = "#".repeat(hashes.max().unwrap_or(0));
    format!("r{hashes}\"{text}\"{hashes}")
}

/// The length of a first line such as `#!/usr/bin/env run-cargo-script`. As in rustc, `#!` begins an attribute if the
/// next token is `[`, even after comments.
fn shebang_len(text: &str) -> usize {
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(mut rest) = body.strip_prefix("#!") else {
        return 0;
    };
    loop {
        rest = rest.trim_start();
        if rest.starts_with('[') {
            return 0;
        }
        match comment_len(rest) {
            Some(len) => rest = &rest[len..],
            None => return text.find('\n').unwrap_or(text.len()),
        }
    }
}

/// The length of the comment that the text starts with, unless it is a doc comment.
fn comment_len(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        let is_doc =
            text.starts_with("//!") || (text.starts_with("///") && !text.starts_with("////"));
        return (!is_doc).then(|| text.find('\n').unwrap_or(text.len()));
    }
    let is_doc = text.starts_with("/*!")
        || (text.starts_with("/**") && !text.starts_with("/***") && !text.starts_with("/**/"));
    if !text.starts_with("/*") || is_doc {
        return None;
    }
    let mut depth = 0;
    let mut at = 0;
    while let Some(pair) = text.as_bytes().get(at..at + 2) {
        match pair {
            b"/*" => depth += 1,
            b"*/" => depth -= 1,
            _ => {
                at += 1;
                continue;
            }
        }
        at += 2;
        if depth == 0 {
            return Some(at);
        }
    }
    None
}
