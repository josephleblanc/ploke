//! Runs a driver on an input, and what it reports.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::thread;
use std::time::Instant;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::build::{COUNTING, Purpose, Source, Workshop};
use super::input::Input;
use super::{PerfError, file_error, run};

/// The result of the driver: `Measured` in `xtask/perf/driver/src/main.rs`.
#[derive(Deserialize)]
pub struct Measured<C> {
    pub index: Action<C>,
    pub rescan: Action<C>,
    /// Missing if the input asks no questions.
    pub answers: Option<Answered<C>>,
}

#[derive(Deserialize)]
pub struct Answered<C> {
    pub refresh: Action<C>,
    pub lookup: Question<C>,
    pub edges: Question<C>,
    pub search: Question<C>,
}

#[derive(Deserialize)]
pub struct Action<C> {
    pub cost: C,
    parts: BTreeMap<Part, Spent>,
    pub tables: BTreeMap<String, u64>,
}

#[derive(Deserialize)]
pub struct Question<C> {
    pub cost: C,
    pub answer: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Check,
    Discover,
    Parse,
    Merge,
    LinkTypes,
    Store,
    SearchIndex,
}

#[derive(Clone, Copy, Default, Deserialize)]
pub struct Spent {
    pub wall_ns: u64,
    pub steps: u64,
}

#[derive(Clone, Deserialize)]
pub struct Counts {
    pub databases: u64,
    pub scripts: u64,
    pub imports: u64,
    pub visited: u64,
    pub written: u64,
    pub opens: BTreeMap<PathBuf, u64>,
    pub bytes_read: u64,
    pub allocations: u64,
    pub allocated_bytes: u64,
    pub peak_bytes: u64,
    pub live_bytes: u64,
    pub steps: u64,
}

#[derive(Clone, Deserialize)]
pub struct Times {
    pub wall_ns: u64,
    pub cpu_ns: u64,
    pub peak_bytes: u64,
    pub resting_bytes: u64,
}

/// What a user does and waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Act {
    Index,
    Rescan,
    Current,
    Lookup,
    Edges,
    Search,
}

pub const ACTS: [Act; 6] = [
    Act::Index,
    Act::Rescan,
    Act::Current,
    Act::Lookup,
    Act::Edges,
    Act::Search,
];

pub const PARTS: [Part; 7] = [
    Part::Check,
    Part::Discover,
    Part::Parse,
    Part::Merge,
    Part::LinkTypes,
    Part::Store,
    Part::SearchIndex,
];

impl Act {
    /// Whether it only reads, and has an answer.
    pub fn is_question(self) -> bool {
        matches!(self, Self::Lookup | Self::Edges | Self::Search)
    }
}

impl fmt::Display for Act {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Index => "Index",
            Self::Rescan => "Edit, until the tool answers",
            Self::Current => "Edit, until search is current",
            Self::Lookup => "Look up an item",
            Self::Edges => "Edges of an item",
            Self::Search => "Search",
        })
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Check => "check for changes",
            Self::Discover => "discover files",
            Self::Parse => "parse",
            Self::Merge => "merge, link imports",
            Self::LinkTypes => "link types",
            Self::Store => "store",
            Self::SearchIndex => "search index",
        })
    }
}

/// What two actions cost, one after the other.
pub trait Cost: Clone {
    fn plus(self, next: &Self) -> Self;
}

impl Cost for Counts {
    fn plus(mut self, next: &Self) -> Self {
        for (file, count) in &next.opens {
            *self.opens.entry(file.clone()).or_default() += count;
        }
        Self {
            databases: self.databases + next.databases,
            scripts: self.scripts + next.scripts,
            imports: self.imports + next.imports,
            visited: self.visited + next.visited,
            written: self.written + next.written,
            opens: self.opens,
            bytes_read: self.bytes_read + next.bytes_read,
            allocations: self.allocations + next.allocations,
            allocated_bytes: self.allocated_bytes + next.allocated_bytes,
            peak_bytes: self.peak_bytes.max(next.peak_bytes),
            live_bytes: next.live_bytes,
            steps: self.steps + next.steps,
        }
    }
}

impl Cost for Times {
    fn plus(self, next: &Self) -> Self {
        Self {
            wall_ns: self.wall_ns + next.wall_ns,
            cpu_ns: self.cpu_ns + next.cpu_ns,
            peak_bytes: self.peak_bytes.max(next.peak_bytes),
            resting_bytes: next.resting_bytes,
        }
    }
}

impl<C: Cost> Measured<C> {
    pub fn cost(&self, act: Act) -> Option<C> {
        let scan = &self.rescan.cost;
        Some(match (act, &self.answers) {
            (Act::Index, _) => self.index.cost.clone(),
            (Act::Rescan, _) => scan.clone(),
            (_, None) => return None,
            (Act::Current, Some(rest)) => scan.clone().plus(&rest.refresh.cost),
            (Act::Lookup, Some(rest)) => rest.lookup.cost.clone(),
            (Act::Edges, Some(rest)) => rest.edges.cost.clone(),
            (Act::Search, Some(rest)) => rest.search.cost.clone(),
        })
    }

