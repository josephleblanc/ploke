//! Which impls apply to a type, and whether a type has a trait: `design-trait-resolution.md`. Nothing uses it yet.
//!
//! The header of each impl is compared with the type, as rustc does it, and then what the impl asks is solved (see
//! [`solve`]). The parameters of the asked type stand for any type too, so `impl Tr for Lamp<u8>` is found for `Lamp<T>`,
//! with "only for `T` = `u8`", and `T: Shine` stays as a condition if nothing says what `T` is.
//!
//! Where the source does not say something, the answer names that place as a doubt. A type of another package is never taken
//! for one of this package. Lifetimes are not compared.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, RwLock},
};

use itertools::Itertools as _;
use ploke_core::IdTrait;
use uuid::Uuid;

use crate::{
    error::SynParserError,
    parser::{
        ParsedCodeGraph,
        bodies::BodyOwnerId,
        graph::GraphAccess,
        nodes::{
            AnyNodeId, AnyTypeId, AsAnyNodeId, AttributeInputId, CallGap, CallOutcome, CallPlace,
            FnHeader, FunctionNode, FunctionNodeId, GenericParamNodeId, GenericParamOwnerId,
            GraphNode, ImplNodeId, ImportNodeId, MacroCall, MacroCallNodeId, MacroCallOwner,
            ModuleNodeId, OrdinaryTypeDefId, OrdinaryTypeTargetId, OrdinaryTypeUseId,
            PrimaryNodeId, TraitNodeId, TypeDefNode, UnreadCause,
        },
        relations::{SyntacticRelation, TypeRelation},
        types::{GenericParamKind, TypeNode},
    },
};

use super::{
    module_tree::ModuleTree,
    type_resolution_v2::{BUILT_IN, TypeRelationReport, TypeRelationResolver, exports_of_library},
    unresolved::{
        Cause, GraphIndex, Importable, Namespace, UnresolvedTypeSource,
        outside::{ExportTo, Exports, Hidden, MoreNames, OutsideGlob},
        traits_here::TraitsHere,
    },
};

/// Whether the compiler has no impl of `AsyncFn` or `Coroutine` for the type. It has them for functions, closures and what
/// `async` makes.
fn has_no_call(ty: &Ty) -> bool {
    match ty {
        Ty::Item(..)
        | Ty::Builtin(_)
        | Ty::Reference(..)
        | Ty::Pointer(..)
        | Ty::Slice(_)
        | Ty::Array(..)
        | Ty::Tuple(_)
        | Ty::Never
        | Ty::Object(_) => true,
        Ty::Function { .. }
        | Ty::Code(_)
        | Ty::Param(_)
        | Ty::Var(_)
        | Ty::Outside { .. }
        | Ty::Opaque(..)
        | Ty::Assoc(_)
        | Ty::Open(_) => false,
    }
}

mod args;
mod ask;
pub mod counts;
mod drops;
mod erased;
mod given;
mod handed;
mod in_code;
mod known;
mod lives;
mod lower;
mod methods;
mod named;
mod not_in_library;
mod operation;
mod places;
mod scheme;
mod scopes;
mod signature;
mod solve;
mod std_runs;
mod steps;
mod table;
mod text;
mod ty;
mod values;
mod written;

use super::builds::{Doubts, Has, OfModules, There, has, is_guess, not_in_all, span_of};
use super::switched_off::{switched_off, undecided};
use crate::parser::expand::Builds;
pub use args::{ConstPlace, ConstValue, Literal, ParamKind, WrittenArg};
pub(crate) use args::{ConstText, angle};
pub use ask::{Holds, Reply, VarKind};
pub use drops::Drops;
pub use erased::Erased;
pub use given::{Given, GivenArgs, StdCall};
use in_code::InCode;
pub use in_code::{Within, take_codes};
#[cfg(test)]
pub(in crate::resolve) use known::tests::{read_with, whole::WHOLE};
pub(crate) use known::{ARGUMENT, READER, make_as_told};
pub use known::{
    Gap, NoRecord, PackageRecords, RecordFolders, RecordScan, StdItem, StdRecord, Unfit, Unmade,
    is_beside_type, is_in_std_trait, items_of_std_traits,
};
use lower::{AssocHome, IfThere, Links, OtherBuild, Place, internal, own_args, params_of};
pub use methods::{
    Adjust, AssocId, Candidates, CodeOwner, CodeSite, Declared, FieldLookup, Method, MethodName,
    OutsideMethod, Runs, Unlisted,
};
use not_in_library::not_in_library;
pub use operation::{Operation, Outcome, math, math_assign};
pub use places::{Life, PlaceKind};
pub use scheme::{Declares, Scheme, SchemeOf};
use solve::{By, Choice, Eval, Numbers, Solver};
pub use solve::{Limits, Spent};
pub use std_runs::StdRun;
pub use steps::Ran;
pub use table::{ConstAt, Kind, Part, Table, TyAt, Types};
pub use ty::{
    Arg, AssocOf, CallAsked, CallKind, CodeId, CodeOf, CodePlace, CodeTy, Const, Doubt, Goal, Head,
    Hole, OpaqueId, OpenId, ParamKey, PutPart, StdId, TraitKey, TraitRef, Ty, TypeKey,
};
pub use values::{Called, FieldTypes};
pub use written::Missing;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImplKey {
    Own(ImplNodeId),
    /// One of the impls of `std` that ploke knows.
    Std(StdId),
}

/// The header of an impl with what it asks and gives.
#[derive(Clone)]
struct ImplDef {
    key: ImplKey,
    /// Of the header.
    lives: lives::Lives,
    /// Its parameters, each as what it is in the header.
    params: Vec<Arg>,
    self_type: Ty,
    of_trait: Option<TraitRef>,
    /// `impl !Send for Lamp {}`
    is_negative: bool,
    asks: Vec<Goal>,
    assoc: HashMap<String, Ty>,
}

impl ImplDef {
    /// The types and traits of the packages in its header.
    fn items(&self) -> Vec<AnyNodeId> {
        let mut found = Vec::new();
        let mut add = |ty: &Ty| {
            match ty {
                Ty::Item(TypeKey::Own(id), _) => found.push(node_id(*id)),
                Ty::Object(goals) => found.extend(own_traits(goals).map(AnyNodeId::from)),
                _ => {}
            }
            false
        };
        self.self_type.any(&mut add);
        if let Some(of_trait) = &self.of_trait {
            of_trait.any(&mut add);
            if let TraitKey::Own(id) = of_trait.key {
                found.push(id.into());
            }
        }
        found
    }

    fn opened(&self, items: &[IfThere]) -> Cow<'_, ImplDef> {
        if items.is_empty() {
            return Cow::Borrowed(self);
        }
        let change = |ty: &Ty| ty.opened(items);
        Cow::Owned(ImplDef {
            self_type: change(&self.self_type),
            of_trait: self.of_trait.as_ref().map(|of| of.with_types(&change)),
            asks: self
                .asks
                .iter()
                .map(|goal| goal.with_types(&change))
                .collect(),
            ..self.clone()
        })
    }
}

/// An impl that applies to a type, if its `conditions` hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applying {
    pub imple: ImplNodeId,
    /// `impl<T> Shape for T`.
    pub is_blanket: bool,
    /// What parameters of the asked type have to be, such as `T` = `u8`.
    pub only_for: Vec<(GenericParamNodeId, Arg)>,
    /// What these parameters need to have besides, such as `T: Shine`.
    pub conditions: Vec<Goal>,
    /// The source does not say whether the impl applies.
    pub doubts: Vec<Doubt>,
}

/// Whether a type has a trait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Yes(Proof),
    No,
    Undecided(Vec<Doubt>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    Impl(ImplKey),
    /// `T: Shape`, `dyn Shape` or `impl Shape`.
    Bound,
    /// A rule of the language, such as that for `Send`.
    Language,
}

/// A derive or attribute on an item.
#[derive(Clone, Copy)]
struct OnItem {
    call: MacroCallNodeId,
    /// Whether ploke knows that it makes impls of some traits for the item, and nothing else: see [`KnownMacro`].
    is_known: bool,
}

/// What an impl without a trait can have besides its nodes.
struct UnreadMember {
    of: ImplNodeId,
    /// `None` if it can have any name.
    name: Option<String>,
    because: Doubt,
}

/// Macro calls that are not expanded, and items that are not read. Both can make impls.
#[derive(Default)]
struct Unread {
    /// The text of each item, with its package.
    items: Vec<(usize, String)>,
    /// Each with its package, as in `Links::packages`.
    calls: Vec<(usize, MacroCallNodeId)>,
    /// Those of them that stand in the code of a function or method, with that one. An impl that they make counts everywhere,
    /// and a trait only there.
    in_bodies: HashMap<MacroCallNodeId, AnyNodeId>,
    /// Derives and attributes on a struct, enum, union or trait.
    on_items: HashMap<AnyNodeId, Vec<OnItem>>,
    /// Those in an impl or on it, which can give it more methods.
    in_impls: HashMap<ImplNodeId, Doubt>,
    /// Those of them in impls without a trait.
    members: Vec<UnreadMember>,
    /// Those in a trait or on it. rustc takes any items from them too (`AstFragmentKind::TraitItems` in
    /// `rustc_expand/src/expand.rs`), and each type with the trait has them.
    in_traits: HashMap<TraitNodeId, Doubt>,
}

/// The impls that one target of a package can use: its own, those of the library, and what ploke knows of `std`.
pub struct Impls<'a> {
    links: Links<'a>,
    own: Vec<ImplDef>,
    /// The impls of each trait.
    by_trait: HashMap<TraitKey, ByType>,
    /// Those of traits of other packages.
    outside: ByType,
    /// Those of them that can be of a trait of `std`: see [`Self::outside_of`].
    outside_of: RwLock<HashMap<StdId, Arc<ByType>>>,
    places: HashMap<ImplNodeId, usize>,
    /// The impls whose header can be about other types in another build.
    if_there: HashMap<ImplNodeId, OtherBuild>,
    unread: Unread,
    functions: HashMap<FunctionNodeId, &'a FunctionNode>,
    methods: methods::Methods<'a>,
    /// Of each package, as in `Links::packages`.
    in_code: InCode,
    /// Whether other packages can use this target.
    has_users: bool,
    /// The packages that no name in the target leads to for certain. Their impls can be there or not.
    unnamed: HashSet<ty::PackageId>,
    /// Why what is known of `std` may not be what the project has: it is for one release of Rust.
    release_doubt: Option<Doubt>,
    scopes: scopes::Scopes<'a>,
    shared: solve::Shared,
    drops: drops::Shared,
    given: given::Shared,
    schemes: scheme::Schemes,
    limits: Limits,
}

/// Impls by the type in their header, since a question is nearly always about one type.
#[derive(Default)]
struct ByType {
    of_item: BTreeMap<OrdinaryTypeDefId, Vec<ImplKey>>,
    /// `impl<T> Shape for T`, `impl Shape for Vec<Lamp>`, or a type that is not known.
    more: Vec<ImplKey>,
}

impl ByType {
    fn add(&mut self, def: &ImplDef, is_open: bool) {
        match &def.self_type {
            Ty::Item(TypeKey::Own(id), _)
                if !is_open && !matches!(id, OrdinaryTypeDefId::TypeAlias(_)) =>
            {
                self.of_item.entry(*id).or_default().push(def.key);
            }
            _ => self.more.push(def.key),
        }
    }

    /// Those that can be about `ty`.
    fn about(&self, ty: &Ty) -> impl Iterator<Item = ImplKey> {
        let (one, all) = match ty {
            Ty::Item(TypeKey::Own(id), _) if !matches!(id, OrdinaryTypeDefId::TypeAlias(_)) => {
                (self.of_item.get(id), None)
            }
            Ty::Item(TypeKey::Std(_), _)
            | Ty::Builtin(_)
            | Ty::Reference(..)
            | Ty::Pointer(..)
            | Ty::Slice(_)
            | Ty::Array(..)
            | Ty::Tuple(_)
            | Ty::Function { .. }
            | Ty::Never
            | Ty::Object(_)
            | Ty::Param(_) => (None, None),
            _ => (None, Some(self.of_item.values().flatten())),
        };
        let of_item = one.into_iter().flatten().chain(all.into_iter().flatten());
        of_item.chain(&self.more).copied()
    }

