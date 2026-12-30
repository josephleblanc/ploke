//! What the names in the code of functions, consts and statics lead to.
//!
//! The first step of `design-call-graph.md`: only what follows from names. `x.glow()` needs the type of `x`, and is listed
//! with that cause. `Lamp::new` is the one item `new` of the impls of `Lamp` without a trait, as in rustc, where these
//! come before the items of traits. With none, a trait must have it, and which one is not decided here.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::unresolved::{PRELUDE_VALUES, outside::OutsidePath};
use super::*;
use crate::parser::bodies::{Body, BodyOwnerId, BodyPlace, BodyUse, PathStart, UseKind, Wanted};
use crate::parser::nodes::{
    EnumNode, EnumNodeId, FunctionNodeId, InitializerId, MethodNodeId, StructNodeId, TraitNode,
    TraitNodeId, TypeAliasNodeId, TypeDefNode, UnionNodeId, VariantNodeId,
};
use crate::parser::types::VisibilityKind;

/// An alias of an alias, and so on. rustc refuses one that leads to itself.
const MAX_ALIASES: usize = 64;

/// Imports in code that lead to each other.
const MAX_IMPORTS: usize = 32;

/// What the code of one owner names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyReport<'g> {
    pub owner: BodyOwnerId,
    pub links: Vec<BodyLink>,
    pub gaps: Vec<BodyGap<'g>>,
    /// Whether the code cannot be read. Then nothing is known about its names.
    pub is_unread: bool,
}

impl BodyReport<'_> {
    /// Adds what the same code means in another build. A name with a link in one of them has no gap.
    fn add_build(&mut self, other: Self) {
        self.links.extend(other.links);
        self.links.sort_unstable();
        self.links.dedup();
        self.gaps.extend(other.gaps);
        self.gaps.sort_by_key(|gap| gap.place.start);
        self.gaps.dedup_by_key(|gap| gap.place.start);
        let links = &self.links;
        self.gaps.retain(|gap| {
            let found = links.binary_search_by_key(&gap.place.start, |link| link.place.start);
            found.is_err()
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BodyLink {
    pub place: BodyPlace,
    pub kind: UseKind,
    pub target: BodyTargetId,
}

/// A name in code that has no link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyGap<'g> {
    pub place: BodyPlace,
    pub kind: UseKind,
    pub path: &'g [String],
    pub cause: BodyCause,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyCause {
    /// The same as for a type or an import.
    Name(Cause),
    /// It leads out of the package, or may do so through a glob import. These are all that it can mean, each in full, as in
    /// `outside_name`. What is there is looked up when both packages are stored.
    Outside(Vec<OutsidePath>),
    /// A call of what a value holds, such as `run()` for a parameter `run`.
    OfValue,
    /// `x.glow()`, `T::new()` or `<[u8]>::len`.
    NeedsTypes,
    /// The type has no such item of its own, so it is one of a trait.
    OfTrait,
    /// Impls for different arguments, such as `Lamp<u8>` and `Lamp<u16>`, have an item of this name.
    Several(Vec<BodyTargetId>),
    /// An item or generic parameter in the code itself. The graph has no nodes for them.
    InBody,
    /// Macro calls in code are not expanded.
    MacroCall,
}

impl BodyCause {
    /// A short name, for counting.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Name(cause) => cause.label(),
            Self::Outside(_) => "outside",
            Self::OfValue => "a value",
            Self::NeedsTypes => "needs types",
            Self::OfTrait => "of a trait",
            Self::Several(_) => "several",
            Self::InBody => "in the body",
            Self::MacroCall => "macro call",
        }
    }
}

/// What a name in code can be linked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BodyTargetId {
    Function(FunctionNodeId),
    Method(MethodNodeId),
    Const(ConstNodeId),
    AssocConst(AssocConstNodeId),
    Static(StaticNodeId),
    Struct(StructNodeId),
    Union(UnionNodeId),
    Variant(VariantNodeId),
}

