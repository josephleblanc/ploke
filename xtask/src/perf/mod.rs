//! `cargo xtask perf`: what an action of a user costs in ploke, compared between two commits.
//!
//! One fixed driver, in `xtask/perf/driver`, is built against each commit. It counts work where
//! ploke cannot go around it: in a patched copy of Cozo, in the allocator and at the files. So old
//! commits can be measured too, and a change of the tool cannot look like a change of ploke.
//!
//! Everything is built and run in `~/.cache/ploke-perf`, outside the checkout, because ploke looks
//! for a workspace in all parent folders of a package.

mod answers;
mod build;
mod compare;
mod counts;
mod growth;
mod input;
mod measure;
mod results;
mod time;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use clap::Parser;

use crate::error::XtaskError;

#[derive(Parser)]
#[command(name = "cargo xtask perf")]
pub enum Perf {
    /// Compare the costs of indexing a crate and of editing one line, between two commits
    Compare(compare::Compare),
    /// Show the counts of the commits that were saved, the oldest first
    Log(results::Log),
}

impl Perf {
    pub fn run(self) -> Result<(), XtaskError> {
        let result = match self {
            Self::Compare(compare) => compare.run(),
            Self::Log(log) => log.run(),
        };
        result.map_err(|error| XtaskError::new(error.to_string()))
    }
}

#[derive(Debug)]
pub enum PerfError {
    File {
        path: PathBuf,
        source: std::io::Error,
    },
    /// A program could not be started, or failed.
    Program {
        command: String,
        message: String,
    },
    /// A file that this tool or cargo wrote does not have the expected form.
    Format {
        path: PathBuf,
        message: String,
    },
    /// Another run is using the folder.
    Busy(PathBuf),
    /// The history here does not have the commit.
    UnknownCommit {
        name: String,
        message: String,
    },
    /// The driver does not compile for the commit.
    CannotMeasure {
        name: String,
        message: String,
    },
    /// The commit locks another version of Cozo than the one that is patched.
    CozoVersion {
        name: String,
        locked: String,
        patched: String,
    },
    /// Less disk is free than a build may need.
    DiskFull {
        free: u64,
    },
    /// Cargo reused a build of a source file that has changed.
    StaleBuild {
        package: String,
        file: PathBuf,
    },
    UnknownInput(String),
    /// Files that are not committed cannot be saved under a commit.
    NotCommitted,
    /// The package in cargo's cache is not the one that the edit was chosen for.
    InputChanged {
        path: PathBuf,
        hash: String,
    },
}

impl fmt::Display for PerfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Program { command, message } => write!(f, "`{command}` failed:\n{message}"),
            Self::Format { path, message } => write!(f, "{}: {message}", path.display()),
            Self::Busy(path) => write!(f, "another run holds {}", path.display()),
            Self::UnknownCommit { name, message } => write!(
                f,
                "git does not find the commit {name} here: {message}\n\
                 Fetch it. Or, if it is in another checkout, run there\n  \
                 xtask/perf/export.sh /tmp/perf-commits.tar.xz <A> <B>\n\
                 and give this command `--commits /tmp/perf-commits.tar.xz`."
            ),
            Self::CannotMeasure { name, message } => {
                write!(
                    f,
                    "{name} cannot be measured: the driver does not build.\n{message}"
                )
            }
            Self::CozoVersion {
                name,
                locked,
                patched,
            } => write!(
                f,
                "{name} cannot be measured: it uses Cozo {locked}, and the counters are for {patched}"
            ),
            Self::DiskFull { free } => write!(
                f,
                "only {:.1} GB of disk are free, and a build may need {} GB",
                *free as f64 / 1e9,
                build::DISK_NEEDED / 1_000_000_000
            ),
            Self::StaleBuild { package, file } => write!(
                f,
                "cargo took the old build of {package}, but {} has changed",
                file.display()
            ),
            Self::UnknownInput(name) => write!(
                f,
                "there is no input {name}. The inputs are: {}, growth",
                input::names().join(", ")
            ),
            Self::NotCommitted => {
                write!(
                    f,
                    "`--save` needs two commits, not the files as they are now"
                )
            }
            Self::InputChanged { path, hash } => {
                write!(f, "{} has changed: its hash is {hash}", path.display())
            }
        }
    }
}

fn file_error(path: &Path) -> impl FnOnce(std::io::Error) -> PerfError {
    let path = path.to_path_buf();
    move |source| PerfError::File { path, source }
}

/// Runs a program to its end. Fails with what it wrote if it does not succeed.
fn run(command: &mut Command) -> Result<Output, PerfError> {
    let output = command.output();
    let failed = |message| PerfError::Program {
        command: format!("{command:?}"),
        message,
    };
    let output = output.map_err(|error| failed(error.to_string()))?;
    if !output.status.success() {
        let written = [&output.stdout[..], &output.stderr].concat();
        let written = String::from_utf8_lossy(&written);
        return Err(failed(format!("{written}({})", output.status)));
    }
    Ok(output)
}
