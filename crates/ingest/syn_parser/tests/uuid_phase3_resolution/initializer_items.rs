//! Items in the block of a const or static, as in `const _: () = { struct Lamp; .. };`. As in rustc, only the
//! block sees their names, and they come before the names of the module.

use ploke_core::IdTrait;
use syn_parser::parser::nodes::{
    AnyNodeId, AsAnyNodeId, GraphNode, ImplNode, InitializerId, ModuleNode, PrimaryNodeId,
    TypeDefNode,
};
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::{GraphAccess, ParsedCodeGraph, ParserOutput, try_run_phases_and_merge};

fn parse(text: &str) -> ParserOutput {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::create_dir(dir.path().join("src")).expect("folder");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), text).expect("source file");
    try_run_phases_and_merge(dir.path()).expect("the package parses")
}

/// The item that each impl is for, as its docs, in the order of the source.
fn docs_of_self_types(output: &ParserOutput) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types");
    let mut impls: Vec<_> = graph.impls().iter().collect();
    impls.sort_by_key(|node| node.span);
    let target = |node: &&ImplNode| {
        let mut links = reports[0].relations.iter();
        let target = links.find_map(|link| match link {
            TypeRelation::Ordinary { source, target } if source.uuid() == node.self_type.uuid() => {
                Some(target.as_any())
            }
            _ => None,
        });
        match target {
            Some(target) => docs(graph, target).expect("each struct has docs"),
            None => "no link".to_string(),
        }
    };
    impls.iter().map(target).collect()
}

fn docs(graph: &ParsedCodeGraph, id: AnyNodeId) -> Option<String> {
    let mut types = graph.defined_types().iter();
    let node = types.find(|node| node.any_id() == id)?;
    let TypeDefNode::Struct(node) = node else {
        return None;
    };
    node.docstring
        .as_deref()
        .map(|text| text.trim().to_string())
}

fn module<'a>(graph: &'a ParsedCodeGraph, name: &str) -> &'a ModuleNode {
    let mut modules = graph.modules().iter();
    modules.find(|module| module.name() == name).expect(name)
}

// `typenum` has two such blocks in one module.
#[test]
fn each_block_has_its_own_names() {
    let output = parse(
        r#"
pub trait Glow {}
/// outer
pub struct Lamp;
const _: () = {
    /// first
    pub struct Null;
    impl Glow for Null {}
    impl Glow for Lamp {}
};
const _: () = {
    /// second
    pub struct Null;
    impl Glow for Null {}
    /// inner
    struct Lamp;
    impl Glow for Lamp {}
    static NESTED: () = {
        /// deepest
        struct Bulb;
        impl Glow for Bulb {}
        impl Glow for (Null,) {}
    };
};
impl Lamp {}
"#,
    );
    let found: Vec<_> = {
        let graph = output.merged_graph.as_ref().expect("a graph");
        assert_eq!(graph.impls().len(), 7);
        let blocks = graph
            .relations()
            .iter()
            .filter_map(|relation| match relation {
                SyntacticRelation::InitializerItem { source, target } => Some((*source, *target)),
                _ => None,
            });
        blocks.collect()
    };
    assert_eq!(found.len(), 11);
    let is_nested = |(source, target): &(InitializerId, PrimaryNodeId)| {
        matches!(
            (source, target),
            (InitializerId::Const(_), PrimaryNodeId::Static(_))
        )
    };
    assert_eq!(found.iter().filter(|link| is_nested(link)).count(), 1);
}

#[test]
fn a_block_comes_before_its_module() {
    let output = parse(
        r#"
/// outer
pub struct Lamp;
const _: () = {
    impl Lamp { pub fn first() {} }
};
const _: () = {
    /// inner
    struct Lamp;
    impl Lamp { fn second() {} }
    static NESTED: () = {
        /// deepest
        struct Bulb;
        impl Bulb { fn third() {} }
        impl Lamp { fn fourth() {} }
        impl self::Lamp { fn fifth() {} }
    };
};
impl Lamp { fn sixth() {} }
"#,
    );
    let expected = ["outer", "inner", "deepest", "inner", "outer", "outer"];
    assert_eq!(docs_of_self_types(&output), expected);
}

#[test]
fn an_import_in_a_block_counts_only_there() {
    let output = parse(
        r#"
mod shop {
    /// from the shop
    pub struct Lamp;
    /// a bulb
    pub struct Bulb;
}
/// outer
struct Lamp;
const _: () = {
    use shop::*;
    use shop::Bulb as Lamp;
    impl Lamp { fn first() {} }
};
const _: () = {
    use shop::*;
    impl Bulb { fn second() {} }
};
const _: () = {
    use std::string::String as Lamp;
    trait Glow {}
    impl Glow for Lamp {}
};
const _: () = {
    use dealer as shop;
    use shop::Lamp;
    impl Lamp { fn from_dealer() {} }
};
mod dealer {
    /// from the dealer
    pub struct Lamp;
}
impl Lamp { fn third() {} }
"#,
    );
    let expected = ["a bulb", "a bulb", "no link", "from the dealer", "outer"];
    assert_eq!(docs_of_self_types(&output), expected);
}

#[test]
fn a_glob_import_does_not_bring_the_items_of_a_block() {
    let output = parse(
        r#"
mod hidden {
    const _: () = {
        /// in a block
        pub struct Lamp;
        impl Lamp { fn first() {} }
    };
    pub struct Other;
}
mod shop {
    /// from the shop
    pub struct Lamp;
}
use hidden::*;
use shop::*;
impl Lamp { fn second() {} }
"#,
    );
    let graph = output.merged_graph.as_ref().expect("a graph");
    assert_eq!(docs_of_self_types(&output), ["in a block", "from the shop"]);
    // The module is still the nearest one of the item, which says in which file it is.
    let items = module(graph, "hidden").items().expect("items");
    assert_eq!(items.len(), 4);
    let mut links = output.module_trees[0].tree_relations().iter();
    let in_block = graph
        .defined_types()
        .iter()
        .find(|node| docs(graph, node.any_id()).as_deref() == Some("in a block"));
    let in_block = in_block.expect("the struct in the block").any_id();
    assert!(!links.any(|link| matches!(link.rel(),
        SyntacticRelation::ImportedBy { source, .. } if source.as_any() == in_block)));
}

// ADR-024: items inside executable code are not in the graph. `regex-automata` has two such statics.
#[test]
fn items_in_the_code_of_an_initializer_are_left_out() {
    let output = parse(
        r#"
pub static LAMPS: fn() -> u8 = || {
    let first = { static WATTS: u8 = 1; WATTS };
    let second = { static WATTS: u8 = 2; WATTS };
    first + second
};
"#,
    );
    let graph = output.merged_graph.as_ref().expect("a graph");
    let names: Vec<_> = graph.statics().iter().map(|node| node.name()).collect();
    assert_eq!(names, ["LAMPS"]);
}
