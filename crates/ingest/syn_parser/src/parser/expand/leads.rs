//! Whether a macro leads to a file that nobody names beside its call.
//!
//! rustc looks for the file of an `include!` and of a `mod name;` from the place where the outermost macro is called
//! (`Session::resolve_path`, and `mod_file_path` with the folder of the module around the call). So a macro of one package can mean
//! a file of another one, and a macro that is written in one module a file beside another module.

use std::collections::HashSet;

use proc_macro2::{Delimiter, Group, Ident, TokenStream, TokenTree};
use syn::ext::IdentExt as _;

/// What some macros can do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Leads {
    pub(super) to: To,
    /// Whether they can write a `mod name;` or a `mod name { .. }` anew that they are given: in another module, with a `#[path]`,
    /// or from its parts. Then it means another file.
    pub(super) rewrites: bool,
    /// Whether they give another macro a `mod name { .. }`, which that one can write anew.
    pub(super) gives_module: bool,
    /// Whether a text in them is a path out of the package with the call. It counts if anything leads to a file.
    pub(super) has_way_out: bool,
    /// Whether they write a macro: it can keep the word that one call gives it, and get the path in another.
    pub(super) makes_macro: bool,
}

/// Where the files are that a macro can lead to. The later one counts if there are several.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum To {
    #[default]
    Nowhere,
    /// To what the build script of the caller wrote.
    Written,
    /// Into the package with the call.
    InPackage,
    Anywhere,
}

/// Which macros count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Of {
    /// All that a package writes, for itself.
    Itself,
    /// Those that others can call: with `#[macro_export]`, or `macro`.
    Others,
    /// Those too, and what a package writes that a procedural macro uses: in a macro such as `quote!`, and in its texts. A
    /// `mod` or an `include!` that it makes without writing it is not seen.
    Code,
}

/// What stands around some tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Around {
    /// The branches of a macro that counts: `(..) => { .. }`.
    Rules,
    /// What such a macro writes, or what becomes code of others.
    Macro,
    /// What it gives to another macro, which can take it apart and put it together anew.
    Given,
    /// A file or a module: a macro called here makes items of the package itself.
    Items,
    Code,
}

impl From<To> for Leads {
    fn from(to: To) -> Self {
        Self {
            to,
            ..Self::default()
        }
    }
}

impl Leads {
    /// What both can do.
    pub(super) fn with(self, other: Self) -> Self {
        Self {
            to: self.to.max(other.to),
            rewrites: self.rewrites || other.rewrites,
            gives_module: self.gives_module || other.gives_module,
            has_way_out: self.has_way_out || other.has_way_out,
            makes_macro: self.makes_macro || other.makes_macro,
        }
    }

    /// Of a file. What is no Rust has no macro.
    pub(super) fn of(text: &str, of: Of) -> Self {
        // A package of procedural macros, or one that they use, can have others too.
        let others = match of {
            Of::Code => Self::of(text, Of::Others),
            Of::Itself | Of::Others => Self::default(),
        };
        // `use std::include as other` needs no macro.
        if of != Of::Code && !text.contains("macro") && !text.contains("include") {
            return Self::default();
        }
        let tokens = text.parse();
        let found = tokens.map_or(Self::default(), |tokens| {
            Self::in_tokens(tokens, of, Around::Items, &Branches::default())
        });
        others.with(match of {
            // What a procedural macro puts together out of parts is not seen.
            Of::Code => Self {
                gives_module: false,
                has_way_out: false,
                makes_macro: false,
                ..found
            },
            Of::Itself | Of::Others => found,
        })
    }

