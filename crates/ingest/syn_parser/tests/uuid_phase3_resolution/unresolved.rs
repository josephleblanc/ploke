//! Every `use`, type path and macro call that is not linked is reported with its cause.

use std::collections::BTreeMap;

use syn_parser::parser::nodes::MacroCallOwner;
use syn_parser::resolve::type_resolution_v2::resolve_type_relations_after_tree;
use syn_parser::{GraphAccess, ParsedCodeGraph, resolve::module_tree::ModuleTree};

fn parse(edition: &str, files: &[(&str, &str)]) -> (ParsedCodeGraph, ModuleTree) {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest = format!(
        "[package]\nname = \"gaps\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n\
         [dependencies]\nother-crate = \"1\"\nother-crate-b = \"1\"\n[dev-dependencies]\ntest-tool = \"1\"\n"
    );
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (name, text) in files {
        std::fs::write(dir.path().join("src").join(name), text).expect("source");
    }
    let mut output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
    let tree = output.extract_module_trees().remove(0);
    (output.extract_merged_graph().expect("a graph"), tree)
}

/// The cause for each path, as a label.
fn causes(graph: &ParsedCodeGraph, tree: &ModuleTree) -> BTreeMap<String, &'static str> {
    let mut found = BTreeMap::new();
    for unresolved in tree.unresolved_imports() {
        let import = graph.use_statements().iter();
        let import = import
            .filter(|import| import.id == unresolved.import)
            .collect::<Vec<_>>();
        let path = import[0].source_path().join("::");
        found.insert(format!("use {path}"), unresolved.cause.label());
    }
    let report = resolve_type_relations_after_tree(graph, tree).expect("types resolve");
    for unresolved in &report.unresolved {
        found.insert(unresolved.path.join("::"), unresolved.cause.label());
    }
    found
}

#[test]
fn every_gap_has_a_cause() {
    let lib = r#"
mod made { macro_rules! make { () => { pub struct Made; } } make!(); }
mod plain { pub struct Real; pub enum Pick { One } pub fn act() {} }
pub mod tree { pub mod branch { pub struct Leaf; } }
pub mod other_crate_b { pub struct Same; }
mod user { use crate::other_crate_b; }

use made::Made;
use other_crate::Thing;
use test_tool::Tool;
use plain::Real;
use plain::Pick::One;
use plain::Absent;
use tree::branch;
pub use std::fmt::Debug;

pub trait Shape { type Unit; fn unit(&self) -> Self::Unit; }
pub struct Uses<T: Shape + Clone + Debug> {
    real: Real,
    leaf: branch::Leaf,
    built_in: u8,
    prelude: Option<Thing>,
    projection: T::Unit,
    made: Made,
    function: plain::act,
    nothing: Nowhere,
}
"#;
    let (graph, tree) = parse("2021", &[("lib.rs", lib)]);
    let expected = [
        ("Clone", "other crate"),
        ("Debug", "other crate"),
        ("Made", "macro?"),
        ("Nowhere", "not found"),
        ("Option", "other crate"),
        ("Self", "needs types"),
        ("Self::Unit", "needs types"),
        ("T::Unit", "needs types"),
        ("Thing", "other crate"),
        ("plain::act", "other kind"),
        ("u8", "builtin"),
        ("use made::Made", "macro?"),
        ("use other_crate::Thing", "other crate"),
        ("use plain::Absent", "not found"),
        ("use plain::Pick::One", "inside item"),
        ("use std::fmt::Debug", "other crate"),
        ("use test_tool::Tool", "other crate"),
    ];
    let expected = expected.map(|(path, cause)| (path.to_string(), cause));
    assert_eq!(causes(&graph, &tree), BTreeMap::from(expected));
}

#[test]
fn macro_calls_are_recorded_where_items_can_stand() {
    let lib = r#"
mod file;
outer! {}
#[cfg(windows)] never!();
pub struct S;
impl S { in_impl!(); }
pub trait T { in_trait!(); }
pub fn f() { statement!(); statement! {} }
"#;
    for edition in ["2015", "2021"] {
        let files = [("lib.rs", lib), ("file.rs", "some::in_file!();\n")];
        let (graph, _) = parse(edition, &files);
        let mut calls: Vec<_> = graph
            .macro_calls()
            .iter()
            .map(|call| {
                let owner = match call.owner {
                    MacroCallOwner::Module(id) => {
                        graph.get_module_checked(id).unwrap().name.as_str()
                    }
                    MacroCallOwner::Impl(_) => "impl",
                    MacroCallOwner::Trait(_) => "trait",
                };
                format!("{} in {owner}", call.path.join("::"))
            })
            .collect();
        calls.sort();
        let expected = [
            "in_impl in impl",
            "in_trait in trait",
            "outer in crate",
            "some::in_file in file",
        ];
        assert_eq!(calls, expected, "edition {edition}");
    }
}

#[test]
fn an_item_of_another_target_is_reported_once() {
    let files = [
        ("lib.rs", "pub fn library(a: Nowhere) {}\n"),
        ("main.rs", "fn program(a: Nothing) {}\nfn main() {}\n"),
    ];
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest = "[package]\nname = \"gaps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (name, text) in files {
        std::fs::write(dir.path().join("src").join(name), text).expect("source");
    }
    let mut output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
    let graph = output.extract_merged_graph().expect("a graph");
    let mut paths: Vec<_> = output
        .extract_module_trees()
        .iter()
        .flat_map(|tree| causes(&graph, tree).into_keys())
        .collect();
    paths.sort();
    assert_eq!(paths, ["Nothing", "Nowhere"]);
}

#[test]
fn a_type_path_follows_file_modules_and_prefers_local_names() {
    let lib = r#"
mod file;
mod other_crate { pub struct Local; }
pub struct Uses(file::InFile, file::nested::Deep, other_crate::Local);
"#;
    let file = "pub struct InFile;\npub mod nested { pub struct Deep; }\n";
    let (graph, tree) = parse("2021", &[("lib.rs", lib), ("file.rs", file)]);
    assert_eq!(causes(&graph, &tree), BTreeMap::new());
}
