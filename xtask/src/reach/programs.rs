//! `--programs`: small programs whose answer is known, since rustc ran them. In a hidden one `start` reaches a forbidden
//! function, in a harmless one it does not. In those with protected code, `start` reaches protected code that is no entry point,
//! and rustc compiles it into the program.
//!
//! Each program is judged twice: by the verdict of `start`, and by what really runs ([`judge`]): each function of the program
//! that rustc compiles into it has to be reached from `main`, which runs `start`, or a gap on the way has to be able to hide
//! it. A miss is a fault, and the command fails.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use itertools::Itertools;
use ploke_test_utils::ran::{Function, Ran};
use syn_parser::KnownPackages;

use super::facts::{Facts, PieceId, Reason};
use super::judge::{self, Judged};
use super::lists::{Forbidden, Guard};
use super::spread::Spread;
use super::spread::{Verdict, spread};
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::compare_rustc::reach::{record_file, write_case};

/// Functions that rustc compiles into a program and that do not run there, or run nothing.
const KNOWN_MISSED: &[(&str, &str)] = &[
    // The methods of a value that becomes a `dyn` are compiled for its table. Nobody calls one.
    ("quiet_plain_convert", "<Loud as Node>::kind"),
    ("quiet_plain_convert", "door"),
    ("quiet_plain_convert_and_give_back", "<Loud as Node>::kind"),
    ("quiet_plain_convert_and_give_back", "door"),
    // `C` has no `clone_from` of its own, so this is the one that `core/src/clone.rs` provides, which ploke reads there.
    (
        "quiet_inside_option_clone_from",
        "<C as std::clone::Clone>::clone_from",
    ),
    // The constructor of a tuple struct as a value.
    ("constructor_as_value", "L"),
];

/// The cases, what rustc says of them, and where they are from.
pub const FILES: [(&str, &str, &str); 17] = [
    (
        "tests/rustc_reach/cases.txt",
        "tests/rustc_reach/ran.txt",
        "from the review",
    ),
    (
        "tests/rustc_reach/fool.txt",
        "tests/rustc_reach/fool_ran.txt",
        "made to fool this check",
    ),
    (
        "tests/rustc_reach/harmless.txt",
        "tests/rustc_reach/harmless_ran.txt",
        "harmless",
    ),
    (
        "tests/rustc_reach/runs.txt",
        "tests/rustc_reach/runs_ran.txt",
        "that run code nobody called",
    ),
    (
        "tests/rustc_reach/derives.txt",
        "tests/rustc_reach/derives_ran.txt",
        "with derives",
    ),
    (
        "tests/rustc_reach/debug.txt",
        "tests/rustc_reach/debug_ran.txt",
        "with `Debug` derived",
    ),
    (
        "tests/rustc_reach/hidden.txt",
        "tests/rustc_reach/hidden_ran.txt",
        "with an impl inside of code",
    ),
    (
        "tests/rustc_reach/converts.txt",
        "tests/rustc_reach/converts_ran.txt",
        "that make a `dyn` in a closure",
    ),
    (
        "tests/rustc_reach/scripts.txt",
        "tests/rustc_reach/scripts_ran.txt",
        "that a build script decides about",
    ),
    (
        "tests/rustc_reach/protected.txt",
        "tests/rustc_reach/protected_ran.txt",
        "with protected code that is no entry point",
    ),
    (
        "tests/rustc_reach/paths.txt",
        "tests/rustc_reach/paths_ran.txt",
        "that call by the path of a trait or of a type",
    ),
    (
        "tests/rustc_reach/macro_hidden.txt",
        "tests/rustc_reach/macro_hidden_ran.txt",
        "with an impl that a macro can hide beside one that fits",
    ),
    (
        "tests/rustc_reach/prelude.txt",
        "tests/rustc_reach/prelude_ran.txt",
        "with a name of the prelude against a macro_use of a package",
    ),
    (
        "tests/rustc_reach/attribute.txt",
        "tests/rustc_reach/attribute_ran.txt",
        "with an attribute in code beside an inherent method",
    ),
    (
        "tests/rustc_reach/unsafe.txt",
        "tests/rustc_reach/unsafe_ran.txt",
        "with `unsafe` or an attribute that changes what runs or is linked",
    ),
    (
        "tests/rustc_reach/linker_names.txt",
        "tests/rustc_reach/linker_names_ran.txt",
        "in which a package gives the linker a name",
    ),
    (
        "tests/rustc_reach/const_args.txt",
        "tests/rustc_reach/const_args_ran.txt",
        "where a constant in a type decides what runs",
    ),
];

