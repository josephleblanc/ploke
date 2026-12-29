//! `perf compare`: runs the drivers of two commits on the same package and shows the counts.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::Args;
use itertools::Itertools;
use serde::Deserialize;

use super::build::{Source, Workshop};
use super::{PerfError, file_error, input, run};

#[derive(Args)]
pub struct Compare {
    /// The commit to compare with
    before: String,
    /// The commit to judge. "." stands for the files as they are now
    #[arg(default_value = ".")]
    after: String,
    /// Show counts. Required, because times are not measured yet
    #[arg(long, required = true)]
    counts: bool,
    /// The package to index and to edit. petgraph-0.8.3 is larger, and takes minutes
    #[arg(long, default_value = "semver-1.0.27")]
    input: String,
    /// Commits packed by `xtask/perf/export.sh`, for those that git does not have here
    #[arg(long)]
    commits: Option<PathBuf>,
}

/// Every count is taken in this many processes, to see whether it varies.
const RUNS: usize = 4;

/// The result of the driver: `Measured` in `xtask/perf/driver/src/main.rs`.
#[derive(Deserialize)]
struct Measured {
    index: Action,
    rescan: Action,
    refresh: Action,
}

#[derive(Deserialize)]
struct Action {
    counts: Counts,
    tables: BTreeMap<String, u64>,
}

#[derive(Clone, Deserialize)]
struct Counts {
    databases: u64,
    scripts: u64,
    imports: u64,
    visited: u64,
    written: u64,
    opens: BTreeMap<PathBuf, u64>,
    bytes_read: u64,
    allocations: u64,
    allocated_bytes: u64,
}

impl Compare {
    pub fn run(self) -> Result<(), PerfError> {
        let input = input::find(&self.input)?;
        let workshop = Workshop::open()?;
        let names = [self.before, self.after];
        let sources = workshop.sources(&names, self.commits.as_deref())?;
        let [before, after] = &sources[..] else {
            unreachable!("one source for each name")
        };
        let drivers = [workshop.driver(before)?, workshop.driver(after)?];
        let [a, b] = drivers.map(|driver| -> Result<Vec<Measured>, PerfError> {
            (0..RUNS)
                .map(|_| measure(&driver, input, &workshop))
                .collect()
        });
        let (a, b) = (a?, b?);

        println!("A  {}", title(before));
        println!("B  {}", title(after));
        println!("{}, {RUNS} processes for each\n", input.name);
        for (what, tables) in [
            ("indexing", (|m| &m.index.tables) as fn(&Measured) -> &_),
            ("the edit", |m| &m.refresh.tables),
        ] {
            show_tables(what, &a, &b, tables);
        }
        println!("\n{:<44} {:>19} {:>19}  change", "", "A", "B");
        show("Index a crate", &a, &b, |m| m.index.counts.clone());
        show("Edit one line, until the tool answers", &a, &b, |m| {
            m.rescan.counts.clone()
        });
        show("Edit one line, until search is current", &a, &b, |m| {
            m.rescan.counts.clone().plus(&m.refresh.counts)
        });
        Ok(())
    }
}

fn title(source: &Source) -> String {
    let commit = source.commit.get(..9).unwrap_or(&source.commit);
    format!("{} ({commit})", source.name)
}

/// One run of a driver in a process of its own, with a fresh copy of the package. The process gets
/// an empty home folder and none of the user's variables, so no settings and no API keys.
fn measure(
    driver: &Path,
    input: &input::Input,
    workshop: &Workshop,
) -> Result<Measured, PerfError> {
    let folder = workshop.run_folder();
    let (package, home) = (folder.join("package"), folder.join("home"));
    let (edit_path, result) = (folder.join("edit.json"), folder.join("result.json"));
    if folder.exists() {
        fs::remove_dir_all(&folder).map_err(file_error(&folder))?;
    }
    fs::create_dir_all(&home).map_err(file_error(&home))?;
    let edit = input.copy_to(&package, &workshop.registry)?;
    let edit = serde_json::to_string(&edit).expect("an edit has only strings");
    fs::write(&edit_path, edit).map_err(file_error(&edit_path))?;
    run(Command::new(driver)
        .arg("measure")
        .args([&edit_path, &result])
        .current_dir(&package)
        .env_clear()
        .env("HOME", &home))?;
    let text = fs::read_to_string(&result).map_err(file_error(&result))?;
    serde_json::from_str(&text).map_err(|error| PerfError::Format {
        path: result,
        message: error.to_string(),
    })
}

