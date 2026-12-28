//! Typed type-resolution facts for the post-merge semantic bridge.
//!
//! This module is the v2 shape of the legacy `type_resolution` pass. The older module
//! emits report rows that combine the type-use site, resolution state, broad
//! target enum, and resolved `TypeId` promotion. This module keeps those facts
//! separate and constructs [`TypeRelation`] values at the boundary where source
//! and target endpoint membership has been proven.
//!
//! The hot path should prefer:
//!
//! ```text
//! TypeId/AnyNodeId copies + ModuleTree relation indexes + typed endpoint proof
//! ```
//!
//! over broad graph scans. Heap-backed node/type payloads are still read at
//! proof boundaries: type-kind refinement, generic-parameter-kind refinement,
//! and name/path lookup.
//!
//! This pass is meant to run after [`ModuleTree`] construction has finished:
//! module declarations have been linked to definitions, `#[path]` has been
//! reconciled, unlinked file modules have been pruned, and import backlinks
//! have been indexed. At that point type resolution is a relation-construction
//! pass over an assumed-valid Rust graph, not a diagnostic pass over arbitrary
//! source. Internal contradictions are returned as [`SynParserError`]; external
//! or currently unsupported targets are listed as [`UnresolvedType`], with the cause.

use std::collections::{HashMap, HashSet};

use itertools::{Either, Itertools};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        graph::{GraphAccess, GraphNode},
        nodes::{
            AnyNodeId, AnyTypeId, AsAnyNodeId, AssocConstNode, AssocConstNodeId, AssocTypeNode,
            AssociatedItemNodeId, AssociatedItemOwnerId, ConstNodeId, GenericParamOwnerId,
            ImportKind, ImportNode, ImportNodeId, MethodNode, MethodNodeId, ModuleNodeId,
            OrdinaryTypeSourceId, OrdinaryTypeTargetId, OrdinaryTypeUseId, PrimaryNodeId,
            StaticNodeId, TraitTypeSourceId, TraitTypeTargetId, TypeGenericParamNodeId,
        },
        relations::{SyntacticRelation, TypeRelation},
        types::{GenericParamKind, GenericParamNode, TypeNode, TypeWherePredicate, VisibilityKind},
    },
};

use super::{
    RelationIndexer,
    module_tree::ModuleTree,
    unresolved::{
        BUILTIN_TYPES, Cause, GraphIndex, ModuleNames, UnresolvedType, UnresolvedTypeSource,
    },
};

const MAX_IMPORT_CHAIN_DEPTH: usize = 100;
const MAX_TYPE_TREE_STACK: usize = 128;
const MAX_TYPE_TREE_STEPS: usize = 4096;

/// Owned collection adapter for the v2 typed type-relation stream.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeRelationReport {
    pub relations: Vec<TypeRelation>,
    /// The type and trait paths without a relation.
    pub unresolved: Vec<UnresolvedType>,
    pub summary: TypeRelationSummary,
}

/// Compact counters for validating the v2 resolver during migration.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeRelationSummary {
    pub resolved: usize,
}