    /// `branches`: of the macro around, if its branches were seen.
    fn in_tokens(tokens: TokenStream, of: Of, around: Around, branches: &Branches) -> Self {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let tokens = Tokens(&tokens);
        let is_made = matches!(around, Around::Macro | Around::Given);
        let has_parts = around == Around::Macro && of != Of::Code;
        let mut found = Self {
            rewrites: has_parts && tokens.is_line_of_parts(tokens.0.len(), false, branches),
            ..Self::default()
        };
        // Whether an attribute before this lets others call the macro, or nobody knows.
        let mut is_exported = false;
        for (at, token) in tokens.0.iter().enumerate() {
            let here = match token {
                TokenTree::Group(group) if tokens.is_attribute(at) => {
                    let text = group.stream().to_string();
                    is_exported |= text.contains("macro_export") || text.contains('$');
                    match is_made && !text.starts_with("doc") {
                        true => Self::by_path(group, branches),
                        false => Self::default(),
                    }
                }
                // What a macro is called with is only compared with this.
                TokenTree::Group(_) if around == Around::Rules && tokens.is_matcher(at) => {
                    Self::default()
                }
                // `Token![mod]` is a type of `syn`, and no line comes from it.
                TokenTree::Group(word)
                    if tokens.is_call(at) && is_keyword(&tokens.0[at - 2], word.stream()) =>
                {
                    Self::default()
                }
                TokenTree::Group(group) => {
                    let counts = is_made || is_exported || of == Of::Itself;
                    let defined = tokens.defined_at(at, counts);
                    let makes_macro = is_made && defined.is_some();
                    let inside = match (around, defined) {
                        (Around::Given, _) => Around::Given,
                        (_, Some(inside)) => inside,
                        (Around::Rules, None) => Around::Macro,
                        (Around::Macro, None) => match tokens.is_given(at, of) {
                            true => Around::Given,
                            false => Around::Macro,
                        },
                        (Around::Items, None) => match tokens.item_before(at) {
                            true => Around::Items,
                            false if of == Of::Code && tokens.is_call(at) => Around::Macro,
                            false => Around::Code,
                        },
                        (Around::Code, None) => match of == Of::Code && tokens.is_call(at) {
                            true => Around::Macro,
                            false => Around::Code,
                        },
                    };
                    is_exported = false;
                    // A macro with the name of the one in `syn` that puts in what it is given is another one.
                    let is_other = inside == Around::Rules
                        && at > 0
                        && tokens.is_word(at - 1, "Token")
                        && puts_in(group.stream());
                    let inner = match inside {
                        Around::Rules => Some(Branches::of(group.stream())),
                        _ => None,
                    };
                    let inner = inner.as_ref().unwrap_or(branches);
                    let to = match is_other {
                        true => To::InPackage,
                        false => To::Nowhere,
                    };
                    Self::in_tokens(group.stream(), of, inside, inner).with(Self {
                        to,
                        makes_macro,
                        ..Self::default()
                    })
                }
                TokenTree::Ident(word) if is(word, "include") && !tokens.is_gap(at) => {
                    match tokens.0.get(at + 2) {
                        Some(TokenTree::Group(argument)) if tokens.is(at + 1, '!') => match is_made
                        {
                            true => Self::by_argument(argument.stream()),
                            false => Self::default(),
                        },
                        // `use std::include as other`
                        _ if is_made || tokens.is_word(at + 1, "as") => Self::from(To::InPackage),
                        _ => Self::default(),
                    }
                }
                TokenTree::Ident(word) if is_made && is(word, "mod") && !tokens.is_gap(at) => {
                    match block_of(&tokens.0[at + 1..]) {
                        // `mod name { $($item)* }`
                        Some(block) => Self {
                            rewrites: has_gap(block.stream()),
                            gives_module: around == Around::Given,
                            ..Self::default()
                        },
                        None => Self::from(To::InPackage),
                    }
                }
                TokenTree::Literal(one) => {
                    let text = text_of(&one.to_string()).unwrap_or_default();
                    let to = match of {
                        Of::Code => Self::in_text(&text),
                        Of::Itself | Of::Others => Self::default(),
                    };
                    to.with(Self {
                        has_way_out: is_made && has_way_out(&text),
                        ..Self::default()
                    })
                }
                TokenTree::Punct(sign) if sign.as_char() == ';' => {
                    is_exported = false;
                    Self {
                        rewrites: has_parts && tokens.is_line_of_parts(at, true, branches),
                        ..Self::default()
                    }
                }
                TokenTree::Ident(_) | TokenTree::Punct(_) => Self::default(),
            };
            found = found.with(here);
        }
        found
    }

    /// What a procedural macro can write as a text. A word alone is a name, as in a list of all keywords.
    fn in_text(text: &str) -> Self {
        if !text.contains([';', '!', '=']) {
            return Self::default();
        }
        match text.parse() {
            Ok(tokens) => Self::in_tokens(tokens, Of::Code, Around::Macro, &Branches::default()),
            Err(_) if text.contains("include!") => Self::from(To::Anywhere),
            Err(_) => Self::default(),
        }
    }

    /// `#[path = ".."]`, also in a `cfg_attr`: it can stand before a `mod name;` that the macro is given. And a word for an attribute
    /// macro.
    fn by_path(attribute: &Group, branches: &Branches) -> Self {
        let tokens: Vec<_> = attribute.stream().into_iter().collect();
        let mut found = Self {
            rewrites: Tokens(&tokens).is_attribute_of_parts() && !branches.takes(&Tokens(&tokens)),
            ..Self::default()
        };
        for (at, token) in tokens.iter().enumerate() {
            found = found.with(match token {
                TokenTree::Group(group) => Self::by_path(group, branches),
                TokenTree::Ident(word) if is(word, "path") && matches!(tokens.get(at + 1), Some(TokenTree::Punct(sign)) if sign.as_char() == '=') => {
                    Self::by_argument(tokens[at + 2..].iter().cloned().collect())
                }
                TokenTree::Ident(word) if is(word, "include") || is(word, "mod") => {
                    Self::from(To::InPackage)
                }
                // `#[$name = ".."]`
                TokenTree::Literal(one) => Self {
                    has_way_out: text_of(&one.to_string()).is_some_and(|text| has_way_out(&text)),
                    ..Self::default()
                },
                _ => Self::default(),
            });
        }
        found
    }

