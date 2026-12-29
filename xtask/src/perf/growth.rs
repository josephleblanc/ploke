//! How the counts of an action grow with the crate, with the edit, and with what is stored besides.

use std::collections::HashMap;

use itertools::Itertools;

use super::PerfError;
use super::build::Workshop;
use super::counts::{Span, spans};
use super::input::{Input, Shape};
use super::measure::{ACTS, Act, Driver};

const BASE: Shape = Shape {
    files: 10,
    edited: 1,
    crates: 1,
    earlier: 0,
    search: true,
};

/// Each size is measured in this many processes.
const RUNS: usize = 2;

/// A count that grows by less stays the same, and one that outgrows the input by less keeps up
/// with it. n log n stays below this for 100 to 200.
const SLACK: f64 = 1.15;

/// What B takes more than A is shown from this part of what A takes. Less can be the size that a
/// table happened to grow to.
const LEAST: f64 = 0.01;

/// One thing that grows while the others stay the same.
struct Axis {
    name: &'static str,
    /// From small to large. The growth is that of the last step, where fixed costs weigh least.
    sizes: &'static [usize],
    shape: fn(usize) -> Shape,
    /// How much larger the input of these actions gets, given two sizes.
    ratio: fn(usize, usize) -> f64,
    /// The actions whose cost should not simply follow the size, or should do so at most.
    acts: &'static [Act],
}

const AXES: [Axis; 5] = [
    // Making the search index took time with the square of the crate in 2026, so that a crate
    // of 50 files took two minutes. Without it, the crates can be large enough for the rest.
    Axis {
        name: "files in the crate, without a search index",
        sizes: &[50, 100, 200],
        shape: |files| Shape {
            files,
            search: false,
            ..BASE
        },
        ratio: |from, to| to as f64 / from as f64,
        acts: &[Act::Index, Act::Rescan],
    },
    Axis {
        name: "files in the crate",
        sizes: &[5, 10, 20],
        shape: |files| Shape { files, ..BASE },
        ratio: |from, to| to as f64 / from as f64,
        acts: &ACTS,
    },
    Axis {
        name: "functions edited, one in a file",
        sizes: &[1, 10],
        shape: |edited| Shape { edited, ..BASE },
        ratio: |from, to| to as f64 / from as f64,
        acts: &[Act::Rescan, Act::Current],
    },
    Axis {
        name: "crates in the workspace",
        sizes: &[1, 2, 4],
        shape: |crates| Shape { crates, ..BASE },
        ratio: |from, to| to as f64 / from as f64,
        acts: &[
            Act::Rescan,
            Act::Current,
            Act::Lookup,
            Act::Edges,
            Act::Search,
        ],
    },
    Axis {
        name: "edits made before this one",
        sizes: &[0, 20],
        shape: |earlier| Shape { earlier, ..BASE },
        // The crate stays as large as it is.
        ratio: |_, _| 1.0,
        acts: &[
            Act::Rescan,
            Act::Current,
            Act::Lookup,
            Act::Edges,
            Act::Search,
        ],
    },
];

/// The counts whose growth is shown. The others follow from these, or are few.
const SHOWN: [&str; 8] = [
    "steps",
    "scripts run",
    "rows visited",
    "rows written",
    "files opened, each time counted",
    "bytes read",
    "bytes allocated",
    "heap in use after it, bytes",
];
const HEADS: [&str; 8] = [
    "steps", "scripts", "visited", "written", "opened", "read", "alloc.", "in use",
];

/// The spans of every size of every axis, by shape.
pub struct Grown(HashMap<Shape, HashMap<Act, Vec<(String, Span)>>>);

/// How often larger a count got when its input did.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Factor {
    /// Between the middles.
    middle: f64,
    /// The least that the ranges allow.
    least: f64,
}

