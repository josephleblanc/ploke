//! From the source of the standard library, as the parser read it, to [`Known`].
//!
//! The packages are taken like members of a workspace, so that names, types and bounds are read by the same code as for any
//! package. Then each ID of a node is replaced by the place of the item in the record.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
};

use super::{
    super::{
        ImplDef, ImplKey, Impls, Member, OutsideLinks, def_id,
        lower::{Asks, Place, internal, params_of, predicates_of},
        solve::swap,
        ty::{
            Arg, AssocOf, Const, Doubt, Goal, OpaqueId, OpenId, ParamKey, StdId, TraitKey,
            TraitRef, Ty, TypeKey,
        },
    },
    AssocType, Code, Field, Home, Index, Items, Known, KnownConst, KnownFn, KnownTrait, KnownType,
    Param,
    names::{Named, Shelf},
    tree::{NamedItem, Tree},
};
use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        graph::GraphAccess,
        nodes::{
            AnyNodeId, AssocConstNode, Attribute, ConstNodeId, FieldNode, FnHeader, FunctionNode,
            FunctionNodeId, GenericParamNodeId, GraphNode, MethodNode, ModuleNodeId,
            OrdinaryTypeDefId, OrdinaryTypeUseId, ParamData, PrimaryNodeId, StaticNodeId,
            TraitNode, TraitNodeId, TypeDefNode, VariantNodeId,
        },
        type_nodes::TypeNode,
        types::{GenericParamKind, GenericParamNode, VisibilityKind, WherePredicate},
    },
    resolve::{module_tree::ModuleTree, unresolved::BUILTIN_TYPES},
};

type Made<T> = Result<T, SynParserError>;

/// A package that is read, with its module trees.
pub type Source<'a> = (&'a ParsedCodeGraph, &'a [ModuleTree]);

