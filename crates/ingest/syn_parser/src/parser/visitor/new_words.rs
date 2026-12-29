//! `unsafe` before an `extern` block, and `safe` on an item in one, are Rust in every edition. `syn` 1, which reads
//! edition 2015, is older: it returns such a block as plain tokens and fails on a `safe` in it. So a file is parsed with
//! blanks in place of these words, and they are put back wherever tokens become a hash or text.

use std::collections::BTreeMap;

use proc_macro2::{Delimiter, Group, Ident, TokenStream, TokenTree};

/// The words that were taken out of a file, by the place where the token after them starts.
#[derive(Default)]
pub(super) struct NewWords(BTreeMap<usize, Ident>);

impl NewWords {
    /// `text` with blanks in place of the words, so that everything else stays where it is.
    pub(super) fn blank(text: &str) -> (String, Self) {
        let mut words = Self::default();
        let mut blanked = text.to_string();
        if !text.contains("extern") {
            return (blanked, words);
        }
        let without_mark = super::blank_cut_prefix(text, None);
        // What cannot be split into tokens cannot be parsed either, and then the parser reports it.
        if let Ok(tokens) = without_mark.as_deref().unwrap_or(text).parse() {
            words.find(tokens, false);
        }
        for word in words.0.values() {
            let place = word.span().byte_range();
            blanked.replace_range(place.clone(), &" ".repeat(place.len()));
        }
        (blanked, words)
    }

    fn find(&mut self, tokens: TokenStream, in_extern_block: bool) {
        let tokens: Vec<_> = tokens.into_iter().collect();
        for (index, token) in tokens.iter().enumerate() {
            let before = &tokens[..index];
            match token {
                TokenTree::Group(group) if !is_of_macro(before) => {
                    let is_extern_block = is_block(token) && follows_extern(before);
                    self.find(group.stream(), is_extern_block);
                }
                TokenTree::Ident(word) => {
                    let after = &tokens[index + 1..];
                    let is_new = match word.to_string().as_str() {
                        "safe" => {
                            in_extern_block && starts_with(after, &["fn", "extern", "static"])
                        }
                        "unsafe" if starts_with(after, &["extern"]) => {
                            let block = after.iter().skip(1).find(|token| !is_literal(token));
                            block.is_some_and(is_block)
                        }
                        "unsafe" => in_extern_block && starts_with(after, &["static"]),
                        _ => false,
                    };
                    if is_new {
                        self.0.insert(start(&after[0]), word.clone());
                    }
                }
                _ => {}
            }
        }
    }

    /// The tokens as they are in the source.
    pub(super) fn restore(&self, tokens: TokenStream) -> TokenStream {
        if self.0.is_empty() {
            return tokens;
        }
        let tokens = tokens.into_iter().flat_map(|token| {
            let word = self.0.get(&start(&token)).cloned().map(TokenTree::Ident);
            let token = match token {
                TokenTree::Group(group) => {
                    let mut whole = Group::new(group.delimiter(), self.restore(group.stream()));
                    whole.set_span(group.span());
                    TokenTree::Group(whole)
                }
                token => token,
            };
            word.into_iter().chain([token])
        });
        tokens.collect()
    }

    /// Where an item of an `extern` block starts, and whether it is marked `safe`.
    pub(super) fn start_and_safety(&self, item: &TokenStream) -> (usize, bool) {
        let tokens: Vec<_> = self.restore(item.clone()).into_iter().collect();
        let first = tokens.first().expect("an item has tokens");
        let is_safe = |token: &TokenTree| matches!(token, TokenTree::Ident(word) if word == "safe");
        (start(first), tokens.iter().any(is_safe))
    }
}

fn start(token: &TokenTree) -> usize {
    token.span().byte_range().start
}

fn starts_with(tokens: &[TokenTree], words: &[&str]) -> bool {
    matches!(tokens.first(), Some(TokenTree::Ident(first)) if words.iter().any(|word| first == word))
}

fn is_literal(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Literal(_))
}

fn is_block(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Group(group) if group.delimiter() == Delimiter::Brace)
}

