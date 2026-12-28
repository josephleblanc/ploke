//! Counts repeated relations and shared item IDs for each package, as the `validate` feature would find them, but in linear time.
//! To run: copy to crates/ingest/ploke-transform/examples/, then
//! `cargo run -p ploke-transform --features syn_parser/typed_type_graph,syn_parser/convert_keyword_2015 --example dup_rels -- <package dir>...`
use std::{collections::{BTreeMap, HashMap, HashSet}, path::Path};
use syn_parser::GraphAccess;
fn main() {
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Ok(files) = syn_parser::try_run_phases_and_resolve(path) else { println!("{name}\tparse_err"); continue };
        let mut kinds: BTreeMap<&'static str, usize> = BTreeMap::new();
        let mut seen = HashSet::new();
        let mut total = 0usize;
        let mut edition2015 = false;
        for f in &files {
            for r in f.relations() { total += 1; if !seen.insert(*r) { *kinds.entry(r.kind_str()).or_default() += 1; } }
            if let Some(c) = &f.crate_context { edition2015 |= c.root_path.join("Cargo.toml").exists() && cargo_edition(&c.root_path) }
        }
        let mut types: HashMap<String, usize> = HashMap::new();
        for f in &files { for t in f.type_graph() { *types.entry(t.id().to_string()).or_default() += 1; } }
        let dup_types = types.values().filter(|n| **n > 1).count();
        let merged = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| syn_parser::merge_parsed_files(files)));
        let mut tree_dups: BTreeMap<&'static str, usize> = BTreeMap::new();
        let state = match &merged { Err(_) => "merge_panic", Ok(Err(_)) => "merge_err", Ok(Ok(out)) => {
            for t in &out.module_trees { let mut s = HashSet::new(); for r in t.tree_relations() { if !s.insert(*r.rel()) { *tree_dups.entry(r.rel().kind_str()).or_default() += 1; } } }
            "ok" } };
        println!("{name}\t{state}\trels={total}\tdup={kinds:?}\ttree_dup={tree_dups:?}\tdup_types={dup_types}\t2015={edition2015}");
    }
}
fn cargo_edition(root: &Path) -> bool { let t = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default(); !t.lines().any(|l| l.trim_start().starts_with("edition")) || t.contains("edition = \"2015\"") }
