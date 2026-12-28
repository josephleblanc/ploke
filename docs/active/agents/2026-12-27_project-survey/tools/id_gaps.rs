//! Where the typed IDs prove less than they seem to. To run: copy to crates/ingest/syn_parser/examples/, then
//! `cargo run -p syn_parser --features typed_type_graph,convert_keyword_2015 --example id_gaps -- <empty dir>`
use std::{fs, path::PathBuf};
use syn_parser::{GraphAccess, parser::nodes::{AsAnyNodeId, FunctionNodeId, GraphNode, ModuleKind, PrimaryNodeId, StructNodeId}};
fn main() {
    let d = PathBuf::from(std::env::args().nth(1).unwrap()).join("gaps"); fs::create_dir_all(d.join("src")).unwrap();
    fs::write(d.join("Cargo.toml"), "[package]\nname = \"gaps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    fs::write(d.join("src/lib.rs"), "pub struct S;\nimpl S { pub const MAX: u8 = 1; pub const ONLY: u8 = 9; }\npub trait T { type Out; }\nimpl T for S { type Out = u8; }\npub const MAX: u16 = 3;\npub mod user { use crate::MAX; use crate::missing::Thing; }\n").unwrap();
    let mut out = syn_parser::try_run_phases_and_merge(&d).unwrap();
    let trees = out.extract_module_trees(); let g = out.extract_merged_graph().unwrap();
    let owned: Vec<_> = g.relations().iter().filter(|r| r.kind_str().ends_with("AssociatedItem")).map(|r| r.target()).collect();
    let name = |id| g.consts().iter().map(|c| (c.id.as_any(), format!("const {} {:?}", c.name(), c.span))).chain(g.defined_types().iter().map(|t| (t.any_id(), t.name().to_string()))).find(|(i, _)| *i == id).map(|(_, n)| n).unwrap_or_else(|| id.to_string());
    println!("associated items in the graph:"); for o in &owned { println!("  {}", name(*o)); }
    for m in g.modules() { let (ModuleKind::Inline { items, .. } | ModuleKind::FileBased { items, .. }) = &m.module_def else { continue };
        println!("listed as items of module {:?}:", m.path);
        for i in items { let i = i.as_any(); let edge = g.relations().iter().any(|r| r.kind_str() == "Contains" && r.target() == i); println!("  {} | associated: {} | Contains edge: {edge}", name(i), owned.contains(&i)); } }
    for t in &trees { for r in t.tree_relations() { if r.rel().kind_str() == "ImportedBy" { println!("import link: {} -> {}", name(r.rel().source()), r.rel().target()); } } }
    let j = serde_json::to_string(&g.modules()[0].id).unwrap();
    println!("a module ID read back as a FunctionNodeId: {}", serde_json::from_str::<FunctionNodeId>(&j).is_ok());
    let p: Result<PrimaryNodeId, _> = serde_json::from_str(&format!("{{\"Struct\":{j}}}")); println!("a module ID read back as a StructNodeId: {}", p.is_ok_and(|p| StructNodeId::try_from(p).is_ok()));
}
