//! What could not be linked to a definition in the crate, and why.
//!
//! Linking gives either a relation or an entry here. The cause is worked out only after linking has
//! failed, so it adds nothing to the names that do resolve.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::discovery::TargetKind;
use crate::parser::{
    ParsedCodeGraph,
    graph::{GraphAccess, GraphNode},
    nodes::{
        AnyTypeId, AsAnyNodeId, ImportKind, ImportNode, ImportNodeId, MacroCallOwner, MacroTypeId,
        ModuleNodeId, OrdinaryTypeSourceId, PrimaryNodeId, TraitTypeSourceId,
    },
    relations::SyntacticRelation,
    types::TypeNode,
};

use super::{RelationIndexer, module_tree::ModuleTree};

/// A `use` that brings no item of this crate into scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedImport {
    pub import: ImportNodeId,
    pub cause: Cause,
}

/// A path in type position that was not linked to a definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedType {
    pub source: UnresolvedTypeSource,
    pub path: Vec<String>,
    pub cause: Cause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum UnresolvedTypeSource {
    Ordinary(OrdinaryTypeSourceId),
    Trait(TraitTypeSourceId),
    Macro(MacroTypeId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cause {
    /// A type of the language itself, such as `u8`.
    Builtin,
    /// Defined in another crate, which is not parsed. Names of the standard prelude are in `std`.
    OtherCrate(String),
    /// Depends on the type of something: `T::Item`, `<T as Trait>::Out`, or `Self` in a trait.
    NeedsTypes,
    /// A macro call in place of a type. What it expands to is not known.
    Macro,
    /// The path goes on inside an item that is not a module, such as `Enum::Variant`.
    InsideItem(PrimaryNodeId),
    /// The path leads to an item of a kind that does not fit, such as a function in place of a type.
    OtherKind(PrimaryNodeId),
    /// The name is brought in by an import that has a link, but not to something that fits.
    ThroughImport(ImportNodeId),
    /// `module` has no such name. It has macro calls that are not expanded and may define it.
    MaybeFromMacro { module: ModuleNodeId },
    /// `module` has no such name. It has glob imports that may bring it in.
    MaybeFromGlob { module: ModuleNodeId },
    /// `module` has no such name, and nothing in it explains why.
    NotFound { module: ModuleNodeId },
    /// The definition is there and was not linked, which is a fault in ploke.
    Missed(PrimaryNodeId),
}

impl Cause {
    /// A short name, for counting.
    pub fn label(&self) -> &'static str {
        match self {
            Cause::Builtin => "builtin",
            Cause::OtherCrate(_) => "other crate",
            Cause::NeedsTypes => "needs types",
            Cause::Macro => "macro",
            Cause::InsideItem(_) => "inside item",
            Cause::OtherKind(_) => "other kind",
            Cause::ThroughImport(_) => "through import",
            Cause::MaybeFromMacro { .. } => "macro?",
            Cause::MaybeFromGlob { .. } => "glob?",
            Cause::NotFound { .. } => "not found",
            Cause::Missed(_) => "missed",
        }
    }
}

/// What the lookups of every module tree need to know about the graph.
pub(crate) struct GraphIndex<'a> {
    pub(super) graph: &'a ParsedCodeGraph,
    pub(super) type_by_id: HashMap<AnyTypeId, &'a TypeNode>,
    name_of: HashMap<PrimaryNodeId, &'a str>,
    imports: HashMap<ImportNodeId, &'a ImportNode>,
    with_macros: HashSet<ModuleNodeId>,
    /// The name of the library in this package, by which its programs and tests import it.
    own_library: Option<String>,
}

