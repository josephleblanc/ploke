//! `${count($x)}` and the like in the body of a rule. Only the nightly rustc has them.

use crate::error::ExpandError;
use crate::fragment::Fragment;
use crate::matching::Bound;
use crate::rules::Name;
use crate::tokens::{TokenKind, Tokens};

/// A name is its place in the names of the rule. A depth counts the repetitions around the expression from the inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Expression {
    /// How often the name repeats, down to this depth.
    Count {
        name: usize,
        depth: usize,
    },
    /// Nothing. It makes the repetition around it go by the name.
    Ignore(usize),
    Index(usize),
    Len(usize),
    /// One name from several parts.
    Concat(Vec<ConcatPart>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConcatPart {
    Text(String),
    Name(usize),
}

/// The present round of a repetition.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Round {
    pub index: usize,
    pub len: usize,
}

impl Expression {
    /// `tokens` is what stands in the `{}`. `None` if it is no expression that rustc knows.
    pub(crate) fn read(tokens: &Tokens, names: &[Name]) -> Option<Self> {
        let words: Vec<&str> = (0..tokens.len()).map(|at| tokens.text_of(at)).collect();
        let [function, "(", arguments @ .., ")"] = &words[..] else {
            return None;
        };
        let bound = |name: &str| names.iter().position(|bound| bound.text == name);
        let depth = |text: &str| text.parse::<usize>().ok();
        Some(match (*function, arguments) {
            ("count", ["$", name]) => Self::Count {
                name: bound(name)?,
                depth: 0,
            },
            ("count", ["$", name, ",", number]) => Self::Count {
                name: bound(name)?,
                depth: depth(number)?,
            },
            ("ignore", ["$", name]) => Self::Ignore(bound(name)?),
            ("index", []) => Self::Index(0),
            ("index", [number]) => Self::Index(depth(number)?),
            ("len", []) => Self::Len(0),
            ("len", [number]) => Self::Len(depth(number)?),
            ("concat", parts) => {
                let parts = parts.split(|part| *part == ",").map(|part| match part {
                    ["$", name] => bound(name).map(ConcatPart::Name),
                    [text] => {
                        let is_name = syn::parse_str::<proc_macro2::Ident>(text).is_ok()
                            && !text.starts_with("r#");
                        let text = string_text(text).or(is_name.then_some(*text))?;
                        Some(ConcatPart::Text(text.to_string()))
                    }
                    _ => None,
                });
                let parts = parts.collect::<Option<Vec<_>>>()?;
                (parts.len() > 1).then_some(Self::Concat(parts))?
            }
            _ => return None,
        })
    }

    /// The names that a repetition around the expression goes by.
    pub(crate) fn names(&self) -> Vec<usize> {
        match self {
            Self::Count { name, .. } | Self::Ignore(name) => vec![*name],
            Self::Index(_) | Self::Len(_) => Vec::new(),
            Self::Concat(parts) => {
                let names = parts.iter().filter_map(|part| match part {
                    ConcatPart::Name(name) => Some(*name),
                    ConcatPart::Text(_) => None,
                });
                names.collect()
            }
        }
    }

    /// The token that it makes. `bound` has what each name stands for in the whole call, `argument` is the call.
    pub(crate) fn token(
        &self,
        names: &[Name],
        bound: &[Bound],
        rounds: &[Round],
        argument: &Tokens,
    ) -> Result<Option<(TokenKind, String)>, ExpandError> {
        let round = |depth: usize| {
            let round = rounds.iter().nth_back(depth);
            round.ok_or(ExpandError::NoSuchDepth(depth))
        };
        let number = |number: usize| Ok(Some((TokenKind::Literal, number.to_string())));
        match self {
            Self::Ignore(_) => Ok(None),
            Self::Index(depth) => number(round(*depth)?.index),
            Self::Len(depth) => number(round(*depth)?.len),
            Self::Count { name, depth } => {
                let deepest = depth_of(&bound[*name]).saturating_sub(1 + rounds.len());
                let below = deepest.checked_sub(*depth);
                let below = below.ok_or(ExpandError::NoSuchDepth(*depth))?;
                match bound[*name].in_rounds(rounds) {
                    Bound::One(_) => Err(ExpandError::NothingToCount {
                        name: names[*name].text.clone(),
                    }),
                    many => number(count(many, below)),
                }
            }
            Self::Concat(parts) => {
                let mut text = String::new();
                for part in parts {
                    match part {
                        ConcatPart::Text(part) => text.push_str(part),
                        ConcatPart::Name(name) => {
                            let part = bound[*name].in_rounds(rounds);
                            let name = names[*name].text.clone();
                            if let Bound::Many(_) = part {
                                return Err(ExpandError::StillRepeats { name });
                            }
                            let part = part_text(part, argument);
                            text.push_str(part.ok_or(ExpandError::NoPartOfName { name })?);
                        }
                    }
                }
                match syn::parse_str::<proc_macro2::Ident>(&text) {
                    Ok(_) => Ok(Some((TokenKind::Ident, text))),
                    Err(_) => Err(ExpandError::NoName { text }),
                }
            }
        }
    }
}

/// How many lists are in each other, going by the first of each.
fn depth_of(bound: &Bound) -> usize {
    match bound {
        Bound::Many(list) => 1 + list.first().map_or(0, depth_of),
        Bound::One(_) => 0,
    }
}

/// How many entries the lists have that are `below` lists deeper.
fn count(bound: &Bound, below: usize) -> usize {
    match bound {
        Bound::One(_) => 1,
        Bound::Many(list) if below == 0 => list.len(),
        Bound::Many(list) => list.iter().map(|bound| count(bound, below - 1)).sum(),
    }
}

/// What rustc takes as a part of a name: a plain name, a string or a whole number.
fn part_text<'t>(bound: &Bound, argument: &'t Tokens) -> Option<&'t str> {
    let Bound::One(piece) = bound else {
        return None;
    };
    if piece.tokens.len() != 1 {
        return None;
    }
    let text = argument.text_of(piece.tokens.start);
    let is_whole = || {
        text.bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'_')
    };
    match (piece.kind, argument.kind(piece.tokens.start)?) {
        (Fragment::Ident | Fragment::Tt, TokenKind::Ident) => {
            (!text.starts_with("r#")).then_some(text)
        }
        (Fragment::Tt, TokenKind::Literal) => string_text(text),
        (Fragment::Literal, TokenKind::Literal) => string_text(text).or(is_whole().then_some(text)),
        _ => None,
    }
}

fn string_text(literal: &str) -> Option<&str> {
    literal.strip_prefix('"')?.strip_suffix('"')
}
