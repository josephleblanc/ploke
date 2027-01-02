//! What each piece reaches, by groups of pieces that can run each other. `design-check-reach.md` says why not from each
//! piece on its own.

use std::collections::{BTreeMap, VecDeque};

use ploke_core::Answer;

use super::facts::{Facts, Gap, PieceId, Reason, Step, Target, Unsafe};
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
    /// Its group has a certain way to protected code that is no entry point. Only from outside; see [`Guard`].
    pub crossed: bool,
    /// Then the panic hook runs, which a program has once. So it changes no verdict, and is said beside it.
    pub can_panic: bool,
    /// What is refused in editable code, itself or by a certain step: [`Unsafe::bit`]. Outside of protected code that is `forbidden`.
    pub refused: u32,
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
    steps: Vec<Vec<Way>>,
    group_of: Vec<u32>,
    groups: usize,
    kinds: Vec<u32>,
    reasons: Vec<u32>,
    refused: Vec<u32>,
    /// Whether a group has a certain way to protected code that is no entry point, or is one. Only from outside: protected
    /// code may run protected code.
    crossed: Vec<bool>,
    panics: Vec<bool>,
    /// The next step on a way to a forbidden function, or to protected code that is no entry point: on the shortest of the
    /// certain ways, if there is one.
    next: Vec<Option<Next>>,
    /// Whether each step of that way is certain.
    is_sure: Vec<bool>,
}

/// A step to a piece.
#[derive(Debug, Clone, Copy)]
struct Way {
    to: u32,
    line: usize,
    is_sure: bool,
}

#[derive(Debug, Clone)]
enum Next {
    Piece(u32, usize),
    Door(String, usize),
    /// Protected code that is no entry point: the way ends with that piece itself.
    Guarded(u32, usize),
    /// A piece that is refused in its own text, and for what. It ends the way as a door does.
    Refused(u32, Unsafe),
}

