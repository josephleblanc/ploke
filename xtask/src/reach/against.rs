//! `--against`: how the answer for each piece of code differs from that of an earlier run.
//!
//! The sums hide a wrong answer: 88 tests were once called forbidden without a test that failed or a sum that looked odd.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use itertools::Itertools;

use crate::XtaskError;
use crate::scripts::Scripts;

/// A line that `--pieces` wrote.
struct Line<'t> {
    verdict: &'t str,
    place: &'t str,
    is_test: bool,
    reasons: &'t str,
    way: &'t str,
}

/// The path and file, and which one it is of those that have both, such as the closures of one function.
type Key<'t> = (&'t str, &'t str, usize);

fn read(text: &str) -> Result<BTreeMap<Key<'_>, Line<'_>>, XtaskError> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let [verdict, path, place, test, _, reasons, way, _] =
            line.split('\t').collect::<Vec<_>>()[..]
        else {
            return Err(XtaskError::new(format!("no line of --pieces: {line}")));
        };
        let (file, at) = place.rsplit_once(':').unwrap_or((place, ""));
        let line = Line {
            verdict,
            place,
            is_test: !test.is_empty(),
            reasons,
            way,
        };
        lines.push(((path, file, at.parse::<usize>().unwrap_or(0)), line));
    }
    // By the line in the file, so that a changed answer does not change the order.
    lines.sort_by_key(|(key, _)| *key);
    let mut found = BTreeMap::new();
    for ((path, file, _), line) in lines {
        let number = found.range((path, file, 0)..=(path, file, usize::MAX));
        let number = number.count();
        found.insert((path, file, number), line);
    }
    Ok(found)
}

/// Counts of all changes, then each piece whose answer changed. An error if the two runs did not know the same of the build scripts:
/// then a change can come from that, and not from the code.
pub fn changes(earlier: &str, now: &str) -> Result<String, XtaskError> {
    let (knew, earlier) = Scripts::split(earlier);
    let (knows, now) = Scripts::split(now);
    let knows = knows.unwrap_or_default();
    if let Some(difference) = knew.as_ref().and_then(|knew| knows.difference(knew)) {
        return Err(XtaskError::new(format!(
            "no comparison: the results of other build scripts were there in the two runs, so the answers differ by that too. \
             Run `cargo check --workspace --tests` before each.\n{difference}"
        )));
    }
    let (earlier, now) = (read(earlier)?, read(now)?);
    let mut counts: BTreeMap<(bool, String), usize> = BTreeMap::new();
    let mut moved = Vec::new();
    for (key, line) in &now {
        let change = match earlier.get(key) {
            None => format!("only now: {}", line.verdict),
            Some(old) if old.verdict == line.verdict => "the same answer".to_string(),
            Some(old) => {
                let change = format!("{} -> {}", old.verdict, line.verdict);
                moved.push((change.clone(), key.0, old, line));
                change
            }
        };
        *counts.entry((line.is_test, change)).or_default() += 1;
    }
    for (key, line) in &earlier {
        if !now.contains_key(key) {
            let change = format!("only earlier: {}", line.verdict);
            *counts.entry((line.is_test, change)).or_default() += 1;
        }
    }

    let mut text = String::new();
    if knew.is_none() {
        text += "The earlier file does not say which build scripts had left a result. If that was not the same, some of these changes\n\
                 come from it.\n\n";
    }
    for (title, is_test) in [("without tests", false), ("tests", true)] {
        let _ = writeln!(text, "{title}");
        for ((_, change), count) in counts.iter().filter(|((test, _), _)| *test == is_test) {
            let _ = writeln!(text, "  {count:>7}  {change}");
        }
    }
    moved.sort_by_key(|(change, path, ..)| (change.clone(), *path));
    for (change, all) in &moved.iter().chunk_by(|(change, ..)| change) {
        let _ = writeln!(text, "\n{change}");
        for (_, path, old, line) in all {
            let _ = writeln!(text, "  {path}  {}", line.place);
            // Why it is what it is: a way to a forbidden function, or what is not known.
            for (when, one) in [("earlier", old), ("now", line)] {
                let why = if one.way.is_empty() {
                    one.reasons
                } else {
                    one.way
                };
                if !why.is_empty() {
                    let _ = writeln!(text, "      {when}: {why}");
                }
            }
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_counted_and_named() {
        let earlier = "\
clear\tp::a\tp/a.rs:1\t\t\t\t\t
can't tell\tp::b\tp/a.rs:5\t\t\tdrop\t\t
can't tell\tp::b\tp/a.rs:7\t\t\tdrop\t\t
clear\tp::gone\tp/a.rs:9\t\t\t\t\t
";
        // `a` is two lines further down, and only the second `b` is another one.
        let now = "\
can't tell\tp::b\tp/a.rs:7\t\t\tdrop\t\t
clear\tp::a\tp/a.rs:3\t\t\t\t\t
clear\tp::new\tp/a.rs:9\ttest\t\t\t\t
forbidden\tp::b\tp/a.rs:9\t\tnetwork\tdrop\tp::b > net::go\t
";
        let expected = "\
without tests
        1  can't tell -> forbidden
        1  only earlier: clear
        2  the same answer
tests
        1  only now: clear

can't tell -> forbidden
  p::b  p/a.rs:9
      earlier: drop
      now: p::b > net::go
";
        let none = Scripts::default().line();
        let [known, now_known] = [earlier, now].map(|text| format!("{none}{text}"));
        assert_eq!(changes(&known, &now_known).expect("a comparison"), expected);
        // An older program wrote no first line.
        let text = changes(earlier, &now_known).expect("a comparison");
        assert!(text.starts_with("The earlier file does not say"), "{text}");
        assert!(text.ends_with(expected), "{text}");
        // One of the two knew less.
        let less = none.replace('\n', "\tlibc 0.2.180: NotSaved\n");
        for (earlier, now, says) in [
            (
                format!("{less}{earlier}"),
                &now_known,
                "NotSaved earlier, known now",
            ),
            (
                known,
                &format!("{less}{now}"),
                "known earlier, NotSaved now",
            ),
        ] {
            let error = changes(&earlier, now)
                .expect_err("no comparison")
                .to_string();
            assert!(
                error.contains("libc 0.2.180") && error.contains(says),
                "{error}"
            );
        }
        assert!(changes("clear\tp::a", now).is_err());
    }
}