impl<'a> GraphIndex<'a> {
    pub(crate) fn new(graph: &'a ParsedCodeGraph) -> Self {
        let mut name_of: HashMap<PrimaryNodeId, &'a str> = HashMap::new();
        name_of.extend(graph.functions().iter().map(|n| (n.id.into(), n.name())));
        name_of.extend(graph.traits().iter().map(|n| (n.id.into(), n.name())));
        name_of.extend(graph.consts().iter().map(|n| (n.id.into(), n.name())));
        name_of.extend(graph.statics().iter().map(|n| (n.id.into(), n.name())));
        name_of.extend(graph.macros().iter().map(|n| (n.id.into(), n.name())));
        name_of.extend(graph.modules().iter().map(|n| (n.id.into(), n.name())));
        name_of.extend(graph.defined_types().iter().filter_map(|node| {
            let id = PrimaryNodeId::try_from(node.any_id()).ok()?;
            Some((id, node.name()))
        }));
        let imports: HashMap<_, _> = graph.use_statements().iter().map(|n| (n.id, n)).collect();
        name_of.extend(
            imports
                .values()
                .filter(|import| !import.is_glob)
                .map(|import| (import.id.into(), import.visible_name.as_str())),
        );
        let with_macros = graph
            .macro_calls()
            .iter()
            .filter_map(|call| match call.owner {
                MacroCallOwner::Module(module) => Some(module),
                MacroCallOwner::Impl(_) | MacroCallOwner::Trait(_) => None,
            })
            .collect();
        let types = graph.type_graph().iter();
        let context = graph.crate_context.as_ref();
        Self {
            graph,
            type_by_id: types.map(|node| (node.id(), node)).collect(),
            name_of,
            imports,
            with_macros,
            own_library: context.and_then(|context| {
                let mut targets = context.targets.iter();
                let library = targets.find(|target| target.kind == TargetKind::Lib)?;
                Some(library.name.replace('-', "_"))
            }),
        }
    }
}

/// The names that each module of a tree declares or imports.
pub(crate) struct ModuleNames<'a> {
    index: &'a GraphIndex<'a>,
    tree: &'a ModuleTree,
    names: HashMap<ModuleNodeId, HashMap<&'a str, Vec<PrimaryNodeId>>>,
    globs: HashMap<ModuleNodeId, Vec<ImportNodeId>>,
    failed_imports: HashMap<ImportNodeId, &'a Cause>,
    /// The names of the package's library, if the tree belongs to another target, such as a test.
    library: Option<&'a ModuleNames<'a>>,
}

impl<'a> ModuleNames<'a> {
    pub(crate) fn new(
        index: &'a GraphIndex<'a>,
        tree: &'a ModuleTree,
        library: Option<&'a ModuleNames<'a>>,
    ) -> Self {
        let mut names: HashMap<_, HashMap<&'a str, Vec<PrimaryNodeId>>> = HashMap::new();
        let mut globs: HashMap<_, Vec<ImportNodeId>> = HashMap::new();
        for relation in tree.tree_relations() {
            let SyntacticRelation::Contains { source, target } = relation.rel() else {
                continue;
            };
            if let PrimaryNodeId::Import(id) = target
                && index.imports.get(id).is_some_and(|import| import.is_glob)
            {
                globs.entry(*source).or_default().push(*id);
            }
            if let Some(name) = index.name_of.get(target) {
                let own = names.entry(*source).or_default();
                own.entry(*name).or_default().push(*target);
            }
        }
        let failed_imports = tree
            .unresolved_imports()
            .iter()
            .map(|unresolved| (unresolved.import, &unresolved.cause))
            .collect();
        Self {
            index,
            tree,
            names,
            globs,
            failed_imports,
            library,
        }
    }

    /// The names of the target that `module` belongs to. A file that the library and this target both
    /// use belongs to this target here.
    fn home(&self, module: ModuleNodeId) -> &Self {
        match self.library {
            Some(library) if !self.tree.modules().contains_key(&module) => library,
            _ => self,
        }
    }

    /// The same for the module that has `import`.
    fn home_of_import(&self, import: ImportNodeId) -> &Self {
        let id = import.as_any();
        let mut relations = self.tree.get_iter_relations_to(&id);
        let is_here = relations.any(|r| matches!(r.rel(), SyntacticRelation::Contains { .. }));
        match self.library {
            Some(library) if !is_here => library,
            _ => self,
        }
    }

    /// What `module` declares or imports as `name`, without glob imports.
    pub(super) fn named(&self, module: ModuleNodeId, name: &str) -> &[PrimaryNodeId] {
        let own = self.home(module).names.get(&module);
        own.and_then(|own| own.get(name)).map_or(&[], Vec::as_slice)
    }