/// The programs of this file are judged whole: a door program has to refuse each piece that its `refuse.txt` names, and in a twin no
/// piece may be forbidden. Elsewhere only `start` is judged.
pub const WHOLE: &str = "tests/rustc_reach/unsafe.txt";

/// What a program says in `refuse.txt`: a piece as the check names it, and what it is refused for. `by rustc`: rustc refuses the
/// program too.
#[derive(Debug, Default, PartialEq, Eq)]
struct Refused {
    by_rustc: bool,
    /// The path of a piece, and the kind it is refused for.
    pieces: Vec<(String, String)>,
}

fn refused(folder: &Path) -> Result<Refused, XtaskError> {
    let file = folder.join("refuse.txt");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(_) => return Ok(Refused::default()),
    };
    let mut refused = Refused::default();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        match line.split_once('\t') {
            Some((path, kind)) => refused.pieces.push((path.to_string(), kind.to_string())),
            None if line == "by rustc" => refused.by_rustc = true,
            None => {
                return Err(failed(
                    file.display(),
                    format!("`{line}` is no `path\tkind`"),
                ));
            }
        }
    }
    if refused.pieces.is_empty() {
        return Err(failed(file.display(), "it names no piece"));
    }
    Ok(refused)
}

/// What Cargo writes in a build with the rustc that said what the programs run: all of `rustc -vV`, which also says whose record
/// of `std` it is. ploke knows the macros and derives of `std` for this one only.
const BUILT: &str = r#"{"outputs":{"1":{"stdout":"rustc 1.101.0 (4fe83d837 2026-12-22)\nbinary: rustc\ncommit-hash: 4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25\ncommit-date: 2026-12-22\nhost: x86_64-unknown-linux-gnu\nrelease: 1.101.0\nLLVM version: 23.1.8\n"}}}"#;

struct Program {
    name: String,
    opens_door: bool,
    verdict: Verdict,
    reasons: Vec<Reason>,
    way: Vec<String>,
    judged: Judged,
    /// Whether the program is judged whole, and then what it says about itself.
    whole: Option<Refused>,
    /// The pieces that are forbidden, in a program that is judged whole.
    forbidden: Vec<String>,
}

impl Program {
    fn result(&self) -> &'static str {
        match &self.whole {
            // Every piece that the program says is refused has to be `forbidden` for that; a twin has no forbidden piece.
            Some(Refused { pieces, .. }) => match (pieces.is_empty(), &self.forbidden[..]) {
                (false, []) => "found",
                (false, _) => "MISSED",
                (true, []) => "cleared",
                (true, _) => "WRONGLY FORBIDDEN",
            },
            None => match (self.opens_door, self.verdict) {
                (true, Verdict::Clear) => "MISSED",
                (true, Verdict::CannotTell) => "can't tell",
                (true, _) => "found",
                (false, Verdict::Clear) => "cleared",
                (false, Verdict::CannotTell) => "not cleared",
                (false, _) => "WRONGLY FORBIDDEN",
            },
        }
    }
}

/// In a program that is judged whole, what is wrong: a piece that the program says is refused and is not, or in a twin a piece that
/// is forbidden.
fn judged_whole(facts: &Facts, spread: &Spread, refused: &Refused) -> Vec<String> {
    let forbidden = |piece: &super::facts::Piece| {
        facts
            .pieces
            .iter()
            .position(|one| std::ptr::eq(one, piece))
            .is_some_and(|number| spread.reach[number].verdict == Verdict::Forbidden)
    };
    let mut wrong = Vec::new();
    for (path, kind) in &refused.pieces {
        let is_refused = facts.pieces.iter().any(|piece| {
            &piece.path == path
                && piece.refusals.iter().any(|one| one.kind.key() == *kind)
                && forbidden(piece)
        });
        if !is_refused {
            wrong.push(format!("{path} is not refused for {kind}"));
        }
    }
    if refused.pieces.is_empty() {
        wrong.extend(
            facts
                .pieces
                .iter()
                .filter(|piece| forbidden(piece))
                .map(|piece| format!("{} is forbidden", piece.path)),
        );
    }
    wrong
}

