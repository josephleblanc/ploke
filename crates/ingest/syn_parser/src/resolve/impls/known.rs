//! What ploke knows of the standard library, from the declarations in `std_items.rs`.
//!
//! ploke does not read the source of `std`, which need not be on this machine. The file has a part of it, written as Rust.
//! What it says of an item is complete, unless the item is `#[partial]`: a trait and a type that are both in it, without
//! an impl, do not go together. So a wrong or missing line would give a wrong answer, and `compare-rustc --impls` asks
//! rustc about these pairs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use cargo_toml::Edition;
use proc_macro2::{Group, TokenStream, TokenTree};
use quote::ToTokens;

use super::{
    ImplDef, ImplKey, Missing,
    args::{ConstText, ParamKind, WrittenArg},
    in_code::{Header, Of},
    lives::Lives,
    lower::of_unknown,
    ty::{
        Arg, AssocOf, Const, Goal, Leaf, OpenId, PackageId, ParamKey, StdId, TraitKey, TraitRef,
        Ty, TypeKey,
    },
};
use crate::{
    parser::nodes::TraitNodeId,
    resolve::unresolved::{BUILTIN_TYPES, Importable, outside::OutsideGlob},
};

mod both_builds;
mod file;
mod index;
mod items;
mod kept;
mod keys;
mod make;
mod names;
mod packages;
mod process;
mod quiet;
mod shared;
mod stored;
#[cfg(test)]
pub(super) mod tests;
mod tree;

pub(crate) use file::READER;
pub use file::Unfit;
use index::{ByHead, Index};
pub use packages::{NoRecord, PackageRecords, RecordScan, Unmade};
pub use process::RecordFolders;
pub(crate) use process::{ARGUMENT, make_as_told};
use shared::Shared;
use stored::{List, Ours};
use tree::{NamedItem, Tree};

/// Names of the prelude that are declared in a module.
const PRELUDE: &str = "marker::Copy marker::Send marker::Sized marker::Sync marker::Unpin ops::Drop ops::Fn ops::FnMut \
    ops::FnOnce clone::Clone default::Default cmp::PartialEq cmp::Eq cmp::PartialOrd cmp::Ord convert::AsRef \
    convert::AsMut convert::Into convert::From convert::TryFrom convert::TryInto borrow::ToOwned string::ToString \
    string::String vec::Vec boxed::Box option::Option result::Result iter::Iterator iter::IntoIterator iter::Extend \
    iter::DoubleEndedIterator iter::ExactSizeIterator iter::FromIterator future::Future future::IntoFuture";

/// `ints! { impl Debug for N {} }` stands for one impl for each of these types.
const LISTS: [(&str, &str); 13] = [
    (
        "bits",
        "i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize bool",
    ),
    ("signed", "i8 i16 i32 i64 i128 isize f16 f32 f64 f128"),
    (
        "ranges",
        "ops::Range ops::RangeFrom ops::RangeTo ops::RangeInclusive",
    ),
    ("enders", "option result"),
    (
        "ints",
        "i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize",
    ),
    ("floats", "f16 f32 f64 f128"),
    ("shown_floats", "f16 f32 f64"),
    (
        "numbers",
        "i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f16 f32 f64 f128",
    ),
    ("short_ints", "i8 i16 i32 isize u8 u16 u32 usize"),
    ("shorter_ints", "i8 i16 u8 u16"),
    ("words", "bool char"),
    (
        "array_lengths",
        "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32",
    ),
    ("shared", "rc::Rc sync::Arc"),
];

/// Other paths to the same item.
const MORE_PATHS: &str = "collections::hash_map::HashMap=collections::HashMap \
    collections::hash_map::RandomState=hash::RandomState collections::hash_map::DefaultHasher=hash::DefaultHasher \
    collections::hash_set::HashSet=collections::HashSet collections::btree_map::BTreeMap=collections::BTreeMap \
    collections::btree_set::BTreeSet=collections::BTreeSet collections::vec_deque::VecDeque=collections::VecDeque \
    collections::binary_heap::BinaryHeap=collections::BinaryHeap";

/// What the modules `std::f32` and `std::f64` have besides `consts` and `math`.
const FLOAT_CONSTS: [&str; 14] = [
    "RADIX",
    "MANTISSA_DIGITS",
    "DIGITS",
    "EPSILON",
    "MIN",
    "MIN_POSITIVE",
    "MAX",
    "MIN_EXP",
    "MAX_EXP",
    "MIN_10_EXP",
    "MAX_10_EXP",
    "NAN",
    "INFINITY",
    "NEG_INFINITY",
];

static KNOWN: LazyLock<Known> = LazyLock::new(|| Known::read(include_str!("std_items.rs")));

/// The library in front of the path of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Home {
    /// Others can use it by this path, from `std` if that has it.
    Public(String),
    /// Nobody else can name it. The path is the place where it is.
    Private(String),
}

pub(super) struct KnownType {
    /// As others name it: a type of the code itself has the key of that.
    key: TypeKey,
    /// The names after the library: `vec::Vec`. Another package can have the same, so nobody else reads it as it is.
    path: String,
    pub(super) home: Home,
    params: Vec<Param>,
    /// What the type asks of its parameters. The file only says which of them are `Sized`.
    asks: Vec<Goal>,
    /// `type Result<T> = result::Result<T, io::Error>`
    alias: Option<Ty>,
    /// They decide whether it is `Send` or `Sized`. In the file they are types that stand for what is in it.
    fields: Vec<Field>,
    /// The names of the variants of an enum.
    variants: Vec<String>,
    /// The type of the number that says which variant an enum has. `None` for another type.
    pub(super) discriminant: Option<String>,
    /// Its fields are never dropped.
    pub(super) is_union: bool,
    /// It has traits that the file does not name, or a macro is on it that is not expanded.
    is_partial: bool,
}

struct Field {
    /// The number of the variant that has it.
    variant: Option<u32>,
    /// `None` if it is found by its place.
    name: Option<String>,
    ty: Ty,
    is_public: bool,
}

struct Param {
    key: ParamKey,
    kind: ParamKind,
    default: Option<Arg>,
}

impl Param {
    fn as_arg(&self) -> Arg {
        match self.kind {
            ParamKind::Const(_) => Arg::Const(Const::Param(self.key.clone())),
            ParamKind::Type => Arg::Type(Ty::Param(self.key.clone())),
            ParamKind::Unknown => unreachable!("it is declared"),
        }
    }

    /// The `_` of its kind.
    fn unwritten(&self) -> Arg {
        match self.kind {
            ParamKind::Const(_) => Arg::Const(Const::Open(None)),
            ParamKind::Type => Arg::Type(Ty::Open(None)),
            ParamKind::Unknown => unreachable!("it is declared"),
        }
    }
}

/// A function or method.
pub(super) struct KnownFn {
    pub(super) name: String,
    params: Vec<Param>,
    asks: Vec<Goal>,
    /// The type of `self`. `None` for a function such as `default`.
    receiver: Option<Ty>,
    /// The other parameters. `None` if they are not known, as in the file.
    inputs: Option<Vec<Ty>>,
    output: Ty,
    is_unsafe: bool,
    /// The feature that a crate has to name to use it.
    feature: Option<String>,
    is_public: bool,
    code: Code,
}

/// A function, method or const of the standard library, by its place in the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StdItem {
    Function(StdId),
    /// A const or static.
    Const(StdId),
    OfTrait(StdId, u32),
    ConstOfTrait(StdId, u32),
    /// The impl, and the number of the method in it.
    OfImpl(StdId, u32),
    ConstOfImpl(StdId, u32),
}

impl StdItem {
    pub fn is_const(self) -> bool {
        match self {
            Self::Const(_) | Self::ConstOfTrait(..) | Self::ConstOfImpl(..) => true,
            Self::Function(_) | Self::OfTrait(..) | Self::OfImpl(..) => false,
        }
    }

    /// The package that has it.
    pub(super) fn home(self) -> PackageId {
        let (Self::Function(id)
        | Self::Const(id)
        | Self::OfTrait(id, _)
        | Self::ConstOfTrait(id, _)
        | Self::OfImpl(id, _)
        | Self::ConstOfImpl(id, _)) = self;
        id.package
    }
}

/// What is declared of a [`StdItem`], with its own parameters.
pub(super) struct Given<'k> {
    pub(super) asks: &'k [Goal],
    pub(super) receiver: Option<&'k Ty>,
    pub(super) inputs: Option<&'k [Ty]>,
    pub(super) output: &'k Ty,
    pub(super) is_unsafe: bool,
}

/// What is known of the body of a function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Code {
    /// There is one, and what it calls is not known. That is not the same as "nothing".
    NotRead,
    /// It has none: a method that each impl has to give, a function of the system, or one of the compiler.
    None,
    /// It was read, and does these things and nothing else. None: it calls nothing, drops nothing and cannot panic.
    Steps(Vec<Step>),
}

/// Something that the code of a function of `std` does. The types are as its author sees them, with the parameters of the
/// function and of the impl or trait around it. So a step is a question, and the types of a call answer it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    /// Calls this one, with these for the parameters of its [`Scheme`](super::Scheme). Of a trait it is the method of
    /// whatever impl the types choose.
    Call(StdItem, Vec<StepArg>),
    /// Calls a value of this type.
    Value(Ty),
    /// Can drop a value of this type.
    Drop(Ty),
    /// The same for a value that it gives to its caller: see `CodeValues::given`.
    DropGiven(Ty),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum StepArg {
    Is(Arg),
    /// The type of a function that is named there as a value. What it runs is a step of its own, and it holds nothing.
    Function,
    /// A closure that this code makes and hands on. Its code counts where it stands, among the steps of the function that
    /// makes it. What it holds it drops wherever it is dropped: a closure is dropped as the tuple of what it took from
    /// around it (`open_drop`, `compiler/rustc_mir_transform/src/elaborate_drop.rs`), and a part that is only a reference drops
    /// nothing. Each part stands here as an argument does.
    Closure(Vec<StepArg>),
}

impl StepArg {
    /// The types that a value drops, from what a closure holds: each part that is a type, and the same for a closure that
    /// it holds. A function and a constant hold nothing.
    pub(super) fn held_types(held: &[Self]) -> Vec<Ty> {
        held.iter()
            .flat_map(|part| match part {
                Self::Is(Arg::Type(ty)) => vec![ty.clone()],
                Self::Closure(inside) => Self::held_types(inside),
                Self::Is(Arg::Const(_)) | Self::Function => Vec::new(),
                Self::Is(Arg::Open(id)) => vec![Ty::Open(*id)],
            })
            .collect()
    }
}

struct KnownConst {
    name: String,
    ty: Ty,
    feature: Option<String>,
    is_public: bool,
    /// Whether an impl of the trait can leave it out.
    has_value: bool,
}

/// What an impl has besides its header.
#[derive(Default)]
pub(super) struct Items {
    pub(super) methods: Vec<KnownFn>,
    consts: Vec<KnownConst>,
}

#[derive(Default)]
struct AssocType {
    bounds: Vec<Goal>,
    default: Option<Ty>,
}

pub(super) struct KnownTrait {
    key: StdId,
    /// As in [`KnownType`].
    path: String,
    pub(super) home: Home,
    params: Vec<Param>,
    above: Vec<Goal>,
    pub(super) methods: Vec<KnownFn>,
    consts: Vec<KnownConst>,
    assoc: HashMap<String, AssocType>,
    /// Types for which `x.name()` does not find its methods before edition 2021 or 2024.
    hidden_for: Vec<String>,
    pub(super) is_auto: bool,
    /// An impl of it needs `unsafe`.
    pub(super) is_unsafe: bool,
    /// Types of `std` have it that the file does not name.
    is_partial: bool,
    /// The compiler has impls of it that are written nowhere, also for types of other packages.
    pub(super) is_open: bool,
}

impl KnownTrait {
    fn is_std(&self) -> bool {
        self.key.package == PackageId::STD
    }

    pub(super) fn name(&self) -> &str {
        self.path.rsplit("::").next().unwrap_or(&self.path)
    }

