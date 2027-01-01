//! Which builds have a thing. The library and its unit tests are two builds of one target, and the graph has the things of
//! both. In rustc code sees only what its own build has: `#[cfg(test)] fn run()` neither answers for normal code nor hides
//! another `run` from it.
//!
//! So each lookup compares the builds of the thing with those of the code that asks. What only one of them has is a doubt for
//! code that is in both.
//!
//! This is a stopgap. rustc looks each name up once for each build, and so should ploke: then code in both builds has an answer
//! for each, where it is open here.

use std::collections::HashMap;

use crate::parser::{
    ParsedCodeGraph,
    expand::Builds,
    graph::{GraphAccess, GraphNode},
    nodes::{AnyNodeId, AsAnyNodeId, Attribute, ModuleNodeId, TypeDefNode},
    relations::SyntacticRelation,
    visitor::ActiveCfg,
};
use crate::{discovery::TargetKind, resolve::module_tree::ModuleTree};

/// Whether the build that asks has a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Has {
    Yes,
    No,
    /// The code that asks is in two builds, and only one of them has it.
    OneOfTwo,
}

/// The builds of one thing.
#[derive(Debug, Clone, Copy)]
pub(super) struct Seen {
    /// Those of its own target.
    own: Builds,
    /// Those of others that use the library. They get it without its unit tests, but their tests can ask for more features.
    by_others: Builds,
}

impl Seen {
    fn by(self, others: bool) -> Builds {
        match others {
            true => self.by_others,
            false => self.own,
        }
    }

    fn and(self, other: Self) -> Self {
        Self {
            own: self.own.and(other.own),
            by_others: self.by_others.and(other.by_others),
        }
    }

    fn of(cfg: &ActiveCfg, conditions: &[String], is_test: bool) -> Self {
        let in_tests = Builds {
            normal: false,
            test: true,
        };
        let seen = Self {
            own: cfg.builds(conditions),
            by_others: cfg.builds_for_others(conditions),
        };
        match is_test {
            true => Self {
                own: seen.own.and(in_tests),
                by_others: Builds {
                    normal: false,
                    test: false,
                },
            },
            false => seen,
        }
    }
}

/// The things of a package that say of themselves that not every build has them. Modules are in [`OfModules`].
pub(super) type Conditional = HashMap<AnyNodeId, Seen>;

pub(super) fn conditional(graph: &ParsedCodeGraph) -> Conditional {
    let mut found = Conditional::new();
    let Some(context) = &graph.crate_context else {
        return found;
    };
    let all = context.cfg.all_builds();
    let mut add = |id: AnyNodeId, conditions: &[String], attributes: &[Attribute]| {
        // `#[bench]` too, which only nightly Rust has.
        let is_test = attributes
            .iter()
            .any(|own| own.name == "test" || own.name == "bench");
        if !is_test && conditions.is_empty() {
            return;
        }
        let seen = Seen::of(&context.cfg, conditions, is_test);
        if seen.own != all || seen.by_others != all {
            found.insert(id, seen);
        }
    };
    for node in graph.functions() {
        add(node.id.into(), &node.cfgs, &node.attributes);
    }
    for node in graph.consts() {
        add(node.id.into(), &node.cfgs, &[]);
    }
    for node in graph.statics() {
        add(node.id.into(), &node.cfgs, &[]);
    }
    for node in graph.macros() {
        add(node.id.into(), &node.cfgs, &[]);
    }
    for node in graph.use_statements() {
        add(node.id.into(), &node.cfgs, &[]);
    }
    for node in graph.defined_types() {
        add(node.any_id(), node.cfgs(), &[]);
        if let TypeDefNode::Enum(node) = node {
            for own in &node.variants {
                add(own.id.into(), &own.cfgs, &[]);
            }
        }
    }
    for node in graph.traits() {
        add(node.id.into(), &node.cfgs, &[]);
        for own in &node.methods {
            add(own.id.into(), &own.cfgs, &[]);
        }
        for own in &node.assoc_consts {
            add(own.id.into(), &own.cfgs, &[]);
        }
        for own in &node.assoc_types {
            add(own.id.as_any(), &own.cfgs, &[]);
        }
    }
    for node in graph.impls() {
        add(node.id.into(), &node.cfgs, &[]);
        for own in &node.methods {
            add(own.id.into(), &own.cfgs, &[]);
        }
        for own in &node.assoc_consts {
            add(own.id.into(), &own.cfgs, &[]);
        }
        for own in &node.assoc_types {
            add(own.id.as_any(), &own.cfgs, &[]);
        }
    }
    found
}

/// The builds of one target, and its modules that not all of them have.
pub(super) struct OfModules {
    target: Seen,
    some: HashMap<ModuleNodeId, Seen>,
}

