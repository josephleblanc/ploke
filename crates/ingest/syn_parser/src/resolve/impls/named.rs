//! Which packages a target names. rustc loads another package only if a path, `use` or `extern crate` starts with its name,
//! wherever in the target it stands, in a signature or in the code of a function, and with it all that the package names itself
//! (`maybe_process_path_extern`, `resolve_crate_deps`). One that only stands in `Cargo.toml` has no impls: with them, `lamp.run()`
//! could be another method than the one that runs.
//!
//! What is missing here only makes doubts: the impls of a package that nobody names for certain can be there or not.
//!
//! The code of a target is taken out of its graph before its impls are asked for (`take_codes`), which keeps the words of each
//! code with the graph ([`CodeGraph::code_words`]). So this sees the same names as a graph with all its code, which is what the
//! records of outside packages are made from.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::{
    parser::{
        ParsedCodeGraph,
        bodies::BodyOwnerId,
        code::{Code, Front, ItemKind, PathStart},
        graph::{CodeWords, GraphAccess},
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

/// Whether the code of an item belongs to the targets that are asked about, whether the code is still in the graph or was
/// taken out of it.
struct There<'a> {
    items: &'a HashSet<AnyNodeId>,
    without: &'a HashSet<AnyNodeId>,
    /// The impl or trait that an item of it is in.
    homes: HashMap<AnyNodeId, AnyNodeId>,
}

impl<'a> There<'a> {
    fn of(
        graph: &ParsedCodeGraph,
        items: &'a HashSet<AnyNodeId>,
        without: &'a HashSet<AnyNodeId>,
    ) -> Self {
        let in_graph = graph.graph.codes.iter().map(|code| code.owner.into());
        let taken = graph
            .graph
            .code_words
            .iter()
            .map(|words| words.owner.into());
        let owners: HashSet<AnyNodeId> = in_graph.chain(taken).collect();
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
        Self {
            items,
            without,
            homes,
        }
    }

    fn get(&self, owner: BodyOwnerId) -> bool {
        let owner = AnyNodeId::from(owner);
        // A method can be left out where its impl is not.
        let is_left_out = self.homes.contains_key(&owner) && self.without.contains(&owner);
        !is_left_out
            && self
                .items
                .contains(self.homes.get(&owner).unwrap_or(&owner))
    }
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
    let there = There::of(graph, items, without);
    graph
        .graph
        .codes
        .iter()
        .filter(|code| there.get(code.owner))
        .collect()
}

/// The first words of the paths of this code that can be a package: a path of two names or more, and an import in a block.
/// Not those that are the name of something in its own blocks, or that a `use` in a block brings under that name. The crate of
/// `extern crate a;` or `extern crate a as b;` in a block always counts: it binds `a` to the crate, so `a::X` in the block is the
/// package, and the crate is loaded whatever the block calls it.
/// None for code with a part that can be missing: only the place of its `cfg` is known, and not what belongs to it.
fn words_of(code: &Code) -> Vec<String> {
    if !code.in_one.is_empty() {
        return Vec::new();
    }
    let mut here: HashSet<&str> = HashSet::new();
    let mut used: Vec<&str> = Vec::new();
    // What is a package whatever else has its name.
    let mut crates: HashSet<&str> = HashSet::new();
    for (_, block) in code.blocks.iter() {
        let names = block.items.iter().filter_map(|item| item.name);
        let names = names.chain(block.made_names.iter().copied());
        here.extend(names.map(|name| code.text(name)));
        let externs = block.items.iter().filter_map(|item| match item.kind {
            ItemKind::ExternCrate { path } => Some(code.text(path)),
            _ => None,
        });
        crates.extend(externs);
        for import in &block.imports {
            let first = import.path.first().map(|word| code.text(*word));
            match import.front {
                Front::Nothing | Front::Colons | Front::Root | Front::Scope => used.extend(first),
                Front::Crate | Front::Packages => crates.extend(first),
            }
            if let Some(name) = import.brings.name()
                && import.path[..] != [name]
            {
                here.insert(code.text(name));
            }
        }
    }
    for (_, path) in code.paths.iter() {
        let (front, is_long) = match path.start {
            PathStart::Names(front) => (front, path.names.len() > 1),
            PathStart::Trait { front, .. } => (front, false),
            PathStart::Type(_) => continue,
        };
        let first = path.names.first().map(|word| code.text(*word));
        match front {
            Front::Crate | Front::Packages => crates.extend(first),
            Front::Colons | Front::Root => used.extend(first),
            Front::Nothing | Front::Scope if is_long => used.extend(first),
            Front::Nothing | Front::Scope => {}
        }
    }
    let mut words: HashSet<&str> = used
        .into_iter()
        .filter(|word| !here.contains(word))
        .collect();
    words.extend(crates);
    words.into_iter().map(str::to_string).collect()
}

/// The same, to keep with the graph when the code is taken out: [`CodeWords`].
pub(super) fn code_words(code: &Code) -> CodeWords {
    CodeWords {
        owner: code.owner,
        words: words_of(code).into(),
    }
}

/// The words that paths of a target start with, without those that are also the name of something in it.
pub(super) fn first_words(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
    items: &HashSet<AnyNodeId>,
    without: &HashSet<AnyNodeId>,
) -> HashSet<String> {
    let mut words: HashSet<String> = HashSet::new();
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
    let blocks = || graph.graph.code_blocks.iter();
    let in_code = blocks().flat_map(|block| &block.items);
    let in_code: HashSet<AnyNodeId> = in_code.map(|id| id.as_any()).collect();
    for node in graph.use_statements() {
        if imports.contains(&node.id.as_any()) && !without.contains(&node.id.as_any()) {
            let (_, names) = Front::of(&node.source_path);
            // The code has the word of one in its blocks: see `words_of`.
            if !in_code.contains(&node.id.as_any()) {
                words.extend(names.first().cloned());
            }
            if !node.is_glob && names != [node.visible_name.clone()] {
                own.insert(&node.visible_name);
            }
        }
    }
    let there = There::of(graph, items, without);
    let in_graph = graph
        .graph
        .codes
        .iter()
        .filter(|code| there.get(code.owner));
    for code in in_graph {
        words.extend(words_of(code));
    }
    // The code that was taken out of the graph stands there by its words.
    let taken = graph
        .graph
        .code_words
        .iter()
        .filter(|kept| there.get(kept.owner));
    words.extend(taken.flat_map(|kept| kept.words.iter().cloned()));
    // Code inside of code sees them too.
    own.extend(blocks().flat_map(|block| &block.others).map(String::as_str));
    own.extend(tree.modules().values().map(|module| &module.name[..]));
    own.extend(graph.defined_types().iter().map(|of| of.name()));
    own.extend(graph.traits().iter().map(|of| &of.name[..]));
    words
        .into_iter()
        .filter(|word| !own.contains(word.as_str()))
        .collect()
}