pub fn measure(driver: &Driver, workshop: &Workshop) -> Result<Grown, PerfError> {
    let shapes = AXES
        .iter()
        .flat_map(|axis| axis.sizes.iter().map(|size| (axis.shape)(*size)));
    let shapes = shapes.unique().collect_vec();
    let inputs = shapes
        .iter()
        .flat_map(|shape| [Input::Generated(*shape); RUNS]);
    let runs = driver.count(&inputs.collect_vec(), workshop)?;
    let grown = shapes
        .into_iter()
        .zip(runs.chunks(RUNS))
        .map(|(shape, runs)| {
            let acts = ACTS.map(|act| (act, spans(runs, act)));
            (shape, HashMap::from(acts))
        });
    Ok(Grown(grown.collect()))
}

impl Axis {
    /// Every count of an action, with its values and the growth in the last step.
    fn counts(&self, grown: &Grown, act: Act) -> Vec<(String, Vec<Span>, Factor)> {
        let sizes = self.sizes.iter().map(|size| (self.shape)(*size));
        let sizes = sizes.map(|shape| &grown.0[&shape][&act]).collect_vec();
        let names = sizes[0].iter().map(|(name, _)| name);
        let counts = names.enumerate().map(|(at, name)| {
            let values = sizes.iter().map(|counts| counts[at].1).collect_vec();
            let last = Factor::of(values[values.len() - 2], values[values.len() - 1]);
            (name.clone(), values, last)
        });
        counts.collect()
    }

    fn last_ratio(&self) -> f64 {
        let last = self.sizes.len() - 1;
        (self.ratio)(self.sizes[last - 1], self.sizes[last])
    }
}

impl Factor {
    fn of(before: Span, after: Span) -> Self {
        // Something that comes from nothing has no factor. One more keeps it finite.
        let part = |after: u64, before: u64| after.max(1) as f64 / before.max(1) as f64;
        Self {
            middle: part(after.low + after.high, before.low + before.high),
            least: part(after.low, before.high),
        }
    }

    /// That of what B takes more than A, if it does so in both sizes and in every run. What both
    /// take can hide it: a loop over all pairs of functions made merging a large crate dearer by
    /// a few percent only.
    fn of_extra(a: [Span; 2], b: [Span; 2]) -> Option<Self> {
        let extra = |at: usize| {
            let least = b[at]
                .low
                .checked_sub(a[at].high)
                .filter(|least| *least > 0)?;
            Some(Span::of([least, b[at].high - a[at].low]))
        };
        Some(Self::of(extra(0)?, extra(1)?))
    }

    fn outgrows(self, ratio: f64) -> bool {
        self.least > ratio * SLACK
    }
}

/// What B takes more than A, where that grows faster than the input, in lines.
pub fn extras(a: &Grown, b: &Grown) -> Vec<String> {
    let mut lines = Vec::new();
    for axis in &AXES {
        let ratio = axis.last_ratio();
        for act in axis.acts {
            let before = axis.counts(a, *act);
            for (count, after, _) in axis.counts(b, *act) {
                let shown = SHOWN.contains(&&*count) || count.starts_with("steps, ");
                let same = before.iter().find(|(name, ..)| *name == count);
                let Some((_, before, _)) = same.filter(|_| shown) else {
                    continue;
                };
                let last = |values: &[Span]| [values[values.len() - 2], values[values.len() - 1]];
                let (before_last, after_last) = (last(before), last(&after));
                let extra = Factor::of_extra(before_last, after_last);
                let Some(factor) = extra.filter(|factor| factor.outgrows(ratio)) else {
                    continue;
                };
                if (after_last[1].low as f64) < before_last[1].high as f64 * (1.0 + LEAST) {
                    continue;
                }
                lines.push(format!(
                    "{act}, {count}: x{:.2} for x{ratio}\n    A {}\n    B {}\n    for {} {}",
                    factor.middle,
                    before.iter().join(", "),
                    after.iter().join(", "),
                    axis.sizes.iter().join(", "),
                    axis.name
                ));
            }
        }
    }
    lines
}

