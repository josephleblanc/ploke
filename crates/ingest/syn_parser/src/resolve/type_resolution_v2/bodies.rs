//! What the names in the code of functions, consts and statics lead to.
//!
//! The second step of `design-call-graph.md`: what follows from names and from the types that are written. `x.glow()` needs
//! the type of `x`, and is listed with that cause. Each use has all that it can lead to as far as that is known, and
//! [`Answer`] says whether something is missing.

mod dropped;
mod elsewhere;
mod names;
pub mod sites;
mod std_runs;
mod steps;
#[cfg(test)]
mod tests;
mod types;
mod walk;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ploke_core::Answer;

use super::super::impls::{
    AssocId, CodeOwner, Impls, Member as Package, OutsideLinks, TraitRef, Ty,
};
use super::super::switched_off::switched_off;
use super::super::unresolved::{AskedBy, PRELUDE_VALUES, outside::OutsidePath};
use super::*;
use crate::parser::bodies::{BodyOwnerId, BodyPlace, UseKind};
use crate::parser::code::{Code, Item, LocalId, PathId};
use crate::parser::nodes::{
    DerivedBy, DerivedCode, EnumNode, EnumNodeId, FunctionNodeId, InitializerId, MacroKind,
    MethodNodeId, OrdinaryTypeDefId, StructNodeId, TypeAliasNodeId, TypeDefNode, UnionNodeId,
    VariantNodeId,
};
use crate::parser::visitor::parse_threads;
pub use dropped::{Captured, CodeValue, CodeValues};
pub use elsewhere::Around;
use elsewhere::Elsewhere;
use names::{Names, Site, Values};
pub use std_runs::StdRuns;
pub(in crate::resolve) use steps::CodeStep;
pub use types::{CodeTypes, HandedOver, Rule, Rules, TypeGap, Unknown, ValueCall};

/// What the code of one owner names.
#[derive(Debug, Clone)]
pub struct BodyReport<'g> {
    pub owner: BodyOwnerId,
    /// In the order of the text.
    pub uses: Vec<CodeUse<'g>>,
    /// The local name that a path means, by path. In `A(x) | B(x)` each `x` has an ID, and it is the last one.
    pub locals: Vec<(PathId, LocalId)>,
    /// What each expression and local name is.
    pub types: CodeTypes,
    /// What it runs of the standard library, if it is code of that.
    pub std_runs: Option<Box<StdRuns>>,
    /// The code itself. What `syn` does not read in it, and attributes that can change it, are in no use.
    pub code: &'g Code,
}

/// A place in the code that leads to other code, or names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeUse<'g> {
    pub place: BodyPlace,
    pub kind: UseKind,
    /// As it is written, with an empty name in front for `::a`. Of a call of a value only the name of a field.
    pub path: Vec<&'g str>,
    pub leads: Answer<Vec<Lead>, BodyCause>,
}

/// Something that a use leads to. All of those with [`How::One`], [`How::AnyImpl`] and [`How::Quiet`] are meant, and one of
/// those with [`How::OneOf`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Lead {
    pub how: How,
    pub to: LeadTo,
}

