//! `cargo xtask check-reach`: what can each piece of code reach, and how much of that is known.
//!
//! Measures how far ploke is from a deny list for a program that changes its own code. It blocks nothing, and its lists are
//! provisional. How it is computed is in `docs/active/agents/2026-12-27_project-survey/design-check-reach.md`.

mod against;
mod binary;
mod builds;
mod c_names;
mod closures;
mod facts;
mod judge;
mod limits;
mod listed;
mod lists;
pub(crate) mod mir;
mod programs;
mod report;
mod source;
mod spread;
mod std_named;
mod stored;
mod times;
mod tree;
mod unread_features;
mod unsafety;

use std::path::{Path, PathBuf};
use std::time::Instant;

use tracing::info_span;

use ploke_db::Database;
use serde_json::json;
use syn_parser::{KnownPackages, ParseWorkspaceConfig, parse_workspace_with_packages};

use self::c_names::CNames;
use self::facts::Facts;
pub(crate) use self::lists::is_below;
use self::lists::{Forbidden, Guard};
use self::report::Run;
use self::stored::Trees;
pub use self::stored::crates_of;
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::scripts::Scripts;
use crate::std_record::{add_packages, known_packages};

const FORBIDDEN: &str = "xtask/reach/forbidden.txt";
const PROTECTED: &str = "xtask/reach/protected.txt";
const USAGE: &str = "Usage: cargo xtask check-reach [dir] [--json <file>] [--pieces <file>] [--against <file>] [--protected <file>] [--forbidden <file>]
       cargo xtask check-reach --programs [--ask-rustc] [<file>...]
       cargo xtask check-reach --mir <package>...
       cargo xtask check-reach --limits <package>...
       cargo xtask check-reach --binary [--drops | --bottom] <package>... | --programs

  dir           a package or workspace, `.` if it is left out. Runs with no protected code, then with the list
  --json        writes all numbers, to compare two runs
  --pieces      writes one line for each function: its answer, the reasons, and the way to a forbidden function
  --against     compares each function with a file of an earlier run that --pieces wrote, and names those that changed
  --programs    runs the small programs with a known answer, all or those of the named files (`unsafe` for `unsafe.txt`)
  --ask-rustc   first lets rustc say again what the small programs run
  --mir         compares packages of this workspace with the calls that rustc sees
  --limits      counts how many functions of these packages each kind of work could settle at most
  --binary      judges the answers by the machine code of the programs of these packages. Needs `objdump`
  --drops       lists instead what the `Drop` impls of outside packages reach there
  --bottom      lists instead the C functions and instructions below `std` that are reached without a line of the list";

struct Args {
    dir: PathBuf,
    json: Option<PathBuf>,
    pieces: Option<PathBuf>,
    against: Option<PathBuf>,
    protected: PathBuf,
    forbidden: PathBuf,
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    match args.first().map(String::as_str) {
        Some("--programs") => {
            return programs::run(&args[1..], &Forbidden::read(Path::new(FORBIDDEN))?);
        }
        Some("--limits") => {
            return limits::run(&args[1..], &Forbidden::read(Path::new(FORBIDDEN))?);
        }
        Some("--binary") => {
            return binary::run(&args[1..], &Forbidden::read(Path::new(FORBIDDEN))?);
        }
        Some("--mir") => return mir::run(&args[1..], &Forbidden::read(Path::new(FORBIDDEN))?),
        _ => {}
    }
    let mut asked = Args {
        dir: PathBuf::from("."),
        json: None,
        pieces: None,
        against: None,
        protected: PathBuf::from(PROTECTED),
        forbidden: PathBuf::from(FORBIDDEN),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut file = || {
            args.next()
                .map(PathBuf::from)
                .ok_or_else(|| failed(&arg, "a file is missing"))
        };
        match &arg[..] {
            "--json" => asked.json = Some(file()?),
            "--pieces" => asked.pieces = Some(file()?),
            "--against" => asked.against = Some(file()?),
            "--protected" => asked.protected = file()?,
            "--forbidden" => asked.forbidden = file()?,
            _ if arg.starts_with('-') => return Err(XtaskError::new(USAGE)),
            _ => asked.dir = PathBuf::from(arg),
        }
    }
    check(&asked)
}

fn check(asked: &Args) -> Result<(), XtaskError> {
    let times = times::Times::install();
    let found = match &times {
        None => check_with(asked),
        Some(times) => times.around(|| check_with(asked)),
    };
    if let Some(times) = times {
        times.report();
    }
    found
}