impl Counts {
    fn plus(mut self, other: &Self) -> Self {
        for (file, count) in &other.opens {
            *self.opens.entry(file.clone()).or_default() += count;
        }
        Self {
            databases: self.databases + other.databases,
            scripts: self.scripts + other.scripts,
            imports: self.imports + other.imports,
            visited: self.visited + other.visited,
            written: self.written + other.written,
            opens: self.opens,
            bytes_read: self.bytes_read + other.bytes_read,
            allocations: self.allocations + other.allocations,
            allocated_bytes: self.allocated_bytes + other.allocated_bytes,
        }
    }

    /// How many files were opened how often, and which one most often.
    fn repeats(&self) -> String {
        let counts = self.opens.values().counts().into_iter().sorted();
        let mut counts = counts.map(|(times, files)| format!("{files} opened {times}x"));
        let most = self.opens.iter().max_by_key(|(_, times)| **times);
        let most = most.map_or(String::new(), |(file, _)| format!(" ({})", file.display()));
        format!("{}{most}", counts.join(", "))
    }
}

fn show_tables(
    what: &str,
    a: &[Measured],
    b: &[Measured],
    tables: fn(&Measured) -> &BTreeMap<String, u64>,
) {
    let rows = |runs: &[Measured], name: &str| {
        let counts = runs.iter().map(|m| tables(m).get(name).copied());
        let mut counts = counts.unique().map(|rows| match rows {
            Some(rows) => rows.to_string(),
            None => "no table".to_string(),
        });
        counts.join(" or ")
    };
    let names = a.iter().chain(b).flat_map(|m| tables(m).keys()).unique();
    let differences = names.sorted().filter_map(|name| {
        let (a, b) = (rows(a, name), rows(b, name));
        (a != b).then(|| format!("  {name}: {a} -> {b}"))
    });
    let differences = differences.collect_vec();
    if differences.is_empty() {
        println!("Both store the same number of rows in each table after {what}.");
    } else {
        println!("They store different numbers of rows after {what}, A -> B:");
        println!("{}", differences.join("\n"));
    }
}

fn show(what: &str, a: &[Measured], b: &[Measured], counts: fn(&Measured) -> Counts) {
    let (a, b) = (
        a.iter().map(counts).collect_vec(),
        b.iter().map(counts).collect_vec(),
    );
    println!("{what}");
    type Line = (&'static str, fn(&Counts) -> u64);
    let lines: [Line; 10] = [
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
    ];
    for (name, count) in lines {
        let (a, b) = (range(&a, count), range(&b, count));
        println!(
            "  {name:<42} {:>19} {:>19}  {}",
            text(&a),
            text(&b),
            change(&a, &b)
        );
    }
    let repeats = |runs: &[Counts]| runs.iter().map(Counts::repeats).unique().join(" or ");
    let (a, b) = (repeats(&a), repeats(&b));
    if a == b {
        println!("  files in both: {a}");
    } else {
        println!("  files in A: {a}\n  files in B: {b}");
    }
}

/// The lowest and the highest count of the runs.
type Span = (u64, u64);

fn range(runs: &[Counts], count: fn(&Counts) -> u64) -> Span {
    let (low, high) = runs
        .iter()
        .map(count)
        .minmax()
        .into_option()
        .expect("some runs");
    (low, high)
}

fn text((low, high): &Span) -> String {
    if low == high {
        low.to_string()
    } else {
        format!("{low}-{high}")
    }
}

/// A count that does not vary has changed if it differs at all. One that varies has only if the
/// ranges lie further apart than the wider of them is wide, as they can differ by chance.
fn change(a: &Span, b: &Span) -> String {
    let width = (a.1 - a.0).max(b.1 - b.0);
    let gap = b.0.saturating_sub(a.1).max(a.0.saturating_sub(b.1));
    if gap <= width {
        let same = if width == 0 {
            "none"
        } else {
            "varies, no change seen"
        };
        return same.to_string();
    }
    let middle = |span: &Span| (span.0 + span.1) as f64 / 2.0;
    let (a, b) = (middle(a), middle(b));
    let percent = if a == 0.0 {
        String::new()
    } else {
        format!(" ({:+.1} %)", (b / a - 1.0) * 100.0)
    };
    let about = if width > 0 { "varies, about " } else { "" };
    format!("{about}{:+.0}{percent}", b - a)
}
