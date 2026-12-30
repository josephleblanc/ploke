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
    pub calls: usize,
    /// Functions in the MIR that ploke does not have, such as those of derives and of other macros.
    pub unknown: usize,
}

fn last(path: &str) -> &str {
    path.rsplit("::")
        .find(|name| !name.starts_with("{closure"))
        .unwrap_or(path)
        .trim_start_matches("r#")
}

pub fn compare(ours: &[Function], rustc: &[Body]) -> Difference {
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
            body.file == own.file && own.lines.contains(&body.line)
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
        let names: HashSet<&str> = own.uses.iter().flat_map(names_of).collect();
        for call in calls.iter().filter(|call| !call.starts_with("drop of ")) {
            found.calls += 1;
            if !names.contains(last(call)) {
                let all = found.missing.entry(call.to_string()).or_default();
                all.push(place.clone());
            }
        }
    }
    found
}

fn name_of(one: &Named) -> &str {
    last(one.outside.first().unwrap_or(&one.written))
}

fn names_of(one: &Named) -> impl Iterator<Item = &str> {
    let outside = one.outside.iter().map(|path| last(path));
    outside.chain([last(&one.written)])
}
