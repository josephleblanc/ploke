//! An item that a macro call made has its text in the database, and no place in a file.

use std::fs;
use std::path::{Path, PathBuf};

use ploke_core::{EmbeddingData, ItemText, MadeItem};
use ploke_db::helpers::{find_item_texts, graph_resolve_exact};
use ploke_db::macro_calls::Place;
use ploke_db::multi_embedding::hnsw_ext::HnswExt;
use ploke_db::{Database, DbError, NodeType};
use syn_parser::try_run_phases_and_merge;
use uuid::Uuid;

const SOURCE: &str = r#"
macro_rules! lamp {
    ($name:ident) => { pub fn $name() { glow(stringify!($name)) } };
}
macro_rules! lamps {
    ($($name:ident)*) => { $( lamp!($name); )* };
}
macro_rules! as_is { ($($item:item)*) => { $($item)* }; }
lamp!(desk);
lamps!(floor wall);
as_is! { pub fn written() {} }
"#;

/// A database with the package, and the file `src/lib.rs`.
fn stored() -> (tempfile::TempDir, Database, PathBuf) {
    stored_from(SOURCE)
}

fn stored_from(source: &str) -> (tempfile::TempDir, Database, PathBuf) {
    let folder = tempfile::tempdir().expect("a folder");
    let manifest = "[package]\nname = \"made\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    fs::create_dir(folder.path().join("src")).expect("src");
    fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
    let file = folder.path().join("src/lib.rs");
    fs::write(&file, source).expect("lib.rs");
    let db = Database::init_with_schema().expect("database");
    scan(folder.path(), &db);
    (folder, db, file)
}

fn scan(folder: &Path, db: &Database) {
    let mut output = try_run_phases_and_merge(folder).expect("parsed");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    db.store_crate(graph, &trees).expect("stored");
}

fn find(db: &Database, file: &Path, name: &str) -> ItemText {
    let found = find_item_texts(db, "function", Some(file), &["crate".to_string()], name);
    let mut found = found.expect("the text");
    assert_eq!(found.len(), 1, "{name}");
    found.remove(0)
}

fn made(db: &Database, file: &Path, name: &str) -> MadeItem {
    match find(db, file, name) {
        ItemText::Made(item) => item,
        ItemText::InFile(item) => panic!("no file has {item:?}"),
        ItemText::Docs(item) => panic!("no docs were asked for: {item:?}"),
    }
}

#[test]
fn a_made_item_has_its_text_and_the_call_that_is_written() {
    let (_folder, db, file) = stored();
    for (name, call, written) in [
        ("desk", "lamp", "lamp!(desk);"),
        // `lamps!` made the call that made this one
        ("floor", "lamps", "lamps!(floor wall);"),
        ("wall", "lamps", "lamps!(floor wall);"),
    ] {
        let item = made(&db, &file, name);
        assert_eq!(item.name, name);
        let text: String = item.text.split_whitespace().collect();
        assert_eq!(text, format!("pubfn{name}(){{glow(stringify!({name}))}}"));
        assert_eq!(item.call.path, call);
        assert_eq!(item.call.file_path, file);
        assert_eq!(&SOURCE[item.call.start_byte..item.call.end_byte], written);
    }
}

#[test]
fn an_item_that_a_call_only_repeats_is_in_the_file() {
    let (_folder, db, file) = stored();
    let ItemText::InFile(EmbeddingData {
        start_byte,
        end_byte,
        ..
    }) = find(&db, &file, "written")
    else {
        panic!("the file has it");
    };
    assert_eq!(&SOURCE[start_byte..end_byte], "pub fn written() {}");
}

#[test]
fn a_made_item_is_no_place_in_a_file() {
    let (_folder, db, file) = stored();
    match graph_resolve_exact(&db, "function", &file, &["crate".to_string()], "floor") {
        Err(DbError::MadeByMacro { name, call }) => {
            let found = (name.as_str(), call.shown(), call.file_path);
            assert_eq!(found, ("floor", "lamps!".to_string(), file));
        }
        other => panic!("expected the reason, got {other:?}"),
    }
}

