//! What a procedural macro made in a build, as the recorder in the macro has written it down, and how it is read in the place
//! of the call.
//!
//! The record has the input that rustc gave. It answers a call only if that is the input of the call too: see [`key_of`]. So
//! whoever works out the input wrongly gets no answer, and not another one.
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-recorded-macros.md`.

use thiserror::Error;

use crate::fragment::Fragment;
use crate::tokens::{Bracket, Context, Mark, Token, TokenKind, Tokens, Writer};

/// One call of a macro: its input and what came out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCall {
    /// What stands in the brackets of an attribute and then the item, or the one input of any other macro. The tokens of all
    /// of them are counted together.
    inputs: Vec<Vec<Word>>,
    answer: Option<Vec<MadeWord>>,
}

/// As `proc_macro` shows it. `'a` is two of them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    kind: WordKind,
    text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordKind {
    Ident,
    Punct { joint: bool },
    Literal,
    Open(Side),
    Close(Side),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Paren,
    Square,
    Brace,
    /// Without brackets
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MadeWord {
    word: Word,
    from: Whose,
}

/// Whose word it is, by its span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The place and the context are those of this token of the input.
    Token(usize),
    /// Only the context is.
    ContextOf(usize),
    CallSite,
    MixedSite,
    /// It fits nothing that stable Rust can make.
    Unknown,
}

/// A line of a record that the recorder does not write.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[error("a record has the line `{line}`")]
pub struct RecordError {
    line: String,
}

/// Why a record cannot stand for the call, though it has its input.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RecordFault {
    #[error("the macro panicked")]
    Panicked,
    #[error("nobody knows whose word `{0}` is")]
    Unknown(String),
    #[error("it has `$crate` and did not get it")]
    Crate,
    /// rustc's parser skips a group that a procedural macro has made, and one of `macro_rules!` counts. The record does not say
    /// which one it is.
    #[error("it has `{0}` in a group without brackets")]
    Group(String),
}

impl Word {
    fn read(line: &str) -> Option<Self> {
        let (kind, text) = match line.split_once(' ') {
            Some((kind, text)) => (kind, text),
            None => (line, ""),
        };
        let bracket = |kind| {
            text.is_empty().then(|| Self {
                kind,
                text: String::new(),
            })
        };
        match kind {
            "i" => Some(Self {
                kind: WordKind::Ident,
                text: text.to_string(),
            }),
            "l" => Some(Self {
                kind: WordKind::Literal,
                text: unescaped(text)?,
            }),
            "p" | "j" => Some(Self {
                kind: WordKind::Punct { joint: kind == "j" },
                text: text.to_string(),
            }),
            "(" => bracket(WordKind::Open(Side::Paren)),
            ")" => bracket(WordKind::Close(Side::Paren)),
            "[" => bracket(WordKind::Open(Side::Square)),
            "]" => bracket(WordKind::Close(Side::Square)),
            "{" => bracket(WordKind::Open(Side::Brace)),
            "}" => bracket(WordKind::Close(Side::Brace)),
            "<" => bracket(WordKind::Open(Side::None)),
            ">" => bracket(WordKind::Close(Side::None)),
            _ => None,
        }
    }
}

impl Whose {
    fn read(text: &str) -> Option<Self> {
        Some(match text {
            "c" => Self::CallSite,
            "m" => Self::MixedSite,
            "?" => Self::Unknown,
            _ => match text.split_at_checked(1)? {
                ("=", number) => Self::Token(number.parse().ok()?),
                ("~", number) => Self::ContextOf(number.parse().ok()?),
                _ => return None,
            },
        })
    }
}

/// The recorder writes a line for each token, so the line breaks in a literal are written as `\n`.
fn unescaped(text: &str) -> Option<String> {
    let mut made = String::new();
    let mut letters = text.chars();
    while let Some(letter) = letters.next() {
        made.push(match letter {
            '\\' => match letters.next()? {
                'n' => '\n',
                'r' => '\r',
                '\\' => '\\',
                _ => return None,
            },
            letter => letter,
        });
    }
    Some(made)
}

