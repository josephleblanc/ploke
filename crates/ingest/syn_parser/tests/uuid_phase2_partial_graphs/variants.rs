//! Every variant that the graph can hold occurs in a fixture, or is listed here as one that is never made.
//!
//! A new variant does not compile until it is in the `variants!` list of its enum. Then the test fails until a fixture has
//! it.

use ploke_core::ItemKind;
use ploke_test_tables::fixtures::fixture_names;
use ploke_test_tables::table::all_nodes;
use ploke_test_tables::variants::{ItemKinds, Seen};
use ploke_test_tables::{merged_fixture, parsed_fixture, variants};
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::{GraphAccess, GraphNode};
use syn_parser::parser::nodes::*;
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::parser::type_nodes::{Bound, Captured, MacroBrackets, TypeNode};
use syn_parser::parser::types::{GenericParamNode, VisibilityKind, WherePredicate};
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

variants!(NodeIds: AnyNodeId {
    Function, Struct, Enum, Union, TypeAlias, Trait, Impl, Const, Static, Macro, Import, Module, Method, AssocConst,
    AssocType, Field, Variant, Param, GenericParam, Reexport,
});
variants!(TypeNodes: TypeNode {
    Named, Reference, Slice, Array, Tuple, Function, Never, Inferred, RawPointer, TraitObject, ImplTrait, TraitBound,
    Paren, Macro,
});
variants!(Bounds: Bound { Trait, Lifetime, Captures });
variants!(Predicates: WherePredicate { Type, Lifetime });
variants!(CapturedNames: Captured { Lifetime, Param });
variants!(Brackets: MacroBrackets { Paren, Brace, Bracket });
variants!(MacroKinds: MacroKind { DeclarativeMacro, ProcedureMacro });
variants!(ProcMacroKinds: ProcMacroKind { Derive, Attribute, Function });
variants!(ModuleKinds: ModuleKind { FileBased, Inline, Declaration });
variants!(Visibilities: VisibilityKind { Public, Crate, Restricted, Inherited });

// The two ends of relations.
variants!(Primary: PrimaryNodeId {
    Function, Struct, Enum, Union, TypeAlias, Trait, Impl, Const, Static, Macro, Import, Module,
});
variants!(AssociatedItem: AssociatedItemNodeId { Method, AssocType, AssocConst });
variants!(Initializer: InitializerId { Const, Static });
variants!(OrdinarySource: OrdinaryTypeSourceId { Named });
variants!(OrdinaryTarget: OrdinaryTypeTargetId { Struct, Enum, Union, TypeAlias, GenericParam });
variants!(TraitSource: TraitTypeSourceId { Named, TraitBound });
variants!(TraitTarget: TraitTypeTargetId { Trait });

/// An end of a relation that only one kind of node can be.
macro_rules! one_kind {
    ($($kind:ident: $id:ty),+ $(,)?) => {$(
        struct $kind;

        impl $kind {
            const ALL: &[&str] = &[stringify!($kind)];

            fn name(_: &$id) -> &'static str {
                Self::ALL[0]
            }
        }
    )+};
}

one_kind!(
    Module: ModuleNodeId, Import: ImportNodeId, Struct: StructNodeId, Union: UnionNodeId, Enum: EnumNodeId,
    Variant: VariantNodeId, Field: FieldNodeId, Impl: ImplNodeId, Trait: TraitNodeId,
);

/// Gives a relation the name `Relation: Source -> Target`, and lists all names that its types allow.
macro_rules! relations {
    ($list:ident: $enum:ident { $($relation:ident: $source:ident => $target:ident),+ $(,)? }) => {
        struct $list;

        impl $list {
            fn all() -> Vec<String> {
                let mut all = Vec::new();
                $(for source in $source::ALL {
                    for target in $target::ALL {
                        all.push(format!("{}: {source} -> {target}", stringify!($relation)));
                    }
                })+
                all
            }

            fn name(relation: &$enum) -> String {
                let (name, source, target) = match relation {
                    $($enum::$relation { source, target } => {
                        (stringify!($relation), $source::name(source), $target::name(target))
                    })+
                };
                format!("{name}: {source} -> {target}")
            }
        }
    };
}

relations!(SyntacticRelations: SyntacticRelation {
    Contains: Module => Primary,
    ResolvesToDefinition: Module => Module,
    CustomPath: Module => Module,
    Sibling: Module => Module,
    ModuleImports: Module => Import,
    ReExports: Import => Primary,
    ImportedBy: Primary => Import,
    StructField: Struct => Field,
    UnionField: Union => Field,
    VariantField: Variant => Field,
    EnumVariant: Enum => Variant,
    InitializerItem: Initializer => Primary,
    ImplAssociatedItem: Impl => AssociatedItem,
    TraitAssociatedItem: Trait => AssociatedItem,
});
relations!(TypeRelations: TypeRelation {
    Ordinary: OrdinarySource => OrdinaryTarget,
    Trait: TraitSource => TraitTarget,
});

/// Collects names from each file of each fixture.
fn seen_in_files(mut add: impl FnMut(&ParsedCodeGraph, &mut dyn FnMut(&str))) -> Seen {
    let mut seen = Seen::default();
    for fixture in fixture_names() {
        for graph in parsed_fixture(&fixture) {
            add(graph, &mut |name| seen.add(name, &fixture));
        }
    }
    seen
}

/// The generic parameters of a node.
fn generic_params(node: &dyn GraphNode) -> &[GenericParamNode] {
    macro_rules! params_of {
        ($($cast:ident),+) => { None$(.or_else(|| node.$cast().map(|node| &*node.generic_params)))+ };
    }
    let params = params_of!(
        as_function,
        as_method,
        as_struct,
        as_enum,
        as_union,
        as_type_alias,
        as_trait,
        as_impl,
        as_assoc_type
    );
    params.unwrap_or_default()
}

