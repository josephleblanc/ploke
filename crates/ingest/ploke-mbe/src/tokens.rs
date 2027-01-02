//! A piece of Rust text with a table: each token of it, and where that token comes from.
//!
//! A call takes one and makes one. It is plain data, so any thread can work on it. The positions of
//! `proc_macro2` are numbers into a map of the thread that made them, and none of them is kept here.

use std::fmt::Write;
use std::ops::Range;

use proc_macro2::{Delimiter, Group, LexError, Spacing, TokenStream, TokenTree};

use crate::fragment::Fragment;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tokens {
    text: String,
    table: Vec<Token>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// Where it starts in the text.
    at: u32,
    /// Where it ends in the text. For an opening bracket: the place of its closing bracket in the table.
    end: u32,
    pub origin: Origin,
    /// Which calls have made it. The caller of [`crate::Rules::expand_in`] says what the number stands for.
    pub context: Context,
    pub kind: TokenKind,
}

/// Where a call has the words of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restated {
    pub bytes: Range<usize>,
    /// `false` if the macro cut something off that stands in front there, such as the docs or `pub`.
    pub is_whole: bool,
}

/// Bytes of a made text, and those of the file that they come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub made: Range<usize>,
    pub file: Range<usize>,
}

impl Token {
    /// A token of which only the place in the file is known.
    pub fn written_at(byte: usize) -> Self {
        Self {
            at: 0,
            end: 0,
            origin: Origin(byte as u32),
            context: Context::ROOT,
            kind: TokenKind::Ident,
        }
    }
}

/// Where a token was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin(u32);

impl Origin {
    /// It comes from the definition of a macro.
    pub const MADE: Self = Self(u32::MAX);

    /// Its first byte in the file that has the outermost call.
    pub fn written(self) -> Option<usize> {
        (self != Self::MADE).then_some(self.0 as usize)
    }
}

/// Whose word a word is: that of the one who wrote the code, or that of a macro call. `x` of one is not `x` of the other.
///
/// As `SyntaxContext` in rustc: a number for the calls that a token went through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Context(pub u32);

impl Context {
    /// No macro has made it.
    pub const ROOT: Self = Self(0);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// A name or a keyword.
    Ident,
    Lifetime,
    Literal,
    /// One character. `joint`: the next one follows without a space, as in `=>`.
    Punct {
        joint: bool,
    },
    /// `$crate` of this package. The text has `crate`, or what [`Tokens::with_crate_names`] writes.
    Crate(PackageIndex),
    /// A name that calls a macro of this package without `$crate`, see [`crate::Rules::with_own_calls`].
    Own(PackageIndex),
    Open(Bracket),
    Close(Bracket),
}

/// A number that the caller gives to each crate whose macros it expands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PackageIndex(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bracket {
    Paren,
    Square,
    Brace,
    /// Around a fragment that an earlier call has matched: to the next macro it is one thing.
    Fragment {
        kind: Fragment,
        mark: Mark,
    },
}

/// What the text needs around a fragment to mean the same as the one thing it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Nothing,
    Parens,
    /// `let x = 1` is a whole statement also without its `;`.
    Semicolon,
}

impl From<Delimiter> for Bracket {
    fn from(delimiter: Delimiter) -> Self {
        match delimiter {
            Delimiter::Parenthesis => Self::Paren,
            Delimiter::Bracket => Self::Square,
            Delimiter::Brace => Self::Brace,
            Delimiter::None => unreachable!("source text has no invisible brackets"),
        }
    }
}

impl Bracket {
    fn text(self, open: bool) -> &'static str {
        match (self, open) {
            (Self::Paren, true) => "(",
            (Self::Paren, false) => ")",
            (Self::Square, true) => "[",
            (Self::Square, false) => "]",
            (Self::Brace, true) => "{",
            (Self::Brace, false) => "}",
            (Self::Fragment { mark, .. }, _) => match (mark, open) {
                (Mark::Parens, true) => "(",
                (Mark::Parens, false) => ")",
                (Mark::Semicolon, false) => ";",
                (Mark::Nothing, _) | (Mark::Semicolon, true) => "",
            },
        }
    }

    pub(crate) fn delimiter(self) -> Delimiter {
        match self {
            Self::Paren => Delimiter::Parenthesis,
            Self::Square => Delimiter::Bracket,
            Self::Brace => Delimiter::Brace,
            Self::Fragment { .. } => Delimiter::None,
        }
    }
}

/// Characters that are one token of Rust when they stand together, the longer ones first.
const JOINED: [&str; 25] = [
    "<<=", ">>=", "...", "..=", "::", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=",
    "%=", "^=", "&=", "|=", "<<", ">>", "->", "=>", "<-", "..",
];

impl Tokens {
    /// The tokens of a piece of a file. `stream` has to come from parsing `source` on this thread.
    pub fn written(stream: TokenStream, source: &str) -> Self {
        let mut tokens = Self::default();
        let mut trees = stream.into_iter().peekable();
        if let Some(first) = trees.peek() {
            let at = first.span().byte_range().start;
            let mut place = Place {
                source,
                at,
                word: String::new(),
            };
            tokens.copy_source(&mut trees, &mut place);
        }
        tokens
    }