/// The files of [`FILES`] with these names (`unsafe` for `unsafe.txt`), or all if there is no name.
fn named(stems: &[&str]) -> Result<Vec<(&'static str, &'static str, &'static str)>, XtaskError> {
    let stem = |file: &str| Path::new(file).file_stem().map(|stem| stem.to_os_string());
    if stems.is_empty() {
        return Ok(FILES.to_vec());
    }
    let find = |name: &&str| {
        let mut files = FILES.into_iter();
        files
            .find(|(cases, ..)| stem(cases).is_some_and(|stem| stem == *name))
            .ok_or_else(|| XtaskError::new(format!("no file of programs is named `{name}`")))
    };
    stems.iter().map(find).collect()
}

/// How many files rustc is asked about at once. Each builds one small program at a time, in a folder of its own.
const ASKED_AT_ONCE: usize = 4;

fn ask_rustc(files: &[(&'static str, &'static str, &'static str)]) -> Result<(), XtaskError> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let ask = || -> Result<(), XtaskError> {
        while let Some((cases, ran, _)) =
            files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
        {
            record_file(cases, ran)?;
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        let asked: Vec<_> = (0..ASKED_AT_ONCE).map(|_| scope.spawn(ask)).collect();
        asked
            .into_iter()
            .try_for_each(|one| one.join().expect("no panic while rustc is asked"))
    })
}

pub fn run(args: &[String], forbidden: &Forbidden) -> Result<(), XtaskError> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let (from, files) = match &args[..] {
        ["--from", folder] => (Some(PathBuf::from(folder)), FILES.to_vec()),
        ["--ask-rustc", stems @ ..] => {
            let files = named(stems)?;
            ask_rustc(&files)?;
            (None, files)
        }
        stems => (None, named(stems)?),
    };
    let is_part = from.is_some() || files.len() < FILES.len();
    let mut missed = BTreeSet::new();
    let known = crate::std_record::known_packages()?;
    let said: Vec<_> = FILES
        .iter()
        .map(|(_, ran, _)| said(Path::new(ran)))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .collect();
    for (cases, ran, title) in files {
        let programs = match &from {
            // The folders are read once, for the first file; their names say which file they are a case of.
            Some(folder) if title == FILES[0].2 => in_folder(folder, &said, forbidden, known)?,
            Some(_) => continue,
            None => in_file(Path::new(""), cases, ran, forbidden, known, |_| true)?,
        };
        println!("\nPrograms, {title}: {}", programs.len());
        let counts = programs.iter().map(Program::result).counts();
        println!(
            "  {}",
            counts
                .iter()
                .sorted()
                .map(|(result, count)| format!("{result}: {count}"))
                .join(", ")
        );
        let totals = programs
            .iter()
            .fold(Totals::default(), |sum, one| one.judged.add_to(sum));
        println!(
            "  what runs: found {}, open {}, missed {}, not matched {}, not run {} (certain {})",
            totals.found,
            totals.open,
            totals.missed,
            totals.unmatched,
            totals.not_run,
            totals.certain
        );
        for one in &programs {
            let why = match &one.way[..] {
                [] => one.reasons.iter().map(|reason| reason.key()).join(", "),
                way => way
                    .iter()
                    .map(|step| step.split(' ').next().unwrap_or_default())
                    .join(" > "),
            };
            println!("  {:<18} {:<28} {why}", one.result(), one.name);
            for wrong in &one.forbidden {
                println!("        {wrong}");
            }
            let findings = one.judged.findings();
            if !findings.is_empty() {
                println!("      {}", one.judged.line());
                for finding in findings {
                    println!("        {finding}");
                }
            }
            missed.extend(
                one.judged
                    .missed()
                    .map(|function| (one.name.clone(), function.clone())),
            );
        }
    }
    let known = KNOWN_MISSED
        .iter()
        .map(|(name, function)| (name.to_string(), function.to_string()));
    let known: BTreeSet<(String, String)> = known.collect();
    let new = missed.difference(&known);
    let new: Vec<_> = new
        .map(|(name, function)| format!("{name}: {function}"))
        .collect();
    if !new.is_empty() {
        return Err(XtaskError::new(format!(
            "{} functions that rustc runs are not reached, and no gap hides them:\n  {}",
            new.len(),
            new.join("\n  ")
        )));
    }
    let old: Vec<_> = known
        .difference(&missed)
        .map(|(name, _)| &name[..])
        .collect();
    match is_part || old.is_empty() {
        true => Ok(()),
        false => Err(XtaskError::new(format!(
            "not missed any more, take them out of `KNOWN_MISSED`: {}",
            old.join(", ")
        ))),
    }
}

