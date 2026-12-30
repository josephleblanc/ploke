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
    println!();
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
         ?[owner_kind, owner, kind, target_kind, target, count] := *body_link{owner_id, target_id, kind, owner_kind, target_kind, places @ 'NOW'}, count = length(places), named[owner_id, owner], named[target_id, target]",
    )
}

fn gaps(db: &Database) -> Vec<String> {
    rows(
        db,
        "?[owner_kind, methods, macros, others] := *body_gap{owner_kind, methods, macros, others @ 'NOW'}",
    )
}

fn outside(db: &Database) -> Vec<String> {
    let script = "?[owner_kind, kind, paths] := *body_outside{owner_kind, names @ 'NOW'}, name in names, kind = get(name, 0), paths = get(name, 1)";
    rows(db, script)
}

#[test]
fn code_has_rows_that_follow_its_changes() {
    let folder = tempfile::tempdir().expect("temporary folder");
    fs::create_dir(folder.path().join("src")).expect("folder");
    let manifest = "[package]\nname = \"uses\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
    let db = Database::init_with_schema().expect("a database");

    store(&db, folder.path(), TEXT);
    let wanted = [
        "Function go Call Method new 1",
        "Function go Value Const TOP 2",
        "Function go Value Variant Off 1",
        "Method new Literal Struct Lamp 1",
    ];
    assert_eq!(links(&db), wanted);
    let wanted_gaps = ["Function [fade glow] [println] [[not found absent::call]]"];
    assert_eq!(gaps(&db), wanted_gaps);
    let wanted_outside = ["Function Call [[std mem drop]]"];
    assert_eq!(outside(&db), wanted_outside);

    let callers = |method: &str| {
        let script = format!(
            "?[name] := *body_gap{{owner_id, methods @ 'NOW'}}, is_in('{method}', methods), *function{{id: owner_id, name @ 'NOW'}}"
        );
        rows(&db, &script)
    };
    assert_eq!(callers("glow"), ["go"]);
    assert_eq!(callers("shine"), [""; 0]);

    // Lines above an item move it, and what its code names stays the same row
    let moved = TEXT.replace("pub const TOP", "// a comment\npub const TOP");
    let written = "?[count(owner_id)] := *body_link{owner_id}";
    let before = rows(&db, written);
    store(&db, folder.path(), &moved);
    assert_eq!(rows(&db, written), before);

    store(
        &db,
        folder.path(),
        &TEXT.replace("let other = Lamp::new();", ""),
    );
    assert_eq!(links(&db), wanted[1..]);
    assert_eq!(gaps(&db), wanted_gaps);
}