    /// Every item and import of `module`.
    pub(super) fn all_in(&self, module: ModuleNodeId) -> impl Iterator<Item = PrimaryNodeId> {
        let named = self.home(module).names.get(&module).into_iter().flatten();
        let globs = self.globs_in(module).iter().map(|id| (*id).into());
        named.flat_map(|(_, ids)| ids.iter().copied()).chain(globs)
    }

    /// The root of the crate that `name` stands for, if it is this one or the library of the package.
    /// `extern crate` in the root module makes a name known in the whole crate.
    pub(super) fn crate_root(&self, name: &str) -> Option<ModuleNodeId> {
        let declared = self.named(self.tree.root(), name).iter();
        let mut declared = declared.filter_map(|id| match id {
            PrimaryNodeId::Import(id) => self.import(*id),
            _ => None,
        });
        let declared = declared.find(|import| matches!(import.kind, ImportKind::ExternCrate));
        match declared {
            Some(import) => self.root_of_extern_crate(import),
            None => self.library_root(name),
        }
    }

    /// The same for the crate that an `extern crate` line names.
    pub(super) fn root_of_extern_crate(&self, import: &ImportNode) -> Option<ModuleNodeId> {
        match import.source_path().first()?.as_str() {
            "self" => Some(self.tree.root()),
            name => self.library_root(name),
        }
    }

    fn library_root(&self, name: &str) -> Option<ModuleNodeId> {
        let library = self.library?;
        (self.index.own_library.as_deref() == Some(name)).then(|| library.tree.root())
    }

    /// What an import was linked to.
    pub(super) fn sources_of(&self, import: ImportNodeId) -> Vec<PrimaryNodeId> {
        let id = import.as_any();
        let relations = self.home_of_import(import).tree.get_iter_relations_to(&id);
        relations
            .filter_map(|relation| match relation.rel() {
                SyntacticRelation::ImportedBy { source, .. } => Some(*source),
                _ => None,
            })
            .collect()
    }

    pub(super) fn globs_in(&self, module: ModuleNodeId) -> &[ImportNodeId] {
        let globs = self.home(module).globs.get(&module);
        globs.map_or(&[], Vec::as_slice)
    }

