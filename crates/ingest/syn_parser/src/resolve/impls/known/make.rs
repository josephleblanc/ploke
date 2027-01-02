//! From the source of a package, as the parser read it, to a [`Record`].
//!
//! The packages of the standard library have one together. They are taken like members of a workspace, so that names, types and
//! bounds are read by the same code as for any package. Then each ID of a node is replaced by the place of the item in the
//! record.

use std::{
    cell::{Cell, RefCell},
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::Arc,
};

use super::{
    super::args::ParamKind,
    super::{
        AssocId, ImplDef, ImplKey, Impls, Member, OutsideLinks, Targets, Within, def_id,
        in_code::{Header, Of},
        lower::{Asks, Place, internal, params_of, predicates_of},
        places::discriminant_of,
        solve::swap,
        ty::{
            Arg, AssocOf, Const, Doubt, Goal, OpaqueId, OpenId, PackageId, ParamKey, StdId,
            TraitKey, TraitRef, Ty, TypeKey,
        },
    },
    AssocType, Code, Field, Gap, Home, Index, Items, Known, KnownConst, KnownFn, KnownTrait,
    KnownType, Param, Record, StdItem,
    keys::Keys,
    names::{Named, Shelf},
    quiet::steps_in,
    stored::Ours,
    tree::{Module, NamedItem, Tree},
};
use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        bodies::BodyOwnerId,
        graph::GraphAccess,
        nodes::{
            AnyNodeId, AssocConstNode, Attribute, ConstNodeId, FieldNode, FnHeader, FunctionNode,
            FunctionNodeId, GenericParamNodeId, GraphNode, ImplNodeId, MethodNode, ModuleNodeId,
            OrdinaryTypeDefId, OrdinaryTypeUseId, ParamData, PrimaryNodeId, StaticNodeId,
            TraitNode, TraitNodeId, TypeDefNode, VariantNodeId,
        },
        std_source::LINKED,
        type_nodes::TypeNode,
        types::{GenericParamKind, GenericParamNode, VisibilityKind, WherePredicate},
    },
    resolve::{
        module_tree::ModuleTree,
        unresolved::{BUILTIN_TYPES, Importable, outside::FORMAT},
    },
};

type Made<T> = Result<T, SynParserError>;

/// A package that is read, with its module trees.
pub type Source<'a> = (&'a ParsedCodeGraph, &'a [ModuleTree]);