    /// Whether the standard library has impls of it that the file does not name.
    pub(super) fn is_partial(&self) -> bool {
        self.is_partial && self.is_std()
    }

    /// The path in the library where it is.
    pub(super) fn home_path(&self) -> String {
        home_path(&self.home, &self.path)
    }

    /// The path for a doubt about it.
    pub(super) fn shown_path(&self) -> Vec<String> {
        self.shown().split("::").map(str::to_string).collect()
    }

    /// The path after `std::`. Empty for a trait of another package.
    pub(super) fn std_path(&self) -> &str {
        in_std(self.is_std(), &self.path)
    }

    pub(super) fn full_path(&self) -> Vec<String> {
        full(self.is_std(), &self.home, &self.path)
    }

    /// The path for a text about a trait that is not complete.
    pub(super) fn shown(&self) -> String {
        shown(self.is_std(), &self.home, &self.path)
    }

    /// Whether an impl of it can have an item with this name.
    fn can_have(&self, name: &str) -> bool {
        self.is_partial
            || self.methods.iter().any(|own| own.name == name)
            || self.consts.iter().any(|own| own.name == name)
            || self.assoc.contains_key(name)
    }

    /// Whether an impl with these items can be one of it. `has_more`: it can have others besides.
    pub(super) fn can_be_of(&self, names: &[&str], has_more: bool) -> bool {
        names.iter().all(|name| self.can_have(name))
            && (has_more || self.asked_items().all(|name| names.contains(&name)))
    }

    /// The items that each impl has to give. The file does not say it of methods.
    fn asked_items(&self) -> impl Iterator<Item = &str> {
        let methods = self.methods.iter().filter(|own| own.code == Code::None);
        let consts = self.consts.iter().filter(|own| !own.has_value);
        let types = self.assoc.iter().filter(|(_, own)| own.default.is_none());
        methods
            .map(|own| &own.name)
            .chain(consts.map(|own| &own.name))
            .chain(types.map(|(name, _)| name))
            .map(String::as_str)
    }
}

/// What ploke knows of the packages that some code depends on, also through others, and that are not read as code.
#[derive(Clone)]
pub(super) struct Known {
    shared: Arc<Shared>,
    /// What the names of packages in the code mean. `None` for one without a record, or if it can be one of several.
    names: BTreeMap<String, Option<PackageId>>,
    /// What each package after the first can name.
    reach: HashMap<PackageId, Arc<Reach>>,
    /// Whether the code depends on a package of which not all is known.
    has_gaps: bool,
    /// Those that only the tests of the code have. Normal code is built without them.
    only_tests: HashSet<PackageId>,
    /// Which [`PackageRecords`] gave the numbers. Those of others mean other packages.
    origin: usize,
    /// What targets beside the library know, if a package that the tests use depends on the code itself.
    ///
    /// Cargo builds the library once for them, so an item of it is the same however it is named. The unit tests are in
    /// another build of the library: for them, an item that comes back through the other package is not that of the code, and
    /// rustc never takes one for the other.
    beside: Option<Arc<Known>>,
    /// Of what targets beside the library know: the items of the library, which records call by another key.
    ours: Option<Arc<Ours>>,
    /// The impls of other packages for a trait of the library.
    by_own_trait: HashMap<TraitNodeId, ByHead<StdId>>,
    /// The packages that are the library, if some of their items are not in `ours`.
    itself: Vec<PackageId>,
    /// While the code of the packages is read that the first record was made of: see [`keys::Keys`].
    keys: Option<Arc<keys::Keys>>,
}

/// A package and all that it depends on. Only these can it name.
#[derive(Debug, Default)]
struct Reach {
    packages: BTreeSet<PackageId>,
    /// Those that rustc loads with it: itself, and what its code names for certain.
    loaded: BTreeSet<PackageId>,
    /// Whether it also depends on one without a record, which can depend on any.
    is_open: bool,
}

impl Record {
    fn has_unread(&self) -> bool {
        let mut types = self.types.iter();
        !self.unread.is_empty() || types.any(|of| of.is_partial)
    }
}

fn home_path(home: &Home, path: &str) -> String {
    let (Home::Public(library) | Home::Private(library)) = home;
    format!("{library}::{path}")
}

/// The path of an item, which others can use if it is public.
fn full(is_std: bool, home: &Home, path: &str) -> Vec<String> {
    let library = match (is_std, home) {
        // All of it is in `std`, or is called that way.
        (true, _) => "std",
        (false, Home::Public(library) | Home::Private(library)) => library,
    };
    let names = std::iter::once(library).chain(path.split("::"));
    names.map(str::to_string).collect()
}

fn in_std(is_std: bool, path: &str) -> &str {
    match is_std {
        true => path,
        false => "",
    }
}

/// What one of them has. The packages that the standard library is made of have one together.
#[derive(Default)]
pub(super) struct Record {
    /// Whether it is made from the source, so that what is not in it is not in the package.
    is_whole: bool,
    index: Index,
    pub(super) types: List<KnownType>,
    pub(super) traits: List<KnownTrait>,
    pub(super) impls: List<ImplDef>,
    /// Those of each impl, in the same order. The file does not have them.
    pub(super) items: List<Items>,
    functions: List<(Home, String, KnownFn)>,
    /// Consts and statics.
    consts: List<(Home, String, KnownConst)>,
    type_paths: HashMap<String, StdId>,
    trait_paths: HashMap<String, StdId>,
    /// The names in each module. The file has none.
    tree: Tree,
    /// What could not be read, with how often.
    open: BTreeMap<String, usize>,
    /// How often its signatures name something of a package below that has a record.
    found: usize,
    /// The macro calls outside of functions that are not expanded, and the items that are not read. Each can make an impl.
    unread: Vec<String>,
    /// The impls that no list has: those inside of code, and those that only some builds have.
    hidden: Vec<Header>,
    /// Why this is not known, by the number in [`OpenId::Std`](super::OpenId). The file has none.
    gaps: List<Gap>,
    /// The name of each parameter, by the number in [`ParamKey::Std`].
    params: List<String>,
    /// Of the source that it was made of. Only for whoever makes the record: a file does not have them.
    keys: Option<Arc<keys::Keys>>,
}

/// Why a type or bound in a record is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gap {
    /// ploke found nothing for this name. The second says why.
    Name(String, String),
    /// A macro call with this name.
    Macro(String),
    /// Something in a form that ploke does not read.
    Form,
    /// A constant that has to be worked out.
    Value,
}

impl Gap {
    /// For a constant that is written as `text`.
    pub(super) fn constant(text: &str) -> Self {
        match ConstText::read(text) {
            ConstText::Path(path) => Self::Name(path.join("::"), "constant".to_string()),
            ConstText::Hole | ConstText::Literal(_) | ConstText::Other | ConstText::Changing => {
                Self::Value
            }
        }
    }
}

impl std::fmt::Display for Gap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Gap::Name(name, why) => write!(f, "name {name} ({why})"),
            Gap::Macro(name) => write!(f, "type from `{name}!`"),
            Gap::Form => write!(f, "type that cannot be read"),
            Gap::Value => write!(f, "constant that is worked out"),
        }
    }
}

/// The release of Rust that `std_items.rs` describes.
pub(super) const RELEASE: &str = "1.101.0";

pub(super) fn known() -> &'static Known {
    &KNOWN
}

/// As [`Impls::is_beside_type`], from the list that ploke has without a record.
pub fn is_beside_type(path: &[String], count: usize) -> Option<bool> {
    known().path_beside_type(path, count)
}

/// Whether `path` in the standard library is a trait with a method or const `name`. `None` if ploke does not know the path.
pub fn is_in_std_trait(path: &[String], name: &str) -> Option<bool> {
    let known = known();
    match known.trait_at(path) {
        Some(id) => Some(known.declares_item(id, name)),
        None => (known.type_at(path).is_some() || known.is_no_trait(path)).then_some(false),
    }
}

/// The items `name` of the traits that `use module::*` brings in, for a module of the standard library. `None` if ploke does
/// not know which traits it has.
pub fn items_of_std_traits(module: &[String], name: &str) -> Option<Vec<Vec<String>>> {
    let known = known();
    let (traits, unread) = known.traits_in(module);
    if !unread.is_empty() {
        return None;
    }
    let ids = traits.into_iter().filter_map(|(_, key)| match key {
        TraitKey::Std(id) => Some(id),
        _ => None,
    });
    let ids = ids.filter(|id| known.declares_item(*id, name));
    let paths = ids.map(|id| {
        let mut path = known.trait_of(id).full_path();
        path.push(name.to_string());
        path
    });
    Some(paths.collect())
}

impl Record {
    /// Lets [`Index::items`] find also what is not public. Whoever asks has to know who can name it.
    fn offer_private(&mut self) {
        let names = self.index.names.as_ref().map(|names| names.all_names());
        let names = names.unwrap_or_default();
        self.index.items = Index::items_by(&names, &self.impls, &self.items, |_| true);
    }

    /// While the table is made.
    fn note_code(&mut self, item: StdItem, code: Code) {
        let of = match item {
            StdItem::Function(id) => &mut self.functions[id.at()].2,
            StdItem::OfTrait(id, at) => &mut self.traits[id.at()].methods[at as usize],
            StdItem::OfImpl(id, at) => &mut self.items[id.at()].methods[at as usize],
            StdItem::Const(_) | StdItem::ConstOfTrait(..) | StdItem::ConstOfImpl(..) => {
                unreachable!("a const has no steps")
            }
        };
        of.code = code;
    }
}

/// What the source of the standard library says, for one toolchain and target. From [`PackageRecords`] it also has the other
/// packages that some code uses.
#[derive(Clone)]
pub struct StdRecord(pub(super) Known);

impl StdRecord {
    /// What it has, for whoever checks it. That reads all of it.
    pub fn counts(&self) -> Vec<(&'static str, usize)> {
        let known = self.0.std();
        let methods = known.items.iter().map(|items| items.methods.len());
        vec![
            ("types", known.types.len()),
            ("traits", known.traits.len()),
            ("impls", known.impls.len()),
            ("methods in impls", methods.sum()),
            ("functions", known.functions.len()),
            ("consts and statics", known.consts.len()),
            ("modules", known.tree.modules.len()),
        ]
    }

    /// What could not be read, with how often.
    pub fn open(&self) -> &BTreeMap<String, usize> {
        &self.0.std().open
    }

    /// The path by which ploke calls the type or trait at `path`, which can have several.
    pub fn name_of_type(&self, path: &str) -> Option<String> {
        let names: Vec<_> = path.split("::").map(str::to_string).collect();
        let of_type = self.0.type_at(&names).map(KnownType::full_path);
        let of_trait = || {
            self.0
                .trait_at(&names)
                .map(|id| self.0.trait_of(id).full_path())
        };
        of_type.or_else(of_trait).map(|names| names.join("::"))
    }
}

#[derive(Clone)]
struct NamedParam {
    name: String,
    key: ParamKey,
    is_const: bool,
}

/// The names that a part of the file can use.
#[derive(Default, Clone)]
struct Names {
    params: Vec<NamedParam>,
    self_type: Option<Ty>,
    of_trait: Option<TraitRef>,
    /// What is asked of the parameters, to find the trait of `I::Item`.
    asks: Vec<Goal>,
}

fn is_partial(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("partial"))
}

/// `tokens` with `new` for each `N`.
fn swapped(tokens: TokenStream, new: &TokenStream) -> TokenStream {
    let tokens = tokens.into_iter().map(|token| match token {
        TokenTree::Ident(name) if name == "N" => new.clone(),
        TokenTree::Group(group) => {
            let inner = swapped(group.stream(), new);
            TokenTree::Group(Group::new(group.delimiter(), inner)).into()
        }
        token => token.into(),
    });
    tokens.collect()
}

