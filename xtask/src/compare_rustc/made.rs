//! What macros make in the code of functions, compared with the calls that rustc writes into the MIR of the function.
//!
//! The MIR has no names of source code, but it has every call. So each function that ploke finds in a macro call has to be
//! called there, and each call there has to have a name in the code of ploke. Only the last name of a path is compared, since
//! rustc prints where a function is and ploke the way that the path takes.

use std::collections::{BTreeMap, HashMap, HashSet};

use syn_parser::parser::bodies::UseKind;

use super::bodies::{Function, Named};
use crate::reach::mir::Body;

#[derive(Default)]
pub struct Difference {
    pub functions: usize,
    /// Known calls in macro calls that are in the MIR, too.
    pub same: usize,
    /// They are not, by name.
    pub extra: BTreeMap<String, Vec<String>>,
    /// Calls in the MIR that have no name in the code of ploke, by name.
    pub missing: BTreeMap<String, Vec<String>>,
    /// The same in functions of which ploke claims to know everything.
    pub unsaid: BTreeMap<String, Vec<String>>,
    /// How many of these functions there are.
    pub known: usize,
    pub calls: usize,
    /// Functions in the MIR that ploke does not have, such as those of derives and of other macros.
    pub unknown: usize,
    pub drops: Drops,
}

/// What the code of functions drops. Each place is a function with one type.
#[derive(Default)]
pub struct Drops {
    /// rustc drops a value that has a type with an own `Drop` in its name, and ploke says so.
    pub same: usize,
    /// ploke has a gap there.
    pub open: usize,
    /// ploke says nothing.
    pub missing: BTreeMap<String, Vec<String>>,
    /// ploke names it and rustc has it in no type there: it was moved away, or it is in a field.
    pub more: usize,
}

impl Drops {
    /// `own` are the types of the package with a `Drop`.
    fn add(&mut self, own: &HashSet<&str>, function: &Function, place: &str, calls: &[&str]) {
        let dropped = calls
            .iter()
            .filter_map(|call| call.strip_prefix("drop of "));
        let mut seen = HashSet::new();
        for ty in dropped {
            let names = ty.split(|sign: char| !(sign.is_alphanumeric() || "_:".contains(sign)));
            let names = names.filter(|name| !name.starts_with("std::") && !name.is_empty());
            let names = names.map(last).filter(|name| own.contains(name));
            for name in names
                .filter(|name| seen.insert(name.to_string()))
                .collect::<Vec<_>>()
            {
                match function.dropped.contains(name) {
                    true => self.same += 1,
                    false if function.has_open_drop => self.open += 1,
                    false => {
                        let all = self.missing.entry(name.to_string()).or_default();
                        all.push(place.to_string());
                    }
                }
            }
            // Only the value knows what runs there.
            if ty.contains("dyn ") && seen.insert("dyn".to_string()) {
                match function.has_open_drop {
                    true => self.open += 1,
                    false => {
                        let all = self.missing.entry(ty.to_string()).or_default();
                        all.push(place.to_string());
                    }
                }
            }
        }
        let more = function.dropped.iter().filter(|name| !seen.contains(*name));
        self.more += more.count();
    }
}

/// What rustc writes for a part of the language. Only the standard library can have such a function, and it runs no code of
/// others. The `From` of a `?` has a row of its own.
fn is_language(call: &str) -> bool {
    // `a?`, `1..=2`, `.await`, and a text as a pattern
    const ENDS: [&str; 5] = [
        "::Try>::branch",
        "::FromResidual>::from_residual",
        "::ops::RangeInclusive::new",
        "::pin::Pin::new_unchecked",
        "<str as std::cmp::PartialEq>::eq",
    ];
    ENDS.iter().any(|end| call.ends_with(end)) || call == "<str as core::cmp::PartialEq>::eq"
}

fn last(path: &str) -> &str {
    path.rsplit("::")
        .find(|name| !name.starts_with("{closure"))
        .unwrap_or(path)
        .trim_start_matches("r#")
}

