//! Which of the closures of a function one is, as rustc counts them.
//!
//! rustc numbers the closures and `async` blocks of a function, and again those in each of them, in the order in which it reads
//! the code. What a macro makes is read after all of the code around the call. So what is written outside of macro calls has the
//! first numbers, also if some macro is not expanded, and what macros make has those after them.

use syn_parser::parser::bodies::BodyPlace;
use syn_parser::parser::code::{BlockKind, Expr, ItemKind, Root};

use super::tree::Tree;

/// The numbers that a closure can have. One without `has_more` has exactly this number.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Number {
    /// Those of the closures around it, from the outside.
    around: Vec<u32>,
    own: u32,
    /// It can have each number from `own` on, and can also stand in one of those.
    has_more: bool,
}

impl Number {
    /// Any closure of the function.
    pub fn any() -> Self {
        Self {
            around: Vec::new(),
            own: 0,
            has_more: true,
        }
    }

    /// Whether no other closure of the function can have it.
    pub fn is_certain(&self) -> bool {
        !self.has_more
    }

    /// `numbers`: of a closure as rustc names it, from the outside.
    pub fn can_be(&self, numbers: &[u32]) -> bool {
        let own = numbers.strip_prefix(&self.around[..]);
        own.is_some_and(|own| match self.has_more {
            true => own.first().is_some_and(|first| *first >= self.own),
            false => own == [self.own],
        })
    }

    /// The same for the judge of the small programs, which matches it with the numbers of rustc.
    pub fn as_closure(&self) -> ploke_test_utils::ran::Closure {
        ploke_test_utils::ran::Closure {
            around: self.around.clone(),
            own: self.own,
            has_more: self.has_more,
        }
    }

    /// One with exactly this number, for tests.
    #[cfg(test)]
    pub fn exact(around: &[u32], own: u32) -> Self {
        Self {
            around: around.to_vec(),
            own,
            has_more: false,
        }
    }
}

/// Something with a number that is written outside of macro calls.
struct Numbered {
    start: u32,
    end: u32,
    /// What stands before the numbers of those in it.
    inside: Vec<u32>,
    /// How many of those there are.
    count: u32,
}

/// For each closure in `sites.closures`. `is_async`: the function is an `async fn`, so all of its code is in a closure.
pub fn numbers(tree: &Tree, is_async: bool) -> Vec<Number> {
    let closures = &tree.sites.closures;
    counted(tree, is_async).unwrap_or_else(|| vec![Number::any(); closures.len()])
}

/// `None` if the numbers are not certain.
fn counted(tree: &Tree, is_async: bool) -> Option<Vec<Number>> {
    let (code, sites) = (&*tree.code, &tree.sites);
    let has_code = |kind: &ItemKind| {
        use ItemKind::*;
        !matches!(
            kind,
            Struct { .. } | Enum(_) | Union(_) | Type { .. } | ExternCrate { .. } | InGraph { .. }
        )
    };
    // The closures of an item in the code count for that item, and those of a const for the const.
    let mut items = code.blocks.iter().flat_map(|(_, block)| &block.items);
    let is_open = !matches!(code.root, Root::Code(_))
        || !code.unread.is_empty()
        || !code.left_out.is_empty()
        // Another build can have more or less than what is read here.
        || code.attributes.iter().any(|one| one.is_open || one.path.starts_with("cfg"))
        || items.any(|item| has_code(&item.kind))
        || sites.closures.iter().any(|id| sites.exprs[id].is_const);
    if is_open {
        return None;
    }
    let calls = code.macro_calls.iter();
    let calls: Vec<_> = calls.map(|(id, _)| code.place_of(id)).collect();
    // The number of a closure in `sites.closures`, or `None` for an `async` block.
    let closures = sites.closures.iter().enumerate();
    let closures = closures.map(|(at, id)| (code.whole(*id), Some(at)));
    let blocks = code.exprs.iter().filter_map(|(id, expr)| match expr {
        Expr::Block(BlockKind::Async { .. }, _) => Some((code.whole(id), None)),
        _ => None,
    });
    let mut all: Vec<_> = closures.chain(blocks).collect();
    let is_made = |place: &BodyPlace| {
        let mut calls = calls.iter();
        calls.any(|call| call.start <= place.start && place.end <= call.end)
    };
    // An outer one comes before those in it, and what macros make at the end, when all others are counted.
    all.sort_by_key(|(place, _)| (is_made(place), place.start, u32::MAX - place.end));
    let mut found = vec![Number::any(); sites.closures.len()];
    let mut open = vec![Numbered {
        start: 0,
        end: u32::MAX,
        inside: if is_async { vec![0] } else { Vec::new() },
        count: 0,
    }];
    for (place, closure) in all {
        let is_around = |one: &Numbered| one.start <= place.start && place.end <= one.end;
        let around = open.iter_mut().rfind(|one| is_around(one))?;
        let has_more = is_made(&place);
        let number = Number {
            around: around.inside.clone(),
            own: around.count,
            has_more,
        };
        if !has_more {
            around.count += 1;
            let mut inside = [&number.around[..], &[number.own]].concat();
            // The code of `async || ..` is a closure in the closure.
            let is_async = closure.is_some_and(
                |at| matches!(&code[sites.closures[at]], Expr::Closure(own) if own.is_async),
            );
            inside.extend(is_async.then_some(0));
            open.push(Numbered {
                start: place.start,
                end: place.end,
                inside,
                count: 0,
            });
        }
        if let Some(at) = closure {
            found[at] = number;
        }
    }
    Some(found)
}