    /// By what stands in an `include!`: the path, or what makes it.
    fn by_argument(argument: TokenStream) -> Self {
        let mut texts = Vec::new();
        texts_in(argument, &mut texts);
        let has = |name: &str| texts.iter().any(|text| text == name);
        let starts = |start: &str| texts.iter().any(|text| text.starts_with(start));
        Self::from(match () {
            () if texts.concat().contains("..") => To::Anywhere,
            () if has("OUT_DIR") => To::Written,
            // Its tests and examples are looked at only if something leads anywhere.
            () if has("CARGO_MANIFEST_DIR") && starts("/src/") => To::InPackage,
            () if has("CARGO_MANIFEST_DIR") || starts("/") => To::Anywhere,
            () => To::InPackage,
        })
    }
}

/// Whether the word is this one, also as `r#include`.
pub(super) fn is(word: &Ident, wanted: &str) -> bool {
    word.unraw() == wanted
}

/// The block of `name { .. }`, `$name { .. }` or `[<a $name>] { .. }` after the word `mod`. With it the word means no file.
fn block_of(rest: &[TokenTree]) -> Option<&Group> {
    let after = match rest {
        [TokenTree::Punct(sign), TokenTree::Ident(_), after @ ..]
            if ['$', '#'].contains(&sign.as_char()) =>
        {
            after
        }
        [TokenTree::Ident(_) | TokenTree::Group(_), after @ ..] => after,
        _ => return None,
    };
    match after.first() {
        Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Brace => Some(group),
        _ => None,
    }
}

/// Whether `$(..)*` has attributes alone.
fn has_only_attributes(repeated: &Group) -> bool {
    let tokens: Vec<_> = repeated.stream().into_iter().collect();
    let tokens = Tokens(&tokens);
    tokens.0.iter().enumerate().all(|(at, token)| match token {
        TokenTree::Group(_) => tokens.is_attribute(at),
        TokenTree::Punct(sign) => sign.as_char() == '#',
        TokenTree::Ident(_) | TokenTree::Literal(_) => false,
    })
}

/// Whether `$(..)*` has nothing that is written here.
fn has_only_parts(repeated: &Group) -> bool {
    let tokens: Vec<_> = repeated.stream().into_iter().collect();
    let tokens = Tokens(&tokens);
    tokens.0.iter().enumerate().all(|(at, token)| match token {
        TokenTree::Group(group) => tokens.is_gap(at) && has_only_parts(group),
        TokenTree::Ident(_) => tokens.is_gap(at),
        TokenTree::Punct(sign) => ['$', '*', '+', '?'].contains(&sign.as_char()),
        TokenTree::Literal(_) => false,
    })
}

/// Whether something is put into these items, as `$name` or `#name`. Not what only becomes an argument of a macro.
fn has_gap(tokens: TokenStream) -> bool {
    let tokens: Vec<_> = tokens.into_iter().collect();
    let tokens = Tokens(&tokens);
    tokens.0.iter().enumerate().any(|(at, token)| match token {
        TokenTree::Punct(sign) if sign.as_char() == '$' => true,
        TokenTree::Punct(sign) if sign.as_char() == '#' => match tokens.0.get(at + 1) {
            Some(TokenTree::Group(group)) => group.delimiter() == Delimiter::Parenthesis,
            Some(TokenTree::Ident(_)) => true,
            _ => false,
        },
        TokenTree::Group(group) => !tokens.is_call(at) && has_gap(group.stream()),
        _ => false,
    })
}

/// Whether one of these branches writes something that it is given.
fn puts_in(rules: TokenStream) -> bool {
    fn has_name(tokens: TokenStream) -> bool {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let tokens = Tokens(&tokens);
        tokens.0.iter().enumerate().any(|(at, token)| match token {
            TokenTree::Punct(sign) => sign.as_char() == '$' && !tokens.is_word(at + 1, "crate"),
            TokenTree::Group(group) => has_name(group.stream()),
            TokenTree::Ident(_) | TokenTree::Literal(_) => false,
        })
    }
    let rules: Vec<_> = rules.into_iter().collect();
    let rules = Tokens(&rules);
    rules.0.iter().enumerate().any(|(at, token)| match token {
        TokenTree::Group(body) => rules.is(at.wrapping_sub(1), '>') && has_name(body.stream()),
        TokenTree::Ident(_) | TokenTree::Literal(_) | TokenTree::Punct(_) => false,
    })
}

/// Whether a macro of this name that gets these tokens is `Token![mod]`, with one word.
fn is_keyword(name: &TokenTree, given: TokenStream) -> bool {
    matches!(name, TokenTree::Ident(name) if is(name, "Token")) && given.into_iter().count() == 1
}

