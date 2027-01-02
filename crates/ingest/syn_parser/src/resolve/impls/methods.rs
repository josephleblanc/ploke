//! What `x.name()` means: the method lookup of rustc (`rustc_hir_typeck::method::probe`).
//!
//! The type of `x` gives a list of steps: `T`, then `*T`, and so on. At each step rustc tries a value, then `&`, then
//! `&mut`, and looks for a method whose `self` has just that type: first among those of the type itself and those that
//! a bound promises, then among the traits in scope. The first place with a method decides.
//!
//! What ploke cannot read, such as the methods of a trait of another package, can stand in an earlier place than what is
//! found. Then the answer is [`Answer::AtLeast`], with what was found and why it is not sure.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use ploke_core::Answer;
use ploke_mbe::Edition;

use super::{
    By, Choice, ImplDef, ImplKey, Impls, VarKind, WrittenArg, counts,
    known::{Known, StdItem},
    lives::Lives,
    lower::{Place, internal, own_args},
    solve::{AssocValue, Eval, Solver, is_const_var},
    std_runs::StdRun,
    ty::{
        self, Arg, AssocOf, CodeId, Const, Doubt, Goal, Leaf, OpaqueId, OpenId, ParamKey, StdId,
        TraitKey, TraitRef, Ty, TypeKey,
    },
};
use crate::{
    error::SynParserError,
    parser::{
        expand::edition_of,
        graph::GraphNode,
        nodes::{
            AnyNodeId, AsAnyNodeId, AssocConstNode, AssocConstNodeId, FunctionNodeId, ImplNode,
            ImplNodeId, InitializerId, MethodNode, MethodNodeId, ModuleNodeId, OrdinaryTypeDefId,
            OrdinaryTypeUseId, PrimaryNodeId, TraitNode, TraitNodeId, TypeDefNode,
        },
        types::{GenericParamNode, VisibilityKind},
    },
    resolve::unresolved::{outside::OutsideGlob, traits_here::TraitsHere},
};

/// How often `x` can be taken apart by `*`. rustc stops at 128.
const MAX_STEPS: usize = 32;

/// The item that has the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeOwner {
    Function(FunctionNodeId),
    Method(MethodNodeId),
    AssocConst(AssocConstNodeId),
    /// A const, static or anything else without parameters.
    Item(PrimaryNodeId),
    /// The block that is the value of this const or static, whose items are in the graph.
    Inside(InitializerId),
}

impl CodeOwner {
    pub(super) fn node(self) -> AnyNodeId {
        match self {
            Self::Function(id) => id.into(),
            Self::Method(id) => id.into(),
            Self::AssocConst(id) => id.into(),
            Self::Item(id) => id.as_any(),
            Self::Inside(id) => PrimaryNodeId::from(id).as_any(),
        }
    }
}

/// Where code stands: what its names mean, which bounds count and which traits are in scope.
#[derive(Clone)]
pub struct CodeSite<'a> {
    owner: CodeOwner,
    place: Place<'a>,
    module: ModuleNodeId,
    known: Vec<Goal>,
    traits: Vec<TraitKey>,
    /// Names in scope from other packages. Each may be a trait, and nobody knows the methods of these.
    unread: Vec<Doubt>,
    /// Traits that only one of the two builds has in scope. Their methods are known: see [`Impls::in_one_with`].
    in_one: Vec<TraitKey>,
    of_impl: OfImpl,
    /// Each `impl Shape` in the parameters of the function: a type parameter in other words.
    pub(super) arguments: Vec<OpaqueId>,
}

/// The trait of the innermost impl around the code, by its key or by why nobody knows its methods. In `impl fmt::Display for Lamp`,
/// `Display` is in scope, also if only `fmt` has a name. It is apart from the others, as an impl in the code takes its place.
#[derive(Clone, Default)]
struct OfImpl {
    traits: Vec<TraitKey>,
    unread: Vec<Doubt>,
}

impl<'a> CodeSite<'a> {
    /// The traits that are in scope for certain.
    fn traits(&self) -> impl Iterator<Item = &TraitKey> {
        let of_impl = self.of_impl.traits.iter();
        let more = of_impl.filter(|key| !self.traits.contains(key));
        self.traits.iter().chain(more)
    }

    fn unread(&self) -> impl Iterator<Item = &Doubt> {
        self.unread.iter().chain(&self.of_impl.unread)
    }

    /// Whether `ty` has the methods of its bounds without a `use` of the trait. As in rustc, `T` has them, and `T::Out`, a
    /// returned `impl Shape` or a `Vec<T>` with bounds of its own do not.
    fn has_bounds_of(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Param(_) | Ty::Object(_) => true,
            Ty::Opaque(id, _) => self.arguments.contains(id),
            _ => false,
        }
    }

    /// Whether the name of this trait of another package is in scope. The prelude always is.
    fn has_name_of(&self, of_trait: &TraitKey) -> bool {
        let is_prelude = matches!(of_trait, TraitKey::Outside { path } if path.starts_with(&["std".into(), "prelude".into()]));
        let asked = of_trait.has_method();
        is_prelude || asked.is_some_and(|asked| self.unread().any(|own| *own == asked))
    }

    pub(super) fn place(&self) -> &Place<'a> {
        &self.place
    }

    pub(super) fn known(&self) -> &[Goal] {
        &self.known
    }
}

/// What happens to `x` before the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Adjust {
    Deref,
    Reference {
        is_mutable: bool,
    },
    /// `[T; 3]` taken as `[T]`.
    Slice,
}

/// What an impl or a trait has as a value with a name of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AssocId {
    Method(MethodNodeId),
    /// Only a path can mean one, such as `Lamp::SIZE`.
    Const(AssocConstNodeId),
}

impl From<AssocId> for AnyNodeId {
    fn from(id: AssocId) -> Self {
        match id {
            AssocId::Method(id) => id.into(),
            AssocId::Const(id) => id.into(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum AssocNode<'a> {
    Method(&'a MethodNode),
    Const(&'a AssocConstNode),
}

impl<'a> AssocNode<'a> {
    pub(super) fn of_impl(node: &'a ImplNode) -> impl Iterator<Item = Self> {
        let consts = node.assoc_consts.iter().map(Self::Const);
        node.methods.iter().map(Self::Method).chain(consts)
    }

    pub(super) fn id(self) -> AssocId {
        match self {
            Self::Method(node) => AssocId::Method(node.id),
            Self::Const(node) => AssocId::Const(node.id),
        }
    }

    pub(super) fn any_id(self) -> AnyNodeId {
        match self {
            Self::Method(node) => node.id.into(),
            Self::Const(node) => node.id.into(),
        }
    }

    pub(super) fn name(self) -> &'a str {
        match self {
            Self::Method(node) => &node.name,
            Self::Const(node) => &node.name,
        }
    }

    fn visibility(self) -> &'a VisibilityKind {
        match self {
            Self::Method(node) => &node.visibility,
            Self::Const(node) => &node.visibility,
        }
    }

    /// In a trait: whether an impl can leave it out.
    pub(super) fn has_default(self) -> bool {
        match self {
            Self::Method(node) => node.body.is_some(),
            Self::Const(node) => node.value.is_some(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Declared {
    /// For a trait, the method in the trait.
    Here(AssocId),
    /// A method of a trait of another package, such as `std::clone::Clone::clone`.
    Outside(Vec<String>),
    /// The method of this name in the trait of the impl that has it. Which trait that is, is not known.
    Unnamed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    pub declared: Declared,
    /// The same in the record of the standard library, if that declares it.
    pub of_std: Option<StdItem>,
    pub runs: Runs,
    pub by: Vec<Adjust>,
    /// The type of `x` after `by`, or the type in the path. Unknowns of the question are in it.
    pub on: Ty,
    /// The trait that has it, as the lookup found it.
    pub of_trait: Option<TraitRef>,
    /// What the call gives. Parts that only the arguments of the call decide are open.
    pub output: Ty,
}

impl Method {
    /// Whether both are the same one, whatever the lookup had for the unknowns.
    fn is_same(&self, other: &Method) -> bool {
        (&self.declared, &self.runs, &self.by, &self.output)
            == (&other.declared, &other.runs, &other.by, &other.output)
    }

    /// Whether it can run a method of this package. For `T: From<Lamp>` that is one of any impl.
    pub fn can_be_ours(&self) -> bool {
        !matches!(self.runs, Runs::Outside | Runs::Nothing)
            || matches!(self.declared, Declared::Here(_))
    }

    /// Whether a type of `std` has it without a trait.
    pub fn is_of_std_type(&self) -> bool {
        matches!(
            self.of_std,
            Some(StdItem::OfImpl(..) | StdItem::ConstOfImpl(..))
        )
    }
}

/// The method that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runs {
    /// That of the impl, or the default in the trait.
    One(AssocId),
    /// One of `std` or of another package. It can call ours in turn: `vec.sort()` calls `Lamp::cmp`.
    Outside,
    /// One of `std` whose code runs nothing else.
    Nothing,
    /// That of an impl in this package, which code of `std` runs: `opener.sort()` the `cmp` of `ext::Opener`.
    Package(String),
    /// That of some impl of this trait, as for `T: Shape` and `dyn Shape`. `Impls::reach` lists them.
    Open(TraitKey),
    /// No method but the code of this closure or function, whose value stands in the code that the question is about: what
    /// `lamps.iter().map(|lamp| lamp.area())` runs.
    Code(CodeId),
    /// Code of `std` itself. Only what `std` runs has it, beside the method that says what is meant. See [`Impls::lists_runs`].
    Std(StdRun),
}

/// A method that the package does not have: one of one of these.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutsideMethod {
    /// Types that can have it themselves: that of `x`, and what `*` makes of it. `std::process::Command`, `str`, `slice`.
    /// A type of a package other than `std` can have more names than this one.
    pub types: Vec<Vec<String>>,
    /// Traits that can declare it. Of a name from another package, ploke does not know whether it is a trait.
    pub traits: Vec<Vec<String>>,
    /// The impl of the trait can be of any package, as for `T: Clone` and `dyn Write`.
    pub is_any_impl: bool,
    /// The method itself, if ploke knows which one it is.
    pub one: Option<Box<Method>>,
}

/// Why a call can run more than `Impls::reach` lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unlisted {
    /// Something of this package, or of those that it uses, cannot be read.
    Doubt(Doubt),
    /// One of `std` or of another package.
    Outside,
    /// An impl in a package that uses this one. Who knows all of these can ask them as well.
    Above,
    /// The code of an `async` block, a closure or a function, of any package: these have `Future` and `Fn` without an impl.
    WithoutImpl,
}

/// What a written call or path can mean. One of `methods`, or the one outside. It is never empty in an [`Answer::All`]: the
/// code compiles, so it means something. If nothing fits, that is the gap [`Doubt::NothingFits`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Candidates {
    /// First what rustc would take if none of the doubts holds.
    pub methods: Vec<Method>,
    /// One that this package neither declares nor has.
    pub outside: Option<OutsideMethod>,
    /// What decides which of these it is. Nothing else can be meant because of it.
    pub undecided: Vec<Doubt>,
}

impl Candidates {
    /// The only one.
    pub fn one(&self) -> Option<&Method> {
        match (&self.methods[..], &self.outside) {
            ([method], None) => Some(method),
            _ => None,
        }
    }

    /// The only one, also if it is outside.
    pub fn meant(&self) -> Option<&Method> {
        match (&self.methods[..], &self.outside) {
            ([], Some(outside)) => outside.one.as_deref(),
            _ => self.one(),
        }
    }

    fn of(methods: Vec<Method>) -> Self {
        Self {
            methods,
            ..Self::default()
        }
    }

    /// `with_names` fills it.
    fn outside() -> Self {
        Self::by_trait(Vec::new())
    }

    fn by_trait(traits: Vec<Vec<String>>) -> Self {
        Self {
            outside: Some(OutsideMethod {
                traits,
                ..OutsideMethod::default()
            }),
            ..Self::default()
        }
    }
}

pub(super) type Meant = Answer<Candidates, Doubt>;

fn nothing_fits() -> Meant {
    Answer::new(Candidates::default(), vec![Doubt::NothingFits])
}

/// The type of `x.field`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldLookup {
    One {
        ty: Ty,
        by: Vec<Adjust>,
    },
    /// With at least one doubt.
    Unknown(Vec<Doubt>),
}

/// `T`, `*T` and so on.
struct Steps {
    types: Vec<Ty>,
    /// Why the list may go on.
    end: Vec<Doubt>,
}

/// The methods and consts in the impls and traits of a package, by their names.
#[derive(Default)]
pub(super) struct Methods<'a> {
    /// Those of impls without a trait.
    inherent: HashMap<&'a str, Vec<(ImplNodeId, AssocNode<'a>)>>,
    /// Those that traits declare.
    of_traits: HashMap<&'a str, Vec<(TraitNodeId, AssocNode<'a>)>>,
    owners: HashMap<AssocId, Home>,
    /// Those of impls of traits that are not in the package. `std_items.rs` has most methods of `std`, and these not.
    foreign: HashMap<&'a str, Vec<(ImplNodeId, AssocNode<'a>, TraitKey)>>,
    /// Of each item in `nodes`, made when code asks for it.
    signatures: HashMap<AssocId, OnceLock<Written>>,
    nodes: HashMap<AssocId, AssocNode<'a>>,
    /// The names in impls of traits.
    given: HashSet<&'a str>,
}

#[derive(Clone, Copy)]
pub(super) enum Home {
    Impl(ImplNodeId),
    Trait(TraitNodeId),
}

impl Home {
    fn item(self) -> AnyNodeId {
        match self {
            Self::Impl(id) => id.into(),
            Self::Trait(id) => id.into(),
        }
    }
}

impl<'a> Methods<'a> {
    fn add(&mut self, own: AssocNode<'a>, home: Home) {
        self.owners.insert(own.id(), home);
        self.nodes.insert(own.id(), own);
        self.signatures.insert(own.id(), OnceLock::new());
    }

