//! What differs between two runs: states, time, memory, and rows by table.
//!
//! Rows are compared by the key of their table: one that is gone, one that is new, and one with other values, with the
//! columns that differ. So a change that was meant for one column of one table can be told from everything else.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use itertools::Itertools;
use serde::de::DeserializeOwned;

use super::{LIST, Package, SETTINGS, Settings, State, rows_file};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// Rows of a table that are listed. A change of all IDs would list millions.
const LISTED: usize = 2000;

/// Whether the folder has a run that can be compared with one that is `is_full` or not.
pub fn check(folder: &Path, is_full: bool) -> Result<(), XtaskError> {
    let settings = read::<Settings>(&folder.join(SETTINGS))?;
    if settings.iter().any(|run| run.is_full != is_full) {
        let error = "only one of the two runs is with `--full`, so all long values would differ";
        return Err(failed(folder.display(), error));
    }
    read::<Package>(&folder.join(LIST)).map(|_| ())
}

fn read<T: DeserializeOwned>(file: &Path) -> Result<Vec<T>, XtaskError> {
    let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
    let lines = text.lines().map(serde_json::from_str);
    lines.try_collect().map_err(|e| failed(file.display(), e))
}

/// Prints what differs, and lists the rows in the folder of the later run. An error if a package is not stored any more.
pub fn run(earlier: &Path, later: &Path) -> Result<(), XtaskError> {
    let settings = read::<Settings>(&later.join(SETTINGS))?;
    check(earlier, settings.iter().any(|run| run.is_full))?;
    let by_name = |folder: &Path| {
        let packages = read::<Package>(&folder.join(LIST))?.into_iter();
        Ok::<BTreeMap<_, _>, XtaskError>(packages.map(|one| (one.name.clone(), one)).collect())
    };
    let (before, after) = (by_name(earlier)?, by_name(later)?);
    println!("\nAgainst {}:", earlier.display());
    for (word, own, other) in [("gone", &before, &after), ("new", &after, &before)] {
        let only: Vec<_> = own
            .keys()
            .filter(|name| !other.contains_key(*name))
            .collect();
        if !only.is_empty() {
            println!("Packages that are {word}: {}", only.iter().format(", "));
        }
    }
    let both: Vec<_> = before
        .iter()
        .filter_map(|(name, before)| Some((before, after.get(name)?)))
        .collect();
    let lost = print_states(&both);
    // The limits do not change how long a package takes
    let speed = |folder: &Path| {
        let settings = read::<Settings>(&folder.join(SETTINGS))?.into_iter();
        let speed = settings.map(|run| (run.jobs, run.threads, run.is_debug));
        Ok::<_, XtaskError>(speed.collect::<Vec<_>>())
    };
    match speed(earlier)? == speed(later)? {
        true => print_costs(&both),
        false => println!(
            "Times are not compared: the runs differ in jobs, threads or the kind of build."
        ),
    }

    let mut tables = Tables::new();
    let mut same = 0;
    let stored = both
        .iter()
        .filter(|(a, b)| a.state.is_stored() && b.state.is_stored());
    for (package, _) in stored.clone() {
        let name = &package.name;
        let files = [earlier, later].map(|folder| rows_file(folder, name));
        let read = |file: &Path| std::fs::read(file).map_err(|e| failed(file.display(), e));
        match read(&files[0])? == read(&files[1])? {
            true => same += 1,
            false => {
                let [before, after] = files.map(|file| unpack(&file));
                compare_rows(name, &before?, &after?, &mut tables)?;
            }
        }
    }
    println!(
        "Rows are the same in {same} of {} packages.",
        stored.count()
    );
    print_tables(&tables, &later.join("differences"))?;
    match lost.is_empty() {
        true => Ok(()),
        false => Err(failed("not stored any more", lost.iter().format(", "))),
    }
}

/// Returns the packages that were stored and are not now.
fn print_states<'a>(both: &[(&'a Package, &Package)]) -> Vec<&'a str> {
    let is_same = |before: &State, after: &State| match (before, after) {
        (State::Stored { .. }, State::Stored { .. }) => true,
        _ => before == after,
    };
    let other = both.iter().filter(|(a, b)| !is_same(&a.state, &b.state));
    for (before, after) in other.clone() {
        let (name, before, after) = (&before.name, before.state.text(), after.state.text());
        println!("{name}\n    was {before}\n    now {after}");
    }
    let lost = other.filter(|(before, after)| before.state.is_stored() && !after.state.is_stored());
    lost.map(|(before, _)| before.name.as_str()).collect()
}

/// How much more the packages took in the later run, for the middle one of those that take long enough to tell. The
/// machine can be slower as a whole: by 40% in two runs of the same program.
fn usual_change(times: impl Iterator<Item = (u64, u64)>) -> f64 {
    let changes = times.filter(|(before, _)| *before >= 200);
    let changes = changes.map(|(before, after)| after as f64 / before as f64);
    let changes: Vec<_> = changes.sorted_by(f64::total_cmp).collect();
    changes.get(changes.len() / 2).copied().unwrap_or(1.0)
}

