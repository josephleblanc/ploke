//! `--binary --programs`: the small programs with a known answer judge the walk itself. They were run, so what they do is known.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use itertools::Itertools;

use super::cut::Cuts;
use super::doors::Doors;
use super::program::{Entry, Program};
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::compare_rustc::reach::write_case;
use crate::reach::lists::Forbidden;
use crate::reach::programs::{FILES, truth};

/// Each builds a program.
const WORKERS: usize = 4;
/// The doors of these programs.
const DOORS: [&str; 6] = [
    "std::process::Command",
    "std::process::exit",
    "std::env::set_current_dir",
    "std::env::set_var",
    "std::panic::set_hook",
    "std::net::ToSocketAddrs",
];
const FOREIGN: &str = "abs";
/// Doors that this walk cannot see: it does not follow a panic, and `result_of_main` runs behind `main`. The `tokio` of
/// `takes_the_signal` is not the one that rustc was asked about.
const NOT_SEEN: [&str; 4] = [
    "outside_panic_hook_from_before",
    "outside_unwrap_prints_error",
    "result_of_main",
    "takes_the_signal",
];

struct Case {
    name: String,
    files: String,
    opens_door: bool,
}

pub fn run(forbidden: &Forbidden, cut: &Cuts) -> Result<(), XtaskError> {
    let root = Path::new(".");
    let doors = Doors::ask(root, forbidden, false)?;
    let mut cases = Vec::new();
    for (file, ran, _) in FILES {
        let truth = truth(&root.join(ran))?;
        let text = std::fs::read_to_string(root.join(file)).map_err(|e| failed(file, e))?;
        for case in text.split("\n== ").skip(1) {
            let (name, files) = case.split_once('\n').ok_or_else(|| failed(file, case))?;
            let opens_door = *truth.get(name).ok_or_else(|| failed(name, "was not run"))?;
            cases.push(Case {
                name: name.to_string(),
                files: files.to_string(),
                opens_door,
            });
        }
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let folder = tempfile::tempdir().map_err(|e| failed("a folder", e))?;
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let folder = folder.path().join(&case.name);
                    let reached = walked(&folder, &case.files, &doors, cut);
                    let _ = std::fs::remove_dir_all(&folder);
                    results.lock().expect("no panic").push((case, reached));
                }
            });
        }
    });
    let mut missed = 0;
    let mut lines = Vec::new();
    for (case, reached) in results.into_inner().expect("no panic") {
        let reached = reached?;
        let is_door = |entry: &Entry| match entry {
            Entry::Door(door) => DOORS.contains(&&door.path[..]),
            Entry::Foreign(name) => name == FOREIGN,
            _ => false,
        };
        let doors = reached.iter().any(is_door);
        let result = match (case.opens_door, doors, !reached.contains(&Entry::Unknown)) {
            (true, true, _) => "found",
            (true, _, true) if NOT_SEEN.contains(&&case.name[..]) => "not seen",
            (true, _, true) => "MISSED",
            (true, ..) => "unknown",
            (_, true, _) => "too careful",
            (_, _, true) => "quiet",
            _ => "quiet or unknown",
        };
        missed += usize::from(result == "MISSED");
        let reached = reached.iter().join(", ");
        lines.push((
            result,
            format!("  {result:<18} {:<40} {reached}", case.name),
        ));
    }
    lines.sort();
    println!("{}", lines.iter().map(|(_, line)| line).join("\n"));
    let counts = lines.iter().map(|(result, _)| *result).counts();
    println!("\n{} programs. {:?}", lines.len(), counts.iter().sorted());
    match missed {
        0 => Ok(()),
        _ => Err(XtaskError::new(format!("the walk misses {missed} doors"))),
    }
}

/// Builds a program, and says what its `start` reaches, or its `main` if it has none.
fn walked(
    folder: &Path,
    files: &str,
    doors: &Doors,
    cut: &Cuts,
) -> Result<BTreeSet<Entry>, XtaskError> {
    let name = folder.display();
    write_case(folder, files).map_err(|e| failed(&name, e))?;
    let output = Command::new("cargo")
        .args(["build", "--offline", "--quiet", "-p", "app"])
        .current_dir(folder)
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .env("CARGO_TARGET_DIR", folder.join("target"))
        .output()
        .map_err(|e| failed("cargo", e))?;
    if !output.status.success() {
        return Err(failed(&name, String::from_utf8_lossy(&output.stderr)));
    }
    let ours = HashSet::from(["app".to_string()]);
    let program = Program::read(&folder.join("target/debug/app"), doors, cut, &ours)?;
    let start = match &program.ending("start")[..] {
        [] => program.ending("main"),
        found => found.to_vec(),
    };
    if start.is_empty() {
        return Err(failed(&name, "no function `start`"));
    }
    Ok(start
        .into_iter()
        .flat_map(|at| program.reached(at))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `start` reaches in a program with this code.
    fn reached(code: &str) -> String {
        let root = &Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let forbidden = Forbidden::read(&root.join(crate::reach::FORBIDDEN)).expect("the list");
        let cut = Cuts::read(root).expect("the list");
        let doors = Doors::ask(root, &forbidden, false).expect("rustc knows the entries");
        let folder = tempfile::tempdir().expect("a folder");
        let files = format!("--- src/main.rs\n{code}");
        let reached = walked(folder.path(), &files, &doors, &cut).expect("it builds");
        reached.iter().join(", ")
    }

    /// Four ways to a door that the first walk did not see.
    #[test]
    fn doors_that_were_missed() {
        // The function is `std::thread::functions::spawn`.
        let public =
            reached("fn start() { let _ = std::thread::spawn(|| ()); } fn main() { start() }");
        assert!(
            public.contains("starts threads or tasks: std::thread::spawn"),
            "{public}"
        );
        // `start` only makes the future. Its code is there because `main` runs it.
        let future = reached(
            "async fn start() { let _ = std::fs::remove_file(\"none\"); }
             fn main() { let mut task = std::task::Context::from_waker(std::task::Waker::noop());
                         let _ = std::future::Future::poll(std::pin::pin!(start()), &mut task); }",
        );
        assert!(
            future.contains("writes or deletes files: std::fs::remove_file"),
            "{future}"
        );
        let closure = reached(
            "fn start() -> impl Fn() { || drop(std::fs::remove_file(\"none\")) } fn main() { start()() }",
        );
        assert!(
            closure.contains("writes or deletes files: std::fs::remove_file"),
            "{closure}"
        );
        let caught = reached(
            "fn gone() { let _ = std::fs::remove_file(\"none\"); }
             fn start() { let _ = std::panic::catch_unwind(gone); } fn main() { start() }",
        );
        assert!(
            caught.contains("writes or deletes files: std::fs::remove_file"),
            "{caught}"
        );
        let nothing = reached("fn start() -> usize { [1, 2].len() } fn main() { start(); }");
        assert_eq!(nothing, "");
    }
}
