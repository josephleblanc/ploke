//! Shows which module links the parser builds and which reach the database. To run: copy to crates/ingest/ploke-transform/examples/, then
//! `cargo run -p ploke-transform --features syn_parser/typed_type_graph,syn_parser/convert_keyword_2015 --example mod_links -- <empty dir> [package dir]...`
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}};
use cozo::{Db, MemStorage, ScriptMutability};
use ploke_transform::{schema::create_schema_all, transform::transform_parsed_graph};
fn q(db: &Db<MemStorage>, s: &str) -> Vec<Vec<cozo::DataValue>> { db.run_script(s, BTreeMap::new(), ScriptMutability::Immutable).unwrap().rows }
fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();
    let d = args[0].join("links"); fs::create_dir_all(d.join("src/a")).unwrap();
    for (f, t) in [("Cargo.toml", "[package]\nname = \"links\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"), ("src/lib.rs", "pub mod a;\n#[path = \"other.rs\"]\npub mod p;\npub mod inline { pub fn i() {} }\n"),
        ("src/a/mod.rs", "pub mod b;\npub fn in_a() {}\n"), ("src/a/b.rs", "pub fn in_b() {}\n"), ("src/other.rs", "pub fn in_p() {}\n")] { fs::write(d.join(f), t).unwrap(); }
    show(&d, true);
    for p in &args[1..] { show(p, false); }
}
fn show(p: &Path, detail: bool) {
    println!("== {}", p.display());
    let mut out = syn_parser::try_run_phases_and_merge(p).unwrap();
    let trees = out.extract_module_trees();
    let graph = out.extract_merged_graph().unwrap();
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    for t in &trees { for r in t.tree_relations() { *n.entry(r.rel().kind_str()).or_default() += 1; } }
    println!("in the module trees: {n:?}");
    let mut n: BTreeMap<&str, usize> = BTreeMap::new();
    for r in syn_parser::GraphAccess::relations(&graph) { *n.entry(r.kind_str()).or_default() += 1; }
    println!("in the merged graph: {n:?}");
    let db = Db::new(MemStorage::default()).unwrap(); db.initialize().unwrap(); create_schema_all(&db).unwrap();
    transform_parsed_graph(&db, graph, &trees).unwrap();
    for r in q(&db, "?[k, count(s)] := *syntax_edge{relation_kind: k, source_id: s @ 'NOW'}") { println!("in the database: {r:?}"); }
    if detail { for r in q(&db, "file[id] := *file_mod{owner_id: id @ 'NOW'}\n?[name, path, kind, id] := *module{id, name, path @ 'NOW'}, file[id], kind = 'file'\n?[name, path, kind, id] := *module{id, name, path @ 'NOW'}, not file[id], kind = 'line or inline'") { println!("module {r:?}"); } }
}