/// Half as much again as was to be expected, and enough to be no chance.
fn is_much_more(before: u64, after: u64, usual: f64, least: u64) -> bool {
    let expected = before as f64 * usual;
    after as f64 > expected * 1.5 && after as f64 - expected >= least as f64
}

fn print_costs(both: &[(&Package, &Package)]) {
    let stored = both
        .iter()
        .filter(|(a, b)| a.state.is_stored() && b.state.is_stored());
    let usual = usual_change(stored.clone().map(|(a, b)| (a.ms, b.ms)));
    for (before, after) in stored.clone() {
        if is_much_more(before.ms, after.ms, usual, 200) {
            println!("{}: slower, {} -> {} ms", before.name, before.ms, after.ms);
        }
        if is_much_more(before.mb, after.mb, 1.0, 50) {
            println!("{}: larger, {} -> {} MB", before.name, before.mb, after.mb);
        }
    }
    let sums = stored.fold((0, 0), |sums, (a, b)| (sums.0 + a.ms, sums.1 + b.ms));
    println!(
        "Sum of times {} -> {} ms, of the middle package {usual:.2} times as much.",
        sums.0, sums.1
    );
}

fn unpack(file: &Path) -> Result<String, XtaskError> {
    let output = Command::new("gzip").arg("-dc").arg(file).output();
    let output = output.map_err(|e| failed("gzip", e))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(failed(file.display(), error));
    }
    String::from_utf8(output.stdout).map_err(|e| failed(file.display(), e))
}

type Tables = BTreeMap<String, Differences>;

/// What differs in a table, over all packages.
#[derive(Debug, Default, PartialEq, Eq)]
struct Differences {
    packages: BTreeSet<String>,
    gone: usize,
    new: usize,
    changed: usize,
    /// The rows that differ in a column.
    columns: BTreeMap<String, usize>,
    /// Columns that only one of the runs has. Rows that differ only in them are not counted.
    shape: BTreeSet<String>,
    listed: Vec<String>,
}

impl Differences {
    fn list(&mut self, package: &str, sign: &str, row: &str) {
        if self.listed.len() < LISTED {
            self.listed.push(format!("{package}\t{sign}\t{row}"));
        }
    }
}

/// The rows of a table in one package.
#[derive(Default)]
struct Table<'t> {
    keys: usize,
    columns: Vec<&'t str>,
    rows: Vec<&'t str>,
}

fn tables(text: &str) -> Result<BTreeMap<&str, Table<'_>>, XtaskError> {
    let mut tables = BTreeMap::new();
    let mut current = None;
    for line in text.lines() {
        if let Some(head) = line.strip_prefix('@') {
            let mut parts = head.split('\t');
            let (name, keys) = (
                parts.next(),
                parts.next().and_then(|keys| keys.parse().ok()),
            );
            let (Some(name), Some(keys)) = (name, keys) else {
                return Err(failed("cannot read the head of a table", line));
            };
            let columns = parts.collect();
            let table = Table {
                keys,
                columns,
                rows: Vec::new(),
            };
            current = Some(tables.entry(name).insert_entry(table).into_mut());
        } else if let Some(table) = &mut current {
            table.rows.push(line);
        } else {
            return Err(failed("a row without a table", line));
        }
    }
    Ok(tables)
}

fn compare_rows(
    package: &str,
    before: &str,
    after: &str,
    found: &mut Tables,
) -> Result<(), XtaskError> {
    let (mut before, mut after) = (tables(before)?, tables(after)?);
    let names: BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
    for name in names {
        let mut old = before.remove(name).unwrap_or_default();
        let new = after.remove(name).unwrap_or_default();
        if old.rows == new.rows && old.columns == new.columns {
            continue;
        }
        let into = found.entry(name.to_string()).or_default();
        into.packages.insert(package.to_string());
        if old.rows.is_empty() || new.rows.is_empty() {
            // The table has no head without rows
            old.keys = old.keys.max(new.keys);
        } else {
            let (own, other) = (&old.columns, &new.columns);
            into.shape
                .extend(minus(own, other).map(|name| format!("{name} is gone")));
            into.shape
                .extend(minus(other, own).map(|name| format!("{name} is new")));
        }
        compare_table(package, &old, &new, into);
    }
    Ok(())
}

fn minus<'t>(own: &'t [&str], other: &'t [&str]) -> impl Iterator<Item = &'t str> {
    own.iter().copied().filter(|name| !other.contains(name))
}

