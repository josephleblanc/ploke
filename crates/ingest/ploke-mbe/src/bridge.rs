//! Reading tokens with `syn`, and finding the way back from what it read to the tokens.
//!
//! `syn` reads the tokens of `proc_macro2`, whose spans are places in a text. Tokens of a macro and of its call have
//! no text in common, so token `i` gets the place of character `i` in a filler. The bytes of a span are then a range
//! of token numbers. `tests/filler_positions.rs` shows that this holds.

use std::mem::{replace, take};
use std::ops::Range;

use proc_macro2::{
    Delimiter, Group, Ident, Literal, Punct, Spacing, Span, TokenStream, TokenTree, token_stream,
};
use syn::parse::{ParseStream, Parser};
use thiserror::Error;

use crate::ir::FragmentKind;
use crate::spans::with_own_spans;
use crate::token::{Bracket, Form, Token, TokenKind, is_joined, unclosed};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BridgeError {
    #[error("token {token} opens or closes a group that has no other end")]
    Unbalanced { token: usize },
    /// `token` is `None` at the end of the tokens.
    #[error("cannot parse the tokens at {token:?}: {message}")]
    Syntax {
        token: Option<usize>,
        message: String,
    },
}

/// Reads tokens with `syn`. `read` must take all of them.
///
/// Nothing that `syn` makes can leave `read`, as its positions end with it. Inside, [`token_range`] gives them.
pub fn parse_tokens<R: Send>(
    tokens: &[Token],
    read: impl FnOnce(ParseStream) -> syn::Result<R> + Send,
) -> Result<R, BridgeError> {
    with_own_spans(|| {
        let stream = to_stream(tokens)?;
        read.parse2(stream).map_err(|error| BridgeError::Syntax {
            token: span_range(error.span()).map(|range| range.start),
            message: error.to_string(),
        })
    })
}

/// Which tokens a part of the syntax tree was read from. Ends of invisible groups at its two ends are left out, so a
/// range may hold only one end of such a group.
///
/// `None` if the part has no tokens, such as absent generics, or if its first or last was not read but made by `syn`.
/// Only for parts that [`parse_tokens`] read, and only inside its `read`.
pub fn token_range(part: &impl quote::ToTokens) -> Option<Range<usize>> {
    // Not `part.span()`: that gives the first token alone if the last one has no position.
    let mut trees = part.to_token_stream().into_iter();
    let first = trees.next()?.span();
    let last = trees.last().map_or(first, |tree| tree.span());
    Some(span_range(first)?.start..span_range(last)?.end)
}

/// The tokens of a part, ready to be read or copied on their own: where [`token_range`] has only one end of an invisible
/// group, the other end comes with it.
///
/// `tokens` are those that [`parse_tokens`] read, and `None` means the same as for [`token_range`].
pub fn part_tokens<'t>(part: &impl quote::ToTokens, tokens: &'t [Token]) -> Option<&'t [Token]> {
    with_both_ends(token_range(part)?, tokens)
}

/// A missing end is right beside the range, with at most ends of other invisible groups between them.
pub(crate) fn with_both_ends(range: Range<usize>, tokens: &[Token]) -> Option<&[Token]> {
    let (mut starts, mut ends) = (0, 0);
    for token in &tokens[range.clone()] {
        match token.0 {
            Form::FragmentStart(_) => ends += 1,
            Form::FragmentEnd(_) if ends > 0 => ends -= 1,
            Form::FragmentEnd(_) => starts += 1,
            Form::Written(..) | Form::Made(_) => {}
        }
    }
    let Range { mut start, mut end } = range;
    while starts > 0 {
        start = start.checked_sub(1)?;
        match tokens[start].0 {
            Form::FragmentStart(_) => starts -= 1,
            Form::FragmentEnd(_) => starts += 1,
            Form::Written(..) | Form::Made(_) => return None,
        }
    }
    while ends > 0 {
        match tokens.get(end)?.0 {
            Form::FragmentStart(_) => ends += 1,
            Form::FragmentEnd(_) => ends -= 1,
            Form::Written(..) | Form::Made(_) => return None,
        }
        end += 1;
    }
    Some(&tokens[start..end])
}

/// Every place in the filler has at least one character. A span without a place has none.
pub(crate) fn span_range(span: Span) -> Option<Range<usize>> {
    let range = span.byte_range();
    (!range.is_empty()).then_some(range)
}

/// Places for the tokens, and the literals among them, lexed as one text: each lexing adds a text to the list.
struct Filler {
    places: Literal,
    literals: token_stream::IntoIter,
}

