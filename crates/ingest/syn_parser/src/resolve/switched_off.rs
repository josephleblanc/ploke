//! Files that no build of the package has, since their own `#![cfg(..)]` is false. For rustc nothing in them exists. The
//! graph of a package of the user keeps them, so what is in them is never a certain answer for code outside, and it hides no
//! other answer. It counts like something that a macro could make whose code is not known.

use std::collections::HashSet;

use super::module_tree::ModuleTree;
use crate::parser::{ParsedCodeGraph, nodes::ModuleNodeId};

/// The modules of these files, with the modules inside of them, the files that they lead to, and each `mod name;` that leads
/// to one. If only the build script could decide a condition, the file counts as there. Without the switches of the build,
/// nothing is off.
pub(super) fn switched_off(graph: &ParsedCodeGraph, tree: &ModuleTree) -> HashSet<ModuleNodeId> {
    let Some(context) = &graph.crate_context else {
        return HashSet::new();
    };
    let cfg = &context.cfg;
    let mut found = modules_where(tree, |cfgs| !cfg.includes(cfgs) && !cfg.is_by_script(cfgs));
    let lines = found.iter().filter_map(|id| tree.declaration_of(*id));
    let lines: Vec<_> = lines.collect();
    found.extend(lines);
    found
}

/// The modules whose conditions, or those of one around them, are so.
pub(super) fn modules_where(
    tree: &ModuleTree,
    is_so: impl Fn(&[String]) -> bool,
) -> HashSet<ModuleNodeId> {
    let modules = tree.modules().values();
    let own = modules.filter(|module| is_so(&module.cfgs));
    let own: HashSet<ModuleNodeId> = own.map(|module| module.id).collect();
    if own.is_empty() {
        return own;
    }
    let is_inside = |id: &ModuleNodeId| {
        let mut around = std::iter::successors(Some(*id), |id| tree.get_parent_module_id(*id));
        around.any(|id| {
            let line = tree.declaration_of(id);
            own.contains(&id) || line.is_some_and(|line| own.contains(&line))
        })
    };
    let modules = tree.modules().keys().copied();
    modules.filter(is_inside).collect()
}