/// Makes the record of `sources`, each of which can use those before it. The last one is `std`.
pub(super) fn record_of(sources: &[Source<'_>]) -> Made<Known> {
    let mut members = Vec::new();
    for (graph, trees) in sources {
        members.push(Member::read(graph, trees, OutsideLinks::default())?);
    }
    let exports = members.iter().map(|member| member.exports.clone());
    let exports: Option<Vec<_>> = exports.collect();
    let exports = exports.ok_or_else(|| internal("a package without a library"))?;
    let types = sources.iter().flat_map(|(graph, _)| graph.defined_types());
    let enums = types.filter_map(|node| match node {
        TypeDefNode::Enum(node) => Some(node),
        _ => None,
    });
    let shelf = Shelf::new(&exports, enums);
    for member in &mut members {
        member.links = shelf.links_of(member);
    }
    let (last, others) = members.split_last().ok_or_else(|| internal("no package"))?;
    let library = last.library.ok_or_else(|| internal("no library"))?;
    let others: Vec<_> = others.iter().collect();
    // Not `impls`: these are the sources of the release that the record is for, whatever built the folder that they are in.
    let impls = last.impls_among(&others, super::known())?;
    let impls = impls
        .into_iter()
        .nth(library)
        .ok_or_else(|| internal("no library"))?;
    Maker::new(&impls, sources, &shelf)?.make()
}

/// The place of each item in the record.
#[derive(Default)]
struct Numbers {
    types: HashMap<OrdinaryTypeDefId, StdId>,
    traits: HashMap<TraitNodeId, StdId>,
    variants: HashMap<VariantNodeId, (StdId, u32)>,
    functions: HashMap<FunctionNodeId, u32>,
    consts: HashMap<ConstNodeId, u32>,
    statics: HashMap<StaticNodeId, u32>,
}

impl Numbers {
    fn of_sources(sources: &[Source<'_>]) -> Self {
        let mut numbers = Self::default();
        let mut values = 0;
        for (graph, _) in sources {
            for node in graph.defined_types() {
                let id = StdId(numbers.types.len() as u32);
                numbers.types.insert(def_id(node), id);
                if let TypeDefNode::Enum(node) = node {
                    let variants = node.variants.iter().zip(0..);
                    let variants = variants.map(|(own, at)| (own.id, (id, at)));
                    numbers.variants.extend(variants);
                }
            }
            for node in graph.traits() {
                let id = StdId(numbers.traits.len() as u32);
                numbers.traits.insert(node.id, id);
            }
            for node in graph.functions() {
                let at = numbers.functions.len() as u32;
                numbers.functions.insert(node.id, at);
            }
            for node in graph.consts() {
                numbers.consts.insert(node.id, values);
                values += 1;
            }
            for node in graph.statics() {
                numbers.statics.insert(node.id, values);
                values += 1;
            }
        }
        numbers
    }

    /// `None` for an item that the record does not have.
    fn of(&self, named: Named) -> Option<NamedItem> {
        Some(match named {
            Named::Macro(_) => NamedItem::Macro,
            Named::Variant(id) => {
                let (of, at) = *self.variants.get(&id)?;
                NamedItem::Constructor(of, Some(at))
            }
            Named::Value(id) => match id {
                PrimaryNodeId::Function(id) => NamedItem::Function(*self.functions.get(&id)?),
                PrimaryNodeId::Const(id) => NamedItem::Value(*self.consts.get(&id)?),
                PrimaryNodeId::Static(id) => NamedItem::Value(*self.statics.get(&id)?),
                PrimaryNodeId::Struct(id) => {
                    NamedItem::Constructor(*self.types.get(&id.into())?, None)
                }
                _ => return None,
            },
            Named::Type(id) => match id {
                PrimaryNodeId::Trait(id) => NamedItem::Trait(*self.traits.get(&id)?),
                PrimaryNodeId::Struct(id) => NamedItem::Type(*self.types.get(&id.into())?),
                PrimaryNodeId::Enum(id) => NamedItem::Type(*self.types.get(&id.into())?),
                PrimaryNodeId::Union(id) => NamedItem::Type(*self.types.get(&id.into())?),
                PrimaryNodeId::TypeAlias(id) => NamedItem::Type(*self.types.get(&id.into())?),
                _ => return None,
            },
        })
    }
}

/// For a const, a static or a const of a trait or impl: three nodes with the same fields.
macro_rules! constant {
    ($maker:expr, $node:expr, $place:expr) => {
        KnownConst {
            name: $node.name.clone(),
            ty: $maker.written($node.type_id, $place)?,
            feature: feature_of(&$node.attributes)?,
            is_public: $node.visibility == VisibilityKind::Public,
            has_value: $node.value.is_some(),
        }
    };
}

/// The same for a function and a method.
macro_rules! written {
    ($node:expr) => {
        Written {
            id: $node.id.into(),
            name: &$node.name,
            params: &$node.generic_params,
            predicates: &$node.where_predicates,
            header: &$node.header,
            parameters: &$node.parameters,
            output: $node.return_type,
            attributes: &$node.attributes,
            is_public: $node.visibility == VisibilityKind::Public,
            has_body: $node.body.is_some(),
        }
    };
}

struct Maker<'i, 'a> {
    impls: &'i Impls<'a>,
    sources: &'i [Source<'a>],
    shelf: &'i Shelf<'i>,
    /// The traits that the language itself names, by their place in the hand-written table.
    of_language: HashMap<StdId, StdId>,
    numbers: Numbers,
    params: RefCell<HashMap<GenericParamNodeId, u32>>,
    /// The number of parameters by now, with those that are written `impl Shape`.
    params_len: Cell<u32>,
    opaque: RefCell<HashMap<OpaqueId, u32>>,
    open: RefCell<BTreeMap<String, usize>>,
}

impl<'i, 'a> Maker<'i, 'a> {
    fn new(impls: &'i Impls<'a>, sources: &'i [Source<'a>], shelf: &'i Shelf<'i>) -> Made<Self> {
        let mut maker = Self {
            impls,
            sources,
            shelf,
            numbers: Numbers::of_sources(sources),
            of_language: HashMap::new(),
            params: RefCell::default(),
            params_len: Cell::default(),
            opaque: RefCell::default(),
            open: RefCell::default(),
        };
        let known = impls.links.known;
        for path in ["marker::Sized", "future::Future"] {
            let full: Vec<_> = format!("std::{path}")
                .split("::")
                .map(str::to_string)
                .collect();
            let own = shelf.at(&full).into_iter().find_map(|named| match named {
                Named::Type(PrimaryNodeId::Trait(id)) => maker.numbers.traits.get(&id).copied(),
                _ => None,
            });
            let own = own.ok_or_else(|| internal(format!("no trait `{path}` in the source")))?;
            maker.of_language.insert(known.trait_named(path), own);
        }
        Ok(maker)
    }

    fn make(self) -> Made<Known> {
        let (tree, paths) = self.tree()?;
        let mut known = Known {
            tree,
            ..Known::default()
        };
        for (graph, _) in self.sources {
            for node in graph.defined_types() {
                let named = paths.of(node.any_id())?;
                known.types.push(self.type_def(node, named)?);
            }
            for node in graph.traits() {
                let named = paths.of(node.id.into())?;
                known.traits.push(self.trait_def(node, named)?);
            }
            for node in graph.functions() {
                let (home, path) = paths.of(node.id.into())?;
                let function = self.free_function(node)?;
                known.functions.push((home, path, function));
            }
            let place = Place::of(&[], &[]);
            for node in graph.consts() {
                let (home, path) = paths.of(node.id.into())?;
                known
                    .consts
                    .push((home, path, constant!(self, node, &place)));
            }
            for node in graph.statics() {
                let (home, path) = paths.of(node.id.into())?;
                known
                    .consts
                    .push((home, path, constant!(self, node, &place)));
            }
        }
        for def in &self.impls.own {
            let ImplKey::Own(id) = def.key else {
                continue;
            };
            let node = self.impls.links.impl_nodes[&id];
            let place = self.impls.links.in_impl(node)?;
            let mut items = Items::default();
            for own in &node.methods {
                items.methods.push(self.method(own, &place)?);
            }
            for own in &node.assoc_consts {
                items.consts.push(self.constant(own, &place)?);
            }
            known.items.push(items);
            known
                .impls
                .push(self.impl_def(def, known.impls.len() as u32)?);
        }
        for (of, at) in known.types.iter().zip(0..) {
            if let Home::Public(_) = of.home {
                known.type_paths.insert(of.path.clone(), StdId(at));
            }
        }
        for (of, at) in known.traits.iter().zip(0..) {
            if let Home::Public(_) = of.home {
                known.trait_paths.insert(of.path.clone(), StdId(at));
            }
        }
        for edition in ["2015", "2018", "2021", "2024"] {
            let path = ["std", "prelude", &format!("rust_{edition}")].map(str::to_string);
            if known.tree.inside(&path).is_none() {
                return Err(internal(format!("no `{}` in the source", path.join("::"))));
            }
        }
        known.is_whole = true;
        known.index = Index::of(&known.impls, known.traits.len());
        known.params = self.param_names()?.into();
        known.open = self.open.into_inner();
        Ok(known)
    }

    // ---- Keys ----

    fn trait_key(&self, key: &TraitKey) -> Made<TraitKey> {
        Ok(match key {
            TraitKey::Own(id) => TraitKey::Std(self.numbers.traits[id]),
            TraitKey::Std(id) => match self.of_language.get(id) {
                Some(id) => TraitKey::Std(*id),
                None => {
                    let path = &self.impls.links.known.trait_of(*id).path;
                    return Err(internal(&format!("the source has no trait `{path}`")));
                }
            },
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => {
                self.note(self.impls.reason(&Doubt::ForeignTrait(key.clone())));
                match key {
                    TraitKey::Unnamed(_) => TraitKey::Unnamed(None),
                    key => key.clone(),
                }
            }
        })
    }

    fn param_key(&self, key: &ParamKey) -> Made<ParamKey> {
        Ok(match key {
            ParamKey::Own(id) => {
                let mut params = self.params.borrow_mut();
                ParamKey::Std(*params.entry(*id).or_insert_with(|| self.new_param()))
            }
            ParamKey::SelfOf(key) => ParamKey::SelfOf(Box::new(self.trait_key(key)?)),
            ParamKey::Object => ParamKey::Object,
            ParamKey::Std(_) => return Err(internal("a parameter of the hand-written table")),
        })
    }

    fn new_param(&self) -> u32 {
        self.params_len.replace(self.params_len.get() + 1)
    }

    /// Those without a name of their own are called `impl`.
    fn param_names(&self) -> Made<Vec<String>> {
        let params = self.params.borrow();
        let mut names = vec!["impl".to_string(); self.params_len.get() as usize];
        for (graph, _) in self.sources {
            let types = graph.defined_types().iter().flat_map(params_of);
            let traits = graph.traits().iter();
            let traits = traits.flat_map(|node| {
                let methods = node.methods.iter().flat_map(|own| &own.generic_params);
                node.generic_params.iter().chain(methods)
            });
            let impls = graph.impls().iter();
            let impls = impls.flat_map(|node| {
                let methods = node.methods.iter().flat_map(|own| &own.generic_params);
                node.generic_params.iter().chain(methods)
            });
            let functions = graph.functions().iter();
            let functions = functions.flat_map(|node| &node.generic_params);
            for param in types.chain(traits).chain(impls).chain(functions) {
                let (GenericParamKind::Type { name, .. }
                | GenericParamKind::Lifetime { name, .. }
                | GenericParamKind::Const { name, .. }) = &param.kind;
                if let Some(at) = params.get(&param.id) {
                    names[*at as usize] = name.clone();
                }
            }
        }
        Ok(names)
    }

    /// `ty` of an input, with a parameter for each `impl Shape` in it, as rustc takes it.
    fn with_params(&self, ty: &Ty, params: &mut Vec<Param>, asks: &mut Vec<Goal>) -> Ty {
        let mut found = Vec::new();
        ty.any(&mut |part| {
            if let Ty::Opaque(_, goals) = part
                && !goals.is_empty()
            {
                found.push((part.clone(), goals.clone()));
            }
            false
        });
        let mut ty = ty.clone();
        for (whole, goals) in found {
            let Ty::Opaque(id, _) = whole else {
                continue;
            };
            let key = ParamKey::Std(self.new_param());
            let new = Ty::Param(key.clone());
            // The bounds are about the type without its bounds.
            let own = Ty::Opaque(id, Vec::new());
            let put = |ty: &Ty| swap(ty, &own, &new);
            asks.extend(goals.iter().map(|goal| goal.each(&put)));
            ty = swap(&ty, &whole, &new);
            params.push(Param {
                key,
                is_const: false,
                default: None,
            });
        }
        ty
    }

    /// Counts what stays open, by what it is.
    fn note(&self, what: String) {
        *self.open.borrow_mut().entry(what).or_default() += 1;
    }

    fn open(&self, id: Option<OpenId>) -> Ty {
        self.note(self.impls.reason(&Doubt::Type(id)));
        Ty::Open(None)
    }

    fn ty(&self, ty: &Ty) -> Made<Ty> {
        let boxed = |ty: &Ty| self.ty(ty).map(Box::new);
        let types = |types: &[Ty]| types.iter().map(|ty| self.ty(ty)).collect::<Made<Vec<_>>>();
        Ok(match ty {
            Ty::Item(TypeKey::Own(id), args) => {
                Ty::Item(TypeKey::Std(self.numbers.types[id]), self.args(args)?)
            }
            Ty::Item(TypeKey::Std(id), _) => {
                let path = &self.impls.links.known.type_of(*id).path;
                return Err(internal(&format!("the source has no type `{path}`")));
            }
            Ty::Param(key) => Ty::Param(self.param_key(key)?),
            Ty::Outside { path, args, .. } => {
                self.note(format!("type {}", path.join("::")));
                Ty::Outside {
                    path: path.clone(),
                    args: self.args(args)?,
                }
            }
            Ty::Reference(is_mutable, inner) => Ty::Reference(*is_mutable, boxed(inner)?),
            Ty::Pointer(is_mutable, inner) => Ty::Pointer(*is_mutable, boxed(inner)?),
            Ty::Slice(inner) => Ty::Slice(boxed(inner)?),
            Ty::Array(inner, length) => Ty::Array(boxed(inner)?, self.value(length)?),
            Ty::Tuple(parts) => Ty::Tuple(types(parts)?),
            Ty::Function {
                parameters,
                output,
                is_unsafe,
                is_variadic,
                abi,
            } => Ty::Function {
                parameters: types(parameters)?,
                output: boxed(output)?,
                is_unsafe: *is_unsafe,
                is_variadic: *is_variadic,
                abi: abi.clone(),
            },
            Ty::Object(goals) => Ty::Object(self.goals(goals)?),
            Ty::Opaque(id, goals) => Ty::Opaque(self.opaque(*id), self.goals(goals)?),
            Ty::Assoc(of) => Ty::Assoc(Box::new(self.assoc(of)?)),
            Ty::Open(id) => self.open(*id),
            Ty::Builtin(_) | Ty::Never => ty.clone(),
            Ty::Var(_) => return Err(internal("a type of a question in the source")),
        })
    }

    fn opaque(&self, id: OpaqueId) -> OpaqueId {
        let mut opaque = self.opaque.borrow_mut();
        let next = opaque.len() as u32;
        OpaqueId::Std(*opaque.entry(id).or_insert(next))
    }

    fn value(&self, value: &Const) -> Made<Const> {
        Ok(match value {
            Const::Param(key) => Const::Param(self.param_key(key)?),
            Const::Written(_) => value.clone(),
            Const::Var(_) => return Err(internal("a constant of a question in the source")),
        })
    }

    fn args(&self, args: &[Arg]) -> Made<Vec<Arg>> {
        let args = args.iter().map(|arg| {
            Ok(match arg {
                Arg::Type(ty) => Arg::Type(self.ty(ty)?),
                Arg::Const(value) => Arg::Const(self.value(value)?),
            })
        });
        args.collect()
    }

    fn trait_ref(&self, of: &TraitRef) -> Made<TraitRef> {
        Ok(TraitRef {
            key: self.trait_key(&of.key)?,
            args: self.args(&of.args)?,
        })
    }

    fn assoc(&self, of: &AssocOf) -> Made<AssocOf> {
        Ok(AssocOf {
            subject: self.ty(&of.subject)?,
            of_trait: self.trait_ref(&of.of_trait)?,
            name: of.name.clone(),
        })
    }

    fn goals(&self, goals: &[Goal]) -> Made<Vec<Goal>> {
        let goals = goals.iter().map(|goal| {
            Ok(match goal {
                Goal::Has(ty, of) => Goal::Has(self.ty(ty)?, self.trait_ref(of)?),
                Goal::Equal(of, ty) => Goal::Equal(self.assoc(of)?, self.ty(ty)?),
                Goal::Unknown(doubt) => {
                    self.note(format!("bound: {}", self.impls.reason(doubt)));
                    Goal::Unknown(Doubt::Type(None))
                }
            })
        });
        goals.collect()
    }

    // ---- Items ----

    fn params(&self, params: &'a [GenericParamNode], place: &Place<'a>) -> Made<Vec<Param>> {
        let mut made = Vec::new();
        for param in params {
            let (is_const, default) = match &param.kind {
                GenericParamKind::Lifetime { .. } => continue,
                GenericParamKind::Type { default, .. } => {
                    let default = default.map(|id| self.written(id, place).map(Arg::Type));
                    (false, default.transpose()?)
                }
                GenericParamKind::Const { default, .. } => {
                    let default = default.clone().map(|text| Arg::Const(Const::Written(text)));
                    (true, default)
                }
            };
            made.push(Param {
                key: self.param_key(&ParamKey::Own(param.id))?,
                is_const,
                default,
            });
        }
        Ok(made)
    }

    fn written(&self, id: OrdinaryTypeUseId, place: &Place<'a>) -> Made<Ty> {
        self.ty(&self.impls.links.lower(id, place)?)
    }

    fn asks(
        &self,
        params: &'a [GenericParamNode],
        predicates: &'a [WherePredicate],
        place: &Place<'a>,
    ) -> Made<Vec<Goal>> {
        let asks = Asks { params, predicates };
        self.goals(&self.impls.links.asked_by(&asks, place)?)
    }

    /// `u32` for a field of the type `pattern_type!(u32 is 1..)`. Such a type is `Sized`, `Send` and so on as the one in
    /// it, and all else that has one is private.
    fn with_pattern(&self, id: OrdinaryTypeUseId, place: &Place<'a>) -> Made<Option<Ty>> {
        let TypeNode::Macro(node) = self.impls.links.node(id)? else {
            return Ok(None);
        };
        if node.name.rsplit("::").next().map(str::trim) != Some("pattern_type") {
            return Ok(None);
        }
        let in_params = |name: &syn::Ident| {
            let params = place.asks.iter().flat_map(|asks| asks.params);
            let mut params = params.filter(|param| param.kind.name() == Some(&name.to_string()));
            params.next().map(|param| ParamKey::Own(param.id))
        };
        let named = |ty: &syn::Type| {
            let syn::Type::Path(path) = ty else {
                return None;
            };
            let name = path.path.get_ident()?;
            let mut builtin = BUILTIN_TYPES.into_iter();
            let builtin = builtin.find(|own| name == own).map(Ty::Builtin);
            in_params(name).map(Ty::Param).or(builtin)
        };
        let written = node.tokens.split_once(" is ").map(|(ty, _)| ty);
        let base = match written.and_then(|text| syn::parse_str(text).ok()) {
            Some(syn::Type::Ptr(ty)) => {
                named(&ty.elem).map(|inner| Ty::Pointer(ty.mutability.is_some(), Box::new(inner)))
            }
            Some(ty) => named(&ty),
            None => None,
        };
        let base = base.ok_or_else(|| internal(format!("`pattern_type!({})`", node.tokens)))?;
        self.ty(&base).map(Some)
    }

    fn fields(
        &self,
        fields: &[FieldNode],
        variant: Option<u32>,
        place: &Place<'a>,
    ) -> Made<Vec<Field>> {
        let fields = fields.iter().map(|field| {
            Ok(Field {
                variant,
                name: field.name.clone(),
                ty: match self.with_pattern(field.type_id, place)? {
                    Some(ty) => ty,
                    None => self.written(field.type_id, place)?,
                },
                is_public: field.visibility == VisibilityKind::Public,
            })
        });
        fields.collect()
    }

    fn type_def(&self, node: &'a TypeDefNode, (home, path): (Home, String)) -> Made<KnownType> {
        let id = def_id(node);
        let place = self.impls.links.in_def(id)?;
        let params = params_of(node);
        let (mut alias, mut fields, mut variants) = (None, Vec::new(), Vec::new());
        match node {
            TypeDefNode::Struct(node) => fields = self.fields(&node.fields, None, &place)?,
            TypeDefNode::Union(node) => fields = self.fields(&node.fields, None, &place)?,
            TypeDefNode::Enum(node) => {
                for (own, at) in node.variants.iter().zip(0..) {
                    variants.push(own.name.clone());
                    fields.extend(self.fields(&own.fields, Some(at), &place)?);
                }
            }
            TypeDefNode::TypeAlias(node) => alias = Some(self.written(node.type_id, &place)?),
        }
        Ok(KnownType {
            key: self.numbers.types[&id],
            path,
            home,
            params: self.params(params, &place)?,
            asks: self.asks(params, predicates_of(node), &place)?,
            alias,
            fields,
            variants,
            is_union: matches!(node, TypeDefNode::Union(_)),
            is_partial: false,
        })
    }

    fn trait_def(&self, node: &'a TraitNode, (home, path): (Home, String)) -> Made<KnownTrait> {
        let links = &self.impls.links;
        let place = links.in_trait(node.id)?;
        let (Some(own), Some(of_trait)) = (&place.self_type, &place.of_trait) else {
            return Err(internal("a trait has a `Self`"));
        };
        let mut assoc = HashMap::new();
        for given in &node.assoc_types {
            let default = given.type_id.map(|id| self.written(id, &place));
            let bounds = links.bounds_of_assoc(node.id, &given.name)?;
            assoc.insert(
                given.name.clone(),
                AssocType {
                    bounds: self.goals(&bounds)?,
                    default: default.transpose()?,
                },
            );
        }
        let methods = node.methods.iter().map(|own| self.method(own, &place));
        let consts = node
            .assoc_consts
            .iter()
            .map(|own| self.constant(own, &place));
        Ok(KnownTrait {
            path,
            home,
            params: self.params(&node.generic_params, &place)?,
            above: self.goals(&links.supertraits(of_trait, own)?)?,
            methods: methods.collect::<Made<_>>()?,
            consts: consts.collect::<Made<_>>()?,
            assoc,
            hidden_for: hidden_for(&node.attributes)?,
            is_auto: node.is_auto,
            is_partial: false,
            is_open: is_open(node),
        })
    }

    fn impl_def(&self, def: &ImplDef, at: u32) -> Made<ImplDef> {
        let assoc = def.assoc.iter();
        let assoc = assoc.map(|(name, ty)| Ok((name.clone(), self.ty(ty)?)));
        let of_trait = def.of_trait.as_ref().map(|of| self.trait_ref(of));
        Ok(ImplDef {
            key: ImplKey::Std(at),
            params: self.args(&def.params)?,
            self_type: self.ty(&def.self_type)?,
            of_trait: of_trait.transpose()?,
            is_negative: def.is_negative,
            asks: self.goals(&def.asks)?,
            assoc: assoc.collect::<Made<_>>()?,
        })
    }

    fn method(&self, node: &'a MethodNode, around: &Place<'a>) -> Made<KnownFn> {
        let place = around.with(&node.generic_params, &node.where_predicates);
        self.function(&written!(node), &place)
    }

    fn free_function(&self, node: &'a FunctionNode) -> Made<KnownFn> {
        let place = Place::of(&node.generic_params, &node.where_predicates);
        self.function(&written!(node), &place)
    }

    fn function(&self, node: &Written<'a>, place: &Place<'a>) -> Made<KnownFn> {
        let is_async = node.header.is_async;
        let output = self
            .impls
            .output_of(node.id, place, node.output, is_async)?;
        let (own, others): (Vec<_>, Vec<_>) =
            node.parameters.iter().partition(|param| param.is_self);
        let types = |params: Vec<&ParamData>| {
            let types = params
                .into_iter()
                .map(|param| self.written(param.type_id, place));
            types.collect::<Made<Vec<_>>>()
        };
        let mut params = self.params(node.params, place)?;
        let mut asks = self.asks(node.params, node.predicates, place)?;
        let inputs = types(others)?;
        let inputs = inputs
            .iter()
            .map(|ty| self.with_params(ty, &mut params, &mut asks));
        let inputs = inputs.collect();
        Ok(KnownFn {
            name: node.name.to_string(),
            params,
            asks,
            receiver: types(own)?.pop(),
            inputs: Some(inputs),
            output: self.ty(&output)?,
            is_unsafe: node.header.is_unsafe,
            feature: feature_of(node.attributes)?,
            is_public: node.is_public,
            code: match node.has_body {
                true => Code::NotRead,
                false => Code::None,
            },
        })
    }

    fn constant(&self, node: &'a AssocConstNode, place: &Place<'a>) -> Made<KnownConst> {
        Ok(constant!(self, node, place))
    }
}