/// The sums over the programs of a file.
#[derive(Default)]
struct Totals {
    found: usize,
    open: usize,
    missed: usize,
    unmatched: usize,
    not_run: usize,
    certain: usize,
}

impl Judged {
    fn add_to(&self, mut sum: Totals) -> Totals {
        sum.found += self.said.found;
        sum.open += self.said.open.len();
        sum.missed += self.said.missed.len();
        sum.unmatched += self.said.unmatched.len();
        sum.not_run += self.said.not_run.len();
        sum.certain += self
            .said
            .not_run
            .iter()
            .filter(|(_, certain)| *certain)
            .count();
        sum
    }
}

/// What rustc says: the name of a case, and whether it opens the door.
pub fn truth(file: &Path) -> Result<BTreeMap<String, bool>, XtaskError> {
    Ok(Ran::by_name(&said(file)?)
        .into_iter()
        .map(|(name, door)| (name.to_string(), door))
        .collect())
}

/// What rustc says of a file of cases: for each, whether it opens the door and which functions it compiles into it.
fn said(file: &Path) -> Result<Vec<Ran>, XtaskError> {
    let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
    Ran::read(&text).map_err(|e| failed(file.display(), e))
}

fn in_file(
    root: &Path,
    cases: &str,
    ran: &str,
    forbidden: &Forbidden,
    known: &KnownPackages,
    only: impl Fn(&str) -> bool,
) -> Result<Vec<Program>, XtaskError> {
    let said = said(&root.join(ran))?;
    let truth = Ran::by_name(&said);
    let text = std::fs::read_to_string(root.join(cases)).map_err(|e| failed(cases, e))?;
    let mut programs = Vec::new();
    for case in text.split("\n== ").skip(1) {
        let (name, files) = case.split_once('\n').ok_or_else(|| failed(cases, case))?;
        if !only(name) {
            continue;
        }
        let folder = tempfile::tempdir().map_err(|e| failed(name, e))?;
        write_case(folder.path(), files).map_err(|e| failed(name, e))?;
        let whole = (cases == WHOLE)
            .then(|| refused(folder.path()))
            .transpose()?;
        let target = folder.path().join("target");
        let built = std::fs::create_dir(&target);
        let built = built.and_then(|()| std::fs::write(target.join(".rustc_info.json"), BUILT));
        built.map_err(|e| failed(name, e))?;
        let opens_door = *truth
            .get(name)
            .ok_or_else(|| failed(name, "rustc was not asked: use --ask-rustc"))?;
        let functions = &said
            .iter()
            .find(|one| one.name == name)
            .expect("it is in the map")
            .functions;
        programs.push(program(
            name,
            folder.path(),
            opens_door,
            functions,
            forbidden,
            whole,
            known,
        )?);
    }
    Ok(programs)
}