impl RecordedCall {
    /// Reads what the recorder wrote between the line that names the macro and `END`. `xtask/src/record_macros/recorder.rs` says
    /// how it writes.
    pub fn read<'a>(lines: impl IntoIterator<Item = &'a str>) -> Result<Self, RecordError> {
        let mut inputs: Vec<Vec<Word>> = Vec::new();
        let mut answer: Option<Vec<MadeWord>> = None;
        let mut has_end = false;
        for line in lines {
            let wrong = || RecordError {
                line: line.to_string(),
            };
            match line {
                _ if has_end => return Err(wrong()),
                "IN" if answer.is_none() => inputs.push(Vec::new()),
                "OUT" if answer.is_none() => answer = Some(Vec::new()),
                "PANIC" if answer.is_none() => has_end = true,
                _ => match &mut answer {
                    Some(made) => {
                        let (from, word) = line.split_once(' ').ok_or_else(wrong)?;
                        made.push(MadeWord {
                            word: Word::read(word).ok_or_else(wrong)?,
                            from: Whose::read(from).ok_or_else(wrong)?,
                        });
                    }
                    None => {
                        let input = inputs.last_mut().ok_or_else(wrong)?;
                        input.push(Word::read(line).ok_or_else(wrong)?);
                    }
                },
            }
        }
        let call = Self { inputs, answer };
        match call.is_whole() {
            true => Ok(call),
            false => Err(RecordError {
                line: "END".to_string(),
            }),
        }
    }

    /// Whether the brackets fit, and each number is that of a token.
    fn is_whole(&self) -> bool {
        let count: usize = self.inputs.iter().map(Vec::len).sum();
        let made = self.answer.iter().flatten();
        let is_known = made.clone().all(|made| match made.from {
            Whose::Token(number) | Whose::ContextOf(number) => number < count,
            Whose::CallSite | Whose::MixedSite | Whose::Unknown => true,
        });
        let mut inputs = self.inputs.iter();
        is_known && inputs.all(|input| has_pairs(input)) && has_pairs(made.map(|made| &made.word))
    }

    /// See [`key_of`].
    pub fn key(&self) -> String {
        let mut key = Key::default();
        for input in &self.inputs {
            for word in input {
                match word.kind {
                    WordKind::Open(Side::None) | WordKind::Close(Side::None) => {}
                    WordKind::Open(side) => key.add(side.text(true), false),
                    WordKind::Close(side) => key.add(side.text(false), false),
                    WordKind::Literal => key.add(&word.text, true),
                    WordKind::Ident | WordKind::Punct { .. } => key.add(&word.text, false),
                }
            }
            key.end_input();
        }
        key.text
    }

    /// What the macro made, for a call with these inputs. Their [`key_of`] has to be that of the record.
    ///
    /// A token that the macro passed on keeps its place and its context. `call_site` is the context of the call, and `mixed_site`
    /// that of a word of the macro.
    pub fn answer(
        &self,
        inputs: &[&Tokens],
        call_site: Context,
        mixed_site: Context,
    ) -> Result<Tokens, RecordFault> {
        let made = self.answer.as_ref().ok_or(RecordFault::Panicked)?;
        let given = self.given(inputs);
        let mut writer = Writer::default();
        let mut index = 0;
        while let Some(MadeWord { word, from }) = made.get(index) {
            index += 1;
            let known = match from {
                Whose::Token(number) | Whose::ContextOf(number) => given[*number],
                Whose::CallSite | Whose::MixedSite | Whose::Unknown => None,
            };
            let context = match (from, known) {
                (Whose::CallSite, _) => call_site,
                (Whose::MixedSite, _) => mixed_site,
                (Whose::Token(_) | Whose::ContextOf(_), Some(token)) => token.context(),
                (Whose::Unknown | Whose::Token(_) | Whose::ContextOf(_), _) => {
                    // Brackets have no context of their own.
                    match word.kind {
                        WordKind::Open(_) | WordKind::Close(_) => call_site,
                        _ => return Err(RecordFault::Unknown(word.text.clone())),
                    }
                }
            };
            let origin = match (from, known) {
                (Whose::Token(_), Some(token)) => token.origin_if(&word.text),
                _ => None,
            };
            match word.kind {
                WordKind::Open(Side::None) => {
                    let end = index + len_inside(&made[index..]);
                    let before = index.checked_sub(2).and_then(|at| made.get(at));
                    let before = before.filter(|made| !matches!(made.word.kind, WordKind::Open(_)));
                    let after = made.get(end + 1);
                    let after = after.filter(|made| !matches!(made.word.kind, WordKind::Close(_)));
                    if let Some(word) = loose_word(before, &made[index..end], after) {
                        return Err(RecordFault::Group(word));
                    }
                }
                WordKind::Close(Side::None) => {}
                WordKind::Open(side) => writer.open(side.bracket(), origin, context),
                WordKind::Close(side) => writer.close(side.bracket(), origin, context),
                WordKind::Literal => {
                    writer.word_from(TokenKind::Literal, &word.text, origin, context)
                }
                WordKind::Ident if word.text == "$crate" => {
                    let kind = known.map(|token| token.kind());
                    let Some(TokenKind::Crate(package)) = kind else {
                        return Err(RecordFault::Crate);
                    };
                    writer.word_from(TokenKind::Crate(package), "crate", origin, context);
                }
                WordKind::Ident => writer.word_from(TokenKind::Ident, &word.text, origin, context),
                WordKind::Punct { .. } if word.text == "'" => {
                    let name = made.get(index).filter(|it| it.word.kind == WordKind::Ident);
                    let name = name.ok_or_else(|| RecordFault::Unknown(word.text.clone()))?;
                    index += 1;
                    let text = format!("'{}", name.word.text);
                    let origin = match (from, known) {
                        (Whose::Token(_), Some(token)) => token.origin_if(&text),
                        _ => None,
                    };
                    writer.word_from(TokenKind::Lifetime, &text, origin, context);
                }
                WordKind::Punct { joint } => writer.punct(&word.text, joint, origin, context),
            }
        }
        Ok(writer.finish())
    }

    /// For each token of the record, the one of the call that stands there. `None` for a group without brackets.
    fn given<'a>(&self, inputs: &[&'a Tokens]) -> Vec<Option<Given<'a>>> {
        let mut given = Vec::new();
        for (words, tokens) in self.inputs.iter().zip(inputs) {
            let mut here = (0..tokens.len()).filter(|at| !is_group(tokens, *at));
            let mut in_lifetime = None;
            for word in words {
                given.push(match word.kind {
                    WordKind::Open(Side::None) | WordKind::Close(Side::None) => None,
                    _ => match in_lifetime.take() {
                        Some(token) => Some(token),
                        None => {
                            let at = here.next().expect("the key is the same");
                            let token = Given { tokens, at };
                            in_lifetime = (word.text == "'").then_some(token);
                            Some(token)
                        }
                    },
                });
            }
        }
        given
    }
}