impl Lead {
    /// Those in `leads` that the code itself names. A function of `std` is the first, and after it is what it runs of ours.
    pub fn named_in(leads: &[Lead]) -> &[Lead] {
        match leads {
            [first, ..] if first.how == How::Quiet => std::slice::from_ref(first),
            leads => leads,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    One,
    OneOf,
    /// This item of a trait, or that of any impl.
    AnyImpl,
    /// This one of `std`. Its code is known: it runs nothing else. The path is that of the trait, and the types say which impl.
    Quiet,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeadTo {
    Item(BodyTargetId),
    /// An item of another member of the workspace, known by the type of what is there: the method of `x.glow()`. It holds as
    /// long as nobody changes a signature in the packages that this one depends on.
    Elsewhere(BodyTargetId),
    /// An item of another package, as in `outside_name`. What is there is looked up when both packages are stored.
    Outside(OutsidePath),
    /// An item in the code itself. The graph has no node for it, and its code counts for the owner.
    InCode,
    /// A function in an `extern` block in the code.
    Foreign(String),
}

/// Why a use can lead to more than what is known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum BodyCause {
    /// The same as for a type or an import.
    Name(Cause),
    /// A call of what a value holds, such as `run()` for a parameter `run`.
    OfValue,
    /// `<fn()>::new`
    NeedsTypes,
    /// `x.glow()`, where the type of `x` is not known because of this.
    NoType(Box<TypeGap>),
    /// The type or trait has no such item, which rustc would refuse.
    NoSuchItem,
    /// Something about an item or generic parameter in the code itself that is not looked up.
    InBody,
    /// A macro call in the same block can make an item of this name.
    MaybeMade,
    /// Macro calls in code are not expanded.
    MacroCall,
    /// A derive of `std` on an item in the code itself. The code that rustc makes for it is not in the tree.
    Derived,
    /// What the lookup of the item of a type does not know, in words.
    Doubt(String),
}

impl BodyCause {
    /// A short name, for counting.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Name(cause) => cause.label(),
            Self::OfValue => "a value",
            Self::NeedsTypes => "needs types",
            Self::NoType(gap) => gap.label(),
            Self::NoSuchItem => "no such item",
            Self::InBody => "in the body",
            Self::MaybeMade => "macro in the body?",
            Self::MacroCall => "macro call",
            Self::Derived => "derived",
            Self::Doubt(_) => "doubt",
        }
    }
}

macro_rules! targets {
    ($($kind:ident: $id:ty),+ $(,)?) => {
        /// What a name in code can be linked to.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum BodyTargetId {
            $($kind($id),)+
        }

        impl BodyTargetId {
            pub fn kind_str(self) -> &'static str {
                match self {
                    $(Self::$kind(_) => stringify!($kind),)+
                }
            }
        }

        impl From<BodyTargetId> for AnyNodeId {
            fn from(id: BodyTargetId) -> Self {
                match id {
                    $(BodyTargetId::$kind(id) => id.into(),)+
                }
            }
        }
    };
}
targets! {
    Function: FunctionNodeId,
    Method: MethodNodeId,
    Const: ConstNodeId,
    AssocConst: AssocConstNodeId,
    Static: StaticNodeId,
    Struct: StructNodeId,
    Union: UnionNodeId,
    Variant: VariantNodeId,
    Enum: EnumNodeId,
    Trait: TraitNodeId,
    TypeAlias: TypeAliasNodeId,
}

impl From<OrdinaryTypeDefId> for BodyTargetId {
    fn from(id: OrdinaryTypeDefId) -> Self {
        match id {
            OrdinaryTypeDefId::Struct(id) => Self::Struct(id),
            OrdinaryTypeDefId::Enum(id) => Self::Enum(id),
            OrdinaryTypeDefId::Union(id) => Self::Union(id),
            OrdinaryTypeDefId::TypeAlias(id) => Self::TypeAlias(id),
        }
    }
}

impl From<AssocId> for BodyTargetId {
    fn from(id: AssocId) -> Self {
        match id {
            AssocId::Method(id) => Self::Method(id),
            AssocId::Const(id) => Self::AssocConst(id),
        }
    }
}

/// A `pub` item of a type or trait of the library: what `Lamp::name` can mean in other packages.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Member {
    /// The type or trait, or an alias that leads to it.
    pub of: PrimaryNodeId,
    pub name: String,
    pub target: BodyTargetId,
}

/// Why an item that can have code has none that ploke reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoCode {
    /// Its code is in another language, or in another program.
    Foreign,
    /// A derive makes its code. One of `std` says why it is not known.
    Derived(DerivedBy),
    /// `fn go(&self);` in an impl. rustc takes that only if an attribute macro makes something else of it.
    Attribute,
    /// An item of a trait that each impl has to give.
    Declared,
}

/// What the code of a package names, and what it has for the code of others.
pub struct CodeReport<'g> {
    pub bodies: Vec<BodyReport<'g>>,
    /// All others that can have code.
    pub without: Vec<(BodyOwnerId, NoCode)>,

    /// Sorted by type and name. A name has several if impls for different arguments have it.
    pub members: Vec<Member>,
}