    fn all(&self) -> impl Iterator<Item = ImplKey> {
        self.of_item.values().flatten().chain(&self.more).copied()
    }

    /// The impls for which `can_be` is true, in the same order.
    fn only(&self, can_be: impl Fn(ImplKey) -> bool) -> Self {
        let of_these = |all: &[ImplKey]| {
            let all = all.iter().copied();
            all.filter(|key| can_be(*key)).collect::<Vec<_>>()
        };
        let of_item = self.of_item.iter().map(|(id, all)| (*id, of_these(all)));
        Self {
            of_item: of_item.filter(|(_, all)| !all.is_empty()).collect(),
            more: of_these(&self.more),
        }
    }
}

/// The path of each trait of `std` that ploke knows, without `std::`, and how many parameters it has.
pub fn known_traits() -> Vec<(String, usize)> {
    let traits = known::known().std().traits.iter();
    traits
        .map(|of| (of.std_path().to_string(), of.params_len()))
        .collect()
}

/// Whether `std` can have an impl for this type that is not listed. It does not know this package, and its impls for
/// `dyn` are all there.
fn can_be_std(ty: &Ty) -> bool {
    match ty {
        Ty::Item(TypeKey::Own(_), _) | Ty::Param(_) | Ty::Opaque(..) | Ty::Assoc(_) => false,
        Ty::Reference(_, inner) => can_be_std(inner),
        Ty::Object(_) => false,
        _ => true,
    }
}

/// The path of each type of `std` that ploke knows, without `std::`, and for each parameter whether it is a constant.
pub fn known_types() -> Vec<(String, Vec<bool>)> {
    let types = known::known()
        .std()
        .types
        .iter()
        .filter(|of| !of.is_alias());
    types
        .map(|of| (of.std_path().to_string(), of.params_are_const()))
        .collect()
}

/// What owns the items that a derive or attribute can put beside its own, if these can be any. One of `std` makes no impl for
/// another type: see `rustc_builtin_macros/src/deriving`.
fn makes_anything(call: &MacroCall) -> Option<MacroCallOwner> {
    let (CallPlace::Derive { owner, .. } | CallPlace::Attribute { owner, .. }) = call.place else {
        return None;
    };
    let is_of_std = matches!(call.outcome, CallOutcome::Gap(CallGap::OtherPackage(_)));
    (!is_of_std && call.known_macro().is_none()).then_some(owner)
}

fn def_id(node: &TypeDefNode) -> OrdinaryTypeDefId {
    match node {
        TypeDefNode::Struct(node) => node.id.into(),
        TypeDefNode::Enum(node) => node.id.into(),
        TypeDefNode::Union(node) => node.id.into(),
        TypeDefNode::TypeAlias(node) => node.id.into(),
    }
}

fn node_id(id: OrdinaryTypeDefId) -> AnyNodeId {
    match id {
        OrdinaryTypeDefId::Struct(id) => id.into(),
        OrdinaryTypeDefId::Enum(id) => id.into(),
        OrdinaryTypeDefId::Union(id) => id.into(),
        OrdinaryTypeDefId::TypeAlias(id) => id.into(),
    }
}

impl<'a> Links<'a> {
    fn new(known: &'a known::Known) -> Self {
        Self {
            types: HashMap::new(),
            targets: HashMap::new(),
            traits: HashMap::new(),
            unlinked: HashMap::new(),
            constants: HashMap::new(),
            defs: HashMap::new(),
            trait_nodes: HashMap::new(),
            impl_nodes: HashMap::new(),
            assoc_homes: HashMap::new(),
            packages: HashMap::new(),
            by_script: HashSet::new(),
            in_one: HashSet::new(),
            changed: HashMap::new(),
            types_outside: HashSet::new(),
            known,
        }
    }

    fn add_nodes(&mut self, graph: &'a ParsedCodeGraph, package: usize) {
        let types = graph.defined_types().iter().map(|node| node.any_id());
        let own = types.chain(graph.traits().iter().map(|node| node.id.into()));
        let own = own.chain(graph.impls().iter().map(|node| node.id.into()));
        self.packages.extend(own.map(|id| (id, package)));
        for node in graph.traits() {
            for own in &node.assoc_types {
                let home = (AssocHome::Trait, &own.name[..]);
                self.assoc_homes.insert(own.id, home);
            }
        }
        for node in graph.impls() {
            for own in &node.assoc_types {
                let home = (AssocHome::Impl(node.id), &own.name[..]);
                self.assoc_homes.insert(own.id, home);
            }
        }
        self.types
            .extend(graph.type_graph().iter().map(|n| (n.id(), n)));
        let defs = graph.defined_types().iter();
        self.defs.extend(defs.map(|n| (def_id(n), n)));
        if let Some(context) = &graph.crate_context {
            let defs = graph.defined_types().iter();
            let doubts = Doubts::of(graph);
            let open = defs.filter(|node| doubts.has(node.cfgs(), span_of(node)));
            self.by_script.extend(open.map(def_id));
            let all = context.cfg.all_builds();
            let fields = graph.defined_types().iter().flat_map(|node| match node {
                TypeDefNode::Struct(node) => node.fields.iter().collect::<Vec<_>>(),
                TypeDefNode::Union(node) => node.fields.iter().collect(),
                TypeDefNode::Enum(node) => {
                    let variants = node.variants.iter();
                    variants.flat_map(|own| &own.fields).collect()
                }
                TypeDefNode::TypeAlias(_) => Vec::new(),
            });
            let some = fields.filter(|own| {
                context.cfg.builds(&own.cfgs) != all || doubts.is_by_script(&own.cfgs)
            });
            self.in_one.extend(some.map(|own| own.id));
        }
        self.trait_nodes
            .extend(graph.traits().iter().map(|n| (n.id, n)));
        self.impl_nodes
            .extend(graph.impls().iter().map(|n| (n.id, n)));
    }

    /// Fills [`Links::changed`]: the items under the attributes of `graph`, and what is in them.
    fn add_changed(&mut self, graph: &ParsedCodeGraph, trees: &[&ModuleTree]) {
        let mut next = Vec::new();
        for call in graph.macro_calls() {
            if let (Some(on), CallOutcome::Gap(_)) = (call.place.attribute_on(), &call.outcome)
                && !call.keeps_signature()
            {
                next.push((on.as_any(), call.id));
            }
        }
        if next.is_empty() {
            return;
        }
        let mut inside: HashMap<AnyNodeId, Vec<AnyNodeId>> = HashMap::new();
        for relation in trees.iter().flat_map(|tree| tree.tree_relations()) {
            let (home, item) = match *relation.rel() {
                SyntacticRelation::Contains { source, target } => {
                    (source.as_any(), target.as_any())
                }
                SyntacticRelation::ResolvesToDefinition { source, target }
                | SyntacticRelation::CustomPath { source, target } => {
                    (source.into(), target.into())
                }
                SyntacticRelation::InitializerItem { source, target } => {
                    (source.as_any(), target.as_any())
                }
                SyntacticRelation::CodeItem { source, target } => (source.into(), target.as_any()),
                SyntacticRelation::ImplAssociatedItem { source, target } => {
                    (source.into(), target.as_any())
                }
                SyntacticRelation::TraitAssociatedItem { source, target } => {
                    (source.into(), target.as_any())
                }
                _ => continue,
            };
            inside.entry(home).or_default().push(item);
        }
        // Another target of the package can have marked an item without what this one has in it.
        let mut seen = HashSet::new();
        while let Some((item, call)) = next.pop() {
            if seen.insert(item) {
                self.changed.entry(item).or_insert(call);
                let items = inside.get(&item).into_iter().flatten();
                next.extend(items.map(|item| (*item, call)));
            }
        }
    }

    /// `x: Bytes` says that the name is that of a type, so a `use` of it brings no trait. Before edition 2021 it could
    /// also stand for `dyn Bytes`.
    fn add_types_outside(&mut self, target: &Target<'a>, others: &Others<'_, '_>) {
        if target
            .scopes
            .trees
            .iter()
            .any(|tree| tree.has_bare_traits())
        {
            return;
        }
        for missed in &target.report.unresolved {
            if let (UnresolvedTypeSource::Ordinary(_), [path]) =
                (missed.source, &missed.outside[..])
            {
                let (here, own) = others.known;
                self.types_outside.insert(here.path_here(own, path));
            }
        }
    }

    fn add_links(
        &mut self,
        report: &TypeRelationReport,
        others: &Others<'_, '_>,
    ) -> Result<(), SynParserError> {
        for relation in &report.relations {
            match *relation {
                TypeRelation::Ordinary { source, target } => {
                    self.targets.entry(source).or_insert(target);
                }
                TypeRelation::Trait { source, target } => {
                    let target = TraitNodeId::try_from(target).map_err(internal)?;
                    self.traits.entry(source.into()).or_insert(target);
                }
            }
        }
        for (at, found) in &report.constants {
            // The same file can belong to two targets, and name another `const` in each.
            let known = self.constants.entry(*at).or_insert(*found);
            if known != found {
                *known = None;
            }
        }
        for missed in &report.unresolved {
            let source = match missed.source {
                UnresolvedTypeSource::Ordinary(id) => AnyTypeId::from(id),
                UnresolvedTypeSource::Trait(id) => id.into(),
                UnresolvedTypeSource::Macro(id) => id.into(),
            };
            let items = others.target(source.uuid()).unwrap_or_default();
            let mut items = items.iter();
            match missed.source {
                UnresolvedTypeSource::Ordinary(id) => {
                    let target = items.find_map(|item| match *item {
                        AnyNodeId::Struct(id) => Some(OrdinaryTypeTargetId::from(id)),
                        AnyNodeId::Enum(id) => Some(id.into()),
                        AnyNodeId::Union(id) => Some(id.into()),
                        AnyNodeId::TypeAlias(id) => Some(id.into()),
                        _ => None,
                    });
                    if let Some(target) = target {
                        self.targets.entry(id).or_insert(target);
                        continue;
                    }
                }
                UnresolvedTypeSource::Trait(id) => {
                    let own = items.find_map(|item| TraitNodeId::try_from(*item).ok());
                    if let Some(own) = own {
                        self.traits.entry(id.into()).or_insert(own);
                        continue;
                    }
                }
                UnresolvedTypeSource::Macro(_) => {}
            }
            self.unlinked.entry(source).or_insert_with(|| {
                let all = &others.paths_here(&missed.outside);
                let mut missed = missed.clone();
                missed.outside = all.clone();
                missed
                    .outside
                    .retain(|path| others.can_be(source.uuid(), path, all));
                // By the name of its own library the item is none of another package, and which one it is is not known here.
                let is_own = |path: &Vec<String>| Some(&path[0][..]) == others.library;
                if missed.outside.iter().any(is_own) {
                    missed.outside = all.clone();
                    return missed;
                }
                // `use other::*` brings no type that `other` does not have.
                let known = self.known;
                let is_absent = |path: &Vec<String>| {
                    // The other path says the same without the glob import.
                    let is_named = |meant| all.iter().any(|path| path == meant);
                    known.has_no_type(path) || known.behind_macro(path).is_some_and(is_named)
                };
                if !missed.outside.iter().all(is_absent) {
                    missed.outside.retain(|path| !is_absent(path));
                }
                if missed
                    .outside
                    .iter()
                    .map(|path| known.named_by(path))
                    .all_equal_value()
                    .is_ok_and(|item| item.is_some())
                {
                    missed.outside.truncate(1);
                }
                missed
            });
        }
        Ok(())
    }
}

/// Where names lead that a package uses of other members of the workspace, by the import or type that has the name. These
/// are the rows of `outside_link` and `outside_gap`. What is not here is not known.
#[derive(Debug, Default, Clone)]
pub struct OutsideLinks {
    /// A name can lead to several items, such as a trait and its derive.
    pub items: HashMap<Uuid, Vec<Uuid>>,
    /// Those that a glob import of another member could have brought, but `std` does.
    pub of_std: HashSet<Uuid>,
}

