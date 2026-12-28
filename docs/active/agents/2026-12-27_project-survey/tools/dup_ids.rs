//! Lists items of one package that share an ID. To run: copy to crates/ingest/ploke-transform/examples/, then
//! `cargo run --release -p ploke-transform --features syn_parser/typed_type_graph,syn_parser/convert_keyword_2015 --example dup_ids -- <package dir>...`
use std::{collections::HashMap, path::Path};
use syn_parser::{
    GraphAccess,
    parser::nodes::{AsAnyNodeId, GraphNode},
};
fn main() {
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Ok(files) = syn_parser::try_run_phases_and_resolve(path) else {
            println!("{name} parse_err");
            continue;
        };
        let mut seen: HashMap<String, (usize, String)> = HashMap::new();
        for f in &files {
            let file = f
                .file_path
                .strip_prefix(path)
                .unwrap_or(&f.file_path)
                .display()
                .to_string();
            let mut add = |id: String, what: String| {
                let e = seen.entry(id).or_insert((0, format!("{what} {file}")));
                e.0 += 1;
            };
            for n in f.functions() {
                add(n.id.as_any().to_string(), format!("function {}", n.name));
            }
            for n in f.defined_types() {
                add(n.any_id().to_string(), format!("type {}", n.name()));
            }
            for n in f.consts() {
                add(n.id.as_any().to_string(), format!("const {}", n.name));
            }
            for n in f.statics() {
                add(n.id.as_any().to_string(), format!("static {}", n.name));
            }
            for n in f.macros() {
                add(n.id.as_any().to_string(), format!("macro {}", n.name));
            }
            for n in f.modules() {
                add(n.id.as_any().to_string(), format!("module {}", n.name));
            }
            for n in f.use_statements() {
                add(
                    n.id.as_any().to_string(),
                    format!("import {}", n.source_path.join("::")),
                );
            }
            for n in f.impls() {
                add(n.id.as_any().to_string(), "impl".into());
                for m in &n.methods {
                    add(m.id.as_any().to_string(), format!("method {}", m.name));
                }
            }
            for n in f.traits() {
                add(n.id.as_any().to_string(), format!("trait {}", n.name));
                for m in &n.methods {
                    add(m.id.as_any().to_string(), format!("method {}", m.name));
                }
            }
        }
        let mut dups: Vec<_> = seen.into_values().filter(|(n, _)| *n > 1).collect();
        dups.sort();
        for (n, what) in &dups {
            println!("{name} dup x{n} {what}");
        }
        println!("{name} done {}", dups.len());
    }
}
