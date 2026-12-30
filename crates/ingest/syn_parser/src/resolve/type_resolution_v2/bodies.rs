//! What the names in the code of functions, consts and statics lead to.
//!
//! The first step of `design-call-graph.md`: only what follows from names. `x.glow()` needs the type of `x`, and is listed
//! with that cause. `Lamp::new` is the one item `new` of the impls of `Lamp` without a trait, as in rustc, where these
//! come before the items of traits. With none, a trait must have it, and which one is not decided here.

use std::collections::HashMap;

use super::*;
use crate::parser::bodies::{Body, BodyOwnerId, BodyPlace, BodyUse, PathStart, UseKind, Wanted};
use crate::parser::nodes::{
    EnumNode, EnumNodeId, FunctionNodeId, InitializerId, MethodNodeId, StructNodeId, TraitNode,
    TraitNodeId, TypeAliasNodeId, TypeDefNode, UnionNodeId, VariantNodeId,
};

/// An alias of an alias, and so on. rustc refuses one that leads to itself.
const MAX_ALIASES: usize = 64;

/// Imports in code that lead to each other.
const MAX_IMPORTS: usize = 32;

/// The functions, constants and constructors of the prelude.
const PRELUDE_VALUES: [&str; 9] = [
    "Some",
    "None",
    "Ok",
    "Err",
    "drop",
    "size_of",
    "size_of_val",
    "align_of",
    "align_of_val",
];

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BodyReport {
    pub links: Vec<BodyLink>,
    pub gaps: Vec<BodyGap>,
    /// Those whose code cannot be read.
    pub unread: Vec<BodyOwnerId>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BodyLink {
    pub owner: BodyOwnerId,
    pub place: BodyPlace,
    pub kind: UseKind,
    pub target: BodyTargetId,
}

/// A name in code that has no link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyGap {
    pub owner: BodyOwnerId,
    pub place: BodyPlace,
    pub kind: UseKind,
    pub path: Vec<String>,
    pub cause: BodyCause,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyCause {
    /// The same as for a type or an import.
    Name(Cause),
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
        for node in names.graph.impls() {
            let owner = GenericParamOwnerId::from(node.id);
            let Some(site) = resolver.site(owner.into())? else {
                continue;
            };
            let end = resolver.holder_of_type(&site, names.type_node(node.self_type)?)?;
            let end = end.and_then(|end| resolver.follow(end));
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
            return Ok(match only_one(found) {
                Some(found) if !is_outside => found,
                _ => Err(self.explain(site, path)),
            });
        }
        let of = self.type_named(site, of)?;
        Ok(match of.and_then(|of| self.follow(of)) {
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
        let asked = (&one.path[..], namespace);
        let found = self.in_code(code, one.scope, end, asked, &mut Vec::new())?;
        let Some(found) = found else {
            let pattern = one.local.and_then(|local| local.pattern);
            return Ok(pattern.and_then(|number| before[number].clone()));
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

    fn report(&self) -> Result<BodyReport, SynParserError> {
        let bodies = self.names.graph.graph.bodies.par_iter();
        let reports = bodies.map(|body| {
            let mut report = BodyReport::default();
            let Some(site) = self.site_of_body(body)? else {
                return Ok(report);
            };
            if body.is_unread {
                report.unread.push(body.owner);
            }
            let mut all = Vec::with_capacity(body.uses.len());
            for one in &body.uses {
                let found = self.use_in((&site, body), one, &all)?;
                all.push(found);
            }
            for (one, found) in body.uses.iter().zip(all) {
                let (owner, place, kind) = (body.owner, one.place, one.kind);
                match found {
                    None => {}
                    Some(Ok(target)) => report.links.push(BodyLink {
                        owner,
                        place,
                        kind,
                        target,
                    }),
                    Some(Err(cause)) => report.gaps.push(BodyGap {
                        owner,
                        place,
                        kind,
                        path: one.path.clone(),
                        cause,
                    }),
                }
            }
            Ok(report)
        });
        let reports = reports.collect::<Result<Vec<_>, SynParserError>>()?;
        let mut all = BodyReport::default();
        for report in reports {
            all.links.extend(report.links);
            all.gaps.extend(report.gaps);
            all.unread.extend(report.unread);
        }
        Ok(all)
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

/// What the code of every target of a package names, with one report for each tree, in the same order.
pub fn resolve_bodies_of_trees(
    graph: &ParsedCodeGraph,
    trees: &[ModuleTree],
) -> Result<Vec<BodyReport>, SynParserError> {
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
    let reports = trees.iter().map(|tree| match &library_items {
        Some(own) if library.is_some_and(|library| library.root() == tree.root()) => own.report(),
        library_items => {
            let resolver = TypeRelationResolver::new(&index, tree, resolver);
            BodyResolver::new(&resolver, &items, library_items.as_ref())?.report()
        }
    });
    reports.collect()
}