/// Whether `path` is what a name of [`OutsideLinks::of_std`] means. `all` are the paths that the name has. If one of them is
/// that of a built-in type, it is the only one: `use core::arch::x86_64::*` in `std` itself brings no `u8`.
fn is_of_std(path: &[String], all: &[impl AsRef<[String]>]) -> bool {
    let is_built_in = |path: &[String]| path.starts_with(&BUILT_IN.map(str::to_string));
    match all.iter().any(|path| is_built_in(path.as_ref())) {
        true => is_built_in(path),
        false => matches!(&path[0][..], "std" | "core" | "alloc"),
    }
}

/// What the links of one member mean, among the members that a target uses.
struct Others<'m, 'a> {
    links: &'m OutsideLinks,
    items: &'m HashMap<Uuid, AnyNodeId>,
    members: &'m [&'m Member<'a>],
    /// The name of the library of the member itself.
    library: Option<&'m str>,
    /// What the target that is asked about knows, and what this member does. Both can call a package by another name.
    known: (&'m known::Known, &'m known::Known),
}

impl Others<'_, '_> {
    /// The items that the name leads to. `None` if one of them is not known.
    fn target(&self, source: Uuid) -> Option<Vec<AnyNodeId>> {
        let items = self.links.items.get(&source)?.iter();
        items.map(|id| self.items.get(id).copied()).collect()
    }

    /// Whether the name can mean what this path leads to, one of `all` that it has.
    fn can_be(&self, source: Uuid, path: &[String], all: &[Vec<String>]) -> bool {
        !self.links.of_std.contains(&source) || is_of_std(path, all)
    }

    /// Paths of this member with the names that packages have for the target.
    fn paths_here(&self, paths: &[Vec<String>]) -> Vec<Vec<String>> {
        let (here, own) = self.known;
        paths.iter().map(|path| here.path_here(own, path)).collect()
    }

    /// The traits that `use module::*` brings, and what else it can bring. `glob` is this import.
    fn add_traits_of(
        &self,
        module: ModuleNodeId,
        (import, glob): (Option<ImportNodeId>, &OutsideGlob),
        found: &mut TraitsHere,
    ) {
        let mut more = ModuleTraits::default();
        for member in self.members {
            let mut found = ModuleTraits::default();
            member.add_traits_of(module, &mut found);
            found.set_names(|path| self.known.0.path_here(member.known(), path));
            more.own.extend(found.own);
            more.outside.extend(found.outside);
            more.globs.extend(found.globs);
        }
        more.leave_out(glob);
        found.own.extend(more.own.into_iter().map(|(_, id)| id));
        let outside = more.outside.into_iter();
        found
            .outside
            .extend(outside.map(|(_, path)| (import, path)));
        let globs = more.globs.into_iter();
        found.globs.extend(globs.map(|path| (import, path)));
    }
}

/// The traits that a module of the library offers with their names there, and what can bring more. The path of a glob is empty
/// for a macro call that is not expanded.
#[derive(Debug, Default)]
pub struct ModuleTraits {
    pub own: Vec<(String, TraitNodeId)>,
    pub outside: Vec<(String, Vec<String>)>,
    pub globs: Vec<OutsideGlob>,
}

impl ModuleTraits {
    /// Puts other names in the place of those that the paths of the module have.
    fn set_names(&mut self, here: impl Fn(&[String]) -> Vec<String>) {
        for (_, path) in &mut self.outside {
            *path = here(path);
        }
        for glob in &mut self.globs {
            glob.set_names(&here);
        }
    }

    /// Leaves out what `glob`, which leads to this module, does not bring.
    pub fn leave_out(&mut self, glob: &OutsideGlob) {
        let mut unsure = Vec::new();
        self.own.retain(|(name, _)| {
            let hides = glob.hides(name, |_| None);
            if hides.is_none() {
                unsure.push(name.clone());
            }
            hides == Some(false)
        });
        self.outside
            .retain(|(name, _)| glob.hides(name, |_| None) != Some(true));
        // By this path no trait is known, so it counts as one that can be there.
        let unsure = unsure.into_iter().map(|name| {
            let path = [&glob.path[..], std::slice::from_ref(&name)].concat();
            (name, path)
        });
        self.outside.extend(unsure);
        for inner in &mut self.globs {
            inner.without.extend(glob.without.iter().cloned());
        }
    }
}

/// A package of the workspace, with the links of each target.
pub struct Member<'a> {
    graph: &'a ParsedCodeGraph,
    targets: Vec<Target<'a>>,
    /// The number of the library.
    library: Option<usize>,
    /// What the library offers.
    exports: Option<Exports>,
    links: OutsideLinks,
    /// Whether what only tests have counts for a target that is asked about.
    has_tests: bool,
}

struct Target<'a> {
    report: TypeRelationReport,
    scopes: scopes::Scopes<'a>,
}

/// A package among the members that it depends on.
pub struct Targets<'m, 'a> {
    own: &'m Member<'a>,
    others: &'m [&'m Member<'a>],
    /// See [`Member::items`], of all the others.
    items: HashMap<Uuid, AnyNodeId>,
    known: &'a known::Known,
    /// See `Impls::release_doubt`.
    doubt: Option<Doubt>,
}

impl<'m, 'a> Targets<'m, 'a> {
    fn new(own: &'m Member<'a>, others: &'m [&'m Member<'a>], known: &'a known::Known) -> Self {
        Self {
            own,
            others,
            items: others.iter().flat_map(|member| member.items()).collect(),
            known,
            doubt: None,
        }
    }

    fn all(&self) -> Result<Vec<Impls<'a>>, SynParserError> {
        let targets = 0..self.own.targets.len();
        targets.map(|at| self.impls(at)).collect()
    }

    /// The impls that the target at this position of the trees can use.
    pub fn impls(&self, at: usize) -> Result<Impls<'a>, SynParserError> {
        let own = self.own;
        let is_library = own.library == Some(at);
        let known = match is_library {
            true => self.known,
            false => self.known.beside(),
        };
        let library = own.library.filter(|_| !is_library);
        let targets = [at].into_iter().chain(library);
        let targets = targets.map(|at| (own, &own.targets[at]));
        let others = self.others.iter();
        let others = others.filter_map(|of| Some((*of, &of.targets[of.library?])));
        let parts: Vec<_> = targets.chain(others).collect();
        let mut impls = Impls::new(&parts, own.has_tests, &self.items, self.others, known)?;
        impls.has_users = is_library;
        impls.read_headers(&parts)?;
        impls.release_doubt = self.doubt.clone();
        Ok(impls)
    }
}

/// The impls of every target of a package, in the order of `trees`.
pub fn impls_of_trees<'a>(
    graph: &'a ParsedCodeGraph,
    trees: &'a [ModuleTree],
) -> Result<Vec<Impls<'a>>, SynParserError> {
    Member::read(graph, trees, OutsideLinks::default())?.impls(&[])
}

impl<'a> Member<'a> {
    pub fn read(
        graph: &'a ParsedCodeGraph,
        trees: &'a [ModuleTree],
        links: OutsideLinks,
    ) -> Result<Self, SynParserError> {
        let index = GraphIndex::new(graph);
        let library = graph.library_tree(trees).map(ModuleTree::root);
        let library = trees.iter().position(|tree| Some(tree.root()) == library);
        let resolver =
            library.map(|at| TypeRelationResolver::new(&index, &trees[at], None).keeping_std());
        let target = |tree: &'a ModuleTree, resolver: &TypeRelationResolver<'_>| {
            Ok::<_, SynParserError>(Target {
                report: resolver.resolve_type_relations()?,
                scopes: scopes::Scopes::read(tree, resolver)?,
            })
        };
        let targets = trees.iter().enumerate().map(|(at, tree)| match &resolver {
            Some(resolver) if library == Some(at) => target(tree, resolver),
            library => {
                let library = library.as_ref();
                target(
                    tree,
                    &TypeRelationResolver::new(&index, tree, library).keeping_std(),
                )
            }
        });
        let targets = targets.collect::<Result<_, _>>()?;
        let exports = exports_of_library(graph, trees)?;
        Ok(Self {
            graph,
            targets,
            library,
            exports,
            links,
            has_tests: true,
        })
    }

    /// The package as another one sees it, built without its tests.
    pub fn without_tests(mut self) -> Self {
        self.has_tests = false;
        self
    }

    /// The impls that each target can use, in the order of the trees. `others` are the members that this one depends on, also
    /// through others. What the standard library and other packages have is taken from what the package was read with
    /// ([`CrateContext::used`](crate::discovery::CrateContext::used)). Without that, ploke knows a part of the standard
    /// library.
    pub fn impls(&self, others: &[&Member<'a>]) -> Result<Vec<Impls<'a>>, SynParserError> {
        self.with_others(others).all()
    }

    /// The same for one target at a time, since the impls of all of them need much memory.
    pub fn with_others<'m>(&'m self, others: &'m [&'m Member<'a>]) -> Targets<'m, 'a> {
        let context = self.graph.crate_context.as_ref();
        let has_std = context.is_some_and(|context| context.used.std.is_some());
        let release = context.and_then(|context| context.release.as_deref());
        let doubt = match release {
            _ if has_std => None,
            Some(known::RELEASE) => None,
            Some(_) => Some(Doubt::OtherRelease),
            None => Some(Doubt::UnknownRelease),
        };
        let known = Targets::new(self, others, self.known());
        Targets { doubt, ..known }
    }

    /// What the package was read with.
    fn known(&self) -> &'a known::Known {
        let graph: &'a ParsedCodeGraph = self.graph;
        let context = graph.crate_context.as_ref();
        let record = context.and_then(|context| context.used.record());
        record.map_or_else(|| known::known(), |record| &record.0)
    }

    /// The items of its library that `path` leads to through another package, for a target beside the library.
    pub(in crate::resolve) fn items_of_library(&self, path: &[String]) -> Vec<Importable> {
        self.known().items_of_library(path)
    }

