//! A file whose own `#![cfg(..)]` is false: for rustc nothing in it exists, so no call, type or import of built code leads
//! there, and it hides nothing. ploke keeps what is in it, so a search finds it all the same. Question 5 in the survey's
//! test-targets.md. `semver_backup_version_req_matches_method_param_reaches_version` finds two `matches` for this reason:
//! `tests/node/mod.rs` of semver starts with `#![cfg(test_node_semver)]`, and the search there is by name.

use ploke_core::Answer;
use ploke_db::code_uses::{Cause, Target, uses_of};
use ploke_db::{Database, to_uuid};
use ploke_transform::schema::body_uses::GapCause;
use syn_parser::parser::bodies::UseKind;

use super::links_between_packages::{store, text, write};

const LIB: &str = "\
pub struct Lamp;
pub trait Shine { /// shine of the trait\n fn shine(&self) {} }
impl Shine for Lamp {}
pub mod other { pub mod tint {
    /// other
    pub fn go() {}
    pub struct Cup;
    impl Cup { /// other cup\n pub fn new() {} }
} }
pub use other::*;
pub mod tint;
use tint::go as run;
pub fn hold(cup: &tint::Cup) {}
pub fn own() { Lamp.shine(); tint::go(); run(); tint::Cup::new(); }
";

/// `src/tint.rs` and `tests/node/mod.rs` start with `condition`. As in semver, the test has a type of its own with the name
/// of one of the library. A build script has no saved result, so what it could set cannot be decided.
fn package(condition: &str, has_script: bool) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(
        root,
        "Cargo.toml",
        "[package]\nname = \"lamp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [features]\ndefault = []\nfull = []\n",
    );
    if has_script {
        write(root, "build.rs", "fn main() {}\n");
    }
    write(root, "rust-toolchain", "1.101.0\n");
    write(root, "src/lib.rs", LIB);
    write(
        root,
        "src/tint.rs",
        &format!(
            "{condition}\nimpl crate::Lamp {{ /// shine of the type\n pub fn shine(&self) {{}} }}\n\
             /// tint\npub fn go() {{}}\npub struct Cup; impl Cup {{ /// tint cup\n pub fn new() {{}} }}\n"
        ),
    );
    write(
        root,
        "tests/node/mod.rs",
        &format!(
            "{condition}\npub struct Lamp(lamp::Lamp);\n\
             impl Lamp {{ /// node\n pub fn shine(&self) {{}} }}\n"
        ),
    );
    write(root, "tests/check.rs", "mod node;\nfn main() {}\n");
    folder
}

type Gap = (Option<UseKind>, Cause, String);

fn rows(db: &Database, script: &str) -> Vec<Vec<cozo::DataValue>> {
    db.raw_query(script).expect("rows").rows
}

/// What the calls in the function lead to: the docs of each target and at how many places, or what is open. What is dropped
/// there is open too, as the values have the types in question, and is left out here.
fn calls(db: &Database, name: &str) -> Answer<Vec<(String, usize)>, Gap> {
    let found = rows(
        db,
        &format!("?[id] := *function{{ id, name: '{name}' @ 'NOW' }}"),
    );
    let id = to_uuid(&found[0][0]).expect("an ID");
    let docs = |id: &uuid::Uuid| {
        let found = rows(
            db,
            &format!(
                "?[text] := *function{{ id, docstring: text @ 'NOW' }}, id = to_uuid('{id}')
                 ?[text] := *method{{ id, docstring: text @ 'NOW' }}, id = to_uuid('{id}')"
            ),
        );
        found[0][0].get_str().unwrap_or("").trim().to_string()
    };
    let is_call = |one: &ploke_db::code_uses::CodeUse| {
        matches!(one.kind, UseKind::Call | UseKind::MethodCall)
    };
    let leads = |one: ploke_db::code_uses::CodeUse| match one.target {
        Target::Item(id) => (docs(&id), one.places.len()),
        Target::Std(_) => panic!("a path into `std`"),
    };
    match uses_of(db, id).expect("an answer") {
        Answer::All(uses) => {
            let mut found: Vec<_> = uses.into_iter().filter(is_call).map(leads).collect();
            found.sort();
            Answer::All(found)
        }
        Answer::AtLeast(some) => {
            let mut gaps: Vec<_> = some
                .gaps()
                .iter()
                .filter(|gap| gap.kind != Some(UseKind::Drop))
                .map(|gap| (gap.kind, gap.cause.clone(), gap.path.clone()))
                .collect();
            gaps.sort();
            let found: Vec<_> = some.found.into_iter().filter(is_call).map(leads).collect();
            Answer::new(found, gaps)
        }
    }
}

/// The item that the import `use tint::go as run` leads to, with the path of its module.
fn import_of_run(db: &Database) -> Vec<String> {
    let script = "
        ?[path, name] := *import{ id, name: 'run' @ 'NOW' },
            *syntax_edge{ source_id: target, target_id: id, relation_kind: 'ImportedBy' @ 'NOW' },
            *function{ id: target, name, module_id @ 'NOW' }, *module{ id: module_id, path @ 'NOW' }";
    rows(db, script)
        .iter()
        .map(|row| format!("{}::{}", text(&row[0]), text(&row[1])))
        .collect()
}

/// The struct that the parameter of `hold` has as its type, with the path of its module.
fn type_of_hold(db: &Database) -> Vec<String> {
    let script = "
        ?[path, name] := *function{ id, name: 'hold' @ 'NOW' },
            *type_user{ owner_id: id, target_id: target, role: 'FunctionParam' @ 'NOW' },
            *struct{ id: target, name, module_id @ 'NOW' }, *module{ id: module_id, path @ 'NOW' }";
    rows(db, script)
        .iter()
        .map(|row| format!("{}::{}", text(&row[0]), text(&row[1])))
        .collect()
}

/// The names in the package that have no link, as `open_name` says.
fn open_names(db: &Database) -> Vec<String> {
    let mut found: Vec<_> = rows(
        db,
        "?[kind, cause, path] := *open_name{ kind, cause, path @ 'NOW' }",
    )
    .iter()
    .map(|row| format!("{} {} {}", text(&row[0]), text(&row[1]), text(&row[2])))
    .collect();
    found.sort();
    found
}

/// A search by name, as `method_id_by_impl_self_type_name` does it: the methods `shine` whose impl is for a type named
/// `Lamp`, each with its file. The folder of the package is cut off the paths.
fn search(db: &Database, root: &std::path::Path) -> Vec<String> {
    let script = "
        ?[path, file_path] :=
            *method { id, name: 'shine', owner_id: impl_id @ 'NOW' },
            *type_use { owner_id: impl_id, root_type_id: self_type_id, role: 'ImplSelf' @ 'NOW' },
            *type_relation { source_id: self_type_id, target_id: self_target_id, relation_kind: 'Ordinary' @ 'NOW' },
            *struct { id: self_target_id, name: 'Lamp' @ 'NOW' },
            *syntax_edge { source_id: at, target_id: impl_id, relation_kind: 'Contains' @ 'NOW' },
            *module { id: at, path }, *file_mod { owner_id: at, file_path }";
    let root = root.display().to_string();
    let mut found: Vec<_> = rows(db, script)
        .iter()
        .map(|row| {
            let file = text(&row[1]);
            let file = file.strip_prefix(root.as_str()).expect("in the package");
            format!("{} {file}", text(&row[0]))
        })
        .collect();
    found.sort();
    found
}

fn indexed(condition: &str, has_script: bool) -> (tempfile::TempDir, Database) {
    let folder = package(condition, has_script);
    let db = Database::init_with_schema().expect("database");
    store(&db, folder.path());
    (folder, db)
}

const OFF: &str = "#![cfg(feature = \"full\")]";
const ON: &str = "#![cfg(unix)]";
const MAYBE: &str = "#![cfg(has_door)]";

/// What a search finds, whether the file is there or not: both `Lamp`s with their `shine`, the one of the test too.
const FOUND: [&str; 2] = ["crate::node /tests/node/mod.rs", "crate::tint /src/tint.rs"];

fn doubts(uses: &[&str]) -> Vec<Gap> {
    let mut gaps: Vec<_> = uses
        .iter()
        .map(|path| {
            (
                Some(UseKind::Call),
                Cause::Inside(GapCause::Name, Some("switched off?".to_string())),
                path.to_string(),
            )
        })
        .collect();
    gaps.push((
        Some(UseKind::MethodCall),
        Cause::Inside(
            GapCause::Doubt,
            Some("an impl is there or not, as the build says".to_string()),
        ),
        "shine".to_string(),
    ));
    gaps.sort();
    gaps
}

#[test]
fn calls_types_and_imports_leave_such_a_file_out_and_search_finds_it() {
    let (folder, db) = indexed(OFF, false);
    // No build has the file: `shine` is that of the trait, and `tint::go` and `tint::Cup` are those behind the glob import,
    // as the file hides nothing (`a_name_that_leads_into_such_a_file`).
    assert_eq!(
        calls(&db, "own"),
        Answer::All(vec![
            ("other".to_string(), 2),
            ("other cup".to_string(), 1),
            ("shine of the trait".to_string(), 1),
        ])
    );
    assert_eq!(import_of_run(&db), ["crate::other::tint::go"]);
    assert_eq!(type_of_hold(&db), ["crate::other::tint::Cup"]);
    assert_eq!(open_names(&db), Vec::<String>::new());
    assert_eq!(search(&db, folder.path()), FOUND);
    drop(db);
    drop(folder);

    let (folder, db) = indexed(ON, true);
    assert_eq!(
        calls(&db, "own"),
        Answer::All(vec![
            ("shine of the type".to_string(), 1),
            ("tint".to_string(), 2),
            ("tint cup".to_string(), 1),
        ])
    );
    assert_eq!(import_of_run(&db), ["crate::tint::go"]);
    assert_eq!(type_of_hold(&db), ["crate::tint::Cup"]);
    assert_eq!(open_names(&db), Vec::<String>::new());
    assert_eq!(search(&db, folder.path()), FOUND);
    drop(db);
    drop(folder);

    // Nobody knows whether the file is there: each call is open, and the type has no link but a name without one.
    // Neither "out" nor "in". A feature is no exception: a script can say `cargo::rustc-cfg=feature="full"`, and that of
    // `thiserror` 2 does so for `std`.
    for condition in [MAYBE, OFF] {
        let (folder, db) = indexed(condition, true);
        assert_eq!(
            calls(&db, "own"),
            Answer::new(Vec::new(), doubts(&["run", "tint::Cup::new", "tint::go"])),
            "{condition}"
        );
        assert_eq!(type_of_hold(&db), Vec::<String>::new());
        assert_eq!(open_names(&db), ["Ordinary MaybeFromMacro tint::Cup"]);
        assert_eq!(search(&db, folder.path()), FOUND);
    }
}

/// The import `use tint::go as run` is linked as if the file were there, as a glob import has to be for a trait in it to
/// count as perhaps in scope. Only the call of `run` says that it can't tell. So the link says "in" where the type says
/// "can't tell". Whether to change that is for the owner: `undecided` in `resolve/unresolved.rs` is empty while imports
/// are linked, and filling it stops the glob from linking (`what_a_build_script_could_switch_on_is_a_doubt`).
#[test]
#[ignore = "an import of a name in a file that may be there has a certain link"]
fn an_import_of_a_name_in_a_file_that_may_be_there_is_a_doubt_too() {
    let (_folder, db) = indexed(MAYBE, true);
    assert_eq!(import_of_run(&db), Vec::<String>::new());
    assert_eq!(
        open_names(&db),
        [
            "Import MaybeFromMacro tint::go",
            "Ordinary MaybeFromMacro tint::Cup"
        ]
    );
}