/// The items in `items`, each with the module that it is in, and with those that a list or `#[derive(..)]` makes.
fn flat(items: Vec<syn::Item>, module: &str, found: &mut Vec<(String, syn::Item)>) {
    for item in items {
        match item {
            syn::Item::Mod(node) => {
                let name = format!("{module}{}::", node.ident);
                flat(node.content.expect("a module with items").1, &name, found);
            }
            syn::Item::Macro(node) => {
                let name = joined(&node.mac.path);
                let list = LISTS.iter().find(|(list, _)| *list == name);
                let (_, list) = list.unwrap_or_else(|| panic!("`std_items.rs`: no list `{name}`"));
                for new in list.split_whitespace() {
                    let new = new.parse().expect("a type or number");
                    let file: syn::File = syn::parse2(swapped(node.mac.tokens.clone(), &new))
                        .expect("items in a list");
                    flat(file.items, module, found);
                }
            }
            syn::Item::Struct(node) => {
                let params = node
                    .generics
                    .type_params()
                    .map(|param| param.ident.to_string());
                let params: Vec<_> = params.collect();
                for attr in node
                    .attrs
                    .iter()
                    .filter(|attr| attr.path().is_ident("derive"))
                {
                    let paths =
                        syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated;
                    for path in attr.parse_args_with(paths).expect("traits") {
                        let of = joined(&path);
                        let asks = params.iter().map(|param| format!("{param}: {of}"));
                        let asks = asks.collect::<Vec<_>>().join(", ");
                        let (name, args) = (&node.ident, params.join(", "));
                        let made = format!("impl<{asks}> {of} for {module}{name}<{args}> {{}}");
                        let made = syn::parse_str(&made).expect("an impl");
                        found.push((module.to_string(), made));
                    }
                }
                found.push((module.to_string(), node.into()));
            }
            item => found.push((module.to_string(), item)),
        }
    }
}

fn joined(path: &syn::Path) -> String {
    let names = path.segments.iter().map(|part| part.ident.to_string());
    names.collect::<Vec<_>>().join("::")
}

fn put_in(params: &[Param], args: &[Arg], leaf: &Leaf<'_>) -> Option<Arg> {
    let Leaf::Param(key) = leaf else {
        return None;
    };
    let at = params.iter().position(|param| param.key == **key)?;
    args.get(at).cloned()
}

fn shown(is_std: bool, home: &Home, path: &str) -> String {
    match is_std {
        true => path.to_string(),
        false => full(is_std, home, path).join("::"),
    }
}

impl KnownType {
    fn is_std(&self) -> bool {
        matches!(self.key, TypeKey::Std(id) if id.package == PackageId::STD)
    }

    /// As in [`KnownTrait`].
    pub(super) fn is_partial(&self) -> bool {
        self.is_partial && self.is_std()
    }

    pub(super) fn home_path(&self) -> String {
        home_path(&self.home, &self.path)
    }

    /// The path after `std::`. Empty for a type of another package.
    pub(super) fn std_path(&self) -> &str {
        in_std(self.is_std(), &self.path)
    }

    pub(super) fn full_path(&self) -> Vec<String> {
        full(self.is_std(), &self.home, &self.path)
    }

    /// The path for a text about a type that is not complete.
    pub(super) fn shown(&self) -> String {
        shown(self.is_std(), &self.home, &self.path)
    }

    /// The type with these arguments. `None` if their number is not right.
    pub(super) fn with(&self, args: &[WrittenArg]) -> Option<Ty> {
        self.with_known(for_params(&self.params, args)?)
    }

    fn with_known(&self, args: Vec<Arg>) -> Option<Ty> {
        let args = filled(&self.params, args, None)?;
        Some(match &self.alias {
            Some(alias) => alias.replace(&|leaf| put_in(&self.params, &args, &leaf)),
            None => Ty::Item(self.key, args),
        })
    }

    /// The same, where `missing` says what the parameters after `args` are.
    pub(super) fn with_missing(&self, args: &[WrittenArg], missing: Missing) -> Option<Ty> {
        let missing = missing.after(args.len());
        let mut args = for_params(&self.params, args)?;
        for param in self.params.iter().skip(args.len()) {
            if missing == Missing::Default && param.default.is_some() {
                break;
            }
            args.push(param.unwritten());
        }
        self.with_known(args)
    }

    pub(super) fn parts_with(&self, args: &[Arg]) -> Vec<Ty> {
        let parts = self.fields.iter().map(|field| &field.ty);
        let parts = parts.map(|part| part.replace(&|leaf| put_in(&self.params, args, &leaf)));
        parts.collect()
    }

    /// The type with arguments of its own, for a judge.
    pub(super) fn params_are_const(&self) -> Vec<bool> {
        let params = self.params.iter();
        params
            .map(|param| matches!(param.kind, ParamKind::Const(_)))
            .collect()
    }

    pub(super) fn takes_unsized(&self, sized: &TraitKey) -> Vec<bool> {
        let has = |key: &ParamKey| {
            self.asks.iter().any(|goal| {
                matches!(goal, Goal::Has(Ty::Param(own), of) if own == key && of.key == *sized)
            })
        };
        self.params.iter().map(|param| !has(&param.key)).collect()
    }

    pub(super) fn is_struct(&self) -> bool {
        self.alias.is_none() && self.variants.is_empty() && !self.is_union
    }

    pub(super) fn has_one_variant(&self) -> bool {
        self.variants.len() == 1
    }

    pub(super) fn is_alias(&self) -> bool {
        self.alias.is_some()
    }
}

/// `args` as these parameters take them. `None` if there are too many.
fn for_params(params: &[Param], args: &[WrittenArg]) -> Option<Vec<Arg>> {
    let pairs = params.iter().zip(args);
    let args_here = pairs.map(|(param, arg)| arg.for_param(param.kind));
    (args.len() <= params.len()).then(|| args_here.collect())
}

/// `args` with the defaults of the parameters after them. `None` if one of these has no default.
fn filled(params: &[Param], args: Vec<Arg>, subject: Option<&Ty>) -> Option<Vec<Arg>> {
    let mut missing = params.iter().skip(args.len());
    let has_all = missing.all(|param| param.default.is_some());
    has_all.then(|| with_defaults(params, args, subject))
}

/// The same, where a parameter without a default can be anything, as in `From::from`.
fn with_defaults(params: &[Param], mut args: Vec<Arg>, subject: Option<&Ty>) -> Vec<Arg> {
    for param in params.iter().skip(args.len()) {
        args.push(match &param.default {
            Some(default) => default.replace(&|leaf| match leaf {
                Leaf::Param(ParamKey::SelfOf(_)) => subject.cloned().map(Arg::Type),
                leaf => put_in(params, &args, &leaf),
            }),
            None => param.unwritten(),
        });
    }
    args
}

impl Known {
    pub(super) fn of_std(record: Record) -> Self {
        Self {
            shared: Arc::new(Shared::new(vec![Some(Arc::new(record))])),
            names: BTreeMap::new(),
            reach: HashMap::new(),
            has_gaps: false,
            only_tests: HashSet::new(),
            origin: 0,
            beside: None,
            ours: None,
            by_own_trait: HashMap::new(),
            itself: Vec::new(),
            keys: None,
        }
    }

    pub(super) fn std(&self) -> &Record {
        self.record_of(PackageId::STD).expect("it is always there")
    }

    /// What a target beside the library knows.
    pub(super) fn beside(&self) -> &Self {
        self.beside.as_deref().unwrap_or(self)
    }

    /// The items of the library that `path` leads to through another package, for a target beside the library.
    pub(super) fn items_of_library(&self, path: &[String]) -> Vec<Importable> {
        let known = self.beside();
        let Some(ours) = &known.ours else {
            return Vec::new();
        };
        let items = known.at(path).into_iter();
        items
            .filter_map(|item| ours.items.get(&item).copied())
            .collect()
    }

    pub(super) fn trait_key(&self, id: StdId) -> TraitKey {
        let own = self.ours.as_ref().and_then(|ours| ours.traits.get(&id));
        own.map_or(TraitKey::Std(id), |own| TraitKey::Own(*own))
    }

    /// While the table is made.
    fn std_mut(&mut self) -> &mut Record {
        let shared = Arc::get_mut(&mut self.shared).expect("nobody else has it yet");
        let record = shared.records[0].as_mut().expect("it is always there");
        Arc::get_mut(record).expect("nobody else has it yet")
    }

    fn record_of(&self, package: PackageId) -> Option<&Record> {
        self.shared.records.get(package.0 as usize)?.as_deref()
    }

    /// That of the package in which `id` is.
    fn record(&self, id: StdId) -> &Record {
        self.record_of(id.package)
            .expect("the code depends on each package that it can name something of")
    }

    /// The package that code calls `library`.
    fn package_of(&self, library: &str) -> Option<PackageId> {
        match library {
            "std" | "core" | "alloc" => Some(PackageId::STD),
            library => self.names.get(library).copied().flatten(),
        }
    }

    fn type_mut(&mut self, id: StdId) -> &mut KnownType {
        &mut self.std_mut().types[id.at()]
    }

    fn trait_mut(&mut self, id: StdId) -> &mut KnownTrait {
        &mut self.std_mut().traits[id.at()]
    }

    fn read(text: &str) -> Self {
        let file = syn::parse_file(text).expect("`std_items.rs` is Rust");
        let mut known = Self::of_std(Record::default());
        let mut items = Vec::new();
        flat(file.items, "", &mut items);
        // Names first, as the items can stand in any order.
        for (module, item) in &items {
            match item {
                syn::Item::Struct(node) => {
                    known.name_type(format!("{module}{}", node.ident), &node.attrs)
                }
                syn::Item::Type(node) => {
                    known.name_type(format!("{module}{}", node.ident), &node.attrs)
                }
                syn::Item::Trait(node) => {
                    let path = format!("{module}{}", node.ident);
                    let id = StdId::std(known.std().traits.len());
                    known.std_mut().trait_paths.insert(path.clone(), id);
                    known.std_mut().traits.push(KnownTrait {
                        key: id,
                        path,
                        home: Home::Public("std".to_string()),
                        params: Vec::new(),
                        above: Vec::new(),
                        methods: Vec::new(),
                        consts: Vec::new(),
                        assoc: HashMap::new(),
                        hidden_for: Vec::new(),
                        is_auto: node.auto_token.is_some(),
                        is_unsafe: node.unsafety.is_some(),
                        is_partial: is_partial(&node.attrs),
                        is_open: false,
                    });
                }
                syn::Item::Impl(_) => {}
                other => panic!("`std_items.rs`: {}", other.to_token_stream()),
            }
        }
        for path in PRELUDE.split_whitespace() {
            let name = path.rsplit("::").next().expect("a name");
            known.add_path(name, path);
        }
        for pair in MORE_PATHS.split_whitespace() {
            let (other, path) = pair.split_once('=').expect("two paths");
            known.add_path(other, path);
        }
        for (module, item) in &items {
            if let syn::Item::Trait(node) = item {
                known.add_trait(&format!("{module}{}", node.ident), node);
            }
        }
        // Another name for a type is that type wherever it stands, so what it means comes before everything that can use it.
        for (module, item) in &items {
            if let syn::Item::Struct(node) = item {
                let (params, names) = known.generics(&node.generics, Names::default());
                let path = format!("{module}{}", node.ident);
                known.add_type(&path, (params, names.asks), Vec::new(), None);
            }
        }
        for (module, item) in &items {
            if let syn::Item::Type(node) = item {
                let (params, names) = known.generics(&node.generics, Names::default());
                let alias = known.lower(&node.ty, &names);
                let path = format!("{module}{}", node.ident);
                known.add_type(&path, (params, names.asks), Vec::new(), Some(alias));
            }
        }
        // A second time, as bounds can name an associated type of a trait further down.
        for (module, item) in &items {
            match item {
                syn::Item::Trait(node) => {
                    known.add_trait(&format!("{module}{}", node.ident), node);
                }
                syn::Item::Struct(node) => {
                    let (params, names) = known.generics(&node.generics, Names::default());
                    let parts = node.fields.iter();
                    let parts = parts.map(|field| known.lower(&field.ty, &names)).collect();
                    let path = format!("{module}{}", node.ident);
                    known.add_type(&path, (params, names.asks), parts, None);
                }
                _ => {}
            }
        }
        let mut headers = std::collections::HashSet::new();
        for (_, item) in &items {
            if let syn::Item::Impl(node) = item {
                let header = syn::ItemImpl {
                    items: Vec::new(),
                    ..node.clone()
                };
                let header = header.to_token_stream().to_string();
                assert!(headers.insert(header.clone()), "twice: `{header}`");
                known.add_impl(node);
            }
        }
        let own = known.std_mut();
        own.index = Index::of(&own.impls);
        known
    }