impl<'r> Site<'r> {
    /// `None` if the owner is not in this target.
    fn of<'a>(names: &'r TypeRelationResolver<'a>, code: &Code) -> Option<Self> {
        let inside = |id: InitializerId| match code.root {
            crate::parser::code::Root::ItemsInGraph(_) => Some(id),
            _ => None,
        };
        let item = |id: PrimaryNodeId, block: Option<InitializerId>| {
            let owner = block.map_or(CodeOwner::Item(id), CodeOwner::Inside);
            (owner, block)
        };
        let ((owner, block), scope) = match code.owner {
            BodyOwnerId::Function(id) => {
                let scope = GenericParamOwnerId::from(id).into();
                ((CodeOwner::Function(id), None), Some(scope))
            }
            BodyOwnerId::Method(id) => {
                let scope = GenericParamOwnerId::from(id).into();
                ((CodeOwner::Method(id), None), Some(scope))
            }
            BodyOwnerId::AssocConst(id) => ((CodeOwner::AssocConst(id), None), Some(id.into())),
            BodyOwnerId::Const(id) => (item(id.into(), inside(id.into())), Some(id.into())),
            BodyOwnerId::Static(id) => (item(id.into(), inside(id.into())), Some(id.into())),
            BodyOwnerId::Macro(id) => (item(id.into(), None), None),
        };
        let module = names.containing_module(code.owner.into())?;
        let context = scope.map(|owner| ResolutionContext {
            resolution_context_owner: owner,
            containing_module: Some(module),
        });
        let user = match (block, context, code.owner) {
            (Some(block), ..) => names.names.inside(block, module),
            (None, Some(context), _) => names.user(context, module),
            (None, None, BodyOwnerId::Macro(id)) => names.names.around(id.into(), module),
            (None, None, _) => names.names.at(module),
        };
        Some(Self {
            owner,
            context,
            user: user.asking(AskedBy::Code),
        })
    }
}

/// The items that can have code and are not in `codes`.
fn without_code(
    graph: &ParsedCodeGraph,
    codes: &[Arc<Code>],
) -> Result<Vec<(BodyOwnerId, NoCode)>, SynParserError> {
    let known: HashSet<BodyOwnerId> = codes.iter().map(|code| code.owner).collect();
    let mut found = Vec::new();
    // `has_text`: its code was there, so it is lost.
    let mut add = |id: BodyOwnerId, has_text: bool, why: Option<NoCode>| match why {
        _ if known.contains(&id) => Ok(()),
        Some(why) if !has_text => {
            found.push((id, why));
            Ok(())
        }
        _ => Err(SynParserError::InternalState(format!(
            "the code of {id:?} was not read, and nothing says why"
        ))),
    };
    for node in graph.functions() {
        add(node.id.into(), node.body.is_some(), Some(NoCode::Foreign))?;
    }
    for node in graph.statics() {
        add(node.id.into(), node.value.is_some(), Some(NoCode::Foreign))?;
    }
    for node in graph.consts() {
        add(node.id.into(), true, None)?;
    }
    for node in &graph.graph.macros {
        if let MacroKind::ProcedureMacro { .. } = node.kind {
            add(node.id.into(), true, None)?;
        }
    }
    let impls = graph.impls().iter();
    let impls = impls.map(|node| {
        let why = match node.derived_by {
            None => Some(NoCode::Attribute),
            Some(DerivedBy::Compiler(DerivedCode::Known) | DerivedBy::Recorded) => None,
            Some(by) => Some(NoCode::Derived(by)),
        };
        (&node.methods, &node.assoc_consts, why)
    });
    let traits = graph.traits().iter();
    let traits = traits.map(|node| (&node.methods, &node.assoc_consts, Some(NoCode::Declared)));
    for (methods, consts, why) in impls.chain(traits) {
        for node in methods {
            add(node.id.into(), node.body.is_some(), why)?;
        }
        for node in consts {
            add(node.id.into(), node.value.is_some(), why)?;
        }
    }
    Ok(found)
}

