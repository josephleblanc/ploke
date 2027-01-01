//! Which builds have a thing. The library and its unit tests are two builds of one target, and the graph has the things of
//! both. In rustc code sees only what its own build has: `#[cfg(test)] fn run()` neither answers for normal code nor hides
//! another `run` from it.
//!
//! So each lookup compares the builds of the thing with those of the code that asks. What only one of them has is a doubt for
//! code that is in both.
//!
//! This is a stopgap. rustc looks each name up once for each build, and so should ploke: then code in both builds has an answer
//! for each, where it is open here.
//!
//! The same doubt is on what the graph has, but nobody knows whether any build has it: see [`Doubts`].

use std::collections::{HashMap, HashSet};

use crate::parser::{
    ParsedCodeGraph,
    expand::Builds,
    graph::{GraphAccess, GraphNode},
    nodes::{
        AnyNodeId, AsAnyNodeId, Attribute, CallOutcome, ItemSpan, MacroCallNodeId, ModuleNodeId,
        TypeDefNode,
    },
    relations::SyntacticRelation,
    visitor::ActiveCfg,
};
use crate::{discovery::TargetKind, resolve::module_tree::ModuleTree};

/// Whether the build that asks has a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Has {
    Yes,
    No,
    /// The code that asks is in two builds, and only one of them has it. Or nobody knows whether they have it.
    OneOfTwo,
}

/// The builds that have a thing, and whether it may be missing in all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct There {
    pub(super) builds: Builds,
    pub(super) is_open: bool,
}

impl From<Builds> for There {
    fn from(builds: Builds) -> Self {
        let is_open = false;
        Self { builds, is_open }
    }
}

/// What in the graph of a package may not be there, or not as it is.
pub(super) struct Doubts<'a> {
    cfg: Option<&'a ActiveCfg>,
    calls: HashSet<MacroCallNodeId>,
}

impl<'a> Doubts<'a> {
    pub(super) fn of(graph: &'a ParsedCodeGraph) -> Self {
        let mut calls = HashSet::new();
        // A call comes before those that it makes.
        for call in graph.macro_calls() {
            let is_open = is_guess(&call.outcome);
            if is_open || call.outer.is_some_and(|outer| calls.contains(&outer)) {
                calls.insert(call.id);
            }
        }
        let cfg = graph.crate_context.as_ref();
        let cfg = cfg.map(|context| &*context.cfg);
        Self { cfg, calls }
    }

    /// Whether only the build script could say that an item with these conditions is there, or another macro could stand for the
    /// one that made it.
    pub(super) fn has(&self, conditions: &[String], span: ItemSpan) -> bool {
        self.is_by_script(conditions) || span.call().is_some_and(|call| self.calls.contains(&call))
    }

    pub(super) fn is_by_script(&self, conditions: &[String]) -> bool {
        !conditions.is_empty() && self.cfg.is_some_and(|cfg| cfg.is_by_script(conditions))
    }
}

pub(super) fn span_of(node: &TypeDefNode) -> ItemSpan {
    match node {
        TypeDefNode::Struct(node) => node.span,
        TypeDefNode::Enum(node) => node.span,
        TypeDefNode::Union(node) => node.span,
        TypeDefNode::TypeAlias(node) => node.span,
    }
}

/// Whether what the call makes is that of a macro which the build may not use.
pub(super) fn is_guess(outcome: &CallOutcome) -> bool {
    match outcome {
        CallOutcome::ExpandedUnsure | CallOutcome::ExpandedVersionGuess => true,
        CallOutcome::Expanded | CallOutcome::Gap(_) => false,
    }
}

/// The builds of one thing.
#[derive(Debug, Clone, Copy)]
pub(super) struct Seen {
    /// Those of its own target.
    own: Builds,
    /// Those of others that use the library. They get it without its unit tests, but their tests can ask for more features.
    by_others: Builds,
    /// See [`Doubts`].
    is_open: bool,
}

impl Seen {
    fn by(self, others: bool) -> There {
        let builds = match others {
            true => self.by_others,
            false => self.own,
        };
        let is_open = self.is_open;
        There { builds, is_open }
    }

    fn and(self, other: Self) -> Self {
        Self {
            own: self.own.and(other.own),
            by_others: self.by_others.and(other.by_others),
            is_open: self.is_open || other.is_open,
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
            is_open: false,
        };
        match is_test {
            true => Self {
                own: seen.own.and(in_tests),
                by_others: Builds {
                    normal: false,
                    test: false,
                },
                is_open: false,
            },
            false => seen,
        }
    }
}

