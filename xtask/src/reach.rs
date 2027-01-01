//! `cargo xtask check-reach`: what can each piece of code reach, and how much of that is known.
//!
//! Measures how far ploke is from a deny list for a program that changes its own code. It blocks nothing, and its lists are
//! provisional. How it is computed is in `docs/active/agents/2026-12-27_project-survey/design-check-reach.md`.

mod against;
mod binary;
mod builds;
mod closures;
mod facts;
mod limits;
mod listed;
mod lists;
pub(crate) mod mir;
mod programs;
mod report;
mod source;
mod spread;
mod stored;
mod tree;
mod unread_features;

use std::path::{Path, PathBuf};
use std::time::Instant;

use ploke_db::Database;
use serde_json::json;
use syn_parser::{ParseWorkspaceConfig, parse_workspace_with_packages};

use self::facts::{By, Facts};
use self::lists::{Forbidden, Guard};
use self::report::Run;
use self::stored::Trees;
pub use self::stored::crates_of;
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::std_record::{add_packages, known_packages};

const FORBIDDEN: &str = "xtask/reach/forbidden.txt";
const PROTECTED: &str = "xtask/reach/protected.txt";
const USAGE: &str = "Usage: cargo xtask check-reach [dir] [--json <file>] [--pieces <file>] [--against <file>] [--protected <file>] [--forbidden <file>]
       cargo xtask check-reach --programs [--by-types] [--ask-rustc]
       cargo xtask check-reach --mir [--by-types] <package>...
       cargo xtask check-reach --limits <package>...
       cargo xtask check-reach --binary [--drops | --bottom] <package>... | --programs

  dir           a package or workspace, `.` if it is left out. Runs with no protected code, then with the list
  --json        writes all numbers, to compare two runs
  --pieces      writes one line for each function: its answer, the reasons, and the way to a forbidden function
  --against     compares each function with a file of an earlier run that --pieces wrote, and names those that changed
  --by-types    takes the stored answers for methods, operators, conversions and drops, in place of the rules for the text
  --both        as --by-types, and compares each function with what the rules for the text say
  --programs    runs the small programs with a known answer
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
    by: By,
    /// Whether the answers of the other way are compared as well.
    both: bool,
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
        by: By::Text,
        both: false,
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
            "--by-types" => asked.by = By::Types,
            "--both" => (asked.by, asked.both) = (By::Types, true),
            "--protected" => asked.protected = file()?,
            "--forbidden" => asked.forbidden = file()?,
            _ if arg.starts_with('-') => return Err(XtaskError::new(USAGE)),
            _ => asked.dir = PathBuf::from(arg),
        }
    }
    check(&asked)
}

fn check(asked: &Args) -> Result<(), XtaskError> {
    let forbidden = Forbidden::read(&asked.forbidden)?;
    let start = Instant::now();
    let (db, trees) = index(&asked.dir, &Default::default())?;
    let indexed = start.elapsed();
    let facts = stored::facts(&db, &trees, &forbidden, asked.by)?;
    let read = start.elapsed();
    let nothing = Guard::none(&facts);
    let guard = Guard::read(&asked.protected, &facts)?;
    let open = spread::spread(&facts, &forbidden, &nothing);
    let closed = spread::spread(&facts, &forbidden, &guard);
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
    if asked.both {
        let other = stored::facts(&db, &trees, &forbidden, By::Text)?;
        let guard = Guard::read(&asked.protected, &other)?;
        let spread = spread::spread(&other, &forbidden, &guard);
        let other = Run {
            facts: &other,
            forbidden: &forbidden,
            guard: &guard,
            spread: &spread,
        };
        let changes = against::changes(&other.pieces(), &after.pieces())?;
        println!("\n==== Against the rules for the text ====\n\n{changes}");
    }
    if let Some(file) = &asked.against {
        let earlier = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
        let changes = against::changes(&earlier, &after.pieces())?;
        println!("\n==== Against {} ====\n\n{changes}", file.display());
    }
    if let Some(file) = &asked.pieces {
        std::fs::write(file, after.pieces()).map_err(|e| failed(file.display(), e))?;
    }
    Ok(())
}

/// Reads all packages of a package or workspace, each time, into a new database. Of code that was stored before, there would be
/// no tree.
///
/// `config`: which packages, and with which features besides those of the build.
fn index(dir: &Path, config: &ParseWorkspaceConfig) -> Result<(Database, Trees), XtaskError> {
    let root = dir.canonicalize().map_err(|e| failed(dir.display(), e))?;
    let known = known_packages()?;
    let parsed = parse_workspace_with_packages(&root, config, known);
    let mut parsed = parsed.map_err(|e| failed(dir.display(), e))?;
    add_packages(&mut parsed)?;
    let trees = stored::trees(&parsed)?;
    let db = Database::init_with_schema().map_err(|e| failed("the database", e))?;
    db.store_workspace(parsed)
        .map_err(|e| failed(dir.display(), e))?;
    Ok((db, trees))
}

fn facts_of(dir: &Path, forbidden: &Forbidden, by: By) -> Result<Facts, XtaskError> {
    let (db, trees) = index(dir, &Default::default())?;
    stored::facts(&db, &trees, forbidden, by)
}
