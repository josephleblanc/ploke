//! Trait/type resolution and database check for one crate.
//! Not part of the build. To run: copy to crates/ingest/ploke-transform/examples/, then
//! `cargo run -p ploke-transform --features typed_type_graph --example db_audit -- <crate dir>`.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;
use cozo::{Db, MemStorage, ScriptMutability};
use serde_json::json;
use syn_parser::GraphAccess;
use syn_parser::parser::graph::ParsedCodeGraph;
use syn_parser::parser::nodes::{AnyTypeId, GraphNode};
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::type_nodes::TypeNode;
use syn_parser::resolve::type_resolution_v2::resolve_type_relations_after_tree;

fn q(db: &Db<MemStorage>, s: &str) -> Vec<Vec<cozo::DataValue>> {
    db.run_script(s, BTreeMap::new(), ScriptMutability::Immutable).map(|r| r.rows).unwrap_or_else(|e| panic!("{s}: {e}"))
}
fn main() {
    let p = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let name = p.file_name().unwrap().to_string_lossy().to_string();
    let t0 = Instant::now();
    let mut out = match syn_parser::try_run_phases_and_merge(&p) { Ok(o) => o, Err(_) => { println!("{}", json!({"name": name, "error": "parse"})); return } };
    let parse_ms = t0.elapsed().as_millis() as u64;
    let g: ParsedCodeGraph = out.extract_merged_graph().unwrap();
    let tree = out.extract_module_trees().remove(0);
    let t1 = Instant::now();
    let rep = match resolve_type_relations_after_tree(&g, &tree) { Ok(r) => r, Err(e) => { println!("{}", json!({"name": name, "error": format!("resolve: {e}")})); return } };
    let resolve_ms = t1.elapsed().as_millis() as u64;
    let mut trait_src: HashSet<AnyTypeId> = HashSet::new();
    let mut ord_src: HashSet<AnyTypeId> = HashSet::new();
    for r in &rep.relations { match r { TypeRelation::Trait { source, .. } => { trait_src.insert((*source).into()); } TypeRelation::Ordinary { source, .. } => { ord_src.insert((*source).into()); } } }
    let nodes: HashMap<AnyTypeId, &TypeNode> = g.type_graph().iter().map(|n| (n.id(), n)).collect();
    let mut traits: HashMap<&str, usize> = HashMap::new();
    for t in g.traits() { *traits.entry(t.name()).or_default() += 1; }
    let mut types: HashMap<&str, usize> = HashMap::new();
    for t in g.defined_types() { *types.entry(t.name()).or_default() += 1; }
    let path = |id: AnyTypeId| nodes.get(&id).and_then(|n| match n { TypeNode::Named(n) => Some((n.path.clone(), n.is_fully_qualified)), TypeNode::TraitBound(n) => Some((n.path.clone(), false)), _ => None });
    // name matches exactly one local definition => expected to resolve
    let mut c: BTreeMap<&str, usize> = BTreeMap::new();
    let mut ex = vec![]; let mut exo = vec![];
    let mut site = |kind: &'static str, id: AnyTypeId, c: &mut BTreeMap<&str, usize>| {
        let Some((pt, _)) = path(id) else { return };
        let last = pt.last().cloned().unwrap_or_default();
        let hit = trait_src.contains(&id);
        let ext = matches!(pt[0].as_str(), "std" | "core" | "alloc");
        match (traits.get(last.as_str()).copied().unwrap_or(0), hit) {
            (_, true) => *c.entry(if kind == "impl" { "impl_hit" } else { "bound_hit" }).or_default() += 1,
            (1, false) if !ext => { *c.entry(if kind == "impl" { "impl_miss" } else { "bound_miss" }).or_default() += 1; if ex.len() < 4 { ex.push(format!("{kind}:{}", pt.join("::"))); } }
            (0, false) | (1, false) => *c.entry(if kind == "impl" { "impl_external" } else { "bound_external" }).or_default() += 1,
            _ => *c.entry(if kind == "impl" { "impl_ambiguous_name" } else { "bound_ambiguous_name" }).or_default() += 1,
        }
    };
    for i in g.impls() { if let Some(t) = i.trait_type { site("impl", t.into(), &mut c); } else { *c.entry("impl_inherent").or_default() += 1; } }
    for n in g.type_graph() { if let TypeNode::TraitBound(b) = n { site("bound", b.id.into(), &mut c); } }
    for i in g.impls() { let id: AnyTypeId = i.self_type.into(); if let Some((pt, _)) = path(id) { let l = pt.last().cloned().unwrap_or_default(); let k = if ord_src.contains(&id) { "self_hit" } else if types.get(l.as_str()) == Some(&1) && !matches!(pt[0].as_str(), "std"|"core"|"alloc") { if exo.len() < 3 { exo.push(pt.join("::")); } "self_miss" } else { "self_other" }; *c.entry(k).or_default() += 1; } else { *c.entry("self_not_named").or_default() += 1; } }
    if std::env::var("NODB").is_ok() { println!("{}", json!({"name": name, "c": c, "ex": ex, "self_ex": exo, "parse_ms": parse_ms, "resolve_ms": resolve_ms})); return }
    let db = Db::new(MemStorage::default()).unwrap(); db.initialize().unwrap();
    ploke_transform::schema::create_schema_all(&db).unwrap();
    let t2 = Instant::now();
    if let Err(e) = ploke_transform::transform::transform_parsed_graph(&db, g, &tree) { println!("{}", json!({"name": name, "error": format!("transform: {e}")})); return }
    let transform_ms = t2.elapsed().as_millis() as u64;
    if let Ok(s) = std::env::var("QUERY") { for r in q(&db, &s) { println!("{r:?}"); } return }
    let mut ids: HashSet<String> = HashSet::new(); let mut rows = 0usize; let mut empty = vec![]; let mut dup: BTreeMap<String, usize> = BTreeMap::new();
    for r in q(&db, "::relations") {
        let rel = r[0].get_str().unwrap().to_string(); if rel.contains(':') { continue }
        let cols: Vec<String> = q(&db, &format!("::columns {rel}")).iter().map(|c| c[0].get_str().unwrap().to_string()).collect();
        let key = if cols.contains(&"id".to_string()) { "id" } else if cols.contains(&"type_id".to_string()) && !rel.contains("edge") && !rel.contains("relation") && rel != "type_use" { "type_id" } else { let n = q(&db, &format!("?[count({c})] := *{rel}{{{c}}}", c = cols[0]))[0][0].get_int().unwrap(); if n == 0 { empty.push(rel.clone()) } rows += n as usize; continue };
        let v = q(&db, &format!("?[x] := *{rel}{{{key}: x}}")); rows += v.len(); if v.is_empty() { empty.push(rel.clone()) }
        for x in v { if !ids.insert(x[0].to_string()) { *dup.entry(rel.clone()).or_default() += 1 } }
    }
    let mut dang: BTreeMap<String, usize> = BTreeMap::new();
    for rel in ["syntax_edge", "type_relation"] { for x in q(&db, &format!("?[s, t, k, sk, tk] := *{rel}{{source_id: s, target_id: t, relation_kind: k, source_kind: sk, target_kind: tk}}")) {
        for (i, w, kk) in [(0, "src", 3), (1, "tgt", 4)] { if !ids.contains(&x[i].to_string()) { *dang.entry(format!("{rel}/{}/{w}/{}", x[2].get_str().unwrap_or("?"), x[kk].get_str().unwrap_or("?"))).or_default() += 1; } } } }
    println!("{}", json!({"name": name, "c": c, "ex": ex, "self_ex": exo, "rows": rows, "dangling": dang, "dup_ids": dup, "empty": empty, "parse_ms": parse_ms, "resolve_ms": resolve_ms, "transform_ms": transform_ms}));
}