impl OfModules {
    pub(super) fn new(graph: &ParsedCodeGraph, tree: &ModuleTree) -> Self {
        let all = Seen::all_of(graph);
        let mut found = Self {
            target: all,
            some: HashMap::new(),
        };
        let Some(context) = &graph.crate_context else {
            return found;
        };
        let root = tree.modules().get(&tree.root());
        let root = root.and_then(|root| root.file_path());
        let mut targets = context.targets.iter();
        let own = targets.find(|own| Some(&own.root) == root);
        // `cfg(test)` holds in the files of `tests/`, and they are in no normal build.
        if own.is_some_and(|own| own.kind == TargetKind::Test) && all.own.test {
            found.target.own.normal = false;
        }
        let modules = tree.modules().values();
        let own = modules.filter(|module| !module.cfgs.is_empty());
        let own = own.map(|module| (module.id, Seen::of(&context.cfg, &module.cfgs, false)));
        let own: HashMap<ModuleNodeId, Seen> = own.collect();
        if own.is_empty() {
            return found;
        }
        for id in tree.modules().keys().copied() {
            let around = std::iter::successors(Some(id), |id| tree.get_parent_module_id(*id));
            let around = around.flat_map(|id| [Some(id), tree.declaration_of(id)]);
            let mut around = around.flatten().filter_map(|id| own.get(&id)).peekable();
            if around.peek().is_none() {
                continue;
            }
            let seen = around.fold(found.target, |seen, own| seen.and(*own));
            let line = tree.declaration_of(id);
            found.some.extend(line.map(|line| (line, seen)));
            found.some.insert(id, seen);
        }
        found
    }

    /// The builds that have all of `parts`, which stand in `module`.
    fn seen(
        &self,
        conditional: &Conditional,
        module: Option<ModuleNodeId>,
        parts: &[AnyNodeId],
    ) -> Seen {
        let own = module.and_then(|module| self.some.get(&module));
        // What no build has, or what nobody knows, is in `switched_off`. Code in it sees all.
        let own = own.filter(|own| own.own.has_any());
        let parts = parts.iter().filter_map(|id| conditional.get(id));
        let around = own.copied().unwrap_or(self.target);
        parts.fold(around, |seen, own| seen.and(*own))
    }

    /// Those of a thing, for its own target or for `others`.
    pub(super) fn of(
        &self,
        conditional: &Conditional,
        module: Option<ModuleNodeId>,
        parts: &[AnyNodeId],
        others: bool,
    ) -> Builds {
        self.seen(conditional, module, parts).by(others)
    }

    /// Those of all of the target.
    pub(super) fn of_target(&self) -> Builds {
        self.target.own
    }
}

impl Seen {
    fn all_of(graph: &ParsedCodeGraph) -> Self {
        let all = graph.crate_context.as_ref();
        let all = all.map_or(
            Builds {
                normal: true,
                test: true,
            },
            |context| context.cfg.all_builds(),
        );
        Self {
            own: all,
            by_others: all,
        }
    }
}

/// Whether code in the builds `asks` has a thing that is in the builds `there`.
pub(super) fn has(there: Builds, asks: Builds) -> Has {
    if there.has_all_of(asks) {
        Has::Yes
    } else if there.and(asks).has_any() {
        Has::OneOfTwo
    } else {
        Has::No
    }
}

/// All in `tree` that not every build has, with those that have it: items, and what is in traits and impls.
pub(super) fn not_in_all(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
    modules: &OfModules,
    others: bool,
) -> Vec<(AnyNodeId, Builds)> {
    let conditional = conditional(graph);
    let all = modules.target.by(others);
    let mut found = Vec::new();
    let mut add = |module: ModuleNodeId, parts: &[AnyNodeId]| {
        let builds = modules.of(&conditional, Some(module), parts, others);
        if builds != all {
            found.push((*parts.last().expect("a thing"), builds));
        }
    };
    let mut homes: HashMap<AnyNodeId, (ModuleNodeId, Vec<AnyNodeId>)> = HashMap::new();
    for relation in tree.tree_relations() {
        if let SyntacticRelation::Contains { source, target } = relation.rel() {
            // What the code around it asks holds for it too.
            let mut parts = tree.code_around(*target);
            parts.push(target.as_any());
            add(*source, &parts);
            homes.insert(target.as_any(), (*source, parts));
        }
    }
    for relation in tree.tree_relations() {
        let (home, id) = match relation.rel() {
            SyntacticRelation::ImplAssociatedItem { source, target } => {
                (source.as_any(), target.as_any())
            }
            SyntacticRelation::TraitAssociatedItem { source, target } => {
                (source.as_any(), target.as_any())
            }
            _ => continue,
        };
        if let Some((module, around)) = homes.get(&home) {
            add(*module, &[&around[..], &[id]].concat());
        }
    }
    found
}