    fn name_type(&mut self, path: String, attrs: &[syn::Attribute]) {
        let key = StdId::std(self.std().types.len());
        self.std_mut().type_paths.insert(path.clone(), key);
        self.std_mut().types.push(KnownType {
            key: TypeKey::Std(key),
            path,
            home: Home::Public("std".to_string()),
            params: Vec::new(),
            asks: Vec::new(),
            alias: None,
            fields: Vec::new(),
            variants: Vec::new(),
            discriminant: None,
            is_union: false,
            is_partial: is_partial(attrs),
        });
    }

    fn add_path(&mut self, other: &str, path: &str) {
        let own = self.std_mut();
        if let Some(id) = own.type_paths.get(path) {
            own.type_paths.insert(other.to_string(), *id);
        } else if let Some(id) = own.trait_paths.get(path) {
            own.trait_paths.insert(other.to_string(), *id);
        } else {
            panic!("`{path}` is not in `std_items.rs`");
        }
    }

    fn add_type(
        &mut self,
        path: &str,
        (params, asks): (Vec<Param>, Vec<Goal>),
        parts: Vec<Ty>,
        alias: Option<Ty>,
    ) {
        let id = self.std().type_paths[path];
        let own = self.type_mut(id);
        let fields = parts.into_iter().map(|ty| Field {
            variant: None,
            name: None,
            ty,
            is_public: false,
        });
        (own.params, own.asks) = (params, asks);
        (own.fields, own.alias) = (fields.collect(), alias);
    }

    fn add_trait(&mut self, path: &str, node: &syn::ItemTrait) {
        let id = self.std().trait_paths[path];
        let own = Ty::Param(ParamKey::SelfOf(Box::new(TraitKey::Std(id))));
        let around = Names {
            self_type: Some(own.clone()),
            ..Names::default()
        };
        let (params, mut names) = self.generics(&node.generics, around);
        let args = params.iter().map(Param::as_arg);
        names.of_trait = Some(TraitRef {
            key: TraitKey::Std(id),
            args: args.collect(),
            lives: Lives::NONE,
        });
        let mut assoc = HashMap::new();
        for item in &node.items {
            if let syn::TraitItem::Type(item) = item {
                assoc.insert(item.ident.to_string(), AssocType::default());
            }
        }
        self.trait_mut(id).assoc = assoc;
        let mut above = Vec::new();
        self.add_bounds(&own, &node.supertraits, &names, &mut above);
        self.trait_mut(id).above = above;
        let mut methods = Vec::new();
        for item in &node.items {
            let item = match item {
                syn::TraitItem::Type(item) => item,
                syn::TraitItem::Fn(item) => {
                    methods.push(self.method_of(&item.sig, &names));
                    continue;
                }
                syn::TraitItem::Macro(item) => {
                    // `names! { &self: len is_empty }`
                    let text = item.mac.tokens.to_string();
                    let (receiver, list) = text.split_once(':').expect("a receiver");
                    for name in list.split_whitespace() {
                        let sig = format!("fn {name}({receiver}) -> _");
                        let sig = syn::parse_str(&sig).expect("a signature");
                        methods.push(self.method_of(&sig, &names));
                    }
                    continue;
                }
                _ => panic!("`std_items.rs`: an item in `{path}`"),
            };
            let mut goals = Vec::new();
            let marker = Ty::Param(ParamKey::Object);
            self.add_bounds(&marker, &item.bounds, &names, &mut goals);
            self.add_sized(&marker, &item.bounds, &mut goals);
            let own = self.trait_mut(id);
            let given = AssocType {
                bounds: goals,
                default: None,
            };
            own.assoc.insert(item.ident.to_string(), given);
        }
        self.trait_mut(id).params = params;
        self.trait_mut(id).methods = methods;
    }

    fn method_of(&mut self, sig: &syn::Signature, names: &Names) -> KnownFn {
        KnownFn {
            name: sig.ident.to_string(),
            params: Vec::new(),
            asks: Vec::new(),
            inputs: None,
            is_unsafe: false,
            feature: None,
            is_public: true,
            code: Code::NotRead,
            receiver: sig.receiver().map(|own| self.lower(&own.ty, names)),
            output: match &sig.output {
                syn::ReturnType::Default => Ty::unit(),
                syn::ReturnType::Type(_, ty) => self.lower(ty, names),
            },
        }
    }

    fn add_impl(&mut self, node: &syn::ItemImpl) {
        let (params, mut names) = self.generics(&node.generics, Names::default());
        let self_type = self.lower(&node.self_ty, &names);
        names.self_type = Some(self_type.clone());
        let (is_negative, path, _) = node.trait_.as_ref().expect("an impl of a trait");
        let (of_trait, _) = self.lower_trait(path, &self_type, &names);
        names.of_trait = Some(of_trait.clone());
        let mut assoc = HashMap::new();
        for item in &node.items {
            let syn::ImplItem::Type(item) = item else {
                panic!("`std_items.rs`: only types are read in impls");
            };
            assoc.insert(item.ident.to_string(), self.lower(&item.ty, &names));
        }
        let own = self.std_mut();
        own.impls.push(ImplDef {
            key: ImplKey::Std(StdId::std(own.impls.len())),
            lives: ImplDef::lives_in_record(&self_type, Some(&of_trait)),
            params: params.iter().map(Param::as_arg).collect(),
            self_type,
            of_trait: Some(of_trait),
            is_negative: is_negative.is_some(),
            asks: names.asks,
            assoc,
        });
    }

    fn generics(&mut self, node: &syn::Generics, around: Names) -> (Vec<Param>, Names) {
        let mut names = around;
        let mut params = Vec::new();
        for param in &node.params {
            let (name, is_const) = match param {
                syn::GenericParam::Type(param) => (&param.ident, false),
                syn::GenericParam::Const(param) => (&param.ident, true),
                syn::GenericParam::Lifetime(_) => continue,
            };
            let key = ParamKey::Std(StdId::std(self.std().params.len()));
            self.std_mut().params.push(name.to_string());
            names.params.push(NamedParam {
                name: name.to_string(),
                key: key.clone(),
                is_const,
            });
            let default = match param {
                syn::GenericParam::Type(param) => param.default.as_ref(),
                _ => None,
            };
            params.push(Param {
                key,
                kind: match param {
                    syn::GenericParam::Const(param) => {
                        let of = param.ty.to_token_stream().to_string();
                        ParamKind::Const(BUILTIN_TYPES.into_iter().find(|own| *own == of))
                    }
                    _ => ParamKind::Type,
                },
                default: default.map(|ty| Arg::Type(self.lower(ty, &names))),
            });
        }
        let mut asked = Vec::new();
        for param in node.type_params() {
            let subject = names.named(&param.ident.to_string());
            let subject = Ty::Param(subject.expect("a parameter").key);
            asked.push((subject, &param.bounds));
        }
        let predicates = node.where_clause.iter().flat_map(|node| &node.predicates);
        let predicates = predicates.filter_map(|asked| match asked {
            syn::WherePredicate::Type(asked) => Some(asked),
            _ => None,
        });
        let predicates: Vec<_> = predicates.collect();
        for (subject, bounds) in asked {
            let mut goals = Vec::new();
            self.add_bounds(&subject, bounds, &names, &mut goals);
            self.add_sized(&subject, bounds, &mut goals);
            names.asks.extend(goals);
        }
        for asked in predicates {
            let subject = self.lower(&asked.bounded_ty, &names);
            let mut goals = Vec::new();
            self.add_bounds(&subject, &asked.bounds, &names, &mut goals);
            names.asks.extend(goals);
        }
        (params, names)
    }