/// The things of a package that not every build has by what is said of themselves, or that are in [`Doubts`]. Modules are in
/// [`OfModules`].
pub(super) type Conditional = HashMap<AnyNodeId, Seen>;

pub(super) fn conditional(graph: &ParsedCodeGraph) -> Conditional {
    let mut found = Conditional::new();
    let Some(context) = &graph.crate_context else {
        return found;
    };
    let all = context.cfg.all_builds();
    let doubts = Doubts::of(graph);
    let mut add =
        |id: AnyNodeId, conditions: &[String], attributes: &[Attribute], span: Option<_>| {
            // `#[bench]` too, which only nightly Rust has.
            let is_test = attributes
                .iter()
                .any(|own| own.name == "test" || own.name == "bench");
            let is_open = span.is_some_and(|span| doubts.has(conditions, span));
            if !is_test && !is_open && conditions.is_empty() {
                return;
            }
            let seen = Seen::of(&context.cfg, conditions, is_test);
            let seen = Seen { is_open, ..seen };
            if is_open || seen.own != all || seen.by_others != all {
                found.insert(id, seen);
            }
        };
    for node in graph.functions() {
        add(
            node.id.into(),
            &node.cfgs,
            &node.attributes,
            Some(node.span),
        );
    }
    for node in graph.consts() {
        add(node.id.into(), &node.cfgs, &[], Some(node.span));
    }
    for node in graph.statics() {
        add(node.id.into(), &node.cfgs, &[], Some(node.span));
    }
    for node in graph.macros() {
        add(node.id.into(), &node.cfgs, &[], Some(node.span));
    }
    for node in graph.use_statements() {
        add(node.id.into(), &node.cfgs, &[], Some(node.span));
    }
    for node in graph.defined_types() {
        // The name leads to it, and `Links::by_script` has the doubt about it. So its own impls stay those of its name.
        add(node.any_id(), node.cfgs(), &[], None);
        if let TypeDefNode::Enum(node) = node {
            for own in &node.variants {
                add(own.id.into(), &own.cfgs, &[], Some(node.span));
            }
        }
    }
    for node in graph.traits() {
        add(node.id.into(), &node.cfgs, &[], Some(node.span));
        for own in &node.methods {
            add(own.id.into(), &own.cfgs, &[], Some(own.span));
        }
        for own in &node.assoc_consts {
            add(own.id.into(), &own.cfgs, &[], Some(own.span));
        }
        for own in &node.assoc_types {
            add(own.id.as_any(), &own.cfgs, &[], Some(own.span));
        }
    }
    for node in graph.impls() {
        add(node.id.into(), &node.cfgs, &[], Some(node.span));
        for own in &node.methods {
            add(own.id.into(), &own.cfgs, &[], Some(own.span));
        }
        for own in &node.assoc_consts {
            add(own.id.into(), &own.cfgs, &[], Some(own.span));
        }
        for own in &node.assoc_types {
            add(own.id.as_any(), &own.cfgs, &[], Some(own.span));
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
    ) -> There {
        self.seen(conditional, module, parts).by(others)
    }

    /// Those of all of the target.
    pub(super) fn of_target(&self) -> Builds {
        self.target.own
    }

    /// Whether the thing is in [`Doubts`] by itself.
    pub(super) fn is_open(conditional: &Conditional, id: AnyNodeId) -> bool {
        conditional.get(&id).is_some_and(|seen| seen.is_open)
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
            is_open: false,
        }
    }
}

/// Whether code in the builds `asks` has a thing that is there as `there` says.
pub(super) fn has(there: There, asks: Builds) -> Has {
    let There { builds, is_open } = there;
    if builds.has_all_of(asks) && !is_open {
        Has::Yes
    } else if builds.and(asks).has_any() || is_open {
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
) -> Vec<(AnyNodeId, There)> {
    let mut conditional = conditional(graph);
    // Names in the code do not ask: whoever sees such an item stands in the same part.
    for block in graph.graph.code_blocks.iter().filter(|block| block.in_one) {
        for item in &block.items {
            let seen = conditional.entry(item.as_any());
            seen.or_insert_with(|| Seen::all_of(graph)).is_open = true;
        }
    }
    let all = modules.target.by(others);
    let mut found = Vec::new();
    let mut add = |module: ModuleNodeId, parts: &[AnyNodeId]| {
        let there = modules.of(&conditional, Some(module), parts, others);
        if there != all {
            found.push((*parts.last().expect("a thing"), there));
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