/// The uses of each of `codes`, in the same order. `None` for code that is not in this target.
fn uses_in_target<'g>(
    names: &Names<'_, '_>,
    codes: &'g [Arc<Code>],
) -> Result<Vec<Option<walk::Named<'g>>>, SynParserError> {
    let codes = codes.par_iter();
    let uses = codes.map(|code| {
        let site = tracing::trace_span!("index/read code/bodies/scope of a body")
            .in_scope(|| Site::of(names.names, code));
        site.map(|site| walk::uses_in(names, site, code))
            .transpose()
    });
    // Code can be nested deeply, above all what macros make
    parse_threads()?.install(|| uses.collect())
}

/// What the code in `codes` names and, for the code of `std`, does, as far as it is in the library of `graph`. `impls` has to know that package.
pub(in crate::resolve) fn uses_in_library<'a, 'g>(
    graph: &'a ParsedCodeGraph,
    trees: &'a [ModuleTree],
    impls: &Impls<'a>,
    codes: &'g [Arc<Code>],
) -> Result<Vec<(BodyReport<'g>, Option<Vec<CodeStep>>)>, SynParserError> {
    let Some(tree) = graph.library_tree(trees) else {
        return Ok(Vec::new());
    };
    let index = GraphIndex::new(graph);
    let resolver = TypeRelationResolver::new(&index, tree, None);
    let (tables, elsewhere) = (Tables::read(&[graph]), Elsewhere::default());
    let found = uses_in_target(&tables.names(&resolver, impls, &elsewhere), codes)?;
    let reports = found.into_iter().zip(codes).filter_map(|(found, code)| {
        let walk::Named {
            uses,
            locals,
            types,
            steps,
            std_runs,
        } = found?;
        let report = BodyReport {
            owner: code.owner,
            uses,
            locals,
            types,
            std_runs,
            code,
        };
        Some((report, steps))
    });
    Ok(reports.collect())
}

/// What the names in the code of a package need besides the modules.
pub(in crate::resolve) struct Tables<'a> {
    enums: HashMap<EnumNodeId, &'a EnumNode>,
    small: HashSet<&'a str>,
    values: Values,
}

impl<'a> Tables<'a> {
    pub(in crate::resolve) fn read(graphs: &[&'a ParsedCodeGraph]) -> Self {
        let mut enums = HashMap::new();
        let mut small = HashSet::new();
        for node in graphs.iter().flat_map(|graph| graph.defined_types()) {
            match node {
                TypeDefNode::Enum(node) => {
                    enums.insert(node.id, node);
                }
                TypeDefNode::Struct(node) => {
                    small.insert(&node.name[..]);
                }
                TypeDefNode::Union(_) | TypeDefNode::TypeAlias(_) => {}
            }
        }
        let mut values = Values::default();
        for (id, node) in &enums {
            let variants = node.variants.iter();
            values.enums.extend(variants.map(|own| (own.id, *id)));
        }
        for graph in graphs {
            let consts = graph.consts().iter();
            values
                .types
                .extend(consts.map(|node| (node.id.into(), node.type_id)));
            let statics = graph.statics().iter();
            values
                .types
                .extend(statics.map(|node| (node.id.into(), node.type_id)));
            small.extend(graph.consts().iter().map(|node| &node.name[..]));
            small.extend(graph.statics().iter().map(|node| &node.name[..]));
        }
        small.retain(|name| !name.starts_with(char::is_uppercase));
        Self {
            enums,
            small,
            values,
        }
    }

    fn names<'r>(
        &'r self,
        names: &'r TypeRelationResolver<'a>,
        impls: &'r Impls<'a>,
        elsewhere: &'r Elsewhere<'r>,
    ) -> Names<'r, 'a> {
        Names {
            names,
            impls,
            elsewhere,
            enums: &self.enums,
            small: &self.small,
            values: &self.values,
        }
    }
}

/// The header of an impl in the code.
pub(in crate::resolve) struct Header<'g> {
    pub item: &'g Item,
    pub of_trait: Option<HeaderTrait>,
    /// Open where a name is not known for certain, and for a parameter.
    pub self_type: Ty,
}

pub(in crate::resolve) enum HeaderTrait {
    Known(TraitRef),
    /// One that stands in the code too, so that nothing outside can name it.
    InCode,
    /// The name does not say for certain which one it is.
    Open,
}