    /// The tokens of a piece of a file, such as what stands in the brackets of a call.
    pub fn lex(file: &str, piece: Range<usize>) -> Result<Self, LexError> {
        let source = &file[piece.clone()];
        let mut tokens = Self::written(source.parse()?, source);
        for token in &mut tokens.table {
            token.origin.0 += piece.start as u32;
        }
        Ok(tokens)
    }

    /// A text of which nobody asks for single tokens: the impl of a derive. No file has it. A call in it is
    /// not expanded: for a built-in derive it is one that is not expanded in the item either, and one that a derive of a
    /// package repeats comes too late. So nobody asks for its argument.
    pub fn unread(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }

    /// Whether the `::` at this byte has no space after it. So a derive of this crate writes its own paths. What it takes from
    /// the item has one, as each token of a syntax tree.
    pub fn is_unspaced(&self, byte: usize) -> bool {
        let after = self
            .text
            .get(byte..)
            .and_then(|text| text.strip_prefix("::"));
        after.is_some_and(|after| !after.starts_with(char::is_whitespace))
    }

    /// The tokens of a syntax tree, each as the text has it from which the tree was read. `token_at` gives that by the span, or
    /// `None` for a token that is in no text.
    pub fn of_tree(
        stream: TokenStream,
        token_at: &dyn Fn(proc_macro2::Span) -> Option<Token>,
    ) -> Self {
        let mut writer = Writer::default();
        writer.tree(stream, token_at, &mut None);
        writer.finish()
    }

    /// The tokens of a text that no file has, or that `include!` brings from another file.
    pub fn made(text: &str) -> Result<Self, LexError> {
        Ok(Self::written(text.parse()?, text).without_origins())
    }

    /// The same tokens as if no file had them.
    pub fn without_origins(mut self) -> Self {
        for token in &mut self.table {
            token.origin = Origin::MADE;
        }
        self
    }

    /// Where each token starts in this text, and where it was written.
    pub fn starts(&self) -> impl Iterator<Item = (usize, Origin)> {
        self.table
            .iter()
            .map(|token| (token.at as usize, token.origin))
    }

    /// Where these bytes of a made text stand in the file, if `call` has them word for word in one piece.
    /// `call` is what stands in the brackets of the outermost call.
    ///
    /// Words that the macro wrote itself count if the call has the same ones there, as `struct` in
    /// `struct $name { $($fields)* }`. Attributes that are only of the macro do not count.
    pub fn restated(&self, bytes: Range<usize>, call: &Self) -> Option<Restated> {
        let (words, start) = self.words_in(bytes, call)?;
        let file = |token: usize| call.table[token].origin.written().expect("from the file");
        let last = start + words.len() - 1;
        Some(Restated {
            bytes: file(start)..file(last) + call.bytes(last..last + 1).len(),
            is_whole: !call.has_part_of_item_before(start),
        })
    }

    /// Each word of [`Self::restated`]: its bytes here, and in the file.
    pub fn restated_words(&self, bytes: Range<usize>, call: &Self) -> Vec<Piece> {
        let Some((words, start)) = self.words_in(bytes, call) else {
            return Vec::new();
        };
        let pieces = words.into_iter().zip(start..).map(|(word, there)| {
            let start = call.table[there].origin.written().expect("from the file");
            Piece {
                made: self.bytes(word..word + 1),
                file: start..start + call.bytes(there..there + 1).len(),
            }
        });
        pieces.collect()
    }

    /// The words in these bytes, and the place in the table of `call` where it has the same ones.
    fn words_in(&self, bytes: Range<usize>, call: &Self) -> Option<(Vec<usize>, usize)> {
        // The brackets around a fragment are not in the text of a call.
        let is_word = |index: &usize| {
            !matches!(
                self.table[*index].kind,
                TokenKind::Open(Bracket::Fragment { .. })
                    | TokenKind::Close(Bracket::Fragment { .. })
            )
        };
        let words: Vec<usize> = self.indices(bytes).filter(is_word).collect();
        if let Some(start) = self.same_words(&words, call) {
            return Some((words, start));
        }
        let words = self.without_made_attributes(&words)?;
        let start = self.same_words(&words, call)?;
        Some((words, start))
    }

