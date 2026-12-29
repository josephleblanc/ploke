//! Counts of several runs of one driver, and whether two of them differ.

use std::path::Path;

use itertools::Itertools;

use super::measure::{Act, Counts, Measured, PARTS};

/// The lowest and the highest value of the runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub low: u64,
    pub high: u64,
}

const COUNTS: [(&str, fn(&Counts) -> u64); 13] = [
    ("steps", |c| c.steps),
    ("databases opened", |c| c.databases),
    ("scripts run", |c| c.scripts),
    ("bulk imports", |c| c.imports),
    ("rows visited", |c| c.visited),
    ("rows written", |c| c.written),
    ("files opened", |c| c.opens.len() as u64),
    ("files opened, each time counted", |c| {
        c.opens.values().sum()
    }),
    ("bytes read", |c| c.bytes_read),
    ("allocations", |c| c.allocations),
    ("bytes allocated", |c| c.allocated_bytes),
    (HEAP[0], |c| c.peak_bytes),
    (HEAP[1], |c| c.live_bytes),
];

/// The part of the steps by which they must differ to count as changed.
pub const LEAST_STEPS: f64 = 0.01;

/// Not shown for questions, which keep nothing: the heap in use is that of the action before.
pub const HEAP: [&str; 2] = ["most heap in use, bytes", "heap in use after it, bytes"];

/// All counts of an action by name, and then the steps of its parts. None if it was not run.
pub fn spans(runs: &[Measured<Counts>], act: Act) -> Vec<(String, Span)> {
    let costs = runs.iter().filter_map(|run| run.cost(act)).collect_vec();
    if costs.is_empty() {
        return Vec::new();
    }
    let counts = COUNTS.iter();
    let counts = counts.filter(|(name, _)| !(act.is_question() && HEAP.contains(name)));
    let counts = counts.map(|(name, count)| {
        let span = Span::of(costs.iter().map(count));
        (name.to_string(), span)
    });
    let parts = PARTS.iter().filter_map(|part| {
        let steps = runs.iter().map(|run| Some(run.part(act, *part)?.steps));
        // Which parts there are depends on the spans of ploke, so on the commit only.
        let steps: Option<Vec<u64>> = steps.collect();
        Some((format!("steps, {part}"), Span::of(steps?)))
    });
    counts.chain(parts).collect()
}

impl Span {
    pub fn of(values: impl IntoIterator<Item = u64>) -> Self {
        let ends = values.into_iter().minmax().into_option();
        let (low, high) = ends.expect("there is at least one run");
        Self { low, high }
    }

    fn middle(self) -> f64 {
        (self.low as f64 + self.high as f64) / 2.0
    }

    /// The difference between the middles, if there is one. A count that does not vary has changed
    /// if it differs at all. One that varies has only if the ranges lie further apart than the
    /// wider of them is wide, as they can differ by chance.
    pub fn change(self, after: Self) -> Option<f64> {
        let width = (self.high - self.low).max(after.high - after.low);
        let up = after.low.saturating_sub(self.high);
        let down = self.low.saturating_sub(after.high);
        (up.max(down) > width).then(|| after.middle() - self.middle())
    }

    /// Steps jump between a few values, and the runs of one commit can all miss one that the
    /// runs of the other had: those of storing are about 1 % apart. With this limit, 1 of 40
    /// comparisons of a commit with itself still showed a change, of 1.1 % in storing.
    pub fn describe_change(self, after: Self, name: &str) -> Option<String> {
        let change = self.change(after)?;
        if name.starts_with("steps") && change.abs() < self.middle() * LEAST_STEPS {
            return None;
        }
        let varies = self.low != self.high || after.low != after.high;
        let about = if varies { "varies, about " } else { "" };
        let percent = match self.middle() {
            0.0 => String::new(),
            before => format!(" ({:+.1} %)", change / before * 100.0),
        };
        Some(format!("{about}{change:+.0}{percent}"))
    }
}

impl std::fmt::Display for Span {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.low == self.high {
            f.pad(&self.low.to_string())
        } else {
            f.pad(&format!("{}-{}", self.low, self.high))
        }
    }
}

/// How many files an action opened how often, and which one most often.
pub fn repeats(runs: &[Measured<Counts>], act: Act) -> String {
    let costs = runs.iter().filter_map(|run| run.cost(act));
    let texts = costs.map(|Counts { opens, .. }| {
        let times = opens.values().counts().into_iter().sorted();
        let mut times = times.map(|(times, files)| format!("{files} opened {times}x"));
        let most = opens.iter().max_by_key(|(_, times)| **times);
        let most = most.map_or(Path::new("no file"), |(file, _)| file);
        format!("{} ({})", times.join(", "), most.display())
    });
    texts.unique().join(" or ")
}

#[cfg(test)]
mod tests {
    use super::Span;

    fn span(low: u64, high: u64) -> Span {
        Span { low, high }
    }

    #[test]
    fn steps_must_differ_by_more_than_they_jump() {
        let (before, after) = (span(612_748, 612_794), span(612_914, 612_914));
        assert_eq!(before.describe_change(after, "steps, merge"), None);
        assert!(before.describe_change(after, "rows visited").is_some());
        let more = span(619_195, 619_435);
        assert!(before.describe_change(more, "steps, merge").is_some());
    }

    #[test]
    fn a_fixed_count_changes_by_one_and_a_varying_one_only_beyond_its_range() {
        assert_eq!(span(5, 5).change(span(5, 5)), None);
        assert_eq!(span(5, 5).change(span(6, 6)), Some(1.0));
        assert_eq!(span(100, 110).change(span(105, 115)), None);
        assert_eq!(span(100, 110).change(span(115, 120)), None);
        assert_eq!(span(100, 110).change(span(121, 125)), Some(18.0));
        assert_eq!(span(121, 125).change(span(100, 110)), Some(-18.0));
    }
}
