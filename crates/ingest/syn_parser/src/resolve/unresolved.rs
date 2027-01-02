//! What could not be linked to a definition in the crate, and why.
//!
//! Linking gives either a relation or an entry here. The cause is worked out only after linking has
//! failed, so it adds nothing to the names that do resolve.

use std::collections::{HashMap, HashSet};

use fxhash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::discovery::TargetKind;
use crate::error::SynParserError;
use crate::parser::code::Front;
use crate::parser::{
    ParsedCodeGraph,
    bodies::BlockKey,
    expand::Builds,
    graph::{GraphAccess, GraphNode},
    nodes::{
        AnyNodeId, AnyTypeId, AsAnyNodeId, AssocTypeNodeId, Attribute, CallGap, CallOutcome,
        CallPlace, EnumNode, EnumNodeId, FieldNode, GenericParamNodeId, GenericParamOwnerId,
        ImplNode, ImplNodeId, ImportKind, ImportNode, ImportNodeId, InitializerId, ItemSpan,
        MacroCallNodeId, MacroCallOwner, MacroKind, MacroNode, MacroNodeId, MacroTypeId,
        ModuleKind, ModuleNodeId, OrdinaryTypeSourceId, PrimaryNodeId, StructNode, TraitNode,
        TraitNodeId, TraitRefId, TypeDefNode, UnreadCause, UnreadItem, VariantNode, VariantNodeId,
    },
    relations::SyntacticRelation,
    types::{GenericParamNode, TypeNode, VisibilityKind, WherePredicate},
};

use super::{
    RelationIndexer,
    builds::{Conditional, Doubts, Has, OfModules, There, conditional, has, is_guess},
    module_tree::ModuleTree,
    switched_off::{not_for_others, switched_off, undecided},
};

pub mod outside;
mod perhaps_there;
pub(super) mod traits_here;
mod ways;

use outside::{FORMAT, OutsidePath};
use perhaps_there::{PerhapsNamed, PerhapsThere};
use ways::{Ways, sees_all_of, through};

const MAX_IMPORT_CHAIN_DEPTH: usize = 100;

/// A `use` that brings no item of this crate into scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedImport {
    pub import: ImportNodeId,
    pub cause: Cause,
    /// What it can mean in dependencies.
    pub outside: Vec<OutsidePath>,
}

/// A path in type position that was not linked to a definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedType {
    pub source: UnresolvedTypeSource,
    pub path: Vec<String>,
    pub cause: Cause,
    /// What it can mean in dependencies.
    pub outside: Vec<OutsidePath>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum UnresolvedTypeSource {
    Ordinary(OrdinaryTypeSourceId),
    Trait(TraitRefId),
    Macro(MacroTypeId),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Cause {
    /// A type of the language itself, such as `u8`.
    Builtin,
    /// The same, unless a glob import brings a type with this name from another package. Which of the two is known when
    /// that package is.
    MaybeBuiltin,
    /// Defined in another crate, which is not parsed. Names of the standard prelude are in `std`.
    OtherCrate(String),
    /// Depends on the type of something: `<Vec<u8>>::Out`.
    NeedsTypes,
    /// `T::Out` or `<T as Trait>::Out`. The traits of the package that `T` must have do not declare `Out`, so one of these
    /// does, which have no link. Why not is told for each of them.
    UnlinkedTraits(Vec<TraitRefId>),
    /// `T::Out`, where every trait that `T` must have is known and none declares `Out`.
    NoAssocType,
    /// `T::Out`, where several of these traits declare `Out`. An error in rustc.
    Ambiguous(Vec<AssocTypeNodeId>),
    /// `N` in `Array<N>` is a constant parameter. The link to it is not made yet.
    ConstParam(GenericParamNodeId),
    /// `Self` in this trait: a type parameter that every trait has, and that the graph has no node for.
    TraitSelf(TraitNodeId),
    /// `Self` in this impl, which is for a type that is no item: `&T`, `[T; N]` or `(A, B)`. The header says which.
    HeaderSelf(ImplNodeId),
    /// A macro call in place of a type. What it expands to is not known.
    Macro,
    /// The path goes on inside an item that is not a module, such as `Enum::Variant`.
    InsideItem(PrimaryNodeId),
    /// The path leads to an item of a kind that does not fit, such as a function in place of a type.
    OtherKind(PrimaryNodeId),
    /// The name is brought in by an import that has a link, but not to something that fits.
    ThroughImport(ImportNodeId),
    /// `module` has macro calls that are not expanded, or items that are not read, and they may define the name. Without them
    /// it has none, or one of a glob import, which an item hides.
    MaybeFromMacro { module: ModuleNodeId },
    /// `module` has no such name. It has glob imports that may bring it in.
    MaybeFromGlob { module: ModuleNodeId },
    /// The code that names it is in this module, which no build has: `#![cfg(windows)]` elsewhere. Or what has the name is in
    /// this module, and nobody knows whether that is there. See [`super::switched_off`] and [`super::builds`].
    SwitchedOff { module: ModuleNodeId },
    /// What has the name is in this module, and only one of two builds has it: the normal one, or that of the unit tests. The
    /// code that names it is in both. See [`super::builds`].
    InOneBuild { module: ModuleNodeId },
    /// `module` has no such name, and nothing in it explains why.
    NotFound { module: ModuleNodeId },
    /// The definition is there and was not linked, which is a fault in ploke.
    Missed(PrimaryNodeId),
    /// The name has several meanings in this module. rustc takes just one, so each is for another build, or one of them is
    /// for a macro.
    Several { module: ModuleNodeId },
}

impl Cause {
    /// A short name, for counting.
    pub fn label(&self) -> &'static str {
        match self {
            Cause::Builtin => "builtin",
            Cause::MaybeBuiltin => "builtin?",
            Cause::OtherCrate(_) => "other crate",
            Cause::NeedsTypes => "needs types",
            Cause::UnlinkedTraits(_) => "trait without link",
            Cause::NoAssocType => "no such associated type",
            Cause::Ambiguous(_) => "several candidates",
            Cause::ConstParam(_) => "const parameter",
            Cause::TraitSelf(_) => "trait `Self`",
            Cause::HeaderSelf(_) => "`Self` of a header",
            Cause::Macro => "macro",
            Cause::InsideItem(_) => "inside item",
            Cause::OtherKind(_) => "other kind",
            Cause::ThroughImport(_) => "through import",
            Cause::MaybeFromMacro { .. } => "macro?",
            Cause::MaybeFromGlob { .. } => "glob?",
            Cause::SwitchedOff { .. } => "switched off?",
            Cause::InOneBuild { .. } => "in one build",
            Cause::NotFound { .. } => "not found",
            Cause::Missed(_) => "missed",
            Cause::Several { .. } => "several candidates",
        }
    }
}

/// The namespaces of Rust that a name is in. `mod lamp` and `fn lamp` can stand side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Namespaces {
    types: bool,
    values: bool,
    macros: bool,
}

impl Namespaces {
    const NONE: Self = Self::new(false, false, false);
    const TYPES: Self = Self::new(true, false, false);
    const VALUES: Self = Self::new(false, true, false);
    const MACROS: Self = Self::new(false, false, true);
    const ALL: Self = Self::new(true, true, true);

    const fn new(types: bool, values: bool, macros: bool) -> Self {
        Self {
            types,
            values,
            macros,
        }
    }

    /// `struct Lamp;` and `struct Lamp(u8);` are values too.
    fn of_struct(node: &StructNode) -> Self {
        Self::new(true, !node.has_braces, false)
    }

    /// As for structs, except that a variant without a value is only a type: `Dim { level: u8 }`.
    pub(super) fn of_variant(node: &VariantNode) -> Self {
        Self::new(true, !node.has_braces, false)
    }

    pub(super) fn has(self, namespace: Namespace) -> bool {
        match namespace {
            Namespace::Type => self.types,
            Namespace::Value => self.values,
            Namespace::Macro => self.macros,
        }
    }
}

/// A name can stand for one item in each of these, as in rustc.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Namespace {
    Type,
    Value,
    Macro,
}

impl Namespace {
    pub(super) const ALL: [Self; 3] = [Self::Type, Self::Value, Self::Macro];
}

/// What an import can bring in: an item, or a variant, which only its enum contains.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub enum Importable {
    Item(PrimaryNodeId),
    Variant(VariantNodeId),
}

impl From<PrimaryNodeId> for Importable {
    fn from(id: PrimaryNodeId) -> Self {
        Self::Item(id)
    }
}

impl Importable {
    /// The link from this to the import that brings it in.
    pub(super) fn brought_in_by(self, target: ImportNodeId) -> SyntacticRelation {
        match self {
            Self::Item(source) => SyntacticRelation::ImportedBy { source, target },
            Self::Variant(source) => SyntacticRelation::VariantImportedBy { source, target },
        }
    }

    /// The source of a link that [`Self::brought_in_by`] makes.
    pub(super) fn of_link(link: &SyntacticRelation) -> Option<Self> {
        match link {
            SyntacticRelation::ImportedBy { source, .. } => Some(Self::Item(*source)),
            SyntacticRelation::VariantImportedBy { source, .. } => Some(Self::Variant(*source)),
            _ => None,
        }
    }

    pub(super) fn item(self) -> Option<PrimaryNodeId> {
        match self {
            Self::Item(id) => Some(id),
            Self::Variant(_) => None,
        }
    }

    pub fn as_any(self) -> AnyNodeId {
        match self {
            Self::Item(id) => id.as_any(),
            Self::Variant(id) => id.into(),
        }
    }
}

struct Named<'a> {
    name: &'a str,
    visibility: &'a VisibilityKind,
    namespaces: Namespaces,
    cfgs: &'a [String],
    /// What a struct needs besides, to be named as a value.
    constructor: Constructor<'a>,
}

/// `Lamp` in `Lamp(1)` is a name of its own, which only those can use who may see each field.
#[derive(Default)]
struct Constructor<'a> {
    /// The fields that are not `pub`.
    hidden: Vec<&'a FieldNode>,
    /// `#[non_exhaustive]`: no other crate can use it.
    is_non_exhaustive: bool,
}

impl<'a> Constructor<'a> {
    fn of_struct(node: &'a StructNode) -> Self {
        if node.has_braces {
            return Self::default();
        }
        let fields = node.fields.iter();
        Self {
            hidden: fields
                .filter(|field| field.visibility != VisibilityKind::Public)
                .collect(),
            is_non_exhaustive: is_non_exhaustive(&node.attributes),
        }
    }
}

fn is_non_exhaustive(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|own| own.name == "non_exhaustive")
}

/// Whether something may be named.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sight {
    Yes,
    No,
    /// It depends on a field that perhaps no build has.
    Unknown,
}

impl Sight {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::No, _) | (_, Self::No) => Self::No,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            _ => Self::Yes,
        }
    }

    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::Yes, _) | (_, Self::Yes) => Self::Yes,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            _ => Self::No,
        }
    }
}

/// What an item declares in `<..>` and asks for in `where`.
#[derive(Clone, Copy)]
pub(super) struct Generics<'a> {
    pub(super) params: &'a [GenericParamNode],
    pub(super) predicates: &'a [WherePredicate],
}

