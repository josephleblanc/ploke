//! Which packages a target names. rustc loads another package only if a path, `use` or `extern crate` starts with its name, and
//! with it all that the package names itself (`maybe_process_path_extern`, `resolve_crate_deps`). One that only stands in
//! `Cargo.toml` has no impls: with them, `lamp.run()` could be another method than the one that runs.
//!
//! What is missing here only makes doubts: the impls of a package that nobody names for certain can be there or not.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::{
    parser::{
        ParsedCodeGraph,
        code::{Brings, Code, PathStart},
        graph::GraphAccess,
        nodes::{AnyNodeId, AsAnyNodeId, GraphNode},
        relations::SyntacticRelation,
    },
    resolve::module_tree::ModuleTree,
};

/// The modules and items of a target.
pub(super) fn items_of(tree: &ModuleTree, without: &HashSet<AnyNodeId>) -> HashSet<AnyNodeId> {
    let modules = tree.modules().keys().map(|id| AnyNodeId::from(*id));
    let mut items: HashSet<_> = modules.filter(|id| !without.contains(id)).collect();
    for relation in tree.tree_relations() {
        if let SyntacticRelation::Contains { source, target } = relation.rel()
            && !without.contains(&source.as_any())
            && !without.contains(&target.as_any())
        {
            items.insert(target.as_any());
        }
    }
    items
}

/// The impl or trait that has the method or constant `id`.
pub(super) fn home_of(graph: &ParsedCodeGraph, id: AnyNodeId) -> AnyNodeId {
    let impls = graph.impls().iter();
    let impls = impls.map(|node| (node.id.as_any(), &node.methods, &node.assoc_consts));
    let traits = graph.traits().iter();
    let traits = traits.map(|node| (node.id.as_any(), &node.methods, &node.assoc_consts));
    let mut homes = impls.chain(traits).filter(|(_, methods, consts)| {
        methods.iter().any(|node| node.id.as_any() == id)
            || consts.iter().any(|node| node.id.as_any() == id)
    });
    let (home, ..) = homes
        .next()
        .expect("each method and its impl are in one graph");
    home
}

/// The code of these items, also of what is in their impls and traits.
pub(super) fn codes_of<'g>(
    graph: &'g ParsedCodeGraph,
    items: &HashSet<AnyNodeId>,
    without: &HashSet<AnyNodeId>,
) -> Vec<&'g Arc<Code>> {
    let codes = &graph.graph.codes;
    let owners: HashSet<AnyNodeId> = codes.iter().map(|code| code.owner.into()).collect();
    // Items of impls and traits are not in `items` themselves.
    let impls = graph.impls().iter();
    let impls = impls.map(|node| (node.id.as_any(), &node.methods, &node.assoc_consts));
    let traits = graph.traits().iter();
    let traits = traits.map(|node| (node.id.as_any(), &node.methods, &node.assoc_consts));
    let mut homes: HashMap<AnyNodeId, AnyNodeId> = HashMap::new();
    for (home, methods, consts) in impls.chain(traits) {
        let methods = methods.iter().map(|node| node.id.as_any());
        let own = methods.chain(consts.iter().map(|node| node.id.as_any()));
        let own = own.filter(|id| owners.contains(id));
        homes.extend(own.map(|id| (id, home)));
    }
    let is_there = |code: &&Arc<Code>| {
        let owner = code.owner.into();
        // A method can be left out where its impl is not.
        let is_left_out = homes.contains_key(&owner) && without.contains(&owner);
        !is_left_out && items.contains(homes.get(&owner).unwrap_or(&owner))
    };
    codes.iter().filter(is_there).collect()
}

/// The words that paths of a target start with, without those that are also the name of something in it.
pub(super) fn first_words(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
    items: &HashSet<AnyNodeId>,
    without: &HashSet<AnyNodeId>,
) -> HashSet<String> {
    let mut words: HashSet<&str> = HashSet::new();
    let mut own: HashSet<&str> = HashSet::new();
    let relations = tree.tree_relations().iter();
    let imports: HashSet<AnyNodeId> = relations
        .filter_map(|relation| match relation.rel() {
            SyntacticRelation::ModuleImports { source, target } => {
                let is_there = items.contains(&source.as_any());
                is_there.then(|| target.as_any())
            }
            _ => None,
        })
        .collect();
    for node in graph.use_statements() {
        if imports.contains(&node.id.as_any()) && !without.contains(&node.id.as_any()) {
            words.extend(node.source_path.first().map(|word| &word[..]));
            if !node.is_glob && node.source_path != [node.visible_name.clone()] {
                own.insert(&node.visible_name);
            }
        }
    }
    for code in codes_of(graph, items, without) {
        let mut here: HashSet<&str> = HashSet::new();
        let mut used: Vec<&str> = Vec::new();
        for (_, block) in code.blocks.iter() {
            let names = block.items.iter().filter_map(|item| item.name);
            let names = names.chain(block.made_names.iter().copied());
            here.extend(names.map(|name| code.text(name)));
            for import in &block.imports {
                used.extend(import.path.first().map(|word| code.text(*word)));
                if let Brings::Name(name) = import.brings
                    && import.path[..] != [name]
                {
                    here.insert(code.text(name));
                }
            }
        }
        for (_, path) in code.paths.iter() {
            let is_long = match path.start {
                PathStart::Names => path.names.len() > 1,
                PathStart::Colons => true,
                PathStart::Type(_) | PathStart::Trait { .. } => false,
            };
            let first = path.names.first().filter(|_| is_long);
            used.extend(first.map(|word| code.text(*word)));
        }
        words.extend(used.into_iter().filter(|word| !here.contains(word)));
    }
    own.extend(tree.modules().values().map(|module| &module.name[..]));
    own.extend(graph.defined_types().iter().map(|of| of.name()));
    own.extend(graph.traits().iter().map(|of| &of.name[..]));
    let words = words.into_iter().filter(|word| !own.contains(word));
    words.map(str::to_string).collect()
}