/// Whether each bracket is closed by its own kind.
fn has_pairs<'a>(words: impl IntoIterator<Item = &'a Word>) -> bool {
    let mut open = Vec::new();
    words.into_iter().all(|word| match word.kind {
        WordKind::Open(side) => {
            open.push(side);
            true
        }
        WordKind::Close(side) => open.pop() == Some(side),
        WordKind::Ident | WordKind::Punct { .. } | WordKind::Literal => true,
    }) && open.is_empty()
}

/// A token of the call.
#[derive(Clone, Copy)]
struct Given<'a> {
    tokens: &'a Tokens,
    at: usize,
}

impl Given<'_> {
    fn token(self) -> Token {
        *self.tokens.get(self.at).expect("it is a token")
    }

    fn kind(self) -> TokenKind {
        self.token().kind
    }

    fn context(self) -> Context {
        self.token().context
    }

    /// Where it is written, if the macro has not put another word in its place.
    fn origin_if(self, text: &str) -> Option<crate::tokens::Origin> {
        let is_same = match self.kind() {
            TokenKind::Open(_) | TokenKind::Close(_) => true,
            TokenKind::Crate(_) => text == "$crate",
            _ => {
                let own = self.tokens.text_of(self.at);
                own == text || value_of(own).is_some_and(|own| Some(own) == value_of(text))
            }
        };
        is_same.then(|| self.token().origin)
    }
}

fn is_group(tokens: &Tokens, at: usize) -> bool {
    let kind = tokens.get(at).map(|token| token.kind);
    matches!(
        kind,
        Some(
            TokenKind::Open(Bracket::Fragment { .. }) | TokenKind::Close(Bracket::Fragment { .. })
        )
    )
}

/// How many words stand before the end of the group that was just opened.
fn len_inside(words: &[MadeWord]) -> usize {
    let mut depth = 0;
    let end = words.iter().position(|made| {
        match made.word.kind {
            WordKind::Open(_) => depth += 1,
            WordKind::Close(_) if depth == 0 => return true,
            WordKind::Close(_) => depth -= 1,
            WordKind::Ident | WordKind::Punct { .. } | WordKind::Literal => {}
        }
        false
    });
    end.expect("the brackets fit")
}