    /// The name of an item, or for an import the name it brings in. A glob import has none.
    pub(super) fn name_of(&self, id: PrimaryNodeId) -> Option<&'a str> {
        self.index.name_of.get(&id).copied()
    }

    pub(super) fn import(&self, id: ImportNodeId) -> Option<&'a ImportNode> {
        self.index.imports.get(&id).copied()
    }

    /// Why `path`, written in `module`, was not linked to an item that `fits`.
    ///
    /// `skip` is the import being explained, which would otherwise find itself in `use name;`.
    pub(super) fn explain(
        &self,
        module: ModuleNodeId,
        path: &[String],
        skip: Option<ImportNodeId>,
        fits: impl Fn(PrimaryNodeId) -> bool,
    ) -> Cause {
        let mut module = self.definition_of(module);
        let mut names = path.iter().map(String::as_str).peekable();
        if names.next_if(|name| name.is_empty()).is_some() {
            // `::name` is another crate, except that in edition 2015 it may also be an item of this one.
            match names.peek() {
                Some(name) if self.crate_root(name).is_some() => {}
                Some(name) if !self.tree.paths_from_root() || self.is_crate_name(name) => {
                    return Cause::OtherCrate(name.to_string());
                }
                _ => module = self.tree.root(),
            }
        }
        let mut relative = true;
        while let Some(keyword) = names.next_if(|name| matches!(*name, "crate" | "self" | "super"))
        {
            relative = false;
            module = match keyword {
                "crate" => self.tree.root(),
                "super" => match self.tree.get_parent_module_id(module) {
                    Some(parent) => self.definition_of(parent),
                    None => return Cause::NotFound { module },
                },
                _ => module,
            };
        }

        while let Some(name) = names.next() {
            let first = std::mem::take(&mut relative);
            let found: Vec<_> = self
                .named(module, name)
                .iter()
                .copied()
                .filter(|id| skip.is_none_or(|skip| *id != PrimaryNodeId::Import(skip)))
                .collect();

            let is_last = names.peek().is_none();
            if is_last && let Some(id) = found.iter().find(|id| fits(**id)) {
                return Cause::Missed(*id);
            }
            let inner = found.iter().find_map(|id| match id {
                PrimaryNodeId::Module(id) => Some(*id),
                _ => None,
            });
            if !is_last && let Some(inner) = inner {
                module = self.definition_of(inner);
                continue;
            }
            if first
                && found.is_empty()
                && let Some(root) = self.crate_root(name)
            {
                module = root;
                continue;
            }
            let import = found.iter().find_map(|id| match id {
                PrimaryNodeId::Import(id) => self.index.imports.get(id),
                _ => None,
            });
            return match (import, found.first()) {
                (Some(import), _) => self.explain_import(import),
                (None, Some(item)) if is_last => Cause::OtherKind(*item),
                (None, Some(item)) => Cause::InsideItem(*item),
                (None, None) if first => self
                    .outside_the_crate(name)
                    .unwrap_or_else(|| self.not_in(module)),
                (None, None) => self.not_in(module),
            };
        }
        Cause::Missed(module.into())
    }

    /// Why a glob import of `module` brings in nothing. `None` if there is nothing to bring in.
    pub(super) fn why_empty(&self, module: ModuleNodeId) -> Option<Cause> {
        match self.not_in(self.definition_of(module)) {
            Cause::NotFound { .. } => None,
            cause => Some(cause),
        }
    }

    fn explain_import(&self, import: &ImportNode) -> Cause {
        if let Some(cause) = self
            .home_of_import(import.id)
            .failed_imports
            .get(&import.id)
        {
            return (*cause).clone();
        }
        let root = import.source_path().iter().find(|name| !name.is_empty());
        match root {
            Some(root) if import.kind == ImportKind::ExternCrate || self.is_crate_name(root) => {
                Cause::OtherCrate(root.clone())
            }
            _ => Cause::ThroughImport(import.id),
        }
    }

    fn outside_the_crate(&self, name: &str) -> Option<Cause> {
        if self.is_crate_name(name) {
            Some(Cause::OtherCrate(name.to_string()))
        } else if BUILTIN_TYPES.contains(&name) {
            Some(Cause::Builtin)
        } else if PRELUDE.contains(&name) {
            Some(Cause::OtherCrate("std".to_string()))
        } else {
            None
        }
    }

    fn is_crate_name(&self, name: &str) -> bool {
        matches!(name, "std" | "core" | "alloc" | "proc_macro" | "test")
            || self.index.graph.is_dependency(name)
            || self.index.own_library.as_deref() == Some(name)
    }

    fn not_in(&self, module: ModuleNodeId) -> Cause {
        if self.index.with_macros.contains(&module) {
            Cause::MaybeFromMacro { module }
        } else if !self.globs_in(module).is_empty() {
            Cause::MaybeFromGlob { module }
        } else {
            Cause::NotFound { module }
        }
    }

    /// The module with the items: for `mod name;`, the one in the file.
    pub(super) fn definition_of(&self, module: ModuleNodeId) -> ModuleNodeId {
        let source = module.as_any();
        let relations = self.home(module).tree.get_iter_relations_from(&source);
        relations
            .into_iter()
            .flatten()
            .find_map(|relation| match relation.rel() {
                SyntacticRelation::ResolvesToDefinition { target, .. }
                | SyntacticRelation::CustomPath { target, .. } => Some(*target),
                _ => None,
            })
            .unwrap_or(module)
    }
}

pub(super) const BUILTIN_TYPES: [&str; 19] = [
    "bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64",
    "u128", "usize", "f16", "f32", "f64", "f128",
];

/// The types and traits of `std::prelude`, all editions.
const PRELUDE: [&str; 39] = [
    "Option",
    "Result",
    "Box",
    "String",
    "Vec",
    "Copy",
    "Send",
    "Sized",
    "Sync",
    "Unpin",
    "Drop",
    "Fn",
    "FnMut",
    "FnOnce",
    "AsyncFn",
    "AsyncFnMut",
    "AsyncFnOnce",
    "AsMut",
    "AsRef",
    "From",
    "Into",
    "Default",
    "Iterator",
    "Extend",
    "IntoIterator",
    "DoubleEndedIterator",
    "ExactSizeIterator",
    "Clone",
    "Eq",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "FromIterator",
    "Future",
    "IntoFuture",
];
