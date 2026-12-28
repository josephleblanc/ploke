//! Stores packages and compares the row counts with the graph. To run: copy to crates/ingest/ploke-transform/examples/, then
//! `cargo run -p ploke-transform --features syn_parser/typed_type_graph,syn_parser/convert_keyword_2015 --example store_counts -- <package dir>...`
use std::{collections::BTreeMap, path::Path};
use cozo::{Db, MemStorage, ScriptMutability};
use ploke_transform::{schema::create_schema_all, transform::transform_parsed_graph};
use syn_parser::GraphAccess;
fn count(db: &Db<MemStorage>, table: &str) -> i64 {
    let rows = db.run_script(&format!("?[count(id)] := *{table}{{id @ 'NOW'}}"), BTreeMap::new(), ScriptMutability::Immutable).unwrap().rows;
    rows[0][0].get_int().unwrap()
}
fn main() {
    for dir in std::env::args().skip(1) {
        let name = dir.trim_end_matches('/').rsplit('/').next().unwrap().to_string();
        let mut out = match syn_parser::try_run_phases_and_merge(Path::new(&dir)) { Ok(out) => out, Err(_) => { println!("{name} not parsed"); continue } };
        let trees = out.extract_module_trees();
        let graph = out.extract_merged_graph().unwrap();
        let skipped = graph.skipped_targets.len();
        let want = [("function", graph.functions().len()), ("module", graph.modules().len()), ("impl", graph.impls().len()), ("trait", graph.traits().len()),
            ("const", graph.consts().len()), ("static", graph.statics().len()), ("macro", graph.macros().len()), ("import", graph.use_statements().len())];
        let db = Db::new(MemStorage::default()).unwrap(); db.initialize().unwrap(); create_schema_all(&db).unwrap();
        let start = std::time::Instant::now();
        if let Err(e) = transform_parsed_graph(&db, graph, &trees) { println!("{name} STORE FAILED {}", e.to_string().chars().take(300).collect::<String>()); continue }
        let bad: Vec<_> = want.iter().map(|(t, n)| (*t, *n as i64, count(&db, t))).filter(|(_, a, b)| a != b).collect();
        println!("{name} trees={} skipped={skipped} fn={} ms={} {}", trees.len(), want[0].1, start.elapsed().as_millis(), if bad.is_empty() { "equal".into() } else { format!("DIFFERENT {bad:?}") });
    }
}
