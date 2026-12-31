//! `cargo xtask read-packages`: reads and stores all packages that Cargo has downloaded, and compares two runs.
//!
//! The suites have small sources. Published packages have what nobody thought of: some made ploke read forever, or refuse
//! a whole package, while all suites passed.
//!
//! Each package is read by a process of its own, so one that crashes, hangs or takes all memory ends alone, and its time
//! and memory are its own. All rows are kept as text, so a later run can say which of them differ without building the
//! earlier version again. See [`compare`].

mod compare;
mod rows;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use itertools::Itertools;
use ploke_db::Database;
use ploke_transform::transform::CrateChange;
use serde::{Deserialize, Serialize};
use syn_parser::{ParseWorkspaceConfig, parse_workspace_with_packages};

use crate::XtaskError;
use crate::compare_rustc::{failed, package_dir, registries};

const USAGE: &str = "Usage: cargo run --release -p xtask -- read-packages [--out <folder>] [--against <earlier folder>]
    [--limit <seconds>] [--memory <MB>] [--jobs <count>] [--full] [<name-version or folder>...]
or: cargo run --release -p xtask -- read-packages --compare <earlier folder> <later folder>
Without packages, all in Cargo's registry folder are read. The folder of a workspace stores all its members. `--full` writes long values whole, not cut with a hash. Fails if a package was stored in the earlier run and is not now.";

/// The packages of a run, one in a line.
const LIST: &str = "packages.jsonl";
/// How the packages of a run were read.
const SETTINGS: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum State {
    Stored { rows: usize },
    Refused(String),
    Crashed(String),
    Unfinished,
    TooLarge,
}

impl State {
    fn label(&self) -> &'static str {
        match self {
            Self::Stored { .. } => "stored",
            Self::Refused(_) => "refused",
            Self::Crashed(_) => "crashed",
            Self::Unfinished => "not finished",
            Self::TooLarge => "too much memory",
        }
    }

    fn is_stored(&self) -> bool {
        matches!(self, Self::Stored { .. })
    }

    /// In one line.
    fn text(&self) -> String {
        match self {
            Self::Refused(error) | Self::Crashed(error) => format!("{}: {error}", self.label()),
            _ => self.label().to_string(),
        }
    }
}

/// What came out for one package. Time and memory are those of reading and storing, without writing the rows as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Package {
    name: String,
    state: State,
    ms: u64,
    mb: u64,
}

/// How a run was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Settings {
    jobs: usize,
    /// Threads of each process.
    threads: usize,
    seconds: u64,
    memory: u64,
    is_debug: bool,
    /// Whether long values are written whole. Earlier runs do not say it, and cut them.
    #[serde(default)]
    is_full: bool,
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
    let (mut out, mut against, mut names) = (None, None, Vec::new());
    let mut settings = Settings {
        jobs: cores,
        threads: 1,
        // The slowest took 51 s on 2026-12-30, `num-rational-0.4.2`
        seconds: 120,
        memory: 3000,
        is_debug: cfg!(debug_assertions),
        is_full: false,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| failed(&arg, USAGE));
        let number = |text: String| text.parse::<u64>().map_err(|_| failed(&text, USAGE));
        match arg.as_str() {
            "--full" => settings.is_full = true,
            "--one" => {
                let (name, dir, out) = (value()?, value()?, value()?);
                return read_one(&name, Path::new(&dir), Path::new(&out), settings.is_full);
            }
            "--compare" => return compare::run(Path::new(&value()?), Path::new(&value()?)),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--against" => against = Some(PathBuf::from(value()?)),
            "--limit" => settings.seconds = number(value()?)?,
            "--memory" => settings.memory = number(value()?)?,
            "--jobs" => settings.jobs = number(value()?)?.max(1) as usize,
            _ if arg.starts_with('-') => return Err(failed(&arg, USAGE)),
            _ => names.push(arg),
        }
    }
    settings.threads = (cores / settings.jobs).max(1);
    if let Some(earlier) = &against {
        // Before minutes are spent
        compare::check(earlier, settings.is_full)?;
    }
    let out = out.unwrap_or_else(|| {
        let now = chrono::Utc::now().format("%Y-%m-%d_%H%M%S");
        PathBuf::from(format!("target/read-packages/{now}"))
    });
    let packages = match names.is_empty() {
        true => downloaded()?,
        false => named(names)?,
    };
    read_all(&packages, &out, &settings)?;
    match against {
        Some(earlier) => compare::run(&earlier, &out),
        None => Ok(()),
    }
}

