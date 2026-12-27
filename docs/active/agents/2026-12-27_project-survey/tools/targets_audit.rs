//! Scratch audit: which files do a package's library and binaries share, and where is each mounted?
use serde_json::json; use std::collections::BTreeMap; use std::path::PathBuf; use std::time::Instant;
use syn_parser::{GraphAccess, ParsedCodeGraph, discovery::TargetKind};
fn main() {
    let p = PathBuf::from(std::env::args().nth(1).unwrap()); let name = p.file_name().unwrap().to_string_lossy().to_string();
    let t0 = Instant::now();
    let Ok(gs) = syn_parser::try_run_phases_and_resolve(&p) else { println!("{}", json!({"name": name, "error": "parse"})); return };
    let parse_ms = t0.elapsed().as_millis() as u64;
    let ctx = gs.iter().find_map(|g| g.crate_context.clone()).unwrap();
    let targets: Vec<_> = ctx.targets.iter().filter(|t| matches!(t.kind, TargetKind::Lib | TargetKind::Bin)).cloned().collect();
    let part = ParsedCodeGraph::partition_by_selected_roots(gs.clone()).unwrap();
    let mut lib: BTreeMap<PathBuf, String> = BTreeMap::new(); let mut rows = vec![]; let libname = targets.iter().find(|t| matches!(t.kind, TargetKind::Lib)).map(|t| t.name.replace('-', "_"));
    let mut order = targets.clone(); order.sort_by_key(|t| !matches!(t.kind, TargetKind::Lib));
    for t in &order {
        let t1 = Instant::now();
        let r = part.merge_for_root(&t.root).and_then(|mut m| { let k = m.build_tree_and_prune_for_root_path(&t.root).map_err(|e| syn_parser::error::SynParserError::InternalState(e.to_string()))?; Ok((m, k)) });
        let ms = t1.elapsed().as_millis() as u64;
        let Ok((m, _)) = r else { rows.push(json!({"t": t.name, "err": r.err().map(|e| e.to_string().chars().take(120).collect::<String>())})); continue };
        let f: BTreeMap<PathBuf, String> = m.modules().iter().filter_map(|x| x.file_path().map(|f| (f.to_path_buf(), x.path.join("::")))).collect();
        if matches!(t.kind, TargetKind::Lib) { lib = f.clone(); }
        let shared = f.keys().filter(|k| lib.contains_key(*k)).count(); let moved = f.iter().filter(|(k, v)| lib.get(*k).is_some_and(|x| x != *v)).count();
        let uses = m.use_statements().iter().filter(|u| libname.is_some() && u.source_path().first().cloned() == libname).count();
        rows.push(json!({"t": t.name, "lib": matches!(t.kind, TargetKind::Lib), "files": f.len(), "shared": shared, "moved": moved, "uses_lib": uses, "fns": m.functions().len(), "link_ms": ms}));
    }
    let union = ParsedCodeGraph::merge_union_graph_and_prune_tree(gs).map(|_| "ok".to_string()).unwrap_or_else(|e| e.to_string().chars().take(140).collect());
    println!("{}", json!({"name": name, "parse_ms": parse_ms, "targets": rows, "union": union}));
}