    /// The answer to a question. An action has none.
    pub fn answer(&self, act: Act) -> Option<&str> {
        let rest = self.answers.as_ref()?;
        match act {
            Act::Index | Act::Rescan | Act::Current => None,
            Act::Lookup => Some(&rest.lookup.answer),
            Act::Edges => Some(&rest.edges.answer),
            Act::Search => Some(&rest.search.answer),
        }
    }

    /// What a part of an action cost. A question has no parts.
    pub fn part(&self, act: Act, part: Part) -> Option<Spent> {
        let of = |action: &Action<C>| action.parts.get(&part).copied();
        match act {
            Act::Index => of(&self.index),
            Act::Rescan => of(&self.rescan),
            Act::Current => match (of(&self.rescan), of(&self.answers.as_ref()?.refresh)) {
                (Some(scan), Some(refresh)) => Some(Spent {
                    wall_ns: scan.wall_ns + refresh.wall_ns,
                    steps: scan.steps + refresh.steps,
                }),
                (scan, refresh) => scan.or(refresh),
            },
            Act::Lookup | Act::Edges | Act::Search => None,
        }
    }
}

/// The program that counts or times one commit.
pub struct Driver {
    program: PathBuf,
    purpose: Purpose,
}

impl Driver {
    pub fn build(
        workshop: &Workshop,
        source: &Source,
        purpose: Purpose,
    ) -> Result<Self, PerfError> {
        let program = workshop.driver(source, purpose)?;
        Ok(Self { program, purpose })
    }

    /// One run for each input, in the same order. Counts do not depend on what else is running, so
    /// there is one process for each processor at a time.
    pub fn count(
        &self,
        inputs: &[Input],
        workshop: &Workshop,
    ) -> Result<Vec<Measured<Counts>>, PerfError> {
        let next = AtomicUsize::new(0);
        let work = |place: usize| {
            let mut done = Vec::new();
            loop {
                let at = next.fetch_add(1, Relaxed);
                let Some(input) = inputs.get(at) else {
                    return Ok(done);
                };
                let start = Instant::now();
                done.push((at, self.measure(input, workshop, place)?));
                let seconds = start.elapsed().as_secs_f64();
                eprintln!("  {input:?}: {seconds:.1} s");
            }
        };
        let places = thread::available_parallelism().map_or(1, usize::from);
        let done: Result<Vec<Vec<_>>, PerfError> = thread::scope(|scope| {
            let threads = (0..places).map(|place| {
                scope.spawn({
                    let work = &work;
                    move || work(place)
                })
            });
            let threads: Vec<_> = threads.collect();
            let ended = threads.into_iter().map(|thread| thread.join());
            ended
                .map(|end| end.expect("the thread did not fail"))
                .collect()
        });
        let mut done: Vec<_> = done?.into_iter().flatten().collect();
        done.sort_by_key(|(at, _)| *at);
        Ok(done.into_iter().map(|(_, measured)| measured).collect())
    }

    /// One run in a process of its own, with a fresh copy of the input. The process gets an empty
    /// home folder and none of the user's variables, so no settings and no API keys.
    /// Two runs at the same time need different places.
    pub fn measure<C: DeserializeOwned>(
        &self,
        input: &Input,
        workshop: &Workshop,
        place: usize,
    ) -> Result<Measured<C>, PerfError> {
        let folder = workshop.run_folder(place);
        let (package, home) = (folder.join("package"), folder.join("home"));
        let (plan_path, result) = (folder.join("plan.json"), folder.join("result.json"));
        if folder.exists() {
            fs::remove_dir_all(&folder).map_err(file_error(&folder))?;
        }
        fs::create_dir_all(&home).map_err(file_error(&home))?;
        let plan = input.write_to(&package, &workshop.registry)?;
        let plan = serde_json::to_string(&plan).expect("a plan has only strings");
        fs::write(&plan_path, plan).map_err(file_error(&plan_path))?;
        let mut driver = Command::new(&self.program);
        driver
            .arg("measure")
            .args([&plan_path, &result])
            .current_dir(&package)
            .env_clear()
            .env("HOME", &home);
        if self.purpose == Purpose::Counts {
            driver.envs(COUNTING);
        }
        run(&mut driver)?;
        read_result(&result, &package)
    }
}

fn read_result<C: DeserializeOwned>(path: &Path, package: &Path) -> Result<Measured<C>, PerfError> {
    let text = fs::read_to_string(path).map_err(file_error(path))?;
    // Some answers hold absolute paths, and each process has a package of its own.
    let text = text.replace(&*package.to_string_lossy(), "<package>");
    serde_json::from_str(&text).map_err(|error| PerfError::Format {
        path: path.to_path_buf(),
        message: error.to_string(),
    })
}