    /// The pieces of this made text that `call` has, in the order of this text. `call` is what stands in the
    /// brackets of the outermost call. Words next to each other in both are one piece.
    pub fn pieces_of(&self, call: &Self) -> Vec<Piece> {
        let mut pieces: Vec<Piece> = Vec::new();
        // The place in the table of `call` of the word before, if that is from the call
        let mut before = None;
        for (index, token) in self.table.iter().enumerate() {
            if let TokenKind::Open(Bracket::Fragment { .. })
            | TokenKind::Close(Bracket::Fragment { .. }) = token.kind
            {
                continue;
            }
            let Some(place) = token.origin.written() else {
                before = None;
                continue;
            };
            let is_here = |index: &usize| {
                let token = call.table.get(*index);
                token.is_some_and(|token| token.origin.written() == Some(place))
            };
            let first = call
                .table
                .partition_point(|token| token.origin.written() < Some(place));
            let next = before.map(|before| before + 1).filter(is_here);
            let found = next.unwrap_or(first);
            // The tokens of `/// text` share one place, and it ends before the next word.
            let end = match is_here(&(first + 1)) {
                true => {
                    let mut others = call.table[first..].iter();
                    others
                        .find_map(|token| token.origin.written().filter(|at| *at != place))
                        .unwrap_or(place)
                }
                false => place + call.bytes(first..first + 1).len(),
            };
            let made = self.bytes(index..index + 1);
            match pieces.last_mut() {
                Some(last) if next.is_some() => {
                    last.made.end = made.end;
                    last.file.end = end;
                }
                _ => pieces.push(Piece {
                    made,
                    file: place..end,
                }),
            }
            before = Some(found);
        }
        pieces
    }

    fn same_words(&self, words: &[usize], call: &Self) -> Option<usize> {
        let origin = |index: &usize| self.table[*index].origin.written();
        let (before, place) = words
            .iter()
            .enumerate()
            .find_map(|(before, word)| Some((before, origin(word)?)))?;
        let at = |token: &Token| token.origin.written().expect("from the file");
        let first = call.table.partition_point(|token| at(token) < place);
        // The tokens of `/// text` share one place.
        let shared = call.table[first..].iter();
        let shared = shared.take_while(|token| at(token) == place).count();
        (first..first + shared).find_map(|found| {
            let start = found.checked_sub(before)?;
            call.table.get(start..start + words.len())?;
            let is_same = words.iter().zip(start..).all(|(word, index)| {
                self.text_of(*word) == call.text_of(index)
                    && origin(word).is_none_or(|place| place == at(&call.table[index]))
            });
            is_same.then_some(start)
        })
    }

    /// Whether an attribute, a visibility or a word such as `unsafe` ends before this token.
    fn has_part_of_item_before(&self, index: usize) -> bool {
        const WORDS: [&str; 8] = [
            "pub", "unsafe", "async", "const", "extern", "default", "auto", "safe",
        ];
        let Some(last) = index.checked_sub(1) else {
            return false;
        };
        let before = |index: usize| index.checked_sub(1).map(|index| self.text_of(index));
        let opening = || {
            let is_opening = |open: &usize| {
                let token = &self.table[*open];
                matches!(token.kind, TokenKind::Open(_)) && token.end as usize == last
            };
            (0..last).rev().find(is_opening)
        };
        match self.table[last].kind {
            TokenKind::Ident => WORDS.contains(&self.text_of(last)),
            TokenKind::Literal => before(last) == Some("extern"),
            TokenKind::Close(Bracket::Square) => opening().and_then(before) == Some("#"),
            TokenKind::Close(Bracket::Paren) => opening().and_then(before) == Some("pub"),
            _ => false,
        }
    }

    /// Leaves out the attributes in front that no part of the call wrote. `None` if there are none.
    fn without_made_attributes(&self, words: &[usize]) -> Option<Vec<usize>> {
        let mut kept = Vec::new();
        let mut rest = words;
        while let [mark, open, ..] = rest
            && self.text_of(*mark) == "#"
            && let TokenKind::Open(Bracket::Square) = self.table[*open].kind
        {
            let end = self.table[*open].end as usize;
            let after = rest.iter().position(|word| *word == end)? + 1;
            let (attribute, others) = rest.split_at(after);
            let is_made = |word: &usize| self.table[*word].origin == Origin::MADE;
            if !attribute.iter().all(is_made) {
                kept.extend_from_slice(attribute);
            }
            rest = others;
        }
        kept.extend_from_slice(rest);
        (kept.len() < words.len()).then_some(kept)
    }