/// All packages in Cargo's registry folder.
fn downloaded() -> Result<Vec<(String, PathBuf)>, XtaskError> {
    let mut found = Vec::new();
    for registry in registries()? {
        let packages = std::fs::read_dir(&registry).map_err(|e| failed(registry.display(), e))?;
        for package in packages {
            let dir = package.map_err(|e| failed(registry.display(), e))?.path();
            if dir.join("Cargo.toml").is_file()
                && let Some(name) = dir.file_name()
            {
                found.push((name.to_string_lossy().into_owned(), dir));
            }
        }
    }
    found.sort();
    // Several registries can have one
    found.dedup_by(|a, b| a.0 == b.0);
    Ok(found)
}

fn named(names: Vec<String>) -> Result<Vec<(String, PathBuf)>, XtaskError> {
    let with_dir = names.into_iter().map(|name| match Path::new(&name) {
        dir if dir.is_dir() => {
            let dir = dir.canonicalize().map_err(|e| failed(&name, e))?;
            Ok((name.trim_matches('/').replace('/', "_"), dir))
        }
        _ => package_dir(&name).map(|dir| (name, dir)),
    });
    with_dir.collect()
}

/// Reads the packages, several at a time, and writes what came out to the folder.
fn read_all(
    packages: &[(String, PathBuf)],
    out: &Path,
    settings: &Settings,
) -> Result<(), XtaskError> {
    if out.join(LIST).exists() {
        return Err(failed(out.display(), "this folder has a run already"));
    }
    std::fs::create_dir_all(out).map_err(|e| failed(out.display(), e))?;
    if settings.is_debug {
        eprintln!("This is a debug build, which takes several times as long.");
    }
    let start = Instant::now();
    let (next, jobs) = (AtomicUsize::new(0), settings.jobs);
    let work = || {
        let mut done = Vec::new();
        while let Some((name, dir)) = packages.get(next.fetch_add(1, Ordering::Relaxed)) {
            let package = read_apart(name, dir, out, settings)?;
            if !package.state.is_stored() {
                println!("{name}: {} ({} ms)", package.state.text(), package.ms);
            }
            done.push(package);
        }
        Ok(done)
    };
    let done: Result<Vec<_>, XtaskError> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..jobs).map(|_| scope.spawn(work)).collect();
        let done = workers.into_iter();
        let done = done.map(|worker| worker.join().expect("a worker does not panic"));
        done.flatten_ok().collect()
    });
    let mut done = done?;
    done.sort_by(|a, b| a.name.cmp(&b.name));

    write_json(&out.join(SETTINGS), [settings])?;
    write_json(&out.join(LIST), &done)?;
    let states = done.iter().map(|package| package.state.label()).counts();
    let states = states.into_iter().sorted();
    let states = states.map(|(state, count)| format!("{count} {state}"));
    println!(
        "{} packages in {} s: {}. Sum of times {} s, largest memory {} MB. {}",
        done.len(),
        start.elapsed().as_secs(),
        states.format(", "),
        done.iter().map(|package| package.ms).sum::<u64>() / 1000,
        done.iter().map(|package| package.mb).max().unwrap_or(0),
        out.display()
    );
    Ok(())
}

fn write_json<'a, T: Serialize + 'a>(
    file: &Path,
    values: impl IntoIterator<Item = &'a T>,
) -> Result<(), XtaskError> {
    let lines = values.into_iter().map(serde_json::to_string);
    let lines: Vec<_> = lines.try_collect().map_err(|e| failed(file.display(), e))?;
    std::fs::write(file, lines.join("\n") + "\n").map_err(|e| failed(file.display(), e))
}

fn rows_file(out: &Path, name: &str) -> PathBuf {
    out.join(format!("{name}.rows.gz"))
}