/// What the lookups of every module tree need to know about the graph.
pub(crate) struct GraphIndex<'a> {
    pub(super) graph: &'a ParsedCodeGraph,
    pub(super) type_by_id: FxHashMap<AnyTypeId, &'a TypeNode>,
    pub(super) impls: FxHashMap<ImplNodeId, &'a ImplNode>,
    pub(super) traits: FxHashMap<TraitNodeId, &'a TraitNode>,
    pub(super) generics: FxHashMap<GenericParamOwnerId, Generics<'a>>,
    pub(super) generic_params: FxHashMap<GenericParamNodeId, &'a GenericParamNode>,
    items: FxHashMap<PrimaryNodeId, Named<'a>>,
    pub(super) enums: FxHashMap<EnumNodeId, &'a EnumNode>,
    variants: FxHashMap<VariantNodeId, (EnumNodeId, &'a VariantNode)>,
    imports: FxHashMap<ImportNodeId, &'a ImportNode>,
    /// Each `macro_rules!`. Unlike other items, it is not named by the path of its module.
    macro_rules: FxHashMap<MacroNodeId, &'a MacroNode>,
    /// Where each macro call stands.
    call_spans: FxHashMap<MacroCallNodeId, ItemSpan>,
    /// Those that can have names which nobody has read: a macro call in it is not expanded, or an item is not read.
    with_unread: FxHashSet<ModuleNodeId>,
    /// Those among them where what is not read can define a name that is known by a glob import. Not for a macro that makes only
    /// impls: [`KnownMacro`](ploke_mbe::KnownMacro).
    hides_globs: FxHashSet<ModuleNodeId>,
    /// The names that can be there without a node, by the module or block.
    perhaps_there: FxHashMap<Scope, Vec<PerhapsThere>>,
    /// The enums of which only the build script could say that they are there as they are.
    open_enums: FxHashSet<EnumNodeId>,
    /// What [`UnreadItem::perhaps_used`](crate::parser::nodes::UnreadItem::perhaps_used) has for each module.
    perhaps_used: FxHashMap<ModuleNodeId, Vec<Vec<String>>>,
    /// The names of primitive types that an item or import of the package has too, or can have.
    shadowed: FxHashSet<&'static str>,
    /// The name of the library in this package, by which its programs and tests import it.
    own_library: Option<String>,
    conditional: Conditional,
    /// Whether a macro of another package, or one that ploke does not know, has written a `use`.
    pub(super) has_foreign_use: bool,
}

/// Who asks for a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AskedBy {
    Code,
    /// The type of a field or signature, or a trait in a header. Stays open: what an unread macro can make does not count here.
    Type,
    /// The first name in the path of a `use`, as in `use Mode::go`. rustc refuses it if a macro makes an item with this name and a
    /// glob import, a module around the block or a package has the name too (E0659, `AmbiguityKind` in `rustc_resolve`). A derive
    /// or an attribute on the item is such a macro. So what has no node and can have any name does not count here: it is a macro
    /// call, or an item that only a macro can read. For a newer syntax of a module or an enum, syn refuses the whole file.
    Use,
    /// Any other name in such a path, as in `use self::Mode::go` and `use low::Mode::go`, and each one in edition 2015. There
    /// rustc takes the item that a macro makes, and says nothing.
    UseInside,
}

impl<'a> GraphIndex<'a> {
    pub(crate) fn new(graph: &'a ParsedCodeGraph) -> Self {
        let mut items = FxHashMap::default();
        let mut add = |id: PrimaryNodeId, node: &'a dyn GraphNode, namespaces| {
            let (name, visibility) = (node.name(), node.visibility());
            let named = Named {
                name,
                visibility,
                namespaces,
                cfgs: node.cfgs(),
                constructor: Constructor::default(),
            };
            items.insert(id, named);
        };
        for node in graph.functions() {
            add(node.id.into(), node, Namespaces::VALUES);
        }
        for node in graph.consts() {
            add(node.id.into(), node, Namespaces::VALUES);
        }
        for node in graph.statics() {
            add(node.id.into(), node, Namespaces::VALUES);
        }
        for node in graph.macros() {
            add(node.id.into(), node, Namespaces::MACROS);
        }
        for node in graph.traits() {
            add(node.id.into(), node, Namespaces::TYPES);
        }
        for node in graph.modules() {
            add(node.id.into(), node, Namespaces::TYPES);
        }
        for node in graph.defined_types() {
            let namespaces = match node {
                TypeDefNode::Struct(node) => Namespaces::of_struct(node),
                _ => Namespaces::TYPES,
            };
            if let Ok(id) = PrimaryNodeId::try_from(node.any_id()) {
                add(id, node, namespaces);
            }
        }
        // What an import takes up depends on what it leads to.
        for node in graph.use_statements() {
            add(node.id.into(), node, Namespaces::NONE);
        }
        for node in graph.defined_types() {
            if let TypeDefNode::Struct(node) = node
                && let Some(named) = items.get_mut(&node.id.into())
            {
                named.constructor = Constructor::of_struct(node);
            }
        }
        let imports = graph.use_statements().iter().map(|n| (n.id, n)).collect();
        let enums: FxHashMap<_, _> = graph
            .defined_types()
            .iter()
            .filter_map(|node| match node {
                TypeDefNode::Enum(node) => Some((node.id, node)),
                _ => None,
            })
            .collect();
        let doubts = Doubts::of(graph);
        let open_enums = enums.values();
        let open_enums = open_enums.filter(|node| doubts.has(&node.cfgs, node.span));
        let open_enums = open_enums.map(|node| node.id).collect();
        let variants = enums.values().flat_map(|of| {
            let variants = of.variants.iter();
            variants.map(|node| (node.id, (of.id, node)))
        });
        let variants = variants.collect();
        let macro_rules = graph.macros().iter();
        let macro_rules = macro_rules.filter(|node| node.kind == MacroKind::DeclarativeMacro);
        let home_of = |item: &UnreadItem| match (item.cause, item.owner) {
            // The name of the module itself is known.
            (UnreadCause::NoFile(module), _) => Some(module),
            (UnreadCause::Syntax | UnreadCause::Script, MacroCallOwner::Module(module)) => {
                Some(module)
            }
            (UnreadCause::Syntax | UnreadCause::Script, _) => None,
        };
        let items_unread = graph.unread_items().iter();
        let items_unread = items_unread
            .filter(|item| !item.is_trait_alias())
            .filter_map(home_of);
        let items_unread: Vec<_> = items_unread.collect();
        let calls_unread = graph
            .macro_calls()
            .iter()
            // A built-in derive makes nothing with a name, also when it fails.
            .filter(|call| match &call.outcome {
                CallOutcome::Gap(gap) => !matches!(gap, CallGap::Derive(_)),
                outcome => is_guess(outcome),
            })
            .filter_map(|call| match call.place {
                // The item is there as it is written. That would excuse each wrong name beside an `#[instrument]`.
                CallPlace::Attribute { on: Some(_), .. } => None,
                CallPlace::Items(owner)
                | CallPlace::Derive { owner, .. }
                | CallPlace::Attribute {
                    owner, on: None, ..
                } => match owner {
                    MacroCallOwner::Module(module) => Some((module, call.known_macro().is_some())),
                    // Only the block sees what is defined there.
                    MacroCallOwner::Impl(_)
                    | MacroCallOwner::Trait(_)
                    | MacroCallOwner::Initializer(_)
                    | MacroCallOwner::Code(_) => None,
                },
                // It defines nothing.
                CallPlace::Type { .. } => None,
            })
            .collect::<Vec<_>>();
        let own = calls_unread.iter().map(|(module, _)| *module);
        let with_unread = own.chain(items_unread.iter().copied()).collect();
        let with_items = calls_unread.iter().filter(|(_, only_impls)| !only_impls);
        let with_items = with_items.map(|(module, _)| *module);
        let hides_globs = with_items.chain(items_unread).collect();
        let mut perhaps_used = FxHashMap::<_, Vec<_>>::default();
        for item in graph.unread_items() {
            if let (MacroCallOwner::Module(module), Some(paths)) = (item.owner, &item.perhaps_used)
            {
                let known = perhaps_used.entry(module).or_default();
                known.extend(paths.iter().cloned());
            }
        }
        let perhaps_there = names_without_node(graph);
        let mut shadowed: FxHashSet<_> = BUILTIN_TYPES
            .into_iter()
            .filter(|name| {
                let mut all = perhaps_there.values().flatten();
                all.any(|own| own.can_be(name, Namespace::Type))
            })
            .collect();
        let generics = generics_of_owners(graph);
        let params = generics.values().flat_map(|generics| generics.params);
        let types = graph.type_graph().iter();
        shadowed.extend(items.values().filter_map(|item| {
            let mut names = BUILTIN_TYPES.into_iter();
            names.find(|name| *name == item.name)
        }));
        let calls = graph.macro_calls().iter();
        let context = graph.crate_context.as_ref();
        Self {
            graph,
            type_by_id: types.map(|node| (node.id(), node)).collect(),
            impls: graph.impls().iter().map(|n| (n.id, n)).collect(),
            generic_params: params.map(|param| (param.id, param)).collect(),
            traits: graph.traits().iter().map(|n| (n.id, n)).collect(),
            generics,
            shadowed,
            items,
            enums,
            variants,
            open_enums,
            imports,
            macro_rules: macro_rules.map(|node| (node.id, node)).collect(),
            call_spans: calls.map(|call| (call.id, call.span)).collect(),
            with_unread,
            hides_globs,
            perhaps_there,
            perhaps_used,
            own_library: context.and_then(|context| {
                let mut targets = context.targets.iter();
                let library = targets.find(|target| target.kind == TargetKind::Lib)?;
                Some(library.name.replace('-', "_"))
            }),
            conditional: conditional(graph),
            has_foreign_use: has_foreign_use(graph),
        }
    }
}

/// See [`GraphIndex::has_foreign_use`].
fn has_foreign_use(graph: &ParsedCodeGraph) -> bool {
    let calls: FxHashMap<_, _> = graph
        .macro_calls()
        .iter()
        .map(|call| (call.id, call))
        .collect();
    let is_foreign = |call: MacroCallNodeId| {
        let mut next = Some(call);
        while let Some(id) = next {
            let Some(call) = calls.get(&id) else {
                return true;
            };
            // `include!` has no definition, and brings in the words of a file of the package.
            let is_own =
                call.package.is_none() && (call.definition.is_some() || call.included.is_some());
            if !is_own {
                return true;
            }
            next = call.outer;
        }
        false
    };
    graph.use_statements().iter().any(|node| match node.span {
        ItemSpan::Written { .. } => false,
        ItemSpan::Made { call, .. } => is_foreign(call),
    })
}