/// Those in `code`, or none if it is not in the target of `names`.
pub(in crate::resolve) fn headers_in<'g, 'a>(
    tables: &Tables<'a>,
    names: &TypeRelationResolver<'a>,
    impls: &Impls<'a>,
    code: &'g Code,
) -> Result<Vec<Header<'g>>, SynParserError> {
    let Some(site) = Site::of(names, code) else {
        return Ok(Vec::new());
    };
    // A name of another member stays outside here, and that can be any type or trait of a member.
    let elsewhere = Elsewhere::default();
    let names = tables.names(names, impls, &elsewhere);
    parse_threads()?.install(|| walk::headers_in(&names, site, code))
}

/// What other packages can name of the types and traits of the library. As in rustc, an item that they cannot see is as if it
/// were not there.
fn members_of(
    graph: &ParsedCodeGraph,
    impls: &Impls<'_>,
    elsewhere: &Elsewhere<'_>,
) -> Result<Vec<Member>, SynParserError> {
    let mut members = Vec::new();
    let mut add = |of: PrimaryNodeId, name: &str, target: BodyTargetId| {
        let name = name.to_string();
        members.push(Member { of, name, target });
    };
    for node in graph.traits() {
        for item in &node.methods {
            add(node.id.into(), &item.name, BodyTargetId::Method(item.id));
        }
        for item in &node.assoc_consts {
            add(
                node.id.into(),
                &item.name,
                BodyTargetId::AssocConst(item.id),
            );
        }
    }
    // Each type with the aliases that lead to it
    let mut names: HashMap<OrdinaryTypeDefId, Vec<PrimaryNodeId>> = HashMap::new();
    let mut variants: HashMap<OrdinaryTypeDefId, &EnumNode> = HashMap::new();
    for node in graph.defined_types() {
        let (id, own) = match node {
            TypeDefNode::Struct(node) => (node.id.into(), node.id.into()),
            TypeDefNode::Union(node) => (node.id.into(), node.id.into()),
            TypeDefNode::Enum(node) => {
                variants.insert(node.id.into(), node);
                (node.id.into(), node.id.into())
            }
            TypeDefNode::TypeAlias(node) => match impls.def_of(&impls.type_of(node.id.into())?) {
                Some(id) if !elsewhere.has(id.into()) => (id, node.id.into()),
                _ => continue,
            },
        };
        names.entry(id).or_default().push(own);
    }
    for (id, node) in &variants {
        for of in &names[id] {
            for variant in &node.variants {
                add(*of, &variant.name, BodyTargetId::Variant(variant.id));
            }
        }
    }
    for (id, name, target) in impls.offered() {
        // A variant hides an item of the same name
        let mut hiding = variants
            .get(&id)
            .into_iter()
            .flat_map(|node| &node.variants);
        if hiding.all(|variant| variant.name != name) {
            for of in names.get(&id).into_iter().flatten() {
                add(*of, name, target.into());
            }
        }
    }
    members.sort_unstable();
    members.dedup();
    Ok(members)
}

/// As [`resolve_types_of_trees`], and what the code names, over all targets together. Both need the same tables of names.
/// Nothing is known of other members of the workspace.
pub fn resolve_types_and_bodies<'g>(
    graph: &'g ParsedCodeGraph,
    trees: &'g [ModuleTree],
) -> Result<(Vec<TypeRelationReport>, CodeReport<'g>), SynParserError> {
    let types = resolve_types_of_trees(graph, trees)?;
    let package = Package::read(graph, trees, OutsideLinks::default())?;
    let around = Around {
        members: &[],
        lookup: &|_| None,
    };
    let code = resolve_bodies(&package, &graph.graph.codes, trees, around)?;
    Ok((types, code))
}

