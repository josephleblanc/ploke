//! Results kept in git, one file for each commit, and `perf log`, which shows how counts moved.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use clap::Args;
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::build::{Source, Workshop};
use super::counts::{Span, spans};
use super::growth::Grown;
use super::input::Package;
use super::measure::{ACTS, Counts, Measured};
use super::{PerfError, file_error};

const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/perf/results");

/// The counts that `perf log` shows. All others are in the files.
const LOGGED: [&str; 7] = [
    "steps",
    "scripts run",
    "rows visited",
    "rows written",
    "files opened, each time counted",
    "bytes allocated",
    "heap in use after it, bytes",
];
const HEADS: [&str; 7] = [
    "steps", "scripts", "visited", "written", "opened", "alloc.", "in use",
];

/// The lowest and the highest value of each count, by name.
type Values = BTreeMap<String, [u64; 2]>;

/// What one commit cost.
#[derive(Serialize, Deserialize)]
pub struct Saved {
    commit: String,
    date: String,
    subject: String,
    /// Of the driver, the patch of Cozo and the compiler. Counts are comparable if it is the same.
    tool: String,
    compiler: String,
    processor: String,
    profile: String,
    inputs: BTreeMap<String, Costs>,
    /// By size, then as for an input. Sizes are written as in the report.
    growth: BTreeMap<String, BTreeMap<String, Values>>,
}

#[derive(Serialize, Deserialize)]
struct Costs {
    /// Of the files that were indexed, before the edit.
    hash: String,
    /// By action, then by count.
    counts: BTreeMap<String, Values>,
    /// A hash of the answer to each question.
    answers: BTreeMap<String, String>,
    /// Medians in nanoseconds or bytes, by action and quantity. Only for reading: the machine and
    /// its other work differ from file to file.
    times: BTreeMap<String, BTreeMap<String, u64>>,
}

impl Saved {
    pub fn new(source: &Source, workshop: &Workshop) -> Result<Self, PerfError> {
        let path = "/proc/cpuinfo";
        let processor = fs::read_to_string(path).map_err(file_error(path.as_ref()))?;
        let model = processor
            .lines()
            .find_map(|line| line.strip_prefix("model name")?.split_once(": "));
        let cores = processor
            .lines()
            .filter(|line| line.starts_with("processor"));
        Ok(Self {
            commit: source.commit.clone(),
            date: source.date.clone(),
            subject: source.subject.clone(),
            tool: workshop.tool_hash()?,
            compiler: workshop
                .compiler
                .lines()
                .next()
                .unwrap_or_default()
                .to_string(),
            processor: format!(
                "{} x {}",
                cores.count(),
                model.map_or("unknown", |(_, model)| model)
            ),
            profile: "release".to_string(),
            inputs: BTreeMap::new(),
            growth: BTreeMap::new(),
        })
    }

    pub fn add_input(
        &mut self,
        package: &Package,
        runs: &[Measured<Counts>],
        times: BTreeMap<String, BTreeMap<String, u64>>,
    ) {
        let counts = ACTS.map(|act| (act.to_string(), values(&spans(runs, act))));
        let answers = ACTS.iter().filter_map(|act| {
            let answer = runs[0].answer(*act)?;
            let hash = format!("{:x}", Sha256::digest(answer));
            Some((act.to_string(), hash))
        });
        let costs = Costs {
            hash: package.hash.to_string(),
            counts: BTreeMap::from(counts),
            answers: answers.collect(),
            times,
        };
        self.inputs.insert(package.name.to_string(), costs);
    }

    pub fn add_growth(&mut self, grown: &Grown) {
        for (shape, act, spans) in grown.iter() {
            if spans.is_empty() {
                continue;
            }
            let kept = spans.iter().filter(|(name, _)| LOGGED.contains(&&**name));
            let kept = values(&kept.cloned().collect_vec());
            let acts = self.growth.entry(format!("{shape:?}")).or_default();
            acts.insert(act.to_string(), kept);
        }
    }

    /// Writes the file of this commit. Inputs that an earlier run of the same tool measured, and
    /// this one did not, stay in it.
    pub fn write(mut self) -> Result<PathBuf, PerfError> {
        let folder = Path::new(FOLDER);
        fs::create_dir_all(folder).map_err(file_error(folder))?;
        let path = folder.join(format!("{}.json", self.commit));
        if path.exists() {
            let old = Self::read(&path)?;
            if old.tool == self.tool {
                for (name, costs) in old.inputs {
                    self.inputs.entry(name).or_insert(costs);
                }
                if self.growth.is_empty() {
                    self.growth = old.growth;
                }
            }
        }
        let text = serde_json::to_string_pretty(&self).expect("only strings and numbers");
        fs::write(&path, text + "\n").map_err(file_error(&path))?;
        Ok(path)
    }

