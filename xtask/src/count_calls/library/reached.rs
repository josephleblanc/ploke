//! What each function of the standard library reaches through all that it calls.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use syn_parser::resolve::impls::{StdItem, StdRecord, StdRun};
use syn_parser::resolve::type_resolution_v2::bodies::{CodeReport, StdRuns};

/// A program has these once: what a panic runs, and the allocator. They are looked at on their own, so the walk ends here.
const EDGES: [&str; 6] = [
    "core::panicking::",
    "std::panicking::",
    "std::rt::",
    "alloc::alloc::",
    "std::alloc::",
    "core::alloc::",
];

#[derive(Default)]
pub struct Reached {
    pub steps: HashMap<StdItem, StdRuns>,
}

/// What stands at the ends of all ways from a function.
#[derive(Default)]
struct Ends {
    functions: usize,
    edges: BTreeSet<String>,
    /// Functions without code: of C, and those of the compiler.
    ground: BTreeSet<String>,
    behind: BTreeSet<String>,
    gaps: BTreeSet<String>,
}

impl Reached {
    pub fn add(&mut self, code: &CodeReport<'_>, record: &StdRecord) {
        for body in &code.bodies {
            if let (Some(item), Some(steps)) = (record.item_of(body.owner), &body.std_runs) {
                self.steps.insert(item, (**steps).clone());
            }
        }
    }

    fn ends(&self, record: &StdRecord, names: &HashMap<StdItem, String>, of: StdItem) -> Ends {
        let mut ends = Ends::default();
        let mut seen = HashSet::from([of]);
        let mut next = vec![of];
        while let Some(item) = next.pop() {
            let name = &names[&item];
            if item != of && EDGES.iter().any(|edge| name.starts_with(edge)) {
                ends.edges.insert(name.clone());
                continue;
            }
            ends.functions += 1;
            let Some(steps) = self.steps.get(&item) else {
                match record.has_code(item) {
                    true => ends.gaps.insert(format!("{name}: not read")),
                    false => ends.ground.insert(name.clone()),
                };
                continue;
            };
            for gap in &steps.gaps {
                ends.gaps.insert(format!("{name}: {gap}"));
            }
            for run in &steps.runs {
                if let StdRun::Behind(..) = run {
                    ends.behind.insert(record.text_of(run));
                }
                let functions = record.functions_of(run);
                next.extend(functions.into_iter().filter(|item| seen.insert(*item)));
            }
        }
        ends
    }

    pub fn print(&self, record: &StdRecord) {
        let runs = self.steps.values().flat_map(|steps| &steps.runs);
        let items = runs.flat_map(|run| record.functions_of(run));
        let items: HashSet<_> = items.chain(self.steps.keys().copied()).collect();
        let names = items.into_iter();
        let names = names.map(|item| (item, record.text_of(&StdRun::One(item))));
        let names: HashMap<_, _> = names.collect();

        let mut own: Vec<_> = self.steps.keys().collect();
        own.sort_unstable();
        let mut sizes: BTreeMap<&str, usize> = BTreeMap::new();
        for item in own {
            let ends = self.ends(record, &names, *item);
            let kind = match (ends.gaps.is_empty(), ends.behind.is_empty()) {
                (false, _) => "open",
                (true, false) => "behind a type",
                (true, true) if ends.ground.is_empty() => "nothing",
                (true, true) => "ground",
            };
            *sizes.entry(kind).or_default() += 1;
            let text = |all: BTreeSet<String>| all.into_iter().collect::<Vec<_>>().join("; ");
            println!(
                "reach\t{}\t{kind}\t{}\t{}\t{}\t{}\t{}",
                names[item],
                ends.functions,
                text(ends.edges),
                text(ends.ground),
                text(ends.behind),
                text(ends.gaps),
            );
        }
        println!("functions by what they reach: {sizes:?}");
        for (item, steps) in &self.steps {
            let runs = steps.runs.iter().map(|run| record.text_of(run));
            let runs: BTreeSet<_> = runs.collect();
            let runs: Vec<_> = runs.into_iter().collect();
            let gaps = steps.gaps.join("; ");
            println!("steps\t{}\t{}\t{gaps}", names[item], runs.join("; "));
        }
    }
}