    fn copy_source(&mut self, trees: &mut Trees, place: &mut Place) {
        while let Some(tree) = trees.next() {
            let is_mark =
                |mark: char| matches!(&tree, TokenTree::Punct(tree) if tree.as_char() == mark);
            // `/// text` arrives as `#[doc = "text"]`
            if is_mark('#')
                && let Some(end) = place.go_to_token(self)
            {
                self.push_doc(&place.source[place.at..end], place.at);
                // The trees that `proc_macro2` made of it: `!` if it is about what is around it, and `[..]`
                trees.next_if(|tree| matches!(tree, TokenTree::Punct(_)));
                trees.next();
                place.at = end;
                continue;
            }
            if !is_mark('#') {
                let doc = place.go_to_token(self);
                debug_assert_eq!(doc, None, "only `#` stands for a comment");
            }
            let at = place.at;
            let kind = match tree {
                TokenTree::Group(group) => {
                    let bracket = Bracket::from(group.delimiter());
                    let open = self.push(TokenKind::Open(bracket), at, bracket.text(true));
                    place.at += 1;
                    self.copy_source(&mut group.stream().into_iter().peekable(), place);
                    place.go_to_token(self);
                    self.close(open, bracket, Origin(place.at as u32));
                    place.at += 1;
                    continue;
                }
                TokenTree::Punct(mark) if mark.as_char() == '\'' => {
                    place.at += 1;
                    let name = trees.next().expect("a lifetime has a name");
                    place.pass(&name);
                    TokenKind::Lifetime
                }
                TokenTree::Punct(mark) => {
                    place.at += mark.as_char().len_utf8();
                    let joint = mark.spacing() == Spacing::Joint;
                    TokenKind::Punct { joint }
                }
                TokenTree::Ident(_) => {
                    place.pass(&tree);
                    TokenKind::Ident
                }
                TokenTree::Literal(_) => {
                    place.pass(&tree);
                    TokenKind::Literal
                }
            };
            self.push(kind, at, &place.source[at..place.at]);
        }
    }

    /// `/// text` as `#[doc = r"text"]`, which is how rustc shows it to a macro.
    fn push_doc(&mut self, comment: &str, at: usize) {
        let is_block = comment.starts_with("/*");
        let text = &comment[3..comment.len() - if is_block { 2 } else { 0 }];
        let mark = TokenKind::Punct { joint: false };
        self.push(mark, at, "#");
        if comment[2..].starts_with('!') {
            self.push(mark, at, "!");
        }
        let open = self.push(TokenKind::Open(Bracket::Square), at, "[");
        self.push(TokenKind::Ident, at, "doc");
        self.text.push(' ');
        self.push(mark, at, "=");
        self.text.push(' ');
        // As many `#` as it takes to go on after each `"` in the text
        let quotes = text.split('"').skip(1);
        let marks = quotes.map(|after| 1 + after.len() - after.trim_start_matches('#').len());
        let marks = "#".repeat(marks.max().unwrap_or(0));
        self.push(
            TokenKind::Literal,
            at,
            &format!("r{marks}\"{text}\"{marks}"),
        );
        self.close(open, Bracket::Square, Origin(at as u32));
    }

    fn push(&mut self, kind: TokenKind, origin: usize, text: &str) -> usize {
        let at = self.text.len() as u32;
        self.text.push_str(text);
        self.table.push(Token {
            at,
            end: self.text.len() as u32,
            origin: Origin(origin as u32),
            context: Context::ROOT,
            kind,
        });
        self.table.len() - 1
    }

    fn close(&mut self, open: usize, bracket: Bracket, origin: Origin) {
        let at = self.text.len() as u32;
        self.text.push_str(bracket.text(false));
        self.table[open].end = self.table.len() as u32;
        self.table.push(Token {
            at,
            end: self.text.len() as u32,
            origin,
            context: Context::ROOT,
            kind: TokenKind::Close(bracket),
        });
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.table.len()
    }

    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&Token> {
        self.table.get(index)
    }

    /// The token at this byte of the text. Brackets without a text are none.
    pub fn token_at(&self, byte: usize) -> Option<&Token> {
        let after = self
            .table
            .partition_point(|token| token.at as usize <= byte);
        // Brackets without a text share their place with a token next to them.
        let is_fragment = |token: &&Token| {
            let kind = token.kind;
            matches!(
                kind,
                TokenKind::Open(Bracket::Fragment { .. })
                    | TokenKind::Close(Bracket::Fragment { .. })
            )
        };
        let mut here = self.table[..after].iter().rev().skip_while(is_fragment);
        let token = here.next()?;
        (byte < self.text_end(token)).then_some(token)
    }

    /// Where this byte was written. `None` if a macro made it.
    pub fn written_at(&self, byte: usize) -> Option<usize> {
        let token = self.token_at(byte)?;
        Some(token.origin.written()? + (byte - token.at as usize))
    }

    /// Whose word stands at this byte.
    pub fn context_at(&self, byte: usize) -> Context {
        self.token_at(byte)
            .map_or(Context::ROOT, |token| token.context)
    }

    /// The tokens there, without brackets, and whose words they are.
    pub fn in_context(&self, bytes: Range<usize>) -> impl Iterator<Item = (&str, Context)> {
        let first = self
            .table
            .partition_point(|token| (token.at as usize) < bytes.start);
        let after = self
            .table
            .partition_point(|token| (token.at as usize) < bytes.end);
        let range = first..after.max(first);
        let is_word = |at: &usize| {
            matches!(
                self.table[*at].kind,
                TokenKind::Ident | TokenKind::Lifetime | TokenKind::Literal
            )
        };
        range
            .filter(is_word)
            .map(|at| (self.whole(at), self.table[at].context))
    }

    /// The same tokens as if no macro had made them.
    pub fn without_contexts(mut self) -> Self {
        for token in &mut self.table {
            token.context = Context::ROOT;
        }
        self
    }

