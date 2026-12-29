//! Runs actions of the app on one package or workspace and writes what they cost.
//!
//! `perf-driver measure <plan.json> <result.json>` indexes a folder, edits it and rescans it, then
//! looks up an item, its edges, and searches. Built with the feature `counting` it counts the
//! work, and otherwise it takes times, as counting costs time.
//! `perf-driver check` tests the counters and the checks of the actions against known numbers.

mod app;
#[cfg(feature = "counting")]
mod check;
#[cfg(feature = "counting")]
mod counts;
mod parts;
#[cfg(not(feature = "counting"))]
mod times;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::{Deserialize, Serialize};

use app::App;
use parts::{Part, Spent};

#[cfg(feature = "counting")]
#[global_allocator]
static HEAP: counts::Heap = counts::Heap;

#[cfg(feature = "counting")]
type Used = counts::Window;
#[cfg(not(feature = "counting"))]
type Used = times::Clock;

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("usage: perf-driver check | perf-driver measure <plan.json> <result.json>")]
    Usage,
    #[error("{path}: {source}")]
    File {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error(transparent)]
    Meter(#[from] <Used as Meter>::Error),
    #[error(transparent)]
    App(#[from] app::AppError),
    #[error(transparent)]
    Parts(#[from] parts::Overlap),
    #[cfg(feature = "counting")]
    #[error(transparent)]
    Check(#[from] check::CheckError),
    #[error("{file} must hold the line to edit once, but holds it {found} times")]
    EditTarget { file: PathBuf, found: usize },
}

/// Measures an action from `start` to `stop`.
trait Meter: Sized {
    type Reading: Serialize;
    type Error;
    /// How often a question is asked.
    const REPEATS: usize;

    fn start(folder: &Path) -> Result<Self, Self::Error>;
    fn stop(self) -> Result<Self::Reading, Self::Error>;
    /// What the process has spent since its start.
    fn spent() -> Spent;
    /// The reading in the middle.
    fn middle(readings: Vec<Self::Reading>) -> Self::Reading;
}

/// What to do: `Plan` in `xtask/src/perf/input.rs`.
#[derive(Deserialize)]
struct Plan {
    /// What is indexed. The other paths are inside it.
    folder: PathBuf,
    /// The edits of each rescan. Only the last rescan is measured.
    rescans: Vec<Vec<Edit>>,
    /// Occurs in the code of the item asked for after the last rescan, and nowhere else.
    word: String,
    /// Without questions, the search index is not made, so that larger crates can be measured.
    questions: Option<Questions>,
}

/// What is asked after the last rescan.
#[derive(Deserialize)]
struct Questions {
    item: Item,
    search: String,
}

/// A text that a file holds once, and what to put in its place.
#[derive(Deserialize)]
struct Edit {
    file: PathBuf,
    old: String,
    new: String,
}

/// An item as the tools for lookups take it.
#[derive(Deserialize)]
struct Item {
    name: String,
    file: PathBuf,
    kind: String,
    module: String,
}

/// What one action cost.
#[derive(Serialize)]
struct Action {
    cost: <Used as Meter>::Reading,
    parts: BTreeMap<Part, Spent>,
    /// The rows of each table afterwards, retracted ones included.
    tables: BTreeMap<String, u64>,
}

/// What it cost to answer a question.
#[derive(Serialize)]
struct Question {
    cost: <Used as Meter>::Reading,
    answer: String,
}

#[derive(Serialize)]
struct Measured {
    index: Action,
    /// From the edit until the tool answers.
    rescan: Action,
    answers: Option<Answered>,
}

#[derive(Serialize)]
struct Answered {
    /// From the end of the rescan until search finds the new code.
    refresh: Action,
    lookup: Question,
    edges: Question,
    search: Question,
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            eprintln!("perf-driver: {failure}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        #[cfg(feature = "counting")]
        ["check"] => Ok(check::run().await?),
        ["measure", plan, result] => {
            parts::listen();
            let (plan, result) = (Path::new(plan), Path::new(result));
            let plan = serde_json::from_str(&read(plan)?).map_err(|e| json(plan, e))?;
            let measured = measure(&plan).await?;
            let text = serde_json::to_string(&measured).map_err(|e| json(result, e))?;
            write(result, &text)
        }
        _ => Err(Failure::Usage),
    }
}

async fn measure(plan: &Plan) -> Result<Measured, Failure> {
    let app = App::new(&plan.folder, plan.questions.is_some())?;
    let folder = &plan.folder;
    let index = action(folder, &app, app.index()).await?.1;

    let (last, earlier) = plan.rescans.split_last().ok_or(Failure::Usage)?;
    for edits in earlier {
        let target = app.rescan(&apply(folder, edits)?).await?;
        if plan.questions.is_some() {
            app.refresh(target).await?;
        }
    }
    let edited = apply(folder, last)?;
    let (target, rescan) = action(folder, &app, app.rescan(&edited)).await?;
    let mut answers = None;
    if let Some(Questions { item, search }) = &plan.questions {
        let refresh = action(folder, &app, app.refresh(target)).await?.1;
        app.expect_hit(&plan.word, &item.name).await?;
        answers = Some(Answered {
            refresh,
            lookup: ask(folder, async || app.lookup(item, &plan.word).await).await?,
            edges: ask(folder, async || app.edges(item, &plan.word).await).await?,
            search: ask(folder, async || app.search(search).await).await?,
        });
    }
    Ok(Measured {
        index,
        rescan,
        answers,
    })
}

async fn action<T>(
    folder: &Path,
    app: &App,
    work: impl Future<Output = Result<T, app::AppError>>,
) -> Result<(T, Action), Failure> {
    let meter = Used::start(folder)?;
    parts::start(Used::spent);
    let done = work.await;
    let parts = parts::stop();
    let cost = meter.stop()?;
    let (done, parts) = (done?, parts?);
    let tables = app.table_sizes()?;
    let action = Action {
        cost,
        parts,
        tables,
    };
    Ok((done, action))
}

async fn ask(
    folder: &Path,
    question: impl AsyncFn() -> Result<String, app::AppError>,
) -> Result<Question, Failure> {
    let mut readings = Vec::new();
    let mut answers = Vec::new();
    for _ in 0..Used::REPEATS {
        let meter = Used::start(folder)?;
        let answer = question().await;
        readings.push(meter.stop()?);
        answers.push(answer?);
    }
    Ok(Question {
        cost: Used::middle(readings),
        answer: answers.swap_remove(0),
    })
}

/// Writes the edits, and returns the edited files.
fn apply(folder: &Path, edits: &[Edit]) -> Result<Vec<PathBuf>, Failure> {
    let apply = |edit: &Edit| {
        let file = folder.join(&edit.file);
        let source = read(&file)?;
        let found = source.matches(&edit.old).count();
        if found != 1 {
            return Err(Failure::EditTarget { file, found });
        }
        write(&file, &source.replace(&edit.old, &edit.new))?;
        Ok(file)
    };
    edits.iter().map(apply).collect()
}

fn read(path: &Path) -> Result<String, Failure> {
    std::fs::read_to_string(path).map_err(|e| file(path, e))
}

fn write(path: &Path, text: &str) -> Result<(), Failure> {
    std::fs::write(path, text).map_err(|e| file(path, e))
}

fn file(path: &Path, source: std::io::Error) -> Failure {
    let path = path.to_path_buf();
    Failure::File { path, source }
}

fn json(path: &Path, source: serde_json::Error) -> Failure {
    let path = path.to_path_buf();
    Failure::Json { path, source }
}