/// A function or method, as it is in the graph.
struct Written<'a> {
    id: AnyNodeId,
    name: &'a str,
    params: &'a [GenericParamNode],
    predicates: &'a [WherePredicate],
    header: &'a FnHeader,
    parameters: &'a [ParamData],
    output: Option<OrdinaryTypeUseId>,
    attributes: &'a [Attribute],
    is_public: bool,
    has_body: bool,
}

/// `#[rustc_skip_during_method_dispatch(array, boxed_slice)]`
fn hidden_for(attributes: &[Attribute]) -> Made<Vec<String>> {
    let mut hidden = Vec::new();
    for attribute in attributes {
        if attribute.name == "rustc_skip_during_method_dispatch" {
            for name in &attribute.args {
                match name.as_str() {
                    "array" | "boxed_slice" => hidden.push(name.clone()),
                    other => return Err(internal(format!("methods hidden for `{other}`"))),
                }
            }
        }
    }
    Ok(hidden)
}

/// `#[unstable(feature = "iter_intersperse", issue = "79524")]`
fn feature_of(attributes: &[Attribute]) -> Made<Option<String>> {
    let mut attributes = attributes.iter();
    let Some(attribute) = attributes.find(|attribute| attribute.name == "unstable") else {
        return Ok(None);
    };
    let feature = attribute.args.iter().find_map(|arg| {
        let (name, value) = arg.split_once('=')?;
        (name.trim() == "feature").then(|| value.trim().trim_matches('"').to_string())
    });
    let feature = feature.ok_or_else(|| internal(format!("no feature in {attribute:?}")))?;
    Ok(Some(feature))
}

