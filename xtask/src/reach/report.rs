//! What the check found, as text and as JSON. The JSON has the same keys in each run, so that two can be compared.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use itertools::Itertools;
use serde_json::{Value, json};

use super::facts::{Facts, Group, Piece, PieceId, PieceKind, Reason, Target, Unsafe};
use super::lists::{Forbidden, Guard};
use super::spread::{Spread, Verdict, parts};

/// How many places are named for each reason.
const PLACES: usize = 10;

/// How many names and ways the text has.
const NAMES: usize = 8;

/// How many macros are named with what they block.
const MACROS: usize = 40;

/// One run, with one list of protected code.
pub struct Run<'a> {
    pub facts: &'a Facts,
    pub forbidden: &'a Forbidden,
    pub guard: &'a Guard,
    pub spread: &'a Spread,
}

type Counts = BTreeMap<String, [usize; 4]>;

struct Ranked {
    reason: Reason,
    somewhere: usize,
    only: usize,
    /// Pieces that have it in their own code.
    own: usize,
    /// Each with the number of functions that it blocks.
    places: Vec<(usize, String)>,
    names: Vec<(usize, String)>,
}

fn number_of(verdict: Verdict) -> usize {
    Verdict::ALL
        .iter()
        .position(|one| *one == verdict)
        .expect("all are there")
}

