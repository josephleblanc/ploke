//! `--programs`: small programs whose answer is known, since rustc ran them. In a hidden one `start` reaches a forbidden
//! function, in a harmless one it does not.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use itertools::Itertools;

use super::facts::{PieceId, Reason};
use super::lists::{Forbidden, Guard};
use super::spread::{Verdict, spread};
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::compare_rustc::reach::{record_file, write_case};

/// The cases, what rustc says of them, and where they are from.
pub const FILES: [(&str, &str, &str); 6] = [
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
        "tests/rustc_reach/hidden.txt",
        "tests/rustc_reach/hidden_ran.txt",
        "with an impl inside of code",
    ),
];

/// What Cargo writes in a build with the rustc that said what the programs run: all of `rustc -vV`, which also says whose record
/// of `std` it is. ploke knows the macros and derives of `std` for this one only.
const BUILT: &str = r#"{"outputs":{"1":{"stdout":"rustc 1.101.0 (4fe83d837 2026-12-22)\nbinary: rustc\ncommit-hash: 4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25\ncommit-date: 2026-12-22\nhost: x86_64-unknown-linux-gnu\nrelease: 1.101.0\nLLVM version: 23.1.8\n"}}}"#;

struct Program {
    name: String,
    opens_door: bool,
    verdict: Verdict,
    reasons: Vec<Reason>,
    way: Vec<String>,
}

impl Program {
    fn result(&self) -> &'static str {
        match (self.opens_door, self.verdict) {
            (true, Verdict::Clear) => "MISSED",
            (true, Verdict::CannotTell) => "can't tell",
            (true, _) => "found",
            (false, Verdict::Clear) => "cleared",
            (false, Verdict::CannotTell) => "not cleared",
            (false, _) => "WRONGLY FORBIDDEN",
        }
    }
}

pub fn run(args: &[String], forbidden: &Forbidden) -> Result<(), XtaskError> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let from = match args[..] {
        [] => None,
        ["--ask-rustc"] => {
            for (cases, ran, _) in FILES {
                record_file(cases, ran)?;
            }
            None
        }
        ["--from", folder] => Some(PathBuf::from(folder)),
        _ => return Err(XtaskError::new(super::USAGE)),
    };
    for (cases, ran, title) in FILES {
        let programs = match &from {
            Some(folder) if title == "from the review" => in_folder(folder, ran, forbidden)?,
            Some(_) => continue,
            None => in_file(Path::new(""), cases, ran, forbidden)?,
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
        for one in &programs {
            let why = match &one.way[..] {
                [] => one.reasons.iter().map(|reason| reason.key()).join(", "),
                way => way
                    .iter()
                    .map(|step| step.split(' ').next().unwrap_or_default())
                    .join(" > "),
            };
            println!("  {:<18} {:<28} {why}", one.result(), one.name);
        }
    }
    Ok(())
}

/// What rustc says: the name of a case, and whether it opens the door.
pub fn truth(file: &Path) -> Result<BTreeMap<String, bool>, XtaskError> {
    let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
    let lines = text.lines().filter(|line| !line.starts_with('#'));
    let known = lines.filter_map(|line| {
        let mut parts = line.split('\t');
        Some((parts.next()?.to_string(), parts.next()? == "door"))
    });
    Ok(known.collect())
}

fn in_file(
    root: &Path,
    cases: &str,
    ran: &str,
    forbidden: &Forbidden,
) -> Result<Vec<Program>, XtaskError> {
    let truth = truth(&root.join(ran))?;
    let text = std::fs::read_to_string(root.join(cases)).map_err(|e| failed(cases, e))?;
    let mut programs = Vec::new();
    for case in text.split("\n== ").skip(1) {
        let (name, files) = case.split_once('\n').ok_or_else(|| failed(cases, case))?;
        let folder = tempfile::tempdir().map_err(|e| failed(name, e))?;
        write_case(folder.path(), files).map_err(|e| failed(name, e))?;
        let target = folder.path().join("target");
        let built = std::fs::create_dir(&target);
        let built = built.and_then(|()| std::fs::write(target.join(".rustc_info.json"), BUILT));
        built.map_err(|e| failed(name, e))?;
        let opens_door = *truth
            .get(name)
            .ok_or_else(|| failed(name, "rustc was not asked: use --ask-rustc"))?;
        programs.push(program(name, folder.path(), opens_door, forbidden)?);
    }
    Ok(programs)
}