/// Whether a block after these tokens is that of `extern {}` or `extern "C" {}`.
fn follows_extern(before: &[TokenTree]) -> bool {
    let last = before.iter().rfind(|token| !is_literal(token));
    matches!(last, Some(TokenTree::Ident(word)) if word == "extern")
}

/// Whether brackets after these tokens belong to a macro, as in `m!(..)`, `macro_rules! m {..}` and `macro m(..) {..}`.
/// What is in them is no Rust yet.
fn is_of_macro(before: &[TokenTree]) -> bool {
    let is_bang =
        |token: &TokenTree| matches!(token, TokenTree::Punct(mark) if mark.as_char() == '!');
    let is_macro = |token: &TokenTree| matches!(token, TokenTree::Ident(word) if word == "macro");
    match before {
        [.., bang] if is_bang(bang) => true,
        [.., bang, TokenTree::Ident(_)] if is_bang(bang) => true,
        [.., word, TokenTree::Ident(_)] | [.., word, TokenTree::Ident(_), TokenTree::Group(_)] => {
            is_macro(word)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words that are blanked, and the text after it.
    fn blanked(text: &str) -> (Vec<String>, String) {
        let (known, words) = NewWords::blank(text);
        assert_eq!(known.len(), text.len());
        let restored = words.restore(known.parse().expect("tokens"));
        let whole: TokenStream = text.parse().expect("tokens");
        assert_eq!(restored.to_string(), whole.to_string());
        let words = words.0.values().map(Ident::to_string);
        (words.collect(), known)
    }

    #[test]
    fn only_words_that_syn_1_does_not_know_are_blanked() {
        let words = [
            ("unsafe extern {}", 1),
            (
                "unsafe extern \"C\" { safe fn a(); pub safe static B: u8; unsafe static C: u8; }",
                4,
            ),
            (
                "mod m { fn f() { unsafe extern \"C\" { safe fn a(); } } }",
                2,
            ),
            ("const N: u8 = { unsafe extern \"C\" {} 1 };", 1),
            ("extern \"C\" { #[a] safe fn a(); }", 1),
            // Known to `syn` 1.
            ("extern \"C\" { unsafe fn a(); }", 0),
            ("unsafe extern \"C\" fn a() {}", 0),
            ("type A = unsafe extern \"C\" fn();", 0),
            ("unsafe fn a() { unsafe { b() } } extern crate c;", 0),
            // A name like any other.
            (
                "fn safe() { let safe = 1; safe(extern_) } extern crate safe;",
                0,
            ),
            ("extern \"C\" { fn safe(safe: u8); static safe: u8; }", 0),
            // What is given to a macro is not Rust yet.
            ("m! { unsafe extern \"C\" { safe fn a(); } }", 0),
            (
                "macro_rules! m { () => { unsafe extern \"C\" { safe fn a(); } } }",
                0,
            ),
            ("macro m() { unsafe extern \"C\" {} }", 0),
        ];
        for (text, count) in words {
            let (words, known) = blanked(text);
            assert_eq!(words.len(), count, "{text}");
            assert_eq!(known == text, count == 0, "{text}");
        }
    }

    #[test]
    fn everything_else_stays_where_it_is() {
        let text = "/* unsafe extern {} */ unsafe extern \"C\" { safe fn \u{e4}(); }";
        let (_, known) = blanked(text);
        let expected = "/* unsafe extern {} */        extern \"C\" {      fn \u{e4}(); }";
        assert_eq!(known, expected);
    }

    #[test]
    fn a_text_that_is_not_rust_stays_as_it_is() {
        let text = "unsafe extern \"C\" { safe fn a(; }";
        assert_eq!(NewWords::blank(text).0, text);
    }

    #[test]
    fn a_byte_order_mark_does_not_move_the_words() {
        let (known, words) = NewWords::blank("\u{feff}#!/bin/run\nunsafe extern {}");
        assert_eq!(known, "\u{feff}#!/bin/run\n       extern {}");
        assert_eq!(words.0.keys().copied().collect::<Vec<_>>(), [21]);
    }
}
