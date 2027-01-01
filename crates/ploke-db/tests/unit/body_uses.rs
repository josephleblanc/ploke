//! What the code of an item names has rows, and these follow the code when it changes.

use std::fs;
use std::path::Path;

use cozo::DataValue;
use ploke_db::Database;
use ploke_transform::transform::transform_parsed_graph;
use syn_parser::try_run_phases_and_merge;

const TEXT: &str = "\
pub struct Lamp { pub on: bool }
impl Lamp {
    pub fn new() -> Self { Lamp { on: true } }
}
pub enum Mode { Off }
pub const TOP: u8 = 1;
pub fn go(lamp: Lamp) -> u8 {
    lamp.glow().fade().glow();
    let mode = Mode::Off;
    let other = Lamp::new();
    absent::call();
    unknown!();
    std::mem::drop(TOP);
    TOP
}
";

fn store(db: &Database, folder: &Path, text: &str) -> usize {
    fs::write(folder.join("src/lib.rs"), text).expect("source file");
    let mut output = try_run_phases_and_merge(folder).expect("the package parses");
    let graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    transform_parsed_graph(db, graph, &trees)
        .expect("the package is stored")
        .rows
}

fn rows(db: &Database, script: &str) -> Vec<String> {
    fn text(value: &DataValue) -> String {
        match value {
            DataValue::Str(text) => text.to_string(),
            DataValue::List(all) => {
                let all: Vec<_> = all.iter().map(text).collect();
                format!("[{}]", all.join(" "))
            }
            other => format!("{other}"),
        }
    }
    let rows = db.raw_query(script).expect("the query runs").rows;
    let mut rows: Vec<String> = rows
        .iter()
        .map(|row| row.iter().map(text).collect::<Vec<_>>().join(" "))
        .collect();
    rows.sort();
    rows
}

/// The owner, kind and target of each link, both with their names, and how often it is named.
fn links(db: &Database) -> Vec<String> {
    rows(
        db,
        "named[id, name] := *function{id, name @ 'NOW'}
         named[id, name] := *method{id, name @ 'NOW'}
         named[id, name] := *const{id, name @ 'NOW'}
         named[id, name] := *struct{id, name @ 'NOW'}
         named[id, name] := *variant{id, name @ 'NOW'}
         ?[owner_kind, owner, kind, how, target, count] := *body{owner_id, owner_kind, links @ 'NOW'}, link in links,
             kind = get(link, 0), how = get(link, 1), target_id = get(link, 2), count = length(get(link, 3)),
             named[owner_id, owner], named[target_id, target]",
    )
}

/// The way back: each target with its owner.
fn users(db: &Database) -> Vec<String> {
    rows(
        db,
        "named[id, name] := *method{id, name @ 'NOW'}
         named[id, name] := *const{id, name @ 'NOW'}
         named[id, name] := *struct{id, name @ 'NOW'}
         named[id, name] := *variant{id, name @ 'NOW'}
         ?[target, owner_kind] := *body_user{target_id, owner_id, owner_kind @ 'NOW'}, named[target_id, target]",
    )
}

fn gaps(db: &Database) -> Vec<String> {
    let script =
        "?[owner_kind, kind, cause, detail, path] := *body{owner_kind, gaps @ 'NOW'}, gap in gaps,
        kind = get(gap, 0), cause = get(gap, 1), detail = get(gap, 2), path = get(gap, 3)";
    rows(db, script)
}

fn outside(db: &Database) -> Vec<String> {
    let script =
        "?[owner_kind, kind, how, path] := *body{owner_kind, outside @ 'NOW'}, name in outside,
        kind = get(name, 0), how = get(name, 1), path = get(name, 2)";
    rows(db, script)
}

#[test]
fn code_has_rows_that_follow_its_changes() {
    let folder = tempfile::tempdir().expect("temporary folder");
    fs::create_dir(folder.path().join("src")).expect("folder");
    let manifest = "[package]\nname = \"uses\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
    // Without a known release, no answer is whole.
    fs::write(folder.path().join("rust-toolchain"), "1.101.0\n").expect("toolchain");
    let db = Database::init_with_schema().expect("a database");

    store(&db, folder.path(), TEXT);
    let wanted = [
        "Function go Call One new 1",
        "Function go Value One Off 1",
        "Function go Value One TOP 2",
        "Method new Literal One Lamp 1",
    ];
    assert_eq!(links(&db), wanted);
    let wanted_users = [
        "Lamp Method",
        "Off Function",
        "TOP Function",
        "new Function",
    ];
    assert_eq!(users(&db), wanted_users);
    let wanted_gaps = [
        "Function Call Name not found absent::call",
        // `unknown!()` can make an `impl Drop for Lamp`, and `lamp.glow()` can take `*lamp`.
        "Function Deref Doubt an impl can be inside of code ",
        "Function Drop Doubt an impl can be inside of code ",
        "Function Drop NeedsTypes doubt about a type ",
        "Function Drop NeedsTypes not found ",
        "Function Drop NeedsTypes type of another package ",
        "Function MacroCall MacroCall null unknown",
        // `unknown!()` can make an `impl Lamp` with a `glow`.
        "Function MethodCall Doubt an impl can be inside of code fade",
        "Function MethodCall Doubt an impl can be inside of code glow",
    ];
    assert_eq!(gaps(&db), wanted_gaps);
    let known = Database::init_with_schema().expect("a database");
    let text = TEXT.replace("    unknown!();\n", "");
    store(&known, folder.path(), &text);
    let known_gaps = [
        "Function Call Name not found absent::call",
        // `Lamp` has no `glow`, so what comes after it has no type.
        "Function Deref NeedsTypes fault in types ",
        "Function Drop NeedsTypes fault in types ",
        "Function Drop NeedsTypes not found ",
        "Function Drop NeedsTypes type of another package ",
        "Function MethodCall NeedsTypes fault in types fade",
        "Function MethodCall NeedsTypes fault in types glow",
        "Function MethodCall NoSuchItem null glow",
    ];
    assert_eq!(gaps(&known), known_gaps);
    assert_eq!(outside(&db), ["Function Call One [std mem drop]"]);
    // `TOP` names nothing, and is known to.
    let empty = "?[owner_kind] := *body{owner_kind, links: [], outside: [], gaps: [] @ 'NOW'}";
    assert_eq!(rows(&db, empty), ["Const"]);

    // Lines above an item move it, and what its code names stays the same row
    let moved = TEXT.replace("pub const TOP", "// a comment\npub const TOP");
    let written = "?[count(owner_id)] := *body{owner_id}";
    let before = rows(&db, written);
    store(&db, folder.path(), &moved);
    assert_eq!(rows(&db, written), before);

    store(
        &db,
        folder.path(),
        &TEXT.replace("let other = Lamp::new();", ""),
    );
    assert_eq!(links(&db), wanted[1..]);
    assert_eq!(users(&db), wanted_users[..3]);
    assert_eq!(gaps(&db), wanted_gaps);

    store(&db, folder.path(), &TEXT.replace("unknown!();", ""));
    assert_eq!(gaps(&db), known_gaps);
}
