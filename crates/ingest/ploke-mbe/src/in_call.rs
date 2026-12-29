//! Was an item that a macro gave back written in the call?

use std::fmt;
use std::ops::Range;

use thiserror::Error;

use crate::piece::Piece;
use crate::token::{Bracket, Origin, Token, TokenKind, group_len, show};

/// An item whose text stands in the call, so that it can be shown and edited there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InCall {
    written: Range<usize>,
    added: Vec<AddedAttribute>,
}

/// An attribute that the item has, but not where it is written, such as the `#[cfg(windows)]` of `cfg_windows!`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedAttribute(Vec<Token>);

/// Why an item counts as made by the macro. `token` is a number in the tokens of the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NotInCall {
    #[error("the item has no tokens besides attributes")]
    Empty,
    #[error("token {token} of the item was not written in the call")]
    Foreign { token: usize },
    #[error("token {token} of the item does not follow the one before it in the call")]
    Broken { token: usize },
}

impl InCall {
    /// Compares the tokens of one item with the call that they may come from.
    ///
    /// Attributes in front of the item that the macro added are set aside. The other tokens must be one unbroken part
    /// of the call: none from elsewhere, none left out, none in another order. Ends of invisible groups do not count.
    pub fn find(item: &[Token], call: &Piece) -> Result<Self, NotInCall> {
        let mut rest: Vec<(usize, &Token)> = item
            .iter()
            .enumerate()
            .filter(|(_, token)| token.kind().is_some())
            .collect();
        let mut added = Vec::new();
        // For each token its number in the item and in the call.
        let mut places: Vec<(usize, usize)> = Vec::new();
        while let Some(len) = attribute_len(&rest) {
            let after = rest.split_off(len);
            match attribute_place(&rest, call) {
                Some(place) => places.extend(rest.iter().map(|(token, _)| *token).zip(place..)),
                None => added.push(AddedAttribute(
                    rest.into_iter().map(|(_, token)| token.clone()).collect(),
                )),
            }
            rest = after;
        }
        if rest.is_empty() {
            return Err(NotInCall::Empty);
        }
        for (token, found) in rest {
            let place = place_in(found, call).ok_or(NotInCall::Foreign { token })?;
            places.push((token, place));
        }
        if let Some(pair) = places.windows(2).find(|pair| pair[0].1 + 1 != pair[1].1) {
            return Err(NotInCall::Broken { token: pair[1].0 });
        }
        let (first, last) = (places[0].1, places[places.len() - 1].1);
        Ok(Self {
            written: call.range(first).start..call.range(last).end,
            added,
        })
    }

    /// The bytes of the item in the file, with those of its attributes that are written there.
    pub fn written(&self) -> Range<usize> {
        self.written.clone()
    }

    /// In the order of the item.
    pub fn added(&self) -> &[AddedAttribute] {
        &self.added
    }
}

impl AddedAttribute {
    pub fn tokens(&self) -> &[Token] {
        &self.0
    }
}

impl fmt::Display for AddedAttribute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        show(&self.0, f)
    }
}

/// The length of the attribute at the start, `#[..]`.
fn attribute_len(tokens: &[(usize, &Token)]) -> Option<usize> {
    let [(_, hash), (_, open), ..] = tokens else {
        return None;
    };
    if !hash.is_punct('#') || open.kind() != Some(&TokenKind::Open(Bracket::Square)) {
        return None;
    }
    let group = tokens[1..].iter().map(|(_, token)| *token);
    Some(1 + group_len(group)?)
}

/// Where the call has this attribute.
///
/// `$(#[$attr:meta])*` takes an attribute apart, and the macro puts the inside between a `#[` and a `]` of its own.
/// The attribute still stands in the call, as the same tokens do so around that inside. So one token from the call
/// is enough, if at its place the call has the whole attribute.
fn attribute_place(attribute: &[(usize, &Token)], call: &Piece) -> Option<usize> {
    let mut places = attribute.iter().map(|(_, token)| place_in(token, call));
    let offset = places.position(|place| place.is_some())?;
    let start = place_in(attribute[offset].1, call)?.checked_sub(offset)?;
    let stands = call.tokens().get(start..start + attribute.len())?;
    let mut pairs = stands.iter().zip(attribute);
    pairs
        .all(|(one, (_, two))| one.same_text(two))
        .then_some(start)
}

fn place_in(token: &Token, call: &Piece) -> Option<usize> {
    let origin = token.origin().filter(|origin| origin.piece() == call.id());
    origin.map(Origin::index)
}