/// Reads a package in a process of its own. An error if that cannot be started, not if the package is the reason.
fn read_apart(
    name: &str,
    dir: &Path,
    out: &Path,
    settings: &Settings,
) -> Result<Package, XtaskError> {
    let said = out.join(format!("{name}.stderr"));
    let answer = out.join(format!("{name}.json"));
    let program = std::env::current_exe().map_err(|e| failed("this program", e))?;
    let mut command = Command::new(program);
    command
        .arg("read-packages")
        .args(settings.is_full.then_some("--full"))
        .args(["--one", name])
        .args([dir, out])
        .env("RAYON_NUM_THREADS", settings.threads.to_string())
        .stdout(Stdio::null())
        .stderr(File::create(&said).map_err(|e| failed(said.display(), e))?);
    let end = watch(&mut command, settings)?;
    let state = match end.reason {
        Reason::Exit(status) if status.success() => {
            let text = std::fs::read_to_string(&answer).map_err(|e| failed(answer.display(), e))?;
            let package = serde_json::from_str(&text).map_err(|e| failed(answer.display(), e))?;
            for file in [&said, &answer] {
                std::fs::remove_file(file).map_err(|e| failed(file.display(), e))?;
            }
            return Ok(package);
        }
        Reason::Exit(status) => {
            let text = std::fs::read(&said).map_err(|e| failed(said.display(), e))?;
            State::Crashed(crash(status, &String::from_utf8_lossy(&text)))
        }
        Reason::Limit => State::Unfinished,
        Reason::Memory => State::TooLarge,
    };
    // Rows that are not whole would look like rows that are gone
    let _ = std::fs::remove_file(rows_file(out, name));
    let _ = std::fs::remove_file(answer);
    Ok(Package {
        name: name.to_string(),
        state,
        ms: end.time.as_millis() as u64,
        mb: end.mb,
    })
}

enum Reason {
    Exit(ExitStatus),
    Limit,
    Memory,
}

struct End {
    reason: Reason,
    time: Duration,
    mb: u64,
}

/// Runs a program until it ends, or ends it at a limit.
fn watch(command: &mut Command, settings: &Settings) -> Result<End, XtaskError> {
    let start = Instant::now();
    let mut child = command.spawn().map_err(|e| failed("a process", e))?;
    let mut mb = 0;
    let reason = loop {
        if let Some(status) = child.try_wait().map_err(|e| failed("a process", e))? {
            break Reason::Exit(status);
        }
        mb = most_memory(&child.id().to_string()).unwrap_or(mb);
        let is_late = start.elapsed() >= Duration::from_secs(settings.seconds);
        if is_late || mb > settings.memory {
            // An error here means that it has just ended
            let _ = child.kill();
            child.wait().map_err(|e| failed("a process", e))?;
            break if is_late {
                Reason::Limit
            } else {
                Reason::Memory
            };
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    Ok(End {
        reason,
        time: start.elapsed(),
        mb,
    })
}

/// The most memory that a process has had, in MB. Only Linux tells.
fn most_memory(process: &str) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{process}/status")).ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?;
    let kb: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kb / 1024)
}

/// The message of a panic, or what else is known.
fn crash(status: ExitStatus, said: &str) -> String {
    let mut lines = said
        .lines()
        .skip_while(|line| !line.contains("panicked at"));
    let panic = lines.by_ref().take(4).join(" ");
    match panic.is_empty() {
        true => {
            let last = said.lines().rev().find(|line| !line.trim().is_empty());
            format!("{status}. {}", last.unwrap_or_default())
        }
        false => one_line(&panic),
    }
}

fn one_line(text: &str) -> String {
    let words = text.split_whitespace().join(" ");
    words.chars().take(1000).collect()
}

/// The work of the process for one package: writes its rows and what came out to the folder.
fn read_one(name: &str, dir: &Path, out: &Path, is_full: bool) -> Result<(), XtaskError> {
    let start = Instant::now();
    let read = read_and_store(dir);
    let ms = start.elapsed().as_millis() as u64;
    let mb = most_memory("self").unwrap_or(0);
    let state = match read {
        Ok((db, left_out)) => {
            let rows = rows::write(&db, &left_out, dir, &rows_file(out, name), is_full)?;
            State::Stored { rows }
        }
        Err(error) => State::Refused(one_line(&error)),
    };
    let name = name.to_string();
    let answer = out.join(format!("{name}.json"));
    let package = Package {
        name,
        state,
        ms,
        mb,
    };
    write_json(&answer, [&package])
}

