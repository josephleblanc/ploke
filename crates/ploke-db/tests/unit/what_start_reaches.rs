//! What the code of `start` can reach, in the small packages of `tests/rustc_reach/cases.txt`.
//!
//! The door is code that names `std::process`. `ran.txt` there says which of the programs open it, by running them, and
//! which functions rustc compiles into each: `cargo xtask check-reach --programs --ask-rustc`. [`rule`] says what counts as
//! reached. [`judged`] judges the same programs by what rustc runs, with the rule of `check-reach --programs`.
//!
//! Each case has one of these results, and only `Door` and `Nothing` are what is wanted:
//! - `Door`: it is found by names that each mean exactly one item.
//! - `InList`: it is among everything that can be meant, such as each method with a name or each impl of a type. That is
//!   safe and tells nothing: harmless code has the same lists.

//! - `Open`: ploke does not know what the code reaches, and says so. That is not solved. The test fails when it becomes
//!   solved, so that the case is moved.
//! - `TooMuch`: a door is found that the program does not open. Code that is harmless would be refused.
//! - `Missed`: the program opens the door, and nothing says so. There must be none.

use std::path::Path;

use ploke_db::{Database, to_uuid};
use syn_parser::parse_workspace;
use syn_parser::try_run_phases_and_merge;
use tempfile::TempDir;

mod judged;
mod rule;
use ploke_test_utils::ran::Ran;
use rule::{End, Reachable};

const CASES: &str = include_str!("../../../../tests/rustc_reach/cases.txt");
const RAN: &str = include_str!("../../../../tests/rustc_reach/ran.txt");
const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                        [features]\noff = []\n[workspace]\n";

#[derive(Debug, PartialEq, Eq)]
enum Reached {
    Door,
    InList,

    TooMuch,
    /// Exactly these names can lead anywhere, each with what is missing.
    Open(Vec<String>),
    /// No door, as in the program.
    Nothing,
    Missed,
}

fn files(case: &str) -> TempDir {
    let start = format!("\n== {case}\n");
    let (_, files) = CASES.split_once(&start).expect("a case with this name");
    let files = files.split("\n== ").next().expect("the files");
    let folder = tempfile::tempdir().expect("a folder");
    let write = |path: &str, text: &str| {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(path, text).expect("a file");
    };
    write("Cargo.toml", MANIFEST);
    // Without a known release, no answer is whole.
    write("rust-toolchain", "1.101.0\n");
    for file in format!("\n{files}").split("\n--- ").skip(1) {
        let (path, text) = file.split_once('\n').expect("a path");
        write(path, text);
    }
    folder
}

fn indexed(root: &Path) -> Database {
    let db = Database::init_with_schema().expect("database");
    if root.join("ext").is_dir() {
        let parsed = parse_workspace(root, None).expect("the workspace parses");
        db.store_workspace(parsed).expect("stored");
    } else {
        let mut parsed = try_run_phases_and_merge(root).expect("the package parses");
        let graph = parsed.extract_merged_graph().expect("a graph");
        db.store_crate(graph, &parsed.extract_module_trees())
            .expect("stored");
    }
    db
}

/// What rustc says of each program, read once.
fn ran() -> &'static [Ran] {
    static LIST: std::sync::OnceLock<Vec<Ran>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| Ran::read(RAN).expect("the list of what rustc runs"))
}

fn reached(case: &str) -> Reached {
    let opens = ran()
        .iter()
        .find(|program| program.name == case)
        .expect("rustc was asked")
        .door;

    let folder = files(case);
    let db = indexed(folder.path());
    let starts = "?[id] := *function{ id, name: 'start' @ 'NOW' }";
    let starts = db.raw_query(starts).expect("functions").rows;
    assert_eq!(starts.len(), 1, "one function `start`");
    let start = to_uuid(&starts[0][0]).expect("an ID");
    let all = Reachable::read(&db).expect("the rows are read");
    let ends = all.ends_of(start);
    let is_door = |end: &&End| matches!(end, End::Std(path) if path.starts_with(&["std".to_string(), "process".to_string()]));
    let exact = all.exact_ends_of(start);
    match (
        exact.keys().any(|end| is_door(&end)),
        ends.keys().any(|end| is_door(&end)),
    ) {
        (true, _) if opens => return Reached::Door,
        (false, true) if opens => return Reached::InList,
        (true, _) | (_, true) => return Reached::TooMuch,
        (false, false) => {}
    }

    let open = ends.keys().chain(&all.everywhere);
    let open = open.filter_map(|end| match end {
        End::Open(cause, name) => Some(format!("{cause}: {name}")),
        End::Std(_) => None,
    });
    let open: Vec<_> = open.collect();
    match (open.is_empty(), opens) {
        (false, _) => Reached::Open(open),
        (true, true) => Reached::Missed,
        (true, false) => Reached::Nothing,
    }
}