fn compare_table(package: &str, old: &Table<'_>, new: &Table<'_>, into: &mut Differences) {
    // The values of the columns that both have, with their place in each
    let shared: Vec<_> = old
        .columns
        .iter()
        .enumerate()
        .filter_map(|(at, name)| {
            let other = new.columns.iter().position(|other| other == name)?;
            Some((*name, at, other))
        })
        .collect();
    // Rows can be there twice where the text of two is the same, such as in `(left out)`
    let mut rest: HashMap<Vec<&str>, Vec<&str>> = HashMap::new();
    for &row in &old.rows {
        rest.entry(row.split('\t').take(old.keys).collect())
            .or_default()
            .push(row);
    }
    for &row in &new.rows {
        let values: Vec<_> = row.split('\t').collect();
        let key = values.iter().take(new.keys).copied().collect_vec();
        let Some(earlier) = rest.get_mut(&key).and_then(Vec::pop) else {
            into.new += 1;
            into.list(package, "+", row);
            continue;
        };
        let before: Vec<_> = earlier.split('\t').collect();
        let differ = shared
            .iter()
            .filter(|(_, at, other)| before.get(*at) != values.get(*other));
        let differ: Vec<_> = differ.map(|(name, ..)| *name).collect();
        if differ.is_empty() {
            continue;
        }
        into.changed += 1;
        for name in differ {
            *into.columns.entry(name.to_string()).or_default() += 1;
        }
        into.list(package, "was", earlier);
        into.list(package, "now", row);
    }
    // In the order of the file, so that a list is the same each time
    for &row in &old.rows {
        let key: Vec<_> = row.split('\t').take(old.keys).collect();
        if rest.get_mut(&key).and_then(Vec::pop).is_some() {
            into.gone += 1;
            into.list(package, "-", row);
        }
    }
}

fn print_tables(tables: &Tables, folder: &Path) -> Result<(), XtaskError> {
    if tables.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(folder).map_err(|e| failed(folder.display(), e))?;
    for (name, found) in tables {
        println!("{}", line(name, found));
        let mut text = found.listed.join("\n");
        if found.listed.len() == LISTED {
            let _ = write!(text, "\nThere can be more. {LISTED} lines are listed.");
        }
        let file = folder.join(format!("{name}.txt"));
        std::fs::write(&file, text + "\n").map_err(|e| failed(file.display(), e))?;
    }
    println!("The rows: {}", folder.display());
    Ok(())
}

fn line(name: &str, found: &Differences) -> String {
    let Differences {
        packages,
        gone,
        new,
        changed,
        columns,
        shape,
        ..
    } = found;
    let count = packages.len();
    let mut line = format!("{name}: {gone} gone, {new} new, {changed} changed");
    if !columns.is_empty() {
        let columns = columns
            .iter()
            .map(|(name, count)| format!("{name} {count}"));
        let _ = write!(line, " ({})", columns.format(", "));
    }
    let _ = match packages.iter().next() {
        Some(name) if count == 1 => write!(line, ", in {name}"),
        _ => write!(line, ", in {count} packages"),
    };
    if !shape.is_empty() {
        let _ = write!(line, ". Columns: {}", shape.iter().format(", "));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compared(before: &str, after: &str) -> Vec<String> {
        let mut found = Tables::new();
        compare_rows("a-1.0.0", before, after, &mut found).expect("both can be read");
        found
            .iter()
            .map(|(name, found)| line(name, found))
            .collect()
    }

    #[test]
    fn rows_are_compared_by_key_and_table() {
        let before =
            "@function\t1\tid\tname\tcfg\n1\t\"a\"\t~\n2\t\"b\"\t~\n3\t\"c\"\t~\n@same\t1\tid\n1\n";
        let after =
            "@function\t1\tid\tname\tcfg\n1\t\"a\"\t~\n3\t\"d\"\t~\n4\t\"b\"\t~\n@same\t1\tid\n1\n";
        let expected = "function: 1 gone, 1 new, 1 changed (name 1), in a-1.0.0";
        assert_eq!(compared(before, after), [expected]);
        assert!(compared(before, before).is_empty());
    }

    #[test]
    fn a_new_column_is_told_once_and_does_not_hide_other_changes() {
        let before = "@item\t1\tid\tname\n1\t\"a\"\n2\t\"b\"\n";
        let after = "@item\t1\tid\tkind\tname\n1\t0\t\"a\"\n2\t0\t\"c\"\n";
        let expected = "item: 0 gone, 0 new, 1 changed (name 1), in a-1.0.0. Columns: kind is new";
        assert_eq!(compared(before, after), [expected]);
    }

    #[test]
    fn a_slow_machine_makes_no_package_slow() {
        let times = [
            (1000, 1400),
            (300, 430),
            (2000, 2700),
            (500, 1500),
            (10, 90),
        ];
        let usual = usual_change(times.into_iter());
        let slow = times.map(|(before, after)| is_much_more(before, after, usual, 200));
        assert_eq!(slow, [false, false, false, true, false]);
    }

    #[test]
    fn a_table_that_only_one_run_has_is_told() {
        let table = "@item\t1\tid\tname\n1\t\"a\"\n";
        assert_eq!(
            compared("", table),
            ["item: 0 gone, 1 new, 0 changed, in a-1.0.0"]
        );
        assert_eq!(
            compared(table, ""),
            ["item: 1 gone, 0 new, 0 changed, in a-1.0.0"]
        );
    }
}
