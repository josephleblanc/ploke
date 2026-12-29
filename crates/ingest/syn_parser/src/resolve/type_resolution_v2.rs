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

use std::borrow::Borrow;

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
            ImplNode, ImplNodeId, ImportKind, ImportNode, ImportNodeId, MethodNode, ModuleNodeId,
            OrdinaryTypeSourceId, OrdinaryTypeTargetId, OrdinaryTypeUseId, PrimaryNodeId,
            SelfScopeOwnerId, StaticNodeId, TraitTypeSourceId, TraitTypeTargetId,
            TypeGenericParamNodeId,
        },
        relations::{SyntacticRelation, TypeRelation},
        type_nodes::{Bound, ChildTypeId},
        type_slots::TraitTypeUseId,
        types::{GenericParamKind, GenericParamNode, TypeNode, WherePredicate},
    },
};

use super::{
    RelationIndexer,
    module_tree::ModuleTree,
    unresolved::{
        BUILTIN_TYPES, Binding, Cause, GraphIndex, ModuleNames, Namespace, Place, UnresolvedType,
        UnresolvedTypeSource, has_own_names, is_self_import,
    },
};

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
    source: ChildTypeId,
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

/// V2 resolver that treats `ModuleTree` as the indexed topology and constructs
/// typed relation facts once source and target endpoint proof succeeds.
pub(crate) struct TypeRelationResolver<'a> {
    graph: &'a ParsedCodeGraph,
    tree: &'a ModuleTree,
    index: &'a GraphIndex<'a>,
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
            index,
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
        self.index.type_by_id.get(&type_id).copied().ok_or_else(|| {
            SynParserError::InternalState(format!("type id {type_id} was not found in type graph"))
        })
    }

    fn resolve_ordinary_source(
        &self,
        context: ResolutionContext,
        source: OrdinaryTypeSourceId,
        path: &[&str],
        is_projection: bool,
    ) -> Result<Option<TypeRelation>, SynParserError> {
        if is_projection {
            // `<T>::Item` has the path `Item`, but does not name an item `Item`.
            Ok(None)
        } else if is_self(path) {
            self.resolve_self(context, source)
        } else {
            self.resolve_named(context, source, path)
        }
    }

    /// The link of a type written as `path`, other than `Self`.
    ///
    /// Before edition 2021 a trait may stand for its trait object without `dyn`: `Box<Tr>` is `Box<dyn Tr>`. From then
    /// on that is an error in rustc, "expected a type, found a trait", and there is no link: the cause names the trait.
    fn resolve_named(
        &self,
        context: ResolutionContext,
        source: OrdinaryTypeSourceId,
        path: &[&str],
    ) -> Result<Option<TypeRelation>, SynParserError> {
        if let Some(target) = self.resolve_ordinary_target(context, path)? {
            return Ok(Some(TypeRelation::Ordinary { source, target }));
        }
        if !self.tree.has_bare_traits() {
            return Ok(None);
        }
        let Some((place, name, user)) = self.end_of_path(context, path)? else {
            return Ok(None);
        };
        // `use other::Section; use super::*;`: the import has no items, so it may bring in the type. The trait
        // `Section` that the glob import offers says nothing then.
        let found = place.lookup(name, Namespace::Type, user, None)?;
        if found.iter().any(|binding| binding.items.is_empty()) {
            return Ok(None);
        }
        let OrdinaryTypeSourceId::Named(id) = source;
        self.resolve_trait_source(context, id.into(), path)
    }

    /// What a path other than `Self` stands for.
    fn resolve_ordinary_target(
        &self,
        context: ResolutionContext,
        path: &[&str],
    ) -> Result<Option<OrdinaryTypeTargetId>, SynParserError> {
        if let Some(param) = self.param_at_start(context, path) {
            // What `T::Out` stands for depends on the type of `T`.
            return Ok((path.len() == 1).then(|| param.into()));
        }
        self.resolve_path_target(context, path, |candidate| {
            self.prove_ordinary_target(candidate)
        })
    }

    fn ordinary_type_use(
        &self,
        context: ResolutionContext,
        source: OrdinaryTypeSourceId,
        path: &[&str],
        is_projection: bool,
    ) -> Result<Option<TypeUse>, SynParserError> {
        match self.resolve_ordinary_source(context, source, path, is_projection)? {
            Some(relation) => Ok(Some(TypeUse::Linked(relation))),
            None => {
                let source = UnresolvedTypeSource::Ordinary(source);
                self.unresolved_type(context, source, path, is_projection)
            }
        }
    }

    fn trait_type_use(
        &self,
        context: ResolutionContext,
        source: TraitTypeSourceId,
        path: &[&str],
    ) -> Result<Option<TypeUse>, SynParserError> {
        match self.resolve_trait_source(context, source, path)? {
            Some(relation) => Ok(Some(TypeUse::Linked(relation))),
            None => {
                let source = UnresolvedTypeSource::Trait(source);
                self.unresolved_type(context, source, path, false)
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
        path: &[&str],
        is_projection: bool,
    ) -> Result<Option<TypeUse>, SynParserError> {
        let owner = context.resolution_context_owner.as_any();
        let module = context
            .containing_module
            .or_else(|| self.containing_module(owner));
        let Some(module) = module else {
            return Ok(None);
        };
        let cause = self.explain(context, module, source, path, is_projection)?;
        Ok(Some(TypeUse::Unresolved(UnresolvedType {
            source,
            path: path.iter().map(|name| name.to_string()).collect(),
            cause,
        })))
    }

    fn explain(
        &self,
        context: ResolutionContext,
        module: ModuleNodeId,
        source: UnresolvedTypeSource,
        path: &[&str],
        is_projection: bool,
    ) -> Result<Cause, SynParserError> {
        if is_projection {
            return Ok(Cause::NeedsTypes);
        }
        if path.first() == Some(&"Self") {
            let scope = self.self_scope(context.resolution_context_owner);
            let named = match scope {
                Some(SelfScopeOwnerId::Trait(id)) if is_self(path) => {
                    return Ok(Cause::TraitSelf(id));
                }
                // Fails only for a type that is itself without a target, or has no name.
                Some(SelfScopeOwnerId::Impl(id)) if is_self(path) => {
                    self.type_node(self.impl_node(id)?.self_type)?
                }
                _ => return Ok(Cause::NeedsTypes),
            };
            return match named {
                TypeNode::Named(node) if node.path.names().first() != Some(&"Self") => {
                    let path = node.path.names();
                    self.explain(context, module, source, &path, node.qualified.is_some())
                }
                _ => Ok(Cause::NeedsTypes),
            };
        }
        if self.param_at_start(context, path).is_some() {
            return Ok(Cause::NeedsTypes);
        }
        if self.is_primitive(path, self.user(context, module))? {
            return Ok(Cause::Builtin);
        }
        Ok(self.names.explain(module, path, None, |id| match source {
            UnresolvedTypeSource::Ordinary(_) => {
                self.prove_ordinary_target(id.as_any()).is_some()
                    || (self.tree.has_bare_traits() && matches!(id, PrimaryNodeId::Trait(_)))
            }
            UnresolvedTypeSource::Trait(_) => self.prove_trait_target(id.as_any()).is_some(),
            UnresolvedTypeSource::Macro(_) => false,
        }))
    }

    /// What `Self` stands for, as in rustc: in an impl the type of its header, and in a struct, enum or
    /// union that item. In a trait it is a parameter of the trait, for which the graph has no node.
    fn resolve_self(
        &self,
        context: ResolutionContext,
        source: OrdinaryTypeSourceId,
    ) -> Result<Option<TypeRelation>, SynParserError> {
        let target = match self.self_scope(context.resolution_context_owner) {
            Some(SelfScopeOwnerId::Struct(id)) => id.into(),
            Some(SelfScopeOwnerId::Enum(id)) => id.into(),
            Some(SelfScopeOwnerId::Union(id)) => id.into(),
            Some(SelfScopeOwnerId::Trait(_)) | None => return Ok(None),
            Some(SelfScopeOwnerId::Impl(id)) => return self.resolve_header(context, id, source),
        };
        Ok(Some(TypeRelation::Ordinary { source, target }))
    }

    /// The link of `Self`, written as `source` in `context`, to what the type in the header of the impl `id` names.
    fn resolve_header(
        &self,
        context: ResolutionContext,
        id: ImplNodeId,
        source: OrdinaryTypeSourceId,
    ) -> Result<Option<TypeRelation>, SynParserError> {
        // The header is read in the scope of the impl: a method may have a parameter with the same name.
        let header = ResolutionContext {
            resolution_context_owner: GenericParamOwnerId::from(id).into(),
            ..context
        };
        match self.type_node(self.impl_node(id)?.self_type)? {
            TypeNode::Named(node) if node.qualified.is_none() => match &node.path.names()[..] {
                ["Self"] => Ok(None),
                path => self.resolve_named(header, source, path),
            },
            _ => Ok(None),
        }
    }

    fn resolve_trait_source(
        &self,
        context: ResolutionContext,
        source: TraitTypeSourceId,
        path: &[&str],
    ) -> Result<Option<TypeRelation>, SynParserError> {
        if self.param_at_start(context, path).is_some() {
            return Ok(None);
        }
        self.resolve_path_target(context, path, |candidate| {
            self.prove_trait_target(candidate)
        })
        .map(|target| target.map(|target| TypeRelation::Trait { source, target }))
    }

    fn resolve_path_target<T>(
        &self,
        context: ResolutionContext,
        path: &[&str],
        mut prove_target: impl FnMut(AnyNodeId) -> Option<T>,
    ) -> Result<Option<T>, SynParserError> {
        match self.end_of_path(context, path)? {
            Some((place, name, user)) => self.resolve_target(place, name, user, &mut prove_target),
            None => Ok(None),
        }
    }

    /// The place where the last name of `path` is to be looked up, that name, and the place that names it.
    fn end_of_path<'n>(
        &'n self,
        context: ResolutionContext,
        path: &'n [&'n str],
    ) -> Result<Option<(Place<'n>, &'n str, Place<'n>)>, SynParserError> {
        if path.is_empty() {
            return Ok(None);
        }

        if let [name] = path
            && self.index.is_plain_primitive(name)
        {
            return Ok(None);
        }

        let containing_module = context
            .containing_module
            .or_else(|| self.containing_module(context.resolution_context_owner.as_any()));
        let Some(module) = containing_module else {
            return Ok(None);
        };

        let user = self.user(context, module);
        let Some((start, mut place)) = self.start_of_path(path, user, None)? else {
            return Ok(None);
        };
        let Some((name, modules)) = path[start..].split_last() else {
            return Ok(None);
        };
        for name in modules {
            place = match self.resolve_module(place, name, user, None)? {
                Some(place) => place,
                None => return Ok(None),
            };
        }
        Ok(Some((place, name, user)))
    }

    /// The place in `module` from which the types of `context` name things.
    fn user(&self, context: ResolutionContext, module: ModuleNodeId) -> Place<'_> {
        match self.item_around(context.resolution_context_owner) {
            Some(item) => self.names.around(item, module),
            None => self.names.at(module),
        }
    }

    /// Whether `path`, for which `user` has no type, is a primitive type.
    ///
    /// As in rustc, whatever else has the name comes first, except a module: after `use std::u8;`, the type
    /// `u8` is still the primitive one.
    fn is_primitive(&self, path: &[&str], user: Place<'_>) -> Result<bool, SynParserError> {
        let [name] = path else {
            return Ok(false);
        };
        if self.index.is_plain_primitive(name) {
            return Ok(true);
        }
        if !BUILTIN_TYPES.contains(name) {
            return Ok(false);
        }
        let found = user.lookup(name, Namespace::Type, user, None)?;
        Ok(found.iter().all(|binding| match binding.items[..] {
            // The standard library has no types with these names, only modules.
            [] => self.names.is_from_std(binding.id),
            ref items => items
                .iter()
                .all(|(_, id)| matches!(id, PrimaryNodeId::Module(_))),
        }))
    }

    /// Where the names of `path` start to be looked up, and in which module. `None` if the path starts in
    /// another package.
    fn start_of_path<'n>(
        &'n self,
        path: &[impl Borrow<str>],
        user: Place<'n>,
        skip: Option<ImportNodeId>,
    ) -> Result<Option<(usize, Place<'n>)>, SynParserError> {
        let is_global = path.first().is_some_and(|name| name.borrow().is_empty());
        let first = usize::from(is_global);
        // The name of the package's library or a name for this crate. A name declared in the module comes
        // before that of a crate, except after `::`.
        if let Some(name) = path.get(first).map(Borrow::borrow)
            && let Some(root) = self.names.crate_root(name)
            && (is_global || self.resolve_module(user, name, user, skip)?.is_none())
        {
            return Ok(Some((first + 1, root)));
        }
        if is_global && !self.tree.paths_from_root() {
            return Ok(None);
        }
        let mut module = user.module;
        let start = self.skip_keywords(path, &mut module)?;
        let place = match start {
            0 => user,
            _ => self.names.at(module),
        };
        Ok(Some((start, place)))
    }

    pub(super) fn import(&self, id: ImportNodeId) -> Result<&'a ImportNode, SynParserError> {
        self.names.import(id).ok_or_else(|| {
            SynParserError::InternalState(format!("import {id} is not in the graph"))
        })
    }

    /// Why a glob import of `module` brings in nothing. `None` if there is nothing to bring in.
    pub(super) fn why_empty(&self, module: ModuleNodeId) -> Option<Cause> {
        self.names.why_empty(module)
    }

    /// Why `import`, whose path starts in `base`, leads nowhere.
    pub(super) fn explain_unlinked(&self, base: ModuleNodeId, import: &ImportNode) -> Cause {
        // `use lamp::{self as other}` has the path `lamp::self`.
        let path = match import.source_path() {
            [path @ .., last] if last == "self" && !path.is_empty() => path,
            path => path,
        };
        self.names.explain(base, path, Some(import.id), |id| {
            !is_self_import(import) || has_own_names(id)
        })
    }

    /// The module that the glob import `import`, written in `module`, reads.
    pub(super) fn module_of_glob(
        &self,
        module: ModuleNodeId,
        import: &ImportNode,
    ) -> Result<Option<ModuleNodeId>, SynParserError> {
        let user = self.names.around(import.id.into(), module);
        // An import does not hide what its own path goes through: `use error::error;`.
        let skip = Some(import.id);
        let Some((start, mut place)) = self.start_of_import(module, import)? else {
            return Ok(None);
        };
        for name in import.source_path()[start..]
            .iter()
            .filter(|name| *name != "self")
        {
            match self.resolve_module(place, name, user, skip)? {
                Some(inner) => place = inner,
                None => return Ok(None),
            }
        }
        Ok(Some(place.module))
    }

    /// The items of the module `read` that the glob import `import`, written in `module`, brings in.
    pub(super) fn glob_targets(
        &self,
        module: ModuleNodeId,
        import: &ImportNode,
        read: ModuleNodeId,
    ) -> Result<Vec<PrimaryNodeId>, SynParserError> {
        let mut all = self.names.at(read).visible_to(self.names.at(module))?;
        all.retain(|id| *id != import.id.into());
        Ok(all)
    }

    /// Where the path of `import`, written in `module`, starts to be looked up.
    fn start_of_import<'n>(
        &'n self,
        module: ModuleNodeId,
        import: &ImportNode,
    ) -> Result<Option<(usize, Place<'n>)>, SynParserError> {
        let base = match self.tree.paths_from_root() {
            true => self.names.at(self.tree.import_base(module, import)),
            false => self.names.around(import.id.into(), module),
        };
        self.start_of_path(import.source_path(), base, Some(import.id))
    }

    /// What `import`, written in `module`, brings in. A glob import can also name an enum or trait, and then
    /// this is that item. For one that reads a module, see [`Self::module_of_glob`].
    pub(super) fn import_targets(
        &self,
        module: ModuleNodeId,
        import: &ImportNode,
    ) -> Result<Vec<PrimaryNodeId>, SynParserError> {
        let path = import.source_path();
        if let ImportKind::ExternCrate = import.kind {
            let root = self.names.root_of_extern_crate(import);
            return Ok(root.map(|root| root.module.into()).into_iter().collect());
        }
        let user = self.names.around(import.id.into(), module);
        // An import does not hide what its own path goes through: `use error::error;`.
        let skip = Some(import.id);
        let Some((start, mut place)) = self.start_of_import(module, import)? else {
            return Ok(Vec::new());
        };
        let mut names = path[start..].iter().filter(|name| *name != "self");
        let last = names.next_back();
        for name in names {
            match self.resolve_module(place, name, user, skip)? {
                Some(inner) => place = inner,
                None => return Ok(Vec::new()),
            }
        }
        if import.is_glob {
            let Some(name) = last else {
                return Ok(Vec::new());
            };
            let mut found = place.lookup(name, Namespace::Type, user, skip)?;
            found.retain(|binding| {
                let mut items = binding.items.iter();
                items.any(|(_, id)| matches!(id, PrimaryNodeId::Enum(_) | PrimaryNodeId::Trait(_)))
            });
            return Ok(found.into_iter().map(|binding| binding.id).collect());
        }
        // `use self as other` and `use my_library as other`
        let Some(name) = last else {
            return Ok(vec![place.module.into()]);
        };
        let is_self = is_self_import(import);
        // In edition 2015 a single name is a path from the root.
        let by_text = match path.len() == 1 && !is_self && !self.tree.paths_from_root() {
            true => self.names.macro_before(import, name),
            false => None,
        };
        let namespaces = match is_self {
            true => &[Namespace::Type][..],
            false => &Namespace::ALL[..],
        };
        let mut found = Vec::new();
        for &namespace in namespaces {
            // As in rustc, a macro from further up in the text hides those of the module.
            if namespace != Namespace::Macro || by_text.is_none() {
                found.extend(place.lookup(name, namespace, user, skip)?);
            }
        }
        if is_self {
            // Without items, it is an import from another crate.
            found.retain(|Binding { items, .. }| {
                items.is_empty() || items.iter().any(|(_, id)| has_own_names(*id))
            });
        }
        // An import that may still get links hides the names of glob imports, but it may turn out to have none
        // in this namespace, so it is not a target yet.
        if !self.tree.are_imports_settled() {
            found.retain(|binding| !binding.items.is_empty());
        }
        let mut targets: Vec<_> = by_text.into_iter().collect();
        for binding in found {
            // An import in a file that both targets use leads to other items in the library than here.
            let is_shared = !place.is_in(&self.names) && self.names.has(binding.id);
            if is_shared && !binding.items.is_empty() {
                targets.extend(binding.items.iter().map(|(_, id)| *id));
            } else {
                targets.push(binding.id);
            }
        }
        targets.sort_unstable();
        targets.dedup();
        Ok(targets)
    }

    fn prove_ordinary_target(&self, target: AnyNodeId) -> Option<OrdinaryTypeTargetId> {
        match target {
            AnyNodeId::Struct(id) => Some(id.into()),
            AnyNodeId::Enum(id) => Some(id.into()),
            AnyNodeId::Union(id) => Some(id.into()),
            AnyNodeId::TypeAlias(id) => Some(id.into()),
            AnyNodeId::GenericParam(id) => self
                .index
                .generic_params
                .get(&id)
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

    /// Follows `crate`, `self` and `super` at the start of `path`, and `::` in edition 2015.
    fn skip_keywords(
        &self,
        path: &[impl Borrow<str>],
        module: &mut ModuleNodeId,
    ) -> Result<usize, SynParserError> {
        let mut idx = 0usize;
        while let Some(segment) = path.get(idx).map(Borrow::borrow) {
            match segment {
                "" | "crate" => *module = self.tree.root(),
                "self" => {}
                "super" => {
                    *module = self.tree.get_parent_module_id(*module).ok_or_else(|| {
                        SynParserError::InternalState(format!(
                            "type resolution could not find parent module for {module} while resolving {}",
                            path.join("::")
                        ))
                    })?;
                }
                _ => break,
            }
            idx += 1;
        }
        Ok(idx)
    }

    /// The module that `name` stands for in `place` when `user` names it.
    fn resolve_module<'n>(
        &'n self,
        place: Place<'n>,
        name: &str,
        user: Place<'n>,
        skip: Option<ImportNodeId>,
    ) -> Result<Option<Place<'n>>, SynParserError> {
        let mut resolved: Option<Place<'n>> = None;
        for binding in place.lookup(name, Namespace::Type, user, skip)? {
            for (names, id) in binding.items {
                let PrimaryNodeId::Module(module) = id else {
                    continue;
                };
                // `mod name;` has no items. They are in the module of the file.
                let found = names.at(module).definition();
                if let Some(existing) = resolved
                    && existing.module != found.module
                {
                    return Err(SynParserError::InternalState(format!(
                        "type resolution found multiple module candidates for segment `{name}`: {} and {}",
                        existing.module, found.module
                    )));
                }
                resolved = Some(found);
            }
        }
        Ok(resolved)
    }

    /// The item that `name` stands for in `place` when `user` names it, if it is one that `prove_target`
    /// accepts.
    fn resolve_target<'n, T>(
        &'n self,
        place: Place<'n>,
        name: &str,
        user: Place<'n>,
        prove_target: &mut impl FnMut(AnyNodeId) -> Option<T>,
    ) -> Result<Option<T>, SynParserError> {
        let mut resolved: Option<(PrimaryNodeId, T)> = None;
        for binding in place.lookup(name, Namespace::Type, user, None)? {
            for (_, id) in binding.items {
                let Some(target) = prove_target(id.as_any()) else {
                    continue;
                };
                if let Some((existing, _)) = &resolved
                    && *existing != id
                {
                    return Err(SynParserError::InternalState(format!(
                        "type resolution found multiple type candidates for `{name}`: {} and {}",
                        existing.as_any(),
                        id.as_any()
                    )));
                }
                resolved = Some((id, target));
            }
        }
        Ok(resolved.map(|(_, target)| target))
    }

    /// The item of a module or block that `owner` is, or is a part of.
    fn item_around(&self, owner: TypeResolutionScopeOwnerId) -> Option<PrimaryNodeId> {
        match self.associated_owner_for_scope_owner(owner) {
            Some(AssociatedItemOwnerId::Trait(id)) => Some(id.into()),
            Some(AssociatedItemOwnerId::Impl(id)) => Some(id.into()),
            None => PrimaryNodeId::try_from(owner.as_any()).ok(),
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

    /// The type parameter that `path` starts with. As in rustc, a parameter hides the modules, types and traits
    /// of its name. A path that starts with `crate`, `self`, `super` or `::` does not start with a name.
    fn param_at_start(
        &self,
        context: ResolutionContext,
        path: &[&str],
    ) -> Option<TypeGenericParamNodeId> {
        let name = path.first()?;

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
        self.index
            .params_of_owner
            .get(&owner)?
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

    /// The item that gives `Self` its meaning in `owner`.
    fn self_scope(&self, owner: TypeResolutionScopeOwnerId) -> Option<SelfScopeOwnerId> {
        match self.associated_owner_for_scope_owner(owner) {
            Some(AssociatedItemOwnerId::Trait(id)) => Some(id.into()),
            Some(AssociatedItemOwnerId::Impl(id)) => Some(id.into()),
            None => SelfScopeOwnerId::try_from(owner.as_any()).ok(),
        }
    }

    fn impl_node(&self, id: ImplNodeId) -> Result<&'a ImplNode, SynParserError> {
        self.index
            .impls
            .get(&id)
            .copied()
            .ok_or_else(|| SynParserError::InternalState(format!("impl {id} is not in the graph")))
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
    /// Within the type.
    bounds: usize,
    item: MethodIterState,
}

impl AssociatedIterState {
    fn new() -> Self {
        Self {
            methods: 0,
            consts: 0,
            types: 0,
            bounds: 0,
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
                if let Some(type_id) = next_trait(&node.super_traits, super_idx) {
                    return Some(trait_type_use_site(owner.into(), *module, type_id));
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
    where_predicates: &[WherePredicate],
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
        if let Some(bound) = next_trait(&node.bounds, &mut state.bounds) {
            let owner = GenericParamOwnerId::from(node.id).into();
            return Some(trait_type_use_site(owner, module, bound));
        }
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
        state.bounds = 0;
        state.item = MethodIterState::new();
    }
    None
}

/// The first trait in `bounds` from `index` on, which then is the one after it.
fn next_trait(bounds: &[Bound], index: &mut usize) -> Option<TraitTypeUseId> {
    while let Some(bound) = bounds.get(*index) {
        *index += 1;
        if let Bound::Trait(id) = bound {
            return Some(*id);
        }
    }
    None
}

fn next_where_predicate_type_use(
    resolution_context_owner: GenericParamOwnerId,
    module: Option<ModuleNodeId>,
    where_predicates: &[WherePredicate],
    state: &mut WherePredicateIterState,
) -> Option<TypeUseSite> {
    loop {
        let predicate = where_predicates.get(state.predicate_idx)?;
        let Some(predicate) = predicate.as_type() else {
            state.predicate_idx += 1;
            continue;
        };
        if !state.yielded_subject {
            state.yielded_subject = true;
            return Some(ordinary_type_use_site(
                resolution_context_owner.into(),
                module,
                predicate.subject,
            ));
        }
        if let Some(bound) = next_trait(&predicate.bounds, &mut state.bound_idx) {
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
                if let Some(type_id) = next_trait(bounds, &mut state.bound_idx) {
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
        source: ChildTypeId::Ordinary(source),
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
        source: ChildTypeId::Trait(source),
    }
}

/// Whether `path` is `Self` alone, and not `Self::Item`.
fn is_self(path: &[&str]) -> bool {
    path == ["Self"]
}

struct TypeTreeRelationIter<'a, 'resolver> {
    resolver: &'resolver TypeRelationResolver<'a>,
    context: ResolutionContext,
    stack: [Option<ChildTypeId>; MAX_TYPE_TREE_STACK],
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

    fn push(&mut self, work_item: ChildTypeId) {
        if self.len >= MAX_TYPE_TREE_STACK {
            self.terminal_error = Some(SynParserError::InternalState(format!(
                "type resolution exceeded type-tree stack limit of {MAX_TYPE_TREE_STACK}"
            )));
            return;
        }
        self.stack[self.len] = Some(work_item);
        self.len += 1;
    }

    fn pop(&mut self) -> Option<ChildTypeId> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        self.stack[self.len].take()
    }

    /// Puts the types inside `node` on the stack, so that the first one is taken first.
    fn push_children(&mut self, node: &TypeNode) {
        let first = self.len;
        node.children().into_iter().for_each(|id| self.push(id));
        self.stack[first..self.len].reverse();
    }

    fn visit_ordinary(
        &mut self,
        resolver: &TypeRelationResolver<'a>,
        source: OrdinaryTypeUseId,
    ) -> Result<Option<TypeUse>, SynParserError> {
        let node = resolver.type_node(source)?;
        self.push_children(node);
        match node {
            TypeNode::Named(node) => resolver.ordinary_type_use(
                self.context,
                OrdinaryTypeSourceId::from(node.id()),
                &node.path.names(),
                node.qualified.is_some(),
            ),
            TypeNode::Macro(node) => Ok(Some(TypeUse::Unresolved(UnresolvedType {
                source: UnresolvedTypeSource::Macro(node.id()),
                path: vec![format!("{}!", node.name)],
                cause: Cause::Macro,
            }))),
            TypeNode::Reference(_)
            | TypeNode::Slice(_)
            | TypeNode::Array(_)
            | TypeNode::Tuple(_)
            | TypeNode::Function(_)
            | TypeNode::Never(_)
            | TypeNode::Inferred(_)
            | TypeNode::RawPointer(_)
            | TypeNode::TraitObject(_)
            | TypeNode::ImplTrait(_)
            | TypeNode::Paren(_) => Ok(None),
            TypeNode::TraitBound(_) => Err(SynParserError::InternalState(format!(
                "ordinary type-use work item resolved to trait-bound node {source}"
            ))),
        }
    }

    fn visit_trait(
        &mut self,
        resolver: &TypeRelationResolver<'a>,
        source: TraitTypeSourceId,
    ) -> Result<Option<TypeUse>, SynParserError> {
        let node = resolver.type_node(source)?;
        self.push_children(node);
        let path = match node {
            TypeNode::Named(node) if node.qualified.is_none() => &node.path,
            TypeNode::TraitBound(node) => &node.path,
            _ => {
                return Err(SynParserError::InternalState(format!(
                    "trait type-use work item resolved to non-trait-source node {source}"
                )));
            }
        };
        resolver.trait_type_use(self.context, source, &path.names())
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
                ChildTypeId::Ordinary(source) => self.visit_ordinary(resolver, source),
                ChildTypeId::Trait(source) => self.visit_trait(resolver, source),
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

/// Resolves the type uses of every target of a package, with one report for each tree, in the same order.
/// Programs, tests and the like can name the library.
#[tracing::instrument(skip_all)]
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
