//! What each piece reaches, by groups of pieces that can run each other. `design-check-reach.md` says why not from each
//! piece on its own.

use std::collections::{BTreeMap, VecDeque};

use ploke_core::Answer;

use super::facts::{Facts, Gap, PieceId, Reason, Step, Target};
use super::lists::{Forbidden, Guard};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Clear,
    Forbidden,
    CannotTell,
    /// Protected code that reaches a forbidden function. There may be more than is known if it has reasons.
    Allowed,
}

impl Verdict {
    pub const ALL: [Self; 4] = [
        Self::Clear,
        Self::Forbidden,
        Self::CannotTell,
        Self::Allowed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Forbidden => "forbidden",
            Self::CannotTell => "can't tell",
            Self::Allowed => "allowed",
        }
    }
}

/// What one piece reaches, itself included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reach {
    pub verdict: Verdict,
    /// The kinds of forbidden functions, by their number in the list.
    pub kinds: u32,
    /// See [`Reason::bit`].
    pub reasons: u32,
    /// Then the panic hook runs, which a program has once. So it changes no verdict, and is said beside it.
    pub can_panic: bool,
}

pub struct Spread {
    pub reach: Vec<Reach>,
    /// Own gaps of each piece, with the code outside that was not read.
    pub gaps: Vec<Vec<Gap>>,
    /// For each piece, how many that cannot be told, itself included, have it on their way.
    pub above: Vec<usize>,
    outside: Side,
    inside: Side,
}

/// The pieces and steps as one side sees them.
struct Side {
    steps: Vec<Vec<(u32, usize)>>,
    group_of: Vec<u32>,
    groups: usize,
    kinds: Vec<u32>,
    reasons: Vec<u32>,
    panics: Vec<bool>,
    /// The next step on the shortest way to a forbidden function, and its line.
    next: Vec<Option<Next>>,
}

#[derive(Debug, Clone)]
enum Next {
    Piece(u32, usize),
    Door(String, usize),
}

struct Own {
    kinds: Vec<u32>,
    reasons: Vec<u32>,
    panics: Vec<bool>,
    doors: Vec<Option<(String, usize)>>,
}

pub fn parts(runs: &Answer<Vec<Step>, Gap>) -> (&[Step], &[Gap]) {
    match runs {
        Answer::All(steps) => (steps, &[]),
        Answer::AtLeast(more) => (&more.found, more.gaps()),
    }
}

pub fn spread(facts: &Facts, forbidden: &Forbidden, guard: &Guard) -> Spread {
    let count = facts.pieces.len();
    let mut own = Own {
        kinds: vec![0; count],
        reasons: vec![0; count],
        panics: vec![false; count],
        doors: vec![None; count],
    };
    let mut gaps = Vec::with_capacity(count);
    let mut inner = Vec::with_capacity(count);
    for (number, piece) in facts.pieces.iter().enumerate() {
        let (steps, known) = parts(&piece.runs);
        let mut known = known.to_vec();
        own.panics[number] = piece.can_panic;
        let mut to = Vec::new();
        for step in steps {
            match &step.to {
                Target::Piece(id) => to.push((id.0, step.line)),
                Target::Outside(path) => match forbidden.kind_of(path) {
                    Some(kind) => {
                        own.kinds[number] |= 1 << kind;
                        own.doors[number].get_or_insert_with(|| (path.clone(), step.line));
                    }
                    None => {
                        let start = path.split("::").next().unwrap_or_default();
                        let is_std = ["std", "core", "alloc"].contains(&start);
                        let reason = if is_std {
                            Reason::StdNotRead
                        } else {
                            Reason::PackageNotRead
                        };
                        known.push(Gap {
                            reason,
                            name: path.clone(),
                            line: step.line,
                        });
                    }
                },
            }
        }
        own.reasons[number] = known.iter().fold(0, |bits, gap| bits | gap.reason.bit());
        gaps.push(known);
        inner.push(to);
    }
    let mut outer = inner.clone();
    for (from, steps) in outer.iter_mut().enumerate() {
        if !guard.is_protected[from] {
            steps.retain(|(to, _)| !guard.is_entry[*to as usize]);
        }
    }
    let (outside, inside) = (Side::new(outer, &own), Side::new(inner, &own));

    let reach: Vec<_> = (0..count)
        .map(|number| {
            let is_inside = guard.is_protected[number];
            let side = if is_inside { &inside } else { &outside };
            let group = side.group_of[number] as usize;
            let (kinds, reasons) = (side.kinds[group], side.reasons[group]);
            let verdict = match (kinds, reasons, is_inside) {
                (1.., _, false) => Verdict::Forbidden,
                (1.., _, true) => Verdict::Allowed,
                (0, 1.., _) => Verdict::CannotTell,
                (0, 0, _) => Verdict::Clear,
            };
            Reach {
                verdict,
                kinds,
                reasons,
                can_panic: side.panics[group],
            }
        })
        .collect();

    let mut above = vec![0; count];
    for (side, is_inside) in [(&outside, false), (&inside, true)] {
        let counts = |number: usize| {
            facts.pieces[number].is_counted()
                && guard.is_protected[number] == is_inside
                && reach[number].verdict == Verdict::CannotTell
        };
        side.count_above(&gaps, counts, &mut above);
    }
    Spread {
        reach,
        gaps,
        above,
        outside,
        inside,
    }
}