impl BodyTargetId {
    pub fn kind_str(self) -> &'static str {
        match self {
            Self::Function(_) => "Function",
            Self::Method(_) => "Method",
            Self::Const(_) => "Const",
            Self::AssocConst(_) => "AssocConst",
            Self::Static(_) => "Static",
            Self::Struct(_) => "Struct",
            Self::Union(_) => "Union",
            Self::Variant(_) => "Variant",
        }
    }

    /// Whether a pattern compares with it. A name of a function is free for a pattern.
    fn is_constant(self) -> bool {
        !matches!(self, Self::Function(_) | Self::Method(_))
    }
}

impl From<BodyTargetId> for AnyNodeId {
    fn from(id: BodyTargetId) -> Self {
        match id {
            BodyTargetId::Function(id) => id.into(),
            BodyTargetId::Method(id) => id.into(),
            BodyTargetId::Const(id) => id.into(),
            BodyTargetId::AssocConst(id) => id.into(),
            BodyTargetId::Static(id) => id.into(),
            BodyTargetId::Struct(id) => id.into(),
            BodyTargetId::Union(id) => id.into(),
            BodyTargetId::Variant(id) => id.into(),
        }
    }
}

type Found = Result<BodyTargetId, BodyCause>;

/// A `pub` item of a type or trait of the library: what `Lamp::name` can mean in other packages.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    /// The type or trait, or an alias that leads to it.
    pub of: PrimaryNodeId,
    pub name: String,
    pub target: BodyTargetId,
}

/// What the code of a package names, and what it has for the code of others.
pub struct CodeReport<'g> {
    pub bodies: Vec<BodyReport<'g>>,
    /// Sorted by type and name. A name has several if impls for different arguments have it.
    pub members: Vec<Member>,
}

/// A type or trait with items of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Holder {
    Struct(StructNodeId),
    Enum(EnumNodeId),
    Union(UnionNodeId),
    Trait(TraitNodeId),
}

type Members<'a> = HashMap<&'a str, Vec<BodyTargetId>>;

/// The items that `Lamp::name` can mean, in one target.
#[derive(Default)]
struct HolderIndex<'a> {
    aliases: HashMap<TypeAliasNodeId, Result<Holder, BodyCause>>,
    /// The type in the header of each impl.
    headers: HashMap<ImplNodeId, Result<Holder, BodyCause>>,
    inherent: HashMap<Holder, Members<'a>>,
}

/// The same for all targets.
struct ItemIndex<'a> {
    enums: HashMap<EnumNodeId, &'a EnumNode>,
    traits: HashMap<TraitNodeId, &'a TraitNode>,
}

/// Where a piece of code stands.
#[derive(Clone, Copy)]
struct Site<'r> {
    /// `None` for a procedural macro, which has no parameters and no `Self`.
    context: Option<ResolutionContext>,
    module: ModuleNodeId,
    user: Place<'r>,
}

struct BodyResolver<'r, 'a> {
    names: &'r TypeRelationResolver<'a>,
    items: &'r ItemIndex<'a>,
    own: HolderIndex<'a>,
    library: Option<&'r BodyResolver<'r, 'a>>,
}

fn members_of<'n>(
    methods: &'n [MethodNode],
    consts: &'n [AssocConstNode],
) -> impl Iterator<Item = (&'n str, BodyTargetId)> {
    let methods = methods.iter();
    let methods = methods.map(|node| (&node.name[..], BodyTargetId::Method(node.id)));
    let consts = consts.iter();
    methods.chain(consts.map(|node| (&node.name[..], BodyTargetId::AssocConst(node.id))))
}

fn only_one(mut found: Vec<BodyTargetId>) -> Option<Found> {
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [] => None,
        [one] => Some(Ok(one)),
        _ => Some(Err(BodyCause::Several(found))),
    }
}