/// As the app does it. Also tells what is left out of the package. Of a workspace, all members are stored together.
fn read_and_store(dir: &Path) -> Result<(Database, Vec<String>), String> {
    let known = crate::std_record::known_packages().map_err(|e| e.to_string())?;
    let db = Database::init_with_schema().map_err(|e| e.to_string())?;
    let changes = if is_workspace(dir) {
        let config = ParseWorkspaceConfig::default();
        let parsed =
            parse_workspace_with_packages(dir, &config, known).map_err(|e| e.to_string())?;
        db.store_workspace(parsed).map_err(|e| e.to_string())?
    } else {
        let mut output =
            syn_parser::parse_crate_with_packages(dir, known).map_err(|e| e.to_string())?;
        let graph = output.extract_merged_graph().ok_or("no graph")?;
        let trees = output.extract_module_trees();
        vec![db.store_crate(graph, &trees).map_err(|e| e.to_string())?]
    };
    let left_out = changes.iter().flat_map(left_out_of).collect();
    Ok((db, left_out))
}

/// Whether the folder has members and is no package itself.
fn is_workspace(dir: &Path) -> bool {
    let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).ok();
    let manifest = manifest.and_then(|text| toml::from_str::<toml::Table>(&text).ok());
    manifest.is_some_and(|own| own.contains_key("workspace") && !own.contains_key("package"))
}

fn left_out_of(change: &CrateChange) -> Vec<String> {
    let targets = change.skipped_targets.iter();
    let targets =
        targets.map(|target| format!("target {}: {}", target.root.display(), target.error));
    let script = change.build_script_problem.iter();
    let script = script.map(|problem| format!("build script: {problem}"));
    let files = change.unread_files.iter();
    let files = files.map(|file| format!("file {}: {}", file.path.display(), file.error));
    let unused = change.unused_files.iter();
    let unused = unused.map(|file| format!("file {}: {}", file.path.display(), file.error));
    targets.chain(script).chain(files).chain(unused).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end_of(script: &str, seconds: u64, memory: u64) -> (End, Duration) {
        let settings = Settings {
            jobs: 1,
            threads: 1,
            seconds,
            memory,
            is_debug: true,
            is_full: false,
        };
        let start = Instant::now();
        let end = watch(Command::new("sh").args(["-c", script]), &settings).expect("sh runs");
        (end, start.elapsed())
    }

    #[test]
    fn a_process_that_does_not_end_is_ended() {
        let (end, time) = end_of("exec sleep 100", 1, 1000);
        assert!(matches!(end.reason, Reason::Limit));
        assert!(time < Duration::from_secs(20), "{time:?}");
    }

    #[test]
    fn a_process_that_takes_too_much_memory_is_ended() {
        let (end, _) = end_of(
            "x=$(head -c 50000000 /dev/zero | tr '\\0' a); sleep 100",
            50,
            20,
        );
        assert!(matches!(end.reason, Reason::Memory));
    }

    #[test]
    fn a_crash_is_told_with_its_message() {
        let (end, _) = end_of("exit 101", 50, 1000);
        let Reason::Exit(status) = end.reason else {
            panic!("it ended by itself")
        };
        let said = "result is ok? | true\n\nthread 'main' panicked at a.rs:1:2:\nno such node\nnote: run with\n";
        let text = crash(status, said);
        assert_eq!(
            text,
            "thread 'main' panicked at a.rs:1:2: no such node note: run with"
        );

        let (end, _) = end_of("kill -SEGV $$", 50, 1000);
        let Reason::Exit(status) = end.reason else {
            panic!("it ended by itself")
        };
        let text = crash(status, "thread 'main' has overflowed its stack\n");
        assert!(
            text.contains("signal") && text.contains("overflowed"),
            "{text}"
        );
    }
}