fn check_with(asked: &Args) -> Result<(), XtaskError> {
    let forbidden = Forbidden::read(&asked.forbidden)?;
    let start = Instant::now();
    let (db, trees, scripts) = info_span!("index").in_scope(|| {
        let known = info_span!("index/records: load").in_scope(known_packages)?;
        index_with(&asked.dir, &Default::default(), known)
    })?;
    let indexed = start.elapsed();
    let facts = info_span!("facts").in_scope(|| stored::facts(&db, &trees, &forbidden))?;
    let read = start.elapsed();
    let nothing = Guard::none(&facts);
    let guard = Guard::read(&asked.protected, &facts)?;
    let open = info_span!("walk/protected by nothing")
        .in_scope(|| spread::spread(&facts, &forbidden, &nothing));
    let closed = info_span!("walk/protected by the list")
        .in_scope(|| spread::spread(&facts, &forbidden, &guard));
    let before = Run {
        facts: &facts,
        forbidden: &forbidden,
        guard: &nothing,
        spread: &open,
    };
    let after = Run {
        facts: &facts,
        forbidden: &forbidden,
        guard: &guard,
        spread: &closed,
    };
    let _report = info_span!("report").entered();
    let missing = scripts.text(&asked.dir);
    if !missing.is_empty() {
        println!("{missing}");
    }
    let named = facts.c_names.text();
    if !named.is_empty() {
        println!("{named}");
    }
    println!("PROVISIONAL LISTS. This measures, and blocks nothing.");
    println!("\n==== Nothing is protected ====\n{}", before.text());
    println!(
        "\n==== With {} ({} lines) ====\n{}",
        asked.protected.display(),
        guard.lines,
        after.text()
    );
    let unread = unread_features::read(&db)?;
    println!("\n{}", unread_features::text(&unread));
    println!("\nThe list:\n{}", facts.list_notes.join("\n"));
    println!("\n==== What the list changes, in written code without tests ====\n");
    let difference = report::difference(&before, &after);
    for (old, new, count) in &difference {
        let sign = if old == new { "stays" } else { "becomes" };
        println!(
            "  {:<11} {sign:<8} {:<11} {count:>7}",
            old.label(),
            new.label()
        );
    }
    println!(
        "\nAll packages are read from their files in each run, and none from a stored graph.\n\
         Time: index {:.1} s, facts {:.1} s, both answers and reports {:.1} s",
        indexed.as_secs_f64(),
        (read - indexed).as_secs_f64(),
        (start.elapsed() - read).as_secs_f64()
    );
    if let Some(file) = &asked.json {
        let difference: Vec<_> = difference
            .iter()
            .map(|(old, new, count)| json!({ "before": old.label(), "after": new.label(), "count": count }))
            .collect();
        let all = json!({ "unprotected": before.json(), "protected": after.json(), "difference": difference, "unread_features": unread });
        let text = serde_json::to_string_pretty(&all).map_err(|e| failed(file.display(), e))?;
        std::fs::write(file, text + "\n").map_err(|e| failed(file.display(), e))?;
    }
    let pieces = format!("{}{}", scripts.line(), after.pieces());
    let earlier = asked.against.as_ref().map(|file| {
        let text = std::fs::read_to_string(file);
        text.map_err(|e| failed(file.display(), e))
    });
    let earlier = earlier.transpose()?;
    // Before the comparison, which can fail
    if let Some(file) = &asked.pieces {
        std::fs::write(file, &pieces).map_err(|e| failed(file.display(), e))?;
    }
    if let (Some(file), Some(earlier)) = (&asked.against, earlier) {
        let changes = against::changes(&earlier, &pieces)?;
        println!("\n==== Against {} ====\n\n{changes}", file.display());
    }
    Ok(())
}

/// Reads all packages of a package or workspace, each time, into a new database. Of code that was stored before, there would be
/// no tree.
///
/// `config`: which packages, and with which features besides those of the build.
fn index(dir: &Path, config: &ParseWorkspaceConfig) -> Result<(Database, Trees), XtaskError> {
    let known = info_span!("index/records: load").in_scope(known_packages)?;
    let (db, trees, _) = index_with(dir, config, known)?;
    Ok((db, trees))
}

fn index_with(
    dir: &Path,
    config: &ParseWorkspaceConfig,
    known: &KnownPackages,
) -> Result<(Database, Trees, Scripts), XtaskError> {
    let root = dir.canonicalize().map_err(|e| failed(dir.display(), e))?;
    let parse = || parse_workspace_with_packages(&root, config, known);
    let parsed = info_span!("index/parse").in_scope(parse);
    let mut parsed = parsed.map_err(|e| failed(dir.display(), e))?;
    let add = || add_packages(&mut parsed, known);
    info_span!("index/records: add to members").in_scope(add)?;
    let scripts = Scripts::of(&parsed, known.script_problems());
    let c_names =
        info_span!("index/names for the linker").in_scope(|| CNames::search(&parsed, known))?;
    let codes = stored::without_code(&mut parsed)?;
    let (trees, typed) =
        info_span!("index/read code").in_scope(|| stored::trees(&parsed, &codes, c_names))?;
    let db = info_span!("index/init database")
        .in_scope(Database::init_with_schema)
        .map_err(|e| failed("the database", e))?;
    info_span!("index/store")
        .in_scope(|| db.store_workspace_typed(parsed, typed))
        .map_err(|e| failed(dir.display(), e))?;
    Ok((db, trees, scripts))
}

fn facts_of(dir: &Path, forbidden: &Forbidden) -> Result<Facts, XtaskError> {
    let known = known_packages()?;
    facts_with(dir, forbidden, known)
}

/// The same, read with `known`: a test gives what `with-std` would.
fn facts_with(
    dir: &Path,
    forbidden: &Forbidden,
    known: &KnownPackages,
) -> Result<Facts, XtaskError> {
    let (db, trees, _) = index_with(dir, &Default::default(), known)?;
    stored::facts(&db, &trees, forbidden)
}