/// What the code of `package` names, where the types can come from other members of the workspace. `codes` is all of its
/// code: see `take_codes`.
pub fn resolve_bodies<'g: 'm, 'c, 'm>(
    package: &Package<'g>,
    codes: &'c [Arc<Code>],
    trees: &'g [ModuleTree],
    around: Around<'m, 'm>,
) -> Result<CodeReport<'c>, SynParserError> {
    let graph = package.graph();
    let index = GraphIndex::new(graph);
    let package: &Package<'m> = package;
    let targets = package.with_others(around.members);
    let elsewhere = Elsewhere::new(around);
    let beside = Elsewhere::new(around).beside_library(package);
    let others = around.members.iter().map(|member| member.graph());
    let graphs = std::iter::once(graph).chain(others);
    let graphs: Vec<&'m ParsedCodeGraph> = graphs.collect();
    let library = graph.library_tree(trees);
    let library = library.and_then(|own| trees.iter().position(|tree| tree.root() == own.root()));
    let resolver = library.map(|at| TypeRelationResolver::new(&index, &trees[at], None));
    let tables = Tables::read(&graphs);

    let of_target = |at: usize| {
        let tree = &trees[at];
        let impls = tracing::info_span!("index/read code/impls of target")
            .in_scope(|| targets.impls(at))?;
        let other;
        let names = match &resolver {
            Some(own) if library == Some(at) => own,
            library => {
                other = TypeRelationResolver::new(&index, tree, library.as_ref());
                &other
            }
        };
        let off = switched_off(graph, tree);
        let elsewhere = match library == Some(at) {
            true => &elsewhere,
            false => &beside,
        };
        let names = tables.names(names, &impls, elsewhere);
        let mut found = tracing::info_span!("index/read code/bodies")
            .in_scope(|| uses_in_target(&names, codes))?;
        for (found, code) in found.iter_mut().zip(codes) {
            let module = names.names.containing_module(code.owner.into());
            if let (Some(found), Some(module)) = (found, module)
                && !code.in_one.is_empty()
            {
                // The types come from the code of both builds, so one part can change what all others lead to.
                for own in &mut found.uses {
                    let (leads, mut gaps) = match &own.leads {
                        Answer::All(leads) => (leads.clone(), Vec::new()),
                        Answer::AtLeast(some) => (some.found.clone(), some.gaps().to_vec()),
                    };
                    gaps.push(BodyCause::Name(Cause::InOneBuild { module }));
                    own.leads = Answer::new(leads, gaps);
                }
            }
        }
        if !off.is_empty() {
            for (found, code) in found.iter_mut().zip(codes) {
                let module = names.names.containing_module(code.owner.into());
                if let (Some(found), Some(module)) = (found, module)
                    && off.contains(&module)
                {
                    let cause = BodyCause::Name(Cause::SwitchedOff { module });
                    for own in &mut found.uses {
                        own.leads = Answer::new(Vec::new(), vec![cause.clone()]);
                    }
                }
            }
        }
        let members = match library == Some(at) {
            true => Some(members_of(graph, &impls, elsewhere)?),
            false => None,
        };
        let found = found.into_iter().enumerate();
        let found = found.filter_map(|(at, found)| Some((at, found?)));
        Ok::<_, SynParserError>((found.collect::<Vec<_>>(), members))
    };
    // Each needs its own impls, and those of all targets together much memory. So they are made on the threads that then read
    // the code of the target, and are gone after it.
    let of_targets = (0..trees.len()).into_par_iter().with_max_len(1);
    let of_targets = of_targets.map(of_target);
    let of_targets = parse_threads()?.install(|| of_targets.collect::<Result<Vec<_>, _>>())?;

    let mut all: Vec<Option<BodyReport>> = vec![None; codes.len()];
    let mut members = None;
    for (found, of_library) in of_targets {
        members = members.or(of_library);
        for (at, found) in found {
            let code = &codes[at];
            let walk::Named {
                uses,
                locals,
                types,
                steps: _,
                std_runs,
            } = found;
            let report = BodyReport {
                owner: code.owner,
                uses,
                locals,
                types,
                std_runs,
                code,
            };
            if all[at].replace(report).is_some() {
                return Err(SynParserError::InternalState(format!(
                    "{:?} is in two targets",
                    code.owner
                )));
            }
        }
    }
    types::share(all.iter_mut().flatten().map(|body| &mut body.types));
    let bodies = all.into_iter().zip(codes).map(|(found, code)| {
        found.ok_or_else(|| {
            SynParserError::InternalState(format!("{:?} is in no target", code.owner))
        })
    });
    Ok(CodeReport {
        bodies: bodies.collect::<Result<_, _>>()?,

        without: without_code(graph, codes)?,

        members: members.unwrap_or_default(),
    })
}
