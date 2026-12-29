//! Whether two commits answer the same questions alike, and store as many rows.

use std::collections::BTreeMap;

use itertools::Itertools;
use serde_json::Value;

use super::measure::{Act, Counts, Measured};

/// Longer texts are cut in the report.
const SHOWN: usize = 60;
/// So many differences are shown for each question.
const EXAMPLES: usize = 5;

type Runs = [Measured<Counts>];

/// One line for each way in which A and B answer or store differently, and what varies from run to
/// run. Empty if there is nothing to say.
pub fn differences(a: &Runs, b: &Runs) -> Vec<String> {
    let mut lines = Vec::new();
    for act in [Act::Lookup, Act::Edges, Act::Search] {
        let answers = |runs: &Runs| {
            let answers = runs.iter().filter_map(|run| run.answer(act));
            answers.unique().map(str::to_string).collect_vec()
        };
        lines.extend(compare(act, &answers(a), &answers(b)));
    }
    let tables: [(&str, fn(&Measured<Counts>) -> &BTreeMap<String, u64>); 2] = [
        ("indexing", |m| &m.index.tables),
        ("the edit", |m| match &m.answers {
            Some(rest) => &rest.refresh.tables,
            None => &m.rescan.tables,
        }),
    ];
    for (what, tables) in tables {
        let rows = |runs: &Runs, name: &str| {
            let counts = runs.iter().map(|run| tables(run).get(name).copied());
            let mut counts = counts.unique().map(|rows| match rows {
                Some(rows) => rows.to_string(),
                None => "no table".to_string(),
            });
            counts.join(" or ")
        };
        let names = a.iter().chain(b).flat_map(|run| tables(run).keys());
        for name in names.unique().sorted() {
            let (a, b) = (rows(a, name), rows(b, name));
            if a != b {
                lines.push(format!("Rows of {name} after {what}: {a} -> {b}"));
            }
        }
    }
    lines
}

/// Compares the different answers that the runs of A gave with those of B.
fn compare(act: Act, a: &[String], b: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, answers) in [("A", a), ("B", b)] {
        if let [first, .., last] = answers {
            let count = answers.len();
            lines.push(format!(
                "{act}: {name} itself gave {count} different answers"
            ));
            lines.extend(places(first, last));
        }
    }
    if common(a, b) {
        return lines;
    }
    let sorted = |answers: &[String]| answers.iter().map(|a| unordered(&parse(a))).collect_vec();
    if common(&sorted(a), &sorted(b)) {
        lines.push(format!("{act}: A and B answer the same in another order"));
        return lines;
    }
    lines.push(format!("{act}: A AND B ANSWER DIFFERENTLY"));
    lines.extend(places(&a[0], &b[0]));
    lines
}

fn common<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a.iter().any(|answer| b.contains(answer))
}

fn parse(answer: &str) -> Value {
    serde_json::from_str(answer).unwrap_or(Value::from(answer))
}

/// The same without the order of lists, which is by chance in some answers.
fn unordered(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields = fields.iter();
            Value::Object(fields.map(|(n, v)| (n.clone(), unordered(v))).collect())
        }
        Value::Array(entries) => {
            let mut entries = entries.iter().map(unordered).collect_vec();
            entries.sort_by_cached_key(Value::to_string);
            Value::Array(entries)
        }
        other => other.clone(),
    }
}

/// How two answers differ, in lines.
fn places(a: &str, b: &str) -> Vec<String> {
    let (a, b) = (parse(a), parse(b));
    let (sorted_a, sorted_b) = (unordered(&a), unordered(&b));
    if sorted_a == sorted_b {
        return vec!["  only in the order of lists".to_string()];
    }
    let mut found = Vec::new();
    list(&sorted_a, &sorted_b, "", &mut found);
    let count = found.len();
    let mut lines = vec![format!(
        "  in {count} places once lists are sorted, such as"
    )];
    lines.extend(
        found
            .into_iter()
            .take(EXAMPLES)
            .map(|line| format!("    {line}")),
    );
    lines
}

/// Lists the places where two values differ.
fn list(a: &Value, b: &Value, place: &str, found: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            for name in a.keys().chain(b.keys()).unique() {
                let of = |object: &serde_json::Map<_, _>| object.get(name).cloned();
                let (a, b) = (of(a).unwrap_or_default(), of(b).unwrap_or_default());
                list(&a, &b, &format!("{place}.{name}"), found);
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (at, (a, b)) in a.iter().zip(b).enumerate() {
                list(a, b, &format!("{place}[{at}]"), found);
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            let (a, b) = (a.len(), b.len());
            found.push(format!("{place}: {a} entries -> {b}"));
        }
        _ if a == b => {}
        _ => found.push(format!("{place}: {} -> {}", cut(a), cut(b))),
    }
}

fn cut(value: &Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(SHOWN) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    #[test]
    fn a_difference_is_shown_with_its_place() {
        let (a, b) = (
            answers(&[r#"{"x": [1, 2], "y": 3}"#]),
            answers(&[r#"{"x": [1, 4], "z": 3}"#]),
        );
        assert!(compare(Act::Lookup, &a, &a).is_empty());
        let lines = compare(Act::Lookup, &a, &b);
        assert_eq!(
            lines,
            [
                "Look up an item: A AND B ANSWER DIFFERENTLY",
                "  in 3 places once lists are sorted, such as",
                "    .x[1]: 2 -> 4",
                "    .y: 3 -> null",
                "    .z: null -> 3",
            ]
        );
    }

    fn differ(lines: &[String]) -> bool {
        lines.iter().any(|line| line.contains("DIFFERENTLY"))
    }

    #[test]
    fn answers_that_vary_differ_only_if_none_is_common() {
        let (a, b) = (answers(&["1", "2"]), answers(&["2"]));
        assert!(!differ(&compare(Act::Search, &a, &b)));
        assert!(differ(&compare(Act::Search, &a, &answers(&["3"]))));
        let (a, b) = (answers(&["[1, 2]"]), answers(&["[2, 1]"]));
        assert!(!differ(&compare(Act::Search, &a, &b)));
        assert_eq!(compare(Act::Search, &a, &b).len(), 1);
    }
}
