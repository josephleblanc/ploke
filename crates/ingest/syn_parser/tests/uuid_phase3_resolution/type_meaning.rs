//! Small words in types that change what they mean. Edition 2015 has its own parser, so each source is read in both.

use syn_parser::parser::nodes::AsAnyNodeId;
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::type_nodes::TypeNode;
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::{GraphAccess, ParsedCodeGraph};

/// `lib` as a package of edition 2015, and of 2021.
fn both(lib: &str) -> [(ParsedCodeGraph, ModuleTree); 2] {
    ["2015", "2021"].map(|edition| {
        let dir = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir(dir.path().join("src")).expect("src");
        let manifest =
            format!("[package]\nname = \"words\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
        std::fs::write(dir.path().join("src/lib.rs"), lib).expect("source");
        let output = syn_parser::try_run_phases_and_merge(dir.path());
        let mut output = output.unwrap_or_else(|error| panic!("{edition}: {lib}: {error}"));
        let tree = output.extract_module_trees().remove(0);
        (output.extract_merged_graph().expect("a graph"), tree)
    })
}

/// How many bounds of the package have `~const`, and how many have not.
fn tilde_consts(graph: &ParsedCodeGraph) -> [usize; 2] {
    let text = serde_json::to_string(&graph.graph).expect("JSON");
    [true, false].map(|is| text.matches(&format!("\"is_tilde_const\":{is}")).count())
}

#[test]
fn tilde_const_is_read_in_every_place() {
    let places = [
        ("pub const fn f<T: ~const Tr>(_: &T) {}", [1, 0]),
        ("pub const fn f<T: Tr + ~const Tr>(_: &T) {}", [1, 1]),
        ("pub const fn f<T>(_: &T) where T: ~const Tr {}", [1, 0]),
        ("pub const fn f<T: Of<X: ~const Tr>>(_: &T) {}", [1, 1]),
        ("pub struct S<T: ~const Tr = u8>(T);", [1, 0]),
        ("pub trait Sub: ~const Tr {}", [1, 0]),
        ("pub trait Sub { type X: ~const Tr; }", [1, 0]),
        ("impl<T: ~const Tr> Of for T { type X = u8; }", [1, 0]),
        (
            "macro_rules! make { ($name:ident) => { pub const fn f<T: ~const $name>(_: &T) {} } }\nmake!(Tr);",
            [1, 0],
        ),
    ];
    for (place, expected) in places {
        let lib = format!("pub trait Tr {{}}\npub trait Of {{ type X; }}\n{place}\n");
        let found = both(&lib).map(|(graph, _)| tilde_consts(&graph));
        assert_eq!(found, [expected; 2], "{place}");
    }
}

/// The trait in `~const Tr` is linked to its definition like any other.
#[test]
fn tilde_const_does_not_hide_the_trait() {
    let lib = "pub trait Tr {}\npub const fn f<T: ~const Tr>(_: &T) {}\n";
    for (graph, tree) in both(lib) {
        let report = crate::common::type_report(&graph, &tree);
        let links = report.relations.iter().filter_map(|link| match link {
            TypeRelation::Trait { target, .. } => Some(target.as_any()),
            _ => None,
        });
        let links: Vec<_> = links.collect();
        assert_eq!(links, [graph.traits()[0].id.as_any()]);
    }
}

/// `U` of `A` and `U` of `B` are two parameters, so they are two types, and each leads to its own.
#[test]
fn associated_types_do_not_share_parameters() {
    let lib = "pub trait Tr { type A<U>: Into<U>; type B<U>: Into<U>; }\n";
    for (graph, tree) in both(lib) {
        let node = &graph.traits()[0];
        let bounds: Vec<_> = node.associated_type_bounds.iter().collect();
        assert_eq!(bounds.len(), 2);
        assert_ne!(bounds[0].bound.trait_ref, bounds[1].bound.trait_ref);

        let report = crate::common::type_report(&graph, &tree);
        let links = report.relations.iter().filter_map(|link| match link {
            TypeRelation::Ordinary { target, .. } => Some(target.as_any()),
            _ => None,
        });
        let mut links: Vec<_> = links.collect();
        let params = node
            .assoc_types
            .iter()
            .map(|ty| ty.generic_params[0].id.as_any());
        let mut params: Vec<_> = params.collect();
        links.sort();
        params.sort();
        assert_eq!(links, params);
    }
}

/// `syn` 1, which reads edition 2015, does not know `use<..>`. The trait without `dyn` is read in the same file.
#[test]
fn captures_are_read_in_edition_2015() {
    let make = "macro_rules! make { ($name:ident) => { pub fn g<'a, T>(_: &'a T) -> impl $name + use<'a, T> {} } }";
    let lib = format!(
        "pub trait Tr {{}}\npub fn f<'a, T>(_: &'a T, _: &(Tr + Send)) -> impl Tr + use<T> {{}}\n{make}\nmake!(Tr);\n"
    );
    for (graph, _) in both(&lib) {
        let types = graph.type_graph().iter();
        let captures: Vec<_> = types
            .filter_map(|node| match node {
                TypeNode::ImplTrait(node) => Some(node.captures.clone().expect("captures")),
                _ => None,
            })
            .collect();
        assert_eq!(captures, [vec!["T"], vec!["'a", "T"]]);
        let objects = graph.type_graph().iter();
        let objects = objects.filter(|node| matches!(node, TypeNode::TraitObject(_)));
        assert_eq!(objects.count(), 1);
    }
}

#[test]
fn names_in_function_pointers_are_kept() {
    let lib = "pub fn f(_: unsafe extern \"C\" fn(a: u8, u8, rest: ...), _: fn(u8)) {}\n";
    for (graph, _) in both(lib) {
        let pointers = graph
            .type_graph()
            .iter()
            .filter_map(|node| match node {
                TypeNode::Function(node) => Some((&node.names, node.parameters.len())),
                _ => None,
            })
            .collect::<Vec<_>>();
        let [(named, count), (plain, 1)] = pointers[..] else {
            panic!("two function pointers: {pointers:?}");
        };
        assert_eq!(named.parameters, [Some("a".to_string()), None]);
        assert_eq!((named.variadic.as_deref(), count), (Some("rest"), 2));
        assert!(plain.parameters.is_empty() && plain.variadic.is_none());
    }
}