impl Side {
    fn new(steps: Vec<Vec<(u32, usize)>>, own: &Own) -> Self {
        let (group_of, groups) = groups_of(&steps);
        let mut side = Self {
            kinds: vec![0; groups],
            reasons: vec![0; groups],
            panics: vec![false; groups],
            next: Vec::new(),
            steps,
            group_of,
            groups,
        };
        for number in side.callees_first() {
            let group = side.group_of[number] as usize;
            let (mut kinds, mut reasons) = (own.kinds[number], own.reasons[number]);
            let mut can_panic = own.panics[number];
            for (to, _) in &side.steps[number] {
                let to = side.group_of[*to as usize] as usize;
                kinds |= side.kinds[to];
                reasons |= side.reasons[to];
                can_panic |= side.panics[to];
            }
            side.kinds[group] |= kinds;
            side.reasons[group] |= reasons;
            side.panics[group] |= can_panic;
        }
        side.next = side.ways(own);
        side
    }

    /// The pieces, sorted so that all that a group runs comes before it.
    fn callees_first(&self) -> Vec<usize> {
        let mut order: Vec<_> = (0..self.steps.len()).collect();
        order.sort_by_key(|number| self.group_of[*number]);
        order
    }

    /// One search backwards from all pieces that name a forbidden function.
    fn ways(&self, own: &Own) -> Vec<Option<Next>> {
        let mut callers = vec![Vec::new(); self.steps.len()];
        for (from, steps) in self.steps.iter().enumerate() {
            for (to, line) in steps {
                callers[*to as usize].push((from, *line));
            }
        }
        let doors = own.doors.iter().cloned();
        let mut next: Vec<_> = doors
            .map(|door| door.map(|(path, line)| Next::Door(path, line)))
            .collect();
        let mut todo: VecDeque<_> = (0..next.len())
            .filter(|number| next[*number].is_some())
            .collect();
        while let Some(to) = todo.pop_front() {
            for (from, line) in &callers[to] {
                if next[*from].is_none() {
                    next[*from] = Some(Next::Piece(to as u32, *line));
                    todo.push_back(*from);
                }
            }
        }
        next
    }

    /// How many pieces that `counts` takes reach one of `marked`.
    fn count_reaching(
        &self,
        marked: impl Iterator<Item = usize>,
        counts: impl Fn(usize) -> bool,
    ) -> usize {
        let mut has = vec![false; self.groups];
        for number in marked {
            has[self.group_of[number] as usize] = true;
        }
        for number in self.callees_first() {
            let group = self.group_of[number] as usize;
            has[group] |= self.steps[number]
                .iter()
                .any(|(to, _)| has[self.group_of[*to as usize] as usize]);
        }
        let all = (0..self.steps.len()).filter(|number| counts(*number));
        all.filter(|number| has[self.group_of[*number] as usize])
            .count()
    }