    /// The crate that `$crate` means, or that has the macro called here, if one of them stands at this byte.
    pub fn crate_at(&self, byte: usize) -> Option<PackageIndex> {
        match self.token_at(byte)?.kind {
            TokenKind::Crate(package) | TokenKind::Own(package) => Some(package),
            _ => None,
        }
    }

    /// The same tokens for someone who reads only the text. `name`: that of a crate that is not the one where
    /// the text stands. `$crate` is written as `::name` then, as rustc prints it, and stays one token. Without a
    /// name it is `crate`, and so it has to be in what [`crate::Rules`] take.
    pub fn with_crate_names(self, name: impl Fn(PackageIndex) -> Option<String>) -> Self {
        let mut names = Vec::new();
        let (mut before, mut is_in_use) = ("", false);
        for (index, token) in self.table.iter().enumerate() {
            let text = self.text_of(index);
            match token.kind {
                TokenKind::Crate(package) => {
                    let new = match name(package) {
                        // Rust takes `use {::a::b};`, but `syn` does not.
                        Some(name) if is_in_use && before != "use" => name,
                        Some(name) => format!("::{name}"),
                        None => "crate".to_string(),
                    };
                    if new != text {
                        names.push((index, new));
                    }
                }
                TokenKind::Ident if text == "use" => is_in_use = true,
                // `use<'a>` in a type is no import.
                TokenKind::Punct { .. } if text == ";" || (text == "<" && before == "use") => {
                    is_in_use = false
                }
                _ => {}
            }
            if !text.is_empty() {
                before = text;
            }
        }
        if names.is_empty() {
            return self;
        }
        let Self {
            text: old,
            mut table,
        } = self;
        let mut text = String::with_capacity(old.len());
        // How much of the old text is in the new one
        let mut copied = 0;
        let mut names = names.into_iter().peekable();
        for (index, token) in table.iter_mut().enumerate() {
            let moved = |byte: u32| (byte as usize - copied + text.len()) as u32;
            let (at, end) = (token.at as usize, token.end as usize);
            token.at = moved(token.at);
            if !matches!(token.kind, TokenKind::Open(_)) {
                token.end = moved(token.end);
            }
            if let Some((_, name)) = names.next_if(|(named, _)| *named == index) {
                text.push_str(&old[copied..at]);
                text.push_str(&name);
                token.end = text.len() as u32;
                copied = end;
            }
        }
        text.push_str(&old[copied..]);
        Self { text, table }
    }

    pub(crate) fn kind(&self, index: usize) -> Option<TokenKind> {
        self.table.get(index).map(|token| token.kind)
    }

    /// A name or a keyword, but not `$crate`.
    pub(crate) fn is_name(&self, index: usize) -> bool {
        matches!(self.kind(index), Some(TokenKind::Ident | TokenKind::Own(_)))
    }

    fn text_end(&self, token: &Token) -> usize {
        match token.kind {
            TokenKind::Open(bracket) => token.at as usize + bracket.text(true).len(),
            _ => token.end as usize,
        }
    }

    /// The bytes of the text that these tokens take, with what is between them.
    pub fn bytes(&self, tokens: Range<usize>) -> Range<usize> {
        match self.table.get(tokens.clone()) {
            Some([first, .., last]) => first.at as usize..self.text_end(last),
            Some([only]) => only.at as usize..self.text_end(only),
            _ => 0..0,
        }
    }

    pub fn text_of(&self, index: usize) -> &str {
        &self.text[self.bytes(index..index + 1)]
    }

    /// The tokens in these bytes of the text, such as those between the brackets of a call.
    pub fn part(&self, bytes: Range<usize>) -> Self {
        self.slice(self.indices(bytes))
    }

    /// The same, with this text as the one that they come from.
    pub fn part_from_here(&self, bytes: Range<usize>) -> Self {
        let indices = self.indices(bytes);
        let mut part = self.slice(indices.clone());
        for (token, own) in part.table.iter_mut().zip(&self.table[indices]) {
            token.origin = Origin(own.at);
        }
        part
    }

    fn indices(&self, bytes: Range<usize>) -> Range<usize> {
        let is_fragment_end = |index: &usize| {
            matches!(
                self.kind(*index),
                Some(TokenKind::Close(Bracket::Fragment {
                    mark: Mark::Nothing,
                    ..
                }))
            )
        };
        // Brackets without a text share their place with a token next to them
        let first_at = |byte: usize| {
            let first = self
                .table
                .partition_point(|token| (token.at as usize) < byte);
            let ends = (first..).take_while(is_fragment_end).count();
            first + ends
        };
        // `$v` for a visibility that is not there belongs to what is before it
        let mut end = first_at(bytes.end);
        while self.fragment_kind(end).is_some() && self.table[end].end as usize == end + 1 {
            end += 2;
        }
        first_at(bytes.start)..end
    }

    /// The table index right after the token tree that starts here. Characters that belong together,
    /// such as `=>`, are one tree.
    pub(crate) fn after_tree(&self, index: usize) -> usize {
        match self.table[index].kind {
            TokenKind::Open(_) => self.table[index].end as usize + 1,
            _ => index + self.width(index),
        }
    }