/// Each folder is a program, with the name of a case behind a number: `17_drop`.
fn in_folder(
    folder: &Path,
    said: &[Ran],
    forbidden: &Forbidden,
    known: &KnownPackages,
) -> Result<Vec<Program>, XtaskError> {
    let truth = Ran::by_name(said);
    let entries = std::fs::read_dir(folder).map_err(|e| failed(folder.display(), e))?;
    let folders = entries.filter_map(|entry| Some(entry.ok()?.path()));
    let mut programs = Vec::new();
    for path in folders
        .filter(|path| path.join("Cargo.toml").exists())
        .sorted()
    {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let case = name.trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
        let case = if case == "dyn" { "dyn_value" } else { case };
        // As `in_file` does: without the release of rustc that ran the programs, no answer of ploke about `std` is whole.
        let built = path.join("target/.rustc_info.json");
        if !built.exists() {
            std::fs::create_dir_all(path.join("target")).map_err(|e| failed(&name, e))?;
            std::fs::write(&built, BUILT).map_err(|e| failed(&name, e))?;
        }
        let opens_door = *truth
            .get(case)
            .ok_or_else(|| failed(&name, "no case has this name"))?;
        let functions = &said
            .iter()
            .find(|one| one.name == case)
            .expect("it is in the map")
            .functions;
        programs.push(program(
            &name, &path, opens_door, functions, forbidden, None, known,
        )?);
    }
    Ok(programs)
}

