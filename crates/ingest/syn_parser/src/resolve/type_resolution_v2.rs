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

use cargo_toml::Edition;
use itertools::Itertools;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        code::Front,
        graph::{GraphAccess, GraphNode},
        nodes::{
            AnyNodeId, AnyTypeId, AsAnyNodeId, AssocConstNode, AssocConstNodeId, AssocTypeNode,
            AssociatedItemNodeId, AssociatedItemOwnerId, ConstNodeId, GenericParamNodeId,
            GenericParamOwnerId, ImplNode, ImplNodeId, ImportKind, ImportNode, ImportNodeId,
            MethodNode, ModuleNodeId, OrdinaryTypeSourceId, OrdinaryTypeTargetId,
            OrdinaryTypeUseId, PrimaryNodeId, SelfScopeOwnerId, StaticNodeId, TraitNodeId,
            TraitRefId, TraitTypeTargetId, TypeGenericParamNodeId, TypeSourceId, VariantNode,
        },
        relations::{SyntacticRelation, TypeRelation},
        type_nodes::{Bound, GenericArg, NamedTypeNode, SegmentArgs, types_in},
        types::{GenericParamKind, GenericParamNode, TypeNode, WherePredicate},
    },
};

use super::{
    RelationIndexer,
    impls::{ConstPlace, ConstText, angle},
    module_tree::ModuleTree,
    unresolved::{
        AskedBy, BUILTIN_TYPES, Binding, Cause, FirstWord, GraphIndex, Importable, ModuleNames,
        Namespace, Namespaces, Place, Targets, UnresolvedType, UnresolvedTypeSource, has_own_names,
        outside::{Exports, OutsidePath},
        traits_here::TraitsHere,
    },
};

pub mod bodies;

/// The module of `std` that has the types of the language: `std::primitive::u8`.
pub(super) const BUILT_IN: [&str; 2] = ["std", "primitive"];

const MAX_TYPE_TREE_STACK: usize = 128;
const MAX_TYPE_TREE_STEPS: usize = 4096;

/// Owned collection adapter for the v2 typed type-relation stream.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeRelationReport {
    pub relations: Vec<TypeRelation>,
    /// The type and trait paths without a relation.
    pub unresolved: Vec<UnresolvedType>,
    /// The constants that are named as arguments and as lengths, each with the `const` of this package that it surely is.
    pub constants: Vec<(ConstPlace, Option<ConstNodeId>)>,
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
    /// See [`TypeRelationReport::constants`].
    Constant(ConstPlace, Option<ConstNodeId>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TypeUseSite<'a> {
    context: ResolutionContext,
    source: TypeWorkItem<'a>,
}