#[test]
fn every_item_kind_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in all_nodes(graph) {
            add(ItemKinds::name(&node.kind()));
            for _ in generic_params(node) {
                add(ItemKinds::name(&ItemKind::GenericParam));
            }
        }
        for relation in graph.relations() {
            match relation.target() {
                AnyNodeId::Field(_) => add(ItemKinds::name(&ItemKind::Field)),
                AnyNodeId::Variant(_) => add(ItemKinds::name(&ItemKind::Variant)),
                _ => {}
            }
        }
    });
    seen.assert_all(ItemKinds::ALL, &[]);
}

#[test]
fn every_kind_of_node_id_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in all_nodes(graph) {
            add(NodeIds::name(&node.any_id()));
            for param in generic_params(node) {
                add(NodeIds::name(&param.id.into()));
            }
        }
        for relation in graph.relations() {
            add(NodeIds::name(&relation.source()));
            add(NodeIds::name(&relation.target()));
        }
    });
    // A parameter of a function has a place in a list, and no ID. A `pub use` has the ID of an import.
    seen.assert_all(NodeIds::ALL, &["Param", "Reexport"]);
}

#[test]
fn every_kind_of_type_node_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in &graph.graph.type_graph {
            add(TypeNodes::name(node));
        }
    });
    seen.assert_all(TypeNodes::ALL, &[]);
}

#[test]
fn every_kind_of_predicate_occurs() {
    let seen = seen_in_files(|graph, add| {
        for predicate in graph.functions().iter().flat_map(|f| &f.where_predicates) {
            add(Predicates::name(predicate));
        }
    });
    seen.assert_all(Predicates::ALL, &[]);
}

#[test]
fn every_kind_of_bound_occurs() {
    let bounds_of = |node: &TypeNode| match node {
        TypeNode::TraitObject(node) => node.bounds.clone(),
        TypeNode::ImplTrait(node) => node.bounds.clone(),
        _ => Vec::new(),
    };
    let bounds = seen_in_files(|graph, add| {
        for bound in graph.graph.type_graph.iter().flat_map(bounds_of) {
            add(Bounds::name(&bound));
        }
    });
    bounds.assert_all(Bounds::ALL, &[]);
    let captured = seen_in_files(|graph, add| {
        for bound in graph.graph.type_graph.iter().flat_map(bounds_of) {
            if let Bound::Captures(names) = bound {
                names.iter().for_each(|name| add(CapturedNames::name(name)));
            }
        }
    });
    captured.assert_all(CapturedNames::ALL, &[]);
}

#[test]
fn every_kind_of_brackets_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in &graph.graph.type_graph {
            if let TypeNode::Macro(node) = node {
                add(Brackets::name(&node.brackets));
            }
        }
    });
    seen.assert_all(Brackets::ALL, &[]);
}

#[test]
fn every_kind_of_macro_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in graph.macros() {
            add(MacroKinds::name(&node.kind));
        }
    });
    seen.assert_all(MacroKinds::ALL, &[]);
}

#[test]
fn every_kind_of_procedural_macro_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in graph.macros() {
            if let MacroKind::ProcedureMacro { kind } = &node.kind {
                add(ProcMacroKinds::name(kind));
            }
        }
    });
    seen.assert_all(ProcMacroKinds::ALL, &[]);
}

#[test]
fn every_kind_of_module_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in graph.modules() {
            add(ModuleKinds::name(&node.module_def));
        }
    });
    seen.assert_all(ModuleKinds::ALL, &[]);
}

#[test]
fn every_visibility_occurs() {
    let seen = seen_in_files(|graph, add| {
        for node in all_nodes(graph) {
            add(Visibilities::name(node.visibility()));
        }
    });
    seen.assert_all(Visibilities::ALL, &[]);
}

/// Allowed by the types, and never made.
const NEVER_MADE: [&str; 14] = [
    // An impl has no name to import.
    "ImportedBy: Impl -> Import",
    // `ImportedBy` is there in its place.
    "ReExports: Import -> Function",
    "ReExports: Import -> Struct",
    "ReExports: Import -> Enum",
    "ReExports: Import -> Union",
    "ReExports: Import -> TypeAlias",
    "ReExports: Import -> Trait",
    "ReExports: Import -> Impl",
    "ReExports: Import -> Const",
    "ReExports: Import -> Static",
    "ReExports: Import -> Macro",
    "ReExports: Import -> Import",
    "ReExports: Import -> Module",
    // Two modules with one parent have no link of their own.
    "Sibling: Module -> Module",
];

#[test]
fn every_syntactic_relation_occurs() {
    let mut seen = Seen::default();
    for fixture in fixture_names() {
        let (graph, trees) = merged_fixture(&fixture);
        let in_trees = trees.iter().flat_map(|tree| tree.tree_relations());
        let in_trees = in_trees.map(|relation| relation.rel());
        for relation in graph.relations().iter().chain(in_trees) {
            seen.add(SyntacticRelations::name(relation), &fixture);
        }
    }
    seen.assert_all(&SyntacticRelations::all(), &NEVER_MADE);
}

#[test]
fn every_type_relation_occurs() {
    let mut seen = Seen::default();
    for fixture in fixture_names() {
        let (graph, trees) = merged_fixture(&fixture);
        let reports = resolve_types_of_trees(graph, trees).expect("types resolve");
        for relation in reports.iter().flat_map(|report| &report.relations) {
            seen.add(TypeRelations::name(relation), &fixture);
        }
    }
    seen.assert_all(&TypeRelations::all(), &[]);
}