    pub fn graph(&self) -> &'a ParsedCodeGraph {
        self.graph
    }

    /// What the code of its library has that others can see, in a fixed order. rustc writes the same into the metadata of a
    /// library, whose hash is that of the crate (`crate_hash` in rustc_middle/src/hir/map.rs): the impls in a body, the type
    /// behind an `impl Trait` that a function returns, what a `const fn` computes, and what a macro makes. ploke has no answer
    /// for the last three, so their code counts as it is written.
    pub fn seen_in_code(&self) -> Result<Vec<String>, SynParserError> {
        let Some(library) = self.library else {
            return Ok(Vec::new());
        };
        let target = &self.targets[library];
        let parts = [(self, target)];
        let mut impls = Impls::new(&parts, false, &HashMap::new(), &[], self.known())?;
        impls.read_headers(&parts)?;
        let mut seen = impls.in_code.describe();

        let mut without = HashSet::new();
        for tree in &target.scopes.trees {
            without.extend(not_in_library(self.graph, tree));
        }
        let is_hidden = |header: &FnHeader, output: Option<OrdinaryTypeUseId>| {
            let is_opaque = output.is_some_and(|id| impls.links.has_opaque(id.into()));
            header.is_const || header.is_async || is_opaque
        };
        let functions = self.graph.functions().iter();
        let functions = functions.filter(|node| is_hidden(&node.header, node.return_type));
        let functions = functions.map(|node| (AnyNodeId::from(node.id), node.tracking_hash));
        let of_impls = self.graph.impls().iter().flat_map(|node| &node.methods);
        let of_traits = self.graph.traits().iter().flat_map(|node| &node.methods);
        let methods = of_impls.chain(of_traits);
        let methods = methods.filter(|node| is_hidden(&node.header, node.return_type));
        let methods = methods.map(|node| (AnyNodeId::from(node.id), node.tracking_hash));
        let macros = self.graph.macros().iter();
        let macros = macros.map(|node| (AnyNodeId::from(node.id), node.tracking_hash));
        let written = functions.chain(methods).chain(macros);
        let written = written.filter(|(id, _)| !without.contains(id));
        let mut written: Vec<_> = written
            .map(|(id, hash)| format!("{} {hash:?}", id.uuid()))
            .collect();
        written.sort_unstable();
        seen.extend(written);
        Ok(seen)
    }

    /// The items of its traits and impls.
    pub(super) fn parts(&self) -> impl Iterator<Item = AssocId> {
        let impls = self.graph.impls().iter();
        let impls = impls.map(|node| (&node.methods, &node.assoc_consts));
        let traits = self.graph.traits().iter();
        let traits = traits.map(|node| (&node.methods, &node.assoc_consts));
        impls.chain(traits).flat_map(|(methods, consts)| {
            let methods = methods.iter().map(|node| AssocId::Method(node.id));
            methods.chain(consts.iter().map(|node| AssocId::Const(node.id)))
        })
    }

    /// See [`ModuleTraits`]. Nothing if the module is in another package.
    pub(super) fn add_traits_of(&self, module: ModuleNodeId, found: &mut ModuleTraits) {
        let Some(exports) = &self.exports else {
            return;
        };
        let names = exports.names.iter();
        // What the module offers itself comes before all glob imports in it.
        let mut without = Vec::new();
        for export in names.filter(|export| export.module == module) {
            let name = &export.name;
            let hidden = match &export.to {
                ExportTo::Type(item) => {
                    if let Importable::Item(PrimaryNodeId::Trait(id)) = item {
                        found.own.push((name.clone(), *id));
                    }
                    Hidden::In(Namespace::Type)
                }
                ExportTo::Outside(path) => {
                    found.outside.push((name.clone(), path.clone()));
                    Hidden::Outside(path.clone())
                }
                ExportTo::Hidden(hidden) => hidden.clone(),
                ExportTo::Value(_) | ExportTo::Macro(_) => continue,
            };
            without.push((name.clone(), hidden));
        }
        for (_, more) in exports.more.iter().filter(|(of, _)| *of == module) {
            found.globs.push(match more {
                MoreNames::Glob(path) => OutsideGlob {
                    path: path.clone(),
                    without: without.clone(),
                },
                MoreNames::Macro | MoreNames::OnlyImpls => OutsideGlob::all(Vec::new()),
            });
        }
    }

    /// What a name in another package can lead to.
    pub(super) fn items(&self) -> impl Iterator<Item = (Uuid, AnyNodeId)> {
        let graph = self.graph;
        let trees = self.targets.iter().flat_map(|target| &target.scopes.trees);
        let modules = trees.flat_map(|tree| tree.modules().keys());
        let ids = modules.map(|id| AnyNodeId::from(*id));
        let ids = ids.chain(graph.defined_types().iter().map(|node| node.any_id()));
        let variants = graph.defined_types().iter().flat_map(|node| match node {
            TypeDefNode::Enum(node) => &node.variants[..],
            _ => &[],
        });
        let ids = ids.chain(variants.map(|node| node.id.into()));
        let ids = ids.chain(graph.traits().iter().map(|node| node.id.into()));
        let ids = ids.chain(graph.functions().iter().map(|node| node.id.into()));
        let ids = ids.chain(graph.consts().iter().map(|node| node.id.into()));
        let ids = ids.chain(graph.statics().iter().map(|node| node.id.into()));
        let ids = ids.chain(graph.macros().iter().map(|node| node.id.into()));
        ids.map(|id| (id.uuid(), id))
    }
}

fn own_traits(goals: &[Goal]) -> impl Iterator<Item = TraitNodeId> {
    goals.iter().filter_map(|goal| match goal {
        Goal::Has(_, of) => match of.key {
            TraitKey::Own(id) => Some(id),
            _ => None,
        },
        _ => None,
    })
}