impl<'r, 'a> BodyResolver<'r, 'a> {
    fn new(
        names: &'r TypeRelationResolver<'a>,
        items: &'r ItemIndex<'a>,
        library: Option<&'r BodyResolver<'r, 'a>>,
    ) -> Result<Self, SynParserError> {
        let mut resolver = Self {
            names,
            items,
            own: HolderIndex::default(),
            library,
        };
        let mut aliases = HashMap::new();
        for node in names.graph.defined_types() {
            let TypeDefNode::TypeAlias(node) = node else {
                continue;
            };
            let owner = GenericParamOwnerId::from(node.id);
            if let Some(site) = resolver.site(owner.into())? {
                aliases.insert(node.id, (site, names.type_node(node.type_id)?));
            }
        }
        for (id, (site, ty)) in &aliases {
            let (mut site, mut ty) = (*site, *ty);
            let mut steps = 0;
            let end = loop {
                let end = resolver.holder_of_type(&site, ty)?;
                let Ok(PrimaryNodeId::TypeAlias(next)) = end else {
                    break end.map(holder);
                };
                steps += 1;
                match aliases.get(&next) {
                    Some(next) if steps < MAX_ALIASES => (site, ty) = *next,
                    // An alias of the library, seen from a test
                    _ => break Ok(None),
                }
            };
            let end = end.and_then(|end| end.ok_or(BodyCause::NeedsTypes));
            resolver.own.aliases.insert(*id, end);
        }
        let impls = names.graph.impls().par_iter();
        let headers = impls.map(|node| {
            let owner = GenericParamOwnerId::from(node.id);
            let Some(site) = resolver.site(owner.into())? else {
                return Ok(None);
            };
            let end = resolver.holder_of_type(&site, names.type_node(node.self_type)?)?;
            Ok(Some((node, end.and_then(|end| resolver.follow(end)))))
        });
        let headers = headers.collect::<Result<Vec<_>, SynParserError>>()?;
        for (node, end) in headers.into_iter().flatten() {
            if let (Ok(holder), None) = (&end, node.trait_type) {
                let own = resolver.own.inherent.entry(*holder).or_default();
                for (name, target) in members_of(&node.methods, &node.assoc_consts) {
                    own.entry(name).or_default().push(target);
                }
            }
            resolver.own.headers.insert(node.id, end);
        }
        Ok(resolver)
    }