    /// Only what is in the impl, so that no name leads there.
    pub(super) fn add_items(&mut self, node: &'a ImplNode) {
        for own in AssocNode::of_impl(node) {
            self.add(own, Home::Impl(node.id));
        }
    }

    /// Without the items `perhaps`, which are not always there.
    pub(super) fn add_impl(&mut self, node: &'a ImplNode, perhaps: &[AssocNode<'a>]) {
        self.add_items(node);
        for own in AssocNode::of_impl(node) {
            if perhaps.iter().any(|one| one.id() == own.id()) {
                continue;
            }
            if node.trait_type.is_none() {
                let same = self.inherent.entry(own.name()).or_default();
                same.push((node.id, own));
            } else {
                self.given.insert(own.name());
            }
        }
    }

    pub(super) fn add_trait(&mut self, node: &'a TraitNode) {
        let consts = node.assoc_consts.iter().map(AssocNode::Const);
        for own in node.methods.iter().map(AssocNode::Method).chain(consts) {
            self.add(own, Home::Trait(node.id));
            let same = self.of_traits.entry(own.name()).or_default();
            same.push((node.id, own));
        }
    }

    /// Those that a trait without a node, or without such a method in `std_items.rs`, has only as this impl says.
    pub(super) fn add_foreign(&mut self, node: &'a ImplNode, of_trait: &TraitKey, known: &Known) {
        for own in AssocNode::of_impl(node) {
            let is_known = match of_trait {
                TraitKey::Own(_) => true,
                TraitKey::Std(id) => known.declares_item(*id, own.name()),
                TraitKey::Outside { .. } | TraitKey::Unnamed(_) => false,
            };
            if !is_known {
                let same = self.foreign.entry(own.name()).or_default();
                same.push((node.id, own, of_trait.clone()));
            }
        }
    }

    /// Whether an impl of the package has it for a trait of another one, or for one that ploke does not know.
    pub(super) fn has_foreign(&self, name: &str) -> bool {
        self.foreign.contains_key(name)
    }

    /// Whether the impl of a trait can have it. The traits themselves count, for what they give to every type.
    pub(super) fn is_given(&self, name: &str) -> bool {
        self.of_traits.contains_key(name) || self.given.contains(name)
    }

    pub(super) fn declared_in(&self, id: TraitNodeId, name: &str) -> Option<AssocId> {
        let mut same = self.of_traits.get(name)?.iter();
        same.find(|(own, _)| *own == id).map(|(_, node)| node.id())
    }

    fn has(&self, name: &str) -> bool {
        self.inherent.contains_key(name)
            || self.of_traits.contains_key(name)
            || self.given.contains(name)
    }
}

pub(super) type Found<T> = Result<T, SynParserError>;

/// A method that can be meant.
#[derive(Clone)]
enum Candidate<'a> {
    Inherent(ImplNodeId, AssocNode<'a>),
    /// `T: Shape`, `dyn Shape`: the trait as the bound asks it, of this type.
    Bound(Ty, TraitRef, TraitMethod<'a>),
    /// A trait in scope, with unknowns for its parameters, or one that is named.
    Trait(TraitRef, TraitMethod<'a>),
    /// A method in an impl of a trait of another package.
    Foreign(ImplNodeId, AssocNode<'a>, TraitKey),
    /// `T: Serialize`: such a trait as a bound of this type.
    ForeignBound(Ty, ImplNodeId, AssocNode<'a>, TraitKey),
    /// Of an impl of `std` without a trait.
    OfStd(StdItem),
}

#[derive(Clone, Copy)]
enum TraitMethod<'a> {
    Own(TraitNodeId, AssocNode<'a>),
    /// It is in this trait.
    Std(StdId, StdItem),
}

impl TraitMethod<'_> {
    fn is_of(self, method: &Method) -> bool {
        match self {
            Self::Own(_, node) => method.declared == Declared::Here(node.id()),
            Self::Std(_, item) => method.of_std == Some(item),
        }
    }
}

impl Candidate<'_> {
    /// Whether it comes before the traits in scope.
    fn is_first(&self) -> bool {
        !matches!(self, Candidate::Trait(..) | Candidate::Foreign(..))
    }
}

/// `name` in `x.name()`.
#[derive(Debug, Clone, Copy)]
pub struct MethodName<'q> {
    pub text: &'q str,
    /// See [`MethodCall::edition`](crate::parser::code::MethodCall::edition).
    pub edition: Option<Edition>,
}

impl<'q> From<&'q str> for MethodName<'q> {
    fn from(text: &'q str) -> Self {
        Self {
            text,
            edition: None,
        }
    }
}

/// A trait that can have an item with the name, made by a macro that nobody has read. What its `self` is, is not known.
struct MadeItem<'a> {
    of: Having,
    /// The item with this name that is written, if the macro can have changed it.
    written: Option<TraitMethod<'a>>,
    because: Doubt,
}

/// Which types have the trait.
enum Having {
    /// As for [`Candidate::Bound`]: this one.
    Bound(Ty),
    /// As for [`Candidate::Trait`]: those with an impl.
    Impl(TraitRef),
}

/// A name that is looked for, and what was found that is not sure.
struct Search<'q, 'a> {
    name: &'q str,
    edition: Option<Edition>,
    args: &'q [WrittenArg],
    /// `Lamp::name` in place of `lamp.name()`
    is_path: bool,
    /// `<Lamp as Shape>::name`
    has_trait: bool,
    /// Whether an impl of the package for a trait of another one has such a method, and the trait may be in scope under
    /// another name.
    can_be_foreign: bool,
    /// Why a trait in scope can have no node, with a method of this name.
    unread: Option<Doubt>,
    /// Why there can be a trait in scope that has no node.
    unread_trait: Option<Doubt>,
    /// See [`Impls::in_one_with`].
    in_one: Vec<Doubt>,
    has_std_types: bool,
    /// Whether methods of `std` count whose feature the crate does not name. rustc looks at them last.
    has_unstable: bool,
    made: Vec<MadeItem<'a>>,
    /// Those of `made` with a written item that can be at an earlier place than written.
    moved: Vec<(TraitMethod<'a>, Doubt)>,
    maybe: Vec<Method>,
    because: Vec<Doubt>,
}

/// The written arguments of an item of a record, which has at least that many parameters.
fn args_of_std(known: &Known, item: StdItem, args: &[WrittenArg]) -> Vec<Arg> {
    let kinds = known.kinds_of(item).into_iter();
    kinds
        .zip(args)
        .map(|(kind, arg)| arg.for_param(kind))
        .collect()
}

impl<'q, 'a> Search<'q, 'a> {
    fn new(name: MethodName<'q>, args: &'q [WrittenArg], is_path: bool) -> Self {
        let MethodName {
            text: name,
            edition,
        } = name;
        Self {
            name,
            edition,
            args,
            is_path,
            has_trait: false,
            can_be_foreign: false,
            unread: None,
            unread_trait: None,
            in_one: Vec::new(),
            has_std_types: false,
            has_unstable: false,
            made: Vec::new(),
            moved: Vec::new(),
            maybe: Vec::new(),
            because: Vec::new(),
        }
    }

    fn has_all_foreign(&mut self, candidates: &[Candidate<'_>], impls: &Impls<'_>) {
        let known = candidates
            .iter()
            .filter(|of| matches!(of, Candidate::Foreign(..)));
        let all = impls.methods.foreign.get(self.name).map_or(0, Vec::len);
        self.can_be_foreign = known.count() < all;
    }

    fn add(&mut self, doubt: Doubt) {
        if !self.because.contains(&doubt) {
            self.because.push(doubt);
        }
    }
}

/// What ploke calls the type of an impl of `std`: `std::vec::Vec`, or one name for one that is built in.
pub(super) fn name_in_std(ty: &Ty, known: &Known) -> Option<Vec<String>> {
    let built_in = |name: &str| Some(vec![name.to_string()]);
    match ty {
        Ty::Item(TypeKey::Std(id), _) => Some(known.type_of(*id).full_path()),
        Ty::Outside { path, .. } => Some(path.clone()),
        Ty::Builtin(name) => built_in(name),
        Ty::Slice(_) => built_in("slice"),
        Ty::Array(..) => built_in("array"),
        Ty::Pointer(..) => built_in("pointer"),
        // `dyn Any` has methods of its own.
        Ty::Object(goals) => goals.iter().find_map(|goal| match goal {
            Goal::Has(
                _,
                TraitRef {
                    key: TraitKey::Std(id),
                    ..
                },
            ) => Some(known.trait_of(*id).full_path()),
            _ => None,
        }),
        _ => None,
    }
}

fn with_name(mut path: Vec<String>, name: &str) -> Vec<String> {
    path.push(name.to_string());
    path
}

/// Whether nothing is known of this type, or of the one behind this reference.
fn is_anything(own: &Ty) -> bool {
    matches!(without_references(own), Ty::Open(_) | Ty::Var(_))
}

pub(super) fn without_references(own: &Ty) -> &Ty {
    match own {
        Ty::Reference(_, inner) => without_references(inner),
        own => own,
    }
}

/// Whether a value of this type, or behind this reference, has no other type. Not so for `T`, `impl Shape` and `dyn Shape`.
fn is_concrete(own: &Ty) -> bool {
    match own {
        Ty::Reference(_, inner) => is_concrete(inner),
        Ty::Param(_) | Ty::Var(_) | Ty::Object(_) | Ty::Opaque(..) | Ty::Assoc(_) | Ty::Open(_) => {
            false
        }
        Ty::Item(..)
        | Ty::Builtin(_)
        | Ty::Outside { .. }
        | Ty::Pointer(..)
        | Ty::Slice(_)
        | Ty::Array(..)
        | Ty::Tuple(_)
        | Ty::Function { .. }
        | Ty::Code(_)
        | Ty::Never => true,
    }
}

/// Traits that some types have without an impl, and whose methods run code of the package then. Of the others that rustc
/// gives (`rustc_trait_selection::traits::select::candidate_assembly`), `Clone` of a closure or tuple runs the `clone` of
/// its parts, which are listed, and the rest has no methods: `Copy`, `Sized`, `Send`, `Sync`, `Unpin`, `Freeze` and the like.
const WITHOUT_IMPL: [&str; 7] = [
    "Future",
    "Fn",
    "FnMut",
    "FnOnce",
    "AsyncFn",
    "AsyncFnMut",
    "AsyncFnOnce",
];

/// The bounds of an `impl Shape` name it without its bounds.
pub(super) fn is_same_type(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Opaque(a, _), Ty::Opaque(b, _)) => a == b,
        _ => a == b,
    }
}

/// Whether both are the same trait for sure.
fn is_one_trait(a: &TraitKey, b: &TraitKey) -> bool {
    a == b && !matches!(a, TraitKey::Unnamed(_))
}

/// Whether two names can be the same trait. A package can pass on a trait with another name, but not one of a package
/// above it. See `Impls::has_items_of` for those of `std`.
pub(super) fn can_be_same(a: &TraitKey, b: &TraitKey) -> bool {
    match (a, b) {
        (TraitKey::Outside { .. }, TraitKey::Outside { .. } | TraitKey::Std(_))
        | (TraitKey::Std(_), TraitKey::Outside { .. }) => true,
        (TraitKey::Unnamed(_), _) | (_, TraitKey::Unnamed(_)) => true,
        _ => a == b,
    }
}

/// What a method takes as `self` and gives, as it is written. For a const, its type.
#[derive(Clone)]
struct Written {
    receiver: Option<Ty>,
    output: Ty,
    /// What the method itself asks, if a part of the output is not known. That can be a `T::Unit` of a trait of another
    /// package, and then the line `where T: http::Layer` says whether there is one.
    asks: Vec<Goal>,
}

/// A candidate that fits at some place.
struct Fit {
    method: Method,
    doubts: Vec<Doubt>,
}

/// The items of an impl that other packages can name.
pub(super) fn offered_by(node: &ImplNode) -> impl Iterator<Item = (&str, AssocId)> {
    let items = AssocNode::of_impl(node);
    let items = items.filter(|own| *own.visibility() == VisibilityKind::Public);
    items.map(|own| (own.name(), own.id()))
}

