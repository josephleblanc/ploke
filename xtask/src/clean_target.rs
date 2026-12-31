//! `cargo xtask clean-target`: deletes from `target` what no build of ours uses any more, and keeps the rest, incremental
//! files too.
//!
//! Cargo keeps the output of each set of features, versions and settings that was ever built, and cannot delete only the old
//! ones (cargo#13136). What is in use, Cargo says itself: each of [`COMMANDS`] is started with a compiler that refuses to
//! work. Before Cargo compiles anything, it logs the folder of every unit, whether that has to be compiled again or not.
//! So this takes seconds, also right after an edit.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, SystemTime};

use crate::XtaskError;
use crate::compare_rustc::failed;

/// What we build again and again. All else is kept only for some hours.
const COMMANDS: [&str; 12] = [
    "test --no-run -p syn_parser",
    "test --no-run -p ploke-mbe",
    "test --no-run -p ploke-transform",
    "test --no-run -p ploke-db",
    "test --no-run -p ploke-embed",
    "test --no-run -p ploke-rag",
    "test --no-run -p ploke-llm",
    "test --no-run -p ploke-tui",
    "test --no-run -p xtask",
    "build -p xtask",
    "build -p ploke-tui",
    "check --workspace",
];
/// Only where something was built with `--release`.
const RELEASE: &str = "build --release -p xtask";
const HOURS: u64 = 3;
const LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];
/// Cargo has moved this module once.
const LOG: &str = "cargo::compiler::fingerprint=debug,cargo::core::compiler::fingerprint=debug";
const LOGGED: &str = "fingerprint at: ";
/// A file in `target` that only takes space. Cargo makes a folder for each unit before it says anything, and cannot when the disk
/// is full. So this goes first, and is made again at the end.
const RESERVE: (&str, usize) = ("clean-target.reserve", 50_000_000);
/// Set where this program stands in for the compiler.
const REFUSE: &str = "PLOKE_REFUSE_TO_COMPILE";
const USAGE: &str = "usage: cargo xtask clean-target [--dry-run] [--hours N] [--command <cargo arguments>]..\n\
    Works on the package or workspace of the current folder. Keeps what the usual commands use, or those that are given,\n\
    and what was built in the last N hours (3).";

/// If Cargo has started this program as the compiler: answers what it asks about the real one, and refuses to compile.
/// A script would do, but there is no place for one when the disk is full.
pub fn stand_in() -> Option<ExitCode> {
    env::var_os(REFUSE)?;
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--out-dir") {
        return Some(ExitCode::FAILURE);
    }
    let (compiler, args) = args.split_first()?;
    let status = Command::new(compiler).args(args).status();
    let answered = status.is_ok_and(|status| status.success());
    Some(if answered {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// A folder `build/<package>/<hash>`.
#[derive(Clone, PartialEq)]
struct Unit {
    folder: PathBuf,
    /// The names that it can have as a crate, as endings: `test-integration-test-mod` for `mod`.
    names: Vec<String>,
    started: Option<SystemTime>,
    written: SystemTime,
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    let (mut dry, mut hours, mut commands) = (false, HOURS, Vec::new());
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| failed(&arg, USAGE));
        match arg.as_str() {
            "--dry-run" => dry = true,
            "--hours" => hours = value()?.parse().map_err(|_| failed("--hours", USAGE))?,
            "--command" => commands.push(value()?),
            _ => return Err(failed(&arg, USAGE)),
        }
    }
    let target = target_folder()?;
    let profiles = profiles(&target)?;
    let reserve = target.join(RESERVE.0);
    if reserve.exists() {
        fs::remove_file(&reserve)?;
    }
    if commands.is_empty() {
        commands.extend(COMMANDS.map(str::to_string));
        if profiles.contains(&target.join("release")) {
            commands.push(RELEASE.to_string());
        }
    }
    let read = || -> Result<Vec<Unit>, XtaskError> {
        let units = profiles.iter().map(|profile| units(profile));
        Ok(units.collect::<Result<Vec<_>, _>>()?.concat())
    };
    // Read before the commands: Cargo sets the start of a unit also when the compiler then refuses.
    let held = lock(&profiles)?;
    let units = read()?;
    // Cargo needs the locks itself
    drop(held);
    let used = in_use(&target, &commands)?;
    let _locks = lock(&profiles)?;
    // What another build has made or changed in between stays
    let now = read()?;

    let since = SystemTime::now() - Duration::from_secs(hours * 3600);
    let (old, kept) = units.into_iter().partition::<Vec<_>, _>(|unit| {
        let new = unit.written.max(unit.started.unwrap_or(unit.written)) > since;
        !new && !used.contains(&unit.folder) && now.contains(unit)
    });
    let folders = old.into_iter().map(|unit| unit.folder).collect::<Vec<_>>();
    let mut sessions = Vec::new();
    for profile in &profiles {
        let units = kept.iter().filter(|unit| unit.folder.starts_with(profile));
        sessions.extend(old_sessions(profile, &units.collect::<Vec<_>>(), since)?);
    }
    let done = if dry { "would delete" } else { "deleted" };
    for (what, folders) in [("build", &folders), ("incremental", &sessions)] {
        let mut bytes = 0;
        for folder in folders {
            bytes += size(folder)?;
            if !dry {
                fs::remove_dir_all(folder)?;
            }
        }
        let (count, size) = (folders.len(), bytes / 1_000_000);
        println!("{done} {count} folders of {what}, {size} MB");
    }
    let programs = old_programs(&profiles, &folders, since)?;
    let mut bytes = 0;
    for program in &programs {
        bytes += fs::metadata(program)?.len();
        if !dry {
            fs::remove_file(program)?;
        }
    }
    println!(
        "{done} {} programs, {} MB",
        programs.len(),
        bytes / 1_000_000
    );
    println!("kept {} folders of build", kept.len());
    fs::write(reserve, vec![0; RESERVE.1])?;
    Ok(())
}