    pub(crate) fn fragment_kind(&self, index: usize) -> Option<Fragment> {
        match self.kind(index) {
            Some(TokenKind::Open(Bracket::Fragment { kind, .. })) => Some(kind),
            _ => None,
        }
    }

    pub(crate) fn is_bracket(&self, index: usize, bracket: Bracket) -> bool {
        self.kind(index) == Some(TokenKind::Open(bracket))
    }

    /// How many entries of the table are one token of Rust here.
    pub(crate) fn width(&self, index: usize) -> usize {
        let TokenKind::Punct { joint: true } = self.table[index].kind else {
            return 1;
        };
        let run = self.table[index..].iter().take(3);
        let mut length = 0;
        for token in run {
            let TokenKind::Punct { joint } = token.kind else {
                break;
            };
            length += 1;
            if !joint {
                break;
            }
        }
        let text = &self.text[self.table[index].at as usize..];
        let whole = JOINED
            .iter()
            .find(|whole| whole.len() <= length && text.starts_with(**whole));
        whole.map_or(1, |whole| whole.len())
    }

    /// The whole token here: `=>` and not only `=`.
    pub(crate) fn whole(&self, index: usize) -> &str {
        &self.text[self.bytes(index..index + self.width(index))]
    }

    /// A part of it, as tokens of their own. Its brackets have to be whole.
    pub(crate) fn slice(&self, tokens: Range<usize>) -> Self {
        let mut part = Writer::default();
        part.copy(self, tokens, None);
        part.finish()
    }

    /// The same without these tokens. Brackets have to go with what is between them.
    pub fn without(&self, gone: &[Range<usize>]) -> Self {
        let mut kept = Writer::default();
        let mut next = 0;
        for tokens in gone {
            kept.copy(self, next..tokens.start, None);
            next = tokens.end;
        }
        kept.copy(self, next..self.len(), None);
        kept.finish()
    }

    /// For `syn`. A fragment of an earlier call is an invisible group there.
    pub(crate) fn stream(&self) -> Result<TokenStream, LexError> {
        let stream: TokenStream = self.text.parse()?;
        let is_fragment =
            |token: &Token| matches!(token.kind, TokenKind::Open(Bracket::Fragment { .. }));
        if !self.table.iter().any(is_fragment) {
            return Ok(stream);
        }
        Ok(self.with_groups(&mut stream.into_iter(), 0..self.table.len()))
    }

    fn with_groups(
        &self,
        trees: &mut proc_macro2::token_stream::IntoIter,
        tokens: Range<usize>,
    ) -> TokenStream {
        let mut made = Vec::new();
        let mut index = tokens.start;
        while index < tokens.end {
            match self.table[index].kind {
                TokenKind::Open(bracket) => {
                    let inside = index + 1..self.table[index].end as usize;
                    index = inside.end + 1;
                    let stream = if bracket.text(true).is_empty() {
                        let stream = self.with_groups(trees, inside);
                        if !bracket.text(false).is_empty() {
                            trees.next();
                        }
                        stream
                    } else {
                        let Some(TokenTree::Group(group)) = trees.next() else {
                            unreachable!("the text has this bracket");
                        };
                        self.with_groups(&mut group.stream().into_iter(), inside)
                    };
                    made.push(Group::new(bracket.delimiter(), stream).into());
                }
                kind => {
                    // `'a` is two trees
                    let count = if kind == TokenKind::Lifetime { 2 } else { 1 };
                    made.extend(trees.by_ref().take(count));
                    index += 1;
                }
            }
        }
        made.into_iter().collect()
    }
}

type Trees = std::iter::Peekable<proc_macro2::token_stream::IntoIter>;

/// A place in a file that moves on with its tokens. Asking `proc_macro2` for the place of each token
/// takes four times as long as reading the tokens did.
struct Place<'a> {
    source: &'a str,
    at: usize,
    word: String,
}

impl Place<'_> {
    /// Goes to the next token and copies the spaces and comments before it, if it is not the first
    /// one. If a comment for documentation comes next, that is a token, and this gives its end.
    fn go_to_token(&mut self, tokens: &mut Tokens) -> Option<usize> {
        let start = self.at;
        let doc = loop {
            let rest = &self.source[self.at..];
            let space = rest.len() - rest.trim_start_matches(is_space).len();
            if space > 0 {
                self.at += space;
                continue;
            }
            let Some(length) = comment_length(rest) else {
                break None;
            };
            if is_doc(&rest[..length]) {
                break Some(self.at + length);
            }
            self.at += length;
        };
        if !tokens.is_empty() {
            tokens.text.push_str(&self.source[start..self.at]);
        }
        doc
    }

    /// Goes over a name or a literal, which `proc_macro2` writes as it stands in the file.
    fn pass(&mut self, tree: &TokenTree) {
        self.word.clear();
        write!(self.word, "{tree}").expect("a text can grow");
        debug_assert!(self.source[self.at..].starts_with(&self.word));
        self.at += self.word.len();
    }
}