/// What became of one path in type position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeUse {
    Linked(TypeRelation),
    Unresolved(UnresolvedType),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TypeUseSite {
    context: ResolutionContext,
    source: TypeWorkItem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResolutionContext {
    resolution_context_owner: TypeResolutionScopeOwnerId,
    containing_module: Option<ModuleNodeId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeResolutionScopeOwnerId {
    Generic(GenericParamOwnerId),
    Const(ConstNodeId),
    AssocConst(AssocConstNodeId),
    Static(StaticNodeId),
}

impl TypeResolutionScopeOwnerId {
    fn as_any(self) -> AnyNodeId {
        match self {
            Self::Generic(owner) => owner.as_any(),
            Self::Const(owner) => owner.as_any(),
            Self::AssocConst(owner) => owner.as_any(),
            Self::Static(owner) => owner.as_any(),
        }
    }

    fn generic_owner(self) -> Option<GenericParamOwnerId> {
        match self {
            Self::Generic(owner) => Some(owner),
            Self::Const(_) | Self::AssocConst(_) | Self::Static(_) => None,
        }
    }
}

impl From<GenericParamOwnerId> for TypeResolutionScopeOwnerId {
    fn from(owner: GenericParamOwnerId) -> Self {
        Self::Generic(owner)
    }
}

impl From<ConstNodeId> for TypeResolutionScopeOwnerId {
    fn from(owner: ConstNodeId) -> Self {
        Self::Const(owner)
    }
}

impl From<AssocConstNodeId> for TypeResolutionScopeOwnerId {
    fn from(owner: AssocConstNodeId) -> Self {
        Self::AssocConst(owner)
    }
}

impl From<StaticNodeId> for TypeResolutionScopeOwnerId {
    fn from(owner: StaticNodeId) -> Self {
        Self::Static(owner)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeWorkItem {
    Ordinary(OrdinaryTypeUseId),
    Trait(TraitTypeSourceId),
}

/// V2 resolver that treats `ModuleTree` as the indexed topology and constructs
/// typed relation facts once source and target endpoint proof succeeds.
pub(crate) struct TypeRelationResolver<'a> {
    graph: &'a ParsedCodeGraph,
    tree: &'a ModuleTree,
    type_by_id: &'a HashMap<AnyTypeId, &'a TypeNode>,
    names: ModuleNames<'a>,
}

impl<'a> TypeRelationResolver<'a> {
    /// `library` has the names of the package's library, if `tree` belongs to another target.
    pub(crate) fn new(
        index: &'a GraphIndex<'a>,
        tree: &'a ModuleTree,
        library: Option<&'a ModuleNames<'a>>,
    ) -> Self {
        Self {
            graph: index.graph,
            tree,
            type_by_id: &index.type_by_id,
            names: ModuleNames::new(index, tree, library),
        }
    }

    pub fn resolve_type_relations(&self) -> Result<TypeRelationReport, SynParserError> {
        let uses = self
            .type_uses()
            .collect::<Result<Vec<_>, SynParserError>>()?;
        let (mut relations, mut unresolved): (Vec<_>, Vec<_>) =
            uses.into_iter().partition_map(|found| match found {
                TypeUse::Linked(relation) => Either::Left(relation),
                TypeUse::Unresolved(unresolved) => Either::Right(unresolved),
            });
        relations.sort_unstable();
        relations.dedup();
        unresolved.sort_by_key(|unresolved| unresolved.source);
        unresolved.dedup();

        Ok(TypeRelationReport {
            summary: TypeRelationSummary {
                resolved: relations.len(),
            },
            relations,
            unresolved,
        })
    }

    pub fn type_uses(
        &'a self,
    ) -> impl ParallelIterator<Item = Result<TypeUse, SynParserError>> + 'a {
        self.type_resolution_roots()
            .flat_map_iter(|root| DirectTypeUseIter::new(self, root))
            .flat_map_iter(|site| TypeTreeRelationIter::new(self, site))
    }

    fn type_node(&self, type_id: impl Into<AnyTypeId>) -> Result<&'a TypeNode, SynParserError> {
        let type_id = type_id.into();
        self.type_by_id.get(&type_id).copied().ok_or_else(|| {
            SynParserError::InternalState(format!("type id {type_id} was not found in type graph"))
        })
    }

    fn resolve_ordinary_source(
        &self,
        context: ResolutionContext,
        source: OrdinaryTypeSourceId,
        path: &[String],
        is_fully_qualified: bool,
    ) -> Result<Option<TypeRelation>, SynParserError> {
        if path.len() == 1 && path[0] == "Self" {
            return self
                .resolve_self_target(context)
                .map(|target| target.map(|target| TypeRelation::Ordinary { source, target }));
        }

        if let Some(type_param_id) = self.resolve_type_generic_param(context, path) {
            return Ok(Some(TypeRelation::Ordinary {
                source,
                target: OrdinaryTypeTargetId::from(type_param_id),
            }));
        }

        self.resolve_path_target(context, path, is_fully_qualified, |candidate| {
            self.prove_ordinary_target(candidate)
        })
        .map(|target| target.map(|target| TypeRelation::Ordinary { source, target }))
    }

    fn ordinary_type_use(
        &self,
        context: ResolutionContext,
        source: OrdinaryTypeSourceId,
        path: &[String],
        is_fully_qualified: bool,
    ) -> Result<Option<TypeUse>, SynParserError> {
        match self.resolve_ordinary_source(context, source, path, is_fully_qualified)? {
            Some(relation) => Ok(Some(TypeUse::Linked(relation))),
            None => {
                let source = UnresolvedTypeSource::Ordinary(source);
                self.unresolved_type(context, source, path, is_fully_qualified)
            }
        }
    }

    fn trait_type_use(
        &self,
        context: ResolutionContext,
        source: TraitTypeSourceId,
        path: &[String],
        is_fully_qualified: bool,
    ) -> Result<Option<TypeUse>, SynParserError> {
        match self.resolve_trait_source(context, source, path, is_fully_qualified)? {
            Some(relation) => Ok(Some(TypeUse::Linked(relation))),
            None => {
                let source = UnresolvedTypeSource::Trait(source);
                self.unresolved_type(context, source, path, is_fully_qualified)
            }
        }
    }

    /// Why a path has no target. Called only for those.
    ///
    /// The graph has the items of all targets of a package. One that is not in this tree belongs to
    /// another target, and is reported with that one.
    fn unresolved_type(
        &self,
        context: ResolutionContext,
        source: UnresolvedTypeSource,
        path: &[String],
        is_fully_qualified: bool,
    ) -> Result<Option<TypeUse>, SynParserError> {
        let owner = context.resolution_context_owner.as_any();
        let module = context
            .containing_module
            .or_else(|| self.containing_module(owner));
        let Some(module) = module else {
            return Ok(None);
        };
        let cause = self.explain(context, module, source, path, is_fully_qualified)?;
        Ok(Some(TypeUse::Unresolved(UnresolvedType {
            source,
            path: path.to_vec(),
            cause,
        })))
    }

    fn explain(
        &self,
        context: ResolutionContext,
        module: ModuleNodeId,
        source: UnresolvedTypeSource,
        path: &[String],
        is_fully_qualified: bool,
    ) -> Result<Cause, SynParserError> {
        if is_fully_qualified {
            // For a trait this means `::path`, and for other types `<T as Trait>::path`.
            return Ok(match source {
                UnresolvedTypeSource::Trait(_) => {
                    let mut path = path.to_vec();
                    path.insert(0, String::new());
                    self.names.explain(module, &path, None, |id| {
                        self.prove_trait_target(id.as_any()).is_some()
                    })
                }
                _ => Cause::NeedsTypes,
            });
        }
        if path.first().is_some_and(|name| name == "Self") {
            // `Self` alone fails only for a type that is itself without a target, or has no name.
            let named = match self.impl_for_self_context(context.resolution_context_owner) {
                Some(found) if path.len() == 1 => self.type_node(found.self_type)?,
                _ => return Ok(Cause::NeedsTypes),
            };
            return match named {
                TypeNode::Named(node) if node.path.first().is_none_or(|name| name != "Self") => {
                    self.explain(context, module, source, &node.path, node.is_fully_qualified)
                }
                _ => Ok(Cause::NeedsTypes),
            };
        }
        if let Some(name) = path.get(..1)
            && self.resolve_type_generic_param(context, name).is_some()
        {
            return Ok(Cause::NeedsTypes);
        }
        Ok(self.names.explain(module, path, None, |id| match source {
            UnresolvedTypeSource::Ordinary(_) => self.prove_ordinary_target(id.as_any()).is_some(),
            UnresolvedTypeSource::Trait(_) => self.prove_trait_target(id.as_any()).is_some(),
            UnresolvedTypeSource::Macro(_) => false,
        }))
    }

    fn resolve_self_target(
        &self,
        context: ResolutionContext,
    ) -> Result<Option<OrdinaryTypeTargetId>, SynParserError> {
        let Some(impl_node) = self.impl_for_self_context(context.resolution_context_owner) else {
            return Ok(None);
        };

        let self_context = ResolutionContext {
            resolution_context_owner: GenericParamOwnerId::from(impl_node.id).into(),
            containing_module: context
                .containing_module
                .or_else(|| self.containing_module(impl_node.id.as_any())),
        };

        let TypeNode::Named(node) = self.type_node(impl_node.self_type)? else {
            return Ok(None);
        };

        self.resolve_path_target(
            self_context,
            &node.path,
            node.is_fully_qualified,
            |candidate| self.prove_ordinary_target(candidate),
        )
    }

    fn resolve_trait_source(
        &self,
        context: ResolutionContext,
        source: TraitTypeSourceId,
        path: &[String],
        is_fully_qualified: bool,
    ) -> Result<Option<TypeRelation>, SynParserError> {
        self.resolve_path_target(context, path, is_fully_qualified, |candidate| {
            self.prove_trait_target(candidate)
        })
        .map(|target| target.map(|target| TypeRelation::Trait { source, target }))
    }

    fn resolve_path_target<T>(
        &self,
        context: ResolutionContext,
        path: &[String],
        is_fully_qualified: bool,
        mut prove_target: impl FnMut(AnyNodeId) -> Option<T>,
    ) -> Result<Option<T>, SynParserError> {
        if path.is_empty() {
            return Ok(None);
        }

        if self.is_builtin_path(path) {
            return Ok(None);
        }

        if path.len() == 1 && path[0] == "Self" {
            return Ok(None);
        }

        let containing_module = context
            .containing_module
            .or_else(|| self.containing_module(context.resolution_context_owner.as_any()));
        let Some(mut current_module) = containing_module else {
            return Ok(None);
        };

        let mut start_idx =
            self.start_segment_index(path, is_fully_qualified, &mut current_module)?;
        if !is_fully_qualified
            && let Some((idx, root)) = self.crate_segment(path, current_module)?
        {
            (start_idx, current_module) = (idx, root);
        }
        if start_idx >= path.len() {
            return Ok(None);
        }

        for idx in start_idx..path.len() {
            let is_last = idx == path.len() - 1;
            let segment = path[idx].as_str();
            if is_last {
                return self.resolve_terminal_target(current_module, segment, &mut prove_target);
            }

            current_module = match self.resolve_module_segment(current_module, segment)? {
                Some(module_id) => module_id,
                None => return Ok(None),
            };
        }

        Ok(None)
    }

    /// If `path` starts with the name of the package's library or a name for this crate: where the path goes
    /// on, and the root of that crate. A name declared in `module` comes before that of a crate.
    fn crate_segment(
        &self,
        path: &[String],
        module: ModuleNodeId,
    ) -> Result<Option<(usize, ModuleNodeId)>, SynParserError> {
        let is_global = path.first().is_some_and(String::is_empty);
        let idx = usize::from(is_global);
        let Some(name) = path.get(idx) else {
            return Ok(None);
        };
        let Some(root) = self.names.crate_root(name) else {
            return Ok(None);
        };
        if !is_global && self.resolve_module_segment(module, name)?.is_some() {
            return Ok(None);
        }
        Ok(Some((idx + 1, root)))
    }

    pub(super) fn import(&self, id: ImportNodeId) -> Result<&'a ImportNode, SynParserError> {
        self.names.import(id).ok_or_else(|| {
            SynParserError::InternalState(format!("import {id} is not in the graph"))
        })
    }

    /// Why `import`, whose path starts in `base`, leads nowhere.
    pub(super) fn explain_unlinked(&self, base: ModuleNodeId, import: &ImportNode) -> Cause {
        let path = import.source_path();
        self.names.explain(base, path, Some(import.id), |_| true)
    }

    /// What `import`, written in `module`, brings in. Unlike the first pass over the imports, this
    /// follows other imports and glob imports, and looks in the package's library.
    pub(super) fn import_targets(
        &self,
        module: ModuleNodeId,
        import: &ImportNode,
    ) -> Result<Vec<PrimaryNodeId>, SynParserError> {
        let path = import.source_path();
        if let ImportKind::ExternCrate = import.kind {
            let root = self.names.root_of_extern_crate(import);
            return Ok(root.into_iter().map(PrimaryNodeId::from).collect());
        }
        let mut current = self
            .tree
            .import_base(module, import, self.tree.paths_from_root());
        let mut start = self.start_segment_index(path, false, &mut current)?;
        if let Some((idx, root)) = self.crate_segment(path, current)? {
            (start, current) = (idx, root);
        } else if start == path.len() && path.first().is_some_and(String::is_empty) {
            // `::other_crate::name`
            return Ok(Vec::new());
        }
        let Some(rest) = path.get(start..) else {
            return Ok(Vec::new());
        };
        let modules = match rest.split_last() {
            Some((_, modules)) if !import.is_glob => modules,
            _ => rest,
        };
        for name in modules.iter().filter(|name| *name != "self") {
            match self.resolve_module_segment(current, name)? {
                Some(module) => current = module,
                None => return Ok(Vec::new()),
            }
        }
        if import.is_glob {
            let all = self.names.all_in(current);
            let others = all.filter(|id| *id != import.id.into());
            return others
                .filter_map(|id| match self.is_visible(id, current, module) {
                    Ok(visible) => visible.then_some(Ok(id)),
                    Err(error) => Some(Err(error)),
                })
                .collect();
        }
        match rest.last().map(String::as_str) {
            None | Some("self") => Ok(vec![current.into()]),
            Some(name) => self.bindings(current, name, module, import.id),
        }
    }

    /// Whether `item` of the module `home` may be named in `user`.
    fn is_visible(
        &self,
        item: PrimaryNodeId,
        home: ModuleNodeId,
        user: ModuleNodeId,
    ) -> Result<bool, SynParserError> {
        if self.tree.modules().contains_key(&home) {
            return Ok(self.tree.is_visible_in(item, home, user, self.graph)?);
        }
        let node = self.graph.find_node_unique(item.as_any())?;
        Ok(*node.visibility() == VisibilityKind::Public)
    }

    /// The items and imports that `name` stands for in `module` when `user` names it, without the import
    /// `skip`. A name of the module itself hides the same name from its glob imports.
    fn bindings(
        &self,
        module: ModuleNodeId,
        name: &str,
        user: ModuleNodeId,
        skip: ImportNodeId,
    ) -> Result<Vec<PrimaryNodeId>, SynParserError> {
        let named = self.names.named(module, name).iter().copied();
        let named = named.filter(|id| *id != skip.into()).collect_vec();
        if !named.is_empty() {
            return Ok(named);
        }
        let mut found = Vec::new();
        let mut seen = HashSet::from([skip]);
        let mut globs = Vec::new();
        for &glob in self.names.globs_in(module) {
            if self.is_visible(glob.into(), module, user)? {
                globs.push(glob);
            }
        }
        while let Some(glob) = globs.pop() {
            if !seen.insert(glob) {
                continue;
            }
            let (inner, items) = self.glob_sources(glob);
            let before = found.len();
            found.extend(
                items
                    .into_iter()
                    .filter(|id| self.names.name_of(*id) == Some(name)),
            );
            if found.len() == before {
                globs.extend(inner);
            }
        }
        found.retain(|id| *id != skip.into());
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// What a glob import was linked to: the glob imports of the module it reads, and everything else.
    fn glob_sources(&self, glob: ImportNodeId) -> (Vec<ImportNodeId>, Vec<PrimaryNodeId>) {
        let sources = self.names.sources_of(glob).into_iter();
        sources.partition_map(|source| match source {
            PrimaryNodeId::Import(id) if self.is_glob(id) => Either::Left(id),
            _ => Either::Right(source),
        })
    }

    fn is_glob(&self, import: ImportNodeId) -> bool {
        self.names.import(import).is_some_and(|node| node.is_glob)
    }

    fn prove_ordinary_target(&self, target: AnyNodeId) -> Option<OrdinaryTypeTargetId> {
        match target {
            AnyNodeId::Struct(id) => Some(id.into()),
            AnyNodeId::Enum(id) => Some(id.into()),
            AnyNodeId::Union(id) => Some(id.into()),
            AnyNodeId::TypeAlias(id) => Some(id.into()),
            AnyNodeId::GenericParam(id) => self
                .generic_param_node(id)
                .and_then(|param| TypeGenericParamNodeId::try_refine(id, &param.kind).ok())
                .map(OrdinaryTypeTargetId::from),
            _ => None,
        }
    }

    fn prove_trait_target(&self, target: AnyNodeId) -> Option<TraitTypeTargetId> {
        match target {
            AnyNodeId::Trait(id) => Some(TraitTypeTargetId::from(id)),
            _ => None,
        }
    }

    fn start_segment_index(
        &self,
        path: &[String],
        is_fully_qualified: bool,
        current_module: &mut ModuleNodeId,
    ) -> Result<usize, SynParserError> {
        if is_fully_qualified {
            return Ok(path.len());
        }

        let mut idx = 0usize;
        while let Some(segment) = path.get(idx).map(String::as_str) {
            match segment {
                // `::name`
                "" if !self.tree.paths_from_root() => return Ok(path.len()),
                "" | "crate" => {
                    *current_module = self.tree.root();
                    idx += 1;
                }
                "self" => {
                    idx += 1;
                }
                "super" => {
                    *current_module = self
                        .tree
                        .get_parent_module_id(*current_module)
                        .ok_or_else(|| {
                            SynParserError::InternalState(format!(
                                "type resolution could not find parent module for {} while resolving {}",
                                current_module,
                                path.join("::")
                            ))
                        })?;
                    idx += 1;
                }
                _ => break,
            }
        }

        Ok(idx)
    }

    /// Visits what `segment` can mean in a module. `sink` returns whether it accepts a candidate.
    ///
    /// A name declared or imported explicitly shadows the same name from a glob import.
    fn visit_scope_candidates(
        &self,
        module_id: ModuleNodeId,
        segment: &str,
        sink: &mut impl FnMut(AnyNodeId) -> Result<bool, SynParserError>,
    ) -> Result<(), SynParserError> {
        let mut bound = false;
        for candidate in self.names.named(module_id, segment) {
            bound |= self.visit_binding_terminals(candidate.as_any(), 0, sink)?;
        }

        if !bound {
            let mut seen = HashSet::new();
            for &import_id in self.names.globs_in(module_id) {
                self.visit_glob_candidates(import_id, segment, &mut seen, sink)?;
            }
        }

        Ok(())
    }

    /// Returns whether the glob import binds the name. A name of the module it reads hides the same name from
    /// the glob imports of that module.
    fn visit_glob_candidates(
        &self,
        import_id: ImportNodeId,
        segment: &str,
        seen: &mut HashSet<ImportNodeId>,
        sink: &mut impl FnMut(AnyNodeId) -> Result<bool, SynParserError>,
    ) -> Result<bool, SynParserError> {
        if !seen.insert(import_id) {
            return Ok(false);
        }
        let (inner, items) = self.glob_sources(import_id);
        let mut bound = false;
        for source in items {
            if self.names.name_of(source) == Some(segment) {
                bound |= self.visit_binding_terminals(source.as_any(), 0, sink)?;
            }
        }
        if !bound {
            for glob in inner {
                bound |= self.visit_glob_candidates(glob, segment, seen, sink)?;
            }
        }
        Ok(bound)
    }

    /// Follows imports from `start` to definitions. Returns whether the name is bound here as a type,
    /// trait or module: a definition was accepted, or the import names something in std.
    ///
    /// A name imported from any other crate may be a macro, such as a derive that shares its trait's
    /// name, so it does not count as bound.
    fn visit_binding_terminals(
        &self,
        start: AnyNodeId,
        depth: usize,
        sink: &mut impl FnMut(AnyNodeId) -> Result<bool, SynParserError>,
    ) -> Result<bool, SynParserError> {
        if depth > MAX_IMPORT_CHAIN_DEPTH {
            return Err(SynParserError::InternalState(format!(
                "type resolution exceeded import chain depth limit of {MAX_IMPORT_CHAIN_DEPTH} at {start}"
            )));
        }

        let Ok(import_id) = ImportNodeId::try_from(start) else {
            return sink(start);
        };

        let import_node = self.import(import_id)?;
        let mut bound = import_node
            .source_path()
            .first()
            .is_some_and(|root| matches!(root.as_str(), "std" | "core" | "alloc"));
        for source in self.names.sources_of(import_id) {
            bound |= self.visit_binding_terminals(source.as_any(), depth + 1, sink)?;
        }

        Ok(bound)
    }

    fn resolve_module_segment(
        &self,
        module_id: ModuleNodeId,
        segment: &str,
    ) -> Result<Option<ModuleNodeId>, SynParserError> {
        let mut resolved_module = None;
        self.visit_scope_candidates(module_id, segment, &mut |candidate| {
            let Ok(candidate_module) = ModuleNodeId::try_from(candidate) else {
                return Ok(false);
            };
            // `mod name;` has no items. They are in the module of the file.
            let candidate_module = self.names.definition_of(candidate_module);
            if let Some(existing) = resolved_module
                && existing != candidate_module
            {
                return Err(SynParserError::InternalState(format!(
                    "type resolution found multiple module candidates for segment `{segment}`: {existing} and {candidate_module}"
                )));
            }
            resolved_module = Some(candidate_module);
            Ok(true)
        })?;
        Ok(resolved_module)
    }

    fn resolve_terminal_target<T>(
        &self,
        module_id: ModuleNodeId,
        segment: &str,
        prove_target: &mut impl FnMut(AnyNodeId) -> Option<T>,
    ) -> Result<Option<T>, SynParserError> {
        let mut resolved_target = None;
        self.visit_scope_candidates(module_id, segment, &mut |candidate| {
            if let Some(target) = prove_target(candidate) {
                if let Some((existing_id, _)) = &resolved_target
                    && *existing_id != candidate
                {
                    return Err(SynParserError::InternalState(format!(
                        "type resolution found multiple type candidates for `{segment}`: {existing_id} and {candidate}"
                    )));
                }
                resolved_target = Some((candidate, target));
                return Ok(true);
            }
            Ok(false)
        })?;

        match resolved_target {
            Some((_, target)) => Ok(Some(target)),
            None => Ok(None),
        }
    }

    fn containing_module(&self, owner: AnyNodeId) -> Option<ModuleNodeId> {
        if let Ok(module_id) = ModuleNodeId::try_from(owner) {
            return Some(module_id);
        }

        self.tree
            .get_iter_relations_to(&owner)
            .find_map(|relation| match relation.rel() {
                SyntacticRelation::Contains { source, target } if target.as_any() == owner => {
                    Some(*source)
                }
                SyntacticRelation::ImplAssociatedItem { source, target }
                    if target.as_any() == owner =>
                {
                    self.containing_module(source.as_any())
                }
                SyntacticRelation::TraitAssociatedItem { source, target }
                    if target.as_any() == owner =>
                {
                    self.containing_module(source.as_any())
                }
                _ => None,
            })
    }

    fn resolve_type_generic_param(
        &self,
        context: ResolutionContext,
        path: &[String],
    ) -> Option<TypeGenericParamNodeId> {
        if path.len() != 1 {
            return None;
        }
        let name = path[0].as_str();

        context
            .resolution_context_owner
            .generic_owner()
            .and_then(|owner| self.resolve_type_generic_param_in_owner(owner, name))
            .or_else(|| {
                self.associated_owner_for_scope_owner(context.resolution_context_owner)
                    .map(|associated_owner| {
                        self.generic_owner_for_associated_owner(associated_owner)
                    })
                    .and_then(|owner| self.resolve_type_generic_param_in_owner(owner, name))
            })
    }

    fn resolve_type_generic_param_in_owner(
        &self,
        owner: GenericParamOwnerId,
        name: &str,
    ) -> Option<TypeGenericParamNodeId> {
        self.generic_params_for_owner(owner)?
            .iter()
            .find_map(|param| match &param.kind {
                GenericParamKind::Type {
                    name: param_name, ..
                } if param_name == name => {
                    TypeGenericParamNodeId::try_refine(param.id, &param.kind).ok()
                }
                _ => None,
            })
    }

    fn associated_owner_for_scope_owner(
        &self,
        owner: TypeResolutionScopeOwnerId,
    ) -> Option<AssociatedItemOwnerId> {
        let target = match owner {
            TypeResolutionScopeOwnerId::Generic(GenericParamOwnerId::Method(id)) => {
                AssociatedItemNodeId::from(id)
            }
            TypeResolutionScopeOwnerId::Generic(GenericParamOwnerId::AssocType(id)) => {
                AssociatedItemNodeId::from(id)
            }
            TypeResolutionScopeOwnerId::AssocConst(id) => AssociatedItemNodeId::from(id),
            TypeResolutionScopeOwnerId::Generic(_)
            | TypeResolutionScopeOwnerId::Const(_)
            | TypeResolutionScopeOwnerId::Static(_) => {
                return None;
            }
        };

        self.associated_owner_for_item(target)
    }

    fn associated_owner_for_item(
        &self,
        target: AssociatedItemNodeId,
    ) -> Option<AssociatedItemOwnerId> {
        self.tree
            .get_iter_relations_to(&target.as_any())
            .find_map(|relation| match relation.rel() {
                SyntacticRelation::ImplAssociatedItem { source, target: t } if *t == target => {
                    Some(AssociatedItemOwnerId::from(*source))
                }
                SyntacticRelation::TraitAssociatedItem { source, target: t } if *t == target => {
                    Some(AssociatedItemOwnerId::from(*source))
                }
                _ => None,
            })
    }

    fn impl_for_self_context(
        &self,
        owner: TypeResolutionScopeOwnerId,
    ) -> Option<&'a crate::parser::nodes::ImplNode> {
        let id = match owner {
            TypeResolutionScopeOwnerId::Generic(GenericParamOwnerId::Impl(id)) => id,
            _ => match self.associated_owner_for_scope_owner(owner)? {
                AssociatedItemOwnerId::Impl(id) => id,
                AssociatedItemOwnerId::Trait(_) => return None,
            },
        };
        self.graph.impls().iter().find(|node| node.id == id)
    }

    fn generic_owner_for_associated_owner(
        &self,
        owner: AssociatedItemOwnerId,
    ) -> GenericParamOwnerId {
        match owner {
            AssociatedItemOwnerId::Trait(id) => GenericParamOwnerId::from(id),
            AssociatedItemOwnerId::Impl(id) => GenericParamOwnerId::from(id),
        }
    }

    fn generic_params_for_owner(
        &self,
        owner: GenericParamOwnerId,
    ) -> Option<&'a [GenericParamNode]> {
        match owner {
            GenericParamOwnerId::Function(id) => self
                .graph
                .functions()
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.generic_params.as_slice()),
            GenericParamOwnerId::Method(id) => self
                .find_method(id)
                .map(|node| node.generic_params.as_slice()),
            GenericParamOwnerId::AssocType(id) => self
                .assoc_types()
                .find(|node| node.id == id)
                .map(|node| node.generic_params.as_slice()),
            GenericParamOwnerId::Struct(id) => {
                self.graph
                    .defined_types()
                    .iter()
                    .find_map(|node| match node {
                        crate::parser::nodes::TypeDefNode::Struct(node) if node.id == id => {
                            Some(node.generic_params.as_slice())
                        }
                        _ => None,
                    })
            }
            GenericParamOwnerId::Enum(id) => {
                self.graph
                    .defined_types()
                    .iter()
                    .find_map(|node| match node {
                        crate::parser::nodes::TypeDefNode::Enum(node) if node.id == id => {
                            Some(node.generic_params.as_slice())
                        }
                        _ => None,
                    })
            }
            GenericParamOwnerId::Union(id) => {
                self.graph
                    .defined_types()
                    .iter()
                    .find_map(|node| match node {
                        crate::parser::nodes::TypeDefNode::Union(node) if node.id == id => {
                            Some(node.generic_params.as_slice())
                        }
                        _ => None,
                    })
            }
            GenericParamOwnerId::TypeAlias(id) => {
                self.graph
                    .defined_types()
                    .iter()
                    .find_map(|node| match node {
                        crate::parser::nodes::TypeDefNode::TypeAlias(node) if node.id == id => {
                            Some(node.generic_params.as_slice())
                        }
                        _ => None,
                    })
            }
            GenericParamOwnerId::Trait(id) => self
                .graph
                .traits()
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.generic_params.as_slice()),
            GenericParamOwnerId::Impl(id) => self
                .graph
                .impls()
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.generic_params()),
        }
    }

    fn generic_param_node(
        &self,
        id: crate::parser::nodes::GenericParamNodeId,
    ) -> Option<&'a GenericParamNode> {
        self.graph
            .functions()
            .iter()
            .flat_map(|node| node.generic_params.iter())
            .chain(
                self.graph
                    .defined_types()
                    .iter()
                    .flat_map(|node| match node {
                        crate::parser::nodes::TypeDefNode::Struct(node) => {
                            node.generic_params.iter()
                        }
                        crate::parser::nodes::TypeDefNode::Enum(node) => node.generic_params.iter(),
                        crate::parser::nodes::TypeDefNode::Union(node) => {
                            node.generic_params.iter()
                        }
                        crate::parser::nodes::TypeDefNode::TypeAlias(node) => {
                            node.generic_params.iter()
                        }
                    }),
            )
            .chain(
                self.graph
                    .traits()
                    .iter()
                    .flat_map(|node| node.generic_params.iter()),
            )
            .chain(
                self.graph
                    .impls()
                    .iter()
                    .flat_map(|node| node.generic_params.iter()),
            )
            .chain(
                self.graph
                    .impls()
                    .iter()
                    .flat_map(|node| node.methods.iter())
                    .flat_map(|node| node.generic_params.iter()),
            )
            .chain(
                self.graph
                    .traits()
                    .iter()
                    .flat_map(|node| node.methods.iter())
                    .flat_map(|node| node.generic_params.iter()),
            )
            .chain(
                self.assoc_types()
                    .flat_map(|node| node.generic_params.iter()),
            )
            .find(|param| param.id == id)
    }

    fn find_method(&self, id: MethodNodeId) -> Option<&'a crate::parser::nodes::MethodNode> {
        self.graph
            .impls()
            .iter()
            .flat_map(|node| node.methods.iter())
            .chain(
                self.graph
                    .traits()
                    .iter()
                    .flat_map(|node| node.methods.iter()),
            )
            .find(|method| method.id == id)
    }

    fn assoc_types(&self) -> impl Iterator<Item = &'a AssocTypeNode> {
        let in_impls = self.graph.impls().iter().flat_map(|n| &n.assoc_types);
        let in_traits = self.graph.traits().iter().flat_map(|n| &n.assoc_types);
        in_impls.chain(in_traits)
    }

    fn is_builtin_path(&self, path: &[String]) -> bool {
        path.len() == 1 && BUILTIN_TYPES.contains(&path[0].as_str())
    }

    /// The items of this tree. The graph also holds the items of the package's other targets.
    fn type_resolution_roots(
        &'a self,
    ) -> impl ParallelIterator<Item = TypeResolutionRoot<'a>> + 'a {
        self.graph
            .functions()
            .par_iter()
            .map(TypeResolutionRoot::Function)
            .chain(
                self.graph
                    .defined_types()
                    .par_iter()
                    .map(TypeResolutionRoot::DefinedType),
            )
            .chain(
                self.graph
                    .traits()
                    .par_iter()
                    .map(TypeResolutionRoot::Trait),
            )
            .chain(self.graph.impls().par_iter().map(TypeResolutionRoot::Impl))
            .chain(
                self.graph
                    .consts()
                    .par_iter()
                    .map(TypeResolutionRoot::Const),
            )
            .chain(
                self.graph
                    .statics()
                    .par_iter()
                    .map(TypeResolutionRoot::Static),
            )
            .filter(|root| self.containing_module(root.any_id()).is_some())
    }
}