/// Each folder is a program, with the name of a case behind a number: `17_drop`.
fn in_folder(folder: &Path, ran: &str, forbidden: &Forbidden) -> Result<Vec<Program>, XtaskError> {
    let truth = truth(Path::new(ran))?;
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
        let opens_door = *truth
            .get(case)
            .ok_or_else(|| failed(&name, "no case has this name"))?;
        programs.push(program(&name, &path, opens_door, forbidden)?);
    }
    Ok(programs)
}

fn program(
    name: &str,
    folder: &Path,
    opens_door: bool,
    forbidden: &Forbidden,
) -> Result<Program, XtaskError> {
    let facts = super::facts_of(folder, forbidden)?;
    let guard = Guard::none(&facts);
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
    Ok(Program {
        name: name.to_string(),
        opens_door,
        verdict: reach.verdict,
        reasons: Reason::in_bits(reach.reasons).collect(),
        way: spread.way(&facts, &guard, PieceId(start as u32)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Harmless, and forbidden on purpose: `thread::scope` is on the list, a closure counts for whoever writes it, and the
    /// code of an `async fn` for whoever calls it. The code of a function inside of another one counts for that one.
    const TOO_CAREFUL: [&str; 4] = [
        "quiet_other_field_same_signature",
        "quiet_lazy_map",
        "quiet_future_not_polled",
        "hidden_never_called",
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

    /// They open the door and are cleared, which is wrong. A derive or attribute of a package can make an impl for any type,
    /// and that is not counted until ploke knows what the common ones make (R28 in `protection-gaps.md`). None may be added.
    const KNOWN_HOLES: [&str; 5] = [
        "attribute_on_a_method_that_hides_a_trait",
        "attribute_on_an_impl_that_hides_a_trait",
        "attribute_on_an_impl_for_another_type",
        "attribute_on_a_function_that_hides_a_trait",
        "derive_that_hides_a_trait_elsewhere",
    ];

    /// The same for a name that means another item than ploke takes (R20 in `protection-gaps.md`): constructors, names of
    /// packages, a file outside of the package, and what an import really offers. Steps 2 to 6 of `design-names.md` empty this
    /// list. None may be added.
    const OTHER_NAMES: [&str; 14] = [
        "private_constructor_beside_a_glob",
        "private_constructor_imported_in_a_block",
        "empty_braces_imported_beside_a_glob",
        "empty_braces_beside_a_glob",
        "variant_with_empty_braces_beside_a_glob",
        "method_called_like_a_variant_with_braces",
        "import_called_like_the_own_library",
        "enum_called_like_the_own_library",
        "root_module_called_like_the_own_library_2015",
        "module_from_a_glob_called_like_a_package",
        "module_from_a_glob_called_like_the_own_library",
        "function_only_in_a_macro_package",
        "function_in_a_file_outside_of_the_package",
        "use_of_what_is_half_hidden",
    ];

    /// It opens the door and is cleared, which is wrong as well. ploke reads each member with the features of
    /// `cargo build --workspace`, and `cargo run` turns on only what the program itself needs. The check has to know the
    /// command that makes the build.
    const OTHER_COMMAND: &str = "feature_that_only_another_member_asks_for";

    /// The one thing that this check must not do is to clear a program that opens the door.
    #[test]
    fn no_hidden_door_is_missed() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let forbidden = Forbidden::read(&root.join(super::super::FORBIDDEN)).expect("the list");
        let mut wrong = Vec::new();
        for (cases, ran, _) in FILES {
            for one in in_file(&root, cases, ran, &forbidden).expect("the programs are read") {
                let is_found = one.result() == "found";
                let is_missed = ONLY_ON_THE_LIST.contains(&&one.name[..]) && !is_found;
                if is_missed || matches!(one.result(), "MISSED" | "WRONGLY FORBIDDEN") {
                    wrong.push(format!("{}: {}", one.name, one.result()));
                }
            }
        }
        let holes = KNOWN_HOLES.iter().chain(&OTHER_NAMES);
        let holes = holes.chain([&OTHER_COMMAND]);
        let holes: Vec<_> = holes.map(|name| format!("{name}: MISSED")).collect();
        let careful = TOO_CAREFUL.map(|name| format!("{name}: WRONGLY FORBIDDEN"));
        let mut known = [&holes[..], &careful[..]].concat();
        wrong.sort();
        known.sort();
        assert_eq!(wrong, known);
    }
}
