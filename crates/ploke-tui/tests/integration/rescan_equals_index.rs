//! After any change, a rescan and a full index each leave the rows that a fresh index would, and keyword search
//! then finds the same with the same scores. After the next indexing, the vectors are the same too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::Duration;

use ploke_core::RetrievalScope;
use ploke_db::Database;
use ploke_tui::app_state::{scan_for_change_for_test, scan_paths_for_change_for_test};

use uuid::Uuid;

use super::search_after_indexing::Indexed;

const LIB: &str = r#"
pub mod other;
pub mod doomed;
pub struct Lamp;
pub trait Shape {
    const SIDES: usize;
    const CORNERS: usize = 3;
    type Unit;
    fn area(&self) -> Self::Unit;
}
impl Lamp {
    pub const WATTS: u32 = 60;
    pub fn glow(&self) {}
}
impl Shape for Lamp {
    const SIDES: usize = 4;
    type Unit = u8;
    fn area(&self) -> u8 { 0 }
}
pub const FREE: u8 = 1;
macro_rules! local { () => {}; }
macro_rules! lamps {
    ($($name:ident)*) => {
        $( pub struct $name; impl $name { pub fn watts(&self) -> u8 { 60 } } )*
    };
}
lamps!(Desk Floor);
pub mod inner {
    pub struct Deep<T: Clone>(pub Vec<T>);
    impl<T: Clone> Deep<T> { pub const LEVEL: u8 = 2; }
}
"#;
const OTHER: &str = "use crate::Lamp;\npub fn other(lamp: &Lamp) -> Option<&Lamp> { Some(lamp) }\n";
const DOOMED: &str = "pub enum Doom { Near { days: u8 }, Far }\npub fn doomed() {}\n";

/// Every current row of the code graph. What search derives from it is left out.
fn graph_rows(db: &Database) -> BTreeMap<String, BTreeSet<String>> {
    let vectors = db.with_active_set(|set| set.rel_name.to_string()).unwrap();
    let derived = ["bm25_doc_meta", "embedding_set", "active_embedding_set"];
    rows_of(db, |relation| {
        !derived.contains(&relation) && !relation.starts_with(&vectors)
    })
}

/// The current embeddings, and the tables of the vector index.
fn vector_rows(db: &Database) -> BTreeMap<String, BTreeSet<String>> {
    let vectors = db.with_active_set(|set| set.rel_name.to_string()).unwrap();
    let rows = rows_of(db, |relation| relation.starts_with(&vectors));
    assert_eq!(rows.len(), 4, "{:?}", rows.keys());
    assert!(rows.values().all(|rows| !rows.is_empty()));
    rows
}

fn rows_of(db: &Database, wanted: impl Fn(&str) -> bool) -> BTreeMap<String, BTreeSet<String>> {
    let mut rows = BTreeMap::new();
    for relation in db.relations_vec().expect("relations") {
        if relation.contains(':') || !wanted(&relation) {
            continue;
        }
        let columns = db
            .raw_query(&format!("::columns {relation}"))
            .expect("columns");
        let columns = columns.rows.iter().map(|row| row[0].get_str().unwrap());
        let mut columns = columns.collect::<Vec<_>>();
        let all = columns.len();
        columns.retain(|name| *name != "at");
        let now = if columns.len() < all { "@ 'NOW'" } else { "" };
        let columns = columns.join(", ");
        let script = format!("?[{columns}] := *{relation} {{ {columns} {now} }}");
        let found = db.raw_query(&script).expect("rows").rows;
        rows.insert(
            relation,
            found.iter().map(|row| format!("{row:?}")).collect(),
        );
    }
    rows
}

pub(crate) fn assert_same_rows(label: &str, db: &Database, fresh: &Database) {
    let (current, expected) = (graph_rows(db), graph_rows(fresh));
    assert!(
        !expected["function"].is_empty(),
        "{label}: the fresh index is empty"
    );
    assert_equal(label, &current, &expected);
}

pub(crate) fn assert_same_vectors(label: &str, db: &Database, fresh: &Database) {
    assert_equal(label, &vector_rows(db), &vector_rows(fresh));
}

fn assert_equal(
    label: &str,
    current: &BTreeMap<String, BTreeSet<String>>,
    expected: &BTreeMap<String, BTreeSet<String>>,
) {
    for (relation, expected) in expected {
        let current = &current[relation];
        let lost = expected.difference(current).collect::<Vec<_>>();
        let left = current.difference(expected).collect::<Vec<_>>();
        assert!(
            lost.is_empty() && left.is_empty(),
            "{label}: `{relation}` lacks {lost:#?}\nand still has {left:#?}"
        );
    }
}

/// What keyword search finds for some words, with the bits of the scores. Equal scores come in any order.
async fn hits(indexed: &Indexed) -> Vec<BTreeSet<(Uuid, u32)>> {
    let rag = indexed.state.rag.as_ref().expect("rag service");
    let mut all = Vec::new();
    for query in [
        "lamp",
        "glow",
        "doomed",
        "pub fn other",
        "const u8",
        "added helper",
    ] {
        let hits = rag.search_bm25_strict(query, 1000, RetrievalScope::LoadedWorkspace);
        let hits = hits.await.expect("keyword search").into_iter();
        all.push(hits.map(|(id, score)| (id, score.to_bits())).collect());
    }
    all
}

