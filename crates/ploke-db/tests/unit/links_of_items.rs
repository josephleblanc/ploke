//! Walks a package from its root by `neighbors`, and compares the links of every item with the table of links.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use ploke_db::helpers::{graph_resolve_edges, graph_resolve_exact, keep_modules_at};
use ploke_db::neighbors::neighbors;
use ploke_db::{Database, NodeType, to_uuid};
use syn_parser::try_run_phases_and_merge;
use uuid::Uuid;

/// A file with two `mod` lines, items inside the value of a const and a static, impls of types here and elsewhere.
const FILES: [(&str, &str); 4] = [
    (
        "Cargo.toml",
        "[package]\nname = \"linked\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    ),
    (
        "src/lib.rs",
        r#"
pub struct Lamp;
const _: () = {
    pub struct Hidden;
    impl Hidden { fn hide(&self) {} }
    mod inner { pub const SIZE: usize = { fn in_size() -> usize { 1 } in_size() }; }
};
pub static TABLE: [u8; 1] = { const fn one() -> u8 { 1 } [one()] };
pub fn outer() { struct InCode; impl InCode { fn deepest() { const LEVEL: u8 = 1; } } }
#[cfg(unix)]
#[path = "deep/shared.rs"]
pub mod sys;
#[cfg(windows)]
#[path = "deep/shared.rs"]
pub mod sys_windows;
pub mod deep;
pub trait Shine { const WATTS: usize; type Color; fn shine(&self) {} }
impl Shine for Lamp { const WATTS: usize = 1; type Color = u8; }
impl<T> Shine for Vec<T> { const WATTS: usize = 2; type Color = u8; }
impl<T: Copy> From<T> for Lamp { fn from(_: T) -> Self { Lamp } }
"#,
    ),
    (
        "src/deep/mod.rs",
        "pub fn in_deep() {}\nimpl crate::Lamp { pub fn far() {} }\n",
    ),
    (
        "src/deep/shared.rs",
        "pub fn in_shared() {}\npub mod below { pub fn at_the_end() {} }\n",
    ),
];

type Links = BTreeSet<(Uuid, Uuid, String)>;

fn ids(db: &Database, script: &str) -> BTreeSet<Uuid> {
    let rows = db.raw_query(script).expect("ids").rows;
    rows.iter()
        .map(|row| to_uuid(&row[0]).expect("an ID"))
        .collect()
}

#[test]
fn a_lookup_gives_every_link_of_an_item() {
    let folder = tempfile::tempdir().expect("temporary folder");
    let root = fs::canonicalize(folder.path()).expect("folder");
    fs::create_dir_all(root.join("src/deep")).expect("folder");
    for (path, text) in FILES {
        fs::write(root.join(path), text).expect("write file");
    }
    let mut parsed = try_run_phases_and_merge(&root).expect("the package parses");
    let graph = parsed.extract_merged_graph().expect("graph");
    let db = Database::init_with_schema().expect("empty database");
    db.store_crate(graph, &parsed.extract_module_trees())
        .expect("stored");

    // The kinds of items that have a name
    let mut named = BTreeSet::new();
    for kind in NodeType::primary_and_assoc_nodes() {
        let table = kind.relation_str();
        named.extend(ids(&db, &format!("?[id] := *{table}{{ id @ 'NOW' }}")));
    }
    let mut links: BTreeMap<Uuid, Links> = BTreeMap::new();
    let mut kinds = BTreeSet::new();
    let script = "?[source_id, target_id, relation_kind] := *syntax_edge{ source_id, target_id, relation_kind @ 'NOW' }";
    for row in db.raw_query(script).expect("links").rows {
        let [source, target] = [&row[0], &row[1]].map(|id| to_uuid(id).expect("an ID"));
        let kind = row[2].get_str().expect("a kind").to_string();
        if named.contains(&source) && named.contains(&target) {
            kinds.insert(kind.clone());
            let link = (target, source, kind.clone());
            links.entry(target).or_default().insert(link);
            // The answer about a trait leaves out its own items (F131)
            if kind != "TraitAssociatedItem" {
                links
                    .entry(source)
                    .or_default()
                    .insert((source, target, kind));
            }
        }
    }
    let covered: Vec<_> = kinds.iter().map(String::as_str).collect();
    let expected = [
        "CodeItem",
        "Contains",
        "CustomPath",
        "InitializerItem",
        "ResolvesToDefinition",
        "TraitAssociatedItem",
    ];
    assert_eq!(covered, expected);

    let lines = ids(
        &db,
        "?[line] := *syntax_edge{ source_id: line, relation_kind @ 'NOW' }, \
         relation_kind in ['ResolvesToDefinition', 'CustomPath']",
    );
    let mut to_visit: Vec<_> = ids(
        &db,
        "?[id] := *module{ id, path @ 'NOW' }, path == ['crate']",
    )
    .into_iter()
    .collect();
    assert_eq!(to_visit.len(), 1);
    let mut visited: BTreeSet<_> = to_visit.iter().copied().collect();
    while let Some(id) = to_visit.pop() {
        for mut item in neighbors(&db, id).expect("neighbors").children {
            if ["method", "assoc_const", "assoc_type"].contains(&item.kind) {
                item.module_path.pop();
            }
            let (kind, file, path) = (item.kind, &item.file_path, &item.module_path);
            let found = graph_resolve_exact(&db, kind, file, path, &item.name).expect("lookup");
            let found = match kind {
                "module" => keep_modules_at(&db, found, path).expect("modules"),
                _ => found,
            };
            assert!(!found.is_empty(), "{item:?}");
            let edges = graph_resolve_edges(&db, kind, file, path, &item.name).expect("edges");
            for found in found {
                let of_item = edges.iter().filter(|edge| edge.source_id == found.id);
                let of_item = of_item
                    .map(|edge| (edge.source_id, edge.target_id, edge.relation_kind.clone()));
                let expected = links.get(&found.id).cloned().unwrap_or_default();
                assert_eq!(of_item.collect::<Links>(), expected, "{item:?}");
                if visited.insert(found.id) {
                    to_visit.push(found.id);
                }
            }
        }
    }
    let missed: Vec<_> = named.difference(&visited).collect();
    let missed: Vec<_> = missed
        .into_iter()
        .filter(|id| !lines.contains(id))
        .collect();
    assert!(missed.is_empty(), "never reached: {missed:?}");
}