/// Whether the compiler has impls of the trait that are written nowhere. It has rules for the auto traits and `Sized`.
fn is_open(node: &TraitNode) -> bool {
    /// What a `#[derive(..)]` adds besides its own trait, and what closures have.
    const OTHERS: [&str; 7] = [
        "StructuralPartialEq",
        "TrivialClone",
        "ConstParamTy_",
        "AsyncFn",
        "AsyncFnMut",
        "AsyncFnOnce",
        "Coroutine",
    ];
    let mut attributes = node.attributes.iter();
    let is_denied = attributes.any(|own| own.name == "rustc_deny_explicit_impl");
    !node.is_auto && node.name != "Sized" && (is_denied || OTHERS.contains(&node.name.as_str()))
}

/// The path of each item, by its ID in the graph.
struct Paths(HashMap<AnyNodeId, (Home, String)>);

impl Paths {
    fn of(&self, id: AnyNodeId) -> Made<(Home, String)> {
        let path = self.0.get(&id).cloned();
        path.ok_or_else(|| internal(format!("{id} is in no module")))
    }
}

impl<'i, 'a> Maker<'i, 'a> {
    /// The names that others can use, and how each item is called.
    fn tree(&self) -> Made<(Tree, Paths)> {
        let defined = self.defined()?;
        // How many of the modules around the item `path` has too, from the first on
        let nearness = |id: &AnyNodeId, path: &str| {
            let home = defined.get(id).map_or(&[][..], |(_, names)| &names[..]);
            let same = home.iter().zip(path.split("::"));
            same.take_while(|(own, name)| own == name).count()
        };
        let mut tree = Tree::default();
        let mut paths: HashMap<AnyNodeId, (Home, String)> = HashMap::new();
        let mut places: HashMap<ModuleNodeId, u32> = HashMap::new();
        // `std` first, as an item is called by its path there.
        for library in ["std", "alloc", "core"] {
            let Some(root) = self.shelf.root(library) else {
                continue;
            };
            let mut next = VecDeque::from([(root, String::new())]);
            let mut place_of = |id: ModuleNodeId, tree: &mut Tree| {
                *places.entry(id).or_insert_with(|| {
                    tree.modules.push(BTreeMap::new());
                    tree.modules.len() as u32 - 1
                })
            };
            let at = place_of(root, &mut tree);
            tree.roots.insert(library.to_string(), at);
            let mut seen = HashSet::from([root]);
            // The shortest path comes first. Among these it is the one next to the definition, then the first by its letters.
            while let Some((module, before)) = next.pop_front() {
                let at = place_of(module, &mut tree) as usize;
                let mut names = BTreeMap::new();
                for (name, found) in self.shelf.names_in(module) {
                    let path = match before.is_empty() {
                        true => name.clone(),
                        false => format!("{before}::{name}"),
                    };
                    let mut items = Vec::new();
                    for named in found {
                        if let Named::Type(PrimaryNodeId::Module(id)) = named {
                            items.push(NamedItem::Module(place_of(id, &mut tree)));
                            if seen.insert(id) {
                                next.push_back((id, path.clone()));
                            }
                            continue;
                        }
                        let Some(item) = self.numbers.of(named) else {
                            return Err(internal(format!("what is `{library}::{path}`?")));
                        };
                        items.push(item);
                        // Nobody calls `Vec` `prelude::v1::Vec`.
                        if path.starts_with("prelude::") {
                            continue;
                        }
                        let id = named.id();
                        let is_better = paths.get(&id).is_none_or(|(home, known)| {
                            *home == Home::Public(library.to_string())
                                && known.matches("::").count() == path.matches("::").count()
                                && nearness(&id, known) < nearness(&id, &path)
                        });
                        if is_better {
                            paths.insert(id, (Home::Public(library.to_string()), path.clone()));
                        }
                    }
                    names.insert(name, items);
                }
                tree.modules[at] = names;
            }
        }
        // An item without a public path is called by the place where it is.
        for (id, (package, names)) in defined {
            paths
                .entry(id)
                .or_insert_with(|| (Home::Private(package), names.join("::")));
        }
        Ok((tree, Paths(paths)))
    }