/// What [`GraphIndex::perhaps_there`] has.
fn names_without_node(graph: &ParsedCodeGraph) -> FxHashMap<Scope, Vec<PerhapsThere>> {
    let cfg = graph.crate_context.as_ref().map(|context| &context.cfg);
    let mut found = FxHashMap::<_, Vec<_>>::default();
    let scope_of = |owner| match owner {
        MacroCallOwner::Module(id) => Some(Scope::Module(id)),
        MacroCallOwner::Initializer(id) => Some(Scope::Block(id.into())),
        MacroCallOwner::Code(key) => Some(Scope::Block(key)),
        // Nobody can name what is in there without its type.
        MacroCallOwner::Impl(_) | MacroCallOwner::Trait(_) => None,
    };
    for item in graph.unread_items() {
        let scope = match item.cause {
            UnreadCause::NoFile(module) => Some(Scope::Module(module)),
            UnreadCause::Syntax | UnreadCause::Script => scope_of(item.owner),
        };
        // No build that is known has what only the script could bring.
        let builds = cfg.filter(|_| item.cause != UnreadCause::Script);
        let builds = builds.map(|cfg| cfg.builds(&item.cfgs));
        if let Some(scope) = scope {
            let names = PerhapsThere::of_item(item).into_iter();
            let names = names.map(|own| PerhapsThere { builds, ..own });
            found.entry(scope).or_default().extend(names);
        }
    }
    for call in graph.macro_calls() {
        let is_open = match &call.outcome {
            // Of what `std` has, only `thread_local!` makes items of what it would take.
            CallOutcome::Gap(CallGap::OtherPackage(_)) => call.has_impl || call.statics.is_none(),
            // A built-in derive makes nothing with a name, also when it fails.
            CallOutcome::Gap(gap) => !matches!(gap, CallGap::Derive(_)),
            outcome => is_guess(outcome),
        };
        let owner = match call.place {
            // The item is there as it is written. See `GraphIndex::new`.
            CallPlace::Attribute { on: Some(_), .. } | CallPlace::Type { .. } => continue,
            CallPlace::Items(owner)
            | CallPlace::Derive { owner, .. }
            | CallPlace::Attribute {
                owner, on: None, ..
            } => owner,
        };
        let Some(scope) = scope_of(owner) else {
            continue;
        };
        let is_of_std = matches!(&call.outcome, CallOutcome::Gap(CallGap::OtherPackage(_)));
        let statics = call.statics.iter().flatten().filter(|_| is_of_std);
        let any = (is_open && call.known_macro().is_none())
            .then(|| PerhapsThere::any(PerhapsNamed::Made, Why::Unread));
        let all = statics.map(PerhapsThere::of_static).chain(any);
        let builds = cfg.map(|cfg| cfg.builds(&call.cfgs));
        let all = all.map(|own| PerhapsThere { builds, ..own });
        found.entry(scope).or_default().extend(all);
    }
    found
}

impl GraphIndex<'_> {
    /// Whether this is code of the standard library itself.
    fn is_std(&self) -> bool {
        let context = self.graph.crate_context.as_ref();
        context.is_some_and(|context| context.cfg.is_std())
    }

    /// Whether it is a `pub macro name`, which only the standard library has. Its module has it, as any other item.
    fn is_item_macro(&self, node: &MacroNode) -> bool {
        let mut attributes = node.attributes.iter();
        self.is_std()
            && node.kind == MacroKind::DeclarativeMacro
            && node.visibility != VisibilityKind::Inherited
            && !attributes.any(|own| own.name == "macro_export")
    }

    /// Whether `name` is a primitive type and nothing in the package has that name, so that there is nothing
    /// to look up.
    pub(super) fn is_plain_primitive(&self, name: &str) -> bool {
        BUILTIN_TYPES.contains(&name) && !self.shadowed.contains(name)
    }
}

/// The generic parameters and `where` clauses of every item that has some.
fn generics_of_owners(graph: &ParsedCodeGraph) -> FxHashMap<GenericParamOwnerId, Generics<'_>> {
    let mut all = FxHashMap::default();
    macro_rules! add {
        ($node:expr) => {
            let generics = Generics {
                params: &$node.generic_params,
                predicates: &$node.where_predicates,
            };
            if !(generics.params.is_empty() && generics.predicates.is_empty()) {
                all.insert(GenericParamOwnerId::from($node.id), generics);
            }
        };
    }
    for node in graph.functions() {
        add!(node);
    }
    for node in graph.defined_types() {
        match node {
            TypeDefNode::Struct(node) => {
                add!(node);
            }
            TypeDefNode::Enum(node) => {
                add!(node);
            }
            TypeDefNode::Union(node) => {
                add!(node);
            }
            TypeDefNode::TypeAlias(node) => {
                add!(node);
            }
        }
    }
    let (impls, traits) = (graph.impls(), graph.traits());
    for node in impls {
        add!(node);
    }
    for node in traits {
        add!(node);
    }
    let methods = impls.iter().flat_map(|node| &node.methods);
    for node in methods.chain(traits.iter().flat_map(|node| &node.methods)) {
        add!(node);
    }
    let types = impls.iter().flat_map(|node| &node.assoc_types);
    for node in types.chain(traits.iter().flat_map(|node| &node.assoc_types)) {
        add!(node);
    }
    all
}

/// Where names are declared: in a module, or in a block in code.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Scope {
    Module(ModuleNodeId),
    Block(BlockKey),
}

/// The names that each module of a tree declares or imports.
///
/// As in rustc, a `macro_rules!` with `#[macro_export]` is a name of the root, whatever is around it. Without the
/// attribute it is a name of no module, and only what comes after it in the text can name it.
pub(crate) struct ModuleNames<'a> {
    index: &'a GraphIndex<'a>,
    tree: &'a ModuleTree,
    names: FxHashMap<Scope, FxHashMap<&'a str, Vec<PrimaryNodeId>>>,
    /// Each `macro_rules!` by its name, exported or not, for [`Self::macro_before`].
    macro_rules: FxHashMap<&'a str, Vec<&'a MacroNode>>,
    globs: FxHashMap<Scope, Vec<ImportNodeId>>,
    /// The module of the file for each `mod name;`.
    definitions: FxHashMap<ModuleNodeId, ModuleNodeId>,
    /// The `mod name;` of each module of a file.
    declarations: FxHashMap<ModuleNodeId, ModuleNodeId>,
    /// The module that has each item and import.
    homes: FxHashMap<PrimaryNodeId, ModuleNodeId>,
    failed_imports: FxHashMap<ImportNodeId, &'a Cause>,
    /// The names of the package's library, if the tree belongs to another target, such as a test.
    library: Option<&'a ModuleNames<'a>>,
    /// The modules that no build of this target has.
    off: HashSet<ModuleNodeId>,
    /// Those that this library does not have for other targets: also those of its unit tests.
    off_for_others: HashSet<ModuleNodeId>,
    /// Those of which nobody knows. Empty while imports are linked: the links are those of the graph, which has these modules.
    undecided: HashMap<ModuleNodeId, Vec<ModuleNodeId>>,
    builds: OfModules,
}

