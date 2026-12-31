//! Files that no build of the package has, since their own `#![cfg(..)]` is false. The graph of a package of the user keeps
//! them, so that they can be found and edited. For rustc nothing in them exists, and so nothing outside of them gets a name or
//! an impl from there: `ModuleNames::is_off_for` and `Impls::new` ask here.
//!
//! What only the build script could decide is not off, nor what another profile or a flag for rustc would switch on. It can be
//! there or not, so each name and impl in it is a doubt.

use std::collections::{HashMap, HashSet};

use super::module_tree::ModuleTree;
use crate::parser::{
    ParsedCodeGraph,
    nodes::{ModuleNode, ModuleNodeId},
    visitor::ActiveCfg,
};

/// The modules of these files, with the modules inside of them, the files that they lead to, and each `mod name;` that leads
/// to one. Without the switches of the build, nothing is off.
pub(super) fn switched_off(graph: &ParsedCodeGraph, tree: &ModuleTree) -> HashSet<ModuleNodeId> {
    let found = modules_below(graph, tree, |cfg, module| cfg.is_never(&module.cfgs, false));
    found.into_keys().collect()
}

/// The same for the other targets and packages that use the library `tree`: they get it without its unit tests.
pub(super) fn not_for_others(graph: &ParsedCodeGraph, tree: &ModuleTree) -> HashSet<ModuleNodeId> {
    let found = modules_below(graph, tree, |cfg, module| cfg.is_never(&module.cfgs, true));
    found.into_keys().collect()
}

/// The modules of which nobody knows whether they are there, each with those around it, or itself, whose conditions say so.
/// Code that is in all of these too is there exactly if the module is.
pub(super) fn undecided(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
) -> HashMap<ModuleNodeId, Vec<ModuleNodeId>> {
    modules_below(graph, tree, |cfg, module| cfg.is_in_doubt(&module.cfgs))
}

/// The modules that are so or stand below one, each with those that are so. A file and its `mod name;` count as one.
fn modules_below(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
    is_so: impl Fn(&ActiveCfg, &ModuleNode) -> bool,
) -> HashMap<ModuleNodeId, Vec<ModuleNodeId>> {
    let Some(context) = &graph.crate_context else {
        return HashMap::new();
    };
    let modules = tree.modules().values();
    let own = modules.filter(|module| is_so(&context.cfg, module));
    let own: HashSet<ModuleNodeId> = own.map(|module| module.id).collect();
    let mut found = HashMap::new();
    if own.is_empty() {
        return found;
    }
    for id in tree.modules().keys().copied() {
        let around = std::iter::successors(Some(id), |id| tree.get_parent_module_id(*id));
        let around = around.flat_map(|id| [Some(id), tree.declaration_of(id)]);
        let around = around.flatten().filter(|id| own.contains(id));
        let around: Vec<_> = around.collect();
        if !around.is_empty() {
            let line = tree.declaration_of(id);
            found.extend(line.map(|line| (line, around.clone())));
            found.insert(id, around);
        }
    }
    found
}