#[derive(Debug, Clone, Copy)]
enum TypeResolutionRoot<'a> {
    Function(&'a crate::parser::nodes::FunctionNode),
    DefinedType(&'a crate::parser::nodes::TypeDefNode),
    Trait(&'a crate::parser::nodes::TraitNode),
    Impl(&'a crate::parser::nodes::ImplNode),
    Const(&'a crate::parser::nodes::ConstNode),
    Static(&'a crate::parser::nodes::StaticNode),
}

impl TypeResolutionRoot<'_> {
    fn any_id(&self) -> AnyNodeId {
        match self {
            Self::Function(node) => node.id.as_any(),
            Self::DefinedType(node) => node.any_id(),
            Self::Trait(node) => node.id.as_any(),
            Self::Impl(node) => node.id.as_any(),
            Self::Const(node) => node.id.as_any(),
            Self::Static(node) => node.id.as_any(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct MethodIterState {
    generic_state: GenericBoundIterState,
    where_state: WherePredicateIterState,
    param_idx: usize,
    yielded_return: bool,
}

impl MethodIterState {
    fn new() -> Self {
        Self {
            generic_state: GenericBoundIterState::new(),
            where_state: WherePredicateIterState::new(),
            param_idx: 0,
            yielded_return: false,
        }
    }
}

/// Where the walk through the items of an impl or a trait is. The index counts within each kind.
#[derive(Debug, Clone, Copy)]
struct AssociatedIterState {
    methods: usize,
    consts: usize,
    types: usize,
    item: MethodIterState,
}

impl AssociatedIterState {
    fn new() -> Self {
        Self {
            methods: 0,
            consts: 0,
            types: 0,
            item: MethodIterState::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct GenericBoundIterState {
    param_idx: usize,
    bound_idx: usize,
    yielded_value_type: bool,
}

impl GenericBoundIterState {
    fn new() -> Self {
        Self {
            param_idx: 0,
            bound_idx: 0,
            yielded_value_type: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct WherePredicateIterState {
    predicate_idx: usize,
    yielded_subject: bool,
    bound_idx: usize,
}

impl WherePredicateIterState {
    fn new() -> Self {
        Self {
            predicate_idx: 0,
            yielded_subject: false,
            bound_idx: 0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum DirectTypeUseIter<'a> {
    Function {
        node: &'a crate::parser::nodes::FunctionNode,
        module: Option<ModuleNodeId>,
        method_state: MethodIterState,
    },
    Struct {
        node: &'a crate::parser::nodes::StructNode,
        module: Option<ModuleNodeId>,
        generic_state: GenericBoundIterState,
        where_state: WherePredicateIterState,
        field_idx: usize,
    },
    Enum {
        node: &'a crate::parser::nodes::EnumNode,
        module: Option<ModuleNodeId>,
        generic_state: GenericBoundIterState,
        where_state: WherePredicateIterState,
        variant_idx: usize,
        field_idx: usize,
    },
    TypeAlias {
        node: &'a crate::parser::nodes::TypeAliasNode,
        module: Option<ModuleNodeId>,
        generic_state: GenericBoundIterState,
        where_state: WherePredicateIterState,
        yielded: bool,
    },
    Union {
        node: &'a crate::parser::nodes::UnionNode,
        module: Option<ModuleNodeId>,
        generic_state: GenericBoundIterState,
        where_state: WherePredicateIterState,
        field_idx: usize,
    },
    Trait {
        node: &'a crate::parser::nodes::TraitNode,
        module: Option<ModuleNodeId>,
        generic_state: GenericBoundIterState,
        where_state: WherePredicateIterState,
        super_idx: usize,
        associated_type_bound_idx: usize,
        associated: AssociatedIterState,
    },
    Impl {
        node: &'a crate::parser::nodes::ImplNode,
        module: Option<ModuleNodeId>,
        generic_state: GenericBoundIterState,
        where_state: WherePredicateIterState,
        yielded_self: bool,
        yielded_trait: bool,
        associated: AssociatedIterState,
    },
    Const {
        node: &'a crate::parser::nodes::ConstNode,
        module: Option<ModuleNodeId>,
        yielded: bool,
    },
    Static {
        node: &'a crate::parser::nodes::StaticNode,
        module: Option<ModuleNodeId>,
        yielded: bool,
    },
}

impl<'a> DirectTypeUseIter<'a> {
    fn new(resolver: &TypeRelationResolver<'a>, root: TypeResolutionRoot<'a>) -> Self {
        match root {
            TypeResolutionRoot::Function(node) => {
                let owner = node.id.as_any();
                Self::Function {
                    node,
                    module: resolver.containing_module(owner),
                    method_state: MethodIterState::new(),
                }
            }
            TypeResolutionRoot::DefinedType(node) => match node {
                crate::parser::nodes::TypeDefNode::Struct(node) => {
                    let owner = node.id.as_any();
                    Self::Struct {
                        node,
                        module: resolver.containing_module(owner),
                        generic_state: GenericBoundIterState::new(),
                        where_state: WherePredicateIterState::new(),
                        field_idx: 0,
                    }
                }
                crate::parser::nodes::TypeDefNode::Enum(node) => {
                    let owner = node.id.as_any();
                    Self::Enum {
                        node,
                        module: resolver.containing_module(owner),
                        generic_state: GenericBoundIterState::new(),
                        where_state: WherePredicateIterState::new(),
                        variant_idx: 0,
                        field_idx: 0,
                    }
                }
                crate::parser::nodes::TypeDefNode::TypeAlias(node) => {
                    let owner = node.id.as_any();
                    Self::TypeAlias {
                        node,
                        module: resolver.containing_module(owner),
                        generic_state: GenericBoundIterState::new(),
                        where_state: WherePredicateIterState::new(),
                        yielded: false,
                    }
                }
                crate::parser::nodes::TypeDefNode::Union(node) => {
                    let owner = node.id.as_any();
                    Self::Union {
                        node,
                        module: resolver.containing_module(owner),
                        generic_state: GenericBoundIterState::new(),
                        where_state: WherePredicateIterState::new(),
                        field_idx: 0,
                    }
                }
            },
            TypeResolutionRoot::Trait(node) => {
                let owner = node.id.as_any();
                Self::Trait {
                    node,
                    module: resolver.containing_module(owner),
                    generic_state: GenericBoundIterState::new(),
                    where_state: WherePredicateIterState::new(),
                    super_idx: 0,
                    associated_type_bound_idx: 0,
                    associated: AssociatedIterState::new(),
                }
            }
            TypeResolutionRoot::Impl(node) => {
                let owner = node.id.as_any();
                Self::Impl {
                    node,
                    module: resolver.containing_module(owner),
                    generic_state: GenericBoundIterState::new(),
                    where_state: WherePredicateIterState::new(),
                    yielded_self: false,
                    yielded_trait: false,
                    associated: AssociatedIterState::new(),
                }
            }
            TypeResolutionRoot::Const(node) => {
                let owner = node.id.as_any();
                Self::Const {
                    node,
                    module: resolver.containing_module(owner),
                    yielded: false,
                }
            }
            TypeResolutionRoot::Static(node) => {
                let owner = node.id.as_any();
                Self::Static {
                    node,
                    module: resolver.containing_module(owner),
                    yielded: false,
                }
            }
        }
    }
}

impl Iterator for DirectTypeUseIter<'_> {
    type Item = TypeUseSite;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Function {
                node,
                module,
                method_state,
            } => next_callable_type_use(
                GenericParamOwnerId::from(node.id),
                *module,
                &node.generic_params,
                &node.where_predicates,
                &node.parameters,
                node.return_type,
                method_state,
            ),
            Self::Struct {
                node,
                module,
                generic_state,
                where_state,
                field_idx,
            } => {
                let owner = GenericParamOwnerId::from(node.id);
                if let Some(site) =
                    next_generic_bound_type_use(owner, *module, &node.generic_params, generic_state)
                {
                    return Some(site);
                }
                if let Some(site) = next_where_predicate_type_use(
                    owner,
                    *module,
                    &node.where_predicates,
                    where_state,
                ) {
                    return Some(site);
                }
                let field = node.fields.get(*field_idx)?;
                *field_idx += 1;
                Some(ordinary_type_use_site(owner.into(), *module, field.type_id))
            }
            Self::Enum {
                node,
                module,
                generic_state,
                where_state,
                variant_idx,
                field_idx,
            } => loop {
                let owner = GenericParamOwnerId::from(node.id);
                if let Some(site) =
                    next_generic_bound_type_use(owner, *module, &node.generic_params, generic_state)
                {
                    return Some(site);
                }
                if let Some(site) = next_where_predicate_type_use(
                    owner,
                    *module,
                    &node.where_predicates,
                    where_state,
                ) {
                    return Some(site);
                }
                let variant = node.variants.get(*variant_idx)?;
                if let Some(field) = variant.fields.get(*field_idx) {
                    *field_idx += 1;
                    return Some(ordinary_type_use_site(owner.into(), *module, field.type_id));
                }
                *variant_idx += 1;
                *field_idx = 0;
            },
            Self::TypeAlias {
                node,
                module,
                generic_state,
                where_state,
                yielded,
            } => {
                let owner = GenericParamOwnerId::from(node.id);
                if let Some(site) =
                    next_generic_bound_type_use(owner, *module, &node.generic_params, generic_state)
                {
                    return Some(site);
                }
                if let Some(site) = next_where_predicate_type_use(
                    owner,
                    *module,
                    &node.where_predicates,
                    where_state,
                ) {
                    return Some(site);
                }
                if *yielded {
                    return None;
                }
                *yielded = true;
                Some(ordinary_type_use_site(owner.into(), *module, node.type_id))
            }
            Self::Union {
                node,
                module,
                generic_state,
                where_state,
                field_idx,
            } => {
                let owner = GenericParamOwnerId::from(node.id);
                if let Some(site) =
                    next_generic_bound_type_use(owner, *module, &node.generic_params, generic_state)
                {
                    return Some(site);
                }
                if let Some(site) = next_where_predicate_type_use(
                    owner,
                    *module,
                    &node.where_predicates,
                    where_state,
                ) {
                    return Some(site);
                }
                let field = node.fields.get(*field_idx)?;
                *field_idx += 1;
                Some(ordinary_type_use_site(owner.into(), *module, field.type_id))
            }
            Self::Trait {
                node,
                module,
                generic_state,
                where_state,
                super_idx,
                associated_type_bound_idx,
                associated,
            } => {
                let owner = GenericParamOwnerId::from(node.id);
                if let Some(site) =
                    next_generic_bound_type_use(owner, *module, &node.generic_params, generic_state)
                {
                    return Some(site);
                }
                if let Some(site) = next_where_predicate_type_use(
                    owner,
                    *module,
                    &node.where_predicates,
                    where_state,
                ) {
                    return Some(site);
                }
                if let Some(type_id) = node.super_traits.get(*super_idx).copied() {
                    *super_idx += 1;
                    return Some(trait_type_use_site(owner.into(), *module, type_id));
                }
                if let Some(bound) = node.associated_type_bounds.get(*associated_type_bound_idx) {
                    *associated_type_bound_idx += 1;
                    return Some(trait_type_use_site(
                        owner.into(),
                        *module,
                        bound.bound_type_id,
                    ));
                }
                next_associated_type_use(
                    *module,
                    &node.methods,
                    &node.assoc_consts,
                    &node.assoc_types,
                    associated,
                )
            }
            Self::Impl {
                node,
                module,
                generic_state,
                where_state,
                yielded_self,
                yielded_trait,
                associated,
            } => {
                let owner = GenericParamOwnerId::from(node.id);
                if let Some(site) =
                    next_generic_bound_type_use(owner, *module, &node.generic_params, generic_state)
                {
                    return Some(site);
                }
                if let Some(site) = next_where_predicate_type_use(
                    owner,
                    *module,
                    &node.where_predicates,
                    where_state,
                ) {
                    return Some(site);
                }
                if !*yielded_self {
                    *yielded_self = true;
                    return Some(ordinary_type_use_site(
                        owner.into(),
                        *module,
                        node.self_type,
                    ));
                }
                if !*yielded_trait {
                    *yielded_trait = true;
                    if let Some(type_id) = node.trait_type {
                        return Some(trait_type_use_site(owner.into(), *module, type_id));
                    }
                }
                next_associated_type_use(
                    *module,
                    &node.methods,
                    &node.assoc_consts,
                    &node.assoc_types,
                    associated,
                )
            }
            Self::Const {
                node,
                module,
                yielded,
            } => {
                if *yielded {
                    return None;
                }
                *yielded = true;
                Some(ordinary_type_use_site(
                    TypeResolutionScopeOwnerId::from(node.id),
                    *module,
                    node.type_id,
                ))
            }
            Self::Static {
                node,
                module,
                yielded,
            } => {
                if *yielded {
                    return None;
                }
                *yielded = true;
                Some(ordinary_type_use_site(
                    TypeResolutionScopeOwnerId::from(node.id),
                    *module,
                    node.type_id,
                ))
            }
        }
    }
}

fn next_callable_type_use(
    resolution_context_owner: GenericParamOwnerId,
    module: Option<ModuleNodeId>,
    generic_params: &[GenericParamNode],
    where_predicates: &[TypeWherePredicate],
    parameters: &[crate::parser::nodes::ParamData],
    return_type: Option<OrdinaryTypeUseId>,
    state: &mut MethodIterState,
) -> Option<TypeUseSite> {
    if let Some(site) = next_generic_bound_type_use(
        resolution_context_owner,
        module,
        generic_params,
        &mut state.generic_state,
    ) {
        return Some(site);
    }

    if let Some(site) = next_where_predicate_type_use(
        resolution_context_owner,
        module,
        where_predicates,
        &mut state.where_state,
    ) {
        return Some(site);
    }

    if let Some(param) = parameters.get(state.param_idx) {
        state.param_idx += 1;
        return Some(ordinary_type_use_site(
            resolution_context_owner.into(),
            module,
            param.type_id,
        ));
    }
    if !state.yielded_return {
        state.yielded_return = true;
        if let Some(type_id) = return_type {
            return Some(ordinary_type_use_site(
                resolution_context_owner.into(),
                module,
                type_id,
            ));
        }
    }
    None
}

fn next_associated_type_use(
    module: Option<ModuleNodeId>,
    methods: &[MethodNode],
    consts: &[AssocConstNode],
    types: &[AssocTypeNode],
    state: &mut AssociatedIterState,
) -> Option<TypeUseSite> {
    while let Some(method) = methods.get(state.methods) {
        if let Some(site) = next_callable_type_use(
            GenericParamOwnerId::from(method.id),
            module,
            &method.generic_params,
            &method.where_predicates,
            &method.parameters,
            method.return_type,
            &mut state.item,
        ) {
            return Some(site);
        }
        state.methods += 1;
        state.item = MethodIterState::new();
    }
    if let Some(node) = consts.get(state.consts) {
        state.consts += 1;
        return Some(ordinary_type_use_site(node.id.into(), module, node.type_id));
    }
    while let Some(node) = types.get(state.types) {
        // The same parts as a function without parameters: generics, `where`, and one type.
        if let Some(site) = next_callable_type_use(
            GenericParamOwnerId::from(node.id),
            module,
            &node.generic_params,
            &node.where_predicates,
            &[],
            node.type_id,
            &mut state.item,
        ) {
            return Some(site);
        }
        state.types += 1;
        state.item = MethodIterState::new();
    }
    None
}

fn next_where_predicate_type_use(
    resolution_context_owner: GenericParamOwnerId,
    module: Option<ModuleNodeId>,
    where_predicates: &[TypeWherePredicate],
    state: &mut WherePredicateIterState,
) -> Option<TypeUseSite> {
    loop {
        let predicate = where_predicates.get(state.predicate_idx)?;
        if !state.yielded_subject {
            state.yielded_subject = true;
            return Some(ordinary_type_use_site(
                resolution_context_owner.into(),
                module,
                predicate.subject,
            ));
        }
        if let Some(bound) = predicate.bounds.get(state.bound_idx).copied() {
            state.bound_idx += 1;
            return Some(trait_type_use_site(
                resolution_context_owner.into(),
                module,
                bound,
            ));
        }
        state.predicate_idx += 1;
        state.yielded_subject = false;
        state.bound_idx = 0;
    }
}

fn next_generic_bound_type_use(
    resolution_context_owner: GenericParamOwnerId,
    module: Option<ModuleNodeId>,
    generic_params: &[GenericParamNode],
    state: &mut GenericBoundIterState,
) -> Option<TypeUseSite> {
    loop {
        let param = generic_params.get(state.param_idx)?;
        match &param.kind {
            GenericParamKind::Type {
                bounds, default, ..
            } => {
                if let Some(type_id) = bounds.get(state.bound_idx).copied() {
                    state.bound_idx += 1;
                    return Some(trait_type_use_site(
                        resolution_context_owner.into(),
                        module,
                        type_id,
                    ));
                }
                if !state.yielded_value_type {
                    state.yielded_value_type = true;
                    if let Some(type_id) = *default {
                        return Some(ordinary_type_use_site(
                            resolution_context_owner.into(),
                            module,
                            type_id,
                        ));
                    }
                }
            }
            GenericParamKind::Const { type_id, .. } => {
                if !state.yielded_value_type {
                    state.yielded_value_type = true;
                    return Some(ordinary_type_use_site(
                        resolution_context_owner.into(),
                        module,
                        *type_id,
                    ));
                }
            }
            GenericParamKind::Lifetime { .. } => {}
        }
        state.param_idx += 1;
        state.bound_idx = 0;
        state.yielded_value_type = false;
    }
}

fn ordinary_type_use_site(
    resolution_context_owner: TypeResolutionScopeOwnerId,
    containing_module: Option<ModuleNodeId>,
    source: OrdinaryTypeUseId,
) -> TypeUseSite {
    TypeUseSite {
        context: ResolutionContext {
            resolution_context_owner,
            containing_module,
        },
        source: TypeWorkItem::Ordinary(source),
    }
}

fn trait_type_use_site(
    resolution_context_owner: TypeResolutionScopeOwnerId,
    containing_module: Option<ModuleNodeId>,
    source: TraitTypeSourceId,
) -> TypeUseSite {
    TypeUseSite {
        context: ResolutionContext {
            resolution_context_owner,
            containing_module,
        },
        source: TypeWorkItem::Trait(source),
    }
}

struct TypeTreeRelationIter<'a, 'resolver> {
    resolver: &'resolver TypeRelationResolver<'a>,
    context: ResolutionContext,
    stack: [Option<TypeWorkItem>; MAX_TYPE_TREE_STACK],
    len: usize,
    steps: usize,
    terminal_error: Option<SynParserError>,
}

impl<'a, 'resolver> TypeTreeRelationIter<'a, 'resolver> {
    fn new(resolver: &'resolver TypeRelationResolver<'a>, site: TypeUseSite) -> Self {
        let mut iter = Self {
            resolver,
            context: site.context,
            stack: [None; MAX_TYPE_TREE_STACK],
            len: 0,
            steps: 0,
            terminal_error: None,
        };
        iter.push(site.source);
        iter
    }

    fn push(&mut self, work_item: TypeWorkItem) {
        if self.len >= MAX_TYPE_TREE_STACK {
            self.terminal_error = Some(SynParserError::InternalState(format!(
                "type resolution exceeded type-tree stack limit of {MAX_TYPE_TREE_STACK}"
            )));
            return;
        }
        self.stack[self.len] = Some(work_item);
        self.len += 1;
    }

    fn pop(&mut self) -> Option<TypeWorkItem> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        self.stack[self.len].take()
    }

    fn push_ordinary_children_rev(&mut self, ids: &[OrdinaryTypeUseId]) {
        for id in ids.iter().rev().copied() {
            self.push(TypeWorkItem::Ordinary(id));
        }
    }

    fn push_trait_children_rev(&mut self, ids: &[TraitTypeSourceId]) {
        for id in ids.iter().rev().copied() {
            self.push(TypeWorkItem::Trait(id));
        }
    }

    fn visit_ordinary(
        &mut self,
        resolver: &TypeRelationResolver<'a>,
        source: OrdinaryTypeUseId,
    ) -> Result<Option<TypeUse>, SynParserError> {
        match resolver.type_node(source)? {
            TypeNode::Named(node) => {
                self.push_ordinary_children_rev(&node.arguments);
                if let Some(qualified_trait) = node.qualified_trait {
                    self.push(TypeWorkItem::Trait(qualified_trait));
                }
                if let Some(qualified_self) = node.qualified_self {
                    self.push(TypeWorkItem::Ordinary(qualified_self));
                }
                resolver.ordinary_type_use(
                    self.context,
                    OrdinaryTypeSourceId::from(node.id),
                    &node.path,
                    node.is_fully_qualified,
                )
            }
            TypeNode::Reference(node) => {
                self.push(TypeWorkItem::Ordinary(node.referenced));
                Ok(None)
            }
            TypeNode::Slice(node) => {
                self.push(TypeWorkItem::Ordinary(node.element));
                Ok(None)
            }
            TypeNode::Array(node) => {
                self.push(TypeWorkItem::Ordinary(node.element));
                Ok(None)
            }
            TypeNode::Tuple(node) => {
                self.push_ordinary_children_rev(&node.elements);
                Ok(None)
            }
            TypeNode::Function(node) => {
                if let Some(return_type) = node.return_type {
                    self.push(TypeWorkItem::Ordinary(return_type));
                }
                self.push_ordinary_children_rev(&node.parameters);
                Ok(None)
            }
            TypeNode::Never(_) | TypeNode::Inferred(_) => Ok(None),
            TypeNode::Macro(node) => Ok(Some(TypeUse::Unresolved(UnresolvedType {
                source: UnresolvedTypeSource::Macro(node.id),
                path: vec![format!("{}!", node.name)],
                cause: Cause::Macro,
            }))),
            TypeNode::RawPointer(node) => {
                self.push(TypeWorkItem::Ordinary(node.pointee));
                Ok(None)
            }
            TypeNode::TraitObject(node) => {
                self.push_trait_children_rev(&node.bounds);
                Ok(None)
            }
            TypeNode::ImplTrait(node) => {
                self.push_trait_children_rev(&node.bounds);
                Ok(None)
            }
            TypeNode::TraitBound(_) => Err(SynParserError::InternalState(format!(
                "ordinary type-use work item resolved to trait-bound node {source}"
            ))),
            TypeNode::Paren(node) => {
                self.push(TypeWorkItem::Ordinary(node.inner));
                Ok(None)
            }
        }
    }

    fn visit_trait(
        &mut self,
        resolver: &TypeRelationResolver<'a>,
        source: TraitTypeSourceId,
    ) -> Result<Option<TypeUse>, SynParserError> {
        match resolver.type_node(source)? {
            TypeNode::Named(node) => {
                self.push_ordinary_children_rev(&node.arguments);
                if let Some(qualified_trait) = node.qualified_trait {
                    self.push(TypeWorkItem::Trait(qualified_trait));
                }
                if let Some(qualified_self) = node.qualified_self {
                    self.push(TypeWorkItem::Ordinary(qualified_self));
                }
                resolver.trait_type_use(
                    self.context,
                    TraitTypeSourceId::from(node.id),
                    &node.path,
                    node.is_fully_qualified,
                )
            }
            TypeNode::TraitBound(node) => {
                self.push_ordinary_children_rev(&node.arguments);
                resolver.trait_type_use(
                    self.context,
                    TraitTypeSourceId::from(node.id),
                    &node.path,
                    node.is_fully_qualified,
                )
            }
            _ => Err(SynParserError::InternalState(format!(
                "trait type-use work item resolved to non-trait-source node {source}"
            ))),
        }
    }
}

impl Iterator for TypeTreeRelationIter<'_, '_> {
    type Item = Result<TypeUse, SynParserError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(err) = self.terminal_error.take() {
            return Some(Err(err));
        }

        let resolver = self.resolver;
        while let Some(work_item) = self.pop() {
            self.steps += 1;
            if self.steps > MAX_TYPE_TREE_STEPS {
                return Some(Err(SynParserError::InternalState(format!(
                    "type resolution exceeded type-tree step limit of {MAX_TYPE_TREE_STEPS}"
                ))));
            }

            let result = match work_item {
                TypeWorkItem::Ordinary(source) => self.visit_ordinary(resolver, source),
                TypeWorkItem::Trait(source) => self.visit_trait(resolver, source),
            };
            if let Some(err) = self.terminal_error.take() {
                return Some(Err(err));
            }
            match result {
                Ok(Some(relation)) => return Some(Ok(relation)),
                Ok(None) => {}
                Err(err) => return Some(Err(err)),
            }
        }

        None
    }
}

/// Resolves type uses into typed v2 relation facts after the `ModuleTree` has
/// been built. For a package with several targets, use [`resolve_types_of_trees`].
pub fn resolve_type_relations_after_tree(
    graph: &ParsedCodeGraph,
    tree: &ModuleTree,
) -> Result<TypeRelationReport, SynParserError> {
    TypeRelationResolver::new(&GraphIndex::new(graph), tree, None).resolve_type_relations()
}

/// Resolves the type uses of every target of a package, with one report for each tree, in the same order.
/// Programs, tests and the like can name the library.
pub fn resolve_types_of_trees(
    graph: &ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<Vec<TypeRelationReport>, SynParserError> {
    let index = GraphIndex::new(graph);
    let library = graph.library_tree(trees);
    let names = library.map(|library| ModuleNames::new(&index, library, None));
    trees
        .iter()
        .map(|tree| {
            let is_library = library.is_some_and(|library| library.root() == tree.root());
            let library = names.as_ref().filter(|_| !is_library);
            TypeRelationResolver::new(&index, tree, library).resolve_type_relations()
        })
        .collect()
}