/// Makes the record of the standard library from `sources`, each of which can use those before it. The last one is `std`.
pub(super) fn record_of(sources: &[Source<'_>]) -> Made<Record> {
    Ok(make(sources, super::known(), PackageId::STD)?.0)
}

/// Makes the record of the library of a package, which gets the number `package`. `known` has the packages that it uses.
pub(super) fn record_of_package(
    source: Source<'_>,
    known: &Known,
    package: PackageId,
) -> Made<(Record, BTreeSet<PackageId>)> {
    make(&[source], known, package)
}

impl Ours {
    /// Those of a package that is alone in its record.
    pub(super) fn of(graph: &ParsedCodeGraph, package: PackageId) -> Self {
        let numbers = Numbers::of_sources(&[(graph, &[])], package);
        let mut items: HashMap<NamedItem, Importable> = HashMap::new();
        for (id, at) in &numbers.types {
            let id: PrimaryNodeId = match *id {
                OrdinaryTypeDefId::Struct(id) => {
                    items.insert(
                        NamedItem::Constructor(*at, None),
                        Importable::Item(id.into()),
                    );
                    id.into()
                }
                OrdinaryTypeDefId::Enum(id) => id.into(),
                OrdinaryTypeDefId::Union(id) => id.into(),
                OrdinaryTypeDefId::TypeAlias(id) => id.into(),
            };
            items.insert(NamedItem::Type(*at), id.into());
        }
        let variants = numbers.variants.iter();
        items.extend(variants.map(|(id, (of, at))| {
            (
                NamedItem::Constructor(*of, Some(*at)),
                Importable::Variant(*id),
            )
        }));
        let functions = numbers.functions.iter();
        items.extend(
            functions.map(|(id, at)| (NamedItem::Function(*at), Importable::Item((*id).into()))),
        );
        let consts = numbers.consts.iter();
        let consts = consts.map(|(id, at)| (*at, PrimaryNodeId::from(*id)));
        let statics = numbers.statics.iter();
        let values = consts.chain(statics.map(|(id, at)| (*at, PrimaryNodeId::from(*id))));
        items.extend(values.map(|(at, id)| (NamedItem::Value(at), id.into())));
        let traits = numbers.traits.iter();
        items
            .extend(traits.map(|(id, at)| (NamedItem::Trait(*at), Importable::Item((*id).into()))));
        Self {
            types: numbers.types.into_iter().map(|(id, at)| (at, id)).collect(),
            traits: numbers
                .traits
                .into_iter()
                .map(|(id, at)| (at, id))
                .collect(),
            items,
        }
    }
}

fn make(
    sources: &[Source<'_>],
    known: &Known,
    package: PackageId,
) -> Made<(Record, BTreeSet<PackageId>)> {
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
    let below = (package != PackageId::STD).then_some(known);
    let shelf = Shelf::new(&exports, enums, below);
    if below.is_none() {
        for member in &mut members {
            member.links = shelf.links_of(member);
        }
    }
    let (last, others) = members.split_last().ok_or_else(|| internal("no package"))?;
    let library = last.library.ok_or_else(|| internal("no library"))?;
    let others: Vec<_> = others.iter().collect();
    // Not `impls`: these are the sources of the release that the record is for, whatever built the folder that they are in.
    let impls = Targets::new(last, &others, known).impls(library)?;
    let maker = Maker::new(&impls, sources, &shelf, package)?;
    let mut record = maker.make()?;
    if package == PackageId::STD {
        // Of the same source again, where each type is that of the record.
        let of_impls = impls.own.iter().filter_map(|def| match def.key {
            ImplKey::Own(id) => Some(id),
            ImplKey::Std(_) => None,
        });
        let places = Places {
            impls: of_impls.collect(),
            numbers: Numbers::of_sources(sources, package),
        };
        let keys = Arc::new(places.keys(sources));
        // Only one from bytes finds what an impl without a trait has: see `Index::items`.
        let (bytes, packages) = record.to_bytes(package)?;
        let mut stored = Record::from_bytes(bytes, packages);
        stored.offer_private();
        let known = Known::of_source(stored, keys.clone());
        let impls = Targets::new(last, &others, &known).impls(library)?;
        for (item, steps) in steps_in(&impls, sources, &places)? {
            record.note_code(item, Code::Steps(steps));
        }
        record.keys = Some(keys);
        return Ok((record, BTreeSet::new()));
    }
    Ok((record, known.loaded_without(&impls.unnamed)))
}

/// Where the record has what the sources have.
pub(super) struct Places {
    /// In the order of the record.
    pub(super) impls: Vec<ImplNodeId>,
    numbers: Numbers,
}

impl Places {
    pub(super) fn function(&self, id: FunctionNodeId) -> StdId {
        self.numbers.functions[&id]
    }

    pub(super) fn of_trait(&self, id: TraitNodeId) -> StdId {
        self.numbers.traits[&id]
    }

    fn keys(&self, sources: &[Source<'_>]) -> Keys {
        let impls = sources.iter().flat_map(|(graph, _)| graph.impls());
        let impls: HashMap<_, _> = impls.map(|node| (node.id, node)).collect();
        let traits = sources.iter().flat_map(|(graph, _)| graph.traits());
        let mut methods: HashMap<_, _> = HashMap::new();
        for node in traits {
            let (of, all) = (self.of_trait(node.id), node.methods.iter().zip(0..));
            methods.extend(all.map(|(own, at)| (own.id, StdItem::OfTrait(of, at))));
        }
        let mut private = HashMap::new();
        for (at, id) in self.impls.iter().enumerate() {
            let (node, of) = (impls[id], self.numbers.at(at));
            let all = node.methods.iter().zip(0..);
            methods.extend(all.map(|(own, at)| (own.id, StdItem::OfImpl(of, at))));
            if node.trait_type.is_some() {
                continue;
            }
            let hidden = node.methods.iter().zip(0..);
            let hidden = hidden.filter(|(own, _)| own.visibility != VisibilityKind::Public);
            private
                .extend(hidden.map(|(own, at)| (StdItem::OfImpl(of, at), AssocId::Method(own.id))));
            let consts = node.assoc_consts.iter().zip(0..);
            let consts = consts.filter(|(own, _)| own.visibility != VisibilityKind::Public);
            private.extend(
                consts.map(|(own, at)| (StdItem::ConstOfImpl(of, at), AssocId::Const(own.id))),
            );
        }
        Keys {
            types: self.numbers.types.clone(),
            nodes: (self.numbers.types.iter())
                .map(|(own, id)| (*id, *own))
                .collect(),
            traits: self.numbers.traits.clone(),
            functions: self.numbers.functions.clone(),
            methods,
            private,
            lists_runs: false,
        }
    }
}

/// The place of each item in the record.
pub(super) struct Numbers {
    package: PackageId,
    pub(super) types: HashMap<OrdinaryTypeDefId, StdId>,
    pub(super) traits: HashMap<TraitNodeId, StdId>,
    variants: HashMap<VariantNodeId, (StdId, u32)>,
    pub(super) functions: HashMap<FunctionNodeId, StdId>,
    consts: HashMap<ConstNodeId, StdId>,
    statics: HashMap<StaticNodeId, StdId>,
}

impl Numbers {
    fn at(&self, number: usize) -> StdId {
        StdId::new(self.package, number)
    }

    pub(super) fn of_sources(sources: &[Source<'_>], package: PackageId) -> Self {
        let mut numbers = Self {
            package,
            types: HashMap::new(),
            traits: HashMap::new(),
            variants: HashMap::new(),
            functions: HashMap::new(),
            consts: HashMap::new(),
            statics: HashMap::new(),
        };
        let mut values = 0;
        for (graph, _) in sources {
            for node in graph.defined_types() {
                let id = numbers.at(numbers.types.len());
                numbers.types.insert(def_id(node), id);
                if let TypeDefNode::Enum(node) = node {
                    let variants = node.variants.iter().zip(0..);
                    let variants = variants.map(|(own, at)| (own.id, (id, at)));
                    numbers.variants.extend(variants);
                }
            }
            for node in graph.traits() {
                let id = numbers.at(numbers.traits.len());
                numbers.traits.insert(node.id, id);
            }
            for node in graph.functions() {
                let at = numbers.at(numbers.functions.len());
                numbers.functions.insert(node.id, at);
            }
            for node in graph.consts() {
                numbers.consts.insert(node.id, numbers.at(values));
                values += 1;
            }
            for node in graph.statics() {
                numbers.statics.insert(node.id, numbers.at(values));
                values += 1;
            }
        }
        numbers
    }

    /// `None` for an item that the record does not have.
    fn of(&self, named: Named) -> Option<NamedItem> {
        Some(match named {
            Named::Below(item) => item,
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
    package: PackageId,
    impls: &'i Impls<'a>,
    sources: &'i [Source<'a>],
    shelf: &'i Shelf<'i>,
    /// The traits that the language itself names, by their place in the hand-written table.
    of_language: HashMap<StdId, StdId>,
    numbers: Numbers,
    params: RefCell<HashMap<GenericParamNodeId, StdId>>,
    /// The number of parameters by now, with those that are written `impl Shape`.
    params_len: Cell<usize>,
    opaque: RefCell<HashMap<OpaqueId, StdId>>,
    open: RefCell<BTreeMap<String, usize>>,
    /// How often something of a package below was found.
    found: Cell<usize>,
    gaps: RefCell<Vec<Gap>>,
}

impl<'i, 'a> Maker<'i, 'a> {
    fn new(
        impls: &'i Impls<'a>,
        sources: &'i [Source<'a>],
        shelf: &'i Shelf<'i>,
        package: PackageId,
    ) -> Made<Self> {
        let mut maker = Self {
            package,
            impls,
            sources,
            shelf,
            numbers: Numbers::of_sources(sources, package),
            of_language: HashMap::new(),
            params: RefCell::default(),
            params_len: Cell::default(),
            opaque: RefCell::default(),
            open: RefCell::default(),
            found: Cell::default(),
            gaps: RefCell::default(),
        };
        if !maker.is_std() {
            return Ok(maker);
        }
        let known = impls.links.known;
        for path in ["marker::Sized", "future::Future"] {
            let full: Vec<_> = format!("std::{path}")
                .split("::")
                .map(str::to_string)
                .collect();
            let own = shelf
                .at(&full)
                .named
                .into_iter()
                .find_map(|named| match named {
                    Named::Type(PrimaryNodeId::Trait(id)) => maker.numbers.traits.get(&id).copied(),
                    _ => None,
                });
            let own = own.ok_or_else(|| internal(format!("no trait `{path}` in the source")))?;
            maker.of_language.insert(known.trait_named(path), own);
        }
        Ok(maker)
    }

    fn make(self) -> Made<Record> {
        let (tree, paths) = self.tree()?;
        // Each of them is a doubt already, so what they name is not counted.
        let counted = (self.open.borrow().clone(), self.found.get());
        let hidden = self.hidden()?;
        self.open.replace(counted.0);
        self.found.set(counted.1);
        let mut known = Record {
            tree,
            hidden,
            ..Record::default()
        };
        // What `std` has of it is listed: see `std_source::gaps`.
        let code = self.impls.in_code.all_unread();
        let mut code: Vec<_> = code.filter(|_| !self.is_std()).collect();
        code.dedup();
        known
            .unread
            .extend(code.into_iter().map(|within| self.shown(within)));
        let unread = &self.impls.unread;
        for (graph, _) in self.sources {
            for node in graph.defined_types() {
                let named = paths.of(node.any_id())?;
                known.types.push(KnownType {
                    is_partial: unread.on_items.contains_key(&node.any_id()),
                    ..self.type_def(node, named)?
                });
            }
            for node in graph.traits() {
                let named = paths.of(node.id.into())?;
                known.traits.push(KnownTrait {
                    is_partial: unread.in_traits.contains_key(&node.id),
                    ..self.trait_def(node, named)?
                });
            }
            // An attribute on an impl can change all of it.
            let calls = graph.macro_calls().iter().filter(|call| {
                let calls = unread.calls.iter().map(|(_, id)| *id);
                let in_impls = unread.in_impls.values();
                let mut all = calls.chain(in_impls.filter_map(|doubt| match doubt {
                    Doubt::Macro(id) => Some(*id),
                    _ => None,
                }));
                all.any(|id| id == call.id)
            });
            let calls = calls.map(|call| format!("macro call {}!", call.path.join("::")));
            known.unread.extend(calls);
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
        let items = unread.items.iter().map(|(_, text)| text);
        let in_impls = unread.in_impls.values();
        let items = items.chain(in_impls.filter_map(|doubt| match doubt {
            Doubt::Item(text) => Some(text),
            _ => None,
        }));
        let items: BTreeSet<_> = items.collect();
        let items = items
            .iter()
            .map(|text| format!("item {text} that is not read"));
        known.unread.extend(items);
        for def in &self.impls.own {
            let ImplKey::Own(id) = def.key else {
                continue;
            };
            let node = self.impls.links.impl_nodes[&id];
            let place = self.impls.links.in_impl(node)?;
            let mut items = Items::default();
            let at = self.numbers.at(known.impls.len());
            for own in &node.methods {
                let method = self.method(own, &place)?;
                // The text of a derive is not kept, but there is one.
                let code = match node.derived_by {
                    Some(_) => Code::NotRead,
                    None => method.code,
                };
                items.methods.push(KnownFn { code, ..method });
            }
            for own in &node.assoc_consts {
                items.consts.push(self.constant(own, &place)?);
            }
            known.items.push(items);
            known.impls.push(self.impl_def(def, at)?);
        }
        for (of, at) in known.types.iter().zip(0..) {
            if let Home::Public(_) = of.home {
                let id = self.numbers.at(at);
                known.type_paths.insert(of.path.clone(), id);
            }
        }
        for of in known.traits.iter() {
            if let Home::Public(_) = of.home {
                known.trait_paths.insert(of.path.clone(), of.key);
            }
        }
        for edition in ["2015", "2018", "2021", "2024"] {
            let path = ["std", "prelude", &format!("rust_{edition}")];
            let names = known.tree.unread_in(&path);
            if self.is_std() && names.as_ref().is_none_or(|names| !names.is_empty()) {
                let path = path.join("::");
                return Err(internal(format!("`{path}` in the source: {names:?}")));
            }
        }
        known.is_whole = true;
        known.index = Index::of(&known.impls);
        known.params = self.param_names()?.into();
        known.open = self.open.into_inner();
        known.found = self.found.get();
        known.gaps = self.gaps.into_inner().into();
        Ok(known)
    }

    // ---- Keys ----

    fn is_std(&self) -> bool {
        self.package == PackageId::STD
    }

    /// Something of a package below is named.
    fn count(&self, id: StdId) {
        if id.package != PackageId::STD {
            self.found.set(self.found.get() + 1);
        }
    }

    fn trait_key(&self, key: &TraitKey) -> Made<TraitKey> {
        Ok(match key {
            TraitKey::Own(id) => TraitKey::Std(self.numbers.traits[id]),
            TraitKey::Std(id) if !self.is_std() => {
                self.count(*id);
                key.clone()
            }
            TraitKey::Std(id) => match self.of_language.get(id) {
                Some(id) => TraitKey::Std(*id),
                None => {
                    let path = self.impls.links.known.trait_of(*id).shown();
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

    fn new_param(&self) -> StdId {
        self.numbers
            .at(self.params_len.replace(self.params_len.get() + 1))
    }

    /// Those without a name of their own are called `impl`.
    fn param_names(&self) -> Made<Vec<String>> {
        let params = self.params.borrow();
        let mut names = vec!["impl".to_string(); self.params_len.get()];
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
                    names[at.at()] = name.clone();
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
                kind: ParamKind::Type,
                default: None,
            });
        }
        ty
    }

    /// Counts what stays open, by what it is.
    fn note(&self, what: String) {
        *self.open.borrow_mut().entry(what).or_default() += 1;
    }

    /// A gap of its own for each place, as two unknown types need not be the same.
    fn open(&self, id: Option<OpenId>) -> OpenId {
        self.open_as(self.impls.gap_of(id))
    }

    fn open_as(&self, gap: Gap) -> OpenId {
        self.note(gap.to_string());
        let mut gaps = self.gaps.borrow_mut();
        gaps.push(gap);
        OpenId::Std(self.numbers.at(gaps.len() - 1))
    }

    fn ty(&self, ty: &Ty) -> Made<Ty> {
        let boxed = |ty: &Ty| self.ty(ty).map(Box::new);
        let types = |types: &[Ty]| types.iter().map(|ty| self.ty(ty)).collect::<Made<Vec<_>>>();
        Ok(match ty {
            Ty::Item(TypeKey::Own(id), args) => {
                Ty::Item(TypeKey::Std(self.numbers.types[id]), self.args(args)?)
            }
            Ty::Item(TypeKey::Std(id), args) if !self.is_std() => {
                self.count(*id);
                Ty::Item(TypeKey::Std(*id), self.args(args)?)
            }
            Ty::Item(TypeKey::Std(id), _) => {
                let path = self.impls.links.known.type_of(*id).shown();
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
                lives,
            } => Ty::Function {
                lives: *lives,
                parameters: types(parameters)?,
                output: boxed(output)?,
                is_unsafe: *is_unsafe,
                is_variadic: *is_variadic,
                abi: abi.clone(),
            },
            Ty::Object(goals) => Ty::Object(self.goals(goals)?),
            Ty::Opaque(id, goals) => Ty::Opaque(self.opaque(*id), self.goals(goals)?),
            Ty::Assoc(of) => Ty::Assoc(Box::new(self.assoc(of)?)),
            Ty::Open(id) => Ty::Open(Some(self.open(*id))),
            Ty::Builtin(_) | Ty::Never => ty.clone(),
            Ty::Var(_) => return Err(internal("a type of a question in the source")),
            Ty::Code(_) => return Err(internal("a type of a body in the source")),
        })
    }

    fn opaque(&self, id: OpaqueId) -> OpaqueId {
        let mut opaque = self.opaque.borrow_mut();
        let next = self.numbers.at(opaque.len());
        OpaqueId::Std(*opaque.entry(id).or_insert(next))
    }

    fn value(&self, value: &Const) -> Made<Const> {
        Ok(match value {
            Const::Param(key) => Const::Param(self.param_key(key)?),
            Const::Value(_) => value.clone(),
            // For others it is a constant of another package.
            Const::Item(id) => Const::Open(Some(self.open_as(self.gap_of_const(*id)))),
            Const::Open(id) => Const::Open(Some(self.open(*id))),
            Const::Var(_) => return Err(internal("a constant of a question in the source")),
        })
    }

    fn gap_of_const(&self, id: ConstNodeId) -> Gap {
        let mut consts = self.sources.iter().flat_map(|(graph, _)| graph.consts());
        let own = consts.find(|node| node.id == id);
        own.map_or(Gap::Form, |node| Gap::constant(&node.name))
    }

    fn args(&self, args: &[Arg]) -> Made<Vec<Arg>> {
        let args = args.iter().map(|arg| {
            Ok(match arg {
                Arg::Type(ty) => Arg::Type(self.ty(ty)?),
                Arg::Const(value) => Arg::Const(self.value(value)?),
                Arg::Open(id) => Arg::Open(Some(self.open(*id))),
            })
        });
        args.collect()
    }

    fn trait_ref(&self, of: &TraitRef) -> Made<TraitRef> {
        Ok(TraitRef {
            key: self.trait_key(&of.key)?,
            args: self.args(&of.args)?,
            lives: of.lives,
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
                Goal::Unknown(Doubt::Type(id)) => Goal::Unknown(Doubt::Type(Some(self.open(*id)))),
                // What an item asks that an attribute macro gets.
                Goal::Unknown(Doubt::Macro(id)) => {
                    let id = self.open(Some(OpenId::Macro(*id)));
                    Goal::Unknown(Doubt::Type(Some(id)))
                }
                Goal::Unknown(doubt) => {
                    return Err(internal(format!("a bound with {doubt:?} in the source")));
                }
            })
        });
        goals.collect()
    }

    /// The impls inside of code, and those that only some builds have.
    fn hidden(&self) -> Made<Vec<Header>> {
        let headers = self.impls.in_code.headers().map(|header| {
            Ok(Header {
                of: match &header.of {
                    Of::Type(ty) => Of::Type(self.ty(ty)?),
                    Of::Trait(of_trait, ty) => {
                        let of_trait = of_trait.as_ref().map(|of| self.trait_ref(of));
                        Of::Trait(of_trait.transpose()?, self.ty(ty)?)
                    }
                    Of::TraitInCode => Of::TraitInCode,
                },
                names: header.names.clone(),
                has_unread: header.has_unread,
            })
        });
        headers.collect()
    }

    /// Code that is not read, by the name of its item.
    fn shown(&self, within: &Within) -> String {
        let Within::Code(owner) = within else {
            return "code that is not read".to_string();
        };
        let named = self.sources.iter().find_map(|(graph, _)| {
            let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
            let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
            let mut methods = of_impls.chain(of_traits);
            let mut functions = graph.functions().iter();
            match owner {
                BodyOwnerId::Function(id) => {
                    functions.find(|node| node.id == *id).map(|node| &node.name)
                }
                BodyOwnerId::Method(id) => {
                    methods.find(|node| node.id == *id).map(|node| &node.name)
                }
                _ => None,
            }
        });
        match named {
            Some(name) => format!("code of {name} that is not read"),
            None => "code of a constant that is not read".to_string(),
        }
    }

    // ---- Items ----

    fn params(&self, params: &'a [GenericParamNode], place: &Place<'a>) -> Made<Vec<Param>> {
        let mut made = Vec::new();
        for param in params {
            let links = &self.impls.links;
            let default = match &param.kind {
                GenericParamKind::Lifetime { .. } => continue,
                GenericParamKind::Type { default, .. } => {
                    let default = default.map(|id| self.written(id, place).map(Arg::Type));
                    default.transpose()?
                }
                GenericParamKind::Const { default: None, .. } => None,
                GenericParamKind::Const {
                    default: Some(text),
                    ..
                } => Some(Arg::Const(
                    match links.const_default(param, text, place)? {
                        Const::Open(_) => Const::Open(Some(self.open_as(Gap::constant(text)))),
                        known => self.value(&known)?,
                    },
                )),
            };
            made.push(Param {
                key: self.param_key(&ParamKey::Own(param.id))?,
                kind: links.kinds_of(std::slice::from_ref(param))?[0],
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
            key: TypeKey::Std(self.numbers.types[&id]),
            path,
            home,
            params: self.params(params, &place)?,
            asks: self.asks(params, predicates_of(node), &place)?,
            alias,
            fields,
            variants,
            discriminant: match node {
                TypeDefNode::Enum(node) => Some(discriminant_of(&node.attributes).to_string()),
                _ => None,
            },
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
            key: self.numbers.traits[&node.id],
            path,
            home,
            params: self.params(&node.generic_params, &place)?,
            above: self.goals(&links.supertraits(of_trait, own)?)?,
            methods: methods.collect::<Made<_>>()?,
            consts: consts.collect::<Made<_>>()?,
            assoc,
            hidden_for: hidden_for(&node.attributes)?,
            is_auto: node.is_auto,
            is_unsafe: node.is_unsafe,
            is_partial: false,
            is_open: self.is_std() && is_open(node),
        })
    }

    fn impl_def(&self, def: &ImplDef, at: StdId) -> Made<ImplDef> {
        let assoc = def.assoc.iter();
        let assoc = assoc.map(|(name, ty)| Ok((name.clone(), self.ty(ty)?)));
        let of_trait = def.of_trait.as_ref().map(|of| self.trait_ref(of));
        Ok(ImplDef {
            key: ImplKey::Std(at),
            lives: def.lives,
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
        let mut tree = Tree::default();
        let mut paths = HashMap::new();
        let homes = self.homes()?;
        let mut places: HashMap<ModuleNodeId, StdId> = HashMap::new();
        // `std` first, as an item is called by its path there.
        let libraries = match self.is_std() {
            true => ["std", "alloc", "core"].into_iter().chain(LINKED).collect(),
            false => self.shelf.libraries(),
        };
        let libraries = libraries.into_iter().filter_map(|library| {
            let root = self.shelf.root(library)?;
            Some((library.to_string(), root))
        });
        let of_format = self.module_at(&FORMAT).filter(|_| self.is_std());
        let of_format = of_format.map(|module| (FORMAT.join("::"), module));
        for (library, root) in libraries.chain(of_format) {
            let library = &library[..];
            // Only the code of `std` itself can name these.
            let is_private = LINKED.contains(&library) || library.contains("::");
            let mut next = VecDeque::from([(root, String::new())]);
            let mut place_of = |id: ModuleNodeId, tree: &mut Tree| {
                *places.entry(id).or_insert_with(|| {
                    tree.modules.push(Module::default());
                    self.numbers.at(tree.modules.len() - 1)
                })
            };
            let at = place_of(root, &mut tree);
            tree.roots.insert(library.to_string(), at);
            let mut seen = HashSet::from([root]);
            // The shortest path comes first. Among these it is the one next to the definition, then the first by its letters.
            while let Some((module, before)) = next.pop_front() {
                let at = place_of(module, &mut tree).at();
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
                        if self.is_std() && is_private {
                            continue;
                        }
                        let Some(id) = named.id() else {
                            continue;
                        };
                        // Nobody calls `Vec` `prelude::v1::Vec`.
                        if self.is_std() && path.starts_with("prelude::") {
                            continue;
                        }
                        let home = Home::Public(library.to_string());
                        let entry = paths.entry(id);
                        let (own_home, own) = entry.or_insert_with(|| (home.clone(), path.clone()));
                        // `Bound` is `ops::Bound` and not `collections::Bound`, as its module is in `ops`.
                        let modules = homes.get(&id).map_or(&[][..], |(_, modules)| modules);
                        let nearness = |path: &str| {
                            let is_module = |name: &&str| modules.iter().any(|own| own == name);
                            let names = path.split("::").filter(is_module);
                            (Reverse(path.split("::").count()), names.count())
                        };
                        if *own_home == home && nearness(&path) > nearness(own) {
                            *own = path.clone();
                        }
                    }
                    // All of `std` is read, and what has no node there are macros of the form `pub macro name`. rustdoc
                    // would have the type or trait that is taken for one.
                    if items.is_empty() && self.is_std() {
                        items.push(NamedItem::Macro);
                    }
                    names.insert(name, items);
                }
                let (is_open, more_macros) = self.shelf.unlisted(module);
                tree.modules[at] = Module {
                    names,
                    is_open,
                    more_macros,
                };
            }
        }
        // An item without a public path is called by the place where it is.
        for (id, (library, modules)) in homes {
            let path = || (Home::Private(library), modules.join("::"));
            paths.entry(id).or_insert_with(path);
        }
        Ok((tree, Paths(paths)))
    }

    /// The module at `path`, which starts with the name of the package, whoever can see it.
    fn module_at(&self, path: &[&str]) -> Option<ModuleNodeId> {
        let (package, names) = path.split_first()?;
        let mut sources = self.sources.iter();
        let (graph, trees) = sources.find(|(graph, _)| {
            let context = graph.crate_context();
            context.is_some_and(|context| context.name == *package)
        })?;
        let modules = graph.library_tree(trees)?.modules();
        let own = modules.values().find(|own| {
            let is_file = !own.is_decl();
            is_file && own.path.iter().skip(1).eq(names.iter())
        });
        own.map(|own| own.id)
    }

    /// Where each item is: the library, and the names of the modules with that of the item. Between them are those of the code
    /// that it stands in, as `{fn go}`: no path in code leads through one, and a module can be called `go` too.
    fn homes(&self) -> Made<HashMap<AnyNodeId, (String, Vec<String>)>> {
        let mut homes = HashMap::new();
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
            let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
            let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
            let methods = of_impls.chain(of_traits);
            let methods = methods.map(|node| (node.id.into(), &node.name[..]));
            let code_names: HashMap<AnyNodeId, &str> = functions.clone().chain(methods).collect();
            let items = types
                .chain(traits)
                .chain(functions)
                .chain(consts)
                .chain(statics);
            for (id, name) in items {
                let (module, _) = self.impls.scopes.of(id)?;
                let module = library.modules().get(&module);
                let module = module.ok_or_else(|| internal(format!("no module of {id}")))?;
                let mut names: Vec<_> = module.path.iter().skip(1).cloned().collect();
                let around = PrimaryNodeId::try_from(id).map(|id| library.code_around(id));
                let around = around.unwrap_or_default().into_iter();
                names.extend(around.filter_map(|id| {
                    let name = code_names.get(&id)?;
                    Some(format!("{{fn {name}}}"))
                }));
                names.push(name.to_string());
                homes.insert(id, (context.name.replace('-', "_"), names));
            }
        }
        Ok(homes)
    }
}