    /// The package of each item, and the modules and the name that it has where it is written.
    fn defined(&self) -> Made<HashMap<AnyNodeId, (String, Vec<String>)>> {
        let mut defined = HashMap::new();
        for (graph, trees) in self.sources {
            let library = graph.library_tree(trees);
            let library = library.ok_or_else(|| internal("a package without a library"))?;
            let context = graph.crate_context();
            let context = context.ok_or_else(|| internal("a package without a name"))?;
            let types = graph
                .defined_types()
                .iter()
                .map(|node| (node.any_id(), node.name()));
            let traits = graph
                .traits()
                .iter()
                .map(|node| (node.id.into(), &node.name[..]));
            let functions = graph.functions().iter();
            let functions = functions.map(|node| (node.id.into(), &node.name[..]));
            let consts = graph
                .consts()
                .iter()
                .map(|node| (node.id.into(), &node.name[..]));
            let statics = graph
                .statics()
                .iter()
                .map(|node| (node.id.into(), &node.name[..]));
            let items = types
                .chain(traits)
                .chain(functions)
                .chain(consts)
                .chain(statics);
            for (id, name) in items {
                let (module, _) = self.impls.scopes.of(id)?;
                let module = library.modules().get(&module);
                let module = module.ok_or_else(|| internal(format!("no module of {id}")))?;
                let names = module.path.iter().skip(1).map(String::as_str);
                let names = names.chain([name]).map(str::to_string).collect();
                defined.insert(id, (context.name.clone(), names));
            }
        }
        Ok(defined)
    }
}
