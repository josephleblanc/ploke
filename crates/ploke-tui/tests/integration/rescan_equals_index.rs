//! After any change, a rescan and a full index each leave the rows that a fresh index would, and keyword search
//! then finds the same with the same scores.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ploke_core::RetrievalScope;
use ploke_db::Database;
use ploke_tui::app_state::scan_paths_for_change_for_test;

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
pub mod inner {
    pub struct Deep<T: Clone>(pub Vec<T>);
    impl<T: Clone> Deep<T> { pub const LEVEL: u8 = 2; }
    pub trait Hold<'a, T: Clone> {
        type Held<const N: usize>;
        fn hold<U: Clone>(&self, other: U);
    }
    pub type Many<T> = Vec<T>;
}
"#;
const OTHER: &str = "use crate::Lamp;\npub fn other(lamp: &Lamp) -> Option<&Lamp> { Some(lamp) }\n";
const DOOMED: &str = "pub enum Doom { Near { days: u8 }, Far }\npub fn doomed() {}\n";

/// Every current row of the code graph. What search derives from it is left out.
fn graph_rows(db: &Database) -> BTreeMap<String, BTreeSet<String>> {
    let vectors = db.with_active_set(|set| set.rel_name.to_string()).unwrap();
    let derived = [
        "bm25_doc_meta",
        "embedding_set",
        "active_embedding_set",
        &vectors,
    ];
    let mut rows = BTreeMap::new();
    for relation in db.relations_vec().expect("relations") {
        if relation.contains(':') || derived.contains(&relation.as_str()) {
            continue;
        }
        let columns = db
            .raw_query(&format!("::columns {relation}"))
            .expect("columns");
        let columns = columns.rows.iter().map(|row| row[0].get_str().unwrap());
        let columns = columns
            .filter(|name| *name != "at")
            .collect::<Vec<_>>()
            .join(", ");
        let script = format!("?[{columns}] := *{relation} {{ {columns} @ 'NOW' }}");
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
    for (relation, expected) in &expected {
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

    reindexed.index(true).await;
    assert_same_rows(
        &format!("{label}, full index"),
        &reindexed.state.db,
        &fresh.state.db,
    );
    assert_eq!(hits(&reindexed).await, expected, "{label}, full index");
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

/// Of a trait, a method, an associated type and an alias.
#[tokio::test]
async fn parameters_changed() {
    check("parameters", |root| {
        let changes = [
            ("Hold<'a, T: Clone>", "Hold<'a, 'b, T>"),
            ("hold<U: Clone>(&self, other: U)", "hold(&self)"),
            ("Held<const N: usize>", "Held<const M: u8, N>"),
            ("Many<T> = Vec<T>", "Many<S> = Vec<S>"),
        ];
        let lib = changes.iter().fold(LIB.to_string(), |lib, (from, to)| {
            assert!(lib.contains(from));
            lib.replace(from, to)
        });
        write(root, "src/lib.rs", &lib);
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