    /// Adds to `above`, for each piece with a gap, how many pieces that `counts` takes reach it. 64 pieces at a time.
    fn count_above(&self, gaps: &[Vec<Gap>], counts: impl Fn(usize) -> bool, above: &mut [usize]) {
        let mut weights = vec![0; self.groups];
        for number in (0..self.steps.len()).filter(|number| counts(*number)) {
            weights[self.group_of[number] as usize] += 1;
        }
        let mut between = Vec::new();
        for (from, steps) in self.steps.iter().enumerate() {
            let from = self.group_of[from];
            let steps = steps
                .iter()
                .map(|(to, _)| (from, self.group_of[*to as usize]));
            between.extend(steps.filter(|(from, to)| from != to));
        }
        between.sort_unstable();
        between.dedup();
        let open: Vec<_> = (0..gaps.len())
            .filter(|number| !gaps[*number].is_empty())
            .collect();
        for part in open.chunks(64) {
            let mut bits = vec![0_u64; self.groups];
            for (bit, number) in part.iter().enumerate() {
                bits[self.group_of[*number] as usize] |= 1 << bit;
            }
            for (from, to) in &between {
                bits[*from as usize] |= bits[*to as usize];
            }
            for (bits, weight) in bits.iter().zip(&weights) {
                let mut left = if *weight > 0 { *bits } else { 0 };
                while left != 0 {
                    above[part[left.trailing_zeros() as usize]] += weight;
                    left &= left - 1;
                }
            }
        }
    }
}

/// The group of each piece, and how many there are: Tarjan's algorithm, without recursion. A group has a higher number than
/// all others that it runs.
fn groups_of(steps: &[Vec<(u32, usize)>]) -> (Vec<u32>, usize) {
    const NEW: u32 = u32::MAX;
    let count = steps.len();
    let (mut found, mut low) = (vec![NEW; count], vec![0; count]);
    let mut group_of = vec![NEW; count];
    let (mut open, mut groups, mut time) = (Vec::new(), 0, 0);
    for root in 0..count {
        if found[root] != NEW {
            continue;
        }
        let mut path = vec![(root, 0)];
        while let Some((piece, at)) = path.pop() {
            if at == 0 {
                (found[piece], low[piece]) = (time, time);
                time += 1;
                open.push(piece);
            } else {
                let last = steps[piece][at - 1].0 as usize;
                low[piece] = low[piece].min(low[last]);
            }
            let mut at = at;
            let mut deeper = None;
            while let Some((to, _)) = steps[piece].get(at) {
                let to = *to as usize;
                at += 1;
                if found[to] == NEW {
                    deeper = Some(to);
                    break;
                }
                if group_of[to] == NEW {
                    low[piece] = low[piece].min(found[to]);
                }
            }
            if let Some(to) = deeper {
                path.push((piece, at));
                path.push((to, 0));
                continue;
            }
            if low[piece] == found[piece] {
                while let Some(member) = open.pop() {
                    group_of[member] = groups;
                    if member == piece {
                        break;
                    }
                }
                groups += 1;
            }
        }
    }
    (group_of, groups as usize)
}

impl Spread {
    /// For each name of this reason, how many functions that cannot be told reach one of it. A function counts for each name.
    pub fn blocked_by_name(
        &self,
        facts: &Facts,
        guard: &Guard,
        reason: Reason,
    ) -> Vec<(usize, String)> {
        let mut names: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (number, gaps) in self.gaps.iter().enumerate() {
            for gap in gaps.iter().filter(|gap| gap.reason == reason) {
                names.entry(&gap.name).or_default().push(number);
            }
        }
        let blocked = names.into_iter().map(|(name, own)| {
            let sides = [(&self.outside, false), (&self.inside, true)];
            let count = sides.map(|(side, is_inside)| {
                side.count_reaching(own.iter().copied(), |number| {
                    facts.pieces[number].is_counted()
                        && guard.is_protected[number] == is_inside
                        && self.reach[number].verdict == Verdict::CannotTell
                })
            });
            (count[0] + count[1], name.to_string())
        });
        let mut blocked: Vec<_> = blocked.collect();
        blocked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        blocked
    }

    /// The shortest way from a piece to a forbidden function: each piece with the line of the step, then the function.
    pub fn way(&self, facts: &Facts, guard: &Guard, from: PieceId) -> Vec<String> {
        let side = if guard.is_protected[from.index()] {
            &self.inside
        } else {
            &self.outside
        };
        let mut way = Vec::new();
        let mut now = from.index();
        while let Some(next) = &side.next[now] {
            let piece = &facts.pieces[now];
            match next {
                Next::Piece(to, line) => {
                    way.push(format!("{} ({}:{line})", piece.path, piece.file));
                    now = *to as usize;
                }
                Next::Door(path, line) => {
                    way.push(format!("{} ({}:{line})", piece.path, piece.file));
                    way.push(path.clone());
                    break;
                }
            }
        }
        way
    }
}

#[cfg(test)]
mod tests {
    use super::Verdict::{Allowed, CannotTell, Clear, Forbidden};
    use super::*;
    use crate::reach::facts::{Piece, PieceKind};
    use crate::reach::lists::Forbidden as List;