/// `drops` are the types of the package with a `Drop`.
pub fn compare(ours: &[Function], drops: &HashSet<&str>, rustc: &[Body]) -> Difference {
    let mut found = Difference::default();
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (number, one) in ours.iter().enumerate() {
        by_name.entry(last(&one.name)).or_default().push(number);
    }
    let mut calls: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for body in rustc {
        let named = by_name.get(last(&body.name)).into_iter().flatten();
        let fitting = named.filter(|number| {
            let own = &ours[**number];
            let is_around = *own.lines.start() < body.header();
            body.file == own.file && own.lines.contains(&body.line) && !is_around
        });
        match fitting.max_by_key(|number| *ours[**number].lines.start()) {
            Some(number) => {
                let known = calls.entry(*number).or_default();
                known.extend(body.calls.iter().map(String::as_str));
            }
            None => found.unknown += 1,
        }
    }
    for (number, calls) in calls {
        let own = &ours[number];
        found.functions += 1;
        let place = format!("{} {}:{}", own.name, own.file, own.lines.start());
        found.drops.add(drops, own, &place, &calls);
        let called: HashSet<&str> = calls.iter().map(|call| last(call)).collect();
        for one in own.uses.iter().filter(|one| one.in_macro && one.is_known) {
            let name = name_of(one);
            // rustc makes the value itself for `Some(1)`
            if one.kind != UseKind::Call || name.starts_with(|first: char| first.is_uppercase()) {
                continue;
            }
            match called.contains(name) {
                true => found.same += 1,
                false => {
                    let all = found.extra.entry(one.written.clone()).or_default();
                    all.push(place.clone());
                }
            }
        }
        found.known += usize::from(!own.has_gap);
        let names: HashSet<&str> = own.uses.iter().flat_map(names_of).collect();
        for call in calls.iter().filter(|call| !call.starts_with("drop of ")) {
            found.calls += 1;
            if !names.contains(last(call)) && !is_language(call) {
                let all = match own.has_gap {
                    true => &mut found.missing,
                    false => &mut found.unsaid,
                };
                all.entry(call.to_string()).or_default().push(place.clone());
            }
        }
    }
    found
}

fn name_of(one: &Named) -> &str {
    last(one.outside.first().unwrap_or(&one.written))
}

fn names_of(one: &Named) -> impl Iterator<Item = &str> {
    let paths = one.outside.iter().chain(&one.items);
    paths.map(|path| last(path)).chain([last(&one.written)])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call without a row is only right beside a gap. What the language itself calls needs none.
    #[test]
    fn a_call_that_ploke_leaves_out_is_unsaid() {
        let function = |has_gap| Function {
            file: "src/lib.rs".to_string(),
            lines: 1..=3,
            name: "go".to_string(),
            uses: Vec::new(),
            dropped: HashSet::new(),
            has_open_drop: false,
            has_gap,
        };
        let body = |calls: &[&str]| Body {
            name: "go".to_string(),
            file: "src/lib.rs".to_string(),
            line: 1,
            calls: calls.iter().map(ToString::to_string).collect(),
            places: vec![None; calls.len()],
            can_panic: false,
        };
        let count = |calls: &[&str], has_gap| {
            let found = compare(&[function(has_gap)], &HashSet::new(), &[body(calls)]);
            (found.missing.len(), found.unsaid.len())
        };
        let deref = "<job::Lamp as std::ops::Deref>::deref";
        assert_eq!(count(&[deref], false), (0, 1));
        assert_eq!(count(&[deref], true), (1, 0));
        let of_language = "<std::option::Option as std::ops::Try>::branch";
        assert_eq!(count(&[of_language], false), (0, 0));
        // `fn go() { #[derive(Shape)] struct Lamp; }`, where the derive makes another `go`.
        let derived = Body {
            name: "go::<impl at src/lib.rs:2:10: 2:15>::go".to_string(),
            line: 2,
            ..body(&[deref])
        };
        let found = compare(&[function(false)], &HashSet::new(), &[derived]);
        assert_eq!((found.functions, found.unknown), (0, 1));
    }

    /// A type that ploke leaves out is missing, unless there is a gap. Of `std` none is asked for, whatever it is called.
    #[test]
    fn a_drop_that_ploke_leaves_out_is_missing() {
        let function = |dropped: &[&str], has_open_drop| Function {
            file: String::new(),
            lines: 1..=1,
            name: "go".to_string(),
            uses: Vec::new(),
            dropped: dropped.iter().map(|name| name.to_string()).collect(),
            has_open_drop,
            has_gap: has_open_drop,
        };
        let calls = [
            "drop of std::vec::Vec<job::Lamp>",
            "drop of std::cell::Cup",
            "drop of T",
            "std::mem::drop",
        ];
        let own = HashSet::from(["Lamp", "Cup", "Jar"]);
        let count = |function: Function, calls: &[&str]| {
            let mut found = Drops::default();
            found.add(&own, &function, "here", calls);
            let missing: Vec<_> = found.missing.into_keys().collect();
            (found.same, found.open, missing, found.more)
        };
        assert_eq!(
            count(function(&["Lamp", "Jar"], false), &calls),
            (1, 0, vec![], 1)
        );
        assert_eq!(
            count(function(&[], false), &calls),
            (0, 0, vec!["Lamp".to_string()], 0)
        );
        assert_eq!(count(function(&[], true), &calls), (0, 1, vec![], 0));
        let held = ["drop of std::boxed::Box<dyn Shape>"];
        assert_eq!(count(function(&[], true), &held), (0, 1, vec![], 0));
        let missing = vec!["std::boxed::Box<dyn Shape>".to_string()];
        assert_eq!(count(function(&[], false), &held), (0, 0, missing, 0));
    }
}
