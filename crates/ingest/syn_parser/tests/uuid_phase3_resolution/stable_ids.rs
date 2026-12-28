//! An ID depends on the package and the item, not on the folder of the package or on the lines above the item.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use syn_parser::parser::graph::GraphNode;
use syn_parser::parser::nodes::AnyNodeId;
use syn_parser::{GraphAccess, ParsedCodeGraph};

const LIB: &str = r#"
pub mod inner;
pub struct Lamp<T>(T);
impl<T> Lamp<T> where T: Copy { pub fn first(&self) -> u8 { 1 } pub const WATT: u8 = 5; }
impl<T> Lamp<T> where T: Copy { pub fn second(&self) -> u8 { 2 } }
impl<T> Default for Lamp<T> where T: Default { fn default() -> Self { Lamp(T::default()) } }
impl Lamp<u8> { pub fn third(&self) {} }
"#;
const INNER: &str = "pub trait Glow { type Out; fn glow(&self) -> u8 { 0 } }\nuse super::Lamp;\n";

fn parse(root: &Path, edition: &str, lib: &str) -> ParsedCodeGraph {
    fs::create_dir_all(root.join("src")).expect("src");
    let manifest =
        format!("[package]\nname = \"still\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    fs::write(root.join("Cargo.toml"), manifest).expect("manifest");
    fs::write(root.join("src/lib.rs"), lib).expect("lib.rs");
    fs::write(root.join("src/inner.rs"), INNER).expect("inner.rs");
    let mut output = syn_parser::try_run_phases_and_merge(root).expect("the package parses");
    output.extract_merged_graph().expect("a graph")
}

#[test]
fn an_anonymous_const_elsewhere_changes_no_id() {
    let lib = |extra: &str| {
        format!(
            "pub mod inner;\npub struct Lamp;\npub mod other {{ {extra} }}\n\
             const _: () = {{ impl Lamp {{ pub fn first(&self) {{}} }} }};\n"
        )
    };
    for edition in ["2015", "2021"] {
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let one = parse(one.path(), edition, &lib(""));
        let two = parse(two.path(), edition, &lib("const _: () = ();"));
        assert_eq!(one.impls()[0].id, two.impls()[0].id, "{edition}");
        let methods = |graph: &ParsedCodeGraph| graph.impls()[0].methods[0].id;
        assert_eq!(methods(&one), methods(&two), "{edition}");
    }
}

/// The items with their IDs. An impl goes by the names of its methods.
fn ids(graph: &ParsedCodeGraph) -> BTreeMap<String, AnyNodeId> {
    let mut ids = BTreeMap::new();
    let mut add = |name: String, id: AnyNodeId| {
        assert!(
            ids.insert(name.clone(), id).is_none(),
            "two items called {name}"
        );
    };
    for node in graph.impls() {
        let methods: Vec<_> = node.methods.iter().map(|m| m.name.as_str()).collect();
        add(format!("impl with {}", methods.join(", ")), node.any_id());
        for item in node.associated_items() {
            add(format!("{:?} {}", item.kind(), item.name()), item.any_id());
        }
    }
    for node in graph.traits() {
        add(format!("trait {}", node.name), node.any_id());
        for item in node.associated_items() {
            add(format!("{:?} {}", item.kind(), item.name()), item.any_id());
        }
    }
    for node in graph.modules() {
        let kind = if node.is_decl() { "mod" } else { "module" };
        add(format!("{kind} {}", node.path.join("::")), node.any_id());
    }
    let types = graph.defined_types().iter().map(|n| n as &dyn GraphNode);
    let functions = graph.functions().iter().map(|n| n as &dyn GraphNode);
    let consts = graph.consts().iter().map(|n| n as &dyn GraphNode);
    let imports = graph.use_statements().iter().map(|n| n as &dyn GraphNode);
    for node in types.chain(functions).chain(consts).chain(imports) {
        add(format!("{:?} {}", node.kind(), node.name()), node.any_id());
    }
    ids
}

#[test]
fn the_same_source_in_two_folders_has_the_same_ids() {
    for edition in ["2015", "2021"] {
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let one = parse(one.path(), edition, LIB);
        let two = parse(&two.path().join("deeper/still"), edition, LIB);
        assert_eq!(ids(&one), ids(&two), "{edition}");

        let types = |graph: &ParsedCodeGraph| {
            graph
                .type_graph()
                .iter()
                .map(|t| t.id())
                .collect::<Vec<_>>()
        };
        assert_eq!(types(&one), types(&two), "{edition}");
        let hashes = |graph: &ParsedCodeGraph| {
            let methods = graph.impls().iter().flat_map(|node| &node.methods);
            methods
                .map(|method| method.tracking_hash)
                .collect::<Vec<_>>()
        };
        assert_eq!(hashes(&one), hashes(&two), "{edition}");
    }
}

#[test]
fn code_above_an_impl_changes_no_id() {
    for edition in ["2015", "2021"] {
        let dir = tempfile::tempdir().unwrap();
        let before = ids(&parse(dir.path(), edition, LIB));
        let longer = format!("// A comment.\npub fn above() {{}}\nimpl Lamp<u16> {{}}\n{LIB}");
        let mut after = ids(&parse(dir.path(), edition, &longer));
        assert!(after.remove("Function above").is_some());
        assert!(after.remove("impl with ").is_some());
        assert_eq!(before, after, "{edition}");
    }
}

#[test]
fn impls_with_one_header_are_counted_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let before = ids(&parse(dir.path(), "2021", LIB));
    assert_ne!(before["impl with first"], before["impl with second"]);

    // As in rustc, the number is the place among equal headers, so the second impl becomes the first.
    let shorter: Vec<_> = LIB.lines().filter(|line| !line.contains("first")).collect();
    let after = ids(&parse(dir.path(), "2021", &shorter.join("\n")));
    assert_eq!(after["impl with second"], before["impl with first"]);
    assert_eq!(after["impl with default"], before["impl with default"]);
    assert_eq!(after["impl with third"], before["impl with third"]);
}
