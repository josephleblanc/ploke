//! What a package has only in a build of its tests, or in none. A library that another target uses is built without it.

use std::collections::HashSet;

use crate::{
    parser::{
        ParsedCodeGraph,
        graph::GraphAccess,
        nodes::{AnyNodeId, AsAnyNodeId, Attribute, CallPlace},
        relations::SyntacticRelation,
    },
    resolve::{module_tree::ModuleTree, switched_off::not_for_others},
};

/// The modules of `tree` that a build without tests does not have, and what else of `graph` says so itself: items,
/// methods and macro calls. What only the build script could decide is not left out, as it is a doubt. Without the switches of
/// the build, nothing is left out.
pub(super) fn not_in_library(graph: &ParsedCodeGraph, tree: &ModuleTree) -> HashSet<AnyNodeId> {
    let Some(context) = &graph.crate_context else {
        return HashSet::new();
    };
    let cfg = &context.cfg;
    let is_test = |cfgs: &[String]| cfg.is_never(cfgs, true);
    let has_test = |attributes: &[Attribute]| attributes.iter().any(|one| one.name == "test");

    let modules = not_for_others(graph, tree).into_iter();
    let mut found: HashSet<AnyNodeId> = modules.map(AnyNodeId::from).collect();

    // The graph has the items of other targets too.
    let mut held: HashSet<AnyNodeId> = tree.modules().keys().map(|id| (*id).into()).collect();
    held.extend(
        tree.tree_relations()
            .iter()
            .filter_map(|link| match link.rel() {
                SyntacticRelation::Contains { target, .. } => Some(target.as_any()),
                _ => None,
            }),
    );
    let mut add = |home: AnyNodeId, id: AnyNodeId, is_test: bool| {
        if is_test && held.contains(&home) {
            found.insert(id);
        }
    };
    for node in graph.functions() {
        let is_test = is_test(&node.cfgs) || has_test(&node.attributes);
        add(node.id.into(), node.id.into(), is_test);
    }
    for node in graph.consts() {
        add(node.id.into(), node.id.into(), is_test(&node.cfgs));
    }
    for node in graph.statics() {
        add(node.id.into(), node.id.into(), is_test(&node.cfgs));
    }
    for node in graph.macros() {
        add(node.id.into(), node.id.into(), is_test(&node.cfgs));
    }
    for call in graph.macro_calls() {
        let owner = match call.place {
            CallPlace::Items(owner)
            | CallPlace::Derive { owner, .. }
            | CallPlace::Attribute { owner, .. } => owner,
            // It makes no impl.
            CallPlace::Type { .. } => continue,
        };
        add(owner.into(), call.id.into(), is_test(&call.cfgs));
    }
    let impls = graph.impls().iter();
    let impls = impls.map(|node| {
        (
            node.id.as_any(),
            &node.cfgs,
            &node.methods,
            &node.assoc_consts,
        )
    });
    let traits = graph.traits().iter();
    let traits = traits.map(|node| {
        (
            node.id.as_any(),
            &node.cfgs,
            &node.methods,
            &node.assoc_consts,
        )
    });
    for (home, cfgs, methods, consts) in impls.chain(traits) {
        add(home, home, is_test(cfgs));
        for node in methods {
            add(home, node.id.into(), is_test(&node.cfgs));
        }
        for node in consts {
            add(home, node.id.into(), is_test(&node.cfgs));
        }
    }
    // What stands in the code of a test
    let inner = tree.tree_relations().iter();
    let inner = inner.filter_map(|link| match link.rel() {
        SyntacticRelation::Contains { target, .. } => {
            let mut around = tree.code_around(*target).into_iter();
            around
                .any(|id| found.contains(&id))
                .then(|| target.as_any())
        }
        _ => None,
    });
    let inner: Vec<_> = inner.collect();
    found.extend(inner);
    found
}