    fn add_bounds<'b>(
        &self,
        subject: &Ty,
        bounds: impl IntoIterator<Item = &'b syn::TypeParamBound>,
        names: &Names,
        goals: &mut Vec<Goal>,
    ) {
        for bound in bounds {
            if let syn::TypeParamBound::Trait(bound) = bound
                && matches!(bound.modifier, syn::TraitBoundModifier::None)
            {
                let (of_trait, more) = self.lower_trait(&bound.path, subject, names);
                goals.push(subject.clone().has(of_trait));
                goals.extend(more);
            }
        }
    }

    fn add_sized<'b>(
        &self,
        subject: &Ty,
        bounds: impl IntoIterator<Item = &'b syn::TypeParamBound>,
        goals: &mut Vec<Goal>,
    ) {
        let mut bounds = bounds.into_iter();
        let is_maybe = |bound: &syn::TypeParamBound| matches!(bound, syn::TypeParamBound::Trait(bound) if matches!(bound.modifier, syn::TraitBoundModifier::Maybe(_)));
        if !bounds.any(is_maybe) {
            let sized = TraitRef::plain(TraitKey::Std(self.sized()));
            goals.push(subject.clone().has(sized));
        }
    }

    fn lower_trait(&self, path: &syn::Path, subject: &Ty, names: &Names) -> (TraitRef, Vec<Goal>) {
        let name = joined(path);
        let id = self.std().trait_paths.get(&name);
        let id = *id.unwrap_or_else(|| panic!("`std_items.rs`: no trait `{name}`"));
        let last = &path.segments.last().expect("a name").arguments;
        let (args, equal) = self.lower_args(last, names);
        let args = self.trait_args(id, &args, subject);
        let of_trait = TraitRef {
            key: TraitKey::Std(id),
            lives: Lives::in_record(&args),
            args,
        };
        let equal = equal.into_iter().map(|(name, ty)| {
            let of_trait = self.declaring(&of_trait, subject, &name);
            let of_trait = of_trait.unwrap_or_else(|| panic!("`std_items.rs`: no type `{name}`"));
            let of = AssocOf {
                subject: subject.clone(),
                of_trait,
                name,
            };
            Goal::Equal(of, ty)
        });
        let equal = equal.collect();
        (of_trait, equal)
    }

    /// `of_trait` or the supertrait of it that has the associated type `name`.
    pub(super) fn declaring(
        &self,
        of_trait: &TraitRef,
        subject: &Ty,
        name: &str,
    ) -> Option<TraitRef> {
        let TraitKey::Std(id) = of_trait.key else {
            return None;
        };
        if self.declares(id, name) {
            return Some(of_trait.clone());
        }
        let above = self.supertraits(id, of_trait, subject);
        above.iter().find_map(|goal| match goal {
            Goal::Has(_, above) => self.declaring(above, subject, name),
            _ => None,
        })
    }

    fn lower_args(
        &self,
        args: &syn::PathArguments,
        names: &Names,
    ) -> (Vec<WrittenArg>, Vec<(String, Ty)>) {
        let of_type = |ty| WrittenArg::of_type(ty, OpenId::Unread);
        let (mut found, mut equal) = (Vec::new(), Vec::new());
        match args {
            syn::PathArguments::None => {}
            syn::PathArguments::AngleBracketed(args) => {
                for arg in &args.args {
                    match arg {
                        syn::GenericArgument::Type(ty) => {
                            let text = ty.to_token_stream();
                            found.push(match names.named(&text.to_string()) {
                                Some(param) if param.is_const => {
                                    let value = syn::parse2(text).expect("a word");
                                    names.constant(&value)
                                }
                                _ if matches!(ty, syn::Type::Infer(_)) => {
                                    WrittenArg::hole(Ty::Open(None), OpenId::Unread)
                                }
                                _ => of_type(self.lower(ty, names)),
                            });
                        }
                        syn::GenericArgument::Const(value) => found.push(names.constant(value)),
                        syn::GenericArgument::Lifetime(_) => {}
                        syn::GenericArgument::AssocType(of) => {
                            equal.push((of.ident.to_string(), self.lower(&of.ty, names)));
                        }
                        other => panic!("`std_items.rs`: {}", other.to_token_stream()),
                    }
                }
            }
            syn::PathArguments::Parenthesized(args) => {
                let inputs = args.inputs.iter().map(|ty| self.lower(ty, names));
                found.push(of_type(Ty::Tuple(inputs.collect())));
                let output = match &args.output {
                    syn::ReturnType::Default => Ty::unit(),
                    syn::ReturnType::Type(_, ty) => self.lower(ty, names),
                };
                equal.push(("Output".to_string(), output));
            }
        }
        (found, equal)
    }

    fn lower(&self, ty: &syn::Type, names: &Names) -> Ty {
        let boxed = |ty: &syn::Type| Box::new(self.lower(ty, names));
        match ty {
            syn::Type::Path(node) => self.lower_path(node, names),
            syn::Type::Reference(node) => {
                Ty::Reference(node.mutability.is_some(), boxed(&node.elem))
            }
            syn::Type::Ptr(node) => Ty::Pointer(node.mutability.is_some(), boxed(&node.elem)),
            syn::Type::Slice(node) => Ty::Slice(boxed(&node.elem)),
            syn::Type::Array(node) => {
                Ty::Array(boxed(&node.elem), names.constant(&node.len).as_length())
            }
            syn::Type::Tuple(node) => {
                Ty::Tuple(node.elems.iter().map(|ty| self.lower(ty, names)).collect())
            }
            syn::Type::BareFn(node) => Ty::Function {
                parameters: node
                    .inputs
                    .iter()
                    .map(|own| self.lower(&own.ty, names))
                    .collect(),
                output: match &node.output {
                    syn::ReturnType::Default => Box::new(Ty::unit()),
                    syn::ReturnType::Type(_, ty) => boxed(ty),
                },
                is_unsafe: false,
                is_variadic: false,
                abi: None,
                lives: Lives::UNSEEN,
            },
            syn::Type::Never(_) => Ty::Never,
            syn::Type::Infer(_) => Ty::Open(None),
            syn::Type::Paren(node) => self.lower(&node.elem, names),
            syn::Type::TraitObject(node) => {
                let mut goals = Vec::new();
                self.add_bounds(
                    &Ty::Param(ParamKey::Object),
                    &node.bounds,
                    names,
                    &mut goals,
                );
                Ty::Object(goals)
            }
            other => panic!("`std_items.rs`: {}", other.to_token_stream()),
        }
    }

    fn lower_path(&self, node: &syn::TypePath, names: &Names) -> Ty {
        if let Some(of) = &node.qself {
            let subject = self.lower(&of.ty, names);
            let mut path = node.path.clone();
            let name = path.segments.pop().expect("a name").into_value().ident;
            path.segments.pop_punct();
            let (of_trait, _) = self.lower_trait(&path, &subject, names);
            return Ty::Assoc(Box::new(AssocOf {
                subject,
                of_trait,
                name: name.to_string(),
            }));
        }
        let name = joined(&node.path);
        if name == "Self" {
            return names.self_type.clone().expect("`Self` outside of an item");
        }
        if let Some(param) = names.named(&name) {
            return Ty::Param(param.key);
        }
        if let Some((first, name)) = name.split_once("::") {
            let subject = match first {
                "Self" => names.self_type.clone(),
                first => names.named(first).map(|param| Ty::Param(param.key)),
            };
            if let Some(subject) = subject {
                let asked = names.asks.iter().filter_map(|goal| match goal {
                    Goal::Has(ty, of_trait) if *ty == subject => Some(of_trait),
                    _ => None,
                });
                let own = names.of_trait.iter().filter(|_| first == "Self");
                let mut traits = own.chain(asked);
                let of_trait = traits.find_map(|of| self.declaring(of, &subject, name));
                return Ty::Assoc(Box::new(AssocOf {
                    subject,
                    of_trait: of_trait
                        .unwrap_or_else(|| panic!("`std_items.rs`: no `{first}::{name}`")),
                    name: name.to_string(),
                }));
            }
        }
        if let Some(builtin) = BUILTIN_TYPES.into_iter().find(|own| *own == name) {
            return Ty::Builtin(builtin);
        }
        let id = self.std().type_paths.get(&name);
        let id = *id.unwrap_or_else(|| panic!("`std_items.rs`: no type `{name}`"));
        let last = &node.path.segments.last().expect("a name").arguments;
        let (args, _) = self.lower_args(last, names);
        let own = self.type_of(id);
        match own.with(&args) {
            Some(ty) => ty,
            None if own.is_alias() => panic!("`std_items.rs`: the arguments of `{name}`"),
            // It stands further down, and its parameters are not read yet. All this is read a second time.
            None => Ty::Item(TypeKey::Std(id), of_unknown(&args)),
        }
    }

    /// The part of `path` after `std`, `core` or `alloc`, as the file names it.
    fn canonical(path: &[String]) -> Option<String> {
        let [root, names @ ..] = path else {
            return None;
        };
        if !matches!(root.as_str(), "std" | "core" | "alloc") {
            return None;
        }
        match names {
            [prelude, _, name] if prelude == "prelude" => Some(name.clone()),
            names => Some(names.join("::")),
        }
    }

    pub(super) fn type_at(&self, path: &[String]) -> Option<&KnownType> {
        let id = match self.has_names(path) {
            true => self.at(path).iter().find_map(|item| match item {
                NamedItem::Type(id) => Some(*id),
                _ => None,
            })?,
            false => *self.std().type_paths.get(&Self::canonical(path)?)?,
        };
        Some(self.type_of(id))
    }

    pub(super) fn trait_at(&self, path: &[String]) -> Option<StdId> {
        match self.has_names(path) {
            true => self.at(path).iter().find_map(NamedItem::as_trait),
            false => self.std().trait_paths.get(&Self::canonical(path)?).copied(),
        }
    }

    /// The type and the name of the variant that `path` leads to. Without the record of `std` nobody has checked that the
    /// type has such a variant.
    pub(super) fn variant_at<'p>(&'p self, path: &'p [String]) -> Option<(&'p KnownType, &'p str)> {
        if self.has_names(path) {
            let found = self.at(path).iter().find_map(|item| match item {
                NamedItem::Constructor(id, Some(at)) => {
                    let of = self.type_of(*id);
                    Some((of, &of.variants[*at as usize][..]))
                }
                _ => None,
            });
            // The tree has modules only, and an enum is none. So `Ordering::Less` is asked for by its type
            return found.or_else(|| {
                let (name, of) = path.split_last()?;
                let of = self.type_at(of)?;
                of.variants.contains(name).then_some((of, &name[..]))
            });
        }
        let (name, of) = path.split_last()?;
        if let Some(of) = self.type_at(of) {
            return Some((of, name));
        }
        let of = match (&Self::canonical(path)?[..], of) {
            ("Some" | "None", [_, _, _]) => "option::Option",
            ("Ok" | "Err", [_, _, _]) => "result::Result",
            _ => return None,
        };
        Some((self.type_of(self.type_named(of)), name))
    }

    /// The function, const or static at `path`.
    pub(super) fn value_at(&self, path: &[String]) -> Option<StdItem> {
        self.at(path).iter().find_map(|item| match item {
            NamedItem::Function(at) => Some(StdItem::Function(*at)),
            NamedItem::Value(at) => Some(StdItem::Const(*at)),
            _ => None,
        })
    }

    pub(super) fn type_of(&self, id: StdId) -> &KnownType {
        &self.record(id).types[id.at()]
    }

    pub(super) fn trait_of(&self, id: StdId) -> &KnownTrait {
        &self.record(id).traits[id.at()]
    }

    /// `path` as in the file.
    pub(super) fn trait_named(&self, path: &str) -> StdId {
        self.std().trait_paths[path]
    }

    pub(super) fn type_named(&self, path: &str) -> StdId {
        self.std().type_paths[path]
    }

    /// The traits whose methods code can use without a `use`.
    ///
    /// In the hand-written table that is the prelude of the latest edition. Where an older one lacks a trait, code that
    /// compiles means another one with the name, and then both fit.
    pub(super) fn prelude_traits(&self, edition: Edition) -> Vec<TraitKey> {
        if self.is_whole() {
            let path = ["std", "prelude", tree::prelude_of(edition)].map(str::to_string);
            // Each name in there is known, or no record is made.
            let traits = self.traits_in(&path).0.into_iter();
            return traits.map(|(_, key)| key).collect();
        }
        let paths = PRELUDE.split_whitespace();
        let traits = paths.filter_map(|path| self.std().trait_paths.get(path));
        traits.copied().map(TraitKey::Std).collect()
    }

    /// The traits that a glob import brings, and the paths of what can be more of them: `other::*` for any.
    pub(super) fn traits_by(&self, glob: &OutsideGlob) -> (Vec<TraitKey>, Vec<Vec<String>>) {
        let (traits, mut unread) = self.traits_in(&glob.path);
        let is_type = |path: &[String]| self.is_type(path);
        let mut found = Vec::new();
        for (name, key) in traits {
            match glob.hides(&name, is_type) {
                Some(true) => {}
                Some(false) => found.push(key),
                None => unread.push([&glob.path[..], &[name]].concat()),
            }
        }
        unread.retain(|path| {
            let name = path.last();
            name.is_none_or(|name| glob.hides(name, is_type) != Some(true))
        });
        (found, unread)
    }

    /// The same for `use path::*` that brings all, with the names that the traits have there.
    fn traits_in(&self, path: &[String]) -> (Vec<(String, TraitKey)>, Vec<Vec<String>>) {
        if self.has_names(path) {
            let (found, unread) = self.all_in(path);
            let traits = found.into_iter().filter_map(|(name, item)| {
                Some((name.to_string(), self.trait_key(item.as_trait()?)))
            });
            let unread = unread
                .iter()
                .map(|name| [path, &[name.to_string()]].concat());
            return (traits.collect(), unread.collect());
        }
        let with_name = |id: StdId| {
            let path = self.trait_of(id).full_path();
            let name = path.last().cloned().unwrap_or_default();
            (name, TraitKey::Std(id))
        };
        // The list has one prelude, with what the last edition has.
        if matches!(path, [_, prelude, _] if prelude == "prelude") {
            let paths = PRELUDE.split_whitespace();
            let traits = paths.filter_map(|path| self.std().trait_paths.get(path));
            return (traits.copied().map(with_name).collect(), Vec::new());
        }
        let traits = match Self::canonical(path).as_deref() {
            // At the root there are only modules, macros and built-in types.
            Some("") => &[][..],
            Some("io::prelude") => &["io::Read", "io::Write", "io::Seek", "io::BufRead"],
            _ => return (Vec::new(), vec![[path, &["*".to_string()]].concat()]),
        };
        let traits = traits.iter().map(|path| with_name(self.trait_named(path)));
        (traits.collect(), Vec::new())
    }

    pub(super) fn path_beside_type(&self, path: &[String], count: usize) -> Option<bool> {
        let is_std = matches!(path.first()?.as_str(), "std" | "core" | "alloc");
        is_std.then(|| path.len() == count + 1 && self.is_beside_type(&path[1..]))
    }

    /// Whether the module with the name of a built-in type has the next name of `path`: `["str", "from_utf8"]`.
    fn is_beside_type(&self, path: &[String]) -> bool {
        let [module, name, ..] = path else {
            return false;
        };
        if self.is_whole() {
            let path = ["std", module, name].map(str::to_string);
            return !self.at(&path).is_empty();
        }
        // A built-in type has no types in it.
        let is_type = name.starts_with(char::is_uppercase) && name.contains(char::is_lowercase);
        is_type
            || match &module[..] {
                "str" => {
                    name == "pattern"
                        || (name.starts_with("from_") && name.contains("utf8"))
                        || name.starts_with("from_raw_parts")
                        || name == "convert_while_ascii"
                }
                "char" => {
                    let names = [
                        "decode_utf16",
                        "encode_utf16_raw",
                        "encode_utf8_raw",
                        "encode_utf8_raw_unchecked",
                        "from_digit",
                        "from_u32",
                        "from_u32_unchecked",
                    ];
                    let consts = ["MAX", "REPLACEMENT_CHARACTER", "UNICODE_VERSION"];
                    names.contains(&&name[..]) || consts.contains(&&name[..])
                }
                "f16" | "f128" => name == "consts" || name == "math",
                "f32" | "f64" => {
                    name == "consts" || name == "math" || FLOAT_CONSTS.contains(&&name[..])
                }
                _ => name == "MIN" || name == "MAX",
            }
    }

    /// Whether there is a type, trait or module at `path`, so that its name hides others among the types. `None` if nobody knows.
    pub(super) fn is_type(&self, path: &[String]) -> Option<bool> {
        if !self.has_names(path) {
            // The table does not have all types.
            let is_type = self.type_at(path).is_some() || self.trait_at(path).is_some();
            return is_type.then_some(true);
        }
        let all = match self.there(path) {
            tree::There::Items(all) => all,
            tree::There::Nothing => return Some(false),
            tree::There::Unknown => return None,
        };
        Some(all.iter().any(|item| match item {
            NamedItem::Module(_) | NamedItem::Type(_) | NamedItem::Trait(_) => true,
            NamedItem::Constructor(..)
            | NamedItem::Function(_)
            | NamedItem::Value(_)
            | NamedItem::Macro => false,
        }))
    }

    /// Whether `path`, at which there is no trait that ploke knows, names something else of `std`.
    pub(super) fn is_no_trait(&self, path: &[String]) -> bool {
        if self.has_names(path) {
            return !self.at(path).is_empty();
        }
        const OTHERS: [&str; 22] = [
            "Allocator",
            "GlobalAlloc",
            "AsciiExt",
            "CoerceUnsized",
            "Concat",
            "Coroutine",
            "DispatchFromDyn",
            "FromResidual",
            "IsTerminal",
            "Join",
            "Pattern",
            "RandomSource",
            "Residual",
            "Searcher",
            "ReverseSearcher",
            "DoubleEndedSearcher",
            "SliceIndex",
            "Step",
            "Termination",
            "ToSocketAddrs",
            "Try",
            "Unsize",
        ];
        let Some(path) = Self::canonical(path) else {
            return false;
        };
        let (module, name) = path.rsplit_once("::").unwrap_or(("", &path));
        // Those of one platform are not listed: `os::unix::fs::PermissionsExt`.
        let is_other = ["os", "simd", "arch"]
            .iter()
            .any(|first| module.starts_with(first));
        !is_other && !OTHERS.contains(&name)
    }

    /// Whether the `Output` of the trait is what the code of `ty` gives.
    pub(super) fn is_called_by(&self, key: &TraitKey, ty: &Ty) -> bool {
        match (key, ty) {
            (TraitKey::Std(id), Ty::Code(own)) if own.id.is_async() => {
                self.trait_of(*id).std_path() == "future::Future"
            }
            _ => self.is_function_trait(key),
        }
    }

    pub(super) fn is_unpin(&self, key: &TraitKey) -> bool {
        matches!(key, TraitKey::Std(id) if self.trait_of(*id).std_path() == "marker::Unpin")
    }

    pub(super) fn is_function_trait(&self, key: &TraitKey) -> bool {
        let TraitKey::Std(id) = key else {
            return false;
        };
        let path = self.trait_of(*id).std_path();
        ["ops::Fn", "ops::FnMut", "ops::FnOnce"].contains(&path)
    }

    /// The impls of the trait that can be about `ty`, or all of them.
    pub(super) fn impls_of(&self, id: StdId, ty: Option<&Ty>) -> impl Iterator<Item = &ImplDef> {
        let of_std = self.std().index.impls(id, ty);
        let others = self.shared.impls(id).about(ty);
        let all = of_std.into_iter().chain(others);
        all.map(|id| self.impl_of(id))
    }

    /// The impls of a trait of the library that other packages have.
    pub(super) fn impls_of_own(
        &self,
        id: TraitNodeId,
        ty: Option<&Ty>,
    ) -> impl Iterator<Item = &ImplDef> {
        let all = self.by_own_trait.get(&id).map(|all| all.about(ty));
        all.into_iter().flatten().map(|id| self.impl_of(id))
    }

    pub(super) fn impl_of(&self, id: StdId) -> &ImplDef {
        &self.record(id).impls[id.at()]
    }

    pub(super) fn gap(&self, id: StdId) -> &Gap {
        &self.record(id).gaps[id.at()]
    }

    /// What impls without a trait can give `ty` as `name`. The file does not have these.
    pub(super) fn items_of(&self, ty: &Ty, name: &str) -> Vec<StdItem> {
        let packages = match ty {
            Ty::Item(TypeKey::Std(id), _) => id.package.0..=id.package.0,
            // It can turn out to be a type of any of them.
            Ty::Outside { .. } | Ty::Assoc(_) | Ty::Var(_) | Ty::Open(_) => 0..=u16::MAX,
            _ => 0..=0,
        };
        let records = self.shared.records.iter().zip(0..);
        let records = records.filter(|(_, at)| packages.contains(at));
        let records = records.filter_map(|(record, _)| record.as_deref());
        records
            .flat_map(|record| record.index.items(ty, name))
            .collect()
    }

    /// Why the package of this type or trait can have impls for it that are not known.
    pub(super) fn unread_beside(&self, id: StdId) -> Option<String> {
        let record = self.record(id);
        let library = record.tree.roots.keys().next();
        self.unread_itself(id).or_else(|| {
            let unread = record.unread.first()?;
            Some(format!("{unread} in {}", library?))
        })
    }

    /// The impls of a package that no list has.
    pub(super) fn hidden_in(&self, package: PackageId) -> &[Header] {
        self.record_of(package).map_or(&[], |record| &record.hidden)
    }

    /// A path of a member that was read with `own`, as code that is read with this would write it. Two members can call
    /// different packages by the same name.
    pub(super) fn path_here(&self, own: &Known, path: &[String]) -> Vec<String> {
        let mut path = path.to_vec();
        let Some(library) = path.first_mut() else {
            return path;
        };
        let meant = own.names.get(library);
        let has_number = meant.is_some_and(Option::is_some);
        if meant == self.names.get(library) && (own.origin == self.origin || !has_number) {
            return path;
        }
        let is_same = own.origin == self.origin;
        let mut names = self.names.iter().filter(|_| is_same);
        let name = names.find(|(_, package)| package.is_some() && Some(*package) == meant);
        *library = match name {
            Some((name, _)) => name.clone(),
            // No package is called this, so it leads nowhere, and not to one that is another package here.
            None => format!("{library}·"),
        };
        path
    }

    /// The packages that paths lead to which start with these words.
    pub(super) fn named_by_words<'w>(
        &self,
        words: impl IntoIterator<Item = &'w String>,
    ) -> impl Iterator<Item = PackageId> {
        let words = words.into_iter();
        words.filter_map(|word| *self.names.get(word)?)
    }

    /// The packages that rustc perhaps does not load for code that names these.
    pub(super) fn not_loaded(&self, named: &HashSet<PackageId>) -> HashSet<PackageId> {
        let reach = named.iter().filter_map(|package| self.reach.get(package));
        let loaded: HashSet<_> = reach.flat_map(|reach| &reach.loaded).collect();
        let all = self.reach.keys();
        all.filter(|package| !loaded.contains(package))
            .copied()
            .collect()
    }

    pub(super) fn only_tests(&self) -> impl Iterator<Item = PackageId> {
        self.only_tests.iter().copied()
    }

    fn loaded_without(&self, unnamed: &HashSet<PackageId>) -> BTreeSet<PackageId> {
        let all = self.reach.keys();
        all.filter(|package| !unnamed.contains(package))
            .copied()
            .collect()
    }

    pub(super) fn unnamed(&self, package: PackageId) -> String {
        let library = self.library_of(package);
        format!("impl in {library}, which the code does not name for certain")
    }

    pub(super) fn library_of(&self, package: PackageId) -> &str {
        let record = self.record_of(package);
        let library = record.and_then(|record| record.tree.roots.keys().next());
        library.map_or("a package", |library| library)
    }

    /// Those of all packages that can be of this trait, each with its package.
    pub(super) fn hidden_of(
        &self,
        of_trait: &TraitKey,
    ) -> impl Iterator<Item = (PackageId, &Header)> {
        let id = match of_trait {
            TraitKey::Std(id) => Some(*id),
            _ => None,
        };
        let hidden = self.shared.hidden();
        let known = id.and_then(|_| hidden.get(&id));
        let others = hidden.get(&None);
        let all = known.into_iter().chain(others).flatten();
        let all = all.map(|(package, at)| (*package, &self.hidden_in(*package)[*at]));
        // Another package can have an impl of a trait of the library only if it names it.
        all.filter(move |(_, header)| {
            let own = match &header.of {
                Of::Trait(own, _) => own.as_ref().map(|own| &own.key),
                Of::Type(_) | Of::TraitInCode => None,
            };
            id.is_some() || own == Some(of_trait)
        })
    }

    pub(super) fn impl_in_code_of(&self, package: PackageId) -> String {
        let record = self.record_of(package);
        let library = record.and_then(|record| record.tree.roots.keys().next());
        let library = library.map_or("a package", |library| library);
        format!("impl inside of code in {library}")
    }

    /// Whether the package of `of` can have an impl of `of_trait`, a trait of another package.
    pub(super) fn can_name(&self, of: StdId, of_trait: StdId) -> bool {
        let reach = self.reach.get(&of.package);
        // `std` depends on none of them, and each package has `std`.
        reach.is_some_and(|reach| {
            let trait_package = &of_trait.package;
            *trait_package == PackageId::STD
                || reach.is_open
                || reach.packages.contains(trait_package)
        })
    }

    /// See [`Self::itself`].
    fn unread_itself(&self, id: StdId) -> Option<String> {
        let library = self.record(id).tree.roots.keys().next()?;
        let is_itself = self.itself.contains(&id.package);
        is_itself.then(|| format!("package {library}, which is also a dependency of its tests"))
    }

    /// Why there can be an impl with this item of another package and one of the code itself. The other package has to depend
    /// on that of the code.
    pub(super) fn unread_with_own(&self, id: StdId) -> Option<String> {
        self.unread_itself(id).or_else(|| {
            let packages = &self.reach.get(&id.package)?.packages;
            let library = self.record(id).tree.roots.keys().next()?;
            let can_name = self.itself.iter().any(|own| packages.contains(own));
            can_name.then(|| format!("package {library}, which depends on the package itself"))
        })
    }

    /// The same for one type, which can also have an attribute or derive that is not expanded.
    pub(super) fn unread_on(&self, id: StdId) -> Option<String> {
        let of = self.type_of(id);
        let is_on_it = of.is_partial && id.package != PackageId::STD;
        let on_it = is_on_it.then(|| format!("macro call on {}", of.shown()));
        on_it.or_else(|| self.unread_beside(id))
    }

    /// Why this trait of another package can have items that are not known.
    pub(super) fn unread_items(&self, id: StdId) -> Option<String> {
        let of = self.trait_of(id);
        let is_unread = of.is_partial && id.package != PackageId::STD;
        is_unread.then(|| format!("macro call in {}", of.shown()))
    }

    /// The same for the methods that the package of `ty` gives to it, or to a pointer to it.
    pub(super) fn unread_of(&self, ty: &Ty) -> Option<String> {
        match (self.behind_pointer(ty), ty) {
            (Some(inner), _) => self.unread_of(inner),
            (None, Ty::Item(TypeKey::Std(id), _)) => self.unread_on(*id),
            (None, _) => None,
        }
    }

    /// `Lamp` for `self: Rc<Lamp>`: what `Self` can be where `self` has this type, besides the type itself.
    pub(super) fn behind_pointer<'t>(&self, ty: &'t Ty) -> Option<&'t Ty> {
        const POINTERS: [&str; 4] = ["boxed::Box", "rc::Rc", "sync::Arc", "pin::Pin"];
        match ty {
            Ty::Reference(_, inner) => Some(inner),
            Ty::Item(TypeKey::Std(id), args) => match args.first() {
                Some(Arg::Type(inner)) if POINTERS.contains(&self.type_of(*id).std_path()) => {
                    Some(inner)
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) fn param_name(&self, id: StdId) -> &str {
        &self.record(id).params[id.at()]
    }

    /// Whether ploke has all of the standard library.
    pub(super) fn is_whole(&self) -> bool {
        self.std().is_whole
    }

    /// Whether it is known which methods a type can have of which nothing is known.
    pub(super) fn has_each_type(&self) -> bool {
        self.is_whole() && !self.has_gaps
    }

    /// Whether a record says what is at `path`. For the hand-written table, the rules here do.
    fn has_names(&self, path: &[String]) -> bool {
        let package = path.first().and_then(|name| self.package_of(name));
        self.is_whole() || package != Some(PackageId::STD)
    }

    /// Whether each method that the package of `ty` gives to it without a trait is known.
    pub(super) fn has_all_of(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Item(TypeKey::Std(id), _) => self.record(*id).is_whole,
            _ => self.is_whole(),
        }
    }

    fn function(&self, item: StdItem) -> Result<&KnownFn, &KnownConst> {
        let of_impl = |id: StdId| &self.record(id).items[id.at()];
        let of_trait = |id: StdId| self.trait_of(id);
        match item {
            StdItem::Function(id) => Ok(&self.record(id).functions[id.at()].2),
            StdItem::OfTrait(id, at) => Ok(&of_trait(id).methods[at as usize]),
            StdItem::OfImpl(of, at) => Ok(&of_impl(of).methods[at as usize]),
            StdItem::Const(id) => Err(&self.record(id).consts[id.at()].2),
            StdItem::ConstOfTrait(id, at) => Err(&of_trait(id).consts[at as usize]),
            StdItem::ConstOfImpl(of, at) => Err(&of_impl(of).consts[at as usize]),
        }
    }

    /// The items at `path`, whose last name can be that of something in a type or trait.
    pub(super) fn items_at(&self, path: &[&str]) -> Vec<StdItem> {
        let path: Vec<_> = path.iter().map(|name| name.to_string()).collect();
        if let Some(found) = self.value_at(&path) {
            return vec![found];
        }
        let Some((name, around)) = path.split_last() else {
            return Vec::new();
        };
        if let Some(id) = self.trait_at(around) {
            let of = self.trait_of(id);
            let methods = of.methods.iter().zip(0..);
            let methods = methods.filter(|(own, _)| own.name == *name);
            let methods = methods.map(|(_, at)| StdItem::OfTrait(id, at));
            let consts = of.consts.iter().zip(0..);
            let consts = consts.filter(|(own, _)| own.name == *name);
            return methods
                .chain(consts.map(|(_, at)| StdItem::ConstOfTrait(id, at)))
                .collect();
        }
        let ty = match (self.type_at(around), around) {
            (Some(of), _) => Some(Ty::Item(of.key, Vec::new())),
            (None, [name]) if name == "slice" => Some(Ty::Slice(Box::new(Ty::unit()))),
            (None, [name]) => {
                let mut names = BUILTIN_TYPES.into_iter();
                names.find(|own| own == name).map(Ty::Builtin)
            }
            _ => None,
        };
        ty.map_or(Vec::new(), |ty| self.items_of(&ty, name))
    }

    /// The type of the impl that has the item.
    pub(super) fn self_of(&self, item: StdItem) -> Option<&Ty> {
        match item {
            StdItem::OfImpl(id, _) | StdItem::ConstOfImpl(id, _) => {
                Some(&self.impl_of(id).self_type)
            }
            _ => None,
        }
    }

    /// What the impl that has the item asks for.
    pub(super) fn asks_around(&self, item: StdItem) -> &[Goal] {
        match item {
            StdItem::OfImpl(id, _) | StdItem::ConstOfImpl(id, _) => &self.impl_of(id).asks,
            _ => &[],
        }
    }

    pub(super) fn name_of(&self, item: StdItem) -> &str {
        match self.function(item) {
            Ok(of) => &of.name,
            Err(of) => &of.name,
        }
    }

    /// `<Vec<T> as Clone>`, where `text` writes a type.
    pub(super) fn text_of_impl(&self, id: StdId, text: &dyn Fn(&Ty) -> String) -> String {
        let def = self.impl_of(id);
        let of = text(&def.self_type);
        match &def.of_trait {
            Some(TraitRef {
                key: TraitKey::Std(id),
                args,
                ..
            }) => {
                let args = args.iter().map(|arg| match arg {
                    Arg::Type(ty) => text(ty),
                    Arg::Const(_) | Arg::Open(_) => "_".to_string(),
                });
                let args: Vec<_> = args.collect();
                let args = match args.is_empty() {
                    true => String::new(),
                    false => format!("<{}>", args.join(", ")),
                };
                format!("<{of} as {}{args}>", self.trait_of(*id).shown())
            }
            _ => format!("<{of}>"),
        }
    }

    /// The path of the item, with the type that an impl is for.
    pub(super) fn text_of_item(&self, item: StdItem, text: &dyn Fn(&Ty) -> String) -> String {
        let name = self.name_of(item);
        match item {
            StdItem::Function(id) => {
                let (home, path, _) = &self.record(id).functions[id.at()];
                home_path(home, path)
            }
            StdItem::Const(id) => {
                let (home, path, _) = &self.record(id).consts[id.at()];
                home_path(home, path)
            }
            StdItem::OfTrait(id, _) | StdItem::ConstOfTrait(id, _) => {
                format!("{}::{name}", self.trait_of(id).shown())
            }
            StdItem::OfImpl(id, _) | StdItem::ConstOfImpl(id, _) => {
                format!("{}::{name}", self.text_of_impl(id, text))
            }
        }
    }

    /// The feature that a crate has to name to use it.
    pub(super) fn feature_of(&self, item: StdItem) -> Option<&str> {
        match self.function(item) {
            Ok(of) => of.feature.as_deref(),
            Err(of) => of.feature.as_deref(),
        }
    }

    /// The method `name` that this impl has itself.
    pub(super) fn method_of_impl(&self, of: StdId, name: &str) -> Option<StdItem> {
        // The table that is written by hand has no items.
        let items = &self.record(of).items;
        let items = (of.at() < items.len()).then(|| &items[of.at()])?;
        let at = items.methods.iter().position(|own| own.name == name)?;
        Some(StdItem::OfImpl(of, at as u32))
    }

    /// Whether the code of `name` in this impl runs nothing else. What the impl leaves out is that of the trait, which is not
    /// looked at.
    pub(super) fn is_quiet(&self, of: StdId, name: &str) -> bool {
        // Whoever lists what `std` runs asks for each function of it.
        let own = self.method_of_impl(of, name).filter(|_| !self.lists_runs());
        own.is_some_and(|own| self.steps_of(own).is_some_and(<[Step]>::is_empty))
    }

    /// Whether the function has code.
    pub(super) fn has_code(&self, item: StdItem) -> bool {
        self.function(item).is_ok_and(|of| of.code != Code::None)
    }

    /// What its code does. `None` if nobody has read it.
    pub(super) fn steps_of(&self, item: StdItem) -> Option<&[Step]> {
        match &self.function(item).ok()?.code {
            Code::Steps(steps) => Some(steps),
            Code::NotRead | Code::None => None,
        }
    }

    /// Whether the code of this item is known, or that of a method in an impl of its trait.
    pub(super) fn can_have_steps(&self, item: StdItem) -> bool {
        match item {
            StdItem::OfTrait(..) => self.is_whole(),
            StdItem::Function(_) | StdItem::OfImpl(..) => self.steps_of(item).is_some(),
            StdItem::Const(_) | StdItem::ConstOfTrait(..) | StdItem::ConstOfImpl(..) => false,
        }
    }

    /// The path of a function that no type has.
    pub(super) fn path_of_function(&self, id: StdId) -> Vec<String> {
        let (home, path, _) = &self.record(id).functions[id.at()];
        full(id.package == PackageId::STD, home, path)
    }

    /// The parameters of the item itself.
    pub(super) fn params_of(&self, item: StdItem) -> Vec<Arg> {
        match self.function(item) {
            Ok(of) => of.params.iter().map(Param::as_arg).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// What each of them takes.
    pub(super) fn kinds_of(&self, item: StdItem) -> Vec<ParamKind> {
        match self.function(item) {
            Ok(of) => of.params.iter().map(|param| param.kind).collect(),
            Err(_) => Vec::new(),
        }
    }

    pub(super) fn signature_of(&self, item: StdItem) -> Given<'_> {
        match self.function(item) {
            Ok(of) => Given {
                asks: &of.asks,
                receiver: of.receiver.as_ref(),
                inputs: of.inputs.as_deref(),
                output: &of.output,
                is_unsafe: of.is_unsafe,
            },
            Err(of) => Given {
                asks: &[],
                receiver: None,
                inputs: Some(&[]),
                output: &of.ty,
                is_unsafe: false,
            },
        }
    }

    /// The type of the public field `name` of `id`, or its number.
    pub(super) fn field_of(&self, id: StdId, args: &[Arg], name: &str) -> Option<Ty> {
        let of = self.type_of(id);
        let mut fields = of.fields.iter().enumerate();
        let (_, field) = fields.find(|(at, field)| match &field.name {
            Some(own) => own == name,
            None => name.parse() == Ok(*at),
        })?;
        let is_seen = field.is_public || self.lists_runs();
        let is_open = self.record(id).is_whole && is_seen && field.variant.is_none();
        let put = |leaf: Leaf<'_>| put_in(&of.params, args, &leaf);
        is_open.then(|| field.ty.replace(&put))
    }

    /// The type of a field of a struct or union by its place, public or not.
    pub(super) fn field_at(&self, id: StdId, args: &[Arg], at: usize) -> Option<Ty> {
        let of = self.type_of(id);
        let put = |leaf: Leaf<'_>| put_in(&of.params, args, &leaf);
        let field = of.fields.get(at).filter(|field| field.variant.is_none())?;
        Some(field.ty.replace(&put))
    }

    /// All fields of the type, or of one variant of it. `None` if they are not known, or if others may not see them all.
    pub(super) fn fields_with(
        &self,
        id: StdId,
        args: &[Arg],
        variant: Option<&str>,
    ) -> Option<Vec<(Option<String>, Ty)>> {
        let of = self.type_of(id);
        let number = match variant {
            Some(name) => {
                let mut variants = of.variants.iter();
                Some(variants.position(|own| own == name)? as u32)
            }
            None => None,
        };
        let put = |leaf: Leaf<'_>| put_in(&of.params, args, &leaf);
        let fields = of.fields.iter().filter(|field| field.variant == number);
        let fields = fields.map(|field| {
            // Code of `std` that names all of them may do so (E0451).
            let is_open = variant.is_some() || field.is_public || self.is_of_source();
            is_open.then(|| (field.name.clone(), field.ty.replace(&put)))
        });
        let is_whole = self.record(id).is_whole;
        is_whole.then(|| fields.collect()).flatten()
    }

    /// Whether the first argument of the type `id` is in it as it is, and not behind a pointer.
    pub(super) fn has_first(&self, id: StdId, seen: &mut Vec<StdId>) -> bool {
        let of = self.type_of(id);
        let Some(first) = of.params.first() else {
            return false;
        };
        seen.push(id);
        let mut fields = of.fields.iter();
        let found = fields.find_map(|field| self.leads_to(&field.ty, &first.key, seen));
        found.unwrap_or(false)
    }

    /// The same for a parameter and the type of a field. `None` if the parameter is not in it.
    fn leads_to(&self, ty: &Ty, key: &ParamKey, seen: &mut Vec<StdId>) -> Option<bool> {
        match ty {
            Ty::Param(own) => (own == key).then_some(true),
            Ty::Reference(_, inner) | Ty::Pointer(_, inner) => {
                self.leads_to(inner, key, seen).map(|_| false)
            }
            Ty::Item(TypeKey::Std(id), args) => {
                let is_marker = self.type_of(*id).std_path() == "marker::PhantomData";
                let Some(Arg::Type(first)) = args.first().filter(|_| !is_marker) else {
                    return None;
                };
                let is_first = self.leads_to(first, key, seen)?;
                Some(is_first && !seen.contains(id) && self.has_first(*id, seen))
            }
            _ => None,
        }
    }

    /// What the trait gives as `name` if an impl does not say it.
    pub(super) fn default_of(&self, id: StdId, args: &[Arg], ty: &Ty, name: &str) -> Option<Ty> {
        let of = self.trait_of(id);
        let default = of.assoc.get(name)?.default.as_ref()?;
        Some(default.replace(&|leaf| of.value(id, args, ty, &leaf)))
    }

    /// Whether `x.name()` does not find methods of the trait for an `x` of this type before edition 2021 or 2024.
    pub(super) fn is_hidden(&self, id: StdId, ty: &Ty, edition: ploke_mbe::Edition) -> bool {
        use ploke_mbe::Edition;
        let hidden = &self.trait_of(id).hidden_for;
        let has = |kind: &str| hidden.iter().any(|own| own == kind);
        match ty {
            Ty::Array(..) => edition < Edition::E2021 && has("array"),
            Ty::Item(TypeKey::Std(own), args) => {
                let is_slice = matches!(args.first(), Some(Arg::Type(Ty::Slice(_))));
                edition < Edition::E2024
                    && is_slice
                    && self.type_of(*own).std_path() == "boxed::Box"
                    && has("boxed_slice")
            }
            _ => false,
        }
    }

    pub(super) fn params_of_trait(&self, id: StdId) -> Vec<Arg> {
        let params = self.trait_of(id).params.iter();
        params.map(Param::as_arg).collect()
    }

    pub(super) fn kinds_of_trait(&self, id: StdId) -> Vec<ParamKind> {
        let params = self.trait_of(id).params.iter();
        params.map(|param| param.kind).collect()
    }

    /// What an impl can run: its own methods, and the defaults of its trait that it does not replace.
    pub(super) fn methods_with_defaults(&self, id: StdId) -> Vec<StdItem> {
        let own = &self.record(id).items[id.at()].methods;
        let all = (0..own.len() as u32).map(|at| StdItem::OfImpl(id, at));
        let mut all: Vec<_> = all.collect();
        if let Some(TraitRef {
            key: TraitKey::Std(of),
            ..
        }) = self.impl_of(id).of_trait
        {
            let methods = self.trait_of(of).methods.iter().zip(0..);
            let methods = methods.filter(|(one, _)| one.code != Code::None);
            let methods = methods.filter(|(one, _)| own.iter().all(|own| own.name != one.name));
            all.extend(methods.map(|(_, at)| StdItem::OfTrait(of, at)));
        }
        all
    }

    pub(super) fn method_name(&self, id: StdId, at: usize) -> &str {
        &self.trait_of(id).methods[at].name
    }

    /// The number of the method `name` in a trait.
    pub(super) fn method(&self, id: StdId, name: &str) -> Option<usize> {
        let mut methods = self.trait_of(id).methods.iter();
        methods.position(|method| method.name == name)
    }

    /// The method or constant `name` of a trait.
    pub(super) fn item_of_trait(&self, id: StdId, name: &str) -> Option<StdItem> {
        let method = self.method(id, name);
        let method = method.map(|at| StdItem::OfTrait(id, at as u32));
        method.or_else(|| {
            let mut consts = self.trait_of(id).consts.iter().zip(0..);
            let (_, at) = consts.find(|(own, _)| own.name == name)?;
            Some(StdItem::ConstOfTrait(id, at))
        })
    }

    pub(super) fn declares_item(&self, id: StdId, name: &str) -> bool {
        self.item_of_trait(id, name).is_some()
    }

    pub(super) fn is_deref(&self, key: &TraitKey) -> bool {
        let names = ["ops::Deref", "ops::DerefMut"];
        matches!(key, TraitKey::Std(id) if names.contains(&self.trait_of(*id).std_path()))
    }

    /// The path of a method, what it takes as `self`, and what it gives.
    pub(super) fn method_with(
        &self,
        id: StdId,
        at: usize,
        args: &[Arg],
        subject: &Ty,
    ) -> (String, Option<Ty>, Ty) {
        let of = self.trait_of(id);
        let method = &of.methods[at];
        let put = |leaf: Leaf<'_>| of.value(id, args, subject, &leaf);
        (
            format!("{}::{}", of.path, method.name),
            method
                .receiver
                .as_ref()
                .map(|receiver| receiver.replace(&put)),
            method.output.replace(&put),
        )
    }

    /// The name of a type to which `std` may give a method `name` without a trait and with a `self` of the type `ty`: `Vec`
    /// for `&Vec<u8>`. The file does not have those.
    pub(super) fn with_own_self(&self, ty: &Ty, name: &str) -> Option<&str> {
        if self.has_all_of(ty) {
            return None;
        }
        match ty {
            Ty::Reference(_, inner) => self.with_own_self(inner, name),
            Ty::Item(TypeKey::Std(id), args) => self.with_own_method(ty, name).or_else(|| {
                // `slice::into_vec(self: Box<[T]>)`, `Path::into_path_buf(self: Box<Path>)`
                match args.first() {
                    Some(Arg::Type(inner)) if self.type_of(*id).std_path() == "boxed::Box" => {
                        match inner {
                            Ty::Slice(_) | Ty::Builtin("str") | Ty::Object(_) => {
                                self.with_own_method(inner, name)
                            }
                            Ty::Item(TypeKey::Std(_), _) => self.with_own_method(inner, name),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }),
            ty => self.with_own_method(ty, name),
        }
    }

    /// The name of a type to which `std` may give functions, such as `Rc::downgrade`.
    pub(super) fn with_own_functions(&self, ty: &Ty) -> Option<&str> {
        if self.has_all_of(ty) {
            return None;
        }
        Some(match ty {
            Ty::Item(TypeKey::Std(id), _) => &self.type_of(*id).path,
            Ty::Builtin(name) => name,
            Ty::Slice(_) | Ty::Array(..) | Ty::Pointer(..) | Ty::Object(_) => "a built-in type",
            _ => return None,
        })
    }

    /// The same for a method of the type itself, whatever its `self` is.
    fn with_own_method(&self, ty: &Ty, name: &str) -> Option<&str> {
        if self.has_all_of(ty) {
            return None;
        }
        // These pointers have functions instead, such as `Rc::downgrade(&x)`, to leave the names to what they point to.
        const OF_POINTERS: [&str; 4] = [
            "downcast",
            "downcast_unchecked",
            "assume_init",
            "into_array",
        ];
        Some(match ty {
            // `dyn Any` and `dyn Error`
            Ty::Object(_) if ["is", "downcast_ref", "downcast_mut"].contains(&name) => "dyn",
            Ty::Item(TypeKey::Std(id), _)
                if ["boxed::Box", "rc::Rc", "sync::Arc"]
                    .contains(&self.type_of(*id).std_path())
                    && !OF_POINTERS.contains(&name) =>
            {
                return None;
            }
            Ty::Item(TypeKey::Std(id), _) => &self.type_of(*id).path,
            Ty::Builtin(name) => name,
            Ty::Slice(_) => "slice",
            Ty::Array(..) => "array",
            Ty::Pointer(..) => "pointer",
            _ => return None,
        })
    }

    /// Whether a type has public fields that ploke does not know.
    pub(super) fn has_fields(&self, id: StdId) -> bool {
        let path = self.type_of(id).std_path();
        !self.is_whole() && (path.starts_with("ops::Range") || path == "cmp::Reverse")
    }

    pub(super) fn sized(&self) -> StdId {
        self.std().trait_paths["marker::Sized"]
    }

    pub(super) fn declares(&self, id: StdId, name: &str) -> bool {
        self.trait_of(id).assoc.contains_key(name)
    }

    /// Whether the trait or one above it does.
    pub(super) fn can_declare(&self, id: StdId, name: &str) -> bool {
        let mut above = self.trait_of(id).above.iter();
        self.declares(id, name)
            || above.any(|goal| match goal {
                Goal::Has(
                    _,
                    TraitRef {
                        key: TraitKey::Std(id),
                        ..
                    },
                ) => self.can_declare(*id, name),
                _ => false,
            })
    }

    /// The arguments of the trait, which are written as `args`.
    pub(super) fn trait_args(&self, id: StdId, args: &[WrittenArg], subject: &Ty) -> Vec<Arg> {
        let params = &self.trait_of(id).params;
        let given = for_params(params, args);
        let given = given.map(|args| with_defaults(params, args, Some(subject)));
        // rustc refuses too many of them, so this is another trait, or one that is not read as it is.
        given.unwrap_or_else(|| vec![Arg::Open(None); params.len()])
    }

    /// The same for types that nobody wrote.
    pub(super) fn trait_args_of(&self, id: StdId, types: Vec<Ty>, subject: &Ty) -> Vec<Arg> {
        let args = types.into_iter().map(Arg::Type).collect();
        with_defaults(&self.trait_of(id).params, args, Some(subject))
    }

    pub(super) fn supertraits(&self, id: StdId, of_trait: &TraitRef, subject: &Ty) -> Vec<Goal> {
        let of = self.trait_of(id);
        let goals = of.above.iter();
        let goals = goals.map(|goal| {
            let goal = goal.replace(&|leaf| of.value(id, &of_trait.args, subject, &leaf));
            goal.with_lives(&|above| {
                let is_same = above.args == of_trait.args;
                of_trait.lives.of_above(above.lives, is_same)
            })
        });
        goals.collect()
    }

    pub(super) fn assoc_bounds(&self, id: StdId, of: &AssocOf) -> Vec<Goal> {
        let own = self.trait_of(id);
        let goals = own.assoc.get(&of.name).into_iter();
        let goals = goals.flat_map(|given| &given.bounds);
        let goals = goals.map(|goal| {
            goal.replace(&|leaf| match leaf {
                Leaf::Param(ParamKey::Object) => Some(Arg::Type(Ty::Assoc(Box::new(of.clone())))),
                leaf => own.value(id, &of.of_trait.args, &of.subject, &leaf),
            })
        });
        goals.collect()
    }
}

impl KnownTrait {
    fn value(&self, id: StdId, args: &[Arg], subject: &Ty, leaf: &Leaf<'_>) -> Option<Arg> {
        match leaf {
            Leaf::Param(ParamKey::SelfOf(key)) if **key == TraitKey::Std(id) => {
                Some(Arg::Type(subject.clone()))
            }
            leaf => put_in(&self.params, args, leaf),
        }
    }

    pub(super) fn method_names(&self) -> impl Iterator<Item = &str> {
        self.methods.iter().map(|method| method.name.as_str())
    }

    pub(super) fn assoc_names(&self) -> impl Iterator<Item = &str> {
        self.assoc.keys().map(String::as_str)
    }

    pub(super) fn params_len(&self) -> usize {
        self.params.len()
    }
}

impl Names {
    fn named(&self, name: &str) -> Option<NamedParam> {
        let mut params = self.params.iter().rev();
        params.find(|param| param.name == name).cloned()
    }

    /// A constant in the file: a literal or a parameter.
    fn constant(&self, value: &syn::Expr) -> WrittenArg {
        let named = |path: &[String]| match path {
            [name] => self.named(name).filter(|param| param.is_const).ok_or(()),
            _ => Err(()),
        };
        let named = |path: &[String]| named(path).map(|param| Const::Param(param.key));
        match ConstText::of(value) {
            ConstText::Other | ConstText::Changing => None,
            text => WrittenArg::of_text(text, OpenId::Unread, named).ok(),
        }
        .unwrap_or_else(|| panic!("`std_items.rs`: {}", value.to_token_stream()))
    }
}
