//! What a package has only in a build of its tests, or in none. A library that another target uses is built without it.

use std::collections::HashSet;

use crate::{
    parser::{
        ParsedCodeGraph,
        graph::GraphAccess,
        nodes::{AnyNodeId, AsAnyNodeId, Attribute, CallPlace, ModuleNode},
        relations::SyntacticRelation,
    },
    resolve::module_tree::ModuleTree,
};

/// The modules of `tree` that a build without tests does not have, and what else of `graph` says so itself: items,
/// methods and macro calls. A file under `#![cfg(feature = "..")]` can be in no build and still be in the graph.
/// Without the switches of the build, nothing is left out.
pub(super) fn not_in_library(graph: &ParsedCodeGraph, tree: &ModuleTree) -> HashSet<AnyNodeId> {
    let Some(context) = &graph.crate_context else {
        return HashSet::new();
    };
    let cfg = &context.cfg;
    let is_test = |cfgs: &[String]| !cfg.includes_without_tests(cfgs);
    let has_test = |attributes: &[Attribute]| attributes.iter().any(|one| one.name == "test");

    let is_in_test = |module: &ModuleNode| {
        let mut next = Some(module.id);
        while let Some(id) = next {
            let line = tree.declaration_of(id);
            let mut both = [Some(id), line].into_iter().flatten();
            if both.any(|id| {
                tree.modules()
                    .get(&id)
                    .is_some_and(|own| is_test(&own.cfgs))
            }) {
                return true;
            }
            next = tree.get_parent_module_id(id);
        }
        false
    };
    let modules = tree.modules().values().filter(|node| is_in_test(node));
    let mut found: HashSet<AnyNodeId> = modules.map(|node| node.id.into()).collect();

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
    found
}