impl<'a> Impls<'a> {
    /// The place of the code of `owner`.
    pub fn site(&self, owner: CodeOwner) -> Found<CodeSite<'a>> {
        let (place, item) = match owner {
            CodeOwner::Function(id) => {
                let node = self.functions.get(&id).copied();
                let node = node.ok_or_else(|| internal(format!("{id} is not in the graph")))?;
                let place = Place::of(&node.generic_params, &node.where_predicates);
                (place, AnyNodeId::from(id))
            }
            CodeOwner::Method(id) => {
                let node = self.method_node(id)?;
                let home = self.methods.owners[&AssocId::Method(id)];
                (self.in_method(home, node)?.from_inside(), home.item())
            }
            CodeOwner::AssocConst(id) => {
                let home = self.methods.owners.get(&AssocId::Const(id)).copied();
                let home = home.ok_or_else(|| internal(format!("{id} is not in the graph")))?;
                (self.in_home(home)?.from_inside(), home.item())
            }
            CodeOwner::Item(id) => (Place::of(&[], &[]), id.as_any()),
            CodeOwner::Inside(id) => (Place::of(&[], &[]), PrimaryNodeId::from(id).as_any()),
        };
        let (module, scope) = match owner {
            CodeOwner::Inside(id) => self.scopes.inside(id)?,
            _ => self.scopes.of(item)?,
        };
        let mut known = self.links.asked_in(&place)?;
        if let (Some(own @ Ty::Param(_)), Some(of_trait)) = (&place.self_type, &place.of_trait) {
            known.push(own.clone().has(of_trait.clone()));
        }
        // `x: impl Shape` is a parameter with a bound, in other words.
        let params = match owner {
            CodeOwner::Function(id) => &self.function_node(id)?.parameters[..],
            CodeOwner::Method(id) => &self.method_node(id)?.parameters[..],
            CodeOwner::AssocConst(_) | CodeOwner::Item(_) | CodeOwner::Inside(_) => &[],
        };
        for param in params {
            let ty = self.links.lower(param.type_id, &place)?;
            ty.any(&mut |part| {
                if let Ty::Opaque(_, goals) = part {
                    known.extend(goals.iter().filter_map(|goal| match goal {
                        Goal::Has(_, of_trait) => Some(part.clone().has(of_trait.clone())),
                        _ => None,
                    }));
                }
                false
            });
        }
        let mut site = CodeSite {
            owner,
            module,
            known: self.with_supertraits(known)?,
            traits: self.links.known.prelude_traits(self.scopes.edition()),
            unread: Vec::new(),
            in_one: Vec::new(),
            of_impl: OfImpl::default(),
            arguments: self.arguments_of(owner, &place)?,
            place,
        };
        let around = self.trait_of_impl_around(item)?;
        // A method of a trait has that trait too.
        let own = site.place.of_trait.iter().map(|of| of.key.clone());
        for key in own.chain(around) {
            match key.has_method() {
                Some(doubt) => site.of_impl.unread.push(doubt),
                None => site.of_impl.traits.push(key),
            }
        }
        self.add_here(&mut site, scope);
        if let Some(some) = &scope.in_one {
            self.add_in_one(&mut site, some);
        }
        if let Some(some) = &scope.perhaps {
            let of_any_name = self.more_here(&mut site, some);
            let of_any_name = of_any_name.iter().map(|key| self.doubt_of_trait(key));
            site.unread.extend(of_any_name);
        }
        Ok(site)
    }

    /// The trait of the innermost impl around `item`, which stands in the code of its method or constant. In rustc this is
    /// `current_trait_ref` in `rustc_resolve/src/late.rs`, which only `with_optional_trait_ref` sets, for each impl: an inner
    /// function, module or trait keeps it, and an inner impl without a trait takes it away.
    fn trait_of_impl_around(&self, item: AnyNodeId) -> Found<Option<TraitKey>> {
        if ImplNodeId::try_from(item).is_ok() {
            return Ok(None);
        }
        let around = self.scopes.code_around(item);
        let mut impls = around.iter().rev();
        let Some(id) = impls.find_map(|id| ImplNodeId::try_from(*id).ok()) else {
            return Ok(None);
        };
        let of_trait = self.in_home(Home::Impl(id))?.of_trait;
        Ok(of_trait.map(|of| of.key))
    }

    /// `site` inside of an impl in the code that has no node. `of_trait` is that of its header, as if a `use` brought it.
    pub(in crate::resolve) fn site_in_impl(
        &self,
        site: &CodeSite<'a>,
        of_trait: &[TraitNodeId],
        outside: &[Vec<String>],
    ) -> CodeSite<'a> {
        let mut header = CodeSite {
            traits: Vec::new(),
            unread: Vec::new(),
            ..site.clone()
        };
        let known = self.links.known;
        let own = of_trait.iter().map(|id| known.key_of_trait(*id));
        self.add_to_site(&mut header, own, outside.iter(), std::iter::empty());
        CodeSite {
            of_impl: OfImpl {
                traits: header.traits,
                unread: header.unread,
            },
            ..site.clone()
        }
    }

    /// Adds what only one of the two builds has in scope.
    fn add_in_one(&self, site: &mut CodeSite<'a>, some: &TraitsHere) {
        let more = self.more_here(site, some);
        site.in_one.extend(more);
    }

    /// The traits of `some` that are not in scope at `site` for certain. What nobody knows among these names goes to `site`.
    fn more_here(&self, site: &mut CodeSite<'a>, some: &TraitsHere) -> Vec<TraitKey> {
        let mut other = CodeSite {
            traits: Vec::new(),
            unread: Vec::new(),
            in_one: Vec::new(),
            ..site.clone()
        };
        self.add_here(&mut other, some);
        other
            .traits
            .retain(|key| !site.traits().any(|own| own == key));
        site.unread.extend(other.unread);
        other.traits
    }

    /// The doubt whether a method is one of this trait.
    fn doubt_of_trait(&self, key: &TraitKey) -> Doubt {
        match key {
            TraitKey::Own(id) => Doubt::Names(vec![self.links.trait_nodes[id].name.clone()]),
            TraitKey::Std(id) => Doubt::Names(self.links.known.trait_of(*id).full_path()),
            TraitKey::Outside { path } => Doubt::Names(path.clone()),
            TraitKey::Unnamed(id) => Doubt::Unnamed(*id),
        }
    }

    /// The traits that only one build has in scope and that can have a method `name`. That build can call it where the other one
    /// calls another method, so it is not known what is called. A trait without the name takes no part in the call in either
    /// build: `assemble_extension_candidates_for_trait` in `rustc_hir_typeck/src/method/probe.rs` takes only the items of the
    /// trait itself that have the name (`impl_or_trait_item`), not those of its supertraits.
    fn in_one_with(&self, site: &CodeSite<'a>, name: &str) -> Vec<Doubt> {
        let can_have = |key: &TraitKey| match key {
            TraitKey::Own(_) => self.can_declare(key, name),
            TraitKey::Std(id) => {
                // The list of `std` that is written by hand does not have all methods.
                self.links.known.trait_of(*id).is_partial() || self.can_declare(key, name)
            }
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => true,
        };
        let traits = site.in_one.iter().filter(|key| can_have(key));
        traits.map(|key| self.doubt_of_trait(key)).collect()
    }

    /// Whether something says that the trait has `name`, or can have items that nobody has read.
    fn can_declare(&self, key: &TraitKey, name: &str) -> bool {
        let is_this = |own: &TraitKey| own == key;
        self.trait_method(key, name).is_some()
            || self.more_items(key).is_some()
            || !self.foreign_methods(name, is_this).is_empty()
    }

    fn add_here(&self, site: &mut CodeSite<'a>, here: &TraitsHere) {
        let known = self.links.known;
        let own = here.own.iter().map(|id| known.key_of_trait(*id));
        let outside = here.outside.iter();
        let outside = self.can_be_meant(outside.map(|(import, path)| (*import, path)));
        let globs: Vec<_> = here.globs.iter().collect();
        let paths = globs.iter().map(|(import, glob)| (*import, &glob.path));
        let paths = self.can_be_meant(paths);
        let globs = globs.iter().map(|(_, glob)| glob);
        let globs = globs.filter(|glob| paths.contains(&&glob.path));
        self.add_to_site(site, own, outside.into_iter(), globs);
    }

    /// `paths` without those that a `use` does not mean. It has several if its first name can be that of a package, and something
    /// that `use other::*` brings. rustc takes the one that is there, and refuses the code if both are: `visit_scopes` in
    /// `rustc_resolve/src/ident.rs`, E0659. So a path at which a package that is read has nothing is not meant, as long as the same
    /// `use` has another one.
    pub(in crate::resolve) fn can_be_meant<'p, K: PartialEq>(
        &self,
        paths: impl Iterator<Item = (Option<K>, &'p Vec<String>)>,
    ) -> Vec<&'p Vec<String>> {
        let known = self.links.known;
        let paths: Vec<_> = paths.collect();
        // `None` is a `use` that is not in the graph, and two of those are not one.
        let has_other = |import: &K| {
            let mut all = paths.iter();
            all.any(|(own, path)| own.as_ref() == Some(import) && !known.is_absent(path))
        };
        let is_meant = |(import, path): &&(Option<K>, &Vec<String>)| {
            let has_other = import.as_ref().is_some_and(has_other);
            !has_other || !known.is_absent(path)
        };
        let meant = paths.iter().filter(is_meant);
        meant.map(|(_, path)| *path).collect()
    }

    /// Whether a `use` of `path`, which leads to another package, brings a type, trait or module. `None` if nobody knows.
    pub(in crate::resolve) fn is_type_outside(&self, path: &[String]) -> Option<bool> {
        match self.links.types_outside.contains(path) {
            true => Some(true),
            false => self.links.known.is_type(path),
        }
    }

    fn arguments_of(&self, owner: CodeOwner, place: &Place<'a>) -> Found<Vec<OpaqueId>> {
        let params = match owner {
            CodeOwner::Function(id) => self.functions.get(&id).map(|node| &node.parameters[..]),
            CodeOwner::Method(id) => Some(&self.method_node(id)?.parameters[..]),
            CodeOwner::AssocConst(_) | CodeOwner::Item(_) | CodeOwner::Inside(_) => None,
        };
        let mut found = Vec::new();
        for param in params.into_iter().flatten() {
            self.links.lower(param.type_id, place)?.any(&mut |part| {
                if let Ty::Opaque(id, _) = part {
                    found.push(id.clone());
                }
                false
            });
        }
        Ok(found)
    }

    /// `site` inside of a block with `use` lines: the traits of the package that they bring, and the paths that lead to
    /// other packages.
    pub(in crate::resolve) fn site_with(
        &self,
        site: &CodeSite<'a>,
        traits: &[TraitNodeId],
        outside: &[Vec<String>],
        globs: &[OutsideGlob],
        in_one: &[TraitsHere],
    ) -> CodeSite<'a> {
        let mut site = site.clone();
        let known = self.links.known;
        let own = traits.iter().map(|id| known.key_of_trait(*id));
        self.add_to_site(&mut site, own, outside.iter(), globs.iter());
        for some in in_one {
            self.add_in_one(&mut site, some);
        }
        let mut in_one = std::mem::take(&mut site.in_one);
        in_one.retain(|key| !site.traits().any(|own| own == key));
        site.in_one = in_one;
        site
    }

    fn add_to_site<'p>(
        &self,
        site: &mut CodeSite<'a>,
        own: impl Iterator<Item = TraitKey>,
        outside: impl Iterator<Item = &'p Vec<String>>,
        globs: impl Iterator<Item = &'p OutsideGlob>,
    ) {
        let known = self.links.known;
        site.traits.extend(own);
        for path in outside {
            if let Some(id) = known.trait_at(path) {
                site.traits.push(known.trait_key(id));
            } else if known.type_at(path).is_none()
                && !known.is_no_trait(path)
                && !self.links.types_outside.contains(path)
            {
                site.unread.push(Doubt::Names(path.clone()));
            }
        }
        for glob in globs {
            let (traits, unread) = known.traits_by(glob);
            site.traits.extend(traits);
            site.unread.extend(unread.into_iter().map(Doubt::Names));
        }
        let mut seen = std::collections::HashSet::new();
        site.traits.retain(|key| seen.insert(key.clone()));
    }

    /// The type written as `id` in the signature or the header around the code.
    pub fn type_at(&self, site: &CodeSite<'a>, id: OrdinaryTypeUseId) -> Found<Ty> {
        self.links.lower(id, &site.place)
    }

    /// `Self`.
    pub fn self_type<'s>(&self, site: &'s CodeSite<'a>) -> Option<&'s Ty> {
        site.place.self_type.as_ref()
    }

    /// The path of a trait that is not ours. If it has none, nobody can look there for the method, and that is a gap.
    fn path_of(&self, key: &TraitKey) -> Result<Option<Vec<String>>, Doubt> {
        match key {
            TraitKey::Outside { path } => Ok(Some(path.clone())),
            TraitKey::Unnamed(id) => Err(Doubt::Unnamed(*id)),
            TraitKey::Std(id) => Ok(Some(self.links.known.trait_of(*id).full_path())),
            TraitKey::Own(_) => Ok(None),
        }
    }

    /// What `node`, in an impl of a trait that is not ours, is in that trait.
    fn declared_by(&self, key: &TraitKey, node: AssocNode<'_>) -> Declared {
        match self.path_of(key) {
            Ok(Some(path)) => Declared::Outside(with_name(path, node.name())),
            Ok(None) => Declared::Here(node.id()),
            Err(_) => Declared::Unnamed(node.name().to_string()),
        }
    }

    /// The path of the trait of this impl, if another package has the trait.
    pub fn foreign_trait_of(&self, id: ImplNodeId) -> Option<Vec<String>> {
        let def = &self.own[*self.places.get(&id)?];
        self.path_of(&def.of_trait.as_ref()?.key).ok()?
    }

    pub(super) fn method_node(&self, id: MethodNodeId) -> Found<&'a MethodNode> {
        match self.methods.nodes.get(&AssocId::Method(id)) {
            Some(AssocNode::Method(node)) => Ok(node),
            _ => Err(internal(format!("{id} is not in the graph"))),
        }
    }

    pub(super) fn in_home(&self, home: Home) -> Found<Place<'a>> {
        match home {
            Home::Impl(id) => self.links.in_impl(self.links.impl_nodes[&id]),
            Home::Trait(id) => self.links.in_trait(id),
        }
    }

    pub(super) fn in_method(&self, home: Home, node: &'a MethodNode) -> Found<Place<'a>> {
        Ok(self.links.in_method(self.in_home(home)?, node))
    }

    /// `ty`, `*ty` and so on. The last one can be a slice instead of an array, which no `*` makes.
    pub fn steps(&self, site: &CodeSite<'a>, ty: &Ty) -> Found<Answer<Vec<Ty>, Doubt>> {
        let mut solver = Solver::new(self, &site.known);
        let Steps { types, end } = self.steps_in(&mut solver, ty)?;
        Ok(self.as_far_as_known(Answer::new(types, end)))
    }

    /// If `std` is known only from another release of Rust than that of the project, or this is not known, no answer is whole.
    /// This says so also where `std` has no part in it.
    pub(super) fn as_far_as_known<T>(&self, found: Answer<T, Doubt>) -> Answer<T, Doubt> {
        let Some(doubt) = self.release_doubt.clone() else {
            return found;
        };
        let (found, mut gaps) = match found {
            Answer::All(found) => (found, Vec::new()),
            Answer::AtLeast(some) => {
                let gaps = some.gaps().to_vec();
                (some.found, gaps)
            }
        };
        gaps.retain(|gap| *gap != Doubt::NothingFits);
        gaps.push(doubt);
        Answer::new(found, gaps)
    }

    fn steps_in(&self, solver: &mut Solver<'_, 'a>, ty: &Ty) -> Found<Steps> {
        let mut types: Vec<Ty> = Vec::new();
        let mut end = Vec::new();
        let mut next = Some(ty.clone());
        while let Some(ty) = next.take() {
            let ty = solver.normal(&ty)?;
            if types.contains(&ty) {
                break;
            }
            if types.len() == MAX_STEPS {
                end = vec![Doubt::TooDeep];
                break;
            }
            next = match &ty {
                Ty::Reference(_, inner) => Some((**inner).clone()),
                Ty::Open(id) => {
                    end = vec![Doubt::Type(*id)];
                    None
                }
                _ => {
                    let deref = self.links.known.trait_named("ops::Deref");
                    let of = AssocOf {
                        subject: ty.clone(),
                        of_trait: TraitRef::plain(TraitKey::Std(deref)),
                        name: "Target".to_string(),
                    };
                    match solver.value_of(&of)? {
                        AssocValue::Known(ty) => Some(ty),
                        AssocValue::Fixed => Some(Ty::Assoc(Box::new(of))),
                        AssocValue::None => None,
                        AssocValue::Unknown(doubts) => {
                            end = doubts;
                            None
                        }
                    }
                }
            };
            types.push(ty);
        }
        if let Some(Ty::Array(inner, _)) = types.last() {
            types.push(Ty::Slice(inner.clone()));
        }
        Ok(Steps { types, end })
    }

    /// What `x.name(..)` means for an `x` of type `ty`. `args` are those of `x.name::<..>(..)`, if they are written.
    pub fn method<'q>(
        &self,
        site: &CodeSite<'a>,
        ty: &Ty,
        name: impl Into<MethodName<'q>>,
        args: &'q [WrittenArg],
    ) -> Found<Answer<Candidates, Doubt>> {
        self.method_with(site, (ty, &[]), name.into(), args)
    }

    /// The same for a type with unknowns of the code: `vars` says what each can be.
    pub fn method_with(
        &self,
        site: &CodeSite<'a>,
        (ty, vars): (&Ty, &[VarKind]),
        name: MethodName<'_>,
        args: &[WrittenArg],
    ) -> Found<Answer<Candidates, Doubt>> {
        counts::count(counts::counter(11));
        let found = self.or_unstable(|has_unstable| {
            let search = Search::new(name, args, false);
            self.method_among(
                site,
                (ty, vars),
                Search {
                    has_unstable,
                    ..search
                },
            )
        })?;
        Ok(self.as_far_as_known(found))
    }

    /// As in rustc, methods whose feature the crate does not name are taken only if there is nothing else.
    fn or_unstable(&self, ask: impl Fn(bool) -> Found<Meant>) -> Found<Meant> {
        let is_nothing = |found: &Meant| match found {
            Answer::AtLeast(some) => some.gaps() == [Doubt::NothingFits],
            Answer::All(_) => false,
        };
        let found = ask(false)?;
        if self.links.known.is_of_source() {
            // A package can use all of its own, and the record does not say which those are
            // (`eval_stability_allow_unstable`, `rustc_middle/src/middle/stability.rs`).
            let all = ask(true)?;
            return Ok(match is_nothing(&found) || found == all {
                true => all,
                false => Answer::new(Candidates::default(), vec![Doubt::Several]),
            });
        }
        match self.links.known.is_whole() && is_nothing(&found) {
            true => ask(true),
            false => Ok(found),
        }
    }

    fn method_among(
        &self,
        site: &CodeSite<'a>,
        (ty, vars): (&Ty, &[VarKind]),
        mut search: Search<'_, 'a>,
    ) -> Found<Meant> {
        let name = search.name;
        let by_name = self.by_name(site, &mut search);
        let mut solver = Solver::new(self, &site.known);
        solver.add_vars(vars);
        let steps = self.steps_in(&mut solver, ty)?;
        if let Some(doubt) = self.named_in_code(search.name, &steps.types) {
            return Ok(Answer::new(Candidates::default(), vec![doubt]));
        }
        if let Some(found) = by_name {
            // `x: impl fmt::Debug` has `x.fmt()` though nothing in scope does.
            let mut has_it = false;
            for step in &steps.types {
                let bounds = solver.bounds_about(step)?;
                has_it |= bounds.iter().any(|goal| {
                    matches!(goal, Goal::Has(_, of) if self.trait_method(&of.key, search.name).is_some()
                        || self.more_items(&of.key).is_some())
                });
            }
            if !has_it {
                return Ok(match self.unread_for(&steps.types, &search) {
                    Some(doubt) => Answer::new(Candidates::default(), vec![doubt]),
                    None => self.with_names(found, site, &steps, &[], name),
                });
            }
        }

        // Of a type of which nothing is known, the list would have each method with this name, which is what its end says.
        // A number without a suffix has the methods of traits.
        let is_known = |step: &&Ty| !is_anything(step) || solver.is_open_number(step);
        let known = steps.types.iter().take_while(is_known);
        let known = &steps.types[..known.count()];
        let candidates = self.candidates(site, &mut solver, known, &mut search)?;
        search.has_all_foreign(&candidates, self);
        for (at, step) in known.iter().enumerate() {
            let mut by: Vec<Adjust> = vec![Adjust::Deref; at];
            if at > 0
                && matches!(step, Ty::Slice(_))
                && matches!(steps.types[at - 1], Ty::Array(..))
            {
                by[at - 1] = Adjust::Slice;
            }
            for reference in [None, Some(false), Some(true)] {
                let mut by = by.clone();
                let own = match reference {
                    None => step.clone(),
                    Some(is_mutable) => {
                        by.push(Adjust::Reference { is_mutable });
                        Ty::Reference(is_mutable, Box::new(step.clone()))
                    }
                };
                let place = (&own, &by[..]);
                if let Some(found) =
                    self.at_place(site, &mut solver, &candidates, place, &mut search)?
                {
                    return Ok(self.with_names(found, site, &steps, &candidates, name));
                }
            }
        }
        let mut end = steps.end.clone();
        let is_inherent =
            |of: &Candidate<'_>| matches!(of, Candidate::Inherent(..) | Candidate::OfStd(_));
        // That trait can have the method, which gives it a name. `with_names` keeps the doubt too: the trait can also lead to
        // a type of ours. With `T: http::Shine + Iterator<Item = Bulb>`, `Shine` can ask for
        // `Deref<Target = <Self as Iterator>::Item>`.
        if candidates.iter().all(is_inherent) {
            for doubt in &mut end {
                if let Doubt::ForeignTrait(key) = doubt
                    && let Some(asked) = key.has_method()
                {
                    *doubt = asked;
                }
            }
        }
        let found = self.at_end(search, end);
        Ok(self.with_names(found, site, &steps, &candidates, name))
    }

    /// What is known of a method outside.
    fn with_names(
        &self,
        found: Meant,
        site: &CodeSite<'a>,
        steps: &Steps,
        candidates: &[Candidate<'a>],
        name: &str,
    ) -> Meant {
        // Where something is missing already, it says why.
        let Answer::All(mut found) = found else {
            return found;
        };
        // The one trait may be known already.
        let is_open = |of: &&mut OutsideMethod| of.traits.is_empty() && of.one.is_none();
        let Some(of) = found.outside.as_mut().filter(is_open) else {
            return Answer::All(found);
        };
        let mut gaps = Vec::new();

        let mut add = |to_types: bool, path: Vec<String>| {
            let list = match to_types {
                true => &mut of.types,
                false => &mut of.traits,
            };
            if !list.contains(&path) {
                list.push(path);
            }
        };
        for step in &steps.types {
            if let Some(path) = name_in_std(step, self.links.known) {
                add(true, path);
            }
            match step {
                // `dyn Any` has methods without a trait.
                Ty::Object(goals) => {
                    for goal in goals {
                        if let Goal::Has(_, TraitRef { key, .. }) = goal {
                            match self.path_of(key) {
                                Ok(path) => path.into_iter().for_each(|path| add(true, path)),
                                Err(gap) => gaps.push(gap),
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for candidate in candidates {
            let key = match candidate {
                Candidate::Bound(_, of, _) | Candidate::Trait(of, _) => &of.key,
                Candidate::Foreign(_, _, key) | Candidate::ForeignBound(_, _, _, key) => key,
                Candidate::Inherent(..) | Candidate::OfStd(_) => continue,
            };
            match self.path_of(key) {
                Ok(path) => path.into_iter().for_each(|path| add(false, path)),
                Err(gap) => gaps.push(gap),
            }
        }
        let bounds = site.known.iter().filter_map(|goal| match goal {
            Goal::Has(_, TraitRef { key, .. }) => Some(key),
            _ => None,
        });
        for doubt in bounds.filter_map(TraitKey::has_method) {
            match doubt {
                Doubt::Names(path) => add(false, path),
                doubt => gaps.push(doubt),
            }
        }
        // If nothing is known of a type, its end says more than all imported names that can be a trait.
        let is_open = steps.types.iter().any(is_anything);
        for doubt in site.unread().chain(&self.in_one_with(site, name)) {
            match doubt {
                Doubt::Names(_) | Doubt::Unnamed(_) if is_open => {}
                Doubt::Names(path) => add(false, path.clone()),
                doubt => gaps.push(doubt.clone()),
            }
        }
        gaps.extend(steps.end.iter().cloned());
        let mut seen = std::collections::HashSet::new();
        gaps.retain(|gap| seen.insert(gap.clone()));
        of.is_any_impl = !steps.types.iter().all(is_concrete);
        if of.types.is_empty() && of.traits.is_empty() {
            found.outside = None;
            if found.methods.is_empty() && gaps.is_empty() {
                return nothing_fits();
            }
        }
        Answer::new(found, gaps)
    }

    /// What the function or const `Lamp::name` or, with `of_trait`, `<Lamp as Shape>::name` is. Variants are not looked for
    /// here. Arguments that are open can be anything, as in `Lamp::new()` for a `Lamp<T>`.
    pub fn item(
        &self,
        site: &CodeSite<'a>,
        ty: &Ty,
        of_trait: Option<&TraitRef>,
        name: &str,
        args: &[WrittenArg],
    ) -> Found<Answer<Candidates, Doubt>> {
        counts::count(counts::counter(12));
        let found = self.or_unstable(|has_unstable| {
            let search = Search::new(name.into(), args, true);
            self.item_among(
                site,
                ty,
                of_trait,
                Search {
                    has_unstable,
                    ..search
                },
            )
        })?;
        Ok(self.as_far_as_known(found))
    }

    fn item_among(
        &self,
        site: &CodeSite<'a>,
        ty: &Ty,
        of_trait: Option<&TraitRef>,
        mut search: Search<'_, 'a>,
    ) -> Found<Meant> {
        let name = search.name;
        let by_name = self.by_name(site, &mut search);
        let mut solver = Solver::new(self, &site.known);
        let ty = solver.open_as_vars(ty);
        // As rustc, a `_` in `<T as Give<_>>` is an unknown that the call says.
        let opened = of_trait.map(|of| solver.open_trait_as_vars(of));
        let of_trait = opened.as_ref();
        let ty = solver.normal(&ty)?;
        if let Some(doubt) = self.named_in_code(name, std::slice::from_ref(&ty)) {
            return Ok(Answer::new(Candidates::default(), vec![doubt]));
        }
        let mut site = site.clone();
        let steps = Steps {
            end: match ty {
                Ty::Open(id) => vec![Doubt::Type(id)],
                _ => Vec::new(),
            },
            types: vec![ty.clone()],
        };
        // Of a named trait, the method outside is known.
        let in_trait = |found: Meant, of: &TraitRef| match found {
            Answer::All(mut found) if found.outside.is_some() => {
                let outside = found.outside.take().expect("it is there");
                let path = match self.path_of(&of.key) {
                    Ok(Some(path)) => path,
                    Ok(None) => return Answer::new(found, vec![Doubt::NothingFits]),
                    Err(gap) => return Answer::new(found, vec![gap]),
                };
                found.outside = Some(OutsideMethod {
                    traits: vec![path],
                    is_any_impl: !is_concrete(&ty),
                    types: Vec::new(),
                    one: outside.one,
                });
                Answer::All(found)
            }
            found => found,
        };
        if let Some(found) = by_name {
            let doubt = match of_trait {
                Some(_) => search.unread.clone(),
                None => self.unread_for(std::slice::from_ref(&ty), &search),
            };
            if let Some(doubt) = doubt {
                return Ok(Answer::new(Candidates::default(), vec![doubt]));
            }
            return Ok(match of_trait {
                Some(of) if !matches!(of.key, TraitKey::Own(_)) => in_trait(found, of),
                _ => self.with_names(found, &site, &steps, &[], name),
            });
        }

        let candidates = match of_trait {
            None => self.candidates(&site, &mut solver, std::slice::from_ref(&ty), &mut search)?,
            Some(of_trait) => {
                site.unread.clear();
                site.of_impl.unread.clear();
                site.in_one.clear();
                search.in_one.clear();
                search.has_trait = true;
                match self.trait_method(&of_trait.key, name) {
                    Some(method) => vec![Candidate::Trait(of_trait.clone(), method)],
                    None => {
                        let of = || Having::Impl(of_trait.clone());
                        self.add_more_items(&of_trait.key, None, of, &mut search);
                        self.foreign_methods(name, |key| is_one_trait(key, &of_trait.key))
                    }
                }
            }
        };
        search.has_all_foreign(&candidates, self);
        let found = self.at_place(&site, &mut solver, &candidates, (&ty, &[]), &mut search)?;
        let found = match found {
            Some(found) => found,
            None => {
                if let Some(TraitRef { key, .. }) = of_trait
                    && let Some(doubt) = key.has_method()
                {
                    // The code compiles, so the type has the trait. For `T` one of our impls can be meant.
                    let is_one = matches!(ty, Ty::Item(..) | Ty::Builtin(_));
                    let same = self.foreign_methods(name, |own| can_be_same(own, key));
                    search.can_be_foreign = !is_one && !same.is_empty();
                    search.add(doubt);
                }
                self.at_end(search, Vec::new())
            }
        };
        Ok(match of_trait {
            Some(of) => in_trait(found, of),
            None => {
                // Such a type can be another name of any type of `std`. Its own name says it all.
                let is_unread = matches!(ty, Ty::Outside { .. });
                let found = match is_unread && self.is_elsewhere(&found, &ty, name) {
                    true => Answer::All(Candidates::outside()),
                    false => found,
                };
                self.with_names(found, &site, &steps, &candidates, name)
            }
        })
    }

    /// The answer if the name alone gives it.
    fn by_name(&self, site: &CodeSite<'a>, search: &mut Search<'_, 'a>) -> Option<Meant> {
        let name = search.name;
        search.unread = self.hidden_in(0);
        search.in_one = self.in_one_with(site, name);
        search.unread_trait = self.trait_without_node(site.owner);
        search.can_be_foreign = self.methods.has_foreign(name);
        // Which one of `std` it is, only the type says.
        if self.methods.has(name)
            || search.can_be_foreign
            || self.links.known.is_whole()
            || self.in_code.has_name(name)
        {
            return None;
        }
        // The impl of a trait of `std` can be ours: `lamp.clone()`.
        let known = self.links.known;
        let has_it = |key: &TraitKey| {
            matches!(key, TraitKey::Std(id) if known.declares_item(*id, name))
                || self.more_items(key).is_some()
        };
        let of_bounds = |goal: &Goal| matches!(goal, Goal::Has(_, of) if has_it(&of.key));
        if site.traits().any(has_it) || site.known.iter().any(of_bounds) {
            return None;
        }
        Some(Answer::All(Candidates::outside()))
    }

    /// Why something without a node can have the method of an `x` with these types, if nothing with a node has the name.
    fn unread_for(&self, types: &[Ty], search: &Search<'_, 'a>) -> Option<Doubt> {
        let on_type = types
            .iter()
            .find_map(|own| self.unread_on(own, search.name));
        on_type.or_else(|| search.unread_trait.clone())
    }

    /// Why an impl without a trait can have `name` and no node for it, in a method that takes `own` as `self`.
    fn unread_on(&self, own: &Ty, name: &str) -> Option<Doubt> {
        let ours = self.ours_in(own)?;
        let mut members = self.unread.members.iter();
        let member = members.find(|member| {
            member.name.as_ref().is_none_or(|own| own == name)
                && self.can_be_impl_of(member.of, ours)
        });
        if let Some(member) = member {
            return Some(member.because.clone());
        }
        let mut packages = self.packages_with(ours).into_iter();
        let hidden = packages.find_map(|package| self.hidden_in(package));
        hidden.or_else(|| self.macro_on(ours))
    }

    /// Whether the impl, which has no trait, can be one of the type `ours` of [`Self::ours_in`].
    fn can_be_impl_of(&self, id: ImplNodeId, ours: &Ty) -> bool {
        if !self.places.contains_key(&id) {
            return false;
        }
        match (&self.def(ImplKey::Own(id)).self_type, ours) {
            (Ty::Item(header, _), Ty::Item(asked, _)) => {
                header == asked || self.if_there.contains_key(&id)
            }
            _ => true,
        }
    }

    /// The type of an impl without a trait that the packages can have and whose methods take `own` as `self`. What is not
    /// known can be such a type.
    fn ours_in<'t>(&self, own: &'t Ty) -> Option<&'t Ty> {
        match own {
            Ty::Item(TypeKey::Own(_), _)
            | Ty::Object(_)
            | Ty::Open(_)
            | Ty::Var(_)
            | Ty::Assoc(_) => Some(own),
            // It can be the name of a type in another member.
            Ty::Outside { path, .. } => self.in_code.can_be_member(path).then_some(own),
            // `self: Rc<Self>`
            Ty::Item(TypeKey::Std(_), args) => match args.first() {
                Some(Arg::Type(inner)) => self.ours_in(inner),
                _ => None,
            },
            Ty::Reference(_, inner) => self.ours_in(inner),
            Ty::Param(_)
            | Ty::Opaque(..)
            | Ty::Pointer(..)
            | Ty::Slice(_)
            | Ty::Array(..)
            | Ty::Tuple(_)
            | Ty::Builtin(_)
            | Ty::Never
            | Ty::Code(_)
            | Ty::Function { .. } => None,
        }
    }

    /// Whether the type of the package in `own` has something with this name for certain, in an impl without a trait. Then no
    /// other such impl can have it, also none that has no node (E0592).
    fn has_inherent(
        &self,
        solver: &mut Solver<'_, 'a>,
        candidates: &[Candidate<'a>],
        own: &Ty,
        search: &Search<'_, 'a>,
    ) -> Found<bool> {
        let Some(own) = self.ours_in(own) else {
            return Ok(false);
        };
        // `impl Of<u8>` says nothing of an `Of<_>`.
        let is_open = own.any(&mut |part| match part {
            Ty::Var(_) | Ty::Open(_) | Ty::Assoc(_) | Ty::Array(_, Const::Var(_)) => true,
            Ty::Item(_, args) => args.iter().any(is_const_var),
            _ => false,
        });
        if is_open {
            return Ok(false);
        }
        let in_path = Search::new(search.name.into(), search.args, true);
        for candidate in candidates {
            if matches!(candidate, Candidate::Inherent(..))
                && let Some(fit) = self.fits(solver, candidate, own, &[], &in_path)?
                && fit.doubts.is_empty()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The methods that fit where `x`, with what stands in front of it, has the type `own`. For a path, `own` is the type
    /// of the impl.
    fn at_place(
        &self,
        site: &CodeSite<'a>,
        solver: &mut Solver<'_, 'a>,
        candidates: &[Candidate<'a>],
        (own, by): (&Ty, &[Adjust]),
        search: &mut Search<'_, 'a>,
    ) -> Found<Option<Meant>> {
        let known = self.links.known;

        // A method of `std` that the table does not have can be in this place.
        let of_std = match search.is_path {
            true => known.with_own_functions(own),
            false => known.with_own_self(own, search.name),
        };
        search.has_std_types |= of_std.is_some();
        let of_std = of_std.map(|path| Doubt::Partial(path.to_string()));
        let more_own = of_std.or_else(|| known.unread_of(own).map(Doubt::Unread));
        let more_own = more_own.or_else(|| match without_references(own) {
            // Such a method comes before that of a trait.
            Ty::Outside { path, .. } if known.is_whole() => Some(Doubt::ForeignType(path.clone())),
            _ => None,
        });
        for is_first in [true, false] {
            let mut has_earlier = !search.because.is_empty() || !search.maybe.is_empty();
            let mut sure: Vec<Method> = Vec::new();
            let mut fitted: Vec<&Candidate<'a>> = Vec::new();
            let mut has_maybe = false;
            for candidate in candidates.iter().filter(|of| of.is_first() == is_first) {
                let fit = self.fits(solver, candidate, own, by, search)?;
                let Some(Fit { method, doubts }) = fit else {
                    continue;
                };
                if doubts.is_empty() {
                    fitted.push(candidate);
                    if !sure.iter().any(|own| own.is_same(&method)) {
                        sure.push(method);
                    }
                    continue;
                }
                has_maybe = true;
                doubts.into_iter().for_each(|doubt| search.add(doubt));
                if !search.maybe.iter().any(|own| own.is_same(&method)) {
                    search.maybe.push(method);
                }
            }
            // Several bounds of one trait are one method, as in rustc; which argument of the trait is meant, the call
            // says. They count before `is_same`, which does not look at the arguments of the trait: with the same output
            // the first bound would be taken as certain.
            if fitted.len() > 1
                && let Some(fit) = self.one_method(solver, &fitted, &sure, (own, by), search)?
            {
                let Fit { method, doubts } = fit;
                if doubts.is_empty() {
                    sure = vec![method];
                } else {
                    sure.clear();
                    has_maybe = true;
                    doubts.into_iter().for_each(|doubt| search.add(doubt));
                    search.maybe.push(method);
                }
            }
            if !is_first {
                let in_one = search.in_one.clone();
                for doubt in site.unread().chain(&in_one) {
                    if !self.settles(solver, candidates, doubt, own, by, search)? {
                        search.add(doubt.clone());
                    }
                }
            }
            if sure.is_empty() {
                self.add_made(solver, own, is_first, search)?;
                // An impl from a macro call, or one of `std`, comes before the traits.
                if is_first && !search.has_trait {
                    more_own.iter().for_each(|doubt| search.add(doubt.clone()));
                    if let Some(doubt) = self.unread_on(own, search.name)
                        && !self.has_inherent(solver, candidates, own, search)?
                    {
                        search.add(doubt);
                    }
                } else if !is_first {
                    // Another impl of a trait that is known is a doubt about whether the type has that trait. So it is none
                    // where one fits for sure: two for one type are refused (E0119).
                    let doubt = match search.has_trait {
                        true => search.unread.clone(),
                        false => search.unread_trait.clone(),
                    };
                    doubt.into_iter().for_each(|doubt| search.add(doubt));
                }
                continue;
            }
            // What leads to an item under an attribute leads to the macro too. Any other method is only meant if that one is not
            // before it.
            for (written, because) in std::mem::take(&mut search.moved) {
                if !sure.iter().all(|method| written.is_of(method)) {
                    search.add(because);
                    has_earlier = true;
                }
            }
            let is_one = sure.len() == 1 && !has_maybe && search.maybe.is_empty();
            // The code compiles, so no trait that ploke has not read gives the same place a second method.
            let is_only = known.is_whole() && !has_earlier && search.unread.is_none();
            if is_one && (search.because.is_empty() || is_only) {
                let method = sure.remove(0);
                return Ok(Some(Answer::All(match method.declared {
                    Declared::Outside(ref path) if self.is_outside(&method, own) => {
                        let path = vec![path[..path.len() - 1].to_vec()];
                        let (types, traits) = match method.of_std {
                            Some(StdItem::OfImpl(..) | StdItem::ConstOfImpl(..)) => {
                                (path, Vec::new())
                            }
                            _ => (Vec::new(), path),
                        };
                        Candidates {
                            outside: Some(OutsideMethod {
                                types,
                                traits,
                                is_any_impl: false,
                                one: Some(Box::new(method)),
                            }),
                            ..Candidates::default()
                        }
                    }
                    _ => Candidates::of(vec![method]),
                })));
            }

            // Whichever it is, it is not ours.
            let is_guess = |doubt: &Doubt| match doubt {
                Doubt::Names(_) | Doubt::Partial(_) => true,
                Doubt::ForeignTrait(key) => !matches!(key, TraitKey::Unnamed(_)),
                _ => false,
            };
            let mut found = sure.iter().chain(&search.maybe);
            if !known.is_whole()
                && !search.can_be_foreign
                && found.all(|method| self.is_outside(method, own))
                && search.because.iter().all(is_guess)
            {
                return Ok(Some(Answer::All(Candidates::outside())));
            }
            let are_listed = !search.because.iter().any(|doubt| {
                matches!(
                    doubt,
                    Doubt::Names(_)
                        | Doubt::Unnamed(_)
                        | Doubt::Partial(_)
                        | Doubt::Macro(_)
                        | Doubt::Item(_)
                        | Doubt::Unread(_)
                        | Doubt::Within(_)
                        | Doubt::ForeignType(_)
                )
            });
            let is_any = matches!(without_references(own), Ty::Open(_) | Ty::Var(_));
            let are_listed = are_listed && !(is_any && known.is_whole() && !known.has_each_type());
            sure.append(&mut search.maybe);
            let mut found = Candidates::of(sure);
            let because = std::mem::take(&mut search.because);
            return Ok(Some(match are_listed {
                true => {
                    found.undecided = because;
                    Answer::All(found)
                }
                false => Answer::new(found, because),
            }));
        }

        Ok(None)
    }

    /// What fits at this place is one method if all of it is the same item of one trait: that of the trait, with a new unknown
    /// for each argument of the trait (`collapse_candidates_to_trait_pick` in `rustc_hir_typeck/src/method/probe.rs`, and
    /// `fresh_receiver_args` in `method/confirm.rs`). `T: Give<u8, Out = u8> + Give<u16, Out = String>` then has `x.give(a)`
    /// with `T: Give<?A>`, and the code says that `a: u16`, so `out: String`. The same name in two traits stays two.
    fn one_method(
        &self,
        solver: &mut Solver<'_, 'a>,
        fitted: &[&Candidate<'a>],
        sure: &[Method],
        (own, by): (&Ty, &[Adjust]),
        search: &Search<'_, 'a>,
    ) -> Found<Option<Fit>> {
        let Some(first) = sure.first() else {
            return Ok(None);
        };
        let Some(of_first) = &first.of_trait else {
            return Ok(None);
        };
        let is_one = sure.iter().all(|method| {
            method.declared == first.declared
                && method
                    .of_trait
                    .as_ref()
                    .is_some_and(|of| of.key == of_first.key)
        });
        if !is_one {
            return Ok(None);
        }
        let Some(&Candidate::Bound(subject, _, method)) =
            fitted.iter().find(|of| matches!(of, Candidate::Bound(..)))
        else {
            return Ok(None);
        };
        let params = match method {
            TraitMethod::Own(id, _) => own_args(&self.links.trait_node(*id)?.generic_params),
            TraitMethod::Std(id, _) => self.links.known.params_of_trait(*id),
        };
        let args = params
            .iter()
            .map(|param| solver.new_var_for(param))
            .collect();
        let fresh = of_first.with_args(args);
        let of = (subject.clone(), fresh);
        self.fits_trait(solver, of, *method, (own, by), search, true)
    }

    /// Whether our impls say enough of the trait that `doubt` names: it cannot have a method at this place, or it is one
    /// of ours.
    fn settles(
        &self,
        solver: &mut Solver<'_, 'a>,
        candidates: &[Candidate<'a>],
        doubt: &Doubt,
        own: &Ty,
        by: &[Adjust],
        search: &Search<'_, 'a>,
    ) -> Found<bool> {
        let mut can_take = None;
        for candidate in candidates {
            let Candidate::Foreign(id, node, key) = candidate else {
                continue;
            };
            if key.has_method().as_ref() != Some(doubt) {
                continue;
            }
            // Each impl has the kind of `self` that the trait has.
            let Written { receiver, .. } =
                self.signature(solver, Home::Impl(*id), *node, search.args)?;
            let self_type = &self.def(ImplKey::Own(*id)).self_type;
            can_take = Some(
                search.is_path
                    || match &receiver {
                        Some(Ty::Reference(is_mutable, inner)) if **inner == *self_type => {
                            matches!(own, Ty::Reference(own, _) if own == is_mutable)
                        }
                        Some(_) => true,
                        None => false,
                    },
            );
            if self.fits(solver, candidate, own, by, search)?.is_some() {
                return Ok(true);
            }
        }
        Ok(can_take == Some(false))
    }

    /// Adds why a trait can give this place a method that a macro has made. Where one is sure, there is no such other: rustc
    /// would refuse the call (E0034).
    fn add_made(
        &self,
        solver: &mut Solver<'_, 'a>,
        own: &Ty,
        is_first: bool,
        search: &mut Search<'_, 'a>,
    ) -> Found<()> {
        let mut found = Vec::new();
        for MadeItem {
            of,
            written,
            because,
        } in &search.made
        {
            let mut next = Some(own);
            while let Some(ty) = next {
                let has_it = match of {
                    Having::Bound(of) => is_first && is_same_type(of, ty),
                    Having::Impl(_) if is_first => false,
                    Having::Impl(of_trait) => {
                        let mark = solver.mark();
                        let found = solver.prove(vec![ty.clone().has(of_trait.clone())])?;
                        solver.undo(mark);
                        !matches!(found, Eval::No)
                    }
                };
                if has_it {
                    found.push((*written, because.clone()));
                    break;
                }
                // In a path the type is `Self`.
                next = match search.is_path {
                    true => None,
                    false => self.links.known.behind_pointer(ty),
                };
            }
        }
        for (written, because) in found {
            match written {
                Some(written) => search.moved.push((written, because)),
                None => search.add(because),
            }
        }
        Ok(())
    }

    /// Notes that the trait can have an item with the name that is not as it is written, if a macro can make one. `written`: the
    /// one that is there. Beside one that no macro has, there is no second with its name (E0428).
    fn add_more_items(
        &self,
        of_trait: &TraitKey,
        written: Option<TraitMethod<'a>>,
        of: impl FnOnce() -> Having,
        search: &mut Search<'_, 'a>,
    ) {
        let is_as_written = match written {
            Some(TraitMethod::Own(_, node)) => {
                let id: AnyNodeId = match node {
                    AssocNode::Method(node) => node.id.into(),
                    AssocNode::Const(node) => node.id.into(),
                };
                !self.links.changed.contains_key(&id)
            }
            // The record does not say which of its items they are.
            Some(TraitMethod::Std(..)) | None => false,
        };
        if !is_as_written && let Some(because) = self.more_items(of_trait) {
            let of = of();
            search.made.push(MadeItem {
                of,
                written,
                because,
            });
        }
    }

    /// The answer if no place has a method for sure.
    fn at_end(&self, mut search: Search<'_, 'a>, end: Vec<Doubt>) -> Meant {
        for (_, because) in std::mem::take(&mut search.moved) {
            search.add(because);
        }
        // For a `T: other::Shape`, that trait can also have `Deref` above it. If it has the method, that one comes first,
        // and if not, the link to it is missing.
        let named = search.because.clone();
        let is_after = |doubt: &Doubt| match doubt {
            Doubt::Paths(path, _) => named.contains(&Doubt::Names(path.clone())),
            Doubt::Type(Some(OpenId::Written(id))) => named.contains(&Doubt::Unnamed(Some(*id))),
            _ => false,
        };
        let end = end.into_iter().filter(|doubt| !is_after(doubt));
        end.for_each(|doubt| search.add(doubt));
        let is_outside = |doubt: &Doubt| match doubt {
            Doubt::Names(_) | Doubt::ForeignType(_) => true,
            Doubt::Partial(_) => !self.links.known.is_whole(),
            _ => false,
        };
        let Search { maybe, because, .. } = search;
        let is_ours = search.can_be_foreign || !because.iter().all(is_outside);
        match (maybe.is_empty(), because.is_empty()) {
            (true, true) if !search.has_std_types => nothing_fits(),
            (true, _) if because.is_empty() || !is_ours => Answer::All(Candidates::outside()),
            _ => Answer::new(Candidates::of(maybe), because),
        }
    }

    /// Every method `name` that an `x` with these steps can have.
    fn candidates(
        &self,
        site: &CodeSite<'a>,
        solver: &mut Solver<'_, 'a>,
        steps: &[Ty],
        search: &mut Search<'_, 'a>,
    ) -> Found<Vec<Candidate<'a>>> {
        let name = search.name;
        let mut found = Vec::new();
        let same = self.methods.inherent.get(name).into_iter().flatten();
        for &(id, node) in same {
            if self.places.contains_key(&id) && self.can_use(site, id, node)? {
                found.push(Candidate::Inherent(id, node));
            }
        }
        for step in steps {
            for item in self.links.known.items_of(step, name) {
                if !self.can_use_std(site, item)? {
                    continue;
                }
                let candidate = Candidate::OfStd(item);
                let is_new = !found.iter().any(|own| match own {
                    Candidate::OfStd(own) => *own == item,
                    _ => false,
                });
                if is_new {
                    found.push(candidate);
                }
            }
            let has_bounds = site.has_bounds_of(step);
            let mut bounds = solver.bounds_about(step)?;
            // One of ours or of `std` that is in scope comes below.
            bounds.retain(|goal| match goal {
                Goal::Has(_, of_trait) => has_bounds || site.has_name_of(&of_trait.key),
                Goal::Equal(..) | Goal::Unknown(_) => false,
            });
            bounds.extend(
                site.known
                    .iter()
                    .filter(|goal| {
                        matches!(goal, Goal::Has(ty, of) if is_same_type(ty, step)
                            && (has_bounds || site.has_name_of(&of.key)))
                    })
                    .cloned(),
            );
            let mut seen: Vec<TraitRef> = Vec::new();
            for goal in bounds {
                let Goal::Has(ty, of_trait) = goal else {
                    continue;
                };
                if !is_same_type(&ty, step) || seen.contains(&of_trait) {
                    continue;
                }
                let method = self.trait_method(&of_trait.key, name);
                let of = || Having::Bound(ty.clone());
                self.add_more_items(&of_trait.key, method, of, search);
                if let Some(method) = method {
                    seen.push(of_trait.clone());
                    found.push(Candidate::Bound(ty, of_trait, method));
                } else {
                    let same = self.foreign_methods(name, |key| is_one_trait(key, &of_trait.key));
                    if let Some(Candidate::Foreign(id, node, key)) = same.into_iter().next() {
                        found.push(Candidate::ForeignBound(ty, id, node, key));
                    } else if let Some(doubt) = of_trait.key.has_method() {
                        search.add(doubt);
                    }
                    seen.push(of_trait);
                }
            }
        }
        for key in site.traits() {
            let method = self.trait_method(key, name);
            if method.is_some() || self.more_items(key).is_some() {
                let params = match key {
                    TraitKey::Own(id) => own_args(&self.links.trait_node(*id)?.generic_params),
                    TraitKey::Std(id) => self.links.known.params_of_trait(*id),
                    TraitKey::Outside { .. } | TraitKey::Unnamed(_) => continue,
                };
                let of_trait = TraitRef {
                    key: key.clone(),
                    args: params
                        .iter()
                        .map(|param| solver.new_var_for(param))
                        .collect(),
                    lives: Lives::NONE,
                };
                let of = || Having::Impl(of_trait.clone());
                self.add_more_items(key, method, of, search);
                found.extend(method.map(|method| Candidate::Trait(of_trait, method)));
            }
        }
        found.extend(self.foreign_methods(name, |key| match key {
            // Two that are not known can be the same.
            TraitKey::Unnamed(_) => {
                let mut unread = site.unread();
                unread.any(|doubt| matches!(doubt, Doubt::Unnamed(_)))
            }
            TraitKey::Outside { .. } => site.has_name_of(key),
            key => site.traits().any(|own| own == key),
        }));
        Ok(found)
    }

    /// The methods `name` in impls of traits that are not in the package, for which only the impl says that the trait has
    /// such a method.
    fn foreign_methods(
        &self,
        name: &str,
        is_asked: impl Fn(&TraitKey) -> bool,
    ) -> Vec<Candidate<'a>> {
        let same = self.methods.foreign.get(name).into_iter().flatten();
        let same = same.filter(|(_, _, key)| is_asked(key));
        same.map(|(id, node, key)| Candidate::Foreign(*id, *node, key.clone()))
            .collect()
    }

    fn trait_method(&self, key: &TraitKey, name: &str) -> Option<TraitMethod<'a>> {
        match key {
            TraitKey::Own(id) => {
                let same = self.methods.of_traits.get(name)?;
                let (_, node) = same.iter().find(|(own, _)| own == id)?;
                Some(TraitMethod::Own(*id, *node))
            }
            TraitKey::Std(id) => {
                let item = self.links.known.item_of_trait(*id, name)?;
                Some(TraitMethod::Std(*id, item))
            }
            TraitKey::Outside { .. } | TraitKey::Unnamed(_) => None,
        }
    }

    /// Whether the crate can use it without a feature that it does not name.
    fn is_offered(&self, item: StdItem, search: &Search<'_, 'a>) -> bool {
        let known = self.links.known;
        let feature = known.feature_of(item);
        let can_use = |name| known.lists_runs() || self.scopes.has_feature(name);
        search.has_unstable || feature.is_none_or(can_use)
    }

    /// Whether the code may name this item of the impl.
    fn can_use(&self, site: &CodeSite<'a>, id: ImplNodeId, node: AssocNode<'_>) -> Found<bool> {
        let (home, _) = self.scopes.of(id.into())?;
        self.scopes.is_visible(node.visibility(), home, site.module)
    }

    /// The same for an item of `std`. Only its own code can name one that is not public.
    fn can_use_std(&self, site: &CodeSite<'a>, item: StdItem) -> Found<bool> {
        let Some(id) = self.links.known.private_node(item) else {
            return Ok(true);
        };
        match self.methods.owners.get(&id) {
            Some(Home::Impl(of)) => self.can_use(site, *of, self.methods.nodes[&id]),
            Some(Home::Trait(_)) => unreachable!("it is in an impl"),
            // `core` is read without `alloc`, and no crate can name what is not public in another.
            None => Ok(false),
        }
    }

    /// Whether the `self` of the candidate has the type `own`, and what the impl asks holds.
    fn fits(
        &self,
        solver: &mut Solver<'_, 'a>,
        candidate: &Candidate<'a>,
        own: &Ty,
        by: &[Adjust],
        search: &Search<'_, 'a>,
    ) -> Found<Option<Fit>> {
        let of_std = match candidate {
            Candidate::OfStd(item) => Some(*item),
            Candidate::Bound(_, _, TraitMethod::Std(_, item))
            | Candidate::Trait(_, TraitMethod::Std(_, item)) => Some(*item),
            _ => None,
        };
        if of_std.is_some_and(|item| !self.is_offered(item, search)) {
            return Ok(None);
        }
        let mark = solver.mark();
        let mut found = self.fits_in(solver, candidate, own, by, search)?;
        solver.undo(mark);
        // As in rustc, a condition that waits for a type which the rest of the code decides does not count against it.
        if let Some(fit) = &mut found {
            let is_known = |doubt: &Doubt| !matches!(doubt, Doubt::If(_) | Doubt::Several);
            fit.doubts.retain(is_known);
        }
        Ok(found)
    }

    fn fits_in(
        &self,
        solver: &mut Solver<'_, 'a>,
        candidate: &Candidate<'a>,
        own: &Ty,
        by: &[Adjust],
        search: &Search<'_, 'a>,
    ) -> Found<Option<Fit>> {
        match candidate {
            Candidate::Inherent(id, node) | Candidate::Foreign(id, node, _) => {
                let def = self.def(ImplKey::Own(*id));
                let not_there = self.not_there(def, [solver.resolve(own)]);
                let def = &*def.opened(&not_there);
                let values = solver.with_vars(def);
                let put = |leaf: Leaf<'_>| match leaf {
                    Leaf::Param(key) => values.get(key).cloned(),
                    Leaf::Var(_) | Leaf::ConstVar(_) => None,
                };
                let Written {
                    receiver,
                    output,
                    asks: own_asks,
                } = self.signature(solver, Home::Impl(*id), *node, search.args)?;
                let receiver = match search.is_path {
                    true => &def.self_type,
                    false => match &receiver {
                        Some(receiver) => receiver,
                        None => return Ok(None),
                    },
                };
                let receiver = receiver.opened(&not_there).replace(&put);
                let Some(mut doubts) = solver.equate(&receiver, own)? else {
                    return Ok(None);
                };
                let asks = def.asks.iter().map(|goal| goal.replace(&put)).collect();
                match solver.prove(asks)? {
                    Eval::Yes => {}
                    Eval::No => return Ok(None),
                    Eval::Maybe(more) => doubts.extend(more),
                }
                let output = output.replace(&put);
                if let Candidate::Inherent(..) = candidate {
                    let asks = own_asks.iter().map(|goal| goal.replace(&put));
                    match self.has_output(solver, &output, asks.collect())? {
                        Eval::Yes => {}
                        Eval::No => return Ok(None),
                        Eval::Maybe(more) => doubts.extend(more),
                    }
                }
                let method = Method {
                    declared: match candidate {
                        Candidate::Foreign(_, _, key) => self.declared_by(key, *node),
                        _ => Declared::Here(node.id()),
                    },
                    of_std: None,
                    runs: Runs::One(node.id()),
                    by: by.to_vec(),
                    on: solver.resolve(own),
                    of_trait: None,
                    output: self.closed(solver, &output)?,
                };
                Ok(Some(Fit { method, doubts }))
            }
            Candidate::OfStd(item) => {
                let args = args_of_std(self.links.known, *item, search.args);
                let of = self.signature_of_std(solver, *item, &args, None);
                let own_type = of.self_type.expect("it is in an impl");
                let receiver = match (search.is_path, of.receiver) {
                    (true, _) => &own_type,
                    (false, Some(ref receiver)) => &receiver.clone(),
                    (false, None) => return Ok(None),
                };
                let Some(mut doubts) = solver.equate(receiver, own)? else {
                    return Ok(None);
                };
                match solver.prove(of.around)? {
                    Eval::Yes => {}
                    Eval::No => return Ok(None),
                    Eval::Maybe(more) => doubts.extend(more),
                }
                match self.has_output(solver, &of.output, Vec::new())? {
                    Eval::Yes => {}
                    Eval::No => return Ok(None),
                    Eval::Maybe(more) => doubts.extend(more),
                }
                let known = self.links.known;
                let path = name_in_std(&own_type, known).unwrap_or_default();
                let method = Method {
                    declared: Declared::Outside(with_name(path, search.name)),
                    of_std: Some(*item),
                    runs: Runs::Outside,
                    by: by.to_vec(),
                    on: solver.resolve(own),
                    of_trait: None,
                    output: self.closed(solver, &of.output)?,
                };
                Ok(Some(Fit { method, doubts }))
            }
            Candidate::ForeignBound(subject, id, node, key) => {
                // Each impl has the kind of `self` that the trait has.
                let Written { receiver, .. } =
                    self.signature(solver, Home::Impl(*id), *node, search.args)?;
                let self_type = &self.def(ImplKey::Own(*id)).self_type;
                let mut doubts = Vec::new();
                let receiver = match receiver {
                    _ if search.is_path => subject.clone(),
                    None => return Ok(None),
                    Some(Ty::Reference(is_mutable, inner)) if *inner == *self_type => {
                        Ty::Reference(is_mutable, Box::new(subject.clone()))
                    }
                    Some(ty) if ty == *self_type => subject.clone(),
                    Some(_) => {
                        doubts.push(Doubt::ForeignTrait(key.clone()));
                        own.clone()
                    }
                };
                let Some(more) = solver.equate(&receiver, own)? else {
                    return Ok(None);
                };
                doubts.extend(more);
                let method = Method {
                    declared: self.declared_by(key, *node),
                    of_std: None,
                    runs: Runs::Open(key.clone()),
                    by: by.to_vec(),
                    on: solver.resolve(own),
                    of_trait: None,
                    output: Ty::Open(None),
                };
                Ok(Some(Fit { method, doubts }))
            }
            Candidate::Bound(subject, of_trait, method) => self.fits_trait(
                solver,
                (subject.clone(), of_trait.clone()),
                *method,
                (own, by),
                search,
                true,
            ),
            Candidate::Trait(of_trait, method) => {
                let subject = Arg::Type(Ty::Param(ParamKey::Object));
                let Arg::Type(subject) = solver.new_var_for(&subject) else {
                    unreachable!("a type gives a type");
                };
                self.fits_trait(
                    solver,
                    (subject, of_trait.clone()),
                    *method,
                    (own, by),
                    search,
                    false,
                )
            }
        }
    }

    /// `No` if the output has a `T::Target` for a `T` that has none, as `as_deref` of an `Option<u8>`. For methods that are
    /// in no trait, rustc looks at that before it takes one (`consider_probe` in `rustc_hir_typeck/src/method/probe.rs`).
    /// `asks` are those of the method itself, see `Written`.
    fn has_output(&self, solver: &mut Solver<'_, 'a>, output: &Ty, asks: Vec<Goal>) -> Found<Eval> {
        let mut parts = Vec::new();
        let mut open = None;
        output.any(&mut |part| {
            match part {
                Ty::Assoc(of) => parts.push(of.clone()),
                Ty::Open(id) => open = Some(*id),
                _ => {}
            }
            false
        });
        let mut doubts = Vec::new();
        for of in parts {
            match solver.value_of(&of)? {
                AssocValue::None => return Ok(Eval::No),
                AssocValue::Known(_) | AssocValue::Fixed => {}
                // It is enough that there is one.
                AssocValue::Unknown(_) => match solver.prove(vec![of.subject.has(of.of_trait)])? {
                    Eval::Yes => {}
                    Eval::No => return Ok(Eval::No),
                    Eval::Maybe(more) => doubts.extend(more),
                },
            }
        }
        // It can be a `T::Unit` of a trait that is not read, and there is one only if what the method asks holds.
        if let Some(open) = open {
            match solver.prove(asks)? {
                Eval::Yes => {}
                Eval::No => doubts.push(Doubt::Type(open)),
                Eval::Maybe(more) => doubts.extend(more),
            }
        }
        Ok(match doubts.is_empty() {
            true => Eval::Yes,
            false => Eval::Maybe(doubts),
        })
    }

    fn fits_trait(
        &self,
        solver: &mut Solver<'_, 'a>,
        (subject, of_trait): (Ty, TraitRef),
        method: TraitMethod<'a>,
        (own, by): (&Ty, &[Adjust]),
        search: &Search<'_, 'a>,
        is_bound: bool,
    ) -> Found<Option<Fit>> {
        let of_std = match method {
            TraitMethod::Std(_, item) => Some(item),
            TraitMethod::Own(..) => None,
        };
        let (receiver, output, declared) = match method {
            TraitMethod::Own(id, node) => {
                let home = Home::Trait(id);
                let Written {
                    receiver, output, ..
                } = self.signature(solver, home, node, search.args)?;
                let put = self.links.trait_values(id, &of_trait.args, &subject)?;
                (
                    receiver.map(|receiver| receiver.replace(&put)),
                    output.replace(&put),
                    Declared::Here(node.id()),
                )
            }
            TraitMethod::Std(id, item) => {
                let known = self.links.known;
                // As in rustc, whoever has written the name decides, and not the crate that has the call
                // (`method_name.span.edition()` in `rustc_hir_typeck/src/method/probe.rs`).
                let edition = search.edition;
                let edition = edition.unwrap_or_else(|| edition_of(self.scopes.edition()));
                if !search.is_path && known.is_hidden(id, own, edition) {
                    return Ok(None);
                }
                let around = Some((&subject, &of_trait));
                let args = args_of_std(known, item, search.args);
                let of = self.signature_of_std(solver, item, &args, around);
                let path = with_name(known.trait_of(id).full_path(), search.name);
                (of.receiver, of.output, Declared::Outside(path))
            }
        };
        let receiver = match (search.is_path, receiver) {
            (true, _) => subject.clone(),
            (false, Some(receiver)) => receiver,
            (false, None) => return Ok(None),
        };
        let Some(mut doubts) = solver.equate(&receiver, own)? else {
            return Ok(None);
        };
        let subject = solver.normal(&subject)?;
        let mut runs = Runs::Open(of_trait.key.clone());
        if !is_bound {
            match solver.prove(vec![subject.clone().has(of_trait.clone())])? {
                Eval::Yes => {}
                Eval::No => return Ok(None),
                Eval::Maybe(more) => doubts.extend(more),
            }
            if let Choice::Found { by, .. } = solver.choose(&subject, &of_trait)? {
                let (name, default) = match method {
                    TraitMethod::Own(_, node) => {
                        let default = node.has_default().then_some(Runs::One(node.id()));
                        (node.name(), default)
                    }
                    TraitMethod::Std(..) => (search.name, Some(Runs::Outside)),
                };
                let known = match by {
                    By::Impl(ImplKey::Own(id)) => match self.given_by(id, name) {
                        Some(given) => Some(Runs::One(given)),
                        None if self.unread.in_impls.contains_key(&id) => None,
                        None => default,
                    },
                    By::Impl(ImplKey::Std(id)) if self.links.known.is_quiet(id, name) => {
                        Some(Runs::Nothing)
                    }
                    By::Impl(ImplKey::Std(_)) => Some(Runs::Outside),
                    By::Language => {
                        let of_trait = of_trait.replace(&|leaf| solver.known_of(leaf));
                        Some(self.run_by_language(&subject, &of_trait, name))
                    }
                    By::Bound => None,
                };
                runs = known.unwrap_or(runs);
            }
        }
        let method = Method {
            declared,
            of_std,
            runs,
            by: by.to_vec(),
            on: solver.resolve(own),
            of_trait: Some(of_trait.replace(&|leaf| solver.known_of(leaf))),
            output: self.closed(solver, &output)?,
        };
        Ok(Some(Fit { method, doubts }))
    }

    /// What runs where a rule of the solver has answered. That a `u8` has `Clone` is one, and `std` has the impl, as it has
    /// those of `()`. Only for `()` and `Clone` there is none: rustc makes the code, a call for each field of the tuple, and here
    /// there is no field (`build_clone_shim` and `clone_fields`, `rustc_mir_transform/src/shim.rs`).
    fn run_by_language(&self, of: &Ty, of_trait: &TraitRef, name: &str) -> Runs {
        let known = self.links.known;
        let TraitKey::Std(id) = of_trait.key else {
            return Runs::Outside;
        };
        if *of == Ty::unit() && known.trait_of(id).std_path() == "clone::Clone" && name == "clone" {
            return Runs::Nothing;
        }
        // The same type and the same `Rhs`, and not an impl that is for more types.
        let is_it = |def: &ImplDef| {
            let same = |own: &TraitRef| own.args == of_trait.args;
            def.self_type == *of && def.of_trait.as_ref().is_some_and(same)
        };
        let mut impls = known.impls_of(id, Some(of)).filter(|def| is_it(def));
        let is_quiet = impls.any(|def| match def.key {
            ImplKey::Std(at) => known.is_quiet(at, name),
            ImplKey::Own(_) => false,
        });
        match is_quiet {
            true => Runs::Nothing,
            false => Runs::Outside,
        }
    }

    pub(super) fn given_by(&self, id: ImplNodeId, name: &str) -> Option<AssocId> {
        let mut given = AssocNode::of_impl(self.links.impl_nodes[&id]);
        given.find(|own| own.name() == name).map(AssocNode::id)
    }

    /// The methods with code that a call of this one can run. An empty [`Answer::All`] is right for a trait without impls:
    /// then no value has it, and the call never runs. If the method is [`Runs::One`], it is that one with each release of Rust;
    /// whether the call means this method is a question for [`Self::method`]. [`Runs::Code`] runs none.
    pub fn reach(&self, method: &Method) -> Answer<Vec<AssocId>, Unlisted> {
        match &method.runs {
            Runs::One(id) => Answer::All(vec![*id]),
            Runs::Outside | Runs::Package(_) => Answer::new(Vec::new(), vec![Unlisted::Outside]),
            Runs::Open(key) => self.reach_of(key, &method.declared),
            Runs::Nothing | Runs::Code(_) | Runs::Std(_) => Answer::All(Vec::new()),
        }
    }

    /// For each item of each trait that is declared in a package of the workspace: what a call can run that knows only the
    /// trait, as for `T: Shape` and `dyn Shape`. Where nobody knows what a macro makes, each of these has a gap.
    pub fn runs_of_traits(
        &self,
    ) -> impl Iterator<Item = (AssocId, Answer<Vec<AssocId>, Unlisted>)> + '_ {
        self.links.trait_nodes.iter().flat_map(move |(id, node)| {
            let key = self.links.known.key_of_trait(*id);
            let methods = node.methods.iter().map(AssocNode::Method);
            let items = methods.chain(node.assoc_consts.iter().map(AssocNode::Const));
            items.map(move |own| (own.id(), self.reach_of(&key, &Declared::Here(own.id()))))
        })
    }

    fn reach_of(&self, key: &TraitKey, declared: &Declared) -> Answer<Vec<AssocId>, Unlisted> {
        let mut methods = Vec::new();
        let mut gaps = Vec::new();

        let (name, default) = match declared {
            Declared::Here(id) => {
                let node = self.methods.nodes[id];
                (node.name(), node.has_default().then_some(*id))
            }
            Declared::Outside(path) => (path.last().map_or("", |name| name), None),
            Declared::Unnamed(name) => (&name[..], None),
        };
        let mut add = |doubt: Doubt| {
            let gap = Unlisted::Doubt(doubt);
            if !gaps.contains(&gap) {
                gaps.push(gap);
            }
        };

        for def in self.own_of_trait(key) {
            let (ImplKey::Own(id), Some(of_trait), false) =
                (def.key, &def.of_trait, def.is_negative)
            else {
                continue;
            };
            let given = self.given_by(id, name);
            if !is_one_trait(&of_trait.key, key) {
                // Without the method, it would be one that the trait outside gives.
                let has_none =
                    given.or(default).is_none() && !self.unread.in_impls.contains_key(&id);
                if has_none || !can_be_same(&of_trait.key, key) {
                    continue;
                }
                add(Doubt::ForeignTrait(of_trait.key.clone()));
            }
            if given.is_none()
                && let Some(doubt) = self.unread.in_impls.get(&id)
            {
                add(doubt.clone());
            }
            if let Some(runs) = given.or(default)
                && !methods.contains(&runs)
            {
                methods.push(runs);
            }
        }
        // An attribute on another trait does not count.
        let is_about = |item: &AnyNodeId| match (item, key) {
            (AnyNodeId::Trait(id), TraitKey::Own(own)) => id == own,
            (AnyNodeId::Trait(_), _) => false,
            _ => true,
        };
        let derives = self.unread.on_items.iter();
        let derives = derives.filter(|(item, _)| is_about(item));
        let derives = derives.flat_map(|(_, calls)| calls);
        let derives = derives.filter(|one| self.can_implement(one, Some(key)));
        let derives = derives.map(|one| &one.call);
        let calls = self.unread.calls.iter().map(|(_, call)| call);
        let calls = calls.chain(derives).min();
        let calls = calls.copied().map(Doubt::Macro).into_iter();
        let items = self.unread.items.first();
        let items = items.map(|(_, text)| Doubt::Item(text.clone()));
        calls
            .chain(items)
            .chain(self.listed_in_code(key))
            .for_each(add);
        let (is_offered, last) = match key {
            TraitKey::Own(id) => {
                let node = self.links.trait_nodes[id];
                (node.visibility == VisibilityKind::Public, None)
            }
            TraitKey::Std(id) => (true, Some(self.links.known.trait_of(*id).name())),
            TraitKey::Outside { path } => (true, path.last().map(String::as_str)),
            // It can be any trait.
            TraitKey::Unnamed(_) => (true, Some("Fn")),
        };
        if let Some(last) = last {
            gaps.push(Unlisted::Outside);
            if WITHOUT_IMPL.contains(&last) {
                gaps.push(Unlisted::WithoutImpl);
            }
        }
        if self.has_users && is_offered {
            gaps.push(Unlisted::Above);
        }
        gaps.extend(self.release_doubt.clone().map(Unlisted::Doubt));
        Answer::new(methods, gaps)
    }

    /// Whether no method of the package can run for this `x`, nor is declared here.
    fn is_outside(&self, method: &Method, own: &Ty) -> bool {
        if let Declared::Here(_) = method.declared {
            return false;
        }
        match self.reach(method) {
            Answer::All(all) => all.is_empty(),
            // For `T` it is the impl of whoever calls.
            Answer::AtLeast(_) if matches!(method.runs, Runs::Open(_)) && !is_concrete(own) => {
                false
            }
            Answer::AtLeast(some) => {
                let mut gaps = some.gaps().iter();
                some.found.is_empty()
                    && gaps.all(|gap| matches!(gap, Unlisted::Outside | Unlisted::Above))
            }
        }
    }

    /// The type of `self` and what the method gives, with an unknown for each parameter of the method that `args` does
    /// not give. There is no type of `self` for a function without it.
    fn signature(
        &self,
        solver: &mut Solver<'_, 'a>,
        home: Home,
        node: AssocNode<'a>,
        args: &[WrittenArg],
    ) -> Found<Written> {
        let known = &self.methods.signatures[&node.id()];
        let signature = match known.get() {
            Some(signature) => signature,
            None => {
                let signature = self.written_signature(home, node)?;
                known.get_or_init(|| signature)
            }
        };
        let params = match node {
            AssocNode::Method(node) => &node.generic_params[..],
            AssocNode::Const(_) => &[],
        };
        if params.is_empty() {
            return Ok(signature.clone());
        }
        let (names, values) = self.arguments(solver, params, args)?;
        let put = |leaf: Leaf<'_>| ty::put_for(&names, &values, &leaf);
        let receiver = signature.receiver.as_ref();
        Ok(Written {
            receiver: receiver.map(|receiver| receiver.replace(&put)),
            output: signature.output.replace(&put),
            asks: signature
                .asks
                .iter()
                .map(|goal| goal.replace(&put))
                .collect(),
        })
    }

    fn written_signature(&self, home: Home, node: AssocNode<'a>) -> Found<Written> {
        let node = match node {
            AssocNode::Method(node) => node,
            AssocNode::Const(node) => {
                let place = self.links.in_item(self.in_home(home)?, node.id);
                let ty = self.links.lower(node.type_id, &place)?;
                return Ok(Written {
                    receiver: None,
                    output: ty,
                    asks: Vec::new(),
                });
            }
        };
        let place = self.in_method(home, node)?;
        let receiver = node.parameters.iter().find(|param| param.is_self);
        // The method that this leads to has the call of the macro.
        let inside = place.clone().from_inside();
        let receiver = receiver.map(|param| self.links.lower(param.type_id, &inside));
        let (output, is_async) = (node.return_type, node.header.is_async);
        let output = self.output_of(node.id.into(), &place, output, is_async)?;
        let is_open = output.any(&mut |part| matches!(part, Ty::Open(_)));
        let asks = match is_open && place.made_type().is_none() {
            true => self.links.asked_by(&place.asks[0], &place)?,
            false => Vec::new(),
        };
        Ok(Written {
            receiver: receiver.transpose()?,
            output,
            asks,
        })
    }

    /// The parameters in `params`, and what each stands for.
    pub(super) fn arguments(
        &self,
        solver: &mut Solver<'_, 'a>,
        params: &'a [GenericParamNode],
        args: &[WrittenArg],
    ) -> Found<(Vec<Arg>, Vec<Arg>)> {
        let names = own_args(params);
        let kinds = self.links.kinds_of(params)?;
        // `x.collect::<Vec<_>>()`: all or none of them are written.
        let values = names.iter().enumerate();
        let values = values.map(|(at, name)| match args.get(at) {
            Some(arg) => arg.for_param(kinds[at]),
            None => solver.new_var_for(name),
        });
        let values = values.collect();
        Ok((names, values))
    }

    pub(super) fn output_of(
        &self,
        owner: AnyNodeId,
        place: &Place<'a>,
        output: Option<OrdinaryTypeUseId>,
        is_async: bool,
    ) -> Found<Ty> {
        if let Some(made) = place.made_type() {
            return Ok(made);
        }
        let ty = match output {
            Some(id) => self.links.lower(id, place)?,
            None => Ty::unit(),
        };
        if !is_async {
            return Ok(ty);
        }
        // Some type of which only `Future<Output = ..>` is known
        let future = TraitRef::plain(TraitKey::Std(
            self.links.known.trait_named("future::Future"),
        ));
        let own = Ty::Opaque(OpaqueId::Async(owner), Vec::new());
        let of = AssocOf {
            subject: own.clone(),
            of_trait: future.clone(),
            name: "Output".to_string(),
        };
        let sized = TraitRef::plain(TraitKey::Std(self.links.known.sized()));
        let goals = vec![own.clone().has(future), Goal::Equal(of, ty), own.has(sized)];
        Ok(Ty::Opaque(OpaqueId::Async(owner), goals))
    }

    /// `ty` with everything put in that is known, and nothing left that only this question knows.
    pub(super) fn closed(&self, solver: &mut Solver<'_, 'a>, ty: &Ty) -> Found<Ty> {
        let ty = solver.normal(ty)?;
        Ok(ty.without_vars())
    }

    /// What the function `Lamp::new` or `Shape::unit` with these arguments gives: `subject` is `Lamp<u8>`, and `args`
    /// are those of the function. What is not known is open.
    pub fn method_output(
        &self,
        id: MethodNodeId,
        subject: Option<&Ty>,
        args: &[WrittenArg],
    ) -> Found<Answer<Ty, Doubt>> {
        let output = self.method_output_among(id, subject, args)?;
        Ok(self.as_far_as_known(Answer::All(output)))
    }

    fn method_output_among(
        &self,
        id: MethodNodeId,
        subject: Option<&Ty>,
        args: &[WrittenArg],
    ) -> Found<Ty> {
        let node = self.method_node(id)?;
        let home = self.methods.owners[&AssocId::Method(id)];
        let place = self.in_method(home, node)?;
        let output = self.output_of(
            node.id.into(),
            &place,
            node.return_type,
            node.header.is_async,
        )?;
        let mut solver = Solver::new(self, &[]);
        let (names, values) = self.arguments(&mut solver, &node.generic_params, args)?;
        let output = output.replace(&|leaf| ty::put_for(&names, &values, &leaf));
        match home {
            Home::Impl(id) => {
                let def = self.def(ImplKey::Own(id));
                let values = solver.with_vars(def);
                let put = |leaf: Leaf<'_>| match leaf {
                    Leaf::Param(key) => values.get(key).cloned(),
                    Leaf::Var(_) | Leaf::ConstVar(_) => None,
                };
                if let Some(subject) = subject {
                    // A doubt leaves the parameters open.
                    solver.equate(&def.self_type.replace(&put), subject)?;
                }
                self.closed(&mut solver, &output.replace(&put))
            }
            Home::Trait(id) => {
                let own = own_args(&self.links.trait_node(id)?.generic_params);
                let own: Vec<_> = own.iter().map(|param| solver.new_var_for(param)).collect();
                let subject = subject.cloned().unwrap_or(Ty::Open(None));
                let put = self.links.trait_values(id, &own, &subject)?;
                self.closed(&mut solver, &output.replace(&put))
            }
        }
    }

    pub(super) fn function_node(
        &self,
        id: FunctionNodeId,
    ) -> Found<&'a crate::parser::nodes::FunctionNode> {
        let node = self.functions.get(&id).copied();
        node.ok_or_else(|| internal(format!("{id} is not in the graph")))
    }

    /// The place in the signature of the method.
    pub(super) fn around_method(&self, id: MethodNodeId) -> Found<Place<'a>> {
        self.in_method(
            self.methods.owners[&AssocId::Method(id)],
            self.method_node(id)?,
        )
    }

    pub(super) fn item_node(&self, id: AssocId) -> Found<(Home, AssocNode<'a>)> {
        let node = self.methods.nodes.get(&id).copied();
        let node = node.ok_or_else(|| internal(format!("{id:?} is not in the graph")))?;
        Ok((self.methods.owners[&id], node))
    }

    /// What `f::<args>()` gives.
    pub fn function_output(
        &self,
        id: FunctionNodeId,
        args: &[WrittenArg],
    ) -> Found<Answer<Ty, Doubt>> {
        let output = self.function_output_among(id, args)?;
        Ok(self.as_far_as_known(Answer::All(output)))
    }

    pub(super) fn function_output_among(
        &self,
        id: FunctionNodeId,
        args: &[WrittenArg],
    ) -> Found<Ty> {
        let node = self.function_node(id)?;
        let place = self.links.in_function(node);
        let output = self.output_of(
            node.id.into(),
            &place,
            node.return_type,
            node.header.is_async,
        )?;
        let mut solver = Solver::new(self, &[]);
        let (names, values) = self.arguments(&mut solver, &node.generic_params, args)?;
        let output = output.replace(&|leaf| ty::put_for(&names, &values, &leaf));
        self.closed(&mut solver, &output)
    }

    /// The type of `x.name` for an `x` of type `ty`. `name` is a number for `x.0`.
    pub fn field(&self, site: &CodeSite<'a>, ty: &Ty, name: &str) -> Found<FieldLookup> {
        Ok(match self.field_among(site, ty, name)? {
            FieldLookup::One { ty, by } => match self.release_doubt.clone() {
                Some(doubt) => FieldLookup::Unknown(vec![doubt]),
                None => FieldLookup::One { ty, by },
            },
            found => found,
        })
    }

    /// The place of the field `name` in a struct or union, if the code may name it. `x.name` passes over any other.
    fn visible_field(
        &self,
        site: &CodeSite<'a>,
        id: OrdinaryTypeDefId,
        name: &str,
    ) -> Found<Option<usize>> {
        let node = self.links.def(id)?;
        let fields = match node {
            TypeDefNode::Struct(node) => &node.fields[..],
            TypeDefNode::Union(node) => &node.fields[..],
            _ => &[],
        };
        let number = name.parse::<usize>().ok();
        let mut fields = fields.iter().enumerate();
        let found = fields.find(|(at, field)| match &field.name {
            Some(own) => own == name,
            None => Some(*at) == number,
        });
        let Some((at, field)) = found else {
            return Ok(None);
        };
        let (home, _) = self.scopes.of(node.any_id())?;
        let is_visible = self
            .scopes
            .is_visible(&field.visibility, home, site.module)?;
        Ok(is_visible.then_some(at))
    }

    fn field_among(&self, site: &CodeSite<'a>, ty: &Ty, name: &str) -> Found<FieldLookup> {
        let mut solver = Solver::new(self, &site.known);
        let steps = self.steps_in(&mut solver, ty)?;
        for (at, step) in steps.types.iter().enumerate() {
            let found = match step {
                Ty::Tuple(parts) => {
                    let at = name.parse::<usize>().ok();
                    at.and_then(|at| parts.get(at)).cloned()
                }
                Ty::Item(TypeKey::Own(id), _) if self.links.by_script.contains(id) => {
                    return Ok(FieldLookup::Unknown(vec![Doubt::Type(None)]));
                }
                Ty::Item(TypeKey::Own(id), args) => match self.visible_field(site, *id, name)? {
                    Some(at) => Some(self.parts_of(*id, args)?[at].clone()),
                    None => None,
                },
                Ty::Item(TypeKey::Std(id), _) if self.links.known.has_fields(*id) => {
                    let path = self.links.known.type_of(*id).shown();
                    return Ok(FieldLookup::Unknown(vec![Doubt::Partial(path)]));
                }
                Ty::Item(TypeKey::Std(id), args) => match self.def_of_std(*id) {
                    Some(own) => match self.visible_field(site, own, name)? {
                        Some(at) => self.links.known.field_at(*id, args, at),
                        None => None,
                    },
                    None => self.links.known.field_of(*id, args, name),
                },
                // The fields of a type of another package are not known.
                _ => None,
            };
            if let Some(ty) = found {
                let ty = self.closed(&mut solver, &ty)?;
                return Ok(FieldLookup::One {
                    ty,
                    by: vec![Adjust::Deref; at],
                });
            }
        }
        Ok(FieldLookup::Unknown(match steps.end.is_empty() {
            true => vec![Doubt::NothingFits],
            false => steps.end,
        }))
    }
}