/// Whether a text is a path with a `..`, or a part of one.
pub(super) fn has_way_out(text: &str) -> bool {
    text.split('/').any(|part| part == "..")
}

/// The words in some tokens that a file can come from, without the names of `$name`.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Words {
    pub(super) has_include: bool,
    /// A whole `mod name;` or `mod name { .. }`
    pub(super) has_module: bool,
    /// The word `mod` without the rest
    pub(super) has_mod: bool,
    /// `Token![mod]`, which is a type of `syn` if no macro takes it apart
    pub(super) has_keyword: bool,
    /// `path = ..`
    pub(super) has_path: bool,
}

impl Words {
    /// In what the macro of this name is given.
    pub(super) fn given(name: &TokenTree, tokens: TokenStream) -> Self {
        let mut words = Self::of(tokens.clone());
        if is_keyword(name, tokens) {
            words.has_keyword = std::mem::take(&mut words.has_mod);
        }
        words
    }

    pub(super) fn of(tokens: TokenStream) -> Self {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let tokens = Tokens(&tokens);
        let mut words = Self::default();
        for (at, token) in tokens.0.iter().enumerate() {
            match token {
                TokenTree::Group(group) => {
                    let inner = match tokens.is_call(at) {
                        true => Self::given(&tokens.0[at - 2], group.stream()),
                        false => Self::of(group.stream()),
                    };
                    words.has_include |= inner.has_include;
                    words.has_module |= inner.has_module;
                    words.has_mod |= inner.has_mod;
                    words.has_keyword |= inner.has_keyword;
                    words.has_path |= inner.has_path;
                }
                TokenTree::Ident(_) if tokens.is_gap(at) => {}
                TokenTree::Ident(word) => {
                    words.has_include |= is(word, "include");
                    words.has_path |= is(word, "path") && tokens.is(at + 1, '=');
                    if is(word, "mod") {
                        let is_whole = tokens.is_name(at + 1)
                            && (tokens.is(at + 2, ';') || block_of(&tokens.0[at + 1..]).is_some());
                        words.has_module |= is_whole;
                        words.has_mod |= !is_whole;
                    }
                }
                TokenTree::Punct(_) | TokenTree::Literal(_) => {}
            }
        }
        words
    }
}

/// What the branches of a `macro_rules!` are called with.
#[derive(Default)]
struct Branches {
    /// Names with a kind that is no single word, as in `$a:ty`. What is put in for one of them stays one thing for rustc.
    others: HashSet<String>,
    /// Names that can be a word: `$a:ident`, `$a:tt`.
    words: HashSet<String>,
    /// The tokens of each matcher, without the kinds.
    matchers: Vec<String>,
}

impl Branches {
    fn of(rules: TokenStream) -> Self {
        let rules: Vec<_> = rules.into_iter().collect();
        let rules = Tokens(&rules);
        let mut branches = Self::default();
        for (at, token) in rules.0.iter().enumerate() {
            if let TokenTree::Group(matcher) = token
                && rules.is_matcher(at)
            {
                let text = branches.add(matcher.stream());
                branches.matchers.push(text);
            }
        }
        branches
    }

    fn add(&mut self, matcher: TokenStream) -> String {
        let tokens: Vec<_> = matcher.into_iter().collect();
        let tokens = Tokens(&tokens);
        let mut text = String::new();
        let mut at = 0;
        while let Some(token) = tokens.0.get(at) {
            match token {
                TokenTree::Group(group) => {
                    let inner = self.add(group.stream());
                    text.push_str(&in_brackets(group, &inner));
                }
                TokenTree::Ident(name) if tokens.is_gap(at) && tokens.is(at + 1, ':') => {
                    let kind = tokens.0.get(at + 2).map(ToString::to_string);
                    let is_word = matches!(kind.as_deref(), Some("ident" | "tt") | None);
                    let names = if is_word {
                        &mut self.words
                    } else {
                        &mut self.others
                    };
                    names.insert(name.to_string());
                    text.push_str(&format!("{name} "));
                    at += 2;
                }
                other => text.push_str(&format!("{other} ")),
            }
            at += 1;
        }
        text
    }

    /// Whether what is put in for `$name` can be the word `mod`. One that no matcher has is of a macro around.
    fn can_be_word(&self, name: &Ident) -> bool {
        let name = name.to_string();
        self.words.contains(&name) || !self.others.contains(&name)
    }

    /// Whether these tokens stand the same way in a matcher. Then who calls the macro has written them beside each other.
    fn takes(&self, tokens: &Tokens) -> bool {
        let text = format!("[ {}] ", in_order(tokens.0));
        self.matchers.iter().any(|matcher| matcher.contains(&text))
    }
}

fn in_order(tokens: &[TokenTree]) -> String {
    let texts = tokens.iter().map(|token| match token {
        TokenTree::Group(group) => {
            let inner: Vec<_> = group.stream().into_iter().collect();
            in_brackets(group, &in_order(&inner))
        }
        other => format!("{other} "),
    });
    texts.collect()
}