/// What `proc_macro2` takes as space.
fn is_space(letter: char) -> bool {
    letter.is_whitespace() || matches!(letter, '\u{200e}' | '\u{200f}')
}

/// The length of the comment that this text starts with. Comments with `/*` can be nested.
fn comment_length(text: &str) -> Option<usize> {
    if text.starts_with("//") {
        let line = text.split('\n').next().unwrap_or(text);
        return Some(line.strip_suffix('\r').unwrap_or(line).len());
    }
    if !text.starts_with("/*") {
        return None;
    }
    let bytes = text.as_bytes();
    let (mut at, mut depth) = (0, 0);
    while at < bytes.len() {
        match bytes.get(at..at + 2) {
            Some(b"/*") => (at, depth) = (at + 2, depth + 1),
            Some(b"*/") => (at, depth) = (at + 2, depth - 1),
            _ => at += 1,
        }
        if depth == 0 {
            break;
        }
    }
    Some(at)
}

/// `/// a` and `/** a */`, but not `////`, `/***/` or `/**/`.
fn is_doc(comment: &str) -> bool {
    let starts = |start: &str| comment.starts_with(start);
    starts("//!")
        || starts("/*!")
        || (starts("///") && !starts("////"))
        || (starts("/**") && !starts("/***") && comment != "/**/")
}

/// Writes tokens from several places one after the other.
#[derive(Default)]
pub(crate) struct Writer {
    tokens: Tokens,
    open: Vec<usize>,
}

impl Writer {
    /// Copies tokens with what is between them. Brackets may stay open until a later call.
    pub(crate) fn copy(&mut self, from: &Tokens, tokens: Range<usize>, origin: Option<Origin>) {
        let bytes = from.bytes(tokens.clone());
        let Some(first) = from.table.get(tokens.start).filter(|_| !tokens.is_empty()) else {
            return;
        };
        self.separate(first.kind, &from.text[bytes.clone()]);
        let to = self.tokens.text.len();
        self.tokens.text.push_str(&from.text[bytes.clone()]);
        let moved = |byte: u32| (byte as usize - bytes.start + to) as u32;
        for token in &from.table[tokens] {
            let index = self.tokens.table.len();
            let end = match token.kind {
                TokenKind::Open(_) => {
                    self.open.push(index);
                    u32::MAX
                }
                _ => moved(token.end),
            };
            if let TokenKind::Close(_) = token.kind {
                let open = self.open.pop().expect("a bracket that was opened");
                self.tokens.table[open].end = index as u32;
            }
            self.tokens.table.push(Token {
                at: moved(token.at),
                end,
                origin: origin.unwrap_or(token.origin),
                context: token.context,
                kind: token.kind,
            });
        }
    }

    /// Copies tokens as one fragment.
    pub(crate) fn fragment(
        &mut self,
        from: &Tokens,
        tokens: Range<usize>,
        kind: Fragment,
        mark: Mark,
    ) {
        let bracket = Bracket::Fragment { kind, mark };
        if mark == Mark::Parens {
            self.separate(TokenKind::Open(bracket), "(");
        } else if let Some(first) = from.table.get(tokens.start).filter(|_| !tokens.is_empty()) {
            self.separate(first.kind, from.text_of(tokens.start));
        }
        let open = self
            .tokens
            .push(TokenKind::Open(bracket), 0, bracket.text(true));
        self.tokens.table[open].origin = Origin::MADE;
        self.copy(from, tokens, None);
        self.tokens.close(open, bracket, Origin::MADE);
    }

    pub(crate) fn package(&mut self, package: PackageIndex) {
        self.word(TokenKind::Crate(package), "crate");
    }