    /// `None` if the item is not in this target.
    fn site(&self, owner: TypeResolutionScopeOwnerId) -> Result<Option<Site<'r>>, SynParserError> {
        let Some(module) = self.names.containing_module(owner.as_any()) else {
            return Ok(None);
        };
        let context = ResolutionContext {
            resolution_context_owner: owner,
            containing_module: Some(module),
        };
        Ok(Some(Site {
            context: Some(context),
            module,
            user: self.names.user(context, module),
        }))
    }

    fn site_of_body(&self, body: &Body) -> Result<Option<Site<'r>>, SynParserError> {
        let mut initializer = None;
        let owner = match body.owner {
            BodyOwnerId::Function(id) => GenericParamOwnerId::from(id).into(),
            BodyOwnerId::Method(id) => GenericParamOwnerId::from(id).into(),
            BodyOwnerId::AssocConst(id) => id.into(),
            BodyOwnerId::Const(id) => {
                initializer = Some(InitializerId::from(id));
                id.into()
            }
            BodyOwnerId::Static(id) => {
                initializer = Some(InitializerId::from(id));
                id.into()
            }
            BodyOwnerId::Macro(id) => {
                let module = self.names.containing_module(id.into());
                return Ok(module.map(|module| Site {
                    context: None,
                    module,
                    user: self.names.names.around(id.into(), module),
                }));
            }
        };
        let site = self.site(owner)?;
        Ok(site.map(|site| match initializer {
            Some(id) if body.has_block => Site {
                user: self.names.names.inside(id, site.module),
                ..site
            },
            _ => site,
        }))
    }

    fn follow(&self, item: PrimaryNodeId) -> Result<Holder, BodyCause> {
        let PrimaryNodeId::TypeAlias(id) = item else {
            return holder(item).ok_or(BodyCause::Name(Cause::OtherKind(item)));
        };
        let own = self.own.aliases.get(&id);
        match (own, self.library) {
            (Some(end), _) => end.clone(),
            (None, Some(library)) => library.follow(item),
            (None, None) => Err(BodyCause::Name(Cause::Missed(item))),
        }
    }

    /// The item that a type names, which can be an alias.
    fn holder_of_type(
        &self,
        site: &Site<'r>,
        ty: &TypeNode,
    ) -> Result<Result<PrimaryNodeId, BodyCause>, SynParserError> {
        match ty {
            TypeNode::Named(node) if node.qualifier.is_none() && !is_self(&node.path) => {
                self.type_named(site, &node.path)
            }
            TypeNode::Paren(node) => self.holder_of_type(site, self.names.type_node(node.inner)?),
            _ => Ok(Err(BodyCause::NeedsTypes)),
        }
    }

    /// The type or trait called `path`.
    fn type_named(
        &self,
        site: &Site<'r>,
        path: &[String],
    ) -> Result<Result<PrimaryNodeId, BodyCause>, SynParserError> {
        if self.starts_with_param(site, path) || path[0] == "Self" {
            return Ok(Err(BodyCause::NeedsTypes));
        }
        let Some((name, modules)) = path.split_last() else {
            return Ok(Err(BodyCause::NeedsTypes));
        };
        if self.names.is_primitive(path, site.user)? {
            return Ok(Err(BodyCause::Name(Cause::Builtin)));
        }
        if let Some(place) = self.module_named(site, modules)? {
            for binding in place.lookup(name, Namespace::Type, site.user, None)? {
                let mut items = binding.items.into_iter().filter_map(|(_, id)| id.item());
                if let Some(id) = items
                    .find(|id| holder(*id).is_some() || matches!(id, PrimaryNodeId::TypeAlias(_)))
                {
                    return Ok(Ok(id));
                }
            }
        }
        Ok(Err(self.explain(site, path)))
    }

    /// The place in which `modules` ends. An empty path is the place of the code.
    fn module_named(
        &self,
        site: &Site<'r>,
        modules: &[String],
    ) -> Result<Option<Place<'r>>, SynParserError> {
        let Some((start, mut place)) = self.names.start_of_path(modules, site.user, None)? else {
            return Ok(None);
        };
        for name in &modules[start..] {
            match self.names.resolve_module(place, name, site.user, None)? {
                Some(inner) => place = inner,
                None => return Ok(None),
            }
        }
        Ok(Some(place))
    }

    fn starts_with_param(&self, site: &Site<'_>, path: &[String]) -> bool {
        let context = site.context;
        context.is_some_and(|context| self.names.param_at_start(context, path).is_some())
    }

    fn explain(&self, site: &Site<'_>, path: &[String]) -> BodyCause {
        let cause = self.names.names.explain(site.module, path, None, |_| false);
        let is_nowhere = matches!(
            cause,
            Cause::NotFound { .. } | Cause::MaybeFromMacro { .. } | Cause::MaybeFromGlob { .. }
        );
        BodyCause::Name(match path {
            [name] if is_nowhere && PRELUDE_VALUES.contains(&&name[..]) => {
                Cause::OtherCrate("std".to_string())
            }
            _ => cause,
        })
    }

    /// Adds to `cause`, for which `path` has no link in the package, where it leads in others.
    fn may_be_outside(
        &self,
        site: &Site<'r>,
        path: &[String],
        namespace: Namespace,
        cause: BodyCause,
    ) -> Result<BodyCause, SynParserError> {
        let may_be_outside = matches!(
            cause,
            BodyCause::Name(
                Cause::OtherCrate(_) | Cause::ThroughImport(_) | Cause::MaybeFromGlob { .. }
            )
        );
        if !may_be_outside {
            return Ok(cause);
        }
        let names = &self.names.names;
        let paths = names.all_outside(site.user, path, &[namespace])?;
        Ok(match paths.is_empty() {
            true => cause,
            false => BodyCause::Outside(paths),
        })
    }

    /// What `path` means outside the scopes of the code.
    fn item_named(
        &self,
        site: &Site<'r>,
        path: &[String],
        namespace: Namespace,
    ) -> Result<Found, SynParserError> {
        if path[0] == "Self" {
            return self.through_self(site, &path[1..]);
        }
        if let (Some(context), [_], Namespace::Value) = (site.context, path, namespace)
            && let Some(id) = self.names.const_param(context, path)
        {
            return Ok(Err(BodyCause::Name(Cause::ConstParam(id))));
        }
        if path.len() > 1 && self.starts_with_param(site, path) {
            return Ok(Err(BodyCause::NeedsTypes));
        }
        let (name, of) = path.split_last().expect("a path has a name");
        if let Some(place) = self.module_named(site, of)? {
            let mut found = Vec::new();
            let mut is_outside = false;
            for binding in place.lookup(name, namespace, site.user, None)? {
                is_outside |= binding.items.is_empty();
                for (_, id) in binding.items {
                    found.extend(match id {
                        Importable::Item(id) => self.constructor(id),
                        Importable::Variant(id) => Some(BodyTargetId::Variant(id)),
                    });
                }
            }
            return match only_one(found) {
                Some(found) if !is_outside => Ok(found),
                _ => {
                    let cause = self.explain(site, path);
                    self.may_be_outside(site, path, namespace, cause).map(Err)
                }
            };
        }
        let of = match self.type_named(site, of)? {
            Ok(of) => of,
            Err(cause) => return self.may_be_outside(site, path, namespace, cause).map(Err),
        };
        Ok(match self.follow(of) {
            Ok(of) => self.member(of, name).unwrap_or(Err(BodyCause::OfTrait)),
            Err(cause) => Err(cause),
        })
    }

    /// The target for an item of a module.
    fn constructor(&self, id: PrimaryNodeId) -> Option<BodyTargetId> {
        match id {
            PrimaryNodeId::Function(id) => Some(BodyTargetId::Function(id)),
            PrimaryNodeId::Const(id) => Some(BodyTargetId::Const(id)),
            PrimaryNodeId::Static(id) => Some(BodyTargetId::Static(id)),
            PrimaryNodeId::Struct(id) => Some(BodyTargetId::Struct(id)),
            PrimaryNodeId::Union(id) => Some(BodyTargetId::Union(id)),
            PrimaryNodeId::TypeAlias(_) => match self.follow(id) {
                Ok(Holder::Struct(id)) => Some(BodyTargetId::Struct(id)),
                Ok(Holder::Union(id)) => Some(BodyTargetId::Union(id)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `name` in `of` itself, not in a trait that it has.
    fn member(&self, of: Holder, name: &str) -> Option<Found> {
        match of {
            Holder::Trait(id) => {
                let node = self.items.traits.get(&id)?;
                let members = members_of(&node.methods, &node.assoc_consts);
                let named = members.filter(|(own, _)| *own == name);
                return only_one(named.map(|(_, target)| target).collect());
            }
            Holder::Enum(id) => {
                let variants = self.items.enums.get(&id).map(|node| &node.variants);
                let mut variants = variants.into_iter().flatten();
                if let Some(node) = variants.find(|node| node.name == name) {
                    return Some(Ok(BodyTargetId::Variant(node.id)));
                }
            }
            Holder::Struct(_) | Holder::Union(_) => {}
        }
        let mut found = Vec::new();
        let mut next = Some(self);
        while let Some(resolver) = next {
            let own = resolver.own.inherent.get(&of);
            found.extend(own.and_then(|own| own.get(name)).into_iter().flatten());
            next = resolver.library;
        }
        only_one(found)
    }

    /// `Self`, or `Self::name` with the names after `Self` in `rest`.
    fn through_self(&self, site: &Site<'_>, rest: &[String]) -> Result<Found, SynParserError> {
        let owner = site.context.map(|context| context.resolution_context_owner);
        let scope = owner.and_then(|owner| self.names.self_scope(owner));
        let id = match (scope, rest) {
            (Some(SelfScopeOwnerId::Impl(id)), _) => id,
            (Some(SelfScopeOwnerId::Trait(id)), [name]) => {
                let found = self.member(Holder::Trait(id), name);
                return Ok(found.unwrap_or(Err(BodyCause::OfTrait)));
            }
            _ => return Ok(Err(BodyCause::NeedsTypes)),
        };
        let header = match self.own.headers.get(&id) {
            Some(Ok(header)) => *header,
            Some(Err(cause)) => return Ok(Err(cause.clone())),
            None => return Ok(Err(BodyCause::NeedsTypes)),
        };
        match (rest, header) {
            ([], Holder::Struct(id)) => Ok(Ok(BodyTargetId::Struct(id))),
            ([], Holder::Union(id)) => Ok(Ok(BodyTargetId::Union(id))),
            ([name], _) => {
                if let Some(found) = self.member(header, name) {
                    return Ok(found);
                }
                // The trait of this impl has it, or the code does not compile: two traits at once are an error.
                let node = self.names.impl_node(id)?;
                let members = members_of(&node.methods, &node.assoc_consts);
                let own = members.filter(|(own, _)| own == name).map(|(_, id)| id);
                if let Some(found) = only_one(own.collect()) {
                    return Ok(found);
                }
                let Some(of_trait) = node.trait_type else {
                    return Ok(Err(BodyCause::OfTrait));
                };
                let of_trait = match self.names.type_node(of_trait)? {
                    TypeNode::TraitRef(node) => self.type_named(site, &node.path)?,
                    _ => return Ok(Err(BodyCause::OfTrait)),
                };
                let found = of_trait.ok().and_then(holder);
                let found = found.and_then(|of_trait| self.member(of_trait, name));
                Ok(found.unwrap_or(Err(BodyCause::OfTrait)))
            }
            _ => Ok(Err(BodyCause::NeedsTypes)),
        }
    }

    /// What `path` means in the scope `scope` of the code. `None` if the search arrives at the scope `end`, which has the
    /// local name. `open` has the imports whose own paths are being followed.
    fn in_code(
        &self,
        (site, body): (&Site<'r>, &Body),
        scope: usize,
        end: Option<usize>,
        (path, namespace): (&[String], Namespace),
        open: &mut Vec<(usize, usize)>,
    ) -> Result<Option<Found>, SynParserError> {
        let first = &path[0][..];
        let is_name = !matches!(first, "" | "crate" | "self" | "super");
        let mut may_be_outside = false;
        let mut next = Some(scope);
        while let Some(scope) = next.filter(|_| is_name) {
            if end == Some(scope) {
                return Ok(None);
            }
            let own = &body.scopes[scope];
            next = own.around;
            if first == "Self" {
                if own.has_self {
                    return Ok(Some(Err(BodyCause::InBody)));
                }
                continue;
            }
            if own.params.iter().any(|param| param == first) {
                return Ok(Some(Err(match path.len() {
                    1 => BodyCause::InBody,
                    _ => BodyCause::NeedsTypes,
                })));
            }
            let is_type = path.len() > 1 || namespace == Namespace::Type;
            let has_name = |names: &crate::parser::bodies::ItemNames| match is_type {
                true => names.types,
                false => names.values,
            };
            if own
                .items
                .iter()
                .any(|(name, names)| name == first && has_name(names))
            {
                return Ok(Some(Err(BodyCause::InBody)));
            }
            // Names that are written out come before those of `*`.
            for is_glob in [false, true] {
                for (number, import) in own.imports.iter().enumerate() {
                    let rest = match &import.name {
                        Some(name) if !is_glob && name == first => &path[1..],
                        None if is_glob => path,
                        _ => continue,
                    };
                    if open.contains(&(scope, number)) || open.len() > MAX_IMPORTS {
                        continue;
                    }
                    open.push((scope, number));
                    let full = [&import.path[..], rest].concat();
                    let asked = (&full[..], namespace);
                    let found = self.in_code((site, body), scope, None, asked, open)?;
                    open.pop();
                    match found {
                        // The import has the name for something else, such as a module.
                        None
                        | Some(Err(BodyCause::Name(
                            Cause::NotFound { .. } | Cause::OtherKind(_) | Cause::Missed(_),
                        ))) => {}
                        // An item of a trait has no name of its own
                        Some(Err(BodyCause::OfTrait)) if is_glob => {}
                        Some(Err(_)) if is_glob => may_be_outside = true,
                        found => return Ok(found),
                    }
                }
            }
        }
        if may_be_outside {
            let module = site.module;
            return Ok(Some(Err(BodyCause::Name(Cause::MaybeFromGlob { module }))));
        }
        self.item_named(site, path, namespace).map(Some)
    }

    /// `None` if a local name is meant. `before` has the results for the uses before this one.
    fn use_in(
        &self,
        code: (&Site<'r>, &Body),
        one: &BodyUse,
        before: &[Option<Found>],
    ) -> Result<Option<Found>, SynParserError> {
        match (one.kind, one.start) {
            (UseKind::MacroCall, _) => return Ok(Some(Err(BodyCause::MacroCall))),
            (_, PathStart::OfValue) => return Ok(Some(Err(BodyCause::OfValue))),
            (UseKind::MethodCall, _) | (_, PathStart::OfType) => {
                return Ok(Some(Err(BodyCause::NeedsTypes)));
            }
            (_, PathStart::Names | PathStart::OfTrait) => {}
        }
        let namespace = match one.wanted {
            Wanted::Type => Namespace::Type,
            Wanted::Value | Wanted::Constant => Namespace::Value,
        };
        let end = one.local.map(|local| local.scope);
        let asked = (code.1.path(one), namespace);
        let found = self.in_code(code, one.scope, end, asked, &mut Vec::new())?;
        let Some(found) = found else {
            let pattern = one.local.and_then(|local| local.pattern);
            let constant = pattern.and_then(|number| before[number].clone());
            let of_value = (one.kind == UseKind::Call).then_some(Err(BodyCause::OfValue));
            return Ok(constant.or(of_value));
        };
        let makes_name = one.wanted == Wanted::Constant
            && match &found {
                Ok(target) => !target.is_constant(),
                Err(BodyCause::Name(cause)) => matches!(
                    cause,
                    Cause::NotFound { .. } | Cause::OtherKind(_) | Cause::Builtin
                ),
                Err(_) => false,
            };
        Ok((!makes_name).then_some(found))
    }

    /// What `member` finds, of all types and traits. As in rustc, an item that others cannot see is as if it were not there.
    fn members(&self) -> Vec<Member> {
        let mut own: HashMap<Holder, Vec<(&str, BodyTargetId)>> = HashMap::new();
        for node in self.items.traits.values() {
            let members = members_of(&node.methods, &node.assoc_consts);
            own.insert(Holder::Trait(node.id), members.collect());
        }
        for node in self.items.enums.values() {
            let variants = node.variants.iter();
            let variants = variants.map(|node| (&node.name[..], BodyTargetId::Variant(node.id)));
            own.insert(Holder::Enum(node.id), variants.collect());
        }
        for node in self.names.graph.impls() {
            let (Some(Ok(holder)), None) = (self.own.headers.get(&node.id), node.trait_type) else {
                continue;
            };
            let methods = node.methods.iter();
            let methods = methods.filter(|node| node.visibility == VisibilityKind::Public);
            let methods = methods.map(|node| (&node.name[..], BodyTargetId::Method(node.id)));
            let consts = node.assoc_consts.iter();
            let consts = consts.filter(|node| node.visibility == VisibilityKind::Public);
            let consts = consts.map(|node| (&node.name[..], BodyTargetId::AssocConst(node.id)));
            own.entry(*holder)
                .or_default()
                .extend(methods.chain(consts));
        }
        // A variant hides an item of the same name
        for (holder, members) in &mut own {
            if let Holder::Enum(_) = holder {
                let is_variant = |id: &BodyTargetId| matches!(id, BodyTargetId::Variant(_));
                let variants = members.iter().filter(|(_, id)| is_variant(id));
                let variants: HashSet<_> = variants.map(|(name, _)| *name).collect();
                members.retain(|(name, id)| is_variant(id) || !variants.contains(name));
            }
        }
        let aliases = self.own.aliases.iter();
        let aliases = aliases.filter_map(|(id, end)| Some(((*id).into(), *end.as_ref().ok()?)));
        let holders = own.keys().map(|holder| ((*holder).into(), *holder));
        let mut members = Vec::new();
        for (of, holder) in aliases.chain(holders) {
            let own = own.get(&holder).into_iter().flatten();
            members.extend(own.map(|(name, target)| Member {
                of,
                name: name.to_string(),
                target: *target,
            }));
        }
        members.sort_unstable();
        members
    }

    /// One report for each of `bodies`, in the same order. `None` for code that is not in this target.
    fn report<'g>(
        &self,
        bodies: &'g [Arc<Body>],
    ) -> Result<Vec<Option<BodyReport<'g>>>, SynParserError> {
        let reports = bodies.par_iter().map(|body| {
            let Some(site) = self.site_of_body(body)? else {
                return Ok(None);
            };
            let mut report = BodyReport {
                owner: body.owner,
                links: Vec::new(),
                gaps: Vec::new(),
                is_unread: body.is_unread,
            };
            let mut all = Vec::with_capacity(body.uses.len());
            for one in &body.uses {
                let found = self.use_in((&site, body), one, &all)?;
                all.push(found);
            }
            for (one, found) in body.uses.iter().zip(all) {
                let (place, kind) = (one.place, one.kind);
                match found {
                    None => {}
                    Some(Ok(target)) => report.links.push(BodyLink {
                        place,
                        kind,
                        target,
                    }),
                    Some(Err(cause)) => report.gaps.push(BodyGap {
                        place,
                        kind,
                        path: body.path(one),
                        cause,
                    }),
                }
            }
            Ok(Some(report))
        });
        reports.collect()
    }
}

impl From<Holder> for PrimaryNodeId {
    fn from(id: Holder) -> Self {
        match id {
            Holder::Struct(id) => id.into(),
            Holder::Enum(id) => id.into(),
            Holder::Union(id) => id.into(),
            Holder::Trait(id) => id.into(),
        }
    }
}

fn holder(id: PrimaryNodeId) -> Option<Holder> {
    Some(match id {
        PrimaryNodeId::Struct(id) => Holder::Struct(id),
        PrimaryNodeId::Enum(id) => Holder::Enum(id),
        PrimaryNodeId::Union(id) => Holder::Union(id),
        PrimaryNodeId::Trait(id) => Holder::Trait(id),
        _ => return None,
    })
}

/// As [`resolve_types_of_trees`], and what the code names, over all targets together. Both need the same tables of names.
pub fn resolve_types_and_bodies<'g>(
    graph: &'g ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<(Vec<TypeRelationReport>, CodeReport<'g>), SynParserError> {
    let index = GraphIndex::new(graph);
    let mut items = ItemIndex {
        enums: HashMap::new(),
        traits: graph.traits().iter().map(|node| (node.id, node)).collect(),
    };
    for node in graph.defined_types() {
        if let TypeDefNode::Enum(node) = node {
            items.enums.insert(node.id, node);
        }
    }
    let library = graph.library_tree(trees);
    let resolver = library.map(|library| TypeRelationResolver::new(&index, library, None));
    let resolver = resolver.as_ref();
    let library_items = resolver.map(|resolver| BodyResolver::new(resolver, &items, None));
    let library_items = library_items.transpose()?;
    let bodies = &graph.graph.bodies;
    let mut types = Vec::with_capacity(trees.len());
    let mut all: Vec<Option<BodyReport>> = vec![None; bodies.len()];
    for tree in trees {
        let other;
        let (names, found) = match &library_items {
            Some(own) if library.is_some_and(|library| library.root() == tree.root()) => {
                (own.names, own.report(bodies)?)
            }
            library_items => {
                other = TypeRelationResolver::new(&index, tree, resolver);
                let own = BodyResolver::new(&other, &items, library_items.as_ref())?;
                (&other, own.report(bodies)?)
            }
        };
        types.push(names.resolve_type_relations()?);
        for (known, found) in all.iter_mut().zip(found) {
            match (known, found) {
                (Some(known), Some(found)) => known.add_build(found),
                (known, Some(found)) => *known = Some(found),
                (_, None) => {}
            }
        }
    }
    let code = CodeReport {
        bodies: all.into_iter().flatten().collect(),
        members: library_items.map_or_else(Vec::new, |library| library.members()),
    };
    Ok((types, code))
}