fn target_folder() -> Result<PathBuf, XtaskError> {
    let args = ["metadata", "--no-deps", "--format-version", "1"];
    let output = Command::new("cargo").args(args).output()?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        return Err(failed("cargo metadata", text.trim()));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let target = metadata["target_directory"].as_str();
    Ok(target
        .ok_or_else(|| failed("cargo metadata", "names no target folder"))?
        .into())
}

/// `target/debug` and the like.
fn profiles(target: &Path) -> Result<Vec<PathBuf>, XtaskError> {
    let mut found = folders(target)?;
    found.retain(|folder| folder.join("build").is_dir());
    Ok(found)
}

fn lock(profiles: &[PathBuf]) -> Result<Vec<File>, XtaskError> {
    let mut held = Vec::new();
    for path in profiles.iter().flat_map(|p| LOCKS.map(|name| p.join(name))) {
        let file = match File::open(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            file => file?,
        };
        match file.try_lock() {
            Ok(()) => held.push(file),
            Err(TryLockError::WouldBlock) => {
                let shown = path.display().to_string();
                return Err(failed(&shown, "Cargo is at work here. Nothing was deleted"));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Ok(held)
}

/// The folders of all units of the commands.
fn in_use(target: &Path, commands: &[String]) -> Result<BTreeSet<PathBuf>, XtaskError> {
    let program = env::current_exe()?;
    let mut used = BTreeSet::new();
    for command in commands {
        let mut cargo = Command::new("cargo");
        cargo.args(command.split_whitespace());
        let output = cargo
            .env("RUSTC_WRAPPER", &program)
            .env(REFUSE, "1")
            .env("CARGO_LOG", LOG)
            .output()?;
        let text = String::from_utf8_lossy(&output.stderr);
        let before = used.len();
        let logged = text.lines().filter_map(|line| line.split_once(LOGGED));
        let mut any = false;
        for (_, file) in logged {
            // `<folder of the unit>/fingerprint/<kind>`
            let folder = Path::new(file.trim()).ancestors().nth(2);
            let folder = folder.filter(|folder| folder.starts_with(target));
            used.insert(folder.ok_or_else(|| failed(file, "is no unit"))?.into());
            any = true;
        }
        if !any {
            let text = format!("says nothing about units, so nothing was deleted:\n{text}");
            return Err(failed(&format!("cargo {command}"), &text));
        }
        println!("cargo {command}: {} more folders", used.len() - before);
    }
    Ok(used)
}

fn units(profile: &Path) -> Result<Vec<Unit>, XtaskError> {
    let mut units = Vec::new();
    for package in folders(&profile.join("build"))? {
        for folder in folders(&package)? {
            let (mut names, mut started) = (Vec::new(), None);
            let mut written = fs::metadata(&folder)?.modified()?;
            for file in files(&folder)? {
                let time = fs::symlink_metadata(&file)?.modified()?;
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                if file.parent() != Some(&folder.join("fingerprint")) {
                    written = written.max(time);
                } else if name == "invoked.timestamp" {
                    started = Some(time);
                } else {
                    names.push(name.replace('-', "_"));
                }
            }
            units.push(Unit {
                folder,
                names,
                started,
                written,
            });
        }
    }
    Ok(units)
}

/// Finished programs and libraries in `target/debug` and `target/debug/examples` whose unit is deleted.
///
/// Cargo gives them this second name after the build, and gives it again when it is missing. As long as one name is left, the file
/// takes its space. So what has no name besides this one belongs to no unit any more.
fn old_programs(
    profiles: &[PathBuf],
    old: &[PathBuf],
    since: SystemTime,
) -> Result<Vec<PathBuf>, XtaskError> {
    // In a dry run the folders are still there, with a name for each file
    let mut going = BTreeMap::new();
    for folder in old.iter().filter(|folder| folder.exists()) {
        for file in files(folder)? {
            *going.entry(fs::symlink_metadata(file)?.ino()).or_insert(0) += 1;
        }
    }
    let own = env::current_exe()?;
    let mut found = Vec::new();
    for folder in profiles
        .iter()
        .flat_map(|it| [it.clone(), it.join("examples")])
    {
        if !folder.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&folder)? {
            let (path, about) = entry.and_then(|it| Ok((it.path(), it.metadata()?)))?;
            let library = path.extension().is_some_and(|ending| ending == "rlib");
            let built = about.is_file() && (library || about.mode() & 0o111 != 0);
            let left = about.nlink() - going.get(&about.ino()).copied().unwrap_or(0);
            if built && left == 1 && about.modified()? <= since && path != own {
                found.push(path);
            }
        }
    }
    Ok(found)
}

/// The folders of incremental files that belong to no unit that is kept.
///
/// rustc names them `<crate>-<hash>`, with a hash that says nothing to us (`rustc_incremental::persist::fs`). But the lock file
/// in it is made when the compiler starts, so between the start of the unit and its last output.
fn old_sessions(
    profile: &Path,
    kept: &[&Unit],
    since: SystemTime,
) -> Result<Vec<PathBuf>, XtaskError> {
    let mut all = Vec::new();
    let folder = profile.join("incremental");
    for session in if folder.is_dir() {
        folders(&folder)?
    } else {
        Vec::new()
    } {
        let mut started = fs::metadata(&session)?.modified()?;
        for entry in fs::read_dir(&session)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ending| ending == "lock") {
                started = fs::metadata(path)?.modified()?;
            }
        }
        let name = session.file_name().unwrap_or_default().to_string_lossy();
        let name = name.rsplit_once('-').map(|(name, _)| name.to_string());
        all.push((session, name.unwrap_or_default(), started));
    }
    let mut used = BTreeSet::new();
    for unit in kept {
        let named = |name: &str| unit.names.iter().any(|unit| unit.ends_with(name));
        let named = all.iter().filter(|(_, name, _)| named(name));
        let named = named.collect::<Vec<_>>();
        let made = |time: SystemTime| {
            unit.started.is_some_and(|started| started <= time) && time <= unit.written
        };
        let made = named.iter().filter(|(_, _, started)| made(*started));
        let made = made.map(|(session, _, _)| session.clone());
        let made = made.collect::<Vec<_>>();
        // The last run may have ended with an error. Then it is not known which one is of this unit
        if made.is_empty() {
            used.extend(named.into_iter().map(|(session, _, _)| session.clone()));
        }
        used.extend(made);
    }
    let old = all
        .into_iter()
        .filter(|(session, _, started)| *started < since && !used.contains(session));
    Ok(old.map(|(session, _, _)| session).collect())
}

fn folders(folder: &Path) -> Result<Vec<PathBuf>, XtaskError> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// All files below the folder.
fn files(folder: &Path) -> Result<Vec<PathBuf>, XtaskError> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            found.extend(files(&entry.path())?);
        } else {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// Without files that have another name elsewhere, such as `target/debug/xtask`: deleting one name frees nothing.
fn size(folder: &Path) -> Result<u64, XtaskError> {
    let mut bytes = 0;
    for file in files(folder)? {
        let about = fs::symlink_metadata(file)?;
        bytes += if about.nlink() == 1 { about.len() } else { 0 };
    }
    Ok(bytes)
}