/// Indexes a package, changes it, then compares a rescan and a full index with a fresh index.
async fn check(label: &str, change: impl Fn(&Path)) {
    let files = [("lib.rs", LIB), ("other.rs", OTHER), ("doomed.rs", DOOMED)];
    let rescanned = Indexed::with_files(&files).await;
    let reindexed = rescanned.with_new_state();
    reindexed.index(true).await;

    let root = rescanned.source_file.parent().unwrap().parent().unwrap();
    change(root);
    let fresh = rescanned.with_new_state();
    fresh.index(true).await;

    let (tx, _rx) = tokio::sync::oneshot::channel();
    let paths = vec![rescanned.source_file.clone()];
    scan_paths_for_change_for_test(&rescanned.state, &rescanned.event_bus, paths, tx)
        .await
        .expect("scan");
    assert_same_rows(
        &format!("{label}, rescan"),
        &rescanned.state.db,
        &fresh.state.db,
    );
    let expected = hits(&fresh).await;
    assert!(expected.iter().any(|found| !found.is_empty()), "{label}");
    // As the app does after a scan.
    rescanned.index(false).await;
    assert_eq!(hits(&rescanned).await, expected, "{label}, rescan");
    let (now, new) = (&rescanned.state.db, &fresh.state.db);
    assert_same_vectors(&format!("{label}, rescan"), now, new);

    reindexed.index(true).await;
    assert_same_rows(
        &format!("{label}, full index"),
        &reindexed.state.db,
        &fresh.state.db,
    );
    assert_eq!(hits(&reindexed).await, expected, "{label}, full index");
    let (now, new) = (&reindexed.state.db, &fresh.state.db);
    assert_same_vectors(&format!("{label}, full index"), now, new);
}

fn write(root: &Path, file: &str, text: &str) {
    std::fs::write(root.join(file), text).expect("write source");
}

fn edit_lib(root: &Path, from: &str, to: &str) {
    assert!(LIB.contains(from));
    write(root, "src/lib.rs", &LIB.replace(from, to));
}

#[tokio::test]
async fn nothing_changed() {
    check("no change", |_| {}).await;
}

#[tokio::test]
async fn a_body_changed() {
    check("body", |root| {
        edit_lib(root, "fn glow(&self) {}", "fn glow(&self) { let _ = 1; }")
    })
    .await;
}

#[tokio::test]
async fn a_macro_changed() {
    check("macro", |root| edit_lib(root, "u8 { 60 }", "u8 { 40 }")).await;
}

#[tokio::test]
async fn a_macro_call_changed() {
    check("call", |root| {
        edit_lib(root, "lamps!(Desk Floor);", "lamps!(Floor Wall);")
    })
    .await;
}

#[tokio::test]
async fn a_comment_was_added() {
    check("comment", |root| {
        edit_lib(root, "pub struct Lamp;", "// new\npub struct Lamp;")
    })
    .await;
}

#[tokio::test]
async fn an_item_was_deleted() {
    check("deleted item", |root| {
        edit_lib(root, "pub const FREE: u8 = 1;", "")
    })
    .await;
}

#[tokio::test]
async fn an_associated_item_was_deleted() {
    check("deleted const", |root| {
        edit_lib(root, "pub const WATTS: u32 = 60;", "")
    })
    .await;
}

#[tokio::test]
async fn an_item_was_renamed_that_another_file_uses() {
    check("renamed", |root| {
        edit_lib(
            root,
            "pub struct Lamp;",
            "pub struct Lantern;\npub type Lamp = Lantern;",
        )
    })
    .await;
}

#[tokio::test]
async fn an_item_moved_to_another_file() {
    check("moved", |root| {
        edit_lib(root, "pub const FREE: u8 = 1;", "");
        write(
            root,
            "src/other.rs",
            &format!("{OTHER}pub const FREE: u8 = 1;\n"),
        );
    })
    .await;
}

#[tokio::test]
async fn a_file_was_added() {
    check("added file", |root| {
        edit_lib(root, "pub mod other;", "pub mod other;\npub mod added;");
        write(
            root,
            "src/added.rs",
            "pub fn added() {}\nimpl crate::Lamp { pub const NEW: u8 = 1; }\n",
        );
    })
    .await;
}

#[tokio::test]
async fn a_file_was_deleted() {
    check("deleted file", |root| {
        edit_lib(root, "pub mod doomed;\n", "");
        std::fs::remove_file(root.join("src/doomed.rs")).unwrap();
    })
    .await;
}

#[tokio::test]
async fn a_binary_was_added() {
    // No stored file changes, so comparing the stored files with the disk is not enough.
    check("added binary", |root| {
        std::fs::create_dir(root.join("src/bin")).unwrap();
        write(root, "src/bin/tool.rs", "fn main() {}\nfn helper() {}\n");
    })
    .await;
}