fn in_brackets(group: &Group, inner: &str) -> String {
    match group.delimiter() {
        Delimiter::Parenthesis => format!("( {inner}) "),
        Delimiter::Bracket => format!("[ {inner}] "),
        Delimiter::Brace => format!("{{ {inner}}} "),
        Delimiter::None => inner.to_string(),
    }
}

/// The tokens beside each other, by their place.
struct Tokens<'a>(&'a [TokenTree]);

impl Tokens<'_> {
    fn is(&self, at: usize, sign: char) -> bool {
        matches!(self.0.get(at), Some(TokenTree::Punct(one)) if one.as_char() == sign)
    }

    fn is_word(&self, at: usize, wanted: &str) -> bool {
        matches!(self.0.get(at), Some(TokenTree::Ident(word)) if word == wanted)
    }

    /// Whether this is what is put in here: the name of `$name`, or what stands in `$(..)*`.
    fn is_gap(&self, at: usize) -> bool {
        at > 0 && self.is(at - 1, '$')
    }

    fn is_name(&self, at: usize) -> bool {
        matches!(self.0.get(at), Some(TokenTree::Ident(_)))
    }

    /// `#[..]` or `#![..]`
    fn is_attribute(&self, at: usize) -> bool {
        let is_list = matches!(&self.0[at], TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket);
        is_list
            && at > 0
            && (self.is(at - 1, '#') || at > 1 && self.is(at - 1, '!') && self.is(at - 2, '#'))
    }

    /// Whether this is what stands in the brackets of `name!(..)`.
    fn is_call(&self, at: usize) -> bool {
        at > 1 && self.is(at - 1, '!') && self.is_name(at - 2)
    }

    /// Whether what ends before this can be a `mod name;` by what is put in: `$name` or `$(..)*` and then more of them, or one word.
    /// `has_end`: whether a `;` ends it. If not, one of them has to be that too.
    fn is_line_of_parts(&self, end: usize, has_end: bool, branches: &Branches) -> bool {
        let (mut parts, mut words, mut is_repeated) = (0, 0, false);
        let mut at = end;
        // Backwards. In the end, whether a part is the first.
        let mut is_first = false;
        while let Some(before) = at.checked_sub(1) {
            let back = match &self.0[before] {
                TokenTree::Ident(_) => 2,
                // `$(..)*` and `$(..),*`
                TokenTree::Punct(sign) if ['*', '+', '?'].contains(&sign.as_char()) => {
                    if self.is_put_in(at, 3) { 3 } else { 4 }
                }
                // `$(..);*` up to its `;`
                TokenTree::Group(_) if before + 1 == end && has_end => 2,
                TokenTree::Punct(sign) if sign.as_char() == ';' => break,
                // An item or an attribute before it
                TokenTree::Group(_) => break,
                TokenTree::Punct(_) | TokenTree::Literal(_) => return false,
            };
            let is_part = self.is_put_in(at, back);
            let repeated = match is_part.then(|| &self.0[at - back + 1]) {
                Some(TokenTree::Group(group)) => Some(group),
                _ => None,
            };
            match &self.0[before] {
                // `$(#[$a])*`
                _ if repeated.is_some_and(has_only_attributes) => break,
                _ if repeated.is_some_and(|group| !has_only_parts(group)) => return false,
                TokenTree::Ident(name) if is_part && !branches.can_be_word(name) => break,
                TokenTree::Ident(_) if is_part => {
                    (at, parts, is_first) = (at - back, parts + 1, true)
                }
                _ if repeated.is_some() => {
                    (at, parts, is_first, is_repeated) = (at - back, parts + 1, true, true);
                }
                TokenTree::Ident(word) if word == "pub" => break,
                // That one is asked by itself.
                TokenTree::Ident(word) if word == "mod" => return false,
                TokenTree::Ident(_) => (at, words, is_first) = (before, words + 1, false),
                TokenTree::Group(_) | TokenTree::Punct(_) | TokenTree::Literal(_) => return false,
            }
        }
        let needed = if has_end { 2 } else { 3 };
        is_first && words < 2 && (has_end && is_repeated || parts + words >= needed)
    }

    /// Whether the words of an attribute are put in apart from each other, as in `#[$name = $value]`. What is put in as one,
    /// as in `#[$meta]` and `#[$($part)*]`, was written like that where it comes from.
    fn is_attribute_of_parts(&self) -> bool {
        self.0.iter().enumerate().any(|(at, token)| {
            let after = match token {
                TokenTree::Ident(_) if self.is_gap(at) => at + 1,
                TokenTree::Group(_) if self.is_gap(at) => at + 2,
                _ => return false,
            };
            self.is(after, '=') || self.is(after, '$')
        })
    }

    /// Whether the sign for something that is put in stands so many tokens before this.
    fn is_put_in(&self, at: usize, back: usize) -> bool {
        at >= back && (self.is(at - back, '$') || self.is(at - back, '#'))
    }

    /// Whether another macro can get this: what stands after a `!`, also of `$($name)*!`, and in brackets other than those of
    /// `$(..)*` and `#(..)*`. An item in it would not stand where items can.
    fn is_given(&self, at: usize, of: Of) -> bool {
        let is_block =
            matches!(&self.0[at], TokenTree::Group(group) if group.delimiter() == Delimiter::Brace);
        let is_after = |sign| at > 0 && self.is(at - 1, sign);
        match is_block || of == Of::Code {
            true => is_after('!'),
            false => !is_after('$') && !is_after('#'),
        }
    }

    /// `(..) =>`
    fn is_matcher(&self, at: usize) -> bool {
        self.is(at + 1, '=') && self.is(at + 2, '>')
    }

    /// What is in it if this stands in `macro_rules! name { .. }`, also with a `$name`, or in `macro name(..) { .. }`. `counts`:
    /// whether a `macro_rules!` here does.
    fn defined_at(&self, at: usize, counts: bool) -> Option<Around> {
        let is_before = |back: usize, word| at >= back && self.is_word(at - back, word);
        let is_block =
            matches!(&self.0[at], TokenTree::Group(group) if group.delimiter() == Delimiter::Brace);
        match () {
            () if is_before(3, "macro_rules") || is_before(4, "macro_rules") => {
                counts.then_some(Around::Rules)
            }
            () if is_before(2, "macro") && is_block => Some(Around::Rules),
            () if is_before(3, "macro") => Some(Around::Macro),
            () => None,
        }
    }

    /// Whether this has items again: what a macro is given that is called in the place of an item, a branch in it as `cfg_if!`
    /// has them, and `mod name { .. }`.
    fn item_before(&self, at: usize) -> bool {
        if self.is_call(at) {
            // Back over the path of the macro
            let mut start = at - 2;
            while start > 0 && (self.is_name(start - 1) || self.is(start - 1, ':')) {
                start -= 1;
            }
            return match start.checked_sub(1).map(|before| &self.0[before]) {
                None | Some(TokenTree::Group(_)) => true,
                Some(TokenTree::Punct(sign)) => sign.as_char() == ';',
                Some(TokenTree::Ident(_) | TokenTree::Literal(_)) => false,
            };
        }
        at > 1 && self.is_word(at - 2, "mod")
            || at > 0 && (self.is_attribute(at - 1) || self.is_word(at - 1, "else"))
    }
}