impl Run<'_> {
    fn each(&self) -> impl Iterator<Item = (usize, &Piece, Verdict)> {
        let verdicts = self.spread.reach.iter().map(|reach| reach.verdict);
        self.facts
            .pieces
            .iter()
            .zip(verdicts)
            .enumerate()
            .map(|(number, (piece, verdict))| (number, piece, verdict))
    }

    fn counts(&self, group: impl Fn(&Piece) -> Option<String>) -> Counts {
        let mut counts = Counts::new();
        for (_, piece, verdict) in self.each() {
            if let Some(group) = group(piece) {
                counts.entry(group).or_default()[number_of(verdict)] += 1;
            }
        }
        counts
    }

    /// How many functions have each set of reasons.
    fn sets(&self) -> BTreeMap<u32, usize> {
        let mut sets = BTreeMap::new();
        for (number, piece, verdict) in self.each() {
            if piece.is_counted() && verdict == Verdict::CannotTell {
                *sets.entry(self.spread.reach[number].reasons).or_default() += 1;
            }
        }
        sets
    }

    fn blocked_by_macros(&self) -> Vec<(usize, String)> {
        self.spread
            .blocked_by_name(self.facts, self.guard, Reason::CodeMacro)
    }

    fn ranked(&self) -> Vec<Ranked> {
        let sets = self.sets();
        let of = |fits: &dyn Fn(u32) -> bool| -> usize {
            sets.iter()
                .filter(|(set, _)| fits(**set))
                .map(|(_, count)| count)
                .sum()
        };
        let mut ranked: Vec<_> = Reason::ALL
            .iter()
            .map(|reason| {
                let (mut own, mut places, mut names) = (0, Vec::new(), BTreeMap::<_, usize>::new());
                for (number, gaps) in self.spread.gaps.iter().enumerate() {
                    let here: Vec<_> = gaps.iter().filter(|gap| gap.reason == *reason).collect();
                    let piece = &self.facts.pieces[number];
                    let Some(first) = here.first() else { continue };
                    if piece.is_counted() {
                        own += 1;
                        for gap in &here {
                            *names.entry(&gap.name[..]).or_default() += 1;
                        }
                    }
                    let above = self.spread.above[number];
                    if above > 0 {
                        let more = if here.len() > 1 {
                            format!(" and {} more", here.len() - 1)
                        } else {
                            String::new()
                        };
                        let place = format!(
                            "{}:{} `{}`{more} in {}",
                            piece.file, first.line, first.name, piece.path
                        );
                        places.push((above, place));
                    }
                }
                let largest = |mut all: Vec<(usize, String)>, count| {
                    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                    all.truncate(count);
                    all
                };
                Ranked {
                    reason: *reason,
                    somewhere: of(&|set| set & reason.bit() != 0),
                    only: of(&|set| set == reason.bit()),
                    own,
                    places: largest(places, PLACES),
                    names: largest(
                        names
                            .into_iter()
                            .map(|(name, count)| (count, name.to_string()))
                            .collect(),
                        PLACES,
                    ),
                }
            })
            .collect();
        ranked.sort_by_key(|one| (usize::MAX - one.only, usize::MAX - one.somewhere));
        ranked
    }

    /// How many functions are settled if all reasons in `solved` are.
    fn settled(&self, solved: u32) -> usize {
        self.sets()
            .iter()
            .filter(|(set, _)| **set & !solved == 0)
            .map(|(_, count)| count)
            .sum()
    }

    /// The order in which `parts`, each a set of reasons, should be solved, with how many functions are settled then. Most
    /// functions have several reasons, so what each settles alone says little. Found from the end: the one that is missed least
    /// is solved last.
    fn order<T: Copy>(&self, parts: impl Iterator<Item = (T, u32)>) -> Vec<(T, usize)> {
        let sets = self.sets();
        let there = sets.keys().fold(0, |all, set| all | set);
        let settled = |solved: u32| -> usize {
            sets.iter()
                .filter(|(set, _)| **set & !solved == 0)
                .map(|(_, count)| count)
                .sum()
        };
        let mut left: Vec<_> = parts.filter(|(_, bits)| bits & there != 0).collect();
        let mut order = Vec::new();
        while !left.is_empty() {
            let all = left.iter().fold(0, |all, (_, bits)| all | bits);
            let last = (0..left.len()).max_by_key(|number| settled(all & !left[*number].1));
            let (last, _) = left.remove(last.expect("one is left"));
            order.push((last, settled(all)));
        }
        order.reverse();
        order
    }

    fn reason_order(&self) -> Vec<(Reason, usize)> {
        self.order(Reason::ALL.iter().map(|reason| (*reason, reason.bit())))
    }

    fn group_order(&self) -> Vec<(Group, usize)> {
        self.order(Group::ALL.iter().map(|group| (*group, group.bits())))
    }

    /// Clear functions and those of them that can panic, and clear consts and statics.
    fn clear_panics(&self) -> ((usize, usize), usize) {
        let (mut functions, mut values) = ((0, 0), 0);
        for (number, piece, _) in self
            .each()
            .filter(|(_, piece, verdict)| piece.is_counted() && *verdict == Verdict::Clear)
        {
            if piece.kind == PieceKind::Value {
                values += 1;
            } else {
                functions.0 += 1;
                functions.1 += usize::from(self.spread.reach[number].can_panic);
            }
        }
        (functions, values)
    }

    /// The code that names `set_hook`. What it hands over runs at each panic, wherever that is.
    fn hooks(&self) -> Vec<(&str, usize, Verdict)> {
        let mut hooks = Vec::new();
        for (_, piece, verdict) in self.each().filter(|(_, piece, _)| !piece.is_test) {
            for step in parts(&piece.runs).0 {
                if matches!(&step.to, Target::Outside(path) if path == "std::panic::set_hook") {
                    hooks.push((&piece.path[..], step.line, verdict));
                }
            }
        }
        hooks
    }

    /// Each with the number of pieces outside of protected code that name it.
    fn called_inside(&self) -> Vec<(usize, &str)> {
        let mut callers = BTreeMap::new();
        for (number, piece, _) in self.each() {
            if piece.is_test || self.guard.is_protected[number] {
                continue;
            }
            for step in parts(&piece.runs).0.iter().unique_by(|step| &step.to) {
                if let Target::Piece(to) = &step.to {
                    let (to, guard) = (to.0 as usize, self.guard);
                    if guard.is_protected[to]
                        && !guard.is_entry[to]
                        && self.spread.reach[to].kinds != 0
                    {
                        *callers.entry(&self.facts.pieces[to].path[..]).or_default() += 1;
                    }
                }
            }
        }
        callers
            .into_iter()
            .map(|(path, count)| (count, path))
            .sorted_by(|a, b| b.cmp(a))
            .collect()
    }

    fn kinds(&self, bits: u32) -> String {
        let kinds = self.forbidden.kinds.iter().enumerate();
        kinds
            .filter(|(number, _)| bits & (1 << number) != 0)
            .map(|(_, kind)| kind)
            .join(", ")
    }

    /// For each kind of [`Unsafe`], in written code without tests: how many pieces have it in their own text outside of protected
    /// code, how many more are refused only because a certain way leads to one, and how many have it inside.
    fn refusals(&self) -> Vec<(Unsafe, [usize; 3])> {
        Unsafe::ALL
            .iter()
            .map(|kind| {
                let mut counts = [0; 3];
                for (number, piece, verdict) in self.each() {
                    if !piece.is_counted() {
                        continue;
                    }
                    let reach = self.spread.reach[number];
                    if reach.refused & kind.bit() == 0 {
                        continue;
                    }
                    let own = piece.refusals.iter().any(|one| one.kind == *kind);
                    match (self.guard.is_protected[number], own) {
                        (true, _) => counts[2] += 1,
                        (false, true) => counts[0] += 1,
                        (false, false) if verdict == Verdict::Forbidden => counts[1] += 1,
                        (false, false) => {}
                    }
                }
                (*kind, counts)
            })
            .collect()
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out).expect("writing to a string");
        out
    }

    fn write(&self, out: &mut String) -> std::fmt::Result {
        let table = |out: &mut String, title: &str, counts: Counts| -> std::fmt::Result {
            writeln!(
                out,
                "\n{title:<34}{:>8}{:>11}{:>12}{:>9}{:>9}",
                "clear", "forbidden", "can't tell", "allowed", "all"
            )?;
            for (name, [clear, forbidden, open, allowed]) in counts {
                let all = clear + forbidden + open + allowed;
                writeln!(
                    out,
                    "  {name:<32}{clear:>8}{forbidden:>11}{open:>12}{allowed:>9}{all:>9}"
                )?;
            }
            Ok(())
        };
        let part = |piece: &Piece| if piece.is_test { "tests" } else { "the rest" };
        table(
            out,
            "All pieces of code",
            self.counts(|piece| Some(part(piece).to_string())),
        )?;
        table(
            out,
            "Written code, no tests",
            self.counts(|piece| {
                piece
                    .is_counted()
                    .then(|| "all, as counted below".to_string())
            }),
        )?;
        table(
            out,
            "By kind, without tests",
            self.counts(|piece| (!piece.is_test).then(|| piece.kind.label().to_string())),
        )?;
        table(
            out,
            "Written code by package, no tests",
            self.counts(|piece| piece.is_counted().then(|| piece.package.clone())),
        )?;
        table(
            out,
            "Tests by package",
            self.counts(|piece| piece.is_test.then(|| piece.package.clone())),
        )?;
        writeln!(
            out,
            "\nFunctions under a `cfg` that is off, not looked at: {}",
            self.facts.switched_off
        )?;

        let (functions, values) = self.clear_panics();
        writeln!(
            out,
            "\nPanics: the hook that runs then is one for the program, so they change no answer"
        )?;
        writeln!(
            out,
            "  clear functions, methods and closures without tests: {}, of which can panic: {}",
            functions.0, functions.1
        )?;
        writeln!(
            out,
            "  clear consts and statics, whose value the compiler makes: {}",
            values
        )?;
        for (path, line, verdict) in self.hooks() {
            writeln!(out, "  sets the hook: {path}:{line} ({})", verdict.label())?;
        }

        writeln!(
            out,
            "\nWhat is forbidden and reached, in written code without tests"
        )?;
        for (number, kind) in self.forbidden.kinds.iter().enumerate() {
            let has = |number_of: usize| self.spread.reach[number_of].kinds & (1 << number) != 0;
            let of = |wanted| {
                self.each()
                    .filter(|(at, piece, verdict)| {
                        piece.is_counted() && *verdict == wanted && has(*at)
                    })
                    .count()
            };
            writeln!(
                out,
                "  {kind:<32} outside {:>6}, inside {:>6}",
                of(Verdict::Forbidden),
                of(Verdict::Allowed)
            )?;
        }
        // Only from outside: protected code may run protected code.
        let to_protected = self
            .each()
            .filter(|(at, piece, verdict)| {
                piece.is_counted()
                    && *verdict == Verdict::Forbidden
                    && self.spread.reach[*at].crossed
            })
            .count();
        let only_protected = self
            .each()
            .filter(|(at, piece, verdict)| {
                piece.is_counted()
                    && *verdict == Verdict::Forbidden
                    && self.spread.reach[*at].crossed
                    && self.spread.reach[*at].kinds == 0
            })
            .count();
        writeln!(
            out,
            "  {:<32} outside {to_protected:>6}, of it without a door {only_protected}",
            "protected code, no entry point"
        )?;

        writeln!(
            out,
            "\nRefused as written (`unsafe` and what changes what runs or is linked), in written code without tests"
        )?;
        writeln!(
            out,
            "  {:<22}{:>10}{:>10}{:>10}   what it is",
            "", "in itself", "by a way", "inside"
        )?;
        for (kind, [own, by_way, inside]) in self.refusals() {
            writeln!(
                out,
                "  {:<22}{own:>10}{by_way:>10}{inside:>10}   {text}",
                kind.key(),
                text = kind.text()
            )?;
        }

        writeln!(
            out,
            "\nReasons for `can't tell`, in written code without tests"
        )?;
        writeln!(
            out,
            "  {:<18}{:>10}{:>10}{:>10}",
            "", "somewhere", "only this", "in itself"
        )?;
        let ranked = self.ranked();
        for one in ranked.iter().filter(|one| one.somewhere + one.own > 0) {
            let (key, text) = (one.reason.key(), one.reason.text());
            writeln!(
                out,
                "  {key:<18}{:>10}{:>10}{:>10}   {text}",
                one.somewhere, one.only, one.own
            )?;
        }
        let missing = ranked
            .iter()
            .filter(|one| one.somewhere + one.own == 0)
            .map(|one| one.reason.key());
        writeln!(out, "  never: {}", missing.format(", "))?;

        writeln!(
            out,
            "\nIf solved in this order, so many functions are settled (clear or forbidden)"
        )?;
        for (reason, settled) in self.reason_order() {
            writeln!(out, "  {:<18}{settled:>10}", reason.key())?;
        }
        writeln!(
            out,
            "\nThe same by the work that solves them: alone, and in this order"
        )?;
        for (group, settled) in self.group_order() {
            let reasons = Reason::in_bits(group.bits()).map(Reason::key);
            let (name, alone) = (format!("{group:?}"), self.settled(group.bits()));
            writeln!(
                out,
                "  {name:<10}{alone:>10}{settled:>10}   {}",
                reasons.format(", ")
            )?;
        }

        writeln!(
            out,
            "\nThe places that block the most functions, and the names that are meant most often"
        )?;
        for one in ranked.iter().filter(|one| one.somewhere > 0) {
            writeln!(out, "  {}", one.reason.key())?;
            for (above, place) in &one.places {
                writeln!(out, "    {above:>6}  {place}")?;
            }
            let names = one
                .names
                .iter()
                .take(NAMES)
                .map(|(count, name)| format!("{name} {count}"));
            writeln!(out, "    names: {}", names.format(", "))?;
        }

        writeln!(
            out,
            "\nFunctions that each macro blocks, somewhere on their way (one can be blocked by several)"
        )?;
        let blocked = self.blocked_by_macros();
        for (count, name) in blocked.iter().take(MACROS) {
            writeln!(out, "  {count:>6}  {name}")?;
        }
        writeln!(
            out,
            "  and {} other names",
            blocked.len().saturating_sub(MACROS)
        )?;

        let entries: Vec<_> = self
            .each()
            .filter(|(number, ..)| self.guard.is_entry[*number])
            .collect();
        if !entries.is_empty() {
            writeln!(out, "\nEntry points")?;
            for (number, piece, verdict) in entries {
                let reach = self.spread.reach[number];
                let more = (reach.reasons != 0).then(|| "there may be more".to_string());
                let kinds = Some(self.kinds(reach.kinds)).filter(|kinds| !kinds.is_empty());
                let reached = kinds.into_iter().chain(more).join(", ");
                writeln!(out, "  {:<11} {} ({reached})", verdict.label(), piece.path)?;
            }
        }

        let sly = self.called_inside();
        if !sly.is_empty() {
            writeln!(
                out,
                "\nProtected functions that reach something forbidden, are no entry point, and are named from outside"
            )?;
            for (callers, path) in sly {
                writeln!(out, "  {callers:>6}  {path}")?;
            }
        }

        writeln!(
            out,
            "\nSome ways to a forbidden function or to protected code that is no entry point, the shortest first"
        )?;
        let mut ways: Vec<_> = self
            .each()
            .filter(|(_, piece, verdict)| piece.is_counted() && *verdict == Verdict::Forbidden)
            .map(|(number, ..)| {
                self.spread
                    .way(self.facts, self.guard, PieceId(number as u32))
            })
            .collect();
        ways.sort_by_key(Vec::len);
        for way in ways.iter().step_by((ways.len() / NAMES).max(1)) {
            writeln!(out, "  {}", way.join("\n    > "))?;
        }
        Ok(())
    }

    pub fn json(&self) -> Value {
        let table = |counts: Counts| -> Value {
            let rows = counts.into_iter().map(|(name, [clear, forbidden, open, allowed])| {
                (name, json!({ "clear": clear, "forbidden": forbidden, "cannot_tell": open, "allowed": allowed }))
            });
            Value::Object(rows.collect())
        };
        let part = |piece: &Piece| if piece.is_test { "tests" } else { "rest" };
        let reasons = self.ranked().into_iter().map(|one| {
            let places: Vec<_> = one.places.iter().map(|(count, place)| json!({ "blocks": count, "place": place })).collect();
            let names: Vec<_> = one.names.iter().map(|(count, name)| json!({ "count": count, "name": name })).collect();
            let value = json!({
                "somewhere": one.somewhere, "only": one.only, "own": one.own, "places": places, "names": names,
            });
            (one.reason.key().to_string(), value)
        });
        let groups = self.group_order();
        let groups: Vec<_> = groups
            .iter()
            .map(|(group, settled)| {
                json!({ "group": format!("{group:?}"), "alone": self.settled(group.bits()), "settled": settled })
            })
            .collect();
        let order = self.reason_order();
        let order: Vec<_> = order
            .iter()
            .map(|(reason, settled)| json!({ "reason": reason.key(), "settled": settled }))
            .collect();
        let blocked: Vec<_> = self
            .blocked_by_macros()
            .into_iter()
            .map(|(count, name)| json!({ "blocks": count, "name": name }))
            .collect();
        json!({
            "all": table(self.counts(|piece| Some(part(piece).to_string()))),
            "kinds": table(self.counts(|piece| (!piece.is_test).then(|| piece.kind.label().to_string()))),
            "packages": table(self.counts(|piece| piece.is_counted().then(|| piece.package.clone()))),
            "tests": table(self.counts(|piece| piece.is_test.then(|| piece.package.clone()))),
            "switched_off": self.facts.switched_off,
            "clear_functions": self.clear_panics().0.0,
            "clear_that_panic": self.clear_panics().0.1,
            "reasons": Value::Object(reasons.collect()),
            "refused": Value::Object(
                self.refusals()
                    .into_iter()
                    .map(|(kind, [own, by_way, inside])| {
                        (kind.key().to_string(), json!({ "own": own, "by_way": by_way, "inside": inside }))
                    })
                    .collect(),
            ),
            "macros": blocked,
            "order": order,
            "groups": groups,
        })
    }

    /// One line for each piece: its answer, what it reaches, why it is open, and the way.
    pub fn pieces(&self) -> String {
        let mut lines: Vec<_> = self
            .each()
            .map(|(number, piece, verdict)| {
                let reach = self.spread.reach[number];
                let reasons = Reason::in_bits(reach.reasons).map(Reason::key).join(",");
                let panics = if reach.can_panic { "panics" } else { "" };
                let way = self
                    .spread
                    .way(self.facts, self.guard, PieceId(number as u32))
                    .join(" > ");
                let test = if piece.is_test { "test" } else { "" };
                format!(
                    "{}\t{}\t{}:{}\t{test}\t{}\t{reasons}\t{way}\t{panics}",
                    verdict.label(),
                    piece.path,
                    piece.file,
                    piece.line,
                    self.kinds(reach.kinds),
                )
            })
            .collect();
        lines.sort_unstable();
        lines.join("\n") + "\n"
    }
}

/// How the answers differ between two lists of protected code, in written code without tests.
pub fn difference(before: &Run, after: &Run) -> Vec<(Verdict, Verdict, usize)> {
    let mut changes = BTreeMap::new();
    for ((_, piece, old), (_, _, new)) in before.each().zip(after.each()) {
        if piece.is_counted() {
            *changes.entry((old, new)).or_default() += 1;
        }
    }
    changes
        .into_iter()
        .map(|((old, new), count)| (old, new, count))
        .collect()
}