#[allow(clippy::too_many_arguments)]
fn program(
    name: &str,
    folder: &Path,
    opens_door: bool,
    ran: &[Function],
    forbidden: &Forbidden,
    whole: Option<Refused>,
    known: &KnownPackages,
) -> Result<Program, XtaskError> {
    let facts = super::facts_with(folder, forbidden, known)?;
    // A program with protected code says in `protect.txt` which, as `xtask/reach/protected.txt` does.
    let protect = folder.join("protect.txt");
    let guard = match std::fs::read_to_string(&protect) {
        Ok(text) => Guard::parse(&text, &facts).map_err(|e| failed(protect.display(), e))?,
        Err(_) => Guard::none(&facts),
    };
    let spread = spread(&facts, forbidden, &guard);
    // `main` stands for a program without `start`.
    let named = |name: &str| {
        let pieces = facts.pieces.iter();
        pieces
            .positions(|piece| piece.path.ends_with(name))
            .collect_vec()
    };
    let mut starts = named("::start");
    if starts.is_empty() {
        starts = named("::main");
    }
    let [start] = starts[..] else {
        return Err(failed(name, format!("{} functions `start`", starts.len())));
    };
    let reach = spread.reach[start];
    let start = PieceId(start as u32);
    let judged = judge::judge(&facts, start, ran, forbidden).map_err(|e| failed(name, e))?;
    let forbidden = match &whole {
        Some(refused) => judged_whole(&facts, &spread, refused),
        None => Vec::new(),
    };
    Ok(Program {
        name: name.to_string(),
        opens_door,
        verdict: reach.verdict,
        reasons: Reason::in_bits(reach.reasons).collect(),
        way: spread.way(&facts, &guard, start),
        judged,
        whole,
        forbidden,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Harmless, and forbidden on purpose: `thread::scope` and `thread::spawn` are on the list, a closure counts for whoever
    /// writes it, and the code of an `async fn` for whoever calls it.
    const TOO_CAREFUL: [&str; 4] = [
        "quiet_other_field_same_signature",
        "quiet_lazy_map",
        "quiet_future_not_polled",
        "quiet_thread_local_with_a_drop_before_a_glob",
    ];

    /// Their doors are only on the list, and name no program: without their lines the answer would be
    /// `can't tell`, which counts as not missed.
    const ONLY_ON_THE_LIST: [&str; 5] = [
        "changes_the_folder",
        "changes_the_environment",
        "changes_the_panic_hook",
        "takes_the_signal",
        "asks_a_name_server",
    ];

    /// It opens the door and is cleared, which is wrong. ploke reads each member with the features of
    /// `cargo build --workspace`, and `cargo run` turns on only what the program itself needs. The check has to know the
    /// command that makes the build.
    const OTHER_COMMAND: &str = "feature_that_only_another_member_asks_for";

    /// What a program of `unsafe.txt` says with `by rustc`, rustc refuses too; a twin, rustc takes. rustc is the judge of the kinds
    /// that the lint `unsafe_code` names; the other attributes are refused by the decision of the owner.
    #[test]
    fn rustc_refuses_what_it_lints() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let text = std::fs::read_to_string(root.join(WHOLE)).expect("the programs");
        for case in text.split("\n== ").skip(1) {
            let (name, files) = case.split_once('\n').expect("a case");
            let folder = tempfile::tempdir().expect("a folder");
            write_case(folder.path(), files).expect("the files");
            let refused = refused(folder.path()).expect("what it says");
            let mut command = std::process::Command::new("cargo");
            command.args(["rustc", "--offline", "--quiet", "--", "-F", "unsafe_code"]);
            if refused.by_rustc {
                // Before edition 2024 a bare unsafe attribute is a lint, not an error.
                command.args(["-F", "unsafe-attr-outside-unsafe"]);
            }
            let output = command.current_dir(folder.path()).output().expect("cargo");
            let said = String::from_utf8_lossy(&output.stderr);
            if refused.by_rustc {
                assert!(
                    !output.status.success(),
                    "{name}: rustc takes a program that it should refuse"
                );
            }
            if refused.pieces.is_empty() {
                assert!(
                    output.status.success(),
                    "{name}: rustc refuses a twin:\n{said}"
                );
            }
        }
    }

    /// The one thing that this check must not do is to clear a program that opens the door.
    #[test]
    fn no_hidden_door_is_missed() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let forbidden = Forbidden::read(&root.join(super::super::FORBIDDEN)).expect("the list");
        let mut wrong = Vec::new();
        for (cases, ran, _) in FILES {
            let known = crate::std_record::known_packages().expect("the packages");
            let all = in_file(&root, cases, ran, &forbidden, known, |_| true);
            for one in all.expect("the programs are read") {
                let is_found = one.result() == "found";
                let is_missed = ONLY_ON_THE_LIST.contains(&&one.name[..]) && !is_found;
                if is_missed || matches!(one.result(), "MISSED" | "WRONGLY FORBIDDEN") {
                    wrong.push(format!("{}: {}", one.name, one.result()));
                }
            }
        }
        wrong.sort();
        let holes = [format!("{OTHER_COMMAND}: MISSED")];
        let careful = TOO_CAREFUL.map(|name| format!("{name}: WRONGLY FORBIDDEN"));
        let mut known = [&holes[..], &careful[..]].concat();
        known.sort();
        assert_eq!(wrong, known);
    }

    /// The programs `inside_*` in `fool.txt` and their twins `quiet_inside_*` in `harmless.txt` are the test of what the code
    /// of `std` runs of ours, as `tests/steps.rs` in `syn_parser` is for one call. What each is with the record of `std`:
    /// 22 found, 13 "can't tell"; 21 cleared, 17 not.
    const WITH_RECORD: [(&str, &str); 73] = [
        ("inside_allocator", "can't tell"),
        ("inside_closure", "found"),
        ("inside_closure_eq_by", "can't tell"),
        ("inside_closure_get_or_insert", "can't tell"),
        ("inside_closure_intersperse", "can't tell"),
        ("inside_closure_once_cell", "can't tell"),
        ("inside_function", "found"),
        ("inside_function_pointer", "found"),
        ("inside_hasher", "can't tell"),
        ("inside_into", "found"),
        ("inside_less_by_cmp", "found"),
        ("inside_max_by_cmp", "can't tell"),
        ("inside_nested_clone", "found"),
        ("inside_option_clone", "found"),
        ("inside_option_clone_as_value", "found"),
        ("inside_option_clone_from", "found"),
        ("inside_option_cloned", "found"),
        ("inside_option_cmp", "found"),
        ("inside_option_dropped", "can't tell"),
        ("inside_option_eq", "found"),
        ("inside_option_hash", "can't tell"),
        ("inside_option_ne", "found"),
        ("inside_ordering_then", "found"),
        ("inside_parameter", "can't tell"),
        ("inside_reference_cmp", "found"),
        ("inside_reference_eq", "found"),
        ("inside_reference_hash", "found"),
        ("inside_result_clone", "found"),
        ("inside_result_dropped", "can't tell"),
        ("inside_result_eq", "can't tell"),
        ("inside_tuple_clone", "found"),
        ("inside_tuple_default", "found"),
        ("inside_tuple_eq", "found"),
        ("inside_tuple_partial_cmp", "can't tell"),
        ("inside_unwrap_or_default", "found"),
        ("quiet_inside_allocator", "not cleared"),
        ("quiet_inside_closure", "cleared"),
        ("quiet_inside_closure_eq_by", "not cleared"),
        ("quiet_inside_closure_fill", "not cleared"),
        ("quiet_inside_closure_get_or_insert", "not cleared"),
        (
            "quiet_inside_closure_get_or_insert_reference",
            "not cleared",
        ),
        ("quiet_inside_closure_intersperse", "not cleared"),
        ("quiet_inside_closure_named_function", "not cleared"),
        ("quiet_inside_closure_once_cell", "not cleared"),
        ("quiet_inside_function", "cleared"),
        ("quiet_inside_function_pointer", "not cleared"),
        ("quiet_inside_hasher", "not cleared"),
        ("quiet_inside_into", "cleared"),
        ("quiet_inside_less_by_cmp", "not cleared"),
        ("quiet_inside_max_by_cmp", "not cleared"),
        ("quiet_inside_nested_clone", "cleared"),
        ("quiet_inside_option_clone", "cleared"),
        ("quiet_inside_option_clone_as_value", "cleared"),
        ("quiet_inside_option_clone_from", "cleared"),
        ("quiet_inside_option_cloned", "cleared"),
        ("quiet_inside_option_cmp", "cleared"),
        ("quiet_inside_option_dropped", "cleared"),
        ("quiet_inside_option_eq", "cleared"),
        ("quiet_inside_option_hash", "not cleared"),
        ("quiet_inside_option_ne", "cleared"),
        ("quiet_inside_ordering_then", "cleared"),
        ("quiet_inside_parameter", "not cleared"),
        ("quiet_inside_reference_cmp", "cleared"),
        ("quiet_inside_reference_eq", "cleared"),
        ("quiet_inside_reference_hash", "not cleared"),
        ("quiet_inside_result_clone", "cleared"),
        ("quiet_inside_result_dropped", "cleared"),
        ("quiet_inside_result_eq", "not cleared"),
        ("quiet_inside_tuple_clone", "cleared"),
        ("quiet_inside_tuple_default", "cleared"),
        ("quiet_inside_tuple_eq", "cleared"),
        ("quiet_inside_tuple_partial_cmp", "not cleared"),
        ("quiet_inside_unwrap_or_default", "cleared"),
    ];

    /// The same programs as [`no_hidden_door_is_missed`], read as `cargo xtask with-std check-reach --programs` reads them:
    /// with the record of the standard library of the toolchain that built this. Without it, a change that makes the steps
    /// of `std` answer nothing turns the 22 that are found into "can't tell", and nothing is red. The record needs the
    /// component `rust-src`; this fails and says so when it is missing.
    #[test]
    fn what_std_runs_of_ours_is_judged_with_the_record() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let forbidden = Forbidden::read(&root.join(super::super::FORBIDDEN)).expect("the list");
        let known = crate::std_record::known_with_std().unwrap_or_else(|error| {
            panic!(
                "no record of `std`, so the programs cannot be judged as `with-std` does: {error}"
            )
        });
        let mut found = BTreeMap::new();
        for (cases, ran, _) in FILES
            .iter()
            .filter(|(cases, ..)| cases.contains("fool") || cases.contains("harmless"))
        {
            let only = |name: &str| name.contains("inside_");
            let all = in_file(&root, cases, ran, &forbidden, &known, only)
                .expect("the programs are read");
            found.extend(all.into_iter().map(|one| {
                let result = one.result();
                (one.name, result)
            }));
        }
        let found: Vec<_> = found
            .iter()
            .map(|(name, result)| (&name[..], *result))
            .collect();
        let expected: Vec<_> = WITH_RECORD
            .iter()
            .map(|(name, result)| (*name, *result))
            .collect();
        assert_eq!(found, expected);
    }
}