    /// `a > b x` runs `b` and names `x`, which is on the list if it starts with `bad`, and `?` is a gap.
    fn facts(lines: &[&str]) -> Facts {
        let name = |line: &&str| line.split(' ').next().unwrap().to_string();
        let names: Vec<_> = lines.iter().map(name).collect();
        let pieces = lines.iter().map(|line| {
            let (mut steps, mut gaps) = (Vec::new(), Vec::new());
            for word in line.split(' ').skip(1) {
                let to = names.iter().position(|name| name == word);
                match to {
                    _ if word == "?" => {
                        gaps.push(Gap {
                            reason: Reason::Method,
                            name: "x".into(),
                            line: 1,
                        });
                    }
                    Some(to) => steps.push(Step {
                        to: Target::Piece(PieceId(to as u32)),
                        line: 1,
                    }),
                    None => steps.push(Step {
                        to: Target::Outside(word.into()),
                        line: 1,
                    }),
                }
            }
            Piece {
                kind: PieceKind::Function,
                package: "p".into(),
                path: name(line),
                file: "f".into(),
                line: 1,
                is_test: false,
                closure: None,
                can_panic: name(line) == "f",
                runs: Answer::new(steps, gaps),
            }
        });
        Facts {
            pieces: pieces.collect(),
            switched_off: 0,
            list_notes: Vec::new(),
        }
    }

    fn verdicts(lines: &[&str], guard: &str) -> Vec<Verdict> {
        let facts = facts(lines);
        let list = List::parse("[bad]\nbad::door").unwrap();
        let guard = Guard::parse(guard, &facts).unwrap();
        let spread = spread(&facts, &list, &guard);
        spread.reach.iter().map(|reach| reach.verdict).collect()
    }

    #[test]
    fn a_cycle_shares_what_one_of_it_reaches() {
        // A walk that remembers `b` while `a` is open takes `b` for clear.
        let found = verdicts(
            &[
                "a b c",
                "b a",
                "c bad::door::now",
                "d e",
                "e d",
                "f ?",
                "g f d",
            ],
            "",
        );
        assert_eq!(
            found,
            [
                Forbidden, Forbidden, Forbidden, Clear, Clear, CannotTell, CannotTell
            ]
        );
    }

    #[test]
    fn code_that_was_not_read_is_never_clear() {
        assert_eq!(
            verdicts(&["a bad::doors", "b std::max"], ""),
            [CannotTell, CannotTell]
        );
    }

    #[test]
    fn a_way_ends_at_an_entry_and_not_at_other_protected_code() {
        let lines = [
            "out in::go",
            "sly in::raw",
            "in::go in::raw out2",
            "in::raw bad::door",
            "out2 ?",
            "both in::go in::raw",
        ];
        let found = verdicts(&lines, "protect in\nenter in::go");
        assert_eq!(
            found,
            [Clear, Forbidden, Allowed, Allowed, CannotTell, Forbidden]
        );
        assert_eq!(verdicts(&lines, "")[0], Forbidden);
    }

    #[test]
    fn the_shortest_way_and_who_is_above() {
        let facts = facts(&["a b c", "b c", "c d", "d bad::door", "e f", "f ? e", "g f"]);
        let list = List::parse("[bad]\nbad::door").unwrap();
        let guard = Guard::none(&facts);
        let spread = spread(&facts, &list, &guard);
        let way = spread.way(&facts, &guard, PieceId(0));
        let panics: Vec<_> = spread.reach.iter().map(|reach| reach.can_panic).collect();
        assert_eq!(panics, [false, false, false, false, true, true, true]);
        assert_eq!(way, ["a (f:1)", "c (f:1)", "d (f:1)", "bad::door"]);
        assert_eq!(spread.above, [0, 0, 0, 0, 0, 3, 0]);
    }

    #[test]
    fn a_name_blocks_all_that_reach_it_and_each_once() {
        let facts = facts(&["a b c", "b ? c", "c ? ?", "d a", "e bad::door c", "f"]);
        let list = List::parse("[bad]\nbad::door").unwrap();
        let guard = Guard::none(&facts);
        let spread = spread(&facts, &list, &guard);
        let blocked = |reason| spread.blocked_by_name(&facts, &guard, reason);
        // `e` is forbidden whatever `x` is
        assert_eq!(blocked(Reason::Method), [(4, "x".to_string())]);
        assert_eq!(blocked(Reason::CodeMacro), []);
    }
}
