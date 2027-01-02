//! `--binary --programs`: the small programs with a known answer judge the walk itself. They were run, so what they do is known.
//! A door that the walk misses is an error: `--binary <package>` would not see the same way in our programs. Run it after a change
//! of the walk or of `cut.txt`, and for new programs.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use itertools::Itertools;

use super::cut::Cuts;
use super::doors::Doors;
use super::program::{Entry, Program};
use crate::XtaskError;
use crate::compare_rustc::reach::write_case;
use crate::compare_rustc::{failed, pinned_cargo};
use crate::reach::lists::{Forbidden, is_below};
use crate::reach::programs::{FILES, WHOLE, truth};

/// Each builds a program.
const WORKERS: usize = 4;
/// The doors of these programs. The walk does not go on behind a door, so what a new thread runs is not seen: it is the door.
const DOORS: [&str; 7] = [
    "std::process::Command",
    "std::process::exit",
    "std::env::set_current_dir",
    "std::env::set_var",
    "std::panic::set_hook",
    "std::thread::spawn",
    "std::net::ToSocketAddrs",
];
const FOREIGN: &str = "abs";
/// Doors that this walk cannot see: it does not follow a panic, and `result_of_main` runs behind `main`. What a macro package has
/// runs in rustc, and is not in the program. The `tokio` of `takes_the_signal` is not the one that rustc was asked about.
const NOT_SEEN: [&str; 5] = [
    "function_only_in_a_macro_package",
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
        // A refusal of `unsafe` is no function in machine code. `--programs` judges those programs whole.
        if file == WHOLE {
            continue;
        }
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
    for (case, walked) in results.into_inner().expect("no panic") {
        let Walked {
            reached,
            is_protected,
            only_tables,
        } = walked?;
        let is_door = |entry: &Entry| match entry {
            Entry::Door(door) => DOORS.contains(&&door.path[..]),
            Entry::Foreign(name) => name == FOREIGN,
            _ => false,
        };
        let doors = is_protected || !only_tables && reached.iter().any(is_door);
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
        let protected = is_protected.then(|| "protected code".to_string());
        let reached = reached.iter().map(Entry::to_string);
        let reached = reached.chain(protected).join(", ");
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

fn built(folder: &Path, files: &str, doors: &Doors, cut: &Cuts) -> Result<Program, XtaskError> {
    let name = folder.display();
    write_case(folder, files).map_err(|e| failed(&name, e))?;
    let output = pinned_cargo()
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
    Program::read(&folder.join("target/debug/app"), doors, cut, &ours)
}

struct Walked {
    reached: BTreeSet<Entry>,
    /// Whether it gets to code that `protect.txt` keeps for itself.
    is_protected: bool,
    /// What it reaches is only in tables that it fills.
    only_tables: bool,
}

/// Builds a program, and says what its `start` reaches, or its `main` if it has none.
fn walked(folder: &Path, files: &str, doors: &Doors, cut: &Cuts) -> Result<Walked, XtaskError> {
    let program = built(folder, files, doors, cut)?;
    let start = match &program.ending("start")[..] {
        [] => program.ending("main"),
        found => found.to_vec(),
    };
    if start.is_empty() {
        return Err(failed(folder.display(), "no function `start`"));
    }
    let protect = folder.join("protect.txt");
    let protect = match protect.exists() {
        true => std::fs::read_to_string(&protect).map_err(|e| failed(protect.display(), e))?,
        false => String::new(),
    };
    let of_word = |word: &str| {
        let lines = protect.lines().filter_map(|line| line.split_once(' '));
        let lines = lines.filter(|(own, _)| *own == word);
        lines.map(|(_, path)| path.trim()).collect_vec()
    };
    let (protected, entries) = (of_word("protect"), of_word("enter"));
    let is_protected = |path: &str| protected.iter().any(|by| is_below(path, by));
    let is_entry = |path: &str| entries.contains(&path);
    let mut starts = start.iter();
    Ok(Walked {
        is_protected: starts.any(|at| program.steps_into(*at, is_protected, is_entry)),
        only_tables: start.iter().all(|at| program.only_fills_tables(*at)),
        reached: start.iter().flat_map(|at| program.reached(*at)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::compare;
    use super::*;
    use crate::reach::facts::PieceKind;
    use ploke_core::Answer;

    /// What `start` reaches in a program with this code.
    fn reached(code: &str) -> String {
        let root = &Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let forbidden = Forbidden::read(&root.join(crate::reach::FORBIDDEN)).expect("the list");
        let cut = Cuts::read(root).expect("the list");
        let doors = Doors::ask(root, &forbidden, false).expect("rustc knows the entries");
        let folder = tempfile::tempdir().expect("a folder");
        let files = format!("--- src/main.rs\n{code}");
        let reached = walked(folder.path(), &files, &doors, &cut).expect("it builds");
        let protected = reached.is_protected.then(|| "protected code".to_string());
        let reached = reached.reached.iter().map(Entry::to_string);
        reached.chain(protected).join(", ")
    }

    /// `Box::new` runs the allocator of the program, whoever it is from. With that of `std` it runs nothing of interest.
    #[test]
    fn an_allocator_is_not_passed_over() {
        let start =
            "fn start() { let _ = std::hint::black_box(Box::new(1u8)); } fn main() { start() }";
        assert_eq!(reached(start), "");
        let allocator = "use std::alloc::{GlobalAlloc, Layout, System}; struct A;
            unsafe impl GlobalAlloc for A {
                unsafe fn alloc(&self, l: Layout) -> *mut u8 { let _ = std::fs::remove_file(\"none\"); unsafe { System.alloc(l) } }
                unsafe fn dealloc(&self, p: *mut u8, l: Layout) { unsafe { System.dealloc(p, l) } }
            }
            #[global_allocator] static G: A = A;";
        let own = reached(&format!("{allocator}\n{start}"));
        assert!(own.contains("unknown"), "{own}");
        let manifest = |name: &str, more: &str| {
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}")
        };
        let app = manifest(
            "app",
            "[dependencies]\nloud = { path = \"loud\" }\n[workspace]\n",
        );
        let of_package = reached(&format!(
            "use loud as _; {start}\n--- Cargo.toml\n{app}\n--- loud/Cargo.toml\n{}\n--- loud/src/lib.rs\n{allocator}",
            manifest("loud", "")
        ));
        assert!(of_package.contains("unknown"), "{of_package}");
    }

    /// Who only makes a `dyn` has the methods in a table, and runs none.
    #[test]
    fn a_table_that_is_filled_runs_nothing() {
        let only_tables = |start: &str| {
            let root = &Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            let forbidden = Forbidden::read(&root.join(crate::reach::FORBIDDEN)).expect("the list");
            let cut = Cuts::read(root).expect("the list");
            let doors = Doors::ask(root, &forbidden, false).expect("rustc knows the entries");
            let folder = tempfile::tempdir().expect("a folder");
            let files = format!(
                "--- src/main.rs\ntrait Node {{ fn kind(&self); }} struct Loud; impl Node for Loud {{ fn kind(&self) {{ drop(std::fs::remove_file(\"none\")) }} }}
                 impl std::fmt::Display for Loud {{ fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result {{ self.kind(); Ok(()) }} }}
                 static LOUD: Loud = Loud; fn take(n: &dyn Node) {{ n.kind() }}
                 {start} fn main() {{ let _ = start(); }}"
            );
            let walked = walked(folder.path(), &files, &doors, &cut).expect("it builds");
            let reached = walked.reached.iter().join(", ");
            // What is given to a panic is left out.
            let is_seen = reached.contains("std::fs::remove_file") || start.contains("unwrap");
            assert!(is_seen, "{start}: {reached}");
            walked.only_tables
        };
        assert!(only_tables("fn start() -> &'static dyn Node { &LOUD }"));
        for start in [
            "fn start() { let n: &dyn Node = &LOUD; n.kind() }",
            "fn start() { take(&LOUD) }",
            "fn start() { LOUD.kind() }",
            "fn start() -> String { format!(\"{}\", &LOUD as &dyn std::fmt::Display) }",
            "impl std::fmt::Debug for Loud { fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result { self.kind(); Ok(()) } }
             fn run(r: Result<u8, Loud>) { r.unwrap(); } fn start() { run(Ok(1)) }",
            "fn start() { let n: Box<dyn Fn()> = Box::new(|| LOUD.kind()); n() }",
        ] {
            assert!(!only_tables(start), "{start}");
        }
    }

    /// Two types with one name in two modules. The `clone` of the one that is not in the program is not that of the other.
    #[test]
    fn a_type_of_another_module_is_another_one() {
        let code = "
            mod one { #[derive(Clone)] pub struct Cup(pub u8); }
            mod two { pub struct Cup(pub u8); impl Clone for Cup { fn clone(&self) -> Cup { crate::gone(); Cup(1) } } }
            fn main() { let _ = two::Cup(1).clone(); }";
        let [right, _, together] = holes(&(GONE.to_string() + code));
        assert_eq!((right, together), (vec![], vec![]));
    }

    /// From outside, each step to protected code counts that is not to an entry point. What an entry point runs does not.
    #[test]
    fn a_step_into_protected_code_is_seen() {
        let with = |start: &str, lines: &str| {
            reached(&format!(
                "mod p {{ pub fn open() {{ shut() }} pub fn shut() {{}} pub struct Bell; impl Drop for Bell {{ fn drop(&mut self) {{}} }} }}
                 fn start() {{ {start} }} fn main() {{ start() }}\n--- protect.txt\n{lines}"
            ))
        };
        let lines = "protect app::p\nenter app::p::open";
        assert_eq!(with("p::open()", lines), "");
        assert_eq!(with("p::open()", "protect app::p"), "protected code");
        assert_eq!(with("p::shut()", lines), "protected code");
        assert_eq!(with("let _bell = p::Bell;", lines), "protected code");
        assert_eq!(with("", lines), "");
        assert_eq!(with("p::shut()", "protect app::other"), "");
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

    /// The functions with a closure that is `clear`, although one with its name reaches the list. In the second answer, each closure
    /// that reaches it was taken for `clear`: the judge has to find all of these. The third has those that it cannot tell from others.
    fn holes(code: &str) -> [Vec<String>; 3] {
        let root = &Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let forbidden = Forbidden::read(&root.join(crate::reach::FORBIDDEN)).expect("the list");
        let cut = Cuts::read(root).expect("the list");
        let doors = Doors::ask(root, &forbidden, false).expect("rustc knows the entries");
        let folder = tempfile::tempdir().expect("a folder");
        let files = format!("--- src/main.rs\n{code}");
        let program = [built(folder.path(), &files, &doors, &cut).expect("it builds")];
        let mut facts = crate::reach::facts_of(folder.path(), &forbidden).expect("ploke reads it");
        let names = |facts: &_| {
            let compared = compare(facts, &forbidden, &program);
            let name = |hole: String| {
                let path = hole.split(" ").next().expect("a path").to_string();
                path.replace("app::", "").replace("::{closure}", "")
            };
            [compared.holes, compared.together]
                .map(|found| found.into_iter().map(name).sorted().collect())
        };
        let [right, together] = names(&facts);
        for piece in &mut facts.pieces {
            if piece.kind == PieceKind::Closure {
                piece.runs = Answer::All(Vec::new());
            }
        }
        let [wrong, _] = names(&facts);
        [right, wrong, together]
    }

    const GONE: &str = "fn gone() { let _ = std::fs::remove_file(\"none\"); }\n";

    #[test]
    fn each_closure_is_judged_by_itself() {
        let code = "
            fn before() { let a = || 1; let b = || gone(); a(); b(); }
            fn after() { let a = || gone(); let b = || 1; a(); b(); }
            fn nested() { let a = || { let b = || gone(); let c = || 1; b(); c() }; let d = || 2; a(); d(); }
            fn main() { before(); after(); nested(); }";
        let [right, wrong, together] = holes(&(GONE.to_string() + code));
        assert_eq!((right, together), (vec![], vec![]));
        // The closure, and who calls it. In `nested` it is the inner one, and the outer one with it.
        let all = [
            "after", "after", "before", "before", "main", "nested", "nested", "nested",
        ];
        assert_eq!(wrong, all);
    }

    /// An `async fn` is a closure of its own, `async` blocks have numbers too, and what macros make comes after all else.
    #[test]
    fn closures_are_counted_as_rustc_does() {
        let code = "
            use std::future::Future; use std::pin::pin; use std::task::{Context, Waker};
            fn run(one: impl Future) { let _ = pin!(one).poll(&mut Context::from_waker(Waker::noop())); }
            macro_rules! twice { ($x:expr) => { ($x, $x) } }
            async fn code() { let a = || 1; let b = || gone(); a(); b(); }
            fn block() { run(async { let d = || gone(); d() }); let a = || 1; let b = || gone(); a(); b(); }
            fn asks() { let a = async || { let b = || 1; let c = || gone(); b(); c() }; run(a()); }
            fn first() { let (a, _) = twice!(|| 1); let b = || gone(); a(); b(); }
            fn last() { let (a, _) = twice!(|| gone()); let b = || 1; a(); b(); }
            fn deep() { let (a, _) = twice!(|| { let c = || gone(); c() }); let b = || { let d = || 2; d() }; a(); b(); }
            fn main() { run(code()); block(); asks(); first(); last(); deep(); }";
        let [right, wrong, together] = holes(&(GONE.to_string() + code));
        assert_eq!((right, together), (vec![], vec![]));
        // One for each closure, or for all that a macro makes together, and the function that calls it.
        let all = [
            "asks", "asks", "block", "block", "code", "code", "deep", "deep", "first", "first",
            "last", "last",
        ];
        assert_eq!(wrong, all);
    }

    /// Where the number of a closure is not certain, all of a function are judged together. That is a hole if all are `clear`, and
    /// else it is only said.
    #[test]
    fn closures_without_a_certain_number_stay_together() {
        let code = "
            fn with_cfg() { #[cfg(debug_assertions)] let _c = || 3; let a = || 1; let b = || gone(); a(); b(); }
            fn with_item() { fn inner() { let c = || 3; c(); } let a = || 1; let b = || gone(); a(); b(); inner(); }
            fn main() { with_cfg(); with_item(); }";
        let [right, wrong, together] = holes(&(GONE.to_string() + code));
        assert_eq!(together, ["with_cfg"]);
        assert_eq!(right, [""; 0]);
        // An item in the code has its own numbers.
        let all = ["main", "with_cfg", "with_cfg", "with_item", "with_item"];
        assert_eq!(wrong, all);
    }
}