/// The value of a literal that is a text.
fn text_of(literal: &str) -> Option<String> {
    syn::parse_str::<syn::LitStr>(literal)
        .ok()
        .map(|text| text.value())
}

/// Each text in it, in its order.
pub(super) fn texts_in(tokens: TokenStream, texts: &mut Vec<String>) {
    for token in tokens {
        match token {
            TokenTree::Group(group) => texts_in(group.stream(), texts),
            TokenTree::Literal(one) => texts.extend(text_of(&one.to_string())),
            TokenTree::Ident(_) | TokenTree::Punct(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTHING: Leads = Leads {
        to: To::Nowhere,
        rewrites: false,
        gives_module: false,
        has_way_out: false,
        makes_macro: false,
    };
    const REWRITES: Leads = Leads {
        rewrites: true,
        ..NOTHING
    };

    const OUT: Leads = Leads {
        to: To::Anywhere,
        has_way_out: true,
        ..NOTHING
    };

    fn assert_leads(cases: &[(&str, Leads)], of: Of) {
        for (text, leads) in cases {
            assert!(text.parse::<TokenStream>().is_ok(), "{text}");
            assert_eq!(Leads::of(text, of), *leads, "{of:?}: {text}");
        }
    }

    /// Each text is the body of a macro.
    #[test]
    fn a_macro_leads_to_what_it_names() {
        let cases: [(&str, Leads); 37] = [
            ("include!(\"b.rs\");", To::InPackage.into()),
            ("$crate::include!(\"b.rs\");", To::InPackage.into()),
            ("::std::include!($n);", To::InPackage.into()),
            ("include! { $n }", To::InPackage.into()),
            (
                "include!(concat!(\"a\", stringify!($n), \".rs\"));",
                To::InPackage.into(),
            ),
            ("use std::include as load;", To::InPackage.into()),
            ("mod b;", To::InPackage.into()),
            ("$v mod $n;", To::InPackage.into()),
            ("mod [<a $n>];", To::InPackage.into()),
            ("mod $n $end", To::InPackage.into()),
            ("fn f() { mod b; }", To::InPackage.into()),
            ("#[path = \"b.rs\"] $i", To::InPackage.into()),
            ("#[path = $p] $i", To::InPackage.into()),
            (
                "#[cfg_attr(unix, path = \"b.rs\")] $i",
                To::InPackage.into(),
            ),
            (
                "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/b.rs\"));",
                To::InPackage.into(),
            ),
            (
                "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/tests/b.rs\"));",
                To::Anywhere.into(),
            ),
            ("include!(\"../b.rs\");", OUT),
            ("include!(\"/b.rs\");", To::Anywhere.into()),
            ("#[path = \"../b.rs\"] mod b;", OUT),
            (
                "include!(concat!(env!(\"OUT_DIR\"), $n));",
                To::Written.into(),
            ),
            ("include!(concat!(env!(\"OUT_DIR\"), \"/../b.rs\"));", OUT),
            ("mod a { $($i)* }", REWRITES),
            ("mod a { pub fn f() {} }", Leads::default()),
            ("include_str!(\"b.rs\")", Leads::default()),
            ("r#include!(\"b.rs\");", To::InPackage.into()),
            ("#[r#path = \"b.rs\"] $i", To::InPackage.into()),
            // A word for another macro
            ("$m!(include, \"b.rs\");", To::InPackage.into()),
            ("$m!(b mod);", To::InPackage.into()),
            ("#[$m(include)] $i", To::InPackage.into()),
            (
                "$m!(mod b {});",
                Leads {
                    gives_module: true,
                    ..NOTHING
                },
            ),
            // A path for another macro, or for a name that is given
            (
                "$m!(\"../b.rs\");",
                Leads {
                    has_way_out: true,
                    ..NOTHING
                },
            ),
            (
                "#[$a = \"../b.rs\"] $i",
                Leads {
                    has_way_out: true,
                    ..REWRITES
                },
            ),
            ("type A = Token![mod];", Leads::default()),
            (
                "macro_rules! $n { ($f:expr) => { $m!($f); } }",
                Leads {
                    makes_macro: true,
                    ..NOTHING
                },
            ),
            ("$($mod:tt)* => { $($mod)* }", Leads::default()),
            (
                "#[doc = \" mod b; include!(c)\"] fn f(path: u8) {}",
                Leads::default(),
            ),
            ("$t::path(\"mod b;\")", Leads::default()),
        ];
        for (body, leads) in cases {
            let rules = |before: &str| format!("{before} macro_rules! m {{ () => {{ {body} }} }}");
            let exported = rules("#[doc = \"m\"] #[macro_export] #[allow(unused)]");
            let made = format!("make! {{ #[$a] macro_rules! $m {{ () => {{ {body} }} }} }}");
            let new = format!("pub macro m() {{ {body} }}");
            for text in [&exported, &made, &new] {
                assert_leads(&[(text, leads)], Of::Others);
                assert_leads(&[(text, leads)], Of::Itself);
            }
            // One for the package alone
            let own = rules("#[macro_export] fn f() {}");
            assert_leads(&[(&own, leads)], Of::Itself);
            if !body.contains(" as load") {
                assert_leads(&[(&own, Leads::default())], Of::Others);
            }
        }
    }

    /// A `mod name { .. }` has all that a `mod name;` needs but the end, and a macro can take it apart. Each text is a branch.
    #[test]
    fn a_macro_can_write_a_module_anew() {
        let cases = [
            ("($k:tt $n:ident $b:tt) => { $k $n; }", REWRITES),
            ("($k:tt) => { $k b; }", REWRITES),
            ("($k:tt) => { pub $k b; }", REWRITES),
            ("($k:tt) => { fn f() {} $k b; }", REWRITES),
            ("($k:tt) => { const A: u8 = 1; $k b; }", REWRITES),
            ("($($a:tt)* $b:block) => { $($a)*; }", REWRITES),
            ("($($k:tt $n:tt $b:tt)*) => { $($k $n);*; }", REWRITES),
            ("($k:tt $n:tt $b:tt $e:tt) => { $k $n $e }", REWRITES),
            (
                "($k:tt $n:tt $b:tt $($e:tt)*) => { $k $n $($e)* }",
                REWRITES,
            ),
            ("($i:item) => { mod a { $i } }", REWRITES),
            (
                "($a:ident, $b:expr, $i:item) => { #[$a = $b] $i }",
                REWRITES,
            ),
            (
                "([$($a:tt)*] [$($b:tt)*] $i:item) => { #[$($a)* $($b)*] $i }",
                REWRITES,
            ),
            (
                "($a:ident, $i:item) => { #[cfg_attr(unix, $a = \"b.rs\")] $i }",
                REWRITES,
            ),
            // Kinds that are no word
            ("($v:vis $a:ty) => { $v $a; }", NOTHING),
            ("($a:expr, $b:block) => { $a; $b }", NOTHING),
            // All as it was given, or with something else before it
            ("($($a:tt)*) => { $($a)* }", NOTHING),
            ("($(#[$m:meta])* $i:item) => { $(#[$m])* $i }", NOTHING),
            (
                "(#[$a:ident $($b:tt)*] $i:item) => { #[$a $($b)*] $i }",
                NOTHING,
            ),
            ("($a:ident) => { use $a; }", NOTHING),
            ("($a:ident) => { return $a; }", NOTHING),
            ("($a:ident, $b:ident) => { let c = $a + $b; }", NOTHING),
            ("($a:ident, $b:ident) => { $a.$b(); }", NOTHING),
            ("($a:ident) => { $a; }", NOTHING),
            // What a macro is called with is only compared with these.
            ("(include) => {}; (mod) => {}; (mod b;) => {}", NOTHING),
        ];
        for (branches, leads) in cases {
            let text = format!("#[macro_export] macro_rules! m {{ {branches} }}");
            assert_leads(&[(&text, leads)], Of::Others);
            assert_leads(&[(&text, leads)], Of::Itself);
            assert_leads(&[(&text, leads)], Of::Code);
            let own = format!("macro_rules! m {{ {branches} }}");
            assert_leads(&[(&own, leads)], Of::Itself);
            assert_leads(&[(&own, NOTHING)], Of::Others);
        }
        // The name of the macro in `syn`, which writes a type
        let token = |branch: &str| format!("#[macro_export] macro_rules! Token {{ {branch} }}");
        let inside: Leads = To::InPackage.into();
        let syn = token("[mod] => { $crate::token::Mod }; [as] => { $crate::token::As };");
        assert_leads(&[(&syn, NOTHING)], Of::Others);
        assert_leads(&[(&token("[$k:tt] => { $k b }"), inside)], Of::Others);
    }

    /// What a macro is given, as far as a file can come from it.
    #[test]
    fn the_words_for_a_file_are_found_wherever_they_stand() {
        let none = Words::default;
        let include = Words {
            has_include: true,
            ..none()
        };
        let lone = Words {
            has_mod: true,
            ..none()
        };
        let keyword = Words {
            has_keyword: true,
            ..none()
        };
        let whole = Words {
            has_module: true,
            ..none()
        };
        let path = Words {
            has_path: true,
            ..none()
        };
        let cases = [
            ("include", &include),
            ("[::std::include] \"b.rs\"", &include),
            ("include!(\"b.rs\")", &include),
            ("r#include", &include),
            ("mod", &lone),
            ("b, mod", &lone),
            ("mod b", &lone),
            ("mod b, {}", &lone),
            ("mod $b;", &lone),
            ("Token![mod b]", &lone),
            ("pub a: Token![mod], b: u8", &keyword),
            ("{ mod b; }", &whole),
            ("mod b {}", &whole),
            ("path = \"b.rs\"", &path),
            ("#[path = \"b.rs\"]", &path),
        ];
        for (text, words) in cases {
            assert_eq!(Words::of(text.parse().unwrap()), *words, "{text}");
        }
        for text in [
            "$include",
            "$mod b;",
            "path: &std::path::Path",
            "include_str!(\"b\")",
            "\"mod b;\"",
        ] {
            assert_eq!(Words::of(text.parse().unwrap()), none(), "{text}");
        }
    }

    /// What a procedural macro makes stands in `quote!` or in a text. What it is made of itself leads to its own files.
    #[test]
    fn a_procedural_macro_leads_to_what_it_writes() {
        let inside: Leads = To::InPackage.into();
        assert_leads(
            &[
                ("fn f() { quote! { include!(\"b.rs\"); } }", inside),
                ("fn f() { quote::quote!(mod #name;) }", inside),
                ("fn f() { let a = quote! { #[path = #p] mod b; }; }", inside),
                ("fn f() { own! { mod b; } }", inside),
                ("macro_rules! own { () => { quote! { mod b; } } }", inside),
                (
                    "const A: &str = concat!(\"mod \", \"b;\", \"mod c;\");",
                    inside,
                ),
                ("fn f() { \"mod b;\".parse() }", inside),
                ("fn f() { format!(\"include!({name:?});\") }", inside),
                ("fn f() { \"include!(\\\"b.rs\" }", To::Anywhere.into()),
                ("fn f() { quote! { mod a { #(#items)* } } }", REWRITES),
                (
                    "cfg_if! { if #[cfg(a)] { fn f() { quote! { mod b; } } } }",
                    inside,
                ),
                // Its own files
                ("mod b; include!(\"c.rs\");", Leads::default()),
                (
                    "cfg_if! { if #[cfg(a)] { mod b; } else { mod c; } }",
                    Leads::default(),
                ),
                ("mod a { a::own! { mod b; } }", Leads::default()),
                (
                    "macro_rules! own { () => { mod b; } } own! {}",
                    Leads::default(),
                ),
                // Names alone
                (
                    "const WORDS: [&str; 2] = [\"mod\", \"include\"];",
                    Leads::default(),
                ),
                (
                    "fn f(path: &Path) { path.join(\"include\") }",
                    Leads::default(),
                ),
            ],
            Of::Code,
        );
    }
}