/// What grows faster than the input, in lines. Those of B come first.
pub fn warnings(a: &Grown, b: &Grown) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, grown, other) in [("B", b, a), ("A", a, b)] {
        for axis in &AXES {
            let ratio = axis.last_ratio();
            for act in axis.acts {
                // The kinds of counts depend on the commit, as the parts do.
                let others = axis.counts(other, *act);
                for (count, values, factor) in axis.counts(grown, *act) {
                    let shown = SHOWN.contains(&&*count) || count.starts_with("steps, ");
                    if !shown || !factor.outgrows(ratio) {
                        continue;
                    }
                    let same = others.iter().find(|(name, ..)| *name == count);
                    let also = same.is_some_and(|(.., factor)| factor.outgrows(ratio));
                    if also && name == "A" {
                        continue;
                    }
                    let who = if also { "A and B" } else { name };
                    let sizes = axis.sizes.iter().join(", ");
                    let values = values.iter().join(", ");
                    lines.push(format!(
                        "{who}: {act}, {count}: x{:.2} for x{ratio}\n    {values}\n    for {sizes} {}",
                        factor.middle, axis.name
                    ));
                }
            }
        }
    }
    lines
}

/// The factors of the last step of each axis.
pub fn show(a: &Grown, b: &Grown) {
    println!("\nGrowth of each count in the last step. \"!\" marks what outgrows the input.");
    for axis in &AXES {
        let ratio = axis.last_ratio();
        let last = &axis.sizes[axis.sizes.len() - 2..];
        println!(
            "\n{}, {} -> {}: x{ratio}",
            axis.name.to_uppercase(),
            last[0],
            last[1]
        );
        let heads = HEADS.iter().map(|head| format!("{head:>9}")).join("");
        println!("{:<33}{heads}", "");
        for act in axis.acts {
            for (name, grown) in [("A", a), ("B", b)] {
                let counts = axis.counts(grown, *act);
                let cells = SHOWN.iter().map(|shown| {
                    let found = counts.iter().find(|(name, ..)| name == shown);
                    let Some((.., factor)) = found else {
                        return format!("{:>9}", "-");
                    };
                    let mark = if factor.outgrows(ratio) { "!" } else { "" };
                    format!("{:>9}", format!("{mark}{:.2}", factor.middle))
                });
                let act = if name == "A" {
                    act.to_string()
                } else {
                    String::new()
                };
                println!("{act:<30} {name} {}", cells.collect::<String>());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factor(before: u64, after: u64) -> Factor {
        Factor::of(Span::of([before]), Span::of([after]))
    }

    #[test]
    fn only_what_is_worse_than_n_log_n_outgrows_a_doubling() {
        let cost = |size: f64, cost: fn(f64) -> f64| (1000.0 * cost(size)) as u64;
        let doubled = |f: fn(f64) -> f64| factor(cost(200.0, f), cost(400.0, f));
        assert!(!doubled(|_| 1.0).outgrows(2.0));
        assert!(!doubled(|n| n).outgrows(2.0));
        assert!(!doubled(|n| n * n.log2()).outgrows(2.0));
        assert!(doubled(|n| n * n).outgrows(2.0));
        // Hidden behind fixed costs in a small input.
        assert!(!factor(1010, 1040).outgrows(2.0));
        assert!(factor(50_000, 170_000).outgrows(2.0));
    }

    #[test]
    fn a_small_extra_that_outgrows_the_input_is_seen_behind_a_large_cost() {
        let spans = |values: [u64; 2]| values.map(|value| Span::of([value, value + 10]));
        let a = spans([1_000_000, 2_000_000]);
        let square = spans([1_010_000, 2_040_000]);
        assert!(!Factor::of(square[0], square[1]).outgrows(2.0));
        assert!(Factor::of_extra(a, square).unwrap().outgrows(2.0));
        let linear = spans([1_010_000, 2_020_000]);
        assert!(!Factor::of_extra(a, linear).unwrap().outgrows(2.0));
        assert_eq!(Factor::of_extra(a, a), None);
        assert_eq!(Factor::of_extra(square, a), None);
    }

    #[test]
    fn a_count_that_varies_must_outgrow_the_input_in_every_run() {
        let factor = Factor::of(Span::of([90, 110]), Span::of([230, 250]));
        assert!(!factor.outgrows(2.0));
        assert!(factor.middle > 2.2);
    }
}
