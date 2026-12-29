//! An item that a macro call made has no text in a file, so nothing may read or change one for it.

use std::fs;

use ploke_db::helpers::graph_resolve_exact;
use ploke_db::{Database, DbError};
use syn_parser::try_run_phases_and_merge;

#[test]
fn an_item_without_a_text_is_no_place_in_a_file() {
    let dir = tempfile::tempdir().expect("a folder");
    let manifest = "[package]\nname = \"made\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    fs::create_dir(dir.path().join("src")).expect("src");
    fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    let file = dir.path().join("src/lib.rs");
    fs::write(&file, "pub fn written() {}\npub fn made() {}\n").expect("lib.rs");
    let mut output = try_run_phases_and_merge(dir.path()).expect("parsed");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("database");
    db.store_crate(graph, &trees).expect("stored");

    let as_made = r#"
?[id, at, span] := *function{id, at, name}, name == "made", span = null
:update function {id, at => span}
"#;
    db.raw_query_mut(as_made).expect("a row without a place");

    let find = |name| graph_resolve_exact(&db, "function", &file, &["crate".to_string()], name);
    let written = find("written").expect("the text is in the file");
    assert_eq!((written[0].start_byte, written[0].end_byte), (0, 19));
    match find("made") {
        Err(DbError::MadeByMacro { name }) => assert_eq!(name, "made"),
        other => panic!("expected the reason, got {other:?}"),
    }
}