/// A word in a group without brackets that can bind to what is outside of it, if the group did not count. `before` and `after`
/// are the words around the group, if they are not brackets around it.
fn loose_word(
    before: Option<&MadeWord>,
    inside: &[MadeWord],
    after: Option<&MadeWord>,
) -> Option<String> {
    const WORDS: [&str; 12] = [
        "as", "return", "break", "yield", "move", "let", "if", "match", "dyn", "impl", "async",
        "static",
    ];
    fn text(made: Option<&MadeWord>) -> Option<&str> {
        made.map(|made| made.word.text.as_str())
    }
    // Nothing binds over these.
    let is_apart = matches!(text(before), None | Some("," | ";" | "="))
        && matches!(text(after), None | Some("," | ";"));
    if is_apart {
        return None;
    }
    let binds_to_end = match after.map(|after| after.word.kind) {
        Some(WordKind::Open(_)) => true,
        Some(WordKind::Punct { .. }) => matches!(text(after), Some("." | "?")),
        _ => false,
    };
    let mut depth = 0;
    // How many `<` are open: `Vec<T>` has both, and `a < b` has not.
    let mut angles = 0_usize;
    let mut last: Option<&Word> = None;
    for (at, MadeWord { word, .. }) in inside.iter().enumerate() {
        let is_outside = depth == 0;
        match word.kind {
            WordKind::Open(_) => depth += 1,
            WordKind::Close(_) => depth -= 1,
            _ => {}
        }
        if !is_outside {
            last = Some(word);
            continue;
        }
        let text = word.text.as_str();
        let is_first = last.is_none_or(|last| matches!(last.kind, WordKind::Punct { .. }));
        let is_loose = match word.kind {
            WordKind::Punct { .. } => match text {
                ":" | "!" | "#" | "'" | "," => false,
                "&" | "*" if is_first => binds_to_end,
                "<" => {
                    angles += 1;
                    false
                }
                ">" if last.is_some_and(|last| last.text == "-") => false,
                ">" if angles > 0 => {
                    angles -= 1;
                    false
                }
                "-" => inside.get(at + 1).is_none_or(|next| next.word.text != ">"),
                _ => true,
            },
            WordKind::Ident => WORDS.contains(&text),
            WordKind::Literal | WordKind::Open(_) | WordKind::Close(_) => false,
        };
        if is_loose {
            return Some(text.to_string());
        }
        last = Some(word);
    }
    (angles > 0).then(|| "<".to_string())
}

impl Side {
    fn text(self, open: bool) -> &'static str {
        match (self, open) {
            (Self::Paren, true) => "(",
            (Self::Paren, false) => ")",
            (Self::Square, true) => "[",
            (Self::Square, false) => "]",
            (Self::Brace, true) => "{",
            (Self::Brace, false) => "}",
            (Self::None, _) => "",
        }
    }

    fn bracket(self) -> Bracket {
        match self {
            Self::Paren => Bracket::Paren,
            Self::Square => Bracket::Square,
            Self::Brace => Bracket::Brace,
            Self::None => Bracket::Fragment {
                kind: Fragment::Tt,
                mark: Mark::Nothing,
            },
        }
    }
}

/// The input of a call, in a form in which that of the record and that of the source are the same text if the tokens are.
///
/// Three things are not compared. Whether a sign is joint: `proc_macro2` and rustc do not agree on it before `'`. Groups without
/// brackets: rustc drops some. How the text of a comment is quoted: only its value counts. Two records that differ in nothing
/// else have one key, so whoever looks one up has to take none if they say different things.
pub fn key_of(inputs: &[&Tokens]) -> String {
    let mut key = Key::default();
    for input in inputs {
        for at in 0..input.len() {
            let token = input.get(at).expect("it is a token");
            match token.kind {
                TokenKind::Open(Bracket::Fragment { .. })
                | TokenKind::Close(Bracket::Fragment { .. }) => {}
                TokenKind::Crate(_) => key.add("$crate", false),
                TokenKind::Literal => key.add(input.text_of(at), true),
                TokenKind::Lifetime => {
                    key.add("'", false);
                    key.add(&input.text_of(at)[1..], false);
                }
                TokenKind::Ident
                | TokenKind::Own(_)
                | TokenKind::Punct { .. }
                | TokenKind::Open(_)
                | TokenKind::Close(_) => key.add(input.text_of(at), false),
            }
        }
        key.end_input();
    }
    key.text
}

#[derive(Default)]
struct Key {
    text: String,
    /// The last two words.
    before: [String; 2],
}

impl Key {
    fn add(&mut self, word: &str, is_literal: bool) {
        let is_doc = is_literal && self.before[0] == "doc" && self.before[1] == "=";
        match value_of(word).filter(|_| is_doc) {
            Some(value) => self.text += &format!("{value:?}"),
            // No word but a literal has a line break, and there it stands between its quotes.
            None => self.text += word,
        }
        self.text.push('\n');
        self.before.swap(0, 1);
        self.before[1] = word.to_string();
    }

    fn end_input(&mut self) {
        self.text += "\n\n";
        self.before = Default::default();
    }
}

/// The value of `"text"` and `r"text"`.
fn value_of(literal: &str) -> Option<String> {
    if !literal.starts_with(['"', 'r']) {
        return None;
    }
    let text: syn::LitStr = syn::parse_str(literal).ok()?;
    text.suffix().is_empty().then(|| text.value())
}
