//! Runs actions of the app on one package and writes what they cost.
//!
//! `perf-driver check` tests the counters and the checks of the actions against known numbers.
//! `perf-driver measure <edit.json> <result.json>` indexes the package that holds the edited file,
//! edits it, and rescans it.

mod app;
mod check;
mod counts;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::{Deserialize, Serialize};

use app::App;
use counts::{Counts, Window};

#[global_allocator]
static HEAP: counts::Heap = counts::Heap;

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("usage: perf-driver check | perf-driver measure <edit.json> <result.json>")]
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
    Count(#[from] counts::CountError),
    #[error(transparent)]
    App(#[from] app::AppError),
    #[error(transparent)]
    Check(#[from] check::CheckError),
    #[error("{file} must hold the line to edit once, but holds it {found} times")]
    EditTarget { file: PathBuf, found: usize },
}

/// One line of the body of a function, and what to put in its place.
#[derive(Deserialize)]
struct Edit {
    package: PathBuf,
    file: PathBuf,
    function: String,
    old: String,
    new: String,
    /// Occurs in the new line only.
    word: String,
}

/// What one action cost, and the rows of each table after it, retracted ones included.
#[derive(Serialize)]
struct Action {
    counts: Counts,
    tables: BTreeMap<String, u64>,
}

#[derive(Serialize)]
struct Measured {
    index: Action,
    /// From the edit until the tool answers.
    rescan: Action,
    /// From there until search finds the new code.
    refresh: Action,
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
        ["check"] => Ok(check::run().await?),
        ["measure", edit, result] => {
            let (edit, result) = (Path::new(edit), Path::new(result));
            let text = read(edit)?;
            let edit = serde_json::from_str(&text).map_err(|e| json(edit, e))?;
            let text =
                serde_json::to_string(&measure(&edit).await?).map_err(|e| json(result, e))?;
            write(result, &text)
        }
        _ => Err(Failure::Usage),
    }
}

async fn measure(edit: &Edit) -> Result<Measured, Failure> {
    let app = App::new(&edit.package)?;

    let window = Window::open(&edit.package)?;
    app.index().await?;
    let index = finish(window, &app)?;

    let file = edit.package.join(&edit.file);
    let source = read(&file)?;
    let found = source.matches(&edit.old).count();
    if found != 1 {
        return Err(Failure::EditTarget { file, found });
    }
    write(&file, &source.replace(&edit.old, &edit.new))?;

    let window = Window::open(&edit.package)?;
    let target = app.rescan(&file).await?;
    let rescan = finish(window, &app)?;

    let window = Window::open(&edit.package)?;
    app.refresh(target).await?;
    let refresh = finish(window, &app)?;
    app.expect_hit(&edit.word, &edit.function).await?;

    Ok(Measured {
        index,
        rescan,
        refresh,
    })
}

fn finish(window: Window, app: &App) -> Result<Action, Failure> {
    let counts = window.close()?;
    let tables = app.table_sizes()?;
    Ok(Action { counts, tables })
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