impl<'a> ModuleNames<'a> {
    pub(crate) fn new(
        index: &'a GraphIndex<'a>,
        tree: &'a ModuleTree,
        library: Option<&'a ModuleNames<'a>>,
    ) -> Self {
        let mut names: FxHashMap<_, FxHashMap<&'a str, Vec<PrimaryNodeId>>> = FxHashMap::default();
        let mut macro_rules: FxHashMap<_, Vec<&'a MacroNode>> = FxHashMap::default();
        let mut globs: FxHashMap<_, Vec<ImportNodeId>> = FxHashMap::default();
        let mut homes = FxHashMap::default();
        let mut definitions = FxHashMap::default();
        let mut declarations = FxHashMap::default();
        for relation in tree.tree_relations() {
            let (source, target) = match relation.rel() {
                SyntacticRelation::Contains { source, target } => (source, target),
                SyntacticRelation::ResolvesToDefinition { source, target }
                | SyntacticRelation::CustomPath { source, target } => {
                    definitions.entry(*source).or_insert(*target);
                    declarations.entry(*target).or_insert(*source);
                    continue;
                }
                _ => continue,
            };
            homes.insert(*target, *source);
            let scope = tree.block_of(*target);
            let mut scope = scope.map_or(Scope::Module(*source), Scope::Block);
            if let PrimaryNodeId::Macro(id) = target
                && let Some(node) = index.macro_rules.get(id)
            {
                macro_rules
                    .entry(node.name.as_str())
                    .or_default()
                    .push(*node);
                if !index.is_item_macro(node) {
                    if !node.is_exported() {
                        continue;
                    }
                    scope = Scope::Module(tree.root());
                }
            }
            if let PrimaryNodeId::Import(id) = target
                && index.imports.get(id).is_some_and(|import| import.is_glob)
            {
                globs.entry(scope).or_default().push(*id);
            } else if let Some(item) = index.items.get(target) {
                let own = names.entry(scope).or_default();
                own.entry(item.name).or_default().push(*target);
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
            macro_rules,
            globs,
            definitions,
            declarations,
            homes,
            failed_imports,
            library,
            off: switched_off(index.graph, tree),
            off_for_others: not_for_others(index.graph, tree),
            undecided: match tree.are_imports_settled() {
                true => undecided(index.graph, tree),
                false => HashMap::new(),
            },
            builds: OfModules::new(index.graph, tree),
        }
    }

    /// Whether `id` does not exist for `user`, as no build has the file with it, or none that has the code of `user`. Every
    /// lookup asks this before it takes an item or an import. Code in a file that no build has sees what is around it, so that
    /// its own types have links in the graph.
    fn is_off_for(&self, id: PrimaryNodeId, user: Place<'_>) -> bool {
        if user.names.off.contains(&user.module) {
            return false;
        }
        let is_off = match user.is_in(self) {
            true => self.is_in_one_of(&self.off, id),
            false => self.is_off_for_others(id),
        };
        is_off || self.has_for(id, user) == Has::No
    }

    fn has_for(&self, id: PrimaryNodeId, user: Place<'_>) -> Has {
        has(self.builds_of(id, !user.is_in(self)), user.builds())
    }

    /// The builds that have `id`, those of this target or of `others` that use it.
    fn builds_of(&self, id: PrimaryNodeId, others: bool) -> There {
        let module = match id {
            PrimaryNodeId::Module(id) => Some(id),
            _ => self.homes.get(&id).copied(),
        };
        let conditional = &self.index.conditional;
        self.builds.of(conditional, module, &[id.as_any()], others)
    }

    /// The same for all who are not in this target.
    fn is_off_for_others(&self, id: PrimaryNodeId) -> bool {
        let There { builds, is_open } = self.builds_of(id, true);
        self.is_in_one_of(&self.off_for_others, id) || !is_open && !builds.has_any()
    }

    /// Why `id` can be missing where the code of `user` is.
    fn undecided_for(&self, id: PrimaryNodeId, user: Place<'_>) -> Option<Perhaps> {
        let module = self.in_doubt_for(id, user);
        let unknown = module.map(Perhaps::unknown);
        unknown.or_else(|| {
            // As with `undecided`, not while imports are linked.
            let is_open =
                self.tree.are_imports_settled() && self.has_for(id, user) == Has::OneOfTwo;
            let home = self.homes.get(&id).copied();
            let why = match self.builds_of(id, !user.is_in(self)).is_open {
                true => Why::ByScript,
                false => Why::InOneBuild,
            };
            is_open.then(|| Perhaps {
                module: home.unwrap_or(self.tree.root()),
                why,
            })
        })
    }

    /// The same for all that `glob` brings: the import or the module that it reads can be missing.
    fn undecided_glob(&'a self, glob: ImportNodeId, user: Place<'_>) -> Option<Perhaps> {
        if let Some(why) = self.undecided_for(glob.into(), user) {
            return Some(why);
        }
        if let Some(read) = self.read_by(glob) {
            return read.names.undecided_for(read.module.into(), user);
        }
        match self.target_of(glob).failed_imports.get(&glob) {
            Some(Cause::Several { module }) => Some(Perhaps::unknown(*module)),
            _ => None,
        }
    }

    /// Why `id` can have variants that are not known: only the build script could say that it is there as it is. Then there can be
    /// another enum with its name, or the script brings a variant.
    pub(super) fn can_have_more(&self, id: EnumNodeId) -> Option<Cause> {
        self.more_by_script(id).map(Perhaps::cause)
    }

    fn more_by_script(&self, id: EnumNodeId) -> Option<Perhaps> {
        let names = self
            .library
            .filter(|_| !self.homes.contains_key(&id.into()));
        let names = names.unwrap_or(self);
        let is_open = names.index.open_enums.contains(&id);
        is_open.then(|| Perhaps {
            module: names
                .homes
                .get(&id.into())
                .copied()
                .unwrap_or(names.tree.root()),
            why: Why::ByScript,
        })
    }

    /// [`Self::more_by_script`] for the enum that `glob` reads.
    fn more_variants(
        &'a self,
        glob: ImportNodeId,
        user: Place<'a>,
    ) -> Result<Option<Perhaps>, SynParserError> {
        let names = self.target_of(glob);
        for source in names.sources_of(glob) {
            // The enum, or an import of it
            if let Importable::Item(id) = source
                && let Some(binding) = names.binding(id, Namespace::Type, user, 0)?
            {
                let enums = binding.items.iter().filter_map(|(names, item)| match item {
                    Importable::Item(PrimaryNodeId::Enum(id)) => Some((names, *id)),
                    _ => None,
                });
                let mut more = enums.filter_map(|(names, id)| names.more_by_script(id));
                if let Some(why) = more.next().or(binding.undecided) {
                    return Ok(Some(why));
                }
            }
        }
        Ok(None)
    }

    /// The module with `id`, or `id` itself, if nobody knows whether it is there where the code of `user` is.
    fn in_doubt_for(&self, id: PrimaryNodeId, user: Place<'_>) -> Option<ModuleNodeId> {
        if self.undecided.is_empty() {
            return None;
        }
        let own = match id {
            PrimaryNodeId::Module(id) => Some(id),
            _ => None,
        };
        let home = self.homes.get(&id).copied();
        let known = user.names.undecided.get(&user.module);
        let is_known = |module| known.is_some_and(|known| known.contains(module));
        [own, home].into_iter().flatten().find(|module| {
            let conditions = self.undecided.get(module);
            conditions.is_some_and(|all| !all.iter().all(is_known))
        })
    }

    fn is_in_one_of(&self, modules: &HashSet<ModuleNodeId>, id: PrimaryNodeId) -> bool {
        let has = |module: &ModuleNodeId| modules.contains(module);
        !modules.is_empty()
            && (matches!(id, PrimaryNodeId::Module(id) if has(&id))
                || self.homes.get(&id).is_some_and(has))
    }

    /// `module` as this target sees it, or else as the library does.
    pub(super) fn at(&'a self, module: ModuleNodeId) -> Place<'a> {
        let names = match self.library {
            Some(library) if !self.tree.modules().contains_key(&module) => library,
            _ => self,
        };
        Place {
            names,
            module,
            block: None,
            item: None,
            part: None,
            is_outside: false,
            by: AskedBy::Type,
            only: None,
        }
    }

    /// The place where `item` stands: a module, or a block in code there.
    pub(super) fn around(&'a self, item: PrimaryNodeId, module: ModuleNodeId) -> Place<'a> {
        let place = self.at(module);
        Place {
            block: place.names.tree.block_of(item),
            item: Some(item),
            ..place
        }
    }

    /// The place of a `pub macro`: the names that it writes mean what they mean there. Those of a `macro_rules!` mean what
    /// they mean at its call.
    pub(super) fn around_macro(&'a self, id: MacroNodeId) -> Option<Place<'a>> {
        let node = self.index.macro_rules.get(&id)?;
        let module = self.homes.get(&id.into())?;
        let has_own = self.index.is_item_macro(node);
        has_own.then(|| self.around(id.into(), *module))
    }

    /// The block that is the value of `item`, a const or static in `module`.
    pub(super) fn inside(&'a self, item: InitializerId, module: ModuleNodeId) -> Place<'a> {
        Place {
            block: Some(item.into()),
            item: Some(item.into()),
            ..self.at(module)
        }
    }

    /// The `macro_rules!` that `import`, whose path is only `name`, gets from the order of the text: the last one
    /// before it that reaches a module or block around it.
    pub(super) fn macro_before(&self, import: &ImportNode, name: &str) -> Option<PrimaryNodeId> {
        let macros = self.macro_rules.get(name)?.iter();
        let id = import.id.into();
        let around: Vec<_> =
            std::iter::successors(self.scope_of(id), |scope| self.scope_around(*scope)).collect();
        let position = self.position(id, import.span);
        let user = self.at(*self.homes.get(&id)?);
        let macros = macros.filter(|node| !self.is_off_for(node.id.into(), user));
        let before = macros
            .map(|node| (self.position(node.id.into(), node.span), node.id.into()))
            .filter(|(own, id)| *own < position && self.reaches(*id, &around));
        before.max().map(|(_, id)| id)
    }

    /// The module or block that has `item`. The root of the crate is in none.
    fn scope_of(&self, item: PrimaryNodeId) -> Option<Scope> {
        let module = *self.homes.get(&item)?;
        let block = self.tree.block_of(item);
        Some(block.map_or(Scope::Module(module), Scope::Block))
    }

    /// What is around `scope`. For the module of a file, that is where its `mod name;` stands.
    fn scope_around(&self, scope: Scope) -> Option<Scope> {
        match scope {
            Scope::Module(id) => self.scope_of(self.tree.declaration_of(id).unwrap_or(id).into()),
            Scope::Block(key) => match key.initializer() {
                Some(id) => self.scope_of(id.into()),
                None => {
                    let block = self.tree.code_block(key)?;
                    Some(
                        block
                            .around
                            .map_or(Scope::Module(block.module), Scope::Block),
                    )
                }
            },
        }
    }

    /// The items with the name `name` that are in the block `key` of the code of `user`.
    pub(super) fn items_in_block(
        &'a self,
        key: BlockKey,
        (name, namespace): (&str, Namespace),
        user: Place<'a>,
    ) -> Result<Vec<Importable>, SynParserError> {
        let here = Place {
            block: Some(key),
            ..self.at(user.module)
        };
        let mut found = Vec::new();
        for id in here.named(name, user) {
            if !matches!(id, PrimaryNodeId::Import(_))
                && let Some(binding) = self.binding(id, namespace, user, 0)?
            {
                found.extend(binding.items.iter().map(|(_, id)| *id));
            }
        }
        Ok(found)
    }

    /// Why something without a node can be `name` in the block `key` of the code of `user`. What a macro call in the code itself
    /// makes does not count: see `Block::made_names`.
    pub(super) fn doubt_in_block(
        &'a self,
        key: BlockKey,
        (name, namespace): (&str, Namespace),
        user: Place<'a>,
    ) -> Result<Option<Cause>, SynParserError> {
        let here = Place {
            block: Some(key),
            ..self.at(user.module)
        };
        let why = here.perhaps_without_node(name, namespace, &[user], true)?;
        Ok(why.and_then(|why| Binding::if_there(why).doubt()))
    }

    /// The traits that the block itself has.
    pub(super) fn traits_of_block(&self, key: BlockKey) -> impl Iterator<Item = TraitNodeId> {
        let block = self.tree.code_block(key).into_iter();
        let items = block.flat_map(|block| &block.items);
        items.filter_map(|item| TraitNodeId::try_from(*item).ok())
    }

    /// Whether a macro call in the code has made `name` in this block, or can have.
    fn can_be_made(&self, key: BlockKey, name: &str) -> bool {
        let block = self.tree.code_block(key);
        block.is_some_and(|block| block.has_unread || block.others.iter().any(|own| own == name))
    }

    /// Where `item` with this `span` stands in the text of the crate, with each file in the place of its `mod name;`
    /// and what a macro call makes in the place of the call: the start of each of these on the way from the root, then
    /// that of the item.
    ///
    /// What one call makes comes before what is word for word in its argument, though it may be the other way round.
    fn position(&self, item: PrimaryNodeId, span: ItemSpan) -> Vec<usize> {
        let mut starts = self.starts_from_end(span);
        let mut scope = self.scope_of(item);
        while let Some(own) = scope {
            if let Scope::Module(id) = own
                && let Some(line) = self.tree.declaration_of(id)
                && let Some(line) = self.tree.modules().get(&line)
            {
                starts.extend(self.starts_from_end(line.span));
            }
            scope = self.scope_around(own);
        }
        starts.reverse();
        starts
    }

    /// The start of `span` in what a call made, that of the call, and so on, up to the one in the file.
    fn starts_from_end(&self, mut span: ItemSpan) -> Vec<usize> {
        let mut starts = Vec::new();
        loop {
            match span {
                ItemSpan::Written { place, .. } => {
                    starts.push(place.range().start);
                    return starts;
                }
                ItemSpan::Made { call, start, .. } => {
                    starts.push(start as usize);
                    span = self.index.call_spans[&call];
                }
            }
        }
    }

    /// Whether the macro `item` is known after the end of its module, if need be, up to one of `scopes`.
    fn reaches(&self, item: PrimaryNodeId, scopes: &[Scope]) -> bool {
        let mut scope = self.scope_of(item);
        while let Some(own) = scope {
            if scopes.contains(&own) {
                return true;
            }
            scope = match own {
                Scope::Module(id) if self.has_macro_use(id) => self.scope_around(own),
                Scope::Module(_) | Scope::Block(_) => None,
            };
        }
        false
    }

    /// Whether a module has `#[macro_use]`, on its `mod name;` or inside.
    fn has_macro_use(&self, module: ModuleNodeId) -> bool {
        let nodes = [Some(module), self.tree.declaration_of(module)];
        let nodes = nodes.iter().flatten();
        let nodes = nodes.filter_map(|id| self.tree.modules().get(id));
        let mut attributes = nodes.flat_map(|node| {
            let inside = match &node.module_def {
                ModuleKind::FileBased { file_attrs, .. } => &file_attrs[..],
                ModuleKind::Inline { .. } | ModuleKind::Declaration { .. } => &[],
            };
            node.attributes.iter().chain(inside)
        });
        // The second is an old name of the first, which rustc still takes.
        attributes.any(|attribute| matches!(&attribute.name[..], "macro_use" | "macro_escape"))
    }

    /// The names of the target that has `import`: this one, or else the library.
    fn target_of(&'a self, import: ImportNodeId) -> &'a Self {
        match self.library {
            Some(library) if !self.homes.contains_key(&import.into()) => library,
            _ => self,
        }
    }

    pub(super) fn has(&self, id: PrimaryNodeId) -> bool {
        self.homes.contains_key(&id)
    }

    /// The root of the crate that `name` stands for, if it is this one or the library of the package.
    /// `extern crate` in the root module makes a name known in the whole crate.
    pub(super) fn crate_root(&'a self, name: &str) -> Option<Place<'a>> {
        if self.package_perhaps_there(name).is_some() {
            return None;
        }
        let root = self.at(self.tree.root());
        let mut declared = root.named(name, root).filter_map(|id| match id {
            PrimaryNodeId::Import(id) => self.import(id),
            _ => None,
        });
        let declared = declared.find(|import| matches!(import.kind, ImportKind::ExternCrate(_)));
        match declared {
            Some(import) => self.root_of_extern_crate(import),
            None => self.library_root(name),
        }
    }

    /// Why an `extern crate` line without a node can make `name` known in the whole crate. Such a line comes before the package
    /// that has the name (`extern_prelude_get_item` in `rustc_resolve/src/lib.rs`).
    fn package_perhaps_there(&self, name: &str) -> Option<Perhaps> {
        let module = self.tree.root();
        let mut all = self.index.perhaps_there.get(&Scope::Module(module))?.iter();
        let own = all.find(|own| own.is_package && own.can_be(name, Namespace::Type))?;
        let why = own.why;
        Some(Perhaps { module, why })
    }

    /// The same for the crate that an `extern crate` line names.
    pub(super) fn root_of_extern_crate(&'a self, import: &ImportNode) -> Option<Place<'a>> {
        match import.source_path().first()?.as_str() {
            "self" => Some(self.at(self.tree.root())),
            name => self.library_root(name),
        }
    }

    fn library_root(&'a self, name: &str) -> Option<Place<'a>> {
        let library = self.library?;
        (self.index.own_library.as_deref() == Some(name)).then(|| library.at(library.tree.root()))
    }

    /// What `name`, the first word of a path in `user`, stands for, with this in front.
    ///
    /// As in rustc, the names of the module come first, also those of its glob imports, and then the packages. After `::` it is
    /// a package, in edition 2015 first a name of the root. What a glob import of another package brings is not known here, so it
    /// can be such a name. Not in `use` (`skip` is the import): rustc refuses a name there that a glob import and a package have
    /// (E0659). After `$crate` it is the library of that name, and nothing that the place has: no `extern crate other as name;`.
    pub(super) fn first_word(
        &'a self,
        user: Place<'a>,
        name: &str,
        front: Front,
        skip: Option<ImportNodeId>,
    ) -> Result<FirstWord<'a>, SynParserError> {
        let place = match front {
            Front::Nothing => Some(user),
            Front::Colons if self.tree.paths_from_root() => Some(self.at(self.tree.root())),
            Front::Colons => None,
            Front::Crate => {
                let root = self.library_root(name);
                return Ok(root.map_or(FirstWord::Elsewhere, FirstWord::Crate));
            }
        };
        let root = self.crate_root(name);
        if let Some(place) = place {
            let is_crate = root.is_some() || self.is_crate_name(name);
            if !is_crate || !place.lookup(name, Namespace::Type, user, skip)?.is_empty() {
                return Ok(FirstWord::Here(place));
            }
            if skip.is_none() && self.has_outside_globs(place, user)? {
                return Ok(FirstWord::Elsewhere);
            }
        }
        Ok(root.map_or(FirstWord::Elsewhere, FirstWord::Crate))
    }

    /// What an import was linked to.
    fn sources_of(&self, import: ImportNodeId) -> Vec<Importable> {
        let id = import.as_any();
        let relations = self.tree.get_iter_relations_to(&id);
        relations
            .filter_map(|relation| Importable::of_link(relation.rel()))
            .collect()
    }

    /// The module that a glob import reads, in this target or in the library.
    fn read_by(&'a self, glob: ImportNodeId) -> Option<Place<'a>> {
        let names = self.target_of(glob);
        let module = names.tree.module_of_glob(glob)?;
        Some(names.at(module))
    }

    /// Follows imports from `id` to the items. `None` if `id` is known to have no name in `namespace`. While
    /// imports are being linked, that is not known of any import: a later round may add a link. See also [`Binding::undecided`].
    fn binding(
        &'a self,
        id: PrimaryNodeId,
        namespace: Namespace,
        user: Place<'a>,
        depth: usize,
    ) -> Result<Option<Binding<'a>>, SynParserError> {
        if depth > MAX_IMPORT_CHAIN_DEPTH {
            return Err(SynParserError::InternalState(format!(
                "name lookup exceeded import chain depth limit of {MAX_IMPORT_CHAIN_DEPTH} at {id:?}"
            )));
        }
        if self.is_off_for(id, user) {
            return Ok(None);
        }
        let undecided = self.undecided_for(id, user);
        let PrimaryNodeId::Import(import_id) = id else {
            // It is no doubt where it could have no name: a module is no function.
            let named = self.index.items.get(&id);
            let is_named = named.is_some_and(|named| named.namespaces.has(namespace));
            if let Some(why) = undecided {
                return Ok(is_named.then(|| Binding::if_there(why)));
            }
            return Ok(is_named.then(|| Binding {
                id: id.into(),
                items: vec![(self, id.into())],
                has_more: false,
                undecided: None,
            }));
        };
        match undecided {
            Some(why) if why.why.needs_name() => {
                let there = self.binding_of_import(import_id, namespace, user, depth)?;
                Ok(there.map(|_| Binding::if_there(why)))
            }
            Some(why) => Ok(Some(Binding::if_there(why))),
            None => self.binding_of_import(import_id, namespace, user, depth),
        }
    }

    fn binding_of_import(
        &'a self,
        import_id: ImportNodeId,
        namespace: Namespace,
        user: Place<'a>,
        depth: usize,
    ) -> Result<Option<Binding<'a>>, SynParserError> {
        if namespace != Namespace::Type
            && self
                .import(import_id)
                .is_some_and(|import| import.is_self_import)
        {
            return Ok(None);
        }
        let names = self.target_of(import_id);
        let home = names.homes.get(&import_id.into());
        let home = home.map(|home| names.at(*home));
        // It leads to one of several things, and which one is not known.
        if let Some(Cause::Several { module }) = names.failed_imports.get(&import_id) {
            return Ok(Some(Binding::if_there(Perhaps::unknown(*module))));
        }
        let sources = names.sources_of(import_id);
        let is_linked = !sources.is_empty();
        let mut found = Vec::new();
        for source in sources {
            let source = match source {
                Importable::Item(id) => id,
                Importable::Variant(id) => {
                    if let Some(there) = names.variant(id, namespace)
                        && names.sees_variant(id, namespace, home.unwrap_or(user))? == Sight::Yes
                    {
                        found.push(there);
                    }
                    continue;
                }
            };
            let names = names.that_has(source);
            let binding = names.binding(source, namespace, user, depth + 1)?;
            // An import brings only what its own module may see. The names of a private constructor can come from elsewhere.
            if binding.is_some()
                && let Some(home) = home
            {
                match names.sight_of(source, namespace, home)? {
                    Sight::Yes => {}
                    Sight::No => continue,
                    Sight::Unknown => {
                        return Ok(Some(Binding::if_there(Perhaps::unknown(home.module))));
                    }
                }
            }
            if binding.as_ref().is_some_and(Binding::is_undecided) {
                return Ok(binding);
            }
            found.extend(binding);
        }
        if is_linked && found.is_empty() && names.tree.are_imports_settled() {
            let why = names.tree.perhaps_imported(import_id, namespace);
            return Ok(why.map(Binding::if_there));
        }
        let has_more = names.has_more(&found);
        let items = found.into_iter().flat_map(|binding| binding.items);
        Ok(Some(Binding {
            id: Importable::Item(import_id.into()),
            items: items.collect(),
            has_more,
            undecided: None,
        }))
    }

    /// Whether one of `found`, which one name has in one namespace, can stand for something that is no item of the package.
    ///
    /// A module has at most one item with a name in a namespace (E0255). So an import beside an item is for a macro, if each build
    /// with the import has the item too.
    pub(super) fn has_more(&self, found: &[Binding<'_>]) -> bool {
        let mut open = found.iter().filter(|binding| binding.is_open());
        open.any(|import| {
            let mut sure = found.iter().filter(|binding| !binding.is_open());
            import.is_undecided() || !sure.any(|own| self.is_always_beside(own.id, import.id))
        })
    }

    /// Whether the scope of `import` has `own` in each build in which it has the import.
    fn is_always_beside(&self, own: Importable, import: Importable) -> bool {
        let (Some(own), Some(import)) = (own.item(), import.item()) else {
            return false;
        };
        let scope = |id| {
            let library = || self.library.and_then(|library| library.scope_of(id));
            self.scope_of(id).or_else(library)
        };
        let Some(context) = &self.index.graph.crate_context else {
            return false;
        };
        let builds = |id| {
            let named = self.index.items.get(&id);
            named.map(|named| context.cfg.builds(named.cfgs))
        };
        let own_id = own;
        let (Some(own_scope), Some(own), Some(import_builds)) =
            (scope(own), builds(own), builds(import))
        else {
            return false;
        };
        let is_open = OfModules::is_open(&self.index.conditional, own_id.as_any());
        scope(import) == Some(own_scope) && !is_open && own.has_all_of(import_builds)
    }

    /// The variant `id`, if it has a name in `namespace`.
    pub(super) fn variant(
        &'a self,
        id: VariantNodeId,
        namespace: Namespace,
    ) -> Option<Binding<'a>> {
        let (_, node) = self.index.variants.get(&id)?;
        let is_named = Namespaces::of_variant(node).has(namespace);
        is_named.then(|| Binding {
            id: Importable::Variant(id),
            items: vec![(self, Importable::Variant(id))],
            has_more: false,
            undecided: None,
        })
    }

    /// The variants called `name` that `glob` brings in, as in `use Mode::*;`.
    fn variants_through(
        &'a self,
        glob: ImportNodeId,
        name: &str,
        namespace: Namespace,
    ) -> impl Iterator<Item = Binding<'a>> {
        let sources = self.target_of(glob).sources_of(glob).into_iter();
        sources.filter_map(move |source| match source {
            Importable::Variant(id) if self.index.variants.get(&id)?.1.name == name => {
                let there = self.variant(id, namespace)?;
                let is_in_one = self.tree.are_imports_settled()
                    && self.index.conditional.contains_key(&id.into());
                Some(match is_in_one {
                    true => Binding::if_there(Perhaps {
                        module: *self.homes.get(&glob.into())?,
                        why: Why::InOneBuild,
                    }),
                    false => there,
                })
            }
            _ => None,
        })
    }

    /// Whether the import `id`, which leads to no item of the package, may bring in only a macro.
    fn may_be_a_macro(&self, id: PrimaryNodeId) -> bool {
        let PrimaryNodeId::Import(id) = id else {
            return false;
        };
        self.target_of(id).tree.are_imports_settled()
            && !self.is_from_std(id.into())
            && !self.import(id).is_some_and(|import| import.is_self_import)
    }

    /// Whether `id` is an import from the standard library.
    pub(super) fn is_from_std(&self, id: PrimaryNodeId) -> bool {
        let PrimaryNodeId::Import(id) = id else {
            return false;
        };
        let root = self.import(id);
        let root = root.and_then(|import| Front::of(import.source_path()).1.first());
        root.is_some_and(|root| matches!(root.as_str(), "std" | "core" | "alloc"))
    }

    /// Whether `id`, an item or import of this target, may be named in `user`.
    fn is_visible(&self, id: PrimaryNodeId, user: Place<'_>) -> Result<bool, SynParserError> {
        let id = self.declared(id);
        let (Some(named), Some(home)) = (self.index.items.get(&id), self.homes.get(&id)) else {
            return Err(SynParserError::InternalState(format!(
                "{id:?} is not in a module of the tree"
            )));
        };
        if *named.visibility == VisibilityKind::Public || self.is_for_format(id) {
            return Ok(true);
        }
        // Another target sees only what is `pub`.
        Ok(user.is_in(self)
            && self
                .tree
                .is_in_scope(named.visibility, *home, user.module)?)
    }

    /// The module [`FORMAT`] is private, and `format!` leads to it from everywhere: rustc does not ask that of its own macros.
    fn is_for_format(&self, id: PrimaryNodeId) -> bool {
        let PrimaryNodeId::Module(id) = id else {
            return false;
        };
        let has_it = self.index.is_std() && self.index.own_library.as_deref() == Some(FORMAT[0]);
        let of_format = || {
            let own = self.tree.modules().get(&id);
            own.is_some_and(|own| own.path.iter().skip(1).eq(FORMAT[1..].iter()))
        };
        has_it && of_format()
    }

    /// `mod name;` for the module of its file: that line has the visibility, and is in a module.
    fn declared(&self, id: PrimaryNodeId) -> PrimaryNodeId {
        let declaration = match id {
            PrimaryNodeId::Module(id) => self.declarations.get(&id),
            _ => None,
        };
        declaration.map_or(id, |id| PrimaryNodeId::Module(*id))
    }

    fn is_root(&self, id: PrimaryNodeId) -> bool {
        id == PrimaryNodeId::Module(self.tree.root())
    }

    /// The target that has `item`: this one, or else the library.
    fn that_has(&'a self, item: PrimaryNodeId) -> &'a Self {
        match self.library {
            Some(library)
                if !self.has(self.declared(item))
                    && (library.has(library.declared(item)) || library.is_root(item)) =>
            {
                library
            }
            _ => self,
        }
    }

    /// Whether `id`, an item or import of this target, may be named in `user` where a name of `namespace` is meant.
    ///
    /// As in rustc, an item has a visibility for each: the constructor of a struct is as private as its most private field. An
    /// import has the lower one of its own line and of what it leads to.
    fn sight_of(
        &'a self,
        id: PrimaryNodeId,
        namespace: Namespace,
        user: Place<'_>,
    ) -> Result<Sight, SynParserError> {
        // The root is in no module: `extern crate self as own`, or a program that names its library.
        if self.is_root(id) {
            return Ok(Sight::Yes);
        }
        // A `macro_rules!` is named by its place in the text.
        if namespace == Namespace::Macro && matches!(id, PrimaryNodeId::Macro(_)) {
            return self.is_visible(id, user).map(|_| Sight::Yes);
        }
        if !self.is_visible(id, user)? {
            return Ok(Sight::No);
        }
        match (id, namespace) {
            (PrimaryNodeId::Import(id), _) => {
                let through = self.sight_through(id, namespace, user)?;
                Ok(through.unwrap_or(Sight::Yes))
            }
            (_, Namespace::Value) => self.sees_constructor(id, user),
            _ => Ok(Sight::Yes),
        }
    }

    /// The same for what `import` leads to. `None` if that has no name in `namespace`, as far as is known.
    fn sight_through(
        &'a self,
        import: ImportNodeId,
        namespace: Namespace,
        user: Place<'_>,
    ) -> Result<Option<Sight>, SynParserError> {
        let names = self.target_of(import);
        let mut all: Option<Sight> = None;
        for source in names.sources_of(import) {
            let sight = match source {
                Importable::Variant(id) if names.variant(id, namespace).is_some() => {
                    names.sees_variant(id, namespace, user)?
                }
                Importable::Variant(_) => continue,
                Importable::Item(id) => {
                    let names = names.that_has(id);
                    let is_named = |id| {
                        let named = names.index.items.get(&id);
                        named.is_some_and(|named| named.namespaces.has(namespace))
                    };
                    match id {
                        // As in rustc, `pub use` of an `extern crate` line that is private is for all.
                        PrimaryNodeId::Import(id)
                            if names.import(id).is_some_and(ImportNode::is_extern_crate) =>
                        {
                            Sight::Yes
                        }
                        PrimaryNodeId::Import(own) => {
                            let Some(sight) = names.sight_through(own, namespace, user)? else {
                                continue;
                            };
                            match names.is_visible(id, user)? {
                                true => sight,
                                false => Sight::No,
                            }
                        }
                        _ if is_named(id) => names.sight_of(id, namespace, user)?,
                        _ => continue,
                    }
                }
            };
            all = Some(all.map_or(sight, |all| all.or(sight)));
        }
        let is_outside = names.sources_of(import).is_empty();
        Ok(all.or(is_outside.then_some(Sight::Yes)))
    }

    fn sees_constructor(
        &self,
        id: PrimaryNodeId,
        user: Place<'_>,
    ) -> Result<Sight, SynParserError> {
        let (Some(named), Some(home)) = (self.index.items.get(&id), self.homes.get(&id)) else {
            return Ok(Sight::Yes);
        };
        let constructor = &named.constructor;
        if constructor.is_non_exhaustive && !user.is_in(self) {
            return Ok(Sight::No);
        }
        let context = self.index.graph.crate_context.as_ref();
        let mut sight = Sight::Yes;
        for field in &constructor.hidden {
            let is_seen = user.is_in(self)
                && self
                    .tree
                    .is_in_scope(&field.visibility, *home, user.module)?;
            if is_seen {
                continue;
            }
            let is_sure = field.cfgs.is_empty()
                || context.is_some_and(|context| {
                    !context.cfg.is_in_doubt(&field.cfgs)
                        && context.cfg.builds(&field.cfgs) == context.cfg.all_builds()
                });
            sight = sight.and(match is_sure {
                true => Sight::No,
                false => Sight::Unknown,
            });
        }
        Ok(sight)
    }

    /// A variant is as visible as its enum.
    fn sees_variant(
        &'a self,
        id: VariantNodeId,
        namespace: Namespace,
        user: Place<'_>,
    ) -> Result<Sight, SynParserError> {
        let Some((of, node)) = self.index.variants.get(&id) else {
            return Ok(Sight::Yes);
        };
        let of = PrimaryNodeId::from(*of);
        let names = self.that_has(of);
        let is_hidden = namespace == Namespace::Value
            && is_non_exhaustive(&node.attributes)
            && !user.is_in(names);
        Ok(match !is_hidden && names.is_visible(of, user)? {
            true => Sight::Yes,
            false => Sight::No,
        })
    }

    pub(super) fn import(&self, id: ImportNodeId) -> Option<&'a ImportNode> {
        self.index.imports.get(&id).copied()
    }

    /// Why `path`, written by `user`, was not linked to an item that `fits`.
    ///
    /// `skip` is the import being explained, which would otherwise find itself in `use name;`.
    /// The last name can be in any of `namespaces`.
    pub(super) fn explain(
        &self,
        user: Place<'_>,
        (path, namespaces): (&[String], &[Namespace]),
        skip: Option<ImportNodeId>,
        fits: impl Fn(PrimaryNodeId) -> bool,
    ) -> Result<Cause, SynParserError> {
        let user = match skip {
            Some(_) => user.asking(AskedBy::Use),
            None => user,
        };
        let mut place = self.at(user.module).definition();
        let (front, names) = Front::of(path);
        let mut names = names.iter().map(String::as_str).peekable();
        if let Some(name) = names.peek()
            && let Some(why) = self.package_perhaps_there(name)
            && match front {
                Front::Nothing => place.named(name, user).next().is_none(),
                Front::Colons => true,
                Front::Crate => false,
            }
        {
            return Ok(why.cause());
        }
        let mut relative = true;
        match front {
            Front::Nothing => {}
            Front::Colons => {
                // `::name` is another crate, except that in edition 2015 it may also be an item of this one.
                place = self.at(self.tree.root());
                if !self.tree.paths_from_root()
                    && let Some(name) = names.next()
                {
                    match self.crate_root(name) {
                        Some(root) => place = root,
                        None => return Ok(Cause::OtherCrate(name.to_string())),
                    }
                }
            }
            Front::Crate => {
                relative = false;
                if let Some(name) = names.next() {
                    match self.library_root(name) {
                        Some(root) => place = root,
                        None => return Ok(Cause::OtherCrate(name.to_string())),
                    }
                }
            }
        }
        while let Some(keyword) = names.next_if(|name| matches!(*name, "crate" | "self" | "super"))
        {
            relative = false;
            place = match keyword {
                "crate" => self.at(self.tree.root()),
                "super" => match self.tree.get_parent_module_id(place.module) {
                    Some(parent) => self.at(parent).definition(),
                    None => {
                        return Ok(Cause::NotFound {
                            module: place.module,
                        });
                    }
                },
                _ => place,
            };
        }
        if relative && let Some(name) = names.peek() {
            // The nearest block that has the name comes first, as in `Self::lookup_beside`.
            let mut inner = Place {
                block: user.block,
                item: user.item,
                ..self.at(user.module)
            };
            while let Some(outer) = inner.outer() {
                let mut own = inner.named(name, user);
                if own.any(|id| skip.is_none_or(|skip| id != PrimaryNodeId::Import(skip))) {
                    place = inner;
                    break;
                }
                inner = outer;
            }
        }

        while let Some(name) = names.next() {
            let first = std::mem::take(&mut relative);
            let user = user.at_name(path.len() - names.len() - 1);
            let found: Vec<_> = place
                .named(name, user)
                .filter(|id| skip.is_none_or(|skip| *id != PrimaryNodeId::Import(skip)))
                .collect();
            for id in &found {
                for namespace in Namespace::ALL {
                    let binding = place.names.binding(*id, namespace, user, 0)?;
                    if let Some(why) = binding.and_then(|own| own.undecided) {
                        return Ok(why.cause());
                    }
                }
            }
            let is_last = names.peek().is_none();
            let namespaces = match is_last {
                true => namespaces,
                false => &[Namespace::Type],
            };
            for namespace in namespaces {
                if found.is_empty()
                    && let Some(why) = place.perhaps_there(name, *namespace, &[user], true)?
                {
                    return Ok(why.cause());
                }
            }
            if place.has_several(name, user, skip)? {
                return Ok(Cause::Several {
                    module: place.module,
                });
            }
            if is_last && let Some(id) = found.iter().find(|id| fits(**id)) {
                return Ok(Cause::Missed(*id));
            }
            let inner = found.iter().find_map(|id| match id {
                PrimaryNodeId::Module(id) => Some(*id),
                _ => None,
            });
            if !is_last && let Some(inner) = inner {
                place = place.names.at(inner).definition();
                continue;
            }
            if first
                && found.is_empty()
                && let Some(root) = self.crate_root(name)
                && (skip.is_some() || !self.has_outside_globs(place, user)?)
            {
                place = root;
                continue;
            }
            let import = found.iter().find_map(|id| match id {
                PrimaryNodeId::Import(id) => self.index.imports.get(id),
                _ => None,
            });
            let known = match (import, found.first()) {
                (Some(import), _) => place
                    .names
                    .crate_named_by(import.id, &mut FxHashSet::default())
                    .unwrap_or_else(|| place.names.explain_import(import)),
                (None, Some(item)) if is_last => Cause::OtherKind(*item),
                (None, Some(item)) => Cause::InsideItem(*item),
                (None, None) if first => match self.outside_the_crate(name) {
                    Some(cause) => cause,
                    None => place.not_named(name)?,
                },
                (None, None) => place.not_named(name)?,
            };
            return Ok(known);
        }
        Ok(Cause::Missed(place.module.into()))
    }

    /// Why a glob import of `module` brings in nothing. `None` if there is nothing to bring in.
    pub(super) fn why_empty(&self, module: ModuleNodeId) -> Option<Cause> {
        match self.at(module).definition().not_in() {
            Cause::NotFound { .. } => None,
            cause => Some(cause),
        }
    }

    /// Whether all is known that `module` takes in with `*`: modules and enums of this package, with no macro calls left.
    pub(super) fn knows_globs(&self, module: ModuleNodeId) -> bool {
        let mut seen = FxHashSet::default();
        let user = self.at(module);
        let mut open = vec![user.definition()];
        while let Some(place) = open.pop() {
            if place.names.index.with_unread.contains(&place.module) {
                return false;
            }
            for glob in place.globs(user) {
                match place.names.read_by(glob) {
                    _ if !seen.insert(glob) => {}
                    _ if place.names.undecided_glob(glob, user).is_some() => return false,
                    Some(inner) => open.push(inner.definition()),
                    None if place.names.target_of(glob).sources_of(glob).is_empty() => {
                        return false;
                    }
                    None => {}
                }
            }
        }
        true
    }

    fn explain_import(&self, import: &ImportNode) -> Cause {
        if let Some(cause) = self.target_of(import.id).failed_imports.get(&import.id) {
            return (*cause).clone();
        }
        let (front, names) = Front::of(import.source_path());
        let is_package = |name: &String| match front {
            Front::Nothing | Front::Colons => import.is_extern_crate() || self.is_crate_name(name),
            Front::Crate => true,
        };
        match names.first() {
            Some(root) if is_package(root) => Cause::OtherCrate(root.clone()),
            _ => Cause::ThroughImport(import.id),
        }
    }

    /// Whether the import `id` leads to another crate by names alone, and to which. `None` if a glob import is on the way.
    fn crate_named_by(
        &self,
        id: ImportNodeId,
        seen: &mut FxHashSet<ImportNodeId>,
    ) -> Option<Cause> {
        let import = self.import(id).filter(|_| seen.insert(id))?;
        let names = self.target_of(id);
        let sources = names.sources_of(id);
        if sources.is_empty() {
            let cause = self.explain_import(import);
            return matches!(cause, Cause::OtherCrate(_)).then_some(cause);
        }
        sources.iter().find_map(|source| match source {
            Importable::Item(PrimaryNodeId::Import(source)) => names.crate_named_by(*source, seen),
            _ => None,
        })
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
}

/// Whether paths go on inside `id`. As in rustc, only then may `self` in braces stand for it.
pub(super) fn has_own_names(id: PrimaryNodeId) -> bool {
    matches!(
        id,
        PrimaryNodeId::Module(_) | PrimaryNodeId::Enum(_) | PrimaryNodeId::Trait(_)
    )
}

/// Where a path starts to be looked up. See [`ModuleNames::first_word`].
pub(super) enum FirstWord<'a> {
    /// Its first word is a name in this place, or nothing that is known.
    Here(Place<'a>),
    /// The first word is a crate of this package, with this root.
    Crate(Place<'a>),
    /// The first word leads to another package, or can.
    Elsewhere,
}

/// A module as one target sees it. A file can belong to two targets, so the module alone does not say in
/// which of them `crate::` and the imports have to be looked up.
#[derive(Clone, Copy)]
pub(super) struct Place<'a> {
    names: &'a ModuleNames<'a>,
    pub(super) module: ModuleNodeId,
    /// The block in code, if it is not the module itself.
    block: Option<BlockKey>,
    /// The item whose text this is, if it is not all of the module.
    item: Option<PrimaryNodeId>,
    /// The method or constant in `item`, or `item` again.
    part: Option<AnyNodeId>,
    /// Others ask what this library offers, and not its own code.
    is_outside: bool,
    /// See [`Place::perhaps_there`].
    by: AskedBy,
    /// Only one of the builds of the code asks.
    only: Option<Builds>,
}

/// What a name stands for: an item, or an import and the items that it leads to, each with its target.
pub(super) struct Binding<'a> {
    pub(super) id: Importable,
    /// Empty for an import without a known target, such as one from another crate.
    pub(super) items: Vec<(&'a ModuleNames<'a>, Importable)>,
    /// Whether an import can also lead to something else: `pub use other::run;` beside a `run` for another
    /// build.
    has_more: bool,
    /// The name leads to or through something that is perhaps not there. Then `items` is empty.
    undecided: Option<Perhaps>,
}

/// What an import brings in.
#[derive(Default)]
pub(super) struct Targets {
    pub(super) known: Vec<Importable>,
    /// The namespaces in which something without a node can have the name that it asks for.
    pub(super) perhaps: Vec<(Namespace, Perhaps)>,
}

impl Targets {
    pub(super) fn known(items: impl IntoIterator<Item = Importable>) -> Self {
        Self {
            known: items.into_iter().collect(),
            perhaps: Vec::new(),
        }
    }
}

/// Why something is perhaps not there.
#[derive(Debug, Clone, Copy)]
pub(super) struct Perhaps {
    /// Where it stands.
    module: ModuleNodeId,
    why: Why,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    /// Only one of the two builds of the code that asks has it, for all that is known.
    InOneBuild,
    /// Only the build script could say whether it is there.
    ByScript,
    /// Nobody knows whether any build has the module.
    SwitchedOff,
    /// Something in the module that is not read can have the name too, and hides what is known.
    Unread,
}

impl Why {
    /// Whether the thing itself is known, so that it can be seen whether it has the name.
    fn needs_name(self) -> bool {
        match self {
            Self::InOneBuild | Self::ByScript => true,
            Self::SwitchedOff | Self::Unread => false,
        }
    }
}

impl Perhaps {
    fn unknown(module: ModuleNodeId) -> Self {
        Self {
            module,
            why: Why::SwitchedOff,
        }
    }

    fn cause(self) -> Cause {
        let module = self.module;
        match self.why {
            Why::InOneBuild => Cause::InOneBuild { module },
            Why::ByScript | Why::SwitchedOff => Cause::SwitchedOff { module },
            Why::Unread => Cause::MaybeFromMacro { module },
        }
    }
}

impl Binding<'_> {
    fn if_there(why: Perhaps) -> Self {
        Self {
            id: Importable::Item(why.module.into()),
            items: Vec::new(),
            has_more: false,
            undecided: Some(why),
        }
    }

    pub(super) fn perhaps(&self) -> Option<Perhaps> {
        self.undecided
    }

    /// Whether it can stand for something that is not in `items`.
    pub(super) fn is_open(&self) -> bool {
        self.items.is_empty() || self.has_more
    }

    fn is_undecided(&self) -> bool {
        self.undecided.is_some()
    }

    /// Why nobody knows what the name means.
    pub(super) fn doubt(&self) -> Option<Cause> {
        self.undecided.map(Perhaps::cause)
    }
}

impl<'a> Place<'a> {
    /// Whether `name` is another package here, and not a library that comes with Rust. The build of the code that asks
    /// decides, also where the path goes on through an import elsewhere.
    fn has_dependency(self, name: &str) -> bool {
        let graph = self.names.index.graph;
        if !graph.is_dependency(name) {
            return false;
        }
        graph.is_dependency_for(name, false) == graph.is_dependency_for(name, true)
            || graph.is_dependency_for(name, self.is_for_tests())
    }

    /// Whether no normal build of the library or a program has this code.
    fn is_for_tests(self) -> bool {
        let graph = self.names.index.graph;
        let Some(context) = &graph.crate_context else {
            return false;
        };
        let tree = self.names.tree;
        let root = tree.modules().get(&tree.root());
        let root = root.and_then(|root| root.file_path());
        let mut targets = context.targets.iter();
        let is_product = targets.any(|own| Some(&own.root) == root && own.kind.is_product());
        let is_test_item = |item: PrimaryNodeId| {
            graph.find_node_unique(item.as_any()).is_ok_and(|node| {
                let mut attributes = node
                    .as_function()
                    .into_iter()
                    .flat_map(|own| &own.attributes);
                attributes.any(|own| own.name == "test")
                    || !context.cfg.includes_without_tests(node.cfgs())
            })
        };
        !is_product
            || tree.is_in_test(self.module, &context.cfg)
            || self.item.is_some_and(is_test_item)
    }

    pub(super) fn is_in(self, names: &ModuleNames<'_>) -> bool {
        !self.is_outside && std::ptr::eq(self.names.tree, names.tree)
    }

    fn from_outside(self) -> Self {
        Self {
            is_outside: true,
            ..self
        }
    }

    /// The builds that have the code here.
    fn builds(self) -> Builds {
        let item = self.item.map(|item| item.as_any());
        let parts: Vec<_> = item.into_iter().chain(self.part).collect();
        let conditional = &self.names.index.conditional;
        let builds = &self.names.builds;
        let own = builds
            .of(conditional, Some(self.module), &parts, false)
            .builds;
        self.only.map_or(own, |only| own.and(only))
    }

    /// For the code of `part`, which stands in the item here.
    pub(super) fn of_part(self, part: AnyNodeId) -> Self {
        Self {
            part: Some(part),
            ..self
        }
    }

    fn scope(self) -> Scope {
        self.block.map_or(Scope::Module(self.module), Scope::Block)
    }

    /// What is around a block: another block, or the module.
    fn outer(self) -> Option<Self> {
        let key = self.block?;
        Some(match key.initializer() {
            Some(id) => self.names.around(id.into(), self.module),
            None => Self {
                block: self.names.tree.code_block(key).and_then(|own| own.around),
                ..self.names.at(self.module)
            },
        })
    }

    /// What the module declares or imports as `name`, without glob imports, as far as it exists for `user`.
    fn named(self, name: &str, user: Place<'a>) -> impl Iterator<Item = PrimaryNodeId> {
        let own = self.names.names.get(&self.scope());
        let own = own.and_then(|own| own.get(name)).into_iter().flatten();
        own.copied()
            .filter(move |id| !self.names.is_off_for(*id, user))
    }

    /// All that the module declares or imports, by the name, in the same way.
    fn all_named(
        self,
        user: Place<'a>,
    ) -> impl Iterator<Item = (&'a str, impl Iterator<Item = PrimaryNodeId>)> {
        let own = self.names.names.get(&self.scope()).into_iter().flatten();
        own.filter_map(move |(name, _)| {
            let mut ids = self.named(name, user).peekable();
            ids.peek().is_some().then_some((*name, ids))
        })
    }

    /// The glob imports that bring `user` something, or could.
    fn globs(self, user: Place<'a>) -> impl Iterator<Item = ImportNodeId> {
        let globs = self.names.globs.get(&self.scope());
        globs.into_iter().flatten().copied().filter(move |glob| {
            let read = self.names.read_by(*glob);
            !self.names.is_off_for((*glob).into(), user)
                && !read.is_some_and(|read| read.names.is_off_for(read.module.into(), user))
        })
    }

    /// The items and imports of the module that may be named in `user`.
    pub(super) fn visible_to(self, user: Place<'a>) -> Result<Vec<PrimaryNodeId>, SynParserError> {
        let named = self.all_named(user).flat_map(|(_, ids)| ids);
        let mut visible = Vec::new();
        for id in named.chain(self.globs(user).map(PrimaryNodeId::from)) {
            if self.names.is_visible(id, user)? {
                visible.push(id);
            }
        }
        Ok(visible)
    }

    /// What `name` stands for in this module when `user` names it, without the import `skip`.
    ///
    /// As in rustc, only what `user` may see counts, a glob import takes only what its own module may see, and
    /// a name of the module itself hides the same name from its glob imports. In the block of a const or
    /// static, a name of the block hides the one around it.
    ///
    /// An import from another crate may be only a macro, such as a derive that shares its trait's name. It hides
    /// the names around a block, but not those of glob imports, unless it is from the standard library.
    pub(super) fn lookup(
        self,
        name: &str,
        namespace: Namespace,
        user: Place<'a>,
        skip: Option<ImportNodeId>,
    ) -> Result<Vec<Binding<'a>>, SynParserError> {
        self.lookup_beside(name, namespace, user, &skip.into_iter().collect())
    }

    /// [`Self::lookup`] without the imports in `open`.
    fn lookup_beside(
        self,
        name: &str,
        namespace: Namespace,
        user: Place<'a>,
        open: &FxHashSet<ImportNodeId>,
    ) -> Result<Vec<Binding<'a>>, SynParserError> {
        let mut ways = Ways::new(open.clone());
        let mut place = self;
        loop {
            let found = place.lookup_once(name, namespace, &[user], &mut ways)?;
            if found.is_empty()
                && let Some(key) = place.block
                && self.names.can_be_made(key, name)
            {
                return Ok(vec![Binding::if_there(Perhaps::unknown(place.module))]);
            }
            match place.outer() {
                Some(outer) if found.is_empty() => place = outer,
                _ => return Ok(found),
            }
        }
    }

    /// `users` are the module that names something and those whose glob imports lead here: see [`ways`].
    fn lookup_once(
        self,
        name: &str,
        namespace: Namespace,
        users: &[Place<'a>],
        ways: &mut Ways<'a>,
    ) -> Result<Vec<Binding<'a>>, SynParserError> {
        let mut found: Vec<Binding<'a>> = Vec::new();
        let mut has_own = false;
        for id in self.named(name, users[0]) {
            if matches!(id, PrimaryNodeId::Import(id) if ways.open.contains(&id)) {
                continue;
            }
            if let Some(binding) = self.names.binding(id, namespace, users[0], 0)? {
                let is_unknown =
                    binding.items.is_empty() && !binding.is_undecided() && self.block.is_none();
                has_own |= !(is_unknown && self.names.may_be_a_macro(id));
                match self.sight_of(id, namespace, users)? {
                    Sight::Yes => found.push(binding),
                    Sight::No => {}
                    Sight::Unknown => {
                        found.push(Binding::if_there(Perhaps::unknown(self.module)));
                    }
                }
            }
        }
        if has_own {
            return Ok(found);
        }
        // Each step from here on goes further out.
        if let Some(why) = self.perhaps_there(name, namespace, users, found.is_empty())? {
            found.push(Binding::if_there(why));
            return Ok(found);
        }
        // An import by name, of which only the package that it leads to could say whether it has this kind of name
        let by_name = found.len();
        let inner_users = through(users, self);
        let mut more = None;
        for glob in self.globs(users[0]) {
            if !self.is_visible(glob.into(), users)? || !ways.enter(glob, &inner_users) {
                continue;
            }
            let why = self.names.undecided_glob(glob, users[0]);
            let through: Vec<_> = match (self.names.read_by(glob), why) {
                (_, Some(why)) if !why.why.needs_name() => vec![Binding::if_there(why)],
                (Some(place), _) => place.lookup_once(name, namespace, &inner_users, ways)?,
                (None, _) => {
                    let mut through = Vec::new();
                    for variant in self.names.variants_through(glob, name, namespace) {
                        let mut sight = Sight::Yes;
                        if let Importable::Variant(id) = variant.id {
                            for user in &inner_users {
                                sight = sight.and(self.names.sees_variant(id, namespace, *user)?);
                            }
                        }
                        if sight == Sight::Yes {
                            through.push(variant);
                        }
                    }
                    more = more.or(self.names.more_variants(glob, users[0])?);
                    through
                }
            };
            let through = match why {
                Some(why) if !through.is_empty() => vec![Binding::if_there(why)],
                _ => through,
            };
            for binding in through {
                if found.iter().all(|known| known.id != binding.id) {
                    found.push(binding);
                }
            }
        }
        // An item comes before a glob, also if a macro makes it: `resolve_ident_in_module_globs_unadjusted` in
        // rustc_resolve/src/ident.rs, "cannot be shadowed by some new item/import expanded from a macro". Not while imports are
        // linked.
        let names = self.names;
        let can_be_hidden = names.index.hides_globs.contains(&self.module);
        if can_be_hidden && found.len() > by_name && names.tree.are_imports_settled() {
            return Ok(vec![Binding::if_there(Perhaps {
                module: self.module,
                why: Why::Unread,
            })]);
        }
        let counts_any = names.tree.are_imports_settled()
            && !matches!(users[0].asked_by(), AskedBy::Use | AskedBy::UseInside);
        if found.is_empty() && self.block.is_none() && counts_any {
            // Another module with this name can have it.
            let own = names.undecided_for(self.module.into(), users[0]);
            let own = own.filter(|why| why.why == Why::ByScript);
            found.extend(own.or(more).map(Binding::if_there));
        }
        Ok(found)
    }

    /// Why something without a node can be `name` in this module or block. `with_any`: also what can have any name.
    ///
    /// That does not count for every [`AskedBy`], and for most only when all imports are linked. In a `use` it counts from the
    /// start, as a link is never taken back.
    fn perhaps_there(
        self,
        name: &str,
        namespace: Namespace,
        users: &[Place<'a>],
        with_any: bool,
    ) -> Result<Option<Perhaps>, SynParserError> {
        let names = self.names;
        if let Some(key) = self.block
            && with_any
            && names.tree.are_imports_settled()
            && names.can_be_made(key, name)
        {
            return Ok(Some(Perhaps::unknown(self.module)));
        }
        self.perhaps_without_node(name, namespace, users, with_any)
    }

    /// The same for what the graph knows of: a derive in code, and an item there that only the script could bring.
    fn perhaps_without_node(
        self,
        name: &str,
        namespace: Namespace,
        users: &[Place<'a>],
        with_any: bool,
    ) -> Result<Option<Perhaps>, SynParserError> {
        let names = self.names;
        let Some(all) = names.index.perhaps_there.get(&self.scope()) else {
            return Ok(None);
        };
        let is_settled = names.tree.are_imports_settled();
        let by = users[0].asked_by();
        'names: for own in all {
            let counts = match (&own.name, by) {
                (PerhapsNamed::One(_), _) => true,
                (_, _) if !with_any => false,
                (PerhapsNamed::Any, AskedBy::Code | AskedBy::Type) => is_settled,
                (PerhapsNamed::Made, AskedBy::Code) => is_settled,
                (PerhapsNamed::Made, AskedBy::Type) => false,
                (PerhapsNamed::Any | PerhapsNamed::Made, AskedBy::Use) => false,
                (PerhapsNamed::Any | PerhapsNamed::Made, AskedBy::UseInside) => true,
                (PerhapsNamed::Glob(_), AskedBy::Code | AskedBy::Type) => is_settled,
                // Two glob imports: refused at each place in the path.
                (PerhapsNamed::Glob(_), AskedBy::Use | AskedBy::UseInside) => false,
            };
            if !counts || !own.can_be(name, namespace) {
                continue;
            }
            let for_user = |builds: Builds| builds.and(users[0].builds()).has_any();
            if !own.builds.is_none_or(for_user) {
                continue;
            }
            for user in users {
                let is_seen = own.visibility == VisibilityKind::Public
                    || user.is_in(names)
                        && names
                            .tree
                            .is_in_scope(&own.visibility, self.module, user.module)?;
                if !is_seen {
                    continue 'names;
                }
            }
            if let PerhapsNamed::Glob(path) = &own.name
                && let Some(inner) = self.asking(AskedBy::Use).perhaps_module(path)?
                && inner.names.knows_globs(inner.module)
                && inner
                    .lookup(name, namespace, self.asking(AskedBy::UseInside), None)?
                    .is_empty()
            {
                continue;
            }
            return Ok(Some(Perhaps {
                module: self.module,
                why: own.why,
            }));
        }
        Ok(None)
    }

    pub(super) fn asking(self, by: AskedBy) -> Self {
        Self { by, ..self }
    }

    fn asked_by(self) -> AskedBy {
        match (self.item, self.by) {
            (_, AskedBy::UseInside) => AskedBy::UseInside,
            (Some(PrimaryNodeId::Import(_)), _) => AskedBy::Use,
            (_, by) => by,
        }
    }

    /// For the name at this place in the path that is written here. It makes a difference in a `use`. In edition 2015 each name is
    /// one of a module, also the first.
    pub(super) fn at_name(self, index: usize) -> Self {
        match self.asked_by() {
            AskedBy::Use if index > 0 || self.names.tree.paths_from_root() => {
                self.asking(AskedBy::UseInside)
            }
            _ => self,
        }
    }

    /// Why nobody knows what the first name of `path`, the path of a type, stands for here. [`ModuleNames::explain`] does not look
    /// at the blocks around, nor at what hides the name of a glob import.
    pub(super) fn doubt_about_start(
        self,
        path: &[String],
    ) -> Result<Option<Cause>, SynParserError> {
        let Some(name) = path
            .first()
            .filter(|name| !traits_here::is_path_word(name) && *name != "Self")
        else {
            return Ok(None);
        };
        let found = self.lookup(name, Namespace::Type, self, None)?;
        Ok(found.iter().find_map(Binding::doubt))
    }

    /// Whether `name` stands for several types or modules here, or for one and something from another package.
    fn has_several(
        self,
        name: &str,
        user: Place<'a>,
        skip: Option<ImportNodeId>,
    ) -> Result<bool, SynParserError> {
        let found = self.lookup(name, Namespace::Type, user, skip)?;
        let mut items = found.iter().flat_map(|binding| &binding.items);
        let Some((_, first)) = items.next() else {
            return Ok(false);
        };
        Ok(self.names.has_more(&found) || items.any(|(_, item)| item != first))
    }

    fn is_visible(self, id: PrimaryNodeId, users: &[Place<'_>]) -> Result<bool, SynParserError> {
        for user in users {
            if !self.names.is_visible(id, *user)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// See [`ModuleNames::sight_of`].
    fn sight_of(
        self,
        id: PrimaryNodeId,
        namespace: Namespace,
        users: &[Place<'_>],
    ) -> Result<Sight, SynParserError> {
        let mut sight = Sight::Yes;
        for user in users {
            sight = sight.and(self.names.sight_of(id, namespace, *user)?);
        }
        Ok(sight)
    }

    /// The place with the items: for `mod name;`, the module of the file.
    pub(super) fn definition(self) -> Self {
        let definition = self.names.definitions.get(&self.module);
        Place {
            module: definition.copied().unwrap_or(self.module),
            ..self
        }
    }

    /// Why nothing in this module is called `name`. A named import behind one of its glob imports is certain: rustc refuses
    /// code where another one gives something else. Only what a macro makes could hide it.
    pub(super) fn not_named(self, name: &str) -> Result<Cause, SynParserError> {
        let cause = self.not_in();
        if !matches!(cause, Cause::MaybeFromGlob { .. }) {
            return Ok(cause);
        }
        for namespace in Namespace::ALL {
            for binding in self.lookup(name, namespace, self, None)? {
                if let Importable::Item(PrimaryNodeId::Import(id)) = binding.id
                    && binding.items.is_empty()
                    && let Some(known) = self.names.crate_named_by(id, &mut FxHashSet::default())
                {
                    return Ok(known);
                }
            }
        }
        Ok(cause)
    }

    fn not_in(self) -> Cause {
        let module = self.module;
        if self.names.index.with_unread.contains(&module) {
            Cause::MaybeFromMacro { module }
        } else if self.globs(self).next().is_some() {
            Cause::MaybeFromGlob { module }
        } else {
            Cause::NotFound { module }
        }
    }
}

pub(super) const BUILTIN_TYPES: [&str; 19] = [
    "bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64",
    "u128", "usize", "f16", "f32", "f64", "f128",
];

/// The functions, constants and constructors of the prelude.
pub(super) const PRELUDE_VALUES: [&str; 9] = [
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