/// The indexer reads items in pages, and each page starts after the last ID of the one before.
#[test]
fn pages_have_made_and_written_items() {
    let (_folder, db, _file) = stored();
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    for size in 1..=5 {
        let (mut names, mut cursor) = (Vec::new(), Uuid::nil());
        loop {
            let page = db.get_rel_with_cursor(NodeType::Function, size, cursor);
            let page = page.expect("a page");
            assert!(page.len() <= size);
            let Some(last) = page.last_id else { break };
            cursor = last;
            names.extend(page.into_items().map(|item| item.name().to_string()));
        }
        names.sort();
        assert_eq!(names, ["desk", "floor", "wall", "written"], "{size}");
    }
}

/// The indexer lists all items once, and then reads each batch by its IDs.
#[test]
fn made_items_wait_for_an_embedding_with_their_text() {
    let (_folder, db, _file) = stored();
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    let pending = db.list_pending().expect("listed");
    let batch = db.read_pending(&pending).expect("read").into_iter();
    let functions = batch.filter(|part| part.ty == NodeType::Function);
    let mut texts: Vec<(String, String)> = functions
        .flat_map(|part| part.into_items())
        .map(|item| match item {
            ItemText::Made(item) => (item.name, item.text.split_whitespace().collect()),
            ItemText::InFile(item) => (item.name, String::new()),
            ItemText::Docs(item) => panic!("this source has no docs: {item:?}"),
        })
        .collect();
    texts.sort();
    let made = |name: &str| format!("pubfn{name}(){{glow(stringify!({name}))}}");
    let expected = [
        ("desk", made("desk")),
        ("floor", made("floor")),
        ("wall", made("wall")),
        // A file has its text
        ("written", String::new()),
    ];
    assert_eq!(texts, expected.map(|(name, text)| (name.to_string(), text)));

    let vector = vec![0.5; set.dims() as usize];
    let vectors = pending.iter().map(|item| (item.id, vector.clone()));
    db.update_embeddings_batch(vectors.collect())
        .expect("embedded");
    assert_eq!(db.list_pending().expect("listed"), []);
    let left = db.read_pending(&pending).expect("read");
    assert!(left.is_empty(), "embedded since they were listed: {left:?}");
}

/// The indexer lists all items at the start of a run, which can take minutes. What is changed or deleted by the time of
/// its batch must not get a vector of its old text.
#[test]
fn a_batch_has_made_items_as_they_are_by_then() {
    let (folder, db, file) = stored();
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    let pending = db.list_pending().expect("listed");
    let read = || {
        let batches = pending.chunks(1).map(|batch| db.read_pending(batch));
        let parts = batches.flat_map(|batch| batch.expect("read"));
        let made = parts.flat_map(|part| part.made).map(|item| {
            let text: String = item.text.split_whitespace().collect();
            (item.id, item.name, text)
        });
        let mut made: Vec<_> = made.collect();
        made.sort_by(|a, b| a.1.cmp(&b.1));
        made
    };
    let text = |does: &str, name: &str| format!("pubfn{name}(){{{does}(stringify!({name}))}}");
    let old = read();
    let texts: Vec<_> = old.iter().map(|(_, _, text)| text.as_str()).collect();
    assert_eq!(
        texts,
        ["desk", "floor", "wall"].map(|name| text("glow", name))
    );

    let source = SOURCE
        .replace("glow(", "dim(")
        .replace("floor wall", "floor");
    fs::write(&file, source).expect("lib.rs");
    scan(folder.path(), &db);
    let expected = old[..2]
        .iter()
        .map(|(id, name, _)| (*id, name.clone(), text("dim", name)));
    assert_eq!(read(), expected.collect::<Vec<_>>());
}

/// So that few batches need the calls. Within a kind, what is written in files comes first.
#[test]
fn the_items_of_one_call_wait_side_by_side() {
    let names: Vec<_> = (0..20).map(|n| format!("lamp_{n}")).collect();
    let halves = [names[..10].join(" "), names[10..].join(" ")];
    let written = names
        .iter()
        .map(|name| format!("pub fn own_{name}() {{}}\n"));
    let source = format!(
        "macro_rules! lamps {{ ($($name:ident)*) => {{ $( pub fn $name() {{ glow() }} pub struct $name; )* }}; }}\n\
        lamps!({}); lamps!({});\n{}",
        halves[0],
        halves[1],
        written.collect::<String>(),
    );
    let (_folder, db, _file) = stored_from(&source);
    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    let pending = db.list_pending().expect("listed");
    let parts = db.read_pending(&pending).expect("read");
    let place = |id: &Uuid| pending.iter().position(|item| item.id == *id);
    let with_made = || parts.iter().filter(|part| !part.made.is_empty());
    for part in with_made() {
        let last_written = part.v.iter().map(|item| place(&item.id)).max();
        let made = part
            .made
            .iter()
            .map(|item| (place(&item.id), item.call.start_byte));
        let mut made: Vec<_> = made.collect();
        made.sort();
        assert_eq!(made.len(), 20, "{:?}", part.ty);
        assert!(last_written < made.first().map(|first| first.0));
        let calls: Vec<_> = made.chunk_by(|a, b| a.1 == b.1).map(<[_]>::len).collect();
        assert_eq!(calls, [10, 10], "{:?}", part.ty);
    }
    assert_eq!(with_made().count(), 2);
}