impl Filler {
    fn new(tokens: &[Token]) -> Self {
        let mut text = "1".repeat(tokens.len().max(1));
        for token in tokens {
            if let Some(TokenKind::Literal(literal) | TokenKind::DocText(literal)) = token.kind() {
                text.push(' ');
                text.push_str(literal);
            }
        }
        let lexed: TokenStream = text.parse().expect("literals can be lexed again");
        let mut literals = lexed.into_iter();
        let Some(TokenTree::Literal(places)) = literals.next() else {
            unreachable!("the text starts with a number");
        };
        Self { places, literals }
    }

    fn place(&self, index: usize) -> Span {
        let place = self.places.subspan(index..index + 1);
        place.expect("a digit for each token")
    }
}

/// Whether `syn` gets an invisible group for a fragment of this kind.
///
/// Nothing can make a block or a statement longer, so rustc reads what comes after one as the next statement. `syn`
/// would read a group as the start of an expression, and want a `;` after it.
pub(crate) fn has_group(kind: FragmentKind) -> bool {
    !matches!(kind, FragmentKind::Block | FragmentKind::Stmt)
}

/// Whether `syn` gets a `;` in place of this token, the end of a statement such as `$s` for `let a = 1`.
pub(crate) fn adds_semicolon(tokens: &[Token], at: usize) -> bool {
    let is_end = tokens[at].0 == Form::FragmentEnd(FragmentKind::Stmt);
    is_end && !tokens[at - 1].is_punct(';')
}

fn to_stream(tokens: &[Token]) -> Result<TokenStream, BridgeError> {
    if let Some(token) = unclosed(tokens) {
        return Err(BridgeError::Unbalanced { token });
    }
    let mut filler = Filler::new(tokens);
    let mut trees = Vec::new();
    // For each open group: what came before it, its delimiter, and the number of its opening one.
    let mut outer = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let place = filler.place(index);
        let kind = match &token.0 {
            Form::Written(kind, _) | Form::Made(kind) => Some(kind),
            Form::FragmentStart(kind) => {
                if has_group(*kind) {
                    outer.push((take(&mut trees), Delimiter::None, index));
                }
                continue;
            }
            Form::FragmentEnd(kind) if !has_group(*kind) => {
                if adds_semicolon(tokens, index) {
                    trees.push(punct(';', Spacing::Alone, place));
                }
                continue;
            }
            Form::FragmentEnd(_) => None,
        };
        match kind {
            Some(TokenKind::Open(bracket)) => {
                outer.push((take(&mut trees), delimiter(*bracket), index));
            }
            None | Some(TokenKind::Close(_)) => {
                let (before, delimiter, open) = outer.pop().expect("the groups are closed");
                let inside = replace(&mut trees, before).into_iter().collect();
                let ends = filler.place(open).join(place);
                let mut group = Group::new(delimiter, inside);
                group.set_span(ends.expect("one filler holds both"));
                trees.push(TokenTree::Group(group));
            }
            Some(TokenKind::Ident(text)) => trees.push(word(text, place).into()),
            Some(TokenKind::Crate(name)) => trees.push(word(name.as_str(), place).into()),
            Some(TokenKind::Lifetime(text)) => {
                trees.push(punct('\'', Spacing::Joint, place));
                trees.push(word(&text[1..], place).into());
            }
            Some(TokenKind::Punct(char, _)) => {
                let spacing = match is_joined(token, tokens.get(index + 1)) {
                    true => Spacing::Joint,
                    false => Spacing::Alone,
                };
                trees.push(punct(*char, spacing, place));
            }
            Some(TokenKind::Literal(_) | TokenKind::DocText(_)) => {
                let mut literal = filler.literals.next().expect("one for each literal");
                literal.set_span(place);
                trees.push(literal);
            }
        }
    }
    Ok(trees.into_iter().collect())
}

fn delimiter(bracket: Bracket) -> Delimiter {
    match bracket {
        Bracket::Round => Delimiter::Parenthesis,
        Bracket::Square => Delimiter::Bracket,
        Bracket::Curly => Delimiter::Brace,
    }
}

fn punct(char: char, spacing: Spacing, place: Span) -> TokenTree {
    let mut punct = Punct::new(char, spacing);
    punct.set_span(place);
    punct.into()
}

fn word(text: &str, place: Span) -> Ident {
    match text.strip_prefix("r#") {
        Some(name) => Ident::new_raw(name, place),
        None => Ident::new(text, place),
    }
}
