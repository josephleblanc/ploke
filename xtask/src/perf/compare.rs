//! `perf compare`: runs the drivers of two commits on the same inputs and shows what differs.

use std::path::PathBuf;

use clap::Args;
use itertools::Itertools;

use super::PerfError;
use super::answers::differences;
use super::build::{Purpose, Source, Workshop};
use super::counts::{LEAST_STEPS, Span, repeats, spans};
use super::growth;
use super::input::{self, Input};
use super::measure::{ACTS, Counts, Driver, Measured};
use super::results::Saved;
use super::time;

#[derive(Args)]
pub struct Compare {
    /// The commit to compare with
    before: String,
    /// The commit to judge. "." stands for the files as they are now
    #[arg(default_value = ".")]
    after: String,
    /// Only count. Counts are also right on a busy machine, and a commit needs one build, not two
    #[arg(long)]
    counts: bool,
    /// The packages to index and to edit, and "growth" for generated ones of several sizes.
    /// petgraph-0.8.3 is large, and takes minutes
    #[arg(long, value_delimiter = ',', default_value = "semver-1.0.27,growth")]
    input: Vec<String>,
    /// Commits packed by `xtask/perf/export.sh`, for those that git does not have here
    #[arg(long)]
    commits: Option<PathBuf>,
    /// Write the results of both commits to `xtask/perf/results`, for `perf log`
    #[arg(long)]
    save: bool,
}

/// Every count is taken in this many processes, to see whether it varies.
const RUNS: usize = 4;

const GROWTH: &str = "growth";

/// Counts show that a part grows, not what makes it grow.
const OPEN: &str = "Measured by counting. What causes it is open: these counts do not tell.\n";

type Runs = Vec<Measured<Counts>>;

impl Compare {
    pub fn run(self) -> Result<(), PerfError> {
        let (growth, packages): (Vec<_>, Vec<_>) =
            self.input.iter().partition(|name| *name == GROWTH);
        let packages = packages.into_iter().map(|name| input::find(name));
        let packages: Vec<_> = packages.collect::<Result<_, _>>()?;

        let workshop = Workshop::open()?;
        let names = [self.before, self.after];
        let sources = workshop.sources(&names, self.commits.as_deref())?;
        let [before, after] = &sources[..] else {
            unreachable!("one source for each name")
        };
        if self.save && sources.iter().any(|source| source.date.is_empty()) {
            return Err(PerfError::NotCommitted);
        }
        let driver = |source| Driver::build(&workshop, source, Purpose::Counts);
        let (a, b) = (driver(before)?, driver(after)?);

        let count = |driver: &Driver, package| -> Result<Runs, PerfError> {
            driver.count(&[Input::Package(package); RUNS], &workshop)
        };
        let mut counted = Vec::new();
        for package in &packages {
            eprintln!("counting on {}", package.name);
            counted.push((package.name, count(&a, package)?, count(&b, package)?));
        }
        let mut timed = Vec::new();
        if !self.counts {
            let driver = |source| Driver::build(&workshop, source, Purpose::Times);
            let (a, b) = (driver(before)?, driver(after)?);
            for package in &packages {
                eprintln!("timing {}", package.name);
                let input = Input::Package(package);
                timed.push((package.name, time::measure([&a, &b], &input, &workshop)?));
            }
        }
        let mut grown = None;
        if !growth.is_empty() {
            eprintln!("counting on generated packages");
            let measure = |driver| growth::measure(driver, &workshop);
            grown = Some((measure(&a)?, measure(&b)?));
        }

        if self.save {
            for (side, source) in [before, after].into_iter().enumerate() {
                let mut saved = Saved::new(source, &workshop)?;
                for (at, (package, a, b)) in packages
                    .iter()
                    .zip(&counted)
                    .map(|(p, (_, a, b))| (p, a, b))
                    .enumerate()
                {
                    let times = timed.get(at).map(|(_, timed)| time::medians(timed, side));
                    saved.add_input(package, [a, b][side], times.unwrap_or_default());
                }
                if let Some((a, b)) = &grown {
                    saved.add_growth([a, b][side]);
                }
                eprintln!("saved {}", saved.write()?.display());
            }
        }

        println!("A  {}", title(before));
        println!("B  {}", title(after));
        for (name, a, b) in &counted {
            let lines = differences(a, b);
            if lines.is_empty() {
                println!("\n{name}: both answer the same and store the same number of rows.");
            } else {
                println!("\n{name}: DIFFERENT RESULTS\n{}", lines.join("\n"));
            }
        }
        if let Some((a, b)) = &grown {
            let lines = growth::warnings(a, b);
            if lines.is_empty() {
                println!("\nNothing grows faster than the input.");
            } else {
                let lines = lines.join("\n");
                println!("\nGROWS FASTER THAN THE INPUT\n{OPEN}\n{lines}");
            }
            let lines = growth::extras(a, b);
            if !lines.is_empty() {
                let lines = lines.join("\n");
                println!("\nWHAT B TAKES MORE THAN A GROWS FASTER THAN THE INPUT\n{OPEN}\n{lines}");
            }
        }
        for (name, a, b) in &counted {
            show(name, a, b);
        }
        for (name, timed) in &timed {
            time::show(name, timed);
        }
        if let Some((a, b)) = &grown {
            growth::show(a, b);
        }
        Ok(())
    }
}

fn title(source: &Source) -> String {
    let commit = source.commit.get(..9).unwrap_or(&source.commit);
    format!("{} ({commit})", source.name)
}

fn show(name: &str, a: &Runs, b: &Runs) {
    println!("\n{name}, {RUNS} processes for each");
    let least = LEAST_STEPS * 100.0;
    println!("Steps vary by up to {least} % by chance, rarely more: less is not called a change.");
    println!("{:<38} {:>23} {:>23}  change", "", "A", "B");
    let row = |name: &str, a: String, b: String, change: &str| {
        println!("  {name:<36} {a:>23} {b:>23}  {change}");
    };
    for act in ACTS {
        println!("{act}");
        let (counts_a, counts_b) = (spans(a, act), spans(b, act));
        let mut same = Vec::new();
        let names = counts_a.iter().chain(&counts_b).map(|(name, _)| name);
        for name in names.unique() {
            let of = |counts: &[(String, _)]| {
                let found = counts.iter().find(|(other, _)| other == name);
                found.map(|(_, span)| *span)
            };
            match (of(&counts_a), of(&counts_b)) {
                (Some(a), Some(b)) => match a.describe_change(b, name) {
                    Some(change) => row(name, a.to_string(), b.to_string(), &change),
                    None => same.push(name.as_str()),
                },
                // A part whose span only one commit has counts to the part around it in the other.
                (a, b) => {
                    let text = |span: Option<Span>| match span {
                        Some(span) => span.to_string(),
                        None => "not told apart".to_string(),
                    };
                    row(name, text(a), text(b), "");
                }
            }
        }
        if !same.is_empty() {
            println!("  no change seen: {}", same.join("; "));
        }
        let (a, b) = (repeats(a, act), repeats(b, act));
        if a == b {
            println!("  files in both: {a}");
        } else {
            println!("  files in A: {a}\n  files in B: {b}");
        }
    }
}
