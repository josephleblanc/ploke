//! What may stand after a fragment in a pattern, as in `check_matcher` of `rustc_expand/src/mbe/macro_rules.rs`.

use crate::error::RuleFault;
use crate::ir::{FragmentKind, MatchOp, RepeatCount};
use crate::read::{Read, fault_at};
use crate::starts::Start;
use crate::token::{Bracket, Token};

/// What can come next in a call at some place of the pattern.
#[derive(Clone, Copy, PartialEq)]
enum Next<'m> {
    Tokens(&'m [Token]),
    Fragment {
        kind: FragmentKind,
        dollar: &'m Token,
    },
}

/// Refuses a pattern such as `$x:expr + $y:expr`, as rustc does.
///
/// Without this, a later kind of expression could take what the rest of the pattern is waiting for.
pub(crate) fn check_follow(ops: &[MatchOp]) -> Read<()> {
    firsts(ops, Vec::new()).map(drop)
}

/// Checks these operations, which `after` can follow. Gives what a call can start with there.
fn firsts<'m>(ops: &'m [MatchOp], after: Vec<Next<'m>>) -> Read<Vec<Next<'m>>> {
    let mut next = after;
    for op in ops.iter().rev() {
        next = match op {
            MatchOp::Token(lexeme) => vec![Next::Tokens(lexeme.tokens())],
            MatchOp::Group(group) => {
                // The end of a group may follow anything.
                firsts(&group.ops, Vec::new())?;
                vec![Next::Tokens(std::slice::from_ref(&group.open))]
            }
            MatchOp::Fragment { name, kind, dollar } => {
                if let Some(wrong) = next.iter().find(|next| !may_follow(*kind, next)) {
                    let (at, shown) = wrong.show();
                    let (name, kind) = (name.clone(), kind.name());
                    let next = shown;
                    return fault_at(at, RuleFault::MayNotFollow { name, kind, next });
                }
                vec![Next::Fragment {
                    kind: *kind,
                    dollar,
                }]
            }
            // As in rustc, that the repetition may follow itself is not looked at.
            MatchOp::Repeat(repeat) => {
                let mut inside = next.clone();
                let separator = repeat.separator.as_ref();
                add(&mut inside, separator.map(|it| Next::Tokens(it.tokens())));
                let first = firsts(&repeat.ops, inside)?;
                if repeat.count == RepeatCount::OneOrMore {
                    first
                } else {
                    add(&mut next, first);
                    next
                }
            }
        };
    }
    Ok(next)
}

/// Without doubles, as each optional part in a row would double the list.
fn add<'m>(list: &mut Vec<Next<'m>>, more: impl IntoIterator<Item = Next<'m>>) {
    for next in more {
        if !list.contains(&next) {
            list.push(next);
        }
    }
}

impl<'m> Next<'m> {
    fn show(&self) -> (&'m Token, String) {
        match self {
            Self::Tokens(tokens) => {
                let kinds = tokens.iter().filter_map(Token::kind);
                (&tokens[0], kinds.map(ToString::to_string).collect())
            }
            Self::Fragment { kind, dollar } => (dollar, format!("a `{}`", kind.name())),
        }
    }
}

/// `is_in_follow`
fn may_follow(kind: FragmentKind, next: &Next) -> bool {
    use FragmentKind as Kind;
    let start = match next {
        Next::Tokens(tokens) => Start::of(tokens),
        Next::Fragment { kind: next, .. } => {
            return match kind {
                Kind::Pat | Kind::PatParam => *next == Kind::Guard,
                Kind::Path | Kind::Ty => *next == Kind::Block,
                Kind::Vis => matches!(next, Kind::Ident | Kind::Ty | Kind::Path),
                Kind::Expr | Kind::Expr2021 | Kind::Guard | Kind::Stmt => false,
                _ => true,
            };
        }
    };
    let word = |wanted: &[&str]| matches!(start, Start::Word(found) if wanted.contains(&found));
    match kind {
        Kind::Expr | Kind::Expr2021 | Kind::Stmt => start.is(&["=>", ",", ";"]),
        Kind::Pat => start.is(&["=>", ",", "="]) || word(&["if", "in"]),
        Kind::PatParam => start.is(&["=>", ",", "=", "|"]) || word(&["if", "in"]),
        Kind::Guard => start.is(&["=>", ","]) || matches!(start, Start::Open(Bracket::Curly)),
        Kind::Path | Kind::Ty => {
            start.is(&["=>", ",", ":", "=", ">", ">>", ";", "|"])
                || matches!(start, Start::Open(Bracket::Curly | Bracket::Square))
                || word(&["as", "where"])
        }
        Kind::Vis => match start {
            Start::Word(found) => found != "priv",
            Start::Crate => true,
            _ => start.is(&[","]) || start.begins(Kind::Ty),
        },
        Kind::Block
        | Kind::Ident
        | Kind::Item
        | Kind::Lifetime
        | Kind::Literal
        | Kind::Meta
        | Kind::Tt => true,
    }
}
