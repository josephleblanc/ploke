//! `cargo xtask check-reach`: what can each piece of code reach, and how much of that is known.
//!
//! Measures how far ploke is from a deny list for a program that changes its own code. It blocks nothing, and its lists are
//! provisional. How it is computed is in `docs/active/agents/2026-12-27_project-survey/design-check-reach.md`.

mod zz;
mod against;
mod facts;
mod limits;
mod lists;
pub(crate) mod mir;
mod programs;
mod report;
mod source;
mod spread;
mod stored;
mod unread_features;

use std::path::{Path, PathBuf};
use std::time::Instant;

use ploke_db::Database;
use serde_json::json;

use self::facts::Facts;
use self::lists::{Forbidden, Guard};
use self::report::Run;
use crate::XtaskError;
use crate::compare_rustc::failed;

const FORBIDDEN: &str = "xtask/reach/forbidden.txt";
const PROTECTED: &str = "xtask/reach/protected.txt";
const USAGE: &str = "Usage: cargo xtask check-reach [dir] [--json <file>] [--pieces <file>] [--against <file>] [--protected <file>] [--forbidden <file>]
       cargo xtask check-reach --programs [--ask-rustc]
       cargo xtask check-reach --mir <package>...
       cargo xtask check-reach --limits <package>...

  dir           a package or workspace, `.` if it is left out. Runs with no protected code, then with the list
  --json        writes all numbers, to compare two runs
  --pieces      writes one line for each function: its answer, the reasons, and the way to a forbidden function
  --against     compares each function with a file of an earlier run that --pieces wrote, and names those that changed
  --programs    runs the small programs with a known answer
  --ask-rustc   first lets rustc say again what the small programs run
  --mir         compares packages of this workspace with the calls that rustc sees
  --limits      counts how many functions of these packages each kind of work could settle at most";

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
    let forbidden = Forbidden::read(&asked.forbidden)?;
    let _ = lists::ZZ_FORBID.set(Forbidden::read(&asked.forbidden)?);
    let start = Instant::now();
    let db = index(&asked.dir)?;
    zz::load(&db, &asked.dir)?;
    let indexed = start.elapsed();
    let facts = stored::facts(&db)?;
    zz::sizes(&facts);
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
        "\nTime: index {:.1} s, facts {:.1} s, both answers and reports {:.1} s",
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
    if let Some(file) = &asked.against {
        let earlier = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
        let changes = against::changes(&earlier, &after.pieces())?;
        println!("\n==== Against {} ====\n\n{changes}", file.display());
    }
    if let Ok(file) = std::env::var("ZZ_GAPS") {
        let mut text = String::new();
        for piece in &after.facts.pieces {
            let gaps: &[facts::Gap] = match &piece.runs { ploke_core::Answer::All(_) => &[], ploke_core::Answer::AtLeast(more) => more.gaps() };
            for gap in gaps {
                if !matches!(gap.reason.key(), "name" | "not-in-graph" | "doubtful-link") || !piece.is_counted() { continue; }
                text += &format!("{}\t{:?}\t{}\t{}\t{}\t{}:{}\n", gap.reason.key(), piece.kind, piece.package, gap.name.replace(char::is_control, " "), piece.path, piece.file, gap.line);
            }
        }
        std::fs::write(&file, text).expect("written");
    }
    if let Some(file) = &asked.pieces {
        std::fs::write(file, after.pieces()).map_err(|e| failed(file.display(), e))?;
    }
    Ok(())
}

/// Reads a package or workspace into a new database.
fn index(dir: &Path) -> Result<Database, XtaskError> {
    let root = dir.canonicalize().map_err(|e| failed(dir.display(), e))?;
    let parsed = syn_parser::parse_workspace(&root, None).map_err(|e| failed(dir.display(), e))?;
    let db = Database::init_with_schema().map_err(|e| failed("the database", e))?;
    db.store_workspace(parsed)
        .map_err(|e| failed(dir.display(), e))?;
    Ok(db)
}

fn facts_of(dir: &Path) -> Result<Facts, XtaskError> {
    stored::facts(&index(dir)?)
}
