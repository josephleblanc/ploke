//! What may stand after a fragment in a matcher, as in `check_matcher` of `rustc_expand/src/mbe/macro_rules.rs`.

use std::ops::Range;

use crate::error::DefinitionError;
use crate::fragment::{Edition, Fragment};
use crate::rules::{Repeat, Rule, Step};
use crate::tokens::{TokenKind, Tokens};

/// What a call can have next at some place of a matcher.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    /// This token of the definition.
    Token(usize),
    /// `$crate`
    Crate,
    Fragment(Fragment),
}

/// Refuses a matcher such as `$x:expr + $y:expr`, as rustc does. Without this, a later kind of expression could take
/// what the rest of the matcher waits for.
pub(crate) struct Follow<'a> {
    pub tokens: &'a Tokens,
    pub edition: Edition,
    pub rule: &'a Rule,
}

impl Follow<'_> {
    pub(crate) fn check(&self) -> Result<(), DefinitionError> {
        let all = 0..self.rule.matcher.len();
        self.firsts(all, Vec::new()).map(drop)
    }

    /// Checks these steps, which `next` can follow. Gives what a call can have where they start.
    fn firsts(
        &self,
        steps: Range<usize>,
        mut next: Vec<Next>,
    ) -> Result<Vec<Next>, DefinitionError> {
        let matcher = &self.rule.matcher;
        let mut end = steps.end;
        while end > steps.start {
            let last = end - 1;
            end = last;
            next = match matcher[last] {
                // The end of a group may follow anything
                Step::Token(at) if matches!(self.tokens.kind(at), Some(TokenKind::Close(_))) => {
                    Vec::new()
                }
                Step::Token(at) => vec![Next::Token(at)],
                Step::Crate => vec![Next::Crate],
                Step::Fragment { name, .. } => {
                    let name = &self.rule.names[name];
                    if let Some(wrong) =
                        next.iter().find(|next| !self.may_follow(name.kind, **next))
                    {
                        return Err(DefinitionError::MayNotFollow {
                            name: name.text.clone(),
                            kind: name.kind,
                            next: self.show(*wrong),
                        });
                    }
                    vec![Next::Fragment(name.kind)]
                }
                // As in rustc, that a repetition may follow itself is not looked at
                Step::Again { first, .. } | Step::AfterSeparator { first } => {
                    end = first - 1;
                    let mut inside = next.clone();
                    let content = match matcher[last - 1] {
                        Step::Separator(separator) => {
                            add(&mut inside, [Next::Token(separator)]);
                            first..last - 1
                        }
                        _ => first..last,
                    };
                    let mut start = self.firsts(content, inside)?;
                    if !matches!(
                        matcher[end],
                        Step::Start {
                            repeat: Repeat::OneOrMore,
                            ..
                        }
                    ) {
                        add(&mut start, next);
                    }
                    start
                }
                Step::Start { .. } | Step::Separator(_) => {
                    unreachable!("a repetition is read from its end")
                }
            };
        }
        Ok(next)
    }

    /// `is_in_follow`
    fn may_follow(&self, kind: Fragment, next: Next) -> bool {
        use Fragment::*;
        let at = match next {
            Next::Token(at) => at,
            Next::Crate => {
                return !matches!(
                    kind,
                    Expr | Expr2021 | Guard | Pat | PatParam | Path | Stmt | Ty
                );
            }
            Next::Fragment(next) => {
                return match kind {
                    Pat | PatParam => next == Guard,
                    Path | Ty => next == Block,
                    Vis => matches!(next, Ident | Path | Ty),
                    Expr | Expr2021 | Guard | Stmt => false,
                    Block | Ident | Item | Lifetime | Literal | Meta | Tt => true,
                };
            }
        };
        let whole = self.tokens.whole(at);
        match kind {
            Expr | Expr2021 | Stmt => matches!(whole, "=>" | "," | ";"),
            Pat => matches!(whole, "=>" | "," | "=" | "if" | "in"),
            PatParam => matches!(whole, "=>" | "," | "=" | "|" | "if" | "in"),
            Guard => matches!(whole, "=>" | "," | "{"),
            Path | Ty => matches!(
                whole,
                "{" | "[" | "=>" | "," | ">" | ">>" | "=" | ":" | ";" | "|" | "as" | "where"
            ),
            Vis if self.tokens.is_name(at) => whole != "priv",
            Vis => whole == "," || Ty.may_start(self.tokens, at, self.edition),
            Block | Ident | Item | Lifetime | Literal | Meta | Tt => true,
        }
    }

    fn show(&self, next: Next) -> String {
        match next {
            Next::Token(at) => self.tokens.whole(at).to_string(),
            Next::Crate => "$crate".to_string(),
            Next::Fragment(kind) => format!("a {kind:?}"),
        }
    }
}

/// Without doubles, since each optional part in a row would double the list.
fn add(list: &mut Vec<Next>, more: impl IntoIterator<Item = Next>) {
    for next in more {
        if !list.contains(&next) {
            list.push(next);
        }
    }
}