struct Own {
    kinds: Vec<u32>,
    reasons: Vec<u32>,
    /// What each piece refuses in its own text, [`Unsafe::bit`] of each, and the first of it.
    refused: Vec<u32>,
    first_refusal: Vec<Option<Unsafe>>,
    panics: Vec<bool>,
    /// The forbidden function that it names, with the line, and whether it is certain that this one is meant.
    doors: Vec<Option<(String, usize, bool)>>,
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
        refused: facts
            .pieces
            .iter()
            .map(|piece| {
                piece
                    .refusals
                    .iter()
                    .fold(0, |bits, one| bits | one.kind.bit())
            })
            .collect(),
        first_refusal: facts
            .pieces
            .iter()
            .map(|piece| piece.refusals.first().map(|one| one.kind))
            .collect(),
        panics: vec![false; count],
        doors: vec![None; count],
    };
    let mut gaps = Vec::with_capacity(count);
    let mut inner = Vec::with_capacity(count);
    for (number, piece) in facts.pieces.iter().enumerate() {
        let (steps, known) = parts(&piece.runs);
        let mut known = known.to_vec();
        known.extend(facts.c_names.gap_of(piece));
        own.panics[number] = piece.can_panic;
        let mut to = Vec::new();
        for step in steps {
            match &step.to {
                Target::Piece(id) => to.push(Way {
                    to: id.0,
                    line: step.line,
                    is_sure: step.is_sure,
                }),
                Target::Outside(path) => match forbidden.kind_of(path) {
                    Some(kind) => {
                        own.kinds[number] |= 1 << kind;
                        let door = &mut own.doors[number];
                        if door.as_ref().is_none_or(|known| step.is_sure && !known.2) {
                            *door = Some((path.clone(), step.line, step.is_sure));
                        }
                        if !step.is_sure {
                            known.push(Gap {
                                reason: Reason::MayReach,
                                name: path.clone(),
                                line: step.line,
                            });
                        }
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
            steps.retain(|step| !guard.is_entry[step.to as usize]);
        }
    }
    // Protected code that is no entry point. From outside, a certain step to it is forbidden as a way to a door is.
    let guarded: Vec<bool> = (0..count)
        .map(|number| guard.is_protected[number] && !guard.is_entry[number])
        .collect();
    let (outside, inside) = (
        Side::new(outer, &own, Some(&guarded)),
        Side::new(inner, &own, None),
    );
    for (number, gaps) in gaps.iter_mut().enumerate() {
        let is_inside = guard.is_protected[number];
        let side = if is_inside { &inside } else { &outside };
        let steps = side.steps[number].iter();
        gaps.extend(steps.filter(|step| side.may_reach(step)).map(|step| Gap {
            reason: Reason::MayReach,
            name: facts.pieces[step.to as usize].path.clone(),
            line: step.line,
        }));
        let steps = side.steps[number].iter();
        gaps.extend(steps.filter(|step| side.may_cross(step)).map(|step| Gap {
            reason: Reason::MayCross,
            name: facts.pieces[step.to as usize].path.clone(),
            line: step.line,
        }));
    }

    let reach: Vec<_> = (0..count)
        .map(|number| {
            let is_inside = guard.is_protected[number];
            let side = if is_inside { &inside } else { &outside };
            let group = side.group_of[number] as usize;
            let (kinds, reasons) = (side.kinds[group], side.reasons[group]);
            let verdict = match (side.is_sure[number], kinds | reasons, is_inside) {
                (true, _, false) => Verdict::Forbidden,
                (true, _, true) => Verdict::Allowed,
                (false, 1.., _) => Verdict::CannotTell,
                (false, 0, _) => Verdict::Clear,
            };
            Reach {
                verdict,
                kinds,
                reasons,
                crossed: side.crossed[group],
                can_panic: side.panics[group],
                refused: side.refused[group],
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
    /// `guarded`: for each piece of the outside, whether it is protected code that is no entry point. `None` for the side of
    /// the protected code itself, which may run protected code.
    fn new(steps: Vec<Vec<Way>>, own: &Own, guarded: Option<&[bool]>) -> Self {
        let (group_of, groups) = groups_of(&steps);
        let mut side = Self {
            kinds: vec![0; groups],
            reasons: vec![0; groups],
            refused: vec![0; groups],
            crossed: vec![false; groups],
            panics: vec![false; groups],
            next: vec![None; steps.len()],
            is_sure: Vec::new(),
            steps,
            group_of,
            groups,
        };
        for (number, is_one) in guarded.into_iter().flatten().enumerate() {
            side.crossed[side.group_of[number] as usize] |= *is_one;
        }
        let order = side.callees_first();
        for number in &order {
            let group = side.group_of[*number] as usize;
            let (mut kinds, mut crossed, mut refused) =
                (own.kinds[*number], false, own.refused[*number]);
            for step in &side.steps[*number] {
                let to = side.group_of[step.to as usize] as usize;
                kinds |= side.kinds[to];
                refused |= side.refused[to];
                crossed |= side.crossed[to];
            }
            side.kinds[group] |= kinds;
            side.refused[group] |= refused;
            side.crossed[group] |= crossed;
        }
        // After that: of a group, all has to be known before one of its steps is judged.
        for number in order {
            let group = side.group_of[number] as usize;
            let (mut reasons, mut can_panic) = (own.reasons[number], own.panics[number]);
            for step in &side.steps[number] {
                let to = side.group_of[step.to as usize] as usize;
                reasons |= side.reasons[to];
                can_panic |= side.panics[to];
                if side.may_reach(step) {
                    reasons |= Reason::MayReach.bit();
                }
                if side.may_cross(step) {
                    reasons |= Reason::MayCross.bit();
                }
            }
            side.reasons[group] |= reasons;
            side.panics[group] |= can_panic;
        }
        side.find_ways(own, true, guarded);
        side.is_sure = side.next.iter().map(Option::is_some).collect();
        side.find_ways(own, false, guarded);
        side
    }

    /// Whether it is only one of several that it can be, and leads to a forbidden function or to refused code.
    fn may_reach(&self, step: &Way) -> bool {
        let to = self.group_of[step.to as usize] as usize;
        !step.is_sure && (self.kinds[to] != 0 || self.refused[to] != 0)
    }

    /// Whether it is only one of several that it can be, and leads to protected code that is no entry point.
    fn may_cross(&self, step: &Way) -> bool {
        !step.is_sure && self.crossed[self.group_of[step.to as usize] as usize]
    }

    /// The pieces, sorted so that all that a group runs comes before it.
    fn callees_first(&self) -> Vec<usize> {
        let mut order: Vec<_> = (0..self.steps.len()).collect();
        order.sort_by_key(|number| self.group_of[*number]);
        order
    }

    /// One search backwards from all pieces that name a forbidden function, or that have a way already, and from all that
    /// step, certain or not, to protected code that is no entry point.
    fn find_ways(&mut self, own: &Own, only_sure: bool, guarded: Option<&[bool]>) {
        let mut callers = vec![Vec::new(); self.steps.len()];
        for (from, steps) in self.steps.iter().enumerate() {
            for step in steps.iter().filter(|step| step.is_sure || !only_sure) {
                callers[step.to as usize].push((from, step.line));
            }
        }
        for (next, door) in self.next.iter_mut().zip(&own.doors) {
            if let (None, Some((path, line, is_sure))) = (&next, door)
                && (*is_sure || !only_sure)
            {
                *next = Some(Next::Door(path.clone(), *line));
            }
        }
        // What a piece refuses in its own text is the end of a way, as a door is. Each caller with a certain step to it is refused too.
        for (number, next) in self.next.iter_mut().enumerate() {
            if next.is_none()
                && let Some(first) = own.first_refusal[number]
            {
                *next = Some(Next::Refused(number as u32, first));
            }
        }
        if let Some(guarded) = guarded {
            for (next, steps) in self.next.iter_mut().zip(&self.steps) {
                let end = steps
                    .iter()
                    .find(|step| guarded[step.to as usize] && (step.is_sure || !only_sure));
                if next.is_none()
                    && let Some(step) = end
                {
                    *next = Some(Next::Guarded(step.to, step.line));
                }
            }
        }
        let mut todo: VecDeque<_> = (0..self.next.len())
            .filter(|number| self.next[*number].is_some())
            .collect();
        while let Some(to) = todo.pop_front() {
            for (from, line) in &callers[to] {
                if self.next[*from].is_none() {
                    self.next[*from] = Some(Next::Piece(to as u32, *line));
                    todo.push_back(*from);
                }
            }
        }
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
                .any(|step| has[self.group_of[step.to as usize] as usize]);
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
                .map(|step| (from, self.group_of[step.to as usize]));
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
fn groups_of(steps: &[Vec<Way>]) -> (Vec<u32>, usize) {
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
                let last = steps[piece][at - 1].to as usize;
                low[piece] = low[piece].min(low[last]);
            }
            let mut at = at;
            let mut deeper = None;
            while let Some(step) = steps[piece].get(at) {
                let to = step.to as usize;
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

    /// A way from a piece to a forbidden function or to protected code that is no entry point, the shortest if it is certain:
    /// each piece with the line of the step, then the function, or that piece.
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
                Next::Refused(to, kind) => {
                    let end = &facts.pieces[*to as usize];
                    let line = |piece: &super::facts::Piece| {
                        piece
                            .refusals
                            .iter()
                            .find(|one| one.kind == *kind)
                            .map_or(piece.line, |one| one.line)
                    };
                    way.push(format!("{} ({}:{})", piece.path, piece.file, line(piece)));
                    if *to as usize != now {
                        way.push(format!("{} ({}:{})", end.path, end.file, line(end)));
                    }
                    way.push(kind.text().to_string());
                    break;
                }
                Next::Guarded(to, line) => {
                    way.push(format!("{} ({}:{line})", piece.path, piece.file));
                    let end = &facts.pieces[*to as usize];
                    way.push(format!(
                        "{} ({}:{}), protected code that is no entry point",
                        end.path, end.file, end.line
                    ));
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
    use crate::reach::c_names::CNames;
    use crate::reach::facts::{Piece, PieceKind};
    use crate::reach::lists::Forbidden as List;

    /// `a b x` runs `b` and names `x`, which is on the list if it starts with `bad`, and `?` is a gap. `~b` is perhaps `b`.
    fn facts(lines: &[&str]) -> Facts {
        let name = |line: &&str| line.split(' ').next().unwrap().to_string();
        let names: Vec<_> = lines.iter().map(name).collect();
        let pieces = lines.iter().map(|line| {
            let (mut steps, mut gaps) = (Vec::new(), Vec::new());
            for word in line.split(' ').skip(1) {
                let is_sure = !word.starts_with('~');
                let word = word.trim_start_matches('~');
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
                        is_sure,
                    }),
                    None => steps.push(Step {
                        to: Target::Outside(word.into()),
                        line: 1,
                        is_sure,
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
                refusals: Vec::new(),
                runs: Answer::new(steps, gaps),
            }
        });
        Facts {
            pieces: pieces.collect(),
            c_names: CNames::of_no_build(),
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
    fn only_a_way_that_is_certain_is_forbidden() {
        let lines = [
            "a ~b",
            "b bad::door",
            "c ~d",
            "d",
            "e ~bad::door",
            "f a",
            "g ~b b",
            // A cycle that is entered by a guess, with a certain way out of it.
            "h i",
            "i ~h j",
            "j h ~b",
        ];
        let facts = facts(&lines);
        let list = List::parse("[bad]\nbad::door").unwrap();
        let guard = Guard::none(&facts);
        let spread = spread(&facts, &list, &guard);
        let found: Vec<_> = spread.reach.iter().map(|reach| reach.verdict).collect();
        assert_eq!(
            found,
            [
                CannotTell, Forbidden, Clear, Clear, CannotTell, CannotTell, Forbidden, CannotTell,
                CannotTell, CannotTell
            ]
        );
        let gaps = |number: usize| -> Vec<&str> {
            let gaps = spread.gaps[number].iter();
            gaps.map(|gap| &gap.name[..]).collect()
        };
        assert_eq!(gaps(0), ["b"]);
        assert_eq!(gaps(4), ["bad::door"]);
        assert_eq!(gaps(9), ["b"]);
        assert_eq!(
            spread.way(&facts, &guard, PieceId(6)),
            ["g (f:1)", "b (f:1)", "bad::door"]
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

    /// A step from outside to protected code that is no entry point is forbidden, as a way to a door is, and names its way.
    /// Only one of several such steps is `can't tell`. An entry point ends the way, a type runs nothing, and protected code
    /// may run protected code.
    #[test]
    fn a_way_to_protected_code_that_is_no_entry_point_is_forbidden() {
        let lines = [
            "out in::go",
            "sly in::raw",
            "deep sly",
            "maybe ~in::raw",
            "both in::go in::raw",
            "turn in::raw turn",
            "in::go in::raw",
            "in::raw",
            "in::deep in::raw",
            "type_only",
        ];
        let guard = "protect in\nenter in::go";
        assert_eq!(
            verdicts(&lines, guard),
            [
                Clear, Forbidden, Forbidden, CannotTell, Forbidden, Forbidden, Clear, Clear, Clear,
                Clear,
            ]
        );
        // Without the protection, the same steps lead to code that is clear.
        assert_eq!(verdicts(&lines, "")[1], Clear);
        let facts = facts(&lines);
        let list = List::parse("[bad]\nbad::door").unwrap();
        let guard = Guard::parse(guard, &facts).unwrap();
        let spread = spread(&facts, &list, &guard);
        let end = "in::raw (f:1), protected code that is no entry point";
        assert_eq!(spread.way(&facts, &guard, PieceId(1)), ["sly (f:1)", end]);
        assert_eq!(
            spread.way(&facts, &guard, PieceId(2)),
            ["deep (f:1)", "sly (f:1)", end]
        );
        // The one that is not certain has no certain way, and the reason names what it can lead to.
        assert_eq!(spread.way(&facts, &guard, PieceId(3)), ["maybe (f:1)", end]);
        let gaps = |number: usize| -> Vec<(&str, &str)> {
            spread.gaps[number]
                .iter()
                .map(|gap| (gap.reason.key(), &gap.name[..]))
                .collect()
        };
        assert_eq!(gaps(3), [("may-cross", "in::raw")]);
        assert_eq!(gaps(1), []);
        assert_eq!(gaps(7), []);
        // Only from outside: `in::raw` itself, the protected code that the others come to, has it not.
        let crossed: Vec<_> = spread.reach.iter().map(|reach| reach.crossed).collect();
        assert_eq!(
            crossed,
            [
                false, true, true, true, true, true, false, false, false, false
            ]
        );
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