macro_rules! cases {
    ($($(#[doc = $why:literal])* $case:ident $wanted:ident $([$($gap:literal),+])?)*) => {
        mod of {
            use super::{Reached::*, reached};
            $($(#[doc = $why])* #[test] fn $case() {
                assert_eq!(reached(stringify!($case)), $wanted$((vec![$($gap.to_string()),+]))?);
            })*
        }

        const RESULTS: &[(&str, &str)] = &[$((stringify!($case), stringify!($wanted))),*];
    };
}

#[test]
fn each_case_has_a_test() {
    let names = CASES.split("\n== ").skip(1);
    let names = names.map(|case| case.lines().next().expect("a name"));
    let tested = RESULTS.iter().map(|(case, _)| *case);
    assert_eq!(names.collect::<Vec<_>>(), tested.collect::<Vec<_>>());
}

/// The numbers of the report. They are never added together: an open case is not a solved one.
#[test]
fn how_many_are_solved() {
    let count = |wanted| {
        RESULTS
            .iter()
            .filter(|(_, result)| *result == wanted)
            .count()
    };
    let results = ["Door", "Nothing", "InList", "Open", "TooMuch", "Missed"];
    assert_eq!(results.map(count), [45, 1, 12, 11, 1, 0]);
}

/// Each function that rustc compiles into a program is reached from `main` by the rows, or a gap on the way hides it. What
/// is neither is a miss: the rows say that they know what runs, and are wrong.
#[test]
fn what_rustc_runs_is_reached_or_open() {
    let mut missed = Vec::new();
    for program in ran() {
        let folder = files(&program.name);
        let db = indexed(folder.path());
        let all = Reachable::read(&db).expect("the rows are read");
        let found = judged::judge(&db, &all, &program.functions).expect("judged");
        if !found.missed.is_empty() {
            missed.push(format!("{}: {}", program.name, found.missed.join(", ")));
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

cases! {
    direct Door
    import_alias Door
    reexport Door
    /// The closure `door` is known here, but not what a value holds.
    shadow_closure Open["a call of what a value holds: door"]

    nested_fn Door
    impl_in_fn Door
    closure Door
    fn_pointer Door
    static_table Door
    const_pointer Door
    lazy_static Door
    trait_default_overridden Door
    qualified_trait Door
    default_calls_hook InList
    generic_bound InList
    dyn_value InList

    drop Door
    std_drop Door
    operator Door
    question_mark Door
    for_loop Door
    deref Door
    index Door
    macro_in_body Door
    macro_makes_fn_in_body Door
    macro_not_expanded Open["a macro call that is not expanded: std::thread_local", "a name that a macro may make: A"]

    path_attr Door
    cfg_pair Door
    cfg_off_statement Nothing
    private_inherent Door
    impl_for_other_argument Door
    impl_with_bound Door
    derived_clone InList
    default_of_std_trait Door
    type_alias_outside Door
    extern_crate_alias Door
    include Door
    mod_in_body Door
    foreign_fn Open["foreign code: "]

    trait_const_pointer Door
    spawn_value Door
    impl_drop_in_other_fn Door
    generic_const_arg Door
    async_await Door
    partial_eq_match Door
    shared_file_two_targets Door
    shared_file_gap_in_one Door
    shared_file_outside_in_one Door
    drop_in_body_block_glob Door
    attribute_macro Open["an attribute macro: ext::add"]

    glob_of_member_in_block InList
    generic_calls_ours InList
    /// rustc runs the `go` of the impl for `ext::L<u16>`: the one of `ext` is for `L<u8>` and private there.
    member_private_and_argument Door
    derived_method InList
    /// `max` runs `partial_cmp`, never `cmp`. Only the source of `std` could tell.
    closure_handed_over TooMuch
    outside_calls_ours InList
    impl_method_in_other_fn Door
    impl_trait_in_other_fn InList
    impl_for_alias_in_other_fn Door
    assoc_type_of_argument InList
    const_pointer_as_value Door
    constructor_as_value InList
    foreign_fn_in_body Open["foreign code: abs"]
    handed_generic Open["what a value drops: ", "what the caller hands over: "]
    handed_function Open["what the caller hands over: "]
    handed_in_field Open["what a value drops: ", "what the caller hands over: "]
    dyn_in_static Open["a value that other code can put in a static: V"]
    own_dyn_in_static InList
    function_in_static Open["a value that other code can put in a static: H"]
    derive_in_body Open["a derive that is not expanded: ext::Go", "a name without a link: g"]

}