    fn read(path: &Path) -> Result<Self, PerfError> {
        let text = fs::read_to_string(path).map_err(file_error(path))?;
        serde_json::from_str(&text).map_err(|error| PerfError::Format {
            path: path.to_path_buf(),
            message: error.to_string(),
        })
    }
}

fn values(spans: &[(String, Span)]) -> Values {
    let pair = |span: &Span| [span.low, span.high];
    spans
        .iter()
        .map(|(name, span)| (name.clone(), pair(span)))
        .collect()
}

/// Show the counts of the saved commits
#[derive(Args)]
pub struct Log {
    /// Only this input
    #[arg(long)]
    input: Option<String>,
}

impl Log {
    pub fn run(self) -> Result<(), PerfError> {
        let folder = Path::new(FOLDER);
        let mut all = Vec::new();
        for entry in fs::read_dir(folder).map_err(file_error(folder))? {
            let path = entry.map_err(file_error(folder))?.path();
            if path.extension().is_some_and(|end| end == "json") {
                all.push(Saved::read(&path)?);
            }
        }
        // The dates have different time zones.
        let time = |saved: &Saved| chrono::DateTime::parse_from_rfc3339(&saved.date).ok();
        all.sort_by_key(time);
        print!("{}", describe(&all, self.input.as_deref()));
        Ok(())
    }
}

/// The counts of each action, one line for each commit, the oldest first.
fn describe(all: &[Saved], only: Option<&str>) -> String {
    let mut text = String::new();
    for saved in all {
        text += &format!(
            "{}  {}  {}\n",
            &saved.commit[..9],
            saved.date,
            saved.subject
        );
    }
    let names = all.iter().flat_map(|saved| saved.inputs.keys()).unique();
    let names = names.filter(|name| only.is_none_or(|only| only == *name));
    for name in names.sorted() {
        let heads = HEADS.iter().map(|head| format!("{head:>14}")).join("");
        text += &format!("\n{name}\n{:<11}{heads}\n", "");
        for act in ACTS.map(|act| act.to_string()) {
            text += &format!("{act}\n");
            let mut before: Option<&Saved> = None;
            for saved in all {
                let Some(input) = saved.inputs.get(name) else {
                    continue;
                };
                if before.is_some_and(|before| before.tool != saved.tool) {
                    text += "  -- the driver or the compiler changed: do not compare across this line --\n";
                }
                before = Some(saved);
                let counts = &input.counts[&act];
                let cells = LOGGED.iter().map(|count| match counts.get(*count) {
                    Some([low, high]) if low == high => format!("{low:>14}"),
                    Some([low, high]) => format!("{:>14}", format!("~{}", low.midpoint(*high))),
                    None => format!("{:>14}", "-"),
                });
                let cells = cells.collect::<String>();
                text += &format!("  {}{cells}\n", &saved.commit[..9]);
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_marks_where_the_tool_changed() {
        let saved = |commit: &str, tool: &str| {
            let counts = ACTS.map(|act| {
                let steps = ("steps".to_string(), [4, 8]);
                (act.to_string(), BTreeMap::from([steps]))
            });
            let costs = Costs {
                hash: String::new(),
                counts: BTreeMap::from(counts),
                answers: BTreeMap::new(),
                times: BTreeMap::new(),
            };
            Saved {
                commit: commit.repeat(40),
                date: "2026-12-29T00:00:00+00:00".to_string(),
                subject: "subject".to_string(),
                tool: tool.to_string(),
                compiler: String::new(),
                processor: String::new(),
                profile: "release".to_string(),
                inputs: BTreeMap::from([("semver".to_string(), costs)]),
                growth: BTreeMap::new(),
            }
        };
        let same = describe(&[saved("a", "1"), saved("b", "1")], None);
        assert!(same.contains("  aaaaaaaaa            ~6"));
        assert!(!same.contains("changed"));
        let changed = describe(&[saved("a", "1"), saved("b", "2")], None);
        assert_eq!(changed.matches("the driver or the compiler").count(), 6);
        let other = describe(&[saved("a", "1")], Some("petgraph"));
        assert!(!other.contains("steps"));
    }
}
