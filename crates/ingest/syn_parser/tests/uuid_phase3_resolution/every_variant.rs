//! Each variant of the enums that the parser fills in occurs in `fixture_lamps`, where every item has a row
//! (`uuid_phase2_partial_graphs/nodes/lamps.rs`) and every stored row is checked (`ploke-db`, `source_to_rows`).

use super::macro_calls::parse;
use crate::common::variants;
use crate::common::variants::assert_seen;
use ploke_common::fixtures_crates_dir;
use syn_parser::parser::nodes::{
    GraphNode, ImportKind, MacroKind, ModuleKind, ProcMacroKind, TypeDefNode,
};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::type_nodes::TypeNode;
use syn_parser::parser::types::{GenericParamKind, VisibilityKind};
use syn_parser::{GraphAccess, ModuleTree, ParsedCodeGraph, try_run_phases_and_merge};

fn linked(fixture: &str) -> (ParsedCodeGraph, ModuleTree) {
    let output = try_run_phases_and_merge(&fixtures_crates_dir().join(fixture));
    let mut output = output.expect("the fixture parses");
    let tree = output.extract_module_trees().remove(0);
    (output.extract_merged_graph().expect("a graph"), tree)
}

variants!(relation: SyntacticRelation {
    Contains,
    ResolvesToDefinition,
    CustomPath,
    Sibling: "nothing makes it",
    ModuleImports,
    ReExports: "only `process_export_rels` makes it, and only switched-off tests call that",
    ImportedBy,
    VariantImportedBy,
    StructField,
    UnionField,
    VariantField,
    EnumVariant,
    InitializerItem,
    CodeItem,
    ImplAssociatedItem,
    TraitAssociatedItem,
});

#[test]
fn every_kind_of_relation() {
    let (graph, tree) = linked("fixture_lamps");
    let of_tree = tree.tree_relations().iter().map(|edge| edge.rel());
    let text = "fn go() { struct InCode; }";
    let in_code = parse("2021", &[("lib.rs", text)]).expect("parsed");
    let seen = graph.relations().iter().chain(of_tree);
    let seen = seen.chain(in_code.relations());
    assert_seen(relation::LISTED, seen.map(relation::name));
}

variants!(types: TypeNode {
    Named,
    Reference,
    Slice,
    Array,
    Tuple,
    Function,
    Never,
    Inferred: "Rust has `_` only inside bodies, whose types are not parsed",
    RawPointer,
    TraitObject,
    ImplTrait,
    TraitRef,
    Paren,
    Macro,
});

/// A call stays a type of its own only if it cannot be expanded, so no package that compiles has one.
#[test]
fn every_kind_of_type() {
    let (graph, _) = linked("fixture_lamps");
    let lost = parse("2021", &[("lib.rs", "pub type Lost = absent!();")]).expect("parsed");
    let all = graph.graph.type_graph.iter();
    assert_seen(
        types::LISTED,
        all.chain(&lost.graph.type_graph).map(types::name),
    );
}

variants!(visibility: VisibilityKind { Public, Crate, Restricted, Inherited });
variants!(module: ModuleKind { FileBased, Inline, Declaration });
variants!(import: ImportKind { ExternCrate, UseStatement });
variants!(generic: GenericParamKind { Type, Lifetime, Const });

#[test]
fn every_kind_of_visibility_module_import_and_generic() {
    let (graph, _) = linked("fixture_lamps");
    let types = graph.defined_types().iter().map(|node| node.visibility());
    let modules = graph.modules().iter();
    let seen = types.chain(modules.clone().map(|node| &node.visibility));
    assert_seen(visibility::LISTED, seen.map(visibility::name));
    assert_seen(
        module::LISTED,
        modules.map(|node| module::name(&node.module_def)),
    );
    let imports = graph.use_statements().iter();
    assert_seen(import::LISTED, imports.map(|node| import::name(&node.kind)));
    let generics = graph.defined_types().iter().flat_map(|node| match node {
        TypeDefNode::Struct(node) => node.generic_params.as_slice(),
        _ => &[],
    });
    assert_seen(
        generic::LISTED,
        generics.map(|node| generic::name(&node.kind)),
    );
}

variants!(macros: MacroKind { DeclarativeMacro, ProcedureMacro });
variants!(procedural: ProcMacroKind { Derive, Attribute, Function });

/// Procedural macros need a package of their own.
#[test]
fn every_kind_of_macro() {
    let (lamps, _) = linked("fixture_lamps");
    let (others, _) = linked("fixture_proc_macros");
    let all: Vec<_> = lamps.macros().iter().chain(others.macros()).collect();
    assert_seen(
        macros::LISTED,
        all.iter().map(|node| macros::name(&node.kind)),
    );
    let kinds = all.iter().filter_map(|node| match &node.kind {
        MacroKind::ProcedureMacro { kind } => Some(kind),
        MacroKind::DeclarativeMacro => None,
    });
    assert_seen(procedural::LISTED, kinds.map(procedural::name));
}
