//! Counts what one package's graph keeps, and times each stage. Best of N runs.
//! To run: copy to crates/ingest/ploke-transform/examples/, then
//! `cargo run --release -p ploke-transform --features syn_parser/typed_type_graph,syn_parser/convert_keyword_2015 --example pkg_counts -- <package dir>...`
use std::{path::Path, time::Instant};
use syn_parser::{GraphAccess};

fn main() {
    let store = std::env::var("STORE").is_ok();
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let start = Instant::now();
        let files = match syn_parser::try_run_phases_and_resolve(path) {
            Ok(files) => files,
            Err(e) => { println!("{name} parse_err {}", format!("{e}").replace('\n', " ").chars().take(150).collect::<String>()); continue }
        };
        let parse = start.elapsed().as_millis();
        let parsed_fns: usize = files.graphs.iter().map(fns).sum();
        let file_count = files.graphs.len();
        let start = Instant::now();
        let mut out = match syn_parser::merge_parsed_files(files) {
            Ok(out) => out,
            Err(e) => { println!("{name} merge_err {}", format!("{e}").replace('\n', " ").chars().take(150).collect::<String>()); continue }
        };
        let merge = start.elapsed().as_millis();
        let graph = out.extract_merged_graph().unwrap();
        let trees = out.extract_module_trees();
        let kept_files = graph.modules().iter().filter(|m| m.is_file_based()).count();
        let kept_fns = fns(&graph);
        let types = graph.type_graph().len();
        let count = trees.len();
        let mut stored = 0;
        if store {
            let db = cozo::Db::new(cozo::MemStorage::default()).unwrap();
            db.initialize().unwrap();
            ploke_transform::schema::create_schema_all(&db).unwrap();
            let start = Instant::now();
            if let Err(e) = ploke_transform::transform::transform_parsed_graph(&db, graph, &trees) {
                println!("{name} store_err {}", format!("{e}").chars().take(150).collect::<String>()); continue
            }
            stored = start.elapsed().as_millis();
        }
        println!("{name} ok targets={count} files={kept_files}/{file_count} fns={kept_fns}/{parsed_fns} types={types} parse={parse} merge={merge} store={stored}");
    }
}
fn fns(g: &syn_parser::ParsedCodeGraph) -> usize {
    g.functions().len()
        + g.impls().iter().map(|i| i.methods.len()).sum::<usize>()
        + g.traits().iter().map(|t| t.methods.len()).sum::<usize>()
}