    /// `passed`: where the last `$crate` ends, which is one token and can be several trees.
    fn tree(
        &mut self,
        stream: TokenStream,
        token_at: &dyn Fn(proc_macro2::Span) -> Option<Token>,
        passed: &mut Option<Range<usize>>,
    ) {
        let mut trees = stream.into_iter();
        while let Some(tree) = trees.next() {
            let bytes = tree.span().byte_range();
            if passed.as_ref().is_some_and(|it| it.contains(&bytes.start)) && !bytes.is_empty() {
                continue;
            }
            let token = token_at(tree.span());
            let origin = token.map(|token| token.origin);
            let context = token.map_or(Context::ROOT, |token| token.context);
            if let Some(token) = token
                && let TokenKind::Crate(package) = token.kind
            {
                let length = (token.end - token.at) as usize;
                *passed = Some(bytes.start..bytes.start + length);
                self.word_from(TokenKind::Crate(package), "crate", origin, context);
                continue;
            }
            match tree {
                TokenTree::Group(group) => {
                    let bracket = match group.delimiter() {
                        Delimiter::None => Bracket::Fragment {
                            kind: Fragment::Tt,
                            mark: Mark::Nothing,
                        },
                        delimiter => Bracket::from(delimiter),
                    };
                    // `/// text` is `#[doc = "text"]`, and all of these tokens stand where it starts.
                    let first = group.stream().into_iter().next();
                    let is_comment = first.is_some_and(|it| it.span().byte_range() == bytes);
                    let end = match is_comment {
                        true => token,
                        false => token_at(group.span_close()),
                    };
                    self.open(bracket, origin, context);
                    self.tree(group.stream(), token_at, passed);
                    self.close(bracket, end.map(|end| end.origin), context);
                }
                TokenTree::Punct(mark) if mark.as_char() == '\'' => {
                    let name = trees.next().expect("a lifetime has a name");
                    self.word_from(TokenKind::Lifetime, &format!("'{name}"), origin, context);
                }
                TokenTree::Punct(mark) => {
                    let joint = mark.spacing() == Spacing::Joint;
                    self.punct(
                        mark.as_char().encode_utf8(&mut [0; 4]),
                        joint,
                        origin,
                        context,
                    );
                }
                TokenTree::Ident(name) => {
                    self.word_from(TokenKind::Ident, &name.to_string(), origin, context);
                }
                TokenTree::Literal(literal) => {
                    self.word_from(TokenKind::Literal, &literal.to_string(), origin, context);
                }
            }
        }
    }

    /// A token that stands in no text.
    pub(crate) fn word(&mut self, kind: TokenKind, text: &str) {
        self.separate(kind, text);
        let index = self.tokens.push(kind, 0, text);
        self.tokens.table[index].origin = Origin::MADE;
    }

    /// The same, for a word that somebody wrote elsewhere.
    pub(crate) fn word_from(
        &mut self,
        kind: TokenKind,
        text: &str,
        origin: Option<Origin>,
        context: Context,
    ) {
        self.word(kind, text);
        let word = self.tokens.table.last_mut().expect("it was just written");
        word.origin = origin.unwrap_or(Origin::MADE);
        word.context = context;
    }

    /// A sign that the next one follows without a space, if it is `joint`.
    pub(crate) fn punct(
        &mut self,
        text: &str,
        joint: bool,
        origin: Option<Origin>,
        context: Context,
    ) {
        let is_joined = self.tokens.table.last().map(|last| last.kind)
            == Some(TokenKind::Punct { joint: true });
        if !is_joined {
            self.separate(TokenKind::Punct { joint }, text);
        }
        let index = self.tokens.push(TokenKind::Punct { joint }, 0, text);
        self.tokens.table[index].origin = origin.unwrap_or(Origin::MADE);
        self.tokens.table[index].context = context;
    }

    pub(crate) fn open(&mut self, bracket: Bracket, origin: Option<Origin>, context: Context) {
        self.word_from(
            TokenKind::Open(bracket),
            bracket.text(true),
            origin,
            context,
        );
        self.open.push(self.tokens.table.len() - 1);
    }

    /// Closes the last bracket that is open.
    pub(crate) fn close(&mut self, bracket: Bracket, origin: Option<Origin>, context: Context) {
        let open = self.open.pop().expect("a bracket that was opened");
        self.separate(TokenKind::Close(bracket), bracket.text(false));
        self.tokens
            .close(open, bracket, origin.unwrap_or(Origin::MADE));
        let close = self.tokens.table.last_mut().expect("it was just written");
        close.context = context;
    }

    /// Two tokens from different places do not become one.
    fn separate(&mut self, next: TokenKind, text: &str) {
        let Some(last) = self.tokens.table.last_mut() else {
            return;
        };
        if let TokenKind::Punct { joint } = &mut last.kind {
            *joint = false;
        }
        let is_after_open = matches!(last.kind, TokenKind::Open(_));
        let is_before_close = matches!(next, TokenKind::Close(_));
        if !is_after_open && !is_before_close && !text.starts_with([',', ';']) {
            self.tokens.text.push(' ');
        }
    }

    /// Gives the tokens from this one on the context that `fresh` makes of theirs.
    pub(crate) fn mark_context(&mut self, first: usize, fresh: &mut dyn FnMut(Context) -> Context) {
        let mut known = None;
        for token in &mut self.tokens.table[first..] {
            token.context = match known {
                Some((old, new)) if old == token.context => new,
                _ => {
                    let new = fresh(token.context);
                    known = Some((token.context, new));
                    new
                }
            };
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.tokens.len()
    }

    /// Marks the names of the calls `name!` among the last tokens as macros of this package.
    pub(crate) fn mark_own_calls(&mut self, count: usize, package: PackageIndex) {
        let tokens = &mut self.tokens;
        for index in tokens.len() - count..tokens.len().saturating_sub(1) {
            if tokens.kind(index) == Some(TokenKind::Ident) && tokens.whole(index + 1) == "!" {
                tokens.table[index].kind = TokenKind::Own(package);
            }
        }
    }

    pub(crate) fn finish(self) -> Tokens {
        debug_assert!(self.open.is_empty(), "every bracket is closed");
        self.tokens
    }
}
