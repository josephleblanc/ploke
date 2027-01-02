//! What is in front of the paths that a derive repeats from its item.
//!
//! The text of an impl has no marks, so it does not say who wrote a `::` in it: the package, a macro of another edition, or the
//! `$crate` of one. The item does.

use std::collections::BTreeMap;

use proc_macro2::{TokenStream, TokenTree};

use super::Source;
use super::types::CallsHere;
use crate::parser::code::FirstToken;
use crate::parser::visitor::VisitorState;

/// For each name that an item has after the `::` at the start of a path, what that `::` is.
#[derive(Debug, Clone, Default)]
pub(crate) struct Fronts(BTreeMap<String, FirstToken>);

impl Fronts {
    /// Of a `::` from the item, with the text after it. `None` if the package has written the item itself.
    pub(super) fn of_text(&self, after: &str) -> Option<FirstToken> {
        let after = after.trim_start();
        let after = after.strip_prefix("r#").unwrap_or(after);
        let end = after.find(|one: char| !(one.is_alphanumeric() || one == '_'));
        self.0.get(&after[..end.unwrap_or(after.len())]).copied()
    }

    fn add(&mut self, name: &syn::Ident, token: FirstToken) -> Result<(), String> {
        let name = name.to_string().trim_start_matches("r#").to_string();
        match self.0.insert(name.clone(), token) {
            Some(before) if before != token => {
                Err(format!("`::{name}` in the item has two meanings"))
            }
            _ => Ok(()),
        }
    }

    /// `token_at` says what starts at the place of a token.
    fn read(
        &mut self,
        tokens: TokenStream,
        token_at: &dyn Fn(usize) -> FirstToken,
    ) -> Result<(), String> {
        let tokens: Vec<_> = tokens.into_iter().collect();
        for (index, token) in tokens.iter().enumerate() {
            let at = token.span().byte_range().start;
            match token {
                TokenTree::Group(group) if !is_docs(group.stream()) => {
                    self.read(group.stream(), token_at)?;
                }
                // `#[serde(with = "::a::b")]`: what is in it is as the string.
                TokenTree::Literal(text) => {
                    let text = syn::parse_str::<syn::LitStr>(&text.to_string());
                    if let Ok(text) = text
                        && let Ok(inside) = text.value().parse()
                    {
                        let of_string = token_at(at);
                        self.read(inside, &|_| of_string)?;
                    }
                }
                TokenTree::Punct(_) => {
                    let is_inside = index > 0 && is_name(&tokens[index - 1]);
                    if let [one, two, TokenTree::Ident(name), ..] = &tokens[index..]
                        && is_colon(one)
                        && is_colon(two)
                        && !is_inside
                    {
                        self.add(name, token_at(at))?;
                    }
                }
                TokenTree::Group(_) | TokenTree::Ident(_) => {}
            }
        }
        Ok(())
    }
}

fn is_colon(token: &TokenTree) -> bool {
    matches!(token, TokenTree::Punct(punct) if punct.as_char() == ':')
}

/// Not a keyword, after which a path can start: `dyn ::a::B`.
fn is_name(token: &TokenTree) -> bool {
    let TokenTree::Ident(word) = token else {
        return false;
    };
    let is_start = matches!(&word.to_string()[..], "crate" | "self" | "super" | "Self");
    is_start || syn::parse2::<syn::Ident>(TokenTree::from(word.clone()).into()).is_ok()
}

/// The inside of `#[doc = ".."]`.
fn is_docs(attribute: TokenStream) -> bool {
    matches!(attribute.into_iter().next(), Some(TokenTree::Ident(word)) if word == "doc")
}

impl VisitorState {
    /// Those of an item with derives, and of the types that calls in it have made. An error if a name has two.
    pub(crate) fn fronts_of(&self, item: TokenStream) -> Result<Fronts, String> {
        let mut fronts = Fronts::default();
        if matches!(self.source, Source::File(_)) && !self.types.has_some() {
            return Ok(fronts);
        }
        fronts.read(item, &|byte| self.first_token(byte))?;
        self.add_made_types(&self.types.here, &mut fronts)?;
        Ok(fronts)
    }

    fn add_made_types(&self, here: &CallsHere, fronts: &mut Fronts) -> Result<(), String> {
        for made in self.types.made_by(here) {
            let text = &made.text;
            let tokens = text.tokens.text().parse().expect("read when it was made");
            fronts.read(tokens, &|byte| text.first_token(byte, self.in_2015))?;
            self.add_made_types(&made.calls, fronts)?;
        }
        Ok(())
    }
}
