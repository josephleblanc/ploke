//! The docs at the top of a file and those above an impl are found and shown without the code below them.

use std::fs;

use ploke_core::{ItemDocs, ItemText};
use ploke_db::Database;
use ploke_db::multi_embedding::hnsw_ext::HnswExt;
use syn_parser::try_run_phases_and_merge;

const LIB: &str = r#"//! Lamps for houses.
//!
//!     let lamp = Lamp;

pub mod rooms;
pub mod plain;
pub struct Lamp;

/// Prices of lamps.
impl Lamp {
    /// Of one.
    pub fn price(&self) -> u32 { 1 }
}
impl Clone for Lamp { fn clone(&self) -> Self { Lamp } }
macro_rules! priced { ($Name:ident) => {
    pub struct $Name;
    /// Prices that a macro made.
    impl $Name { pub fn made_price(&self) -> u32 { 2 } }
} }
priced!(Desk);
"#;
const ROOMS: &str = r#"#![allow(dead_code)]
//! Rooms with lamps.
pub mod attic {
    //! Seen with the code, as an item of the file.
    pub struct Box;
    /** Never moved.
    Not once. */
    impl !Send for Box {}
}
"#;

fn stored() -> (tempfile::TempDir, Database) {
    let folder = tempfile::tempdir().expect("a folder");
    let manifest = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    fs::create_dir(folder.path().join("src")).expect("src");
    for (file, text) in [
        ("Cargo.toml", manifest),
        ("src/lib.rs", LIB),
        ("src/rooms.rs", ROOMS),
        ("src/plain.rs", "pub fn nothing_to_say() {}\n"),
    ] {
        fs::write(folder.path().join(file), text).expect("a file");
    }
    let mut output = try_run_phases_and_merge(folder.path()).expect("parsed");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("database");
    db.store_crate(graph, &trees).expect("stored");
    (folder, db)
}

fn docs_in(items: Vec<ItemText>) -> Vec<ItemDocs> {
    let docs = items.into_iter().filter_map(|item| match item {
        ItemText::Docs(docs) => Some(docs),
        ItemText::InFile(_) | ItemText::Made(_) => None,
    });
    docs.collect()
}

#[test]
fn docs_of_files_and_impls_have_their_place_and_no_code() {
    let (folder, db) = stored();
    let all = db.get_all_snippet_nodes().expect("items");
    let items = all.len();
    let docs = docs_in(all);
    let ids: Vec<_> = docs.iter().map(|docs| docs.id).collect();
    let shown = db.get_snippet_context_nodes_ordered(ids.clone());
    let shown = shown.expect("the docs by their IDs");

    let mut found = Vec::new();
    for ((item, paths), docs) in shown.iter().zip(&docs) {
        let ItemText::Docs(item) = item else {
            panic!("{item:?} for {docs:?}");
        };
        assert_eq!((item.id, &item.text), (docs.id, &docs.text));
        assert_eq!(paths.file, docs.file_path.display().to_string());
        let file = docs
            .file_path
            .strip_prefix(folder.path().canonicalize().unwrap());
        let source = fs::read_to_string(&docs.file_path).expect("the file");
        let first = docs.start_byte.map(|start| source[start..].lines().next());
        found.push((
            file.expect("in the package").display().to_string(),
            paths.canon.clone(),
            docs.name.clone(),
            docs.text.clone(),
            first.map(|line| line.expect("a line").to_string()),
        ));
    }
    found.sort();
    let row = |file: &str, canon: &str, name: &str, text: &str, first: Option<&str>| {
        let [file, canon, name, text] = [file, canon, name, text].map(str::to_string);
        (file, canon, name, text, first.map(str::to_string))
    };
    assert_eq!(
        found,
        [
            row(
                "src/lib.rs",
                "crate",
                "crate",
                "//! Lamps for houses.\n//!\n//! let lamp = Lamp;",
                None
            ),
            row(
                "src/lib.rs",
                "crate::Desk",
                "Desk",
                "/// Prices that a macro made.\nimpl Desk",
                None
            ),
            row(
                "src/lib.rs",
                "crate::Lamp",
                "Lamp",
                "/// Prices of lamps.\nimpl Lamp",
                Some("/// Prices of lamps.")
            ),
            row(
                "src/rooms.rs",
                "crate::rooms",
                "rooms",
                "//! Rooms with lamps.",
                None
            ),
            row(
                "src/rooms.rs",
                "crate::rooms::attic::Box",
                "!Send for Box",
                "/// Never moved.\n///     Not once.\nimpl !Send for Box",
                Some("/** Never moved.")
            ),
        ]
    );

    // Between items, in the order that was asked for, and each time that it was asked for
    let all = db.get_all_snippet_nodes().expect("items");
    let mut mixed: Vec<_> = all.iter().rev().map(|item| item.id()).collect();
    mixed.push(mixed[0]);
    mixed.insert(1, uuid::Uuid::from_u128(1));
    let shown = db.get_item_texts_ordered(mixed.clone()).expect("texts");
    mixed.remove(1);
    let shown: Vec<_> = shown.iter().map(|item| item.id()).collect();
    assert_eq!(shown, mixed);

    // What gets a vector is as before
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    let pending = db.list_pending().expect("pending");
    assert_eq!(pending.len(), items - docs.len());
    assert!(pending.iter().all(|item| !ids.contains(&item.id)));
}