/// What a name in the middle of a path stands for.
enum Inner<'n> {
    /// No module of this package.
    None,
    One(Place<'n>),
    /// A module, and something else in another build.
    Several,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ResolutionContext {
    pub(super) resolution_context_owner: TypeResolutionScopeOwnerId,
    containing_module: Option<ModuleNodeId>,
}

impl ResolutionContext {
    /// The same module, seen from `owner`.
    pub(super) fn within(self, owner: GenericParamOwnerId) -> Self {
        Self {
            resolution_context_owner: owner.into(),
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TypeResolutionScopeOwnerId {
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
enum TypeWorkItem<'a> {
    Ordinary(OrdinaryTypeUseId),
    /// An argument that looks like a type. A word can also be a constant.
    Argument(OrdinaryTypeUseId),
    Trait(TraitRefId),
    /// What is written as a constant.
    Constant(ConstPlace, &'a str),
    /// The path that can be a constant.
    Word(ConstPlace, &'a [String]),
}

/// V2 resolver that treats `ModuleTree` as the indexed topology and constructs
/// typed relation facts once source and target endpoint proof succeeds.
pub(crate) struct TypeRelationResolver<'a> {
    graph: &'a ParsedCodeGraph,
    tree: &'a ModuleTree,
    pub(super) index: &'a GraphIndex<'a>,
    names: ModuleNames<'a>,
    library: Option<&'a TypeRelationResolver<'a>>,
    /// Whether [`UnresolvedType::outside`] gets paths of the standard library too.
    keeps_std: bool,
}

impl<'a> TypeRelationResolver<'a> {
    /// `library` is the resolver of the package's library, if `tree` belongs to another target.
    pub(crate) fn new(
        index: &'a GraphIndex<'a>,
        tree: &'a ModuleTree,
        library: Option<&'a TypeRelationResolver<'a>>,
    ) -> Self {
        Self {
            graph: index.graph,
            tree,
            index,
            names: ModuleNames::new(index, tree, library.map(|library| &library.names)),
            library,
            keeps_std: false,
        }
    }

    /// Paths that lead to the standard library are reported like those that lead to dependencies.
    pub(super) fn keeping_std(self) -> Self {
        Self {
            keeps_std: true,
            ..self
        }
    }

    pub fn resolve_type_relations(&self) -> Result<TypeRelationReport, SynParserError> {
        let uses = self
            .type_uses()
            .collect::<Result<Vec<_>, SynParserError>>()?;
        let (mut relations, mut unresolved, mut constants) = (Vec::new(), Vec::new(), Vec::new());
        for found in uses {
            match found {
                TypeUse::Linked(relation) => relations.push(relation),
                TypeUse::Unresolved(missed) => unresolved.push(missed),
                TypeUse::Constant(at, id) => constants.push((at, id)),
            }
        }
        relations.sort_unstable();
        relations.dedup();
        unresolved.sort_by_key(|unresolved| unresolved.source);
        unresolved.dedup();
        constants.sort_unstable();
        constants.dedup();

        Ok(TypeRelationReport {
            summary: TypeRelationSummary {
                resolved: relations.len(),
            },
            relations,
            unresolved,
            constants,
        })
    }

    pub fn type_uses(
        &'a self,
    ) -> impl ParallelIterator<Item = Result<TypeUse, SynParserError>> + 'a {
        self.type_resolution_roots()
            .flat_map_iter(|root| DirectTypeUseIter::new(self, root))
            .flat_map_iter(|site| TypeTreeRelationIter::new(self, site))
    }

    pub(super) fn type_node(
        &self,
        type_id: impl Into<AnyTypeId>,
    ) -> Result<&'a TypeNode, SynParserError> {
        let type_id = type_id.into();
        self.index.type_by_id.get(&type_id).copied().ok_or_else(|| {
            SynParserError::InternalState(format!("type id {type_id} was not found in type graph"))
        })
    }

    fn resolve_ordinary_source(
        &self,
        context: ResolutionContext,
        source: OrdinaryTypeSourceId,
        path: &[String],
    ) -> Result<Option<TypeRelation>, SynParserError> {
        match is_self(path) {
            true => self.resolve_self(context, source),
            false => self.resolve_named(context, source, path),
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
        path: &[String],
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
        if found.iter().any(Binding::is_open) {
            return Ok(None);
        }
        self.resolve_trait_source(context, source.into(), path)
    }

    /// What a path other than `Self` stands for.
    fn resolve_ordinary_target(
        &self,
        context: ResolutionContext,
        path: &[String],
    ) -> Result<Option<OrdinaryTypeTargetId>, SynParserError> {
        if let Some(param) = self.param_at_start(context, path) {
            // `T::Out` is not a name in scope. See `assoc_type`.
            return Ok((path.len() == 1).then(|| param.into()));
        }
        self.resolve_path_target(context, path, |candidate| {
            self.prove_ordinary_target(candidate)
        })
    }

    fn ordinary_type_use(
        &self,
        context: ResolutionContext,
        node: &NamedTypeNode,
    ) -> Result<Option<TypeUse>, SynParserError> {
        let source = OrdinaryTypeSourceId::from(node.id());
        if let Some(found) = self.assoc_type(context, node)? {
            return Ok(Some(match found {
                Ok(target) => TypeUse::Linked(TypeRelation::Ordinary {
                    source,
                    target: target.into(),
                }),
                Err(cause) => TypeUse::Unresolved(UnresolvedType {
                    source: UnresolvedTypeSource::Ordinary(source),
                    path: node.path.clone(),
                    cause,
                    outside: Vec::new(),
                }),
            }));
        }
        // `X` in `<Vec<u8>>::X` belongs to that type, so no name in scope can be meant.
        let relation = match node.qualifier {
            Some(_) => None,
            None => self.resolve_ordinary_source(context, source, &node.path)?,
        };
        match relation {
            Some(relation) => Ok(Some(TypeUse::Linked(relation))),
            None => {
                let source = UnresolvedTypeSource::Ordinary(source);
                self.unresolved_type(context, source, &node.path, node.qualifier.is_some())
            }
        }
    }

    fn trait_type_use(
        &self,
        context: ResolutionContext,
        source: TraitRefId,
        path: &[String],
    ) -> Result<Option<TypeUse>, SynParserError> {
        match self.resolve_trait_source(context, source.into(), path)? {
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
        path: &[String],
        is_qualified: bool,
    ) -> Result<Option<TypeUse>, SynParserError> {
        let owner = context.resolution_context_owner.as_any();
        let module = context
            .containing_module
            .or_else(|| self.containing_module(owner));
        let Some(module) = module else {
            return Ok(None);
        };
        let cause = self.explain(context, module, source, path, is_qualified)?;
        let outside = match cause {
            Cause::Builtin
            | Cause::NeedsTypes
            | Cause::ConstParam(_)
            | Cause::UnlinkedTraits(_)
            | Cause::NoAssocType
            | Cause::Ambiguous(_)
            | Cause::Several { .. }
            | Cause::TraitSelf(_)
            | Cause::HeaderSelf(_)
            | Cause::Macro => Vec::new(),
            _ => self.outside_of_type(context, module, path, &cause)?,
        };
        Ok(Some(TypeUse::Unresolved(UnresolvedType {
            source,
            path: path.to_vec(),
            cause,
            outside,
        })))
    }

    /// What a path without a link can mean in dependencies.
    fn outside_of_type(
        &self,
        context: ResolutionContext,
        module: ModuleNodeId,
        path: &[String],
        cause: &Cause,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let mut path = path;
        if is_self(path) {
            let owner = context.resolution_context_owner;
            let Some(SelfScopeOwnerId::Impl(id)) = self.self_scope(owner) else {
                return Ok(Vec::new());
            };
            path = match self.type_node(self.impl_node(id)?.self_type)? {
                TypeNode::Named(node) if node.qualifier.is_none() => &node.path,
                _ => return Ok(Vec::new()),
            };
        }
        let user = self.user(context, module);
        if let Cause::MaybeBuiltin = cause {
            let built_in = [&BUILT_IN.map(str::to_string), path].concat();
            let mut found = self.in_place_of_built_in(path, user)?;
            found.push(built_in);
            return Ok(found);
        }
        match self.keeps_std {
            true => self
                .names
                .outside_or_std(user, path, None, &[Namespace::Type]),
            false => self.names.outside(user, path, None, &[Namespace::Type]),
        }
    }

    /// What an import without a link can mean in dependencies.
    pub(super) fn outside_of_import(
        &self,
        module: ModuleNodeId,
        import: &ImportNode,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let user = self.names.base_of(module, import);
        let skip = Some(import.id);
        self.names
            .outside(user, import.source_path(), skip, &Namespace::ALL)
    }

    fn explain(
        &self,
        context: ResolutionContext,
        module: ModuleNodeId,
        source: UnresolvedTypeSource,
        path: &[String],
        is_qualified: bool,
    ) -> Result<Cause, SynParserError> {
        if is_qualified {
            return Ok(Cause::NeedsTypes);
        }
        if path.first().is_some_and(|name| name == "Self") {
            let id = match self.self_scope(context.resolution_context_owner) {
                Some(SelfScopeOwnerId::Trait(id)) if is_self(path) => {
                    return Ok(Cause::TraitSelf(id));
                }
                Some(SelfScopeOwnerId::Impl(id)) if is_self(path) => id,
                _ => return Ok(Cause::NeedsTypes),
            };
            let TypeNode::Named(node) = self.type_node(self.impl_node(id)?.self_type)? else {
                return Ok(Cause::HeaderSelf(id));
            };
            if node.path.first().is_some_and(|name| name == "Self") {
                return Ok(Cause::NeedsTypes);
            }
            // The header names a type that is itself without a target.
            let header = context.within(id.into());
            return match self.assoc_type(header, node)? {
                Some(Err(cause)) => Ok(cause),
                _ => self.explain(header, module, source, &node.path, node.qualifier.is_some()),
            };
        }
        if self.param_at_start(context, path).is_some() {
            return Ok(Cause::NeedsTypes);
        }
        let user = self.user(context, module);
        if self.const_param(context, path).is_none()
            && let Some(cause) = user.doubt_about_start(path)?
        {
            return Ok(cause);
        }
        if self.is_primitive(path, user)? || self.is_beside_module(path, user)? {
            return Ok(match self.in_place_of_built_in(path, user)?[..] {
                [] => Cause::Builtin,
                _ => Cause::MaybeBuiltin,
            });
        }
        if let Some(id) = self.const_param(context, path) {
            return Ok(Cause::ConstParam(id));
        }
        self.names.explain(
            self.names.at(module),
            (path, &[Namespace::Type]),
            None,
            |id| match source {
                UnresolvedTypeSource::Ordinary(_) => {
                    self.prove_ordinary_target(id.as_any()).is_some()
                        || (self.tree.has_bare_traits() && matches!(id, PrimaryNodeId::Trait(_)))
                }
                UnresolvedTypeSource::Trait(_) => self.prove_trait_target(id.as_any()).is_some(),
                UnresolvedTypeSource::Macro(_) => false,
            },
        )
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
        let header = context.within(id.into());
        let TypeNode::Named(node) = self.type_node(self.impl_node(id)?.self_type)? else {
            return Ok(None);
        };
        // `impl Tr for <u8 as Other>::Out`
        if let Some(found) = self.assoc_type(header, node)? {
            let target = found.ok().map(OrdinaryTypeTargetId::from);
            return Ok(target.map(|target| TypeRelation::Ordinary { source, target }));
        }
        match node.qualifier.is_none() && !is_self(&node.path) {
            true => self.resolve_named(header, source, &node.path),
            false => Ok(None),
        }
    }

    /// The link of a trait. `source` is a path in the place of a type only for a trait object without `dyn`.
    fn resolve_trait_source(
        &self,
        context: ResolutionContext,
        source: TypeSourceId,
        path: &[String],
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
        path: &[String],
        mut prove_target: impl FnMut(AnyNodeId) -> Option<T>,
    ) -> Result<Option<T>, SynParserError> {
        match self.end_of_path(context, path)? {
            Some((place, name, user)) => self.resolve_target(place, name, user, &mut prove_target),
            None => Ok(None),
        }
    }

    /// The `const` of this package that `path` surely is, where types of `context` name it. Not a const parameter: who asks looks
    /// at these first.
    fn const_named(
        &self,
        context: ResolutionContext,
        path: &[String],
    ) -> Result<Option<ConstNodeId>, SynParserError> {
        if !self.knows_own_consts() {
            return Ok(None);
        }
        let Some((place, name, user)) = self.end_of_path(context, path)? else {
            return Ok(None);
        };
        let user = user.asking(AskedBy::Code);
        let found = place.lookup(name, Namespace::Value, user, None)?;
        Ok(match &found[..] {
            [only] if !only.is_open() && only.doubt().is_none() => match only.items[..] {
                [(_, Importable::Item(PrimaryNodeId::Const(id)))] => Some(id),
                _ => None,
            },
            _ => None,
        })
    }

    /// Whether a name that leads to a `const` of this package surely means that one. Where a word is of edition 2015, `held` in
    /// `use held::MAX;` is a module of this package, and in a later one it can be a package. So each word needs its own edition
    /// for that, and ploke takes the one of the target (step L2b of `design-names.md`).
    pub(super) fn knows_own_consts(&self) -> bool {
        let is_old = |tree: &ModuleTree| tree.edition() == Edition::E2015;
        !is_old(self.tree)
            && !self.library.is_some_and(|library| is_old(library.tree))
            && !self.index.has_foreign_use
    }

    /// The place where the last name of `path` is to be looked up, that name, and the place that names it.
    fn end_of_path<'n>(
        &'n self,
        context: ResolutionContext,
        path: &'n [String],
    ) -> Result<Option<(Place<'n>, &'n str, Place<'n>)>, SynParserError> {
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
                Inner::One(place) => place,
                Inner::None | Inner::Several => return Ok(None),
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
        .of_part(context.resolution_context_owner.as_any())
    }

    /// Whether `path`, for which `user` has no type, is a primitive type.
    ///
    /// As in rustc, whatever else has the name comes first, except a module: after `use std::u8;`, the type
    /// `u8` is still the primitive one.
    fn is_primitive(&self, path: &[String], user: Place<'_>) -> Result<bool, SynParserError> {
        let [name] = path else {
            return Ok(false);
        };
        if self.index.is_plain_primitive(name) {
            return Ok(true);
        }
        if !BUILTIN_TYPES.contains(&name.as_str()) {
            return Ok(false);
        }
        let found = user.lookup(name, Namespace::Type, user, None)?;
        Ok(found.iter().all(|binding| match binding.items[..] {
            // The standard library has no types with these names, only modules.
            [] => binding
                .id
                .item()
                .is_some_and(|id| self.names.is_from_std(id)),
            _ if binding.is_open() => false,
            ref items => items
                .iter()
                .all(|(_, id)| matches!(id, Importable::Item(PrimaryNodeId::Module(_)))),
        }))
    }

    /// See [`ModuleNames::in_place_of_built_in`]. `path` is a primitive type for `user`, as far as this package tells.
    fn in_place_of_built_in(
        &self,
        path: &[String],
        user: Place<'_>,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let [name] = path else {
            return Ok(Vec::new());
        };
        // After `use std::u8;`, a glob import has no say.
        let is_named = !self.index.is_plain_primitive(name)
            && !user.lookup(name, Namespace::Type, user, None)?.is_empty();
        match is_named {
            true => Ok(Vec::new()),
            false => self.names.in_place_of_built_in(user, name),
        }
    }

    /// The same where the import of the module leads to the standard library through others:
    /// `extern crate alloc as heap; use heap::str;`. Only for a whole type: `str::from_utf8` starts in the module.
    fn is_beside_module(&self, path: &[String], user: Place<'_>) -> Result<bool, SynParserError> {
        let [name] = path else {
            return Ok(false);
        };
        if !BUILTIN_TYPES.contains(&name.as_str()) {
            return Ok(false);
        }
        for binding in user.lookup(name, Namespace::Type, user, None)? {
            let (true, Some(PrimaryNodeId::Import(id))) =
                (binding.items.is_empty(), binding.id.item())
            else {
                return Ok(false);
            };
            let ends = self.names.ends_of_import(id)?;
            let is_std = |path: &Vec<String>| match path.first() {
                Some(root) => ["std", "core", "alloc"].contains(&root.as_str()),
                None => false,
            };
            if ends.is_empty() || !ends.iter().all(is_std) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Where the names of `path` start to be looked up, and in which module. `None` if the path starts in
    /// another package, or if it can.
    fn start_of_path<'n>(
        &'n self,
        path: &[String],
        user: Place<'n>,
        skip: Option<ImportNodeId>,
    ) -> Result<Option<(usize, Place<'n>)>, SynParserError> {
        let (front, names) = Front::of(path);
        let first = path.len() - names.len();
        if let Some(name) = names.first()
            && !matches!(name.as_str(), "crate" | "self" | "super")
        {
            return Ok(match self.names.first_word(user, name, front, skip)? {
                FirstWord::Here(place) => Some((first, place)),
                FirstWord::Crate(root) => Some((first + 1, root)),
                FirstWord::Elsewhere => None,
            });
        }
        let is_package = match front {
            Front::Nothing => false,
            Front::Colons => !self.tree.paths_from_root(),
            Front::Crate => true,
        };
        if is_package {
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

    /// The traits that code of `item` can use, which stands in `module`. See [`ModuleNames::traits_at`].
    pub(super) fn traits_around(
        &self,
        item: PrimaryNodeId,
        module: ModuleNodeId,
    ) -> Result<TraitsHere, SynParserError> {
        self.names.traits_at(self.names.around(item, module))
    }

    /// The same for the module itself.
    pub(super) fn traits_in(&self, module: ModuleNodeId) -> Result<TraitsHere, SynParserError> {
        self.names.traits_at(self.names.at(module))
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
    pub(super) fn explain_unlinked(
        &self,
        base: ModuleNodeId,
        import: &ImportNode,
    ) -> Result<Cause, SynParserError> {
        self.names.explain(
            self.names.at(base),
            (import.source_path(), &Namespace::ALL),
            Some(import.id),
            |id| !import.is_self_import || has_own_names(id),
        )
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
        let names = import.source_path()[start..].iter();
        for (at, name) in names.filter(|name| *name != "self").enumerate() {
            match self.resolve_module(place, name, user.at_name(start + at), skip)? {
                Inner::One(inner) => place = inner,
                Inner::None | Inner::Several => return Ok(None),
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
        let base = self.names.base_of(module, import);
        self.start_of_path(import.source_path(), base, Some(import.id))
    }

    /// What `import`, written in `module`, brings in. A glob import can also name an enum or trait, and then
    /// this is that item and the variants. For one that reads a module, see [`Self::module_of_glob`].
    pub(super) fn import_targets(
        &self,
        module: ModuleNodeId,
        import: &ImportNode,
    ) -> Result<Targets, SynParserError> {
        let path = import.source_path();
        if let ImportKind::ExternCrate(_) = import.kind {
            let root = self.names.root_of_extern_crate(import);
            let root = root.map(|root| Importable::Item(root.module.into()));
            return Ok(Targets::known(root));
        }
        let user = self.names.around(import.id.into(), module);
        // An import does not hide what its own path goes through: `use error::error;`.
        let skip = Some(import.id);
        let Some((start, mut place)) = self.start_of_import(module, import)? else {
            return Ok(Targets::default());
        };
        let mut user = user.at_name(start);
        let mut names = path[start..].iter().filter(|name| *name != "self");
        let last = names.next_back();
        while let Some(name) = names.next() {
            match self.resolve_module(place, name, user, skip)? {
                Inner::One(inner) => place = inner,
                // `use Mode::Off;`
                Inner::None
                    if names.next().is_none() && !import.is_glob && !import.is_self_import =>
                {
                    let found = place.lookup(name, Namespace::Type, user, skip)?;
                    if self.names.has_more(&found) {
                        return Ok(Targets::default());
                    }
                    let variants = self.variants_of(&found);
                    let variants = variants.filter(|node| Some(&node.name) == last);
                    return Ok(Targets::known(
                        variants.map(|node| Importable::Variant(node.id)),
                    ));
                }
                Inner::None | Inner::Several => return Ok(Targets::default()),
            }
            user = user.at_name(1);
        }
        if import.is_glob {
            let Some(name) = last else {
                return Ok(Targets::default());
            };
            let mut found = place.lookup(name, Namespace::Type, user, skip)?;
            let inner = self.resolve_module(place, name, user, skip)?;
            if matches!(inner, Inner::Several) || self.names.has_more(&found) {
                return Ok(Targets::default());
            }
            found.retain(|binding| {
                let mut items = binding.items.iter();
                items.any(|(_, id)| {
                    let item = id.item();
                    matches!(item, Some(PrimaryNodeId::Enum(_) | PrimaryNodeId::Trait(_)))
                })
            });
            let variants = self.variants_of(&found);
            let variants = variants.map(|node| Importable::Variant(node.id));
            let enums = found.iter().map(|binding| binding.id);
            return Ok(Targets::known(enums.chain(variants)));
        }
        // `use self as other` and `use my_library as other`
        let Some(name) = last else {
            return Ok(Targets::known([Importable::Item(place.module.into())]));
        };
        let is_self = import.is_self_import;
        // In edition 2015 a single name is a path from the root.
        let by_text = match path.len() == 1 && !is_self && !self.tree.paths_from_root() {
            true => self.names.macro_before(import, name),
            false => None,
        };
        let namespaces = match is_self {
            true => &[Namespace::Type][..],
            false => &Namespace::ALL[..],
        };
        let (mut found, mut perhaps) = (Vec::new(), Vec::new());
        for &namespace in namespaces {
            // As in rustc, a macro from further up in the text hides those of the module.
            if namespace != Namespace::Macro || by_text.is_none() {
                for binding in place.lookup(name, namespace, user, skip)? {
                    match binding.perhaps() {
                        Some(why) => perhaps.push((namespace, why)),
                        None => found.push(binding),
                    }
                }
            }
        }
        if is_self {
            // Without items, it is an import from another crate.
            found.retain(|binding| {
                binding.is_open()
                    || binding
                        .items
                        .iter()
                        .any(|(_, id)| id.item().is_some_and(has_own_names))
            });
        }
        // An import that may still get links hides the names of glob imports, but it may turn out to have none
        // in this namespace, so it is not a target yet.
        if !self.tree.are_imports_settled() {
            found.retain(|binding| !binding.items.is_empty());
        }
        let mut targets: Vec<_> = by_text.into_iter().map(Importable::Item).collect();
        for binding in found {
            // An import in a file that both targets use leads to other items in the library than here.
            let is_own = binding.id.item().is_some_and(|id| self.names.has(id));
            let is_shared = !place.is_in(&self.names) && is_own;
            if is_shared && !binding.items.is_empty() {
                targets.extend(binding.items.iter().map(|(_, id)| *id));
            }
            if !is_shared || binding.is_open() {
                targets.push(binding.id);
            }
        }
        targets.sort_unstable();
        targets.dedup();
        Ok(Targets {
            known: targets,
            perhaps,
        })
    }

    /// The variants of the enums that a name stands for.
    fn variants_of(&self, found: &[Binding<'_>]) -> impl Iterator<Item = &'a VariantNode> {
        let items = found.iter().flat_map(|binding| &binding.items);
        let enums = items.filter_map(|(_, id)| match id {
            Importable::Item(PrimaryNodeId::Enum(id)) => self.index.enums.get(id),
            _ => None,
        });
        enums.flat_map(|node| &node.variants)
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
        path: &[String],
        module: &mut ModuleNodeId,
    ) -> Result<usize, SynParserError> {
        let mut idx = 0usize;
        while let Some(segment) = path.get(idx).map(String::as_str) {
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

    /// The module that `name` stands for in `place` when `user` names it. In one build it can be a module, and in another one an
    /// enum or a package.
    fn resolve_module<'n>(
        &'n self,
        place: Place<'n>,
        name: &str,
        user: Place<'n>,
        skip: Option<ImportNodeId>,
    ) -> Result<Inner<'n>, SynParserError> {
        let mut resolved: Option<Place<'n>> = None;
        let found = place.lookup(name, Namespace::Type, user, skip)?;
        let mut has_other = self.names.has_more(&found);
        for binding in found {
            for (names, id) in binding.items {
                let Importable::Item(PrimaryNodeId::Module(module)) = id else {
                    has_other = true;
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
        Ok(match resolved {
            None => Inner::None,
            Some(_) if has_other => Inner::Several,
            Some(module) => Inner::One(module),
        })
    }

    /// The item that `name` stands for in `place` when `user` names it, if it is one that `prove_target`
    /// accepts, and if the name cannot stand for something of another package too.
    fn resolve_target<'n, T>(
        &'n self,
        place: Place<'n>,
        name: &str,
        user: Place<'n>,
        prove_target: &mut impl FnMut(AnyNodeId) -> Option<T>,
    ) -> Result<Option<T>, SynParserError> {
        let mut resolved: Option<(Importable, T)> = None;
        let found = place.lookup(name, Namespace::Type, user, None)?;
        if self.names.has_more(&found) {
            return Ok(None);
        }
        for binding in found {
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

    /// The trait that the path of `id` is linked to.
    pub(super) fn linked_trait(
        &self,
        context: ResolutionContext,
        id: TraitRefId,
    ) -> Result<Option<TraitNodeId>, SynParserError> {
        let TypeNode::TraitRef(node) = self.type_node(id)? else {
            return Err(SynParserError::InternalState(format!(
                "{id} is the ID of a trait reference, and its node is not one"
            )));
        };
        if self.param_at_start(context, &node.path).is_some() {
            return Ok(None);
        }
        self.resolve_path_target(context, &node.path, |candidate| match candidate {
            AnyNodeId::Trait(id) => Some(id),
            _ => None,
        })
    }

    /// The target that has the trait `id`, this one or the library, and where the trait stands in it.
    pub(super) fn home_of(
        &self,
        id: TraitNodeId,
    ) -> Result<(&Self, ResolutionContext), SynParserError> {
        for resolver in [Some(self), self.library].into_iter().flatten() {
            if let Some(module) = resolver.containing_module(id.as_any()) {
                let context = ResolutionContext {
                    resolution_context_owner: GenericParamOwnerId::from(id).into(),
                    containing_module: Some(module),
                };
                return Ok((resolver, context));
            }
        }
        Err(SynParserError::InternalState(format!(
            "trait {id} is in no module of this target or the library"
        )))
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

    /// What can declare the generic parameters that `context` may name: itself, then the `impl` or `trait` around it.
    pub(super) fn generic_owners(
        &self,
        context: ResolutionContext,
    ) -> impl Iterator<Item = GenericParamOwnerId> + use<> {
        let user = context.resolution_context_owner;
        let around = self.associated_owner_for_scope_owner(user);
        let around = around.map(|owner| self.generic_owner_for_associated_owner(owner));
        user.generic_owner().into_iter().chain(around)
    }

    fn generic_params_in_scope(
        &self,
        context: ResolutionContext,
    ) -> impl Iterator<Item = &'a GenericParamNode> {
        let owners = self.generic_owners(context);
        let generics = owners.filter_map(|owner| self.index.generics.get(&owner));
        generics.flat_map(|generics| generics.params.iter())
    }

    /// The type parameter that `path` starts with. As in rustc, a parameter hides the modules, types and traits
    /// of its name. A path that starts with `crate`, `self`, `super` or `::` does not start with a name.
    fn param_at_start(
        &self,
        context: ResolutionContext,
        path: &[String],
    ) -> Option<TypeGenericParamNodeId> {
        self.param_named(context, path.first()?)
    }

    pub(super) fn param_named(
        &self,
        context: ResolutionContext,
        name: &str,
    ) -> Option<TypeGenericParamNodeId> {
        let mut params = self.generic_params_in_scope(context);
        params.find_map(|param| match &param.kind {
            GenericParamKind::Type { name: found, .. } if found == name => {
                TypeGenericParamNodeId::try_refine(param.id, &param.kind).ok()
            }
            _ => None,
        })
    }

    /// `N` in `Array<N>`, which reads like a type until the name is looked up.
    fn const_param(
        &self,
        context: ResolutionContext,
        path: &[String],
    ) -> Option<GenericParamNodeId> {
        let [name] = path else {
            return None;
        };
        let mut params = self.generic_params_in_scope(context);
        let is_named = |param: &&GenericParamNode| matches!(&param.kind, GenericParamKind::Const { name: found, .. } if found == name);
        params.find(is_named).map(|param| param.id)
    }

    /// The type of `N` in `const N: usize`.
    fn const_param_type(
        &self,
        context: ResolutionContext,
        name: &str,
    ) -> Option<OrdinaryTypeUseId> {
        let mut params = self.generic_params_in_scope(context);
        params.find_map(|param| match &param.kind {
            GenericParamKind::Const {
                name: found,
                type_id,
                ..
            } if found == name => Some(*type_id),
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
    pub(super) fn self_scope(&self, owner: TypeResolutionScopeOwnerId) -> Option<SelfScopeOwnerId> {
        match self.associated_owner_for_scope_owner(owner) {
            Some(AssociatedItemOwnerId::Trait(id)) => Some(id.into()),
            Some(AssociatedItemOwnerId::Impl(id)) => Some(id.into()),
            None => SelfScopeOwnerId::try_from(owner.as_any()).ok(),
        }
    }

    pub(super) fn impl_node(&self, id: ImplNodeId) -> Result<&'a ImplNode, SynParserError> {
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
    yielded_default: bool,
}

impl GenericBoundIterState {
    fn new() -> Self {
        Self {
            param_idx: 0,
            bound_idx: 0,
            yielded_value_type: false,
            yielded_default: false,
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

impl<'a> Iterator for DirectTypeUseIter<'a> {
    type Item = TypeUseSite<'a>;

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
                if let Some(bound) = node.super_traits.get(*super_idx) {
                    *super_idx += 1;
                    return Some(trait_type_use_site(owner.into(), *module, bound.trait_ref));
                }
                if let Some(bound) = node.associated_type_bounds.get(*associated_type_bound_idx) {
                    *associated_type_bound_idx += 1;
                    // `U` in `type Out<U>: Into<U>` is a parameter of `Out`.
                    let owner = node.assoc_types[bound.associated_type_index].id;
                    return Some(trait_type_use_site(
                        GenericParamOwnerId::from(owner).into(),
                        *module,
                        bound.bound.trait_ref,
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

fn next_callable_type_use<'a>(
    resolution_context_owner: GenericParamOwnerId,
    module: Option<ModuleNodeId>,
    generic_params: &'a [GenericParamNode],
    where_predicates: &'a [WherePredicate],
    parameters: &'a [crate::parser::nodes::ParamData],
    return_type: Option<OrdinaryTypeUseId>,
    state: &mut MethodIterState,
) -> Option<TypeUseSite<'a>> {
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

fn next_associated_type_use<'a>(
    module: Option<ModuleNodeId>,
    methods: &'a [MethodNode],
    consts: &'a [AssocConstNode],
    types: &'a [AssocTypeNode],
    state: &mut AssociatedIterState,
) -> Option<TypeUseSite<'a>> {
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

fn next_where_predicate_type_use<'a>(
    resolution_context_owner: GenericParamOwnerId,
    module: Option<ModuleNodeId>,
    where_predicates: &'a [WherePredicate],
    state: &mut WherePredicateIterState,
) -> Option<TypeUseSite<'a>> {
    loop {
        let WherePredicate::Type(predicate) = where_predicates.get(state.predicate_idx)? else {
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
        if let Some(bound) = predicate.bounds.get(state.bound_idx) {
            state.bound_idx += 1;
            return Some(trait_type_use_site(
                resolution_context_owner.into(),
                module,
                bound.trait_ref,
            ));
        }
        state.predicate_idx += 1;
        state.yielded_subject = false;
        state.bound_idx = 0;
    }
}

fn next_generic_bound_type_use<'a>(
    resolution_context_owner: GenericParamOwnerId,
    module: Option<ModuleNodeId>,
    generic_params: &'a [GenericParamNode],
    state: &mut GenericBoundIterState,
) -> Option<TypeUseSite<'a>> {
    loop {
        let param = generic_params.get(state.param_idx)?;
        match &param.kind {
            GenericParamKind::Type {
                bounds, default, ..
            } => {
                if let Some(bound) = bounds.get(state.bound_idx) {
                    state.bound_idx += 1;
                    return Some(trait_type_use_site(
                        resolution_context_owner.into(),
                        module,
                        bound.trait_ref,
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
            GenericParamKind::Const {
                type_id, default, ..
            } => {
                if !state.yielded_default {
                    state.yielded_default = true;
                    if let Some(text) = default {
                        return Some(TypeUseSite {
                            context: ResolutionContext {
                                resolution_context_owner: resolution_context_owner.into(),
                                containing_module: module,
                            },
                            source: TypeWorkItem::Constant(ConstPlace::Default(param.id), text),
                        });
                    }
                }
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
        state.yielded_default = false;
    }
}

fn ordinary_type_use_site(
    resolution_context_owner: TypeResolutionScopeOwnerId,
    containing_module: Option<ModuleNodeId>,
    source: OrdinaryTypeUseId,
) -> TypeUseSite<'static> {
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
    source: TraitRefId,
) -> TypeUseSite<'static> {
    TypeUseSite {
        context: ResolutionContext {
            resolution_context_owner,
            containing_module,
        },
        source: TypeWorkItem::Trait(source),
    }
}

/// Whether `path` is `Self` alone, and not `Self::Item`.
fn is_self(path: &[String]) -> bool {
    path == ["Self"]
}

struct TypeTreeRelationIter<'a, 'resolver> {
    resolver: &'resolver TypeRelationResolver<'a>,
    context: ResolutionContext,
    stack: [Option<TypeWorkItem<'a>>; MAX_TYPE_TREE_STACK],
    len: usize,
    steps: usize,
    terminal_error: Option<SynParserError>,
}

impl<'a, 'resolver> TypeTreeRelationIter<'a, 'resolver> {
    fn new(resolver: &'resolver TypeRelationResolver<'a>, site: TypeUseSite<'a>) -> Self {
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

    fn push(&mut self, work_item: TypeWorkItem<'a>) {
        if self.len >= MAX_TYPE_TREE_STACK {
            self.terminal_error = Some(SynParserError::InternalState(format!(
                "type resolution exceeded type-tree stack limit of {MAX_TYPE_TREE_STACK}"
            )));
            return;
        }
        self.stack[self.len] = Some(work_item);
        self.len += 1;
    }

    fn pop(&mut self) -> Option<TypeWorkItem<'a>> {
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

    /// `args` are those of `of`.
    fn push_arguments_rev(&mut self, of: AnyTypeId, args: &'a [SegmentArgs]) {
        for (number, arg) in angle(args) {
            if let GenericArg::Const(text) = arg {
                self.push(TypeWorkItem::Constant(
                    ConstPlace::Argument(of, number),
                    text,
                ));
            }
        }
        for id in types_in(args).rev() {
            self.push(TypeWorkItem::Argument(id));
        }
    }

    fn push_bounds_rev(&mut self, bounds: &[Bound]) {
        for bound in bounds.iter().rev() {
            self.push(TypeWorkItem::Trait(bound.trait_ref));
        }
    }

    fn visit_ordinary(
        &mut self,
        resolver: &TypeRelationResolver<'a>,
        source: OrdinaryTypeUseId,
    ) -> Result<Option<TypeUse>, SynParserError> {
        match resolver.type_node(source)? {
            TypeNode::Named(node) => {
                self.push_arguments_rev(source.into(), &node.args);
                if let Some(qualifier) = &node.qualifier {
                    if let Some(of_trait) = qualifier.of_trait {
                        self.push(TypeWorkItem::Trait(of_trait));
                    }
                    self.push(TypeWorkItem::Ordinary(qualifier.self_type));
                }
                resolver.ordinary_type_use(self.context, node)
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
                let length = ConstPlace::Argument(source.into(), 0);
                self.push(TypeWorkItem::Constant(length, &node.length));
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
                source: UnresolvedTypeSource::Macro(node.id()),
                path: vec![format!("{}!", node.name)],
                cause: Cause::Macro,
                outside: Vec::new(),
            }))),
            TypeNode::RawPointer(node) => {
                self.push(TypeWorkItem::Ordinary(node.pointee));
                Ok(None)
            }
            TypeNode::TraitObject(node) => {
                self.push_bounds_rev(&node.bounds);
                Ok(None)
            }
            TypeNode::ImplTrait(node) => {
                self.push_bounds_rev(&node.bounds);
                Ok(None)
            }
            TypeNode::TraitRef(_) => Err(SynParserError::InternalState(format!(
                "ordinary type-use work item resolved to trait reference {source}"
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
        source: TraitRefId,
    ) -> Result<Option<TypeUse>, SynParserError> {
        match resolver.type_node(source)? {
            TypeNode::TraitRef(node) => {
                self.push_arguments_rev(source.into(), &node.args);
                resolver.trait_type_use(self.context, node.id(), &node.path)
            }
            _ => Err(SynParserError::InternalState(format!(
                "trait type-use work item resolved to non-trait-source node {source}"
            ))),
        }
    }
}

impl<'a> TypeTreeRelationIter<'a, '_> {
    /// The constant that the argument `source` can be. `found` is what it is as a type.
    fn push_word(
        &mut self,
        resolver: &TypeRelationResolver<'a>,
        source: OrdinaryTypeUseId,
        found: Option<&TypeUse>,
    ) -> Result<(), SynParserError> {
        // rustc takes it for a type if there is one.
        let Some(TypeUse::Unresolved(missed)) = found else {
            return Ok(());
        };
        if let TypeNode::Named(node) = resolver.type_node(source)?
            && node.qualifier.is_none()
            && node.path.len() == 1
            && node.args.is_empty()
            && !matches!(missed.cause, Cause::Builtin)
        {
            self.push(TypeWorkItem::Word(
                ConstPlace::Word(source.into()),
                &node.path,
            ));
        }
        Ok(())
    }

    fn constant(&self, at: ConstPlace, path: &[String]) -> Result<Option<TypeUse>, SynParserError> {
        let found = self.resolver.const_named(self.context, path)?;
        Ok(Some(TypeUse::Constant(at, found)))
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
                TypeWorkItem::Argument(source) => {
                    let found = self.visit_ordinary(resolver, source);
                    let word = match &found {
                        Ok(found) => self.push_word(resolver, source, found.as_ref()),
                        Err(_) => Ok(()),
                    };
                    word.and(found)
                }
                TypeWorkItem::Word(at, path) => self.constant(at, path),
                TypeWorkItem::Constant(at, text) => match ConstText::read(text) {
                    ConstText::Path(path) => self.constant(at, &path),
                    ConstText::Hole
                    | ConstText::Literal(_)
                    | ConstText::Other
                    | ConstText::Changing => Ok(None),
                },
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

/// Resolves the type uses of every target of a package, with one report for each tree, in the same order.
/// Programs, tests and the like can name the library.
pub fn resolve_types_of_trees(
    graph: &ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<Vec<TypeRelationReport>, SynParserError> {
    let index = GraphIndex::new(graph);
    let library = graph.library_tree(trees);
    let library = library.map(|library| TypeRelationResolver::new(&index, library, None));
    trees
        .iter()
        .map(|tree| match &library {
            Some(library) if library.tree.root() == tree.root() => library.resolve_type_relations(),
            library => {
                TypeRelationResolver::new(&index, tree, library.as_ref()).resolve_type_relations()
            }
        })
        .collect()
}

/// What the library of a package offers to others. `None` without a library.
pub fn exports_of_library(
    graph: &ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<Option<Exports>, SynParserError> {
    let Some(library) = graph.library_tree(trees) else {
        return Ok(None);
    };
    let index = GraphIndex::new(graph);
    ModuleNames::new(&index, library, None).exports().map(Some)
}
