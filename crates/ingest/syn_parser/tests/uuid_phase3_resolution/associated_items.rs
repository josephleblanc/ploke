//! Consts and types in an impl or a trait belong to it, and are not among the free ones.

use std::collections::BTreeMap;

use syn_parser::parser::nodes::{AsAnyNodeId, AssocConstNode, AssocTypeNode, GraphNode};
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::resolve::type_resolution_v2::resolve_type_relations_after_tree;
use syn_parser::{GraphAccess, ParsedCodeGraph, resolve::module_tree::ModuleTree};

const LIB: &str = r#"
pub struct Lamp<T>(T);
pub struct Unit;
pub const FREE: u8 = 1;
pub type Short = Unit;
pub trait Shape {
    /// How many.
    const SIDES: u8;
    const BASE: Unit = Unit;
    type Out: Clone;
    type Made = Unit;
}
impl<T: Clone> Shape for Lamp<T> {
    const SIDES: u8 = 4;
    #[cfg(unix)]
    const BASE: Unit = Unit;
    type Out = T;
    type Made = Unit;
}
impl Unit { pub const SELF: Self = Unit; }
"#;

fn parse(edition: &str, lib: &str) -> (ParsedCodeGraph, ModuleTree) {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest =
        format!("[package]\nname = \"parts\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), lib).expect("lib.rs");
    let mut output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
    let tree = output.extract_module_trees().remove(0);
    (output.extract_merged_graph().expect("a graph"), tree)
}

fn describe(consts: &[AssocConstNode], types: &[AssocTypeNode]) -> Vec<String> {
    let consts = consts.iter().map(|node| {
        let (value, doc) = (node.value.as_deref(), node.docstring.as_deref());
        let (value, doc) = (value.unwrap_or("none"), doc.unwrap_or("none").trim());
        format!(
            "const {} = {value}, doc: {doc}, cfg: {:?}",
            node.name, node.cfgs
        )
    });
    let types = types
        .iter()
        .map(|node| format!("type {}, given: {}", node.name, node.type_id.is_some()));
    consts.chain(types).collect()
}

#[test]
fn associated_consts_and_types_are_in_their_impl_or_trait() {
    for edition in ["2015", "2021"] {
        let (graph, _) = parse(edition, LIB);
        let free = graph.consts().iter().map(|node| node.name.as_str());
        assert_eq!(free.collect::<Vec<_>>(), ["FREE"], "{edition}");
        let types = graph.defined_types().iter().map(|node| node.name());
        let types: Vec<_> = types.collect();
        assert_eq!(types, ["Lamp", "Unit", "Short"], "{edition}");

        let shape = &graph.traits()[0];
        assert_eq!(
            describe(&shape.assoc_consts, &shape.assoc_types),
            [
                "const SIDES = none, doc: How many., cfg: []",
                "const BASE = Unit, doc: none, cfg: []",
                "type Out, given: false",
                "type Made, given: true",
            ],
            "{edition}"
        );
        let lamp = &graph.impls()[0];
        assert_eq!(
            describe(&lamp.assoc_consts, &lamp.assoc_types),
            [
                "const SIDES = 4, doc: none, cfg: []",
                "const BASE = Unit, doc: none, cfg: [\"unix\"]",
                "type Out, given: true",
                "type Made, given: true",
            ],
            "{edition}"
        );

        let mut owned = BTreeMap::new();
        for relation in graph.relations() {
            let (owner, item) = match relation {
                SyntacticRelation::ImplAssociatedItem { source, target } => {
                    (source.as_any(), target.as_any())
                }
                SyntacticRelation::TraitAssociatedItem { source, target } => {
                    (source.as_any(), target.as_any())
                }
                _ => continue,
            };
            assert!(owned.insert(item, owner).is_none(), "{edition}");
        }
        let impls = graph
            .impls()
            .iter()
            .map(|n| (n.any_id(), n.associated_items().collect()));
        let traits = graph
            .traits()
            .iter()
            .map(|n| (n.any_id(), n.associated_items().collect()));
        let mut count = 0;
        for (owner, items) in impls.chain(traits) {
            let items: Vec<&dyn GraphNode> = items;
            for item in items {
                assert_eq!(owned.get(&item.any_id()), Some(&owner), "{edition}");
                assert!(graph.find_node_unique(item.any_id()).is_ok(), "{edition}");
                count += 1;
            }
        }
        assert_eq!((count, owned.len()), (9, 9), "{edition}");
    }
}

#[test]
fn types_in_associated_items_are_linked() {
    for edition in ["2015", "2021"] {
        let (graph, tree) = parse(edition, LIB);
        let report = resolve_type_relations_after_tree(&graph, &tree).expect("types resolve");
        let missed = report
            .unresolved
            .iter()
            .map(|missed| missed.path.join("::"));
        // `Clone` in the trait and in the impl. `u8` belongs to the language.
        let missed: Vec<_> = missed.filter(|path| path != "u8").collect();
        assert_eq!(missed, ["Clone", "Clone"], "{edition}");
        let mut uses: BTreeMap<&str, usize> = BTreeMap::new();
        for relation in &report.relations {
            let target = match relation {
                TypeRelation::Ordinary { target, .. } => target.as_any(),
                TypeRelation::Trait { target, .. } => target.as_any(),
            };
            let types = graph
                .defined_types()
                .iter()
                .map(|node| node as &dyn GraphNode);
            let traits = graph.traits().iter().map(|node| node as &dyn GraphNode);
            let item = types.chain(traits).find(|node| node.any_id() == target);
            *uses
                .entry(item.map_or("a parameter", |node| node.name()))
                .or_default() += 1;
        }
        // `Unit`: in `Short`, twice in each of `Shape` and its impl, and as the header and `Self` of
        // the last impl. The parameter `T`: in the struct, the impl's header and `Out`.
        let expected = [("Lamp", 1), ("Shape", 1), ("Unit", 7), ("a parameter", 3)];
        assert_eq!(uses, BTreeMap::from(expected), "{edition}");
    }
}

#[test]
fn a_generic_associated_type_has_its_own_parameters() {
    let lib = "pub struct Held<'a, U>(&'a U);\npub trait Lend { type Item<'a, U: Copy> where U: Sized; }\n\
               impl Lend for u8 { type Item<'a, U: Copy> = Held<'a, U> where U: Sized; }\n";
    let (graph, tree) = parse("2021", lib);
    let given = &graph.impls()[0].assoc_types[0];
    let declared = &graph.traits()[0].assoc_types[0];
    for node in [given, declared] {
        assert_eq!(node.generic_params.len(), 2);
        assert_eq!(node.where_predicates.len(), 1);
    }
    let report = resolve_type_relations_after_tree(&graph, &tree).expect("types resolve");
    let missed = report.unresolved.iter().map(|u| u.path.join("::"));
    assert!(missed.into_iter().all(|path| path != "U"), "{report:#?}");
}