#[tokio::test]
async fn the_manifest_changed() {
    check("manifest", |root| {
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        write(root, "Cargo.toml", &manifest.replace("0.1.0", "0.2.0"));
    })
    .await;
}

#[tokio::test]
async fn the_package_was_renamed() {
    check("rename", |root| {
        let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        write(root, "Cargo.toml", &manifest.replace("lamps", "lanterns"));
    })
    .await;
}

/// Only the manifest of `house` changes, and with it which items `lamps_pkg` has: `middle` passes the feature on.
#[tokio::test]
async fn another_member_asks_for_other_features() {
    let lamps = "pub fn glow() {}\n\
        #[cfg(feature = \"bright\")] pub fn flash() {}\n\
        #[cfg(not(feature = \"bright\"))] pub fn dim() {}\n";
    let middle = "[features]\nup = [\"lamps_pkg/bright\"]\n[dependencies]\nlamps_pkg = { path = \"../lamps_pkg\" }\n";
    let house = "[dependencies]\nmiddle = { path = \"../middle\" }\n";
    let members = [
        ("lamps_pkg", "[features]\nbright = []\n", lamps),
        ("middle", middle, "pub use lamps_pkg::glow;\n"),
        ("house", house, "pub fn door() {}\n"),
    ];
    let asks =
        |features: &str| format!("[dependencies]\nmiddle = {{ path = \"../middle\"{features} }}\n");
    let up = ", features = [\"up\"]";
    let for_tests = asks("") + &*asks(up).replace("[dep", "[dev-dep");
    let steps = [
        ("switched on", asks(up), "flash glow"),
        // `cargo build` has one of them, `cargo test` the other
        ("on for tests only", for_tests, "dim flash glow"),
        ("on again", asks(up), "flash glow"),
        ("switched off", asks(""), "dim glow"),
    ];
    // The app scans everything, or only the package of a file that it has changed itself.
    for changed in [None, Some("house/Cargo.toml"), Some("house/src/lib.rs")] {
        let indexed = Indexed::members(&members).await;
        let root = indexed.root();
        let manifest = root.join("house/Cargo.toml");
        let text = std::fs::read_to_string(&manifest).expect("the manifest");
        for (step, asked, expected) in &steps {
            let label = format!("{step}, scan of {changed:?}");
            std::fs::write(&manifest, text.replace(house, asked)).expect("write");
            let (tx, _rx) = tokio::sync::oneshot::channel();
            let (state, bus) = (&indexed.state, &indexed.event_bus);
            match changed {
                None => scan_for_change_for_test(state, bus, tx).await,
                Some(file) => {
                    scan_paths_for_change_for_test(state, bus, vec![root.join(file)], tx).await
                }
            }
            .expect("scan");
            let fresh = indexed.with_new_state();
            fresh.index(true).await;
            for db in [&fresh.state.db, &indexed.state.db] {
                let script = "?[name] := *function { name @ 'NOW' }, name != 'door'";
                let names = db.raw_query(script).expect("names").rows;
                let names: Vec<_> = names.iter().filter_map(|row| row[0].get_str()).collect();
                assert_eq!(names.join(" "), *expected, "{label}");
            }
            assert_same_rows(&label, &indexed.state.db, &fresh.state.db);
        }
    }
}

/// Both scans want what is known of `lamps_pkg`, and both read `house` for the macro that it uses.
#[test]
fn two_scans_at_the_same_time_end_and_leave_the_rows_of_a_fresh_index() {
    let lamps = |bulb: &str| {
        format!(
            "#[macro_export]\nmacro_rules! lamp {{ ($name:ident) => {{\n\
             pub fn $name() -> &'static str {{ \"{bulb}\" }} }} }}\n"
        )
    };
    let house = "lamps_pkg::lamp!(porch);\npub fn door() {}\n";
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    let runtime = builder.worker_threads(4).enable_all().build();
    let runtime = runtime.expect("a runtime");
    let indexed = runtime.block_on(Indexed::workspace(&lamps("tungsten"), house));
    for round in 0..10 {
        std::fs::write(&indexed.source_file, lamps(&format!("bulb {round}"))).expect("write");
        let start = Arc::new(Barrier::new(2));
        let (done, results) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let (state, bus) = (indexed.state.clone(), indexed.event_bus.clone());
            let (start, done) = (start.clone(), done.clone());
            runtime.spawn(async move {
                start.wait();
                let (tx, _rx) = tokio::sync::oneshot::channel();
                let result = scan_for_change_for_test(&state, &bus, tx).await;
                done.send(result).expect("the test waits");
            });
        }
        for _ in 0..2 {
            match results.recv_timeout(Duration::from_secs(60)) {
                Ok(result) => result.expect("scan"),
                Err(error) => {
                    // Waiting for a scan that hangs would hide the failure.
                    runtime.shutdown_background();
                    panic!("round {round}: a scan did not end: {error}");
                }
            }
        }
        let _inside = runtime.enter();
        let fresh = indexed.with_new_state();
        runtime.block_on(fresh.index(true));
        assert_same_rows(
            &format!("round {round}"),
            &indexed.state.db,
            &fresh.state.db,
        );
    }
}