/// Its text is the same for every type, so it would only be in the way of what is searched for.
#[test]
fn the_method_of_a_derive_is_stored_and_not_searched() {
    let source = "#[derive(Debug)] pub struct Lamp;\n\
        impl Lamp { pub fn glow(&self) {} }\n\
        pub trait Shine { fn shine(&self); fn dim(&self) {} }\n";
    let (_folder, db, _file) = stored_from(source);
    let rows = |query: &str| {
        let rows = db.raw_query(query).expect("a result").rows.into_iter();
        let text = |value: &cozo::DataValue| value.get_str().expect("a text").to_string();
        let rows: Vec<_> = rows
            .map(|row| row.iter().map(text).collect::<Vec<_>>().join(" "))
            .collect();
        rows
    };
    let methods = rows("?[name] := *method{ name @ 'NOW' }");
    assert_eq!(methods, ["dim", "fmt", "glow", "shine"]);
    let causes = rows(
        "?[path, item, method] := *macro_call{ id: call, path, place, on_id @ 'NOW' }, place == 'Derive', \
         *struct{ id: on_id, name: item @ 'NOW' }, *item_of_call{ item_id, call_id: call @ 'NOW' }, \
         *method{ id: item_id, name: method @ 'NOW' }",
    );
    assert_eq!(causes, ["Debug Lamp fmt"]);

    let set = db.with_active_set(|set| set.clone()).expect("the set");
    db.ensure_embedding_relation(&set).expect("embedding table");
    let page = db.get_rel_with_cursor(NodeType::Method, 100, Uuid::nil());
    let page = page.expect("a page").into_items();
    let mut names: Vec<_> = page.map(|item| item.name().to_string()).collect();
    names.sort();
    assert_eq!(names, ["dim", "glow", "shine"]);
    // With the struct, the trait and the module of the file.
    assert_eq!(db.count_pending_embeddings().expect("a count"), 6);
    // The same without the file, for the indexer and for the keyword index.
    assert_eq!(db.list_pending().expect("listed").len(), 5);
    let items = db.get_all_snippet_nodes().expect("items").into_iter();
    let mut names: Vec<_> = items.map(|item| item.name().to_string()).collect();
    names.sort();
    assert_eq!(names, ["Lamp", "Shine", "dim", "glow", "shine"]);
}

#[test]
fn a_call_in_a_type_hides_no_item() {
    let source = "macro_rules! two { () => { 1 + 1 }; }\npub type Lost = two!();\n";
    let (_folder, db, file) = stored_from(source);
    let found = ploke_db::macro_calls::gaps(&db).expect("gaps");
    assert_eq!(found.len(), 1);
    assert!(found[0].place == Place::Type);
    let module = ["crate".to_string()];
    let at = ploke_db::macro_calls::gaps_at(&db, &file, &module).expect("gaps");
    assert_eq!(at, []);

    let alias = db.raw_query("?[id] := *type_alias{ id @ 'NOW' }");
    let alias = ploke_db::to_uuid(&alias.expect("a result").rows[0][0]).expect("an ID");
    let inside = ploke_db::macro_calls::gaps_in(&db, alias).expect("gaps");
    assert_eq!(inside.gaps, found);
    let root = db.raw_query("?[id] := *module{ id @ 'NOW' }");
    let root = ploke_db::to_uuid(&root.expect("a result").rows[0][0]).expect("an ID");
    let inside = ploke_db::macro_calls::gaps_in(&db, root).expect("gaps");
    // It hides no item of the module, so the module only counts it
    assert_eq!(inside.gaps, []);
    let counted = inside.on_items.expect("a count");
    assert_eq!((counted.derives, counted.types), (0, 1));
    assert_eq!(counted.cause, found[0].cause);
}