impl<'a> Impls<'a> {
    /// `parts`: the target, and the libraries that it uses, which are built without their tests.
    fn new(
        parts: &[(&Member<'a>, &Target<'a>)],
        has_tests: bool,
        items: &HashMap<Uuid, AnyNodeId>,
        members: &[&Member<'a>],
        known: &'a known::Known,
    ) -> Result<Self, SynParserError> {
        let mut scopes = scopes::Scopes::default();
        let mut links = Links::new(known);
        // The library of a package is in the same graph as its other targets.
        let mut graphs: Vec<&'a ParsedCodeGraph> = Vec::new();
        for (member, target) in parts {
            let exports = member.exports.as_ref();
            let library = exports.and_then(|exports| exports.library.as_ref());
            let others = Others {
                links: &member.links,
                items,
                members,
                library: library.map(|(name, _)| &name[..]),
                known: match std::ptr::eq(member.graph, parts[0].0.graph) {
                    true => (known, known),
                    false => (known, member.known()),
                },
            };
            scopes.add(&target.scopes, &others);
            links.add_links(&target.report, &others)?;
            links.add_types_outside(target, &others);
            links.add_changed(member.graph, &target.scopes.trees);
            if !graphs
                .iter()
                .any(|graph| std::ptr::eq(*graph, member.graph))
            {
                links.add_nodes(member.graph, graphs.len());
                graphs.push(member.graph);
            }
        }
        let mut items: HashSet<AnyNodeId> = HashSet::new();
        let mut without: HashSet<AnyNodeId> = HashSet::new();
        // What is in files that no build has, and in those of which nobody knows.
        let mut off: HashSet<AnyNodeId> = HashSet::new();
        let mut open: HashSet<AnyNodeId> = HashSet::new();
        // The builds of the code that asks, and those of what not all of them have.
        let mut asks = None;
        let mut some: HashMap<AnyNodeId, There> = HashMap::new();
        // Of the target that is asked about, and of the library beside it.
        let mut words: Vec<HashSet<String>> = Vec::new();
        // The packages that the other members name.
        let mut named: HashSet<ty::PackageId> = HashSet::new();
        let contained = |tree: &ModuleTree, is_so: &dyn Fn(&ModuleNodeId) -> bool| {
            let relations = tree.tree_relations().iter();
            let relations = relations.filter_map(|relation| match relation.rel() {
                SyntacticRelation::Contains { source, target } => {
                    is_so(source).then(|| target.as_any())
                }
                _ => None,
            });
            relations.collect::<Vec<AnyNodeId>>()
        };
        for (at, (member, target)) in parts.iter().enumerate() {
            for tree in &target.scopes.trees {
                let of_modules = OfModules::new(member.graph, tree);
                let asks = *asks.get_or_insert(of_modules.of_target());
                let is_for_others = at > 0 || !has_tests;
                for (id, builds) in not_in_all(member.graph, tree, &of_modules, is_for_others) {
                    match has(builds, asks) {
                        Has::Yes => {}
                        Has::OneOfTwo => {
                            some.insert(id, builds);
                        }
                        Has::No => {
                            without.insert(id);
                        }
                    }
                }
                if at > 0 || !has_tests {
                    without.extend(not_in_library(member.graph, tree));
                } else {
                    let modules = switched_off(member.graph, tree);
                    off.extend(contained(tree, &|id| modules.contains(id)));
                    without.extend(modules.into_iter().map(AnyNodeId::from));
                }
                let modules = undecided(member.graph, tree);
                open.extend(contained(tree, &|id| modules.contains_key(id)));
                let own = named::items_of(tree, &without);
                // What can be missing names no package for certain: the build without it does not load it.
                let mut not_naming = without.clone();
                not_naming.extend(some.keys().chain(&open).copied());
                let own_words = named::items_of(tree, &not_naming);
                let mut found = named::first_words(member.graph, tree, &own_words, &not_naming);
                if !std::ptr::eq(member.graph, parts[0].0.graph) {
                    named.extend(member.known().named_by_words(&found));
                } else {
                    // Of the library beside a target, the types can be in its tests, which that target does not have.
                    let types = target.report.unresolved.iter().filter(|_| at == 0);
                    found.extend(types.filter_map(|missed| match &missed.cause {
                        Cause::OtherCrate(name) => Some(name.clone()),
                        _ => None,
                    }));
                    words.push(found);
                }
                items.extend(own);
            }
        }
        let library = parts[0].0.exports.as_ref();
        let library = library.and_then(|exports| exports.library.as_ref());
        // What the library names counts for a target beside it that names the library.
        if let Some(own) = words.first()
            && !library.is_some_and(|(name, _)| own.contains(name))
        {
            words.truncate(1);
        }
        named.extend(words.iter().flat_map(|words| known.named_by_words(words)));
        let mut unnamed = known.not_loaded(&named);
        if asks.is_none_or(|asks| asks.normal) {
            unnamed.extend(known.only_tests());
        }
        let mut in_code = InCode::read(&graphs, &items, &without)?;
        if known.is_of_source() {
            in_code.forget_unread();
        }
        let mut impls = Self {
            links,
            own: Vec::new(),
            by_trait: HashMap::new(),
            outside: ByType::default(),
            outside_of: RwLock::default(),
            places: HashMap::new(),
            if_there: HashMap::new(),
            unread: Unread::default(),
            functions: HashMap::new(),
            methods: methods::Methods::default(),
            in_code,
            has_users: true,
            unnamed,
            release_doubt: None,
            scopes,
            shared: solve::Shared::default(),
            drops: drops::Shared::default(),
            given: given::Shared::default(),
            schemes: scheme::Schemes::default(),
            limits: Limits::default(),
        };
        for graph in &graphs {
            let functions = graph.functions().iter();
            impls.functions.extend(functions.map(|n| (n.id, n)));
            for node in graph.traits() {
                impls.methods.add_trait(node);
            }
        }
        let asks = asks.unwrap_or(Builds {
            normal: true,
            test: true,
        });
        let there = |id: AnyNodeId| some.get(&id).copied().unwrap_or(asks.into());
        let builds_of = |id: AnyNodeId| there(id).builds;
        for node in graphs.iter().flat_map(|graph| graph.traits()) {
            let of_trait = builds_of(node.id.into());
            let methods = node.methods.iter().map(|own| (own.id.as_any(), &own.name));
            let consts = node
                .assoc_consts
                .iter()
                .map(|own| (own.id.as_any(), &own.name));
            for (id, name) in methods.chain(consts) {
                if has(there(id), of_trait) != Has::Yes {
                    impls.in_code.add_name(name);
                }
            }
        }
        let mut open_impls = Vec::new();
        let nodes = graphs.iter().flat_map(|graph| graph.impls());
        for node in nodes {
            // No lookup finds it, but its own code is read, and that asks where a method is.
            if off.contains(&node.id.into()) {
                impls.methods.add_items(node);
            }
            // The record has it.
            if known.is_of_source() {
                impls.methods.add_items(node);
                continue;
            }
            if !items.contains(&node.id.into()) {
                continue;
            }
            let place = impls.links.in_impl(node)?;
            let if_there = OtherBuild {
                all: impls.links.by_script_in(node),
                outside: impls.links.if_there(node, &place),
            };
            let mut assoc = HashMap::new();
            for given in &node.assoc_types {
                let has_values = given
                    .generic_params
                    .iter()
                    .any(|param| !matches!(param.kind, GenericParamKind::Lifetime { .. }));
                if let (Some(id), false) = (given.type_id, has_values) {
                    let place = impls.links.in_item(place.clone(), given.id);
                    assoc.insert(given.name.clone(), impls.links.lower(id, &place)?);
                }
            }
            let place = place.from_inside();
            let def = ImplDef {
                key: ImplKey::Own(node.id),
                lives: impls.links.lives_of_impl(node, &place)?,
                params: own_args(&node.generic_params),
                asks: impls.links.asked_in(&place)?,
                self_type: place.self_type.expect("the type of the header"),
                of_trait: place.of_trait,
                is_negative: node.is_negative,
                assoc,
            };

            // Who asks about a type or a trait has it, so an impl that is in all of their builds is there.
            let of_header = def.items().into_iter();
            let who_asks = of_header.fold(asks, |all, id| all.and(builds_of(id)));
            let is_perhaps = |id: AnyNodeId| has(there(id), who_asks) != Has::Yes;
            let perhaps = methods::AssocNode::of_impl(node).filter(|own| is_perhaps(own.any_id()));
            let perhaps: Vec<_> = perhaps.collect();
            let mut types = node.assoc_types.iter();
            let is_in_one = is_perhaps(node.id.into())
                || node.trait_type.is_some()
                    && (!perhaps.is_empty() || types.any(|own| is_perhaps(own.id.as_any())));
            let is_open = open.contains(&node.id.into());
            if is_open || is_in_one {
                let within = match is_open {
                    true => Within::Undecided(node.id),
                    false => Within::InOneBuild(node.id),
                };
                let items = methods::AssocNode::of_impl(node).map(methods::AssocNode::name);
                let items = items.chain(def.assoc.keys().map(String::as_str));
                let names: Vec<_> = items.map(str::to_string).collect();
                impls.methods.add_items(node);
                open_impls.push((node, within, names, def));
                continue;
            }
            impls.methods.add_impl(node, &perhaps);
            if !perhaps.is_empty() {
                let names = perhaps.iter().map(|own| own.name().to_string()).collect();
                open_impls.push((node, Within::InOneBuild(node.id), names, def.clone()));
            }
            if let Some(of_trait) = &def.of_trait {
                let known = impls.links.known;
                impls.methods.add_foreign(node, &of_trait.key, known);
            }
            impls.places.insert(node.id, impls.own.len());
            if !if_there.all.is_empty() {
                impls.if_there.insert(node.id, if_there);
            }
            impls.index(&def);
            impls.own.push(def);
        }

        let is_there = |package: usize, owner: MacroCallOwner| {
            let id = AnyNodeId::from(owner);
            // Of what is in an impl or trait, `items` has only that.
            let home = match PrimaryNodeId::try_from(id) {
                Ok(_) => id,
                Err(_) => named::home_of(graphs[package], id),
            };
            items.contains(&home) && !without.contains(&id)
        };
        let calls = graphs.iter().enumerate();
        let calls =
            calls.flat_map(|(at, graph)| graph.macro_calls().iter().map(move |call| (at, call)));
        for (package, call) in calls {
            // `std_source::gaps` lists the calls that stay open there, and why none of them hides an impl or a method.
            if known.lists_runs() {
                continue;
            }
            let is_open = matches!(call.outcome, CallOutcome::Gap(_))
                || is_guess(&call.outcome)
                || call.leaves_out_impl();
            if !is_open || call.keeps_signature() || without.contains(&call.id.into()) {
                continue;
            }
            if let CallPlace::Items(owner)
            | CallPlace::Derive { owner, .. }
            | CallPlace::Attribute { owner, .. } = call.place
                && let MacroCallOwner::Code(block) = owner
                && let BodyOwnerId::Function(_) | BodyOwnerId::Method(_) = block.owner
            {
                impls.unread.in_bodies.insert(call.id, owner.into());
            }
            // A derive or an attribute can put any item beside its own, just as `name!` can, if nobody knows what it makes.
            if let Some(owner) = makes_anything(call)
                && is_there(package, owner)
            {
                impls.unread.calls.push((package, call.id));
            }
            let owner = match call.place {
                CallPlace::Items(owner) => owner,
                CallPlace::Type { .. } => continue,
                CallPlace::Derive { owner, on } | CallPlace::Attribute { owner, on, .. } => {
                    let is_known = call.known_macro().is_some();
                    let on_item = OnItem {
                        call: call.id,
                        is_known,
                    };
                    // What the item says is in [`Links::changed`]. This is what there can be more of.
                    match on {
                        // A known one makes no other item, so nothing is added to the impl or trait.
                        Some(
                            AttributeInputId::Impl(_)
                            | AttributeInputId::Method(_)
                            | AttributeInputId::AssocConst(_)
                            | AttributeInputId::AssocType(_),
                        ) if is_known => continue,
                        Some(AttributeInputId::Impl(id)) => {
                            impls.unread.in_impls.insert(id, Doubt::Macro(call.id));
                            continue;
                        }
                        // The trait can get more items, and `dyn Shape` impls.
                        Some(AttributeInputId::Trait(id)) => {
                            if !is_known {
                                let in_traits = &mut impls.unread.in_traits;
                                in_traits.entry(id).or_insert(Doubt::Macro(call.id));
                            }
                            let on_items = &mut impls.unread.on_items;
                            on_items.entry(id.into()).or_default().push(on_item);
                            continue;
                        }
                        // Impls that `Drop` and `Send` ask for, and fields
                        Some(
                            AttributeInputId::Struct(_)
                            | AttributeInputId::Enum(_)
                            | AttributeInputId::Union(_),
                        ) => {
                            let item = on.expect("just matched").as_any();
                            impls.unread.on_items.entry(item).or_default().push(on_item);
                            continue;
                        }
                        // The impl or trait can get more items.
                        Some(
                            AttributeInputId::Method(_)
                            | AttributeInputId::AssocConst(_)
                            | AttributeInputId::AssocType(_),
                        ) => {
                            match owner {
                                MacroCallOwner::Impl(id) => {
                                    impls.unread.in_impls.insert(id, Doubt::Macro(call.id));
                                }
                                MacroCallOwner::Trait(id) => {
                                    impls.unread.in_traits.entry(id).or_insert(Doubt::Macro(call.id));
                                }
                                MacroCallOwner::Module(_) | MacroCallOwner::Initializer(_) | MacroCallOwner::Code(_) => {
                                    return Err(SynParserError::InternalState(format!(
                                        "{on:?} is in no impl or trait"
                                    )));
                                }
                            }
                            continue;
                        }
                        // Its parameters, what it gives and what it asks
                        Some(AttributeInputId::Function(_))
                        // What it stands for
                        | Some(AttributeInputId::TypeAlias(_))
                        // Its type. Nobody reads the value: `[u8; N]` is the same type as itself, and whether it is one with
                        // another length is a doubt.
                        | Some(AttributeInputId::Const(_) | AttributeInputId::Static(_))
                        // Its names: `ModuleNames` and the scopes of `macro_rules!` do not link them. An `extern crate` is an
                        // import too.
                        | Some(AttributeInputId::Import(_) | AttributeInputId::Macro(_)) => continue,
                        // Everything in it
                        Some(AttributeInputId::Module(_))
                        // An `extern` block, another macro call, or an item whose name occurs twice: no node, so no link
                        | None => owner,
                    }
                }
            };
            // As in `in_code::can_make_impl`: no `name!` of `std` makes an impl that is not in its brackets.
            if let CallOutcome::Gap(CallGap::OtherPackage(_)) = call.outcome
                && matches!(call.place, CallPlace::Items(_))
                && !call.has_impl
            {
                continue;
            } else if is_there(package, owner) {
                impls.unread.calls.push((package, call.id));
                match owner {
                    MacroCallOwner::Impl(id) => {
                        impls.unread.in_impls.insert(id, Doubt::Macro(call.id));
                    }
                    MacroCallOwner::Trait(id) => {
                        impls
                            .unread
                            .in_traits
                            .entry(id)
                            .or_insert(Doubt::Macro(call.id));
                    }
                    MacroCallOwner::Module(_)
                    | MacroCallOwner::Initializer(_)
                    | MacroCallOwner::Code(_) => {}
                }
            }
        }
        let nodes = &impls.links.impl_nodes;
        let has_no_trait = |id| nodes.get(&id).is_some_and(|node| node.trait_type.is_none());
        let macros = impls.unread.in_impls.iter();
        let macros = macros.filter(|(id, _)| has_no_trait(**id));
        let members = macros.map(|(id, because)| UnreadMember {
            of: *id,
            name: None,
            because: because.clone(),
        });
        impls.unread.members = members.collect();
        impls.unread.members.sort_by_key(|member| member.of);
        for (package, graph) in graphs.iter().enumerate() {
            let cfg = graph.crate_context.as_ref().map(|context| &context.cfg);
            for item in graph.unread_items() {
                let builds = cfg.map_or(asks, |cfg| cfg.builds(&item.cfgs));
                // None has what only the script could bring
                let is_asked = asks.normal && builds.normal
                    || asks.test && builds.test
                    || item.cause == UnreadCause::Script;
                if !is_asked || item.is_trait_alias() || !is_there(package, item.owner) {
                    continue;
                }
                let doubt = || Doubt::Item(item.text.clone());
                match item.owner {
                    MacroCallOwner::Impl(id) => {
                        impls.unread.in_impls.entry(id).or_insert_with(doubt);
                        if has_no_trait(id) {
                            impls.unread.members.push(UnreadMember {
                                of: id,
                                name: item.name_in_impl(),
                                because: doubt(),
                            });
                        }
                    }
                    MacroCallOwner::Trait(id) => {
                        impls.unread.in_traits.entry(id).or_insert_with(doubt);
                    }
                    // See `traits_at`
                    MacroCallOwner::Module(_) if item.perhaps_used().is_some() => {}
                    MacroCallOwner::Module(_)
                    | MacroCallOwner::Initializer(_)
                    | MacroCallOwner::Code(_) => {
                        if item.cause != UnreadCause::Script
                            || in_code::can_have_impl(&item.text, graph)
                        {
                            impls.unread.items.push((package, item.text.clone()));
                        }
                    }
                }
            }
        }
        for (node, within, names, def) in open_impls {
            let has_unread = impls.unread.in_impls.contains_key(&node.id);
            impls.in_code.add_perhaps(within, names, def, has_unread);
        }
        Ok(impls)
    }

    fn index(&mut self, def: &ImplDef) {
        // It can be about any type if the one that it names is not there.
        let is_open = match def.key {
            ImplKey::Own(id) => self.if_there.contains_key(&id),
            ImplKey::Std(_) => false,
        };
        match &def.of_trait {
            Some(of_trait) if of_trait.key.is_unread() => self.outside.add(def, is_open),
            Some(of_trait) => {
                let of_trait = self.by_trait.entry(of_trait.key.clone()).or_default();
                of_trait.add(def, is_open);
            }
            None => {}
        }
    }

    /// The types in the header of `def` that are open in a question about `asked`. In a build where a type is there that this
    /// is about, its name in the header is that type. Otherwise nobody knows what the name stands for.
    fn not_there(&self, def: &ImplDef, asked: impl IntoIterator<Item = Ty>) -> Vec<IfThere> {
        let named = match def.key {
            ImplKey::Own(id) => self.if_there.get(&id),
            ImplKey::Std(_) => None,
        };
        let Some(named) = named else {
            return Vec::new();
        };
        let asked: Vec<Ty> = asked.into_iter().collect();
        let mut open = named.all.clone();
        open.retain(|one| {
            let mut parts = asked.iter();
            named.outside.contains(one)
                || match &def.self_type {
                    Ty::Item(TypeKey::Own(own), _) if *own == one.0 => {
                        parts.next().is_none_or(|ty| self.can_be_own(ty))
                    }
                    _ => parts.any(|ty| ty.any(&mut |part| self.can_be_own(part))),
                }
        });
        for ty in asked {
            ty.any(&mut |part| {
                if let Ty::Item(TypeKey::Own(own), _) = part {
                    open.retain(|(id, _)| id != own);
                }
                false
            });
        }
        open
    }

    /// Whether it can be a type for which only this package can write an impl of a trait from elsewhere (E0117).
    fn can_be_own(&self, ty: &Ty) -> bool {
        match self.without_wrappers(ty) {
            Ty::Item(TypeKey::Std(_), _)
            | Ty::Outside { .. }
            | Ty::Builtin(_)
            | Ty::Pointer(..)
            | Ty::Slice(_)
            | Ty::Array(..)
            | Ty::Tuple(_)
            | Ty::Function { .. }
            | Ty::Never
            | Ty::Param(_) => false,
            Ty::Object(goals) => own_traits(goals).next().is_some(),
            _ => true,
        }
    }

    fn def(&self, key: ImplKey) -> &ImplDef {
        match key {
            ImplKey::Own(id) => &self.own[self.places[&id]],
            ImplKey::Std(id) => self.links.known.impl_of(id),
        }
    }

    /// The impls of this package whose trait can be this one.
    fn own_of_trait(&self, key: &TraitKey) -> impl Iterator<Item = &ImplDef> {
        let own = self.by_trait.get(key).into_iter().flat_map(ByType::all);
        let outside = self.outside_for(key, |all| all.all().collect());
        own.chain(outside).map(|key| self.def(key))
    }

    /// Those of them that can be about `ty`.
    fn own_about(&self, key: &TraitKey, ty: &Ty) -> impl Iterator<Item = &ImplDef> {
        let own = self.by_trait.get(key).into_iter();
        let own = own.flat_map(|own| own.about(ty));
        let outside = self.outside_for(key, |all| all.about(ty).collect());
        own.chain(outside).map(|key| self.def(key))
    }

    /// The impls that can be the one of `key` for `ty`.
    fn of_trait(&self, key: &TraitKey, ty: &Ty) -> impl Iterator<Item = &ImplDef> {
        let of_std = match key {
            TraitKey::Std(id) => Some(self.links.known.impls_of(*id, Some(ty))),
            _ => None,
        };
        let own = self.own_about(key, ty);
        let of_own = match key {
            TraitKey::Own(id) => Some(self.links.known.impls_of_own(*id, Some(ty))),
            _ => None,
        };
        let others = of_std.into_iter().flatten();
        let others = others.chain(of_own.into_iter().flatten());
        own.chain(others.filter(move |def| self.unnamed_of(def, (key, ty)).is_none()))
    }

    /// The package of this impl, if nothing in the target names it for certain. Whoever asks about something of a package has
    /// it: the value came from one that names it.
    fn unnamed_of(&self, def: &ImplDef, (key, ty): (&TraitKey, &Ty)) -> Option<ty::PackageId> {
        let ImplKey::Std(ty::StdId { package, .. }) = def.key else {
            return None;
        };
        if !self.unnamed.contains(&package) {
            return None;
        }
        let is_asked = matches!(key, TraitKey::Std(id) if id.package == package)
            || ty.any(
                &mut |part| matches!(part, Ty::Item(TypeKey::Std(id), _) if id.package == package),
            );
        (!is_asked).then_some(package)
    }

    /// An impl for `ty` in a package that nothing in the target names for certain.
    fn impl_of_unnamed(&self, ty: &Ty, of_trait: &TraitRef) -> Option<Doubt> {
        if self.unnamed.is_empty() {
            return None;
        }
        let known = self.links.known;
        let (of_std, of_own) = match of_trait.key {
            TraitKey::Std(id) => (Some(known.impls_of(id, Some(ty))), None),
            TraitKey::Own(id) => (None, Some(known.impls_of_own(id, Some(ty)))),
            _ => return None,
        };
        let of_std = of_std.into_iter().flatten();
        let mut all = of_std.chain(of_own.into_iter().flatten());
        let package = all.find_map(|def| {
            let package = self.unnamed_of(def, (&of_trait.key, ty))?;
            self.can_be_def(def, ty, of_trait).then_some(package)
        })?;
        Some(Doubt::Unread(known.unnamed(package)))
    }

    /// The impls of traits of other packages that can be of `key`, as `choose` takes them.
    fn outside_for(
        &self,
        key: &TraitKey,
        choose: impl Fn(&ByType) -> Vec<ImplKey>,
    ) -> Vec<ImplKey> {
        match key {
            TraitKey::Std(id) => choose(&self.outside_of(*id)),
            _ => choose(&self.outside),
        }
    }

    /// The impls of traits of other packages that can be of this one of `std`: [`Self::has_items_of`]. Code asks for the same
    /// few traits very often, so each is compared once.
    fn outside_of(&self, id: StdId) -> Arc<ByType> {
        let made = self.outside_of.read().expect("no panic").get(&id).cloned();
        made.unwrap_or_else(|| {
            let of = self.links.known.trait_of(id);
            let can_be = |key| self.has_items_of(self.def(key), of);
            let made = Arc::new(self.outside.only(can_be));
            let mut all = self.outside_of.write().expect("no panic");
            all.entry(id).or_insert(made).clone()
        })
    }

    /// Whether the impl can be of the trait `of` of `std`, which another package can pass on with a new name, as
    /// `lazy_static` does: `pub use core::ops::Deref as __Deref`. An impl has each item that its trait asks for, and no
    /// other.
    fn has_items_of(&self, def: &ImplDef, of: &known::KnownTrait) -> bool {
        let ImplKey::Own(id) = def.key else {
            return true;
        };
        let node = self.links.impl_nodes[&id];
        let items = methods::AssocNode::of_impl(node).map(methods::AssocNode::name);
        let names: Vec<_> = items.chain(def.assoc.keys().map(String::as_str)).collect();
        of.can_be_of(&names, self.unread.in_impls.contains_key(&id))
    }

    /// Whether `def` can be an impl of the auto trait `of_trait` for `ty` although its header does not say it: nobody has read
    /// what its trait is, or its type is open. Rust allows an impl of an auto trait of another package only for a struct, enum or
    /// union of the own package (E0321), and one of `Send` only with `unsafe` (E0200), but `impl !Send` never (E0198).
    fn may_replace_parts(&self, def: &ImplDef, ty: &Ty, of_trait: &TraitRef) -> bool {
        let (ImplKey::Own(id), Some(header)) = (def.key, &def.of_trait) else {
            return false;
        };
        let is_open = || {
            let def = def.opened(&self.not_there(def, [ty.clone()]));
            matches!(def.self_type, Ty::Open(_))
        };
        if !header.key.is_unread() && !is_open() {
            return false;
        }
        let (TraitKey::Std(asked), Ty::Item(TypeKey::Own(of), _)) = (&of_trait.key, ty) else {
            return false;
        };
        let is_near = self.packages_of(id.into()) == self.packages_of((*of).into());
        let asked = self.links.known.trait_of(*asked);
        is_near && (def.is_negative || self.links.impl_nodes[&id].is_unsafe == asked.is_unsafe)
    }

    /// The types in the fields of a struct, enum or union.
    fn parts_of(&self, id: OrdinaryTypeDefId, args: &[Arg]) -> Result<Vec<Ty>, SynParserError> {
        let node = self.links.def(id)?;
        let fields: Vec<_> = match node {
            TypeDefNode::Struct(node) => node.fields.iter().collect(),
            TypeDefNode::Union(node) => node.fields.iter().collect(),
            TypeDefNode::Enum(node) => node.variants.iter().flat_map(|own| &own.fields).collect(),
            TypeDefNode::TypeAlias(_) => return Err(internal(format!("{id} is an alias"))),
        };
        let place = self.links.in_def(id)?;
        let own = own_args(params_of(node));
        // The other type with this name can have other fields
        let is_open = self.links.by_script.contains(&id);
        let types = fields.into_iter().map(|field| {
            if is_open {
                return Ok(Ty::UNREAD);
            }
            let ty = self.links.lower_field(field, &place)?;
            Ok(ty.replace(&|leaf| ty::put_for(&own, args, &leaf)))
        });
        types.collect()
    }

    /// Why this package can have any impl that has no node. [`Self::hidden_impl`] has those with a header besides.
    fn hidden_in(&self, package: usize) -> Option<Doubt> {
        let item = self.unread_in(package);
        item.or_else(|| self.in_code.unread_in(package))
    }

    /// A macro call or item that can be any item of the package.
    fn unread_in(&self, package: usize) -> Option<Doubt> {
        self.unread_beside(package, |_| true)
    }

    /// The same, of the macro calls that `counts` takes.
    fn unread_beside(
        &self,
        package: usize,
        counts: impl Fn(&MacroCallNodeId) -> bool,
    ) -> Option<Doubt> {
        let mut calls = self.unread.calls.iter();
        let call = calls.find(|(of, call)| *of == package && counts(call));
        let mut items = self.unread.items.iter();
        call.map(|(_, call)| Doubt::Macro(*call)).or_else(|| {
            let item = items.find(|(of, _)| *of == package);
            item.map(|(_, text)| Doubt::Item(text.clone()))
        })
    }

    /// Why there can be a trait without a node that the code of `owner` has in scope. One of another package is in scope only
    /// by a name, and that has a doubt of its own.
    fn trait_without_node(&self, owner: CodeOwner) -> Option<Doubt> {
        let is_around = |code: AnyNodeId| {
            let own = owner.node();
            let trees = &self.scopes.trees;
            own == code
                || trees.iter().any(|tree| {
                    let home = tree.home_of(own);
                    home.is_some_and(|home| tree.code_around(home).contains(&code))
                })
        };
        let bodies = &self.unread.in_bodies;
        let item = self.unread_beside(0, |call| {
            bodies.get(call).is_none_or(|code| is_around(*code))
        });
        item.or_else(|| self.in_code.unread_beside(is_around))
    }

    fn packages(&self) -> std::ops::Range<usize> {
        0..self.in_code.packages()
    }

    /// The packages that a type or trait can be of.
    fn packages_of(&self, id: AnyNodeId) -> std::ops::Range<usize> {
        match self.links.packages.get(&id) {
            Some(own) => *own..*own + 1,
            None => self.packages(),
        }
    }

    /// The packages that can have an impl without a trait for the type `ours` of [`Self::ours_in`]. Rust allows it only in that
    /// of the type.
    fn packages_with(&self, ours: &Ty) -> Vec<usize> {
        match ours {
            Ty::Item(TypeKey::Own(id), _) => self.packages_of((*id).into()).collect(),
            Ty::Object(goals) => {
                let traits = own_traits(goals);
                traits.flat_map(|id| self.packages_of(id.into())).collect()
            }
            Ty::Outside { .. } => self.packages().skip(1).collect(),
            _ => self.packages().collect(),
        }
    }

    /// The derives and attributes that can write such an impl: those on the type or trait itself.
    fn macro_on(&self, ours: &Ty) -> Option<Doubt> {
        let on_items = &self.unread.on_items;
        let calls: Vec<_> = match ours {
            Ty::Item(TypeKey::Own(id), _) => on_items.get(&node_id(*id)).into_iter().collect(),
            Ty::Object(goals) => {
                let traits = own_traits(goals);
                traits.filter_map(|id| on_items.get(&id.into())).collect()
            }
            _ => on_items.values().collect(),
        };
        let calls = calls.into_iter().flatten();
        let calls = calls.filter(|one| self.can_implement(one, None));
        calls.map(|one| one.call).min().map(Doubt::Macro)
    }

    /// Whether the macro can make an impl of this trait, or one without a trait.
    ///
    /// The names in [`KnownMacro::traits`] do not say which traits these are. A macro writes `impl clap::Parser for Cup {}`, and
    /// where it stands `clap` can be a module with `pub use crate::Glow as Parser`. But what stands there is a trait, and not
    /// `Drop`: no known macro writes a `fn drop`, and rustc takes no impl of `Drop` without one.
    ///
    /// [`KnownMacro::traits`]: ploke_mbe::KnownMacro::traits
    fn can_implement(&self, one: &OnItem, of_trait: Option<&TraitKey>) -> bool {
        !one.is_known || of_trait.is_some_and(|key| *key != self.trait_of_std("ops", "Drop"))
    }

    /// Why the trait can have items that have no node.
    fn more_items(&self, of_trait: &TraitKey) -> Option<Doubt> {
        match of_trait {
            TraitKey::Own(id) => self.unread.in_traits.get(id).cloned(),
            TraitKey::Std(id) => self.links.known.unread_items(*id).map(Doubt::Unread),
            // Whoever asks has a doubt already: `TraitKey::has_method`.
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => None,
        }
    }

    /// The macros on the type that can make an impl of this trait for it, or change what it is.
    fn macros_on(
        &self,
        id: OrdinaryTypeDefId,
        of_trait: &TraitKey,
    ) -> impl Iterator<Item = MacroCallNodeId> {
        let own = self.unread.on_items.get(&node_id(id));
        let own = own.into_iter().flatten();
        let own = own.filter(|one| self.can_implement(one, Some(of_trait)));
        own.map(|one| one.call)
    }

    /// What `of_trait` gives as `name` if the impl does not say it.
    fn default_of(
        &self,
        name: &str,
        subject: &Ty,
        of_trait: &TraitRef,
    ) -> Result<Option<Ty>, SynParserError> {
        let id = match of_trait.key {
            TraitKey::Own(id) => id,
            TraitKey::Std(id) => {
                let known = self.links.known;
                return Ok(known.default_of(id, &of_trait.args, subject, name));
            }
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => return Ok(None),
        };
        let node = self.links.trait_node(id)?;
        let given = node.assoc_types.iter().find(|own| own.name == name);
        let place = self.links.in_trait(id)?;
        let place = match given {
            Some(given) => self.links.in_item(place, given.id),
            None => place,
        };
        if let Some(made) = place.made_type() {
            return Ok(Some(made));
        }
        let Some(default) = given.and_then(|own| own.type_id) else {
            return Ok(None);
        };
        let ty = self.links.lower(default, &place)?;
        let put = self.links.trait_values(id, &of_trait.args, subject)?;
        Ok(Some(ty.replace(&put)))
    }

    /// `goals` with what they say about supertraits.
    fn with_supertraits(&self, goals: Vec<Goal>) -> Result<Vec<Goal>, SynParserError> {
        let mut all: Vec<Goal> = Vec::new();
        // Each with the number of the goal that has it as a supertrait.
        let mut above: Vec<Option<usize>> = Vec::new();
        let mut next: Vec<_> = goals.into_iter().rev().map(|goal| (goal, None)).collect();
        while let Some((goal, below)) = next.pop() {
            if all.contains(&goal) {
                continue;
            }
            if let Goal::Has(ty, of_trait) = &goal {
                // rustc refuses a trait that is above itself (E0391).
                let mut line = std::iter::successors(below, |at| above[*at]);
                let is_circle = line
                    .any(|at| matches!(&all[at], Goal::Has(_, other) if other.key == of_trait.key));
                if !is_circle {
                    let more = self.links.supertraits(of_trait, ty)?.into_iter();
                    next.extend(more.map(|goal| (goal, Some(all.len()))));
                }
            }
            all.push(goal);
            above.push(below);
        }
        Ok(all)
    }

    /// Why there can be an impl of `of_trait` for `ty` that has no node. Rust allows one only in the package of the trait or
    /// of a type in the header. `Vec<Lamp>` is not such a type.
    fn hidden_impl(&self, (ty, of_trait): (&Ty, &TraitRef), numbers: &Numbers) -> Option<Doubt> {
        let here = self.hidden_here((ty, of_trait), numbers);
        let here = here.or_else(|| self.impl_in_code_elsewhere(ty, of_trait));
        here.or_else(|| self.impl_of_unnamed(ty, of_trait))
    }

    /// The same for the packages that are read as code.
    fn hidden_here(&self, (ty, of_trait): (&Ty, &TraitRef), numbers: &Numbers) -> Option<Doubt> {
        let is_function = self.links.known.is_function_trait(&of_trait.key);
        let args = of_trait.args.iter().filter_map(|arg| match arg {
            Arg::Type(ty) if !is_function => Some(ty),
            _ => None,
        });
        let of_part = |part: &Ty| match self.without_wrappers(part) {
            part @ (Ty::Item(TypeKey::Own(_), _) | Ty::Object(_)) => self.packages_with(part),
            Ty::Var(var) if !numbers.contains_key(var) => self.packages().collect(),
            _ => Vec::new(),
        };
        let of_key = match of_trait.key {
            TraitKey::Own(id) => self.packages_of(id.into()),
            _ => 0..0,
        };
        let parts = std::iter::once(ty).chain(args).flat_map(of_part);
        let packages: Vec<_> = of_key.chain(parts).collect();
        if packages.is_empty() {
            return None;
        }
        let mut packages = packages.into_iter();
        let hidden = packages.find_map(|package| self.hidden_in(package));
        hidden.or_else(|| self.impl_in_code(ty, of_trait))
    }

    /// Why there can be an impl of `of_trait` for `ty` that is not known.
    fn places_unread(&self, (ty, of_trait): (&Ty, &TraitRef), numbers: &Numbers) -> Vec<Doubt> {
        let mut doubts = self.places_unlisted((ty, of_trait), numbers);
        // The small table of `std` leaves impls out. With the record, each header was compared.
        if let TraitKey::Std(_) = of_trait.key
            && !self.links.known.is_whole()
            && can_be_std(ty)
        {
            let args = of_trait.args.iter().filter_map(|arg| match arg {
                Arg::Type(ty) if !self.links.known.is_function_trait(&of_trait.key) => Some(ty),
                _ => None,
            });
            for part in std::iter::once(ty).chain(args) {
                part.any(&mut |part| {
                    let doubt = match part {
                        Ty::Outside { path, .. } => Some(Doubt::ForeignType(path.clone())),
                        Ty::Open(id) => Some(Doubt::Type(*id)),
                        _ => None,
                    };
                    doubts.extend(doubt.filter(|doubt| !doubts.contains(doubt)));
                    false
                });
            }
        }
        doubts
    }

    /// Why the list of impls of `of_trait` that can be meant for `ty` is not complete. A type of another package inside of one
    /// of `std` adds none: only the packages of the trait and of the types in its arguments can have one.
    fn places_unlisted(&self, (ty, of_trait): (&Ty, &TraitRef), numbers: &Numbers) -> Vec<Doubt> {
        let mut doubts = Vec::new();
        let mut add = |doubt: Doubt| {
            if !doubts.contains(&doubt) {
                doubts.push(doubt);
            }
        };
        // Only `std` can have an impl of `Fn`.
        let is_function = self.links.known.is_function_trait(&of_trait.key);
        let args = of_trait.args.iter().filter_map(|arg| match arg {
            Arg::Type(ty) if !is_function => Some(ty),
            _ => None,
        });
        let is_deref = self.links.known.is_deref(&of_trait.key);
        let is_own_trait = matches!(of_trait.key, TraitKey::Own(_));
        if of_trait.key.is_unread() {
            add(Doubt::ForeignTrait(of_trait.key.clone()));
        }
        for part in std::iter::once(ty).chain(args.clone()) {
            match self.without_wrappers(part) {
                Ty::Outside { path, .. } if !is_own_trait && !is_function => {
                    add(Doubt::ForeignType(path.clone()));
                }
                Ty::Open(id) if !is_own_trait => add(Doubt::Type(*id)),
                _ => {}
            }
        }
        if let Ty::Open(id) = ty {
            add(Doubt::Type(*id));
        }
        if let TraitKey::Std(id) = of_trait.key
            && let of = self.links.known.trait_of(id)
            && of.is_open
            && !(of.std_path().starts_with("ops::") && has_no_call(ty))
        {
            add(Doubt::Partial(of.shown()));
        }
        // An impl is in the package of its trait or in that of a type in the header, which can only name what is below it.
        if let TraitKey::Std(id) = of_trait.key {
            let known = self.links.known;
            known.unread_beside(id).map(Doubt::Unread).map(&mut add);
            for part in std::iter::once(ty).chain(args.clone()) {
                part.any(&mut |part| {
                    if let Ty::Item(TypeKey::Std(of), _) = part
                        && of.package != id.package
                        && known.can_name(*of, id)
                    {
                        known.unread_on(*of).map(Doubt::Unread).map(&mut add);
                    }
                    false
                });
            }
        }
        self.impl_in_code_elsewhere(ty, of_trait).map(&mut add);
        self.impl_of_unnamed(ty, of_trait).map(&mut add);
        let mut has_own = is_own_trait;
        let mut others = Vec::new();
        if let TraitKey::Std(id) = of_trait.key {
            others.push(id);
        }
        for part in std::iter::once(ty).chain(args.clone()) {
            part.any(&mut |part| {
                match part {
                    Ty::Item(TypeKey::Std(of), _) => others.push(*of),
                    Ty::Item(TypeKey::Own(_), _) => has_own = true,
                    _ => {}
                }
                false
            });
        }
        if has_own {
            let unread = |of| self.links.known.unread_with_own(of);
            let unread = others.into_iter().filter_map(unread);
            unread.map(Doubt::Unread).for_each(&mut add);
        }
        if let TraitKey::Std(id) = of_trait.key
            && can_be_std(ty)
        {
            let of = self.links.known.trait_of(id);
            if of.is_partial() {
                add(Doubt::Partial(of.shown()));
            }
            for part in std::iter::once(ty).chain(args) {
                part.any(&mut |part| {
                    match part {
                        Ty::Item(TypeKey::Std(id), _) => {
                            let of = self.links.known.type_of(*id);
                            if of.is_partial() && !is_deref {
                                add(Doubt::Partial(of.shown()));
                            }
                        }
                        // `impl Read for Arc<File>`, if the list of `std` does not have `File`.
                        Ty::Outside { path, .. } if !self.links.known.is_whole() => {
                            add(Doubt::ForeignType(path.clone()));
                        }
                        _ => {}
                    }
                    false
                });
            }
        }
        self.hidden_impl((ty, of_trait), numbers)
            .into_iter()
            .for_each(&mut add);
        if let Ty::Item(TypeKey::Own(id), _) = ty {
            let calls = self.macros_on(*id, &of_trait.key);
            calls.map(Doubt::Macro).for_each(add);
        }
        doubts
    }

    /// What is behind `&`, `Box` and `Pin`, which count as their inside where Rust asks whose type it is. Of `Box<T, A>` only
    /// `T` counts, whoever the allocator is; `Pin<P>` counts as `P` (`OrphanChecker::visit_ty` in
    /// `rustc_next_trait_solver/src/coherence.rs`).
    fn without_wrappers<'t>(&self, ty: &'t Ty) -> &'t Ty {
        match ty {
            Ty::Reference(_, inner) => self.without_wrappers(inner),
            Ty::Item(TypeKey::Std(id), args) => {
                let path = self.links.known.type_of(*id).std_path();
                match (path, args.first()) {
                    ("boxed::Box" | "pin::Pin", Some(Arg::Type(inner))) => {
                        self.without_wrappers(inner)
                    }
                    _ => ty,
                }
            }
            _ => ty,
        }
    }

    // ---- Questions ----

    /// Why the type is not known, for one that is written in a signature.
    fn gap_of(&self, id: Option<OpenId>) -> Gap {
        let id = match id {
            Some(OpenId::Written(id)) => id,
            Some(OpenId::Std(id)) => return self.links.known.gap(id).clone(),
            // As a type it has a better reason: `Lamp` in `other::Shade<Lamp>`, of which nobody knows what it takes.
            Some(OpenId::Const(ConstPlace::Word(id)))
                if let Some(missed) = self.links.unlinked.get(&id)
                    && !matches!(
                        missed.cause,
                        Cause::NotFound { .. } | Cause::OtherKind(_) | Cause::ConstParam(_)
                    ) =>
            {
                id
            }
            Some(OpenId::Const(at)) => {
                let text = self.links.const_text(at);
                return text.map_or(Gap::Form, |text| Gap::constant(&text));
            }
            Some(OpenId::Code(_) | OpenId::Unread | OpenId::Macro(_) | OpenId::InCode(_))
            | None => return Gap::Form,
        };
        if let Some(missed) = self.links.unlinked.get(&id) {
            return Gap::Name(missed.path.join("::"), missed.cause.label().to_string());
        }
        match self.links.types.get(&id) {
            Some(TypeNode::Macro(node)) => Gap::Macro(node.name.clone()),
            _ => Gap::Form,
        }
    }

    /// The kind of a doubt, with the name that it is about.
    pub fn reason(&self, doubt: &Doubt) -> String {
        let missed_trait = |id: &Option<AnyTypeId>| {
            let missed = id.and_then(|id| self.links.unlinked.get(&id));
            missed.map(|of| (of.path.join("::"), of.cause.label(), &of.outside))
        };
        match doubt {
            Doubt::Type(Some(OpenId::Code(_))) => "a type in the code".to_string(),
            Doubt::Type(Some(OpenId::Macro(_))) => "macro call".to_string(),
            Doubt::Type(Some(id)) if self.links.is_by_script_at(Some(*id)) => {
                "type that the build script decides".to_string()
            }
            Doubt::Type(id) => self.gap_of(*id).to_string(),
            Doubt::Consts(..) => "constants".to_string(),
            Doubt::Kinds => "a type or a constant?".to_string(),
            Doubt::Paths(a, b) if b.is_empty() => format!("which type? {}", a.join("::")),
            Doubt::Paths(a, b) => format!("same type? {} and {}", a.join("::"), b.join("::")),
            Doubt::ForeignTrait(TraitKey::Unnamed(id)) => {
                format!("trait without one path: {:?}", missed_trait(id))
            }
            Doubt::Unnamed(id) => {
                format!(
                    "methods of a trait without one path: {:?}",
                    missed_trait(id)
                )
            }
            Doubt::ForeignTrait(TraitKey::Outside { path }) => {
                format!("trait {}", path.join("::"))
            }
            Doubt::ForeignTrait(_) => "default in a trait of std".to_string(),
            Doubt::ForeignType(path) => format!("type {}", path.join("::")),
            Doubt::Partial(path) => format!("std has more: {path}"),
            Doubt::OtherRelease => "std of another release of Rust".to_string(),
            Doubt::UnknownRelease => "the release of Rust is not known".to_string(),
            Doubt::Macro(_) => "macro call".to_string(),
            Doubt::Item(text) => format!("item that is not read: {text}"),
            Doubt::Unread(what) => what.clone(),
            Doubt::If(_) => "open type".to_string(),
            Doubt::Several => "several impls".to_string(),
            Doubt::Hidden(_) => "what is behind `impl Trait`".to_string(),
            Doubt::Kept => "what an async block keeps while it waits".to_string(),
            Doubt::Names(path) => format!("methods of {}", path.join("::")),
            Doubt::Local(name) => format!("an impl or trait inside of code has `{name}`"),

            Doubt::Within(Within::InOneBuild(_)) => {
                "an impl is only in the normal build, or only in that of the unit tests".to_string()
            }
            Doubt::Within(Within::Undecided(_)) => {
                "an impl is there or not, as the build says".to_string()
            }
            Doubt::Within(_) => "an impl can be inside of code".to_string(),
            Doubt::TooDeep => "too deep".to_string(),
            Doubt::Circle => "a circle of open types".to_string(),
            Doubt::Lifetimes => "for every lifetime?".to_string(),
            Doubt::NothingFits => "nothing fits".to_string(),
            Doubt::Dropped(_) => "what is dropped is not in the type".to_string(),
            Doubt::Signature(item) => {
                format!("what `{}` of std takes", self.links.known.name_of(*item))
            }
        }
    }

    /// With other limits, to see whether an answer comes from one.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = Limits {
            depth: limits.depth.min(63),
            ..limits
        };
        self
    }

    /// Drops the answers that were kept, to measure a question by itself.
    pub fn forget(&mut self) {
        self.shared = solve::Shared::default();
    }

    /// The number of impls in the package.
    pub fn len(&self) -> usize {
        self.own.len()
    }

    pub fn is_empty(&self) -> bool {
        self.own.is_empty()
    }

    /// `Lamp<T, N>` for the item `Lamp`.
    pub fn type_of(&self, id: OrdinaryTypeDefId) -> Result<Ty, SynParserError> {
        let place = self.links.in_def(id)?;
        match (self.links.def(id)?, place.self_type.clone()) {
            (TypeDefNode::TypeAlias(node), _) => self.links.lower(node.type_id, &place),
            (_, own) => own.ok_or_else(|| internal(format!("{id} has no type"))),
        }
    }

    /// The trait `id` with `args` for its parameters.
    pub fn trait_with(&self, id: TraitNodeId, args: Vec<Arg>) -> TraitRef {
        TraitRef {
            key: self.links.known.key_of_trait(id),
            args,
            lives: lives::Lives::NONE,
        }
    }

    /// The trait of `std` at `path`, such as `fmt::Debug`. `None` if ploke does not know it.
    pub fn std_trait(&self, path: &str, args: Vec<Ty>, subject: &Ty) -> Option<TraitRef> {
        let path = format!("std::{path}");
        let path: Vec<_> = path.split("::").map(str::to_string).collect();
        let id = self.links.known.trait_at(&path)?;
        Some(TraitRef {
            key: TraitKey::Std(id),
            args: self.links.known.trait_args_of(id, args, subject),
            lives: lives::Lives::NONE,
        })
    }

    /// The path that a trait of `std` has in all answers, if `path` leads to one: `std::clone::Clone` for
    /// `core::prelude::v1::Clone`.
    pub fn std_trait_at(&self, path: &[String]) -> Option<Vec<String>> {
        let id = self.links.known.trait_at(path)?;
        Some(self.links.known.trait_of(id).full_path())
    }

    /// What the parameters of an item can be relied on to have, with all supertraits. `None` if the item is unknown.
    pub fn bounds_in(&self, owner: GenericParamOwnerId) -> Result<Vec<Goal>, SynParserError> {
        let place = self.place_in(owner)?;
        let mut goals = self.links.asked_in(&place)?;
        if let (Some(own @ Ty::Param(_)), Some(of_trait)) = (place.self_type, place.of_trait) {
            goals.push(own.has(of_trait));
        }
        self.with_supertraits(goals)
    }

    /// What an item asks of types in `<T: Shape>` and `where`.
    pub fn asked_by(&self, owner: GenericParamOwnerId) -> Result<Vec<Goal>, SynParserError> {
        self.links.asked_in(&self.place_in(owner)?)
    }

    /// The type written as `id` in the signature of `owner`.
    pub fn type_in(
        &self,
        owner: GenericParamOwnerId,
        id: OrdinaryTypeUseId,
    ) -> Result<Ty, SynParserError> {
        self.links.lower(id, &self.place_in(owner)?)
    }

    fn place_in(&self, owner: GenericParamOwnerId) -> Result<Place<'a>, SynParserError> {
        match owner {
            GenericParamOwnerId::Trait(id) => self.links.in_trait(id),
            GenericParamOwnerId::Impl(id) => self.links.in_impl(self.links.impl_nodes[&id]),
            GenericParamOwnerId::Struct(id) => self.links.in_def(id.into()),
            GenericParamOwnerId::Enum(id) => self.links.in_def(id.into()),
            GenericParamOwnerId::Union(id) => self.links.in_def(id.into()),
            GenericParamOwnerId::TypeAlias(id) => self.links.in_def(id.into()),
            other => Err(internal(format!("no place for {other:?} yet"))),
        }
    }

    /// Whether `ty` has `of_trait`, if `known` holds.
    pub fn holds(
        &self,
        known: &[Goal],
        ty: &Ty,
        of_trait: &TraitRef,
    ) -> Result<Answer, SynParserError> {
        let mut solver = Solver::new(self, known);
        let choice = solver.choose(ty, of_trait)?;
        if let (Some(doubt), Choice::Found { .. } | Choice::No) = (&self.release_doubt, &choice) {
            return Ok(Answer::Undecided(vec![doubt.clone()]));
        }
        Ok(match choice {
            Choice::Found { by, more, .. } => {
                // The question itself is asked again, so that a circle through it is seen.
                drop(more);
                let mut solver = Solver::new(self, known);
                match solver.prove(vec![ty.clone().has(of_trait.clone())])? {
                    Eval::Yes => Answer::Yes(match by {
                        By::Impl(key) => Proof::Impl(key),
                        By::Bound => Proof::Bound,
                        By::Language => Proof::Language,
                    }),
                    Eval::No => Answer::No,
                    Eval::Maybe(doubts) => Answer::Undecided(doubts),
                }
            }
            Choice::No => Answer::No,
            Choice::Maybe(doubts) => Answer::Undecided(doubts),
        })
    }

    /// `ty` with the value of each `<Lamp as Shape>::Unit` in it that has one, if `known` holds.
    pub fn normal(
        &self,
        known: &[Goal],
        ty: &Ty,
    ) -> Result<ploke_core::Answer<Ty, Doubt>, SynParserError> {
        let (ty, _) = self.normal_with_steps(known, ty)?;
        Ok(self.as_far_as_known(ploke_core::Answer::All(ty)))
    }

    /// [`Self::normal`] and what it took, as if the release of Rust were known.
    pub fn normal_with_steps(
        &self,
        known: &[Goal],
        ty: &Ty,
    ) -> Result<(Ty, Spent), SynParserError> {
        let mut solver = Solver::new(self, known);
        let ty = solver.normal(ty)?;
        Ok((ty, solver.spent))
    }

    /// Whether all of `goals` hold, if `known` does. `None` if that is not decided, with the reasons.
    pub fn hold(
        &self,
        known: &[Goal],
        goals: &[Goal],
    ) -> Result<Result<bool, Vec<Doubt>>, SynParserError> {
        Ok(self.hold_with_steps(known, goals)?.0)
    }

    /// [`Self::hold`] and what it took.
    #[allow(clippy::type_complexity)]
    pub fn hold_with_steps(
        &self,
        known: &[Goal],
        goals: &[Goal],
    ) -> Result<(Result<bool, Vec<Doubt>>, Spent), SynParserError> {
        let mut solver = Solver::new(self, known);
        let answer = match (solver.prove(goals.to_vec())?, &self.release_doubt) {
            (Eval::Maybe(doubts), _) => Err(doubts),
            (_, Some(doubt)) => Err(vec![doubt.clone()]),
            (Eval::Yes, None) => Ok(true),
            (Eval::No, None) => Ok(false),
        };
        Ok((answer, solver.spent))
    }

    /// The impls that apply to `asked`, in the order of the graph.
    pub fn applying_to(&self, asked: &Ty) -> Result<Vec<Applying>, SynParserError> {
        let mut found = Vec::new();
        for def in &self.own {
            found.extend(self.applying(def, asked)?);
        }
        let doubts = found.iter_mut().map(|of: &mut Applying| &mut of.doubts);
        doubts.for_each(|doubts| doubts.extend(self.release_doubt.clone()));
        Ok(found)
    }

    fn applying(&self, def: &ImplDef, asked: &Ty) -> Result<Option<Applying>, SynParserError> {
        let ImplKey::Own(imple) = def.key else {
            return Ok(None);
        };
        let mut solver = Solver::new(self, &[]);
        // The parameters of the asked type are open, and get their names back in the answer.
        let mut names = Vec::new();
        asked.any(&mut |part| {
            part.add_params(&mut names);
            false
        });
        let vars: Vec<Arg> = names.iter().map(|name| solver.new_var_for(name)).collect();
        let open = asked.replace(&|leaf| ty::put_for(&names, &vars, &leaf));
        let named = |leaf: ty::Leaf<'_>| ty::put_for(&vars, &names, &leaf);
        // `struct Lamp<T: Shine>(T);`: only for these is there a `Lamp<T>`.
        if let Ty::Item(TypeKey::Own(id), args) = &open {
            let own = own_args(params_of(self.links.def(*id)?));
            let goals = self.links.asked_in(&self.links.in_def(*id)?)?;
            let goals = self.with_supertraits(goals)?.into_iter();
            let open = |goal: Goal| goal.replace(&|leaf| ty::put_for(&own, args, &leaf));
            solver.of_vars = goals.map(open).collect();
        }

        let not_there = self.not_there(def, [solver.resolve(&open)]);
        let def = &*def.opened(&not_there);
        let values = solver.with_vars(def);
        let put = |leaf: ty::Leaf<'_>| match leaf {
            ty::Leaf::Param(key) => values.get(key).cloned(),
            ty::Leaf::Var(_) | ty::Leaf::ConstVar(_) => None,
        };
        let Some(mut doubts) = solver.equate(&def.self_type.replace(&put), &open)? else {
            return Ok(None);
        };
        let goals = def.asks.iter().map(|goal| goal.replace(&put)).collect();
        let more = match solver.prove(goals)? {
            Eval::Yes => Vec::new(),
            Eval::No => return Ok(None),
            Eval::Maybe(more) => more,
        };
        let mut conditions = Vec::new();
        for doubt in more {
            match doubt {
                Doubt::If(goal) => conditions.push(solver.resolve_goal(&goal).replace(&named)),
                doubt if !doubts.contains(&doubt) => doubts.push(doubt),
                _ => {}
            }
        }
        let mut only_for = Vec::new();
        for (name, var) in names.iter().zip(&vars) {
            let (Arg::Type(Ty::Param(ParamKey::Own(id)))
            | Arg::Const(Const::Param(ParamKey::Own(id)))) = name
            else {
                continue;
            };
            let value = match solver.resolve_arg(var) {
                Arg::Type(ty) => Arg::Type(solver.normal(&ty)?),
                value => value,
            };
            let value = value.replace(&named);
            if value != *name && !matches!(value, Arg::Type(Ty::Var(_)) | Arg::Const(Const::Var(_)))
            {
                only_for.push((*id, value));
            }
        }
        Ok(Some(Applying {
            imple,
            is_blanket: matches!(def.self_type, Ty::Param(_)),
            only_for,
            conditions,
            doubts,
        }))
    }
}
