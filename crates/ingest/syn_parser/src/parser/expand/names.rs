//! The macros that a path names (`crate::a::m!`), and those that a `use` brings into a module.
//!
//! As in rustc, a name without a path is looked up in the text above the call first, see [`super::scope`].
//! After that, the order of the text does not matter. The names that are written in a file are known when the
//! file is opened, those that a call makes when it is expanded. A name that is not known yet may still come,
//! so whoever asks has to wait.

use std::collections::btree_map::Entry as Place;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ploke_mbe::{BuiltinDerive, KnownMacro, ModelledDerive, PackageIndex};

use super::packages::{AsDependency, BUILT_IN, Dependent, Needed, Number, Packages, Trail};
use super::scope::{Builds, Definition};
use super::words::{declarations, words};
use super::{Hides, NamedType, UnreadMacro};
use crate::discovery::{CrateContext, DependencyMap as _, DependencySpec, TargetKind};
use crate::parser::code::lower::EXTERN_CRATE;
use crate::parser::code::{Begin, DOLLAR_CRATE, Front};
use crate::parser::nodes::{ImportKind, ImportNode, ModuleNode};
use crate::parser::types::VisibilityKind;
use crate::parser::visitor::AskedFeatures;
use crate::parser::visitor::attribute_processing::is_harmless_in_core;

/// The number of a target of the package. Each target is a crate of its own.
pub(crate) type Target = usize;

/// The macros of the standard library that need no `use` and can stand in the place of an item.
const STANDARD: [&str; 4] = ["cfg_select", "compile_error", "include", "thread_local"];

/// Macros of the standard library that make a value or nothing. They are in most definitions.
const EXPRESSIONS: [&str; 41] = [
    "addr_of",
    "addr_of_mut",
    "assert",
    "assert_eq",
    "assert_ne",
    "asm",
    "cfg",
    "column",
    "compile_error",
    "concat",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "env",
    "eprint",
    "eprintln",
    "file",
    "format",
    "format_args",
    "global_asm",
    "include_bytes",
    "include_str",
    "is_x86_feature_detected",
    "line",
    "matches",
    "module_path",
    "offset_of",
    "option_env",
    "panic",
    "pin",
    "print",
    "println",
    "ready",
    "stringify",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// Whether the standard library has a macro of this name.
pub fn is_standard(name: &str) -> bool {
    STANDARD.contains(&name) || EXPRESSIONS.contains(&name)
}

/// A module, or a block in one, by its path below the root of the target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Module {
    pub(super) target: Target,
    pub(super) path: Vec<String>,
}

impl Module {
    pub(super) fn root(target: Target) -> Self {
        let path = Vec::new();
        Self { target, path }
    }

    /// No name in Rust looks like that of a block.
    pub(super) fn enter_block(&mut self, number: usize) {
        self.path.push(format!("{{{number}}}"));
    }

    fn is_block(&self) -> bool {
        self.path.last().is_some_and(|name| name.starts_with('{'))
    }

    pub(super) fn child(&self, name: &str) -> Self {
        let mut child = self.clone();
        child.path.push(plain(name).to_string());
        child
    }

    /// The module that `self` means here.
    fn nearest(&self) -> Self {
        let mut module = self.clone();
        while module.is_block() {
            module.path.pop();
        }
        module
    }
}

/// Who can see a name.
#[derive(Debug, Clone, Copy)]
enum Seen {
    Everywhere,
    /// Below the module with this many names in its path.
    Below(usize),
}

impl Seen {
    fn new(visibility: &VisibilityKind, home: &Module) -> Self {
        let depth = home.path.len();
        match visibility {
            VisibilityKind::Public => Self::Everywhere,
            VisibilityKind::Crate => Self::Below(0),
            VisibilityKind::Inherited => Self::Below(depth),
            VisibilityKind::Restricted(path) => {
                let mut around = home.nearest().path;
                for (index, name) in path.iter().enumerate() {
                    match plain(name) {
                        "crate" => around.clear(),
                        "self" => {}
                        "super" => {
                            around.pop();
                        }
                        name => {
                            // Edition 2015 has no `crate` in front.
                            if index == 0 {
                                around.clear();
                            }
                            around.push(name.to_string());
                        }
                    }
                }
                // rustc refuses a module that is not around this one.
                match home.path.starts_with(&around) {
                    true => Self::Below(around.len()),
                    false => Self::Below(depth),
                }
            }
        }
    }

    fn by(self, viewer: Viewer, home: &Module) -> bool {
        match self {
            Self::Everywhere => true,
            Self::Below(depth) => viewer.is_some_and(|viewer| {
                viewer.target == home.target && viewer.path.starts_with(&home.path[..depth])
            }),
        }
    }
}

/// Who asks for a name. `None` is another crate.
type Viewer<'a> = Option<&'a Module>;

/// The two together: what the result sees is what both see.
fn both(one: Viewer, other: &Module) -> Option<Module> {
    let one = one.filter(|one| one.target == other.target)?;
    let names = one.path.iter().zip(&other.path);
    let shared = names.take_while(|(one, other)| one == other).count();
    Some(Module {
        target: one.target,
        path: one.path[..shared].to_vec(),
    })
}

/// A leaf of a `use`, or an `extern crate`.
#[derive(Debug)]
pub(super) struct Import {
    /// The first name is `crate` for `$crate`, too. Then `home` is its crate.
    path: Vec<String>,
    home: Option<Home>,
    kind: Leaf,
    macro_use: Option<MacroUse>,
}

/// `#[macro_use] extern crate`: the macros of that crate that need no path in this one.
#[derive(Debug)]
enum MacroUse {
    All,
    Only(Vec<String>),
}

impl MacroUse {
    fn new(node: &ImportNode) -> Option<Self> {
        let mut attributes = node.attributes.iter();
        let attribute = attributes.find(|attribute| attribute.name == "macro_use")?;
        Some(match &attribute.args[..] {
            [] => Self::All,
            names => Self::Only(names.to_vec()),
        })
    }

    fn has(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(names) => names.iter().any(|only| plain(only) == name),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Leaf {
    Name,
    /// `use a::{self}` and `use a::{self as b}` bring only the module.
    OnlyModule,
    Glob,
    ExternCrate,
}

#[derive(Debug, Clone)]
struct Entry<T> {
    value: T,
    builds: Builds,
    seen: Seen,
    /// Whether nobody knows if it is there, or if something else has its name.
    is_open: bool,
}

/// A definition that is known in a module, and whether it is sure to be there.
#[derive(Debug, Clone)]
struct Macro {
    definition: Definition,
    is_sure: bool,
}

#[derive(Default)]
struct Contents {
    /// Whether the file is open that has the text of the module.
    is_read: bool,
    modules: HashMap<String, Vec<Entry<()>>>,
    /// Structs, enums, unions, type aliases and traits. They have their names where modules have theirs.
    types: HashMap<String, Vec<Entry<()>>>,
    macros: HashMap<String, Vec<Entry<Macro>>>,
    imports: BTreeMap<String, Vec<Entry<Arc<Import>>>>,
    globs: Vec<Entry<Arc<Import>>>,
    /// Those with `#[macro_use]`, in the order of the text.
    macro_uses: Vec<Entry<Arc<Import>>>,
    /// By what is left out of the module.
    hidden: Vec<Hides>,
    unread: HashSet<UnreadMacro>,
}

/// A name that becomes known.
pub(super) struct Named {
    module: Module,
    kind: NamedKind,
}

enum NamedKind {
    /// The module itself, whose text is there now.
    Root,
    Module(String, Entry<()>),
    Type(String, Entry<()>),
    Macro(String, Entry<Macro>),
    Import(String, Entry<Arc<Import>>),
    Hidden(Hides),
    Unread(UnreadMacro),
}

impl Named {
    /// `false` for a macro that may not be there.
    pub(super) fn is_sure(&self) -> bool {
        !matches!(&self.kind, NamedKind::Macro(_, entry) if !entry.value.is_sure || entry.is_open)
    }

    pub(super) fn root(module: Module) -> Self {
        let kind = NamedKind::Root;
        Self { module, kind }
    }

    /// The module of a `mod` that stands in `around`.
    pub(super) fn module(
        node: &ModuleNode,
        around: &Module,
        builds: Builds,
        is_open: bool,
    ) -> Self {
        let entry = Entry {
            value: (),
            builds,
            seen: Seen::new(&node.visibility, around),
            is_open,
        };
        Self {
            module: around.clone(),
            kind: NamedKind::Module(plain(&node.name).to_string(), entry),
        }
    }

    pub(super) fn type_item(
        named: &NamedType,
        module: &Module,
        around: Builds,
        is_sure: bool,
    ) -> Self {
        let entry = Entry {
            value: (),
            builds: named.builds.and(around),
            seen: Seen::new(&named.visibility, module),
            is_open: named.is_open || !is_sure,
        };
        Self {
            module: module.clone(),
            kind: NamedKind::Type(plain(&named.name).to_string(), entry),
        }
    }

    /// `#[macro_export]` puts a macro into the root of its crate, wherever it stands.
    pub(super) fn exported(
        target: Target,
        definition: &Definition,
        around: Builds,
        is_sure: bool,
    ) -> Self {
        let entry = Entry {
            value: Macro {
                definition: definition.clone(),
                is_sure: is_sure && definition.is_sure(),
            },
            builds: definition.builds().and(around),
            seen: Seen::Everywhere,
            is_open: false,
        };
        Self {
            module: Module::root(target),
            kind: NamedKind::Macro(definition.name().to_string(), entry),
        }
    }

    /// `macro name { .. }` is in its module like any other item.
    pub(super) fn macro_item(
        module: &Module,
        definition: &Definition,
        visibility: &VisibilityKind,
        around: Builds,
        is_sure: bool,
    ) -> Self {
        let entry = Entry {
            value: Macro {
                definition: definition.clone(),
                is_sure: is_sure && definition.is_sure(),
            },
            builds: definition.builds().and(around),
            seen: Seen::new(visibility, module),
            is_open: false,
        };
        Self {
            module: module.clone(),
            kind: NamedKind::Macro(definition.name().to_string(), entry),
        }
    }

    /// `home`: the crate that `$crate` means, if the path starts with it.
    pub(super) fn import(
        node: &ImportNode,
        home: Option<Home>,
        module: &Module,
        builds: Builds,
        is_open: bool,
    ) -> Self {
        let mut path = node.source_path.clone();
        if home.is_some() {
            // `crate`, or the name of the crate.
            path = Front::of(&path).1.to_vec();
            path[0] = "crate".to_string();
        }
        let kind = match node.kind {
            ImportKind::ExternCrate(_) => Leaf::ExternCrate,
            _ if node.is_glob => Leaf::Glob,
            _ if node.is_self_import => Leaf::OnlyModule,
            _ => Leaf::Name,
        };
        let import = Import {
            path,
            home,
            macro_use: MacroUse::new(node).filter(|_| kind == Leaf::ExternCrate),
            kind,
        };
        let entry = Entry {
            value: Arc::new(import),
            builds,
            seen: Seen::new(visibility_of(node), module),
            is_open,
        };
        Self {
            module: module.clone(),
            kind: NamedKind::Import(plain(&node.visible_name).to_string(), entry),
        }
    }

    /// A `use m;` that means a macro of the text above it.
    pub(super) fn import_from_text(
        node: &ImportNode,
        found: super::Found,
        module: &Module,
        builds: Builds,
        is_open: bool,
    ) -> Self {
        let entry = Entry {
            value: Macro {
                definition: found.definition.clone(),
                is_sure: found.is_sure && !is_open,
            },
            builds,
            seen: Seen::new(visibility_of(node), module),
            is_open: false,
        };
        Self {
            module: module.clone(),
            kind: NamedKind::Macro(plain(&node.visible_name).to_string(), entry),
        }
    }
}

impl Named {
    /// Something that is left out of `module`.
    pub(super) fn hidden(module: Module, hides: Hides) -> Self {
        let kind = NamedKind::Hidden(hides);
        Self { module, kind }
    }

    pub(super) fn unread(module: Module, by: UnreadMacro) -> Self {
        let kind = NamedKind::Unread(by);
        Self { module, kind }
    }
}

impl Contents {
    fn hides(&self, name: &str) -> bool {
        let is_it = |one: &Hides| matches!(one, Hides::Name(own) if plain(own) == name);
        self.hidden.iter().any(is_it)
    }

    fn hides_type(&self, name: &str) -> bool {
        let is_it = |one: &Hides| matches!(one, Hides::Type(own) if plain(own) == name);
        self.hidden.iter().any(is_it)
    }
}

/// What an [`Elsewhere::BehindUse`] says between its line and why that is.
const BRINGS: &str = " can bring a macro of this name: ";

/// The same of a line that may stand before a glob with a module.
const BRINGS_MODULE: &str = " can bring a module or type of this name: ";

/// A macro or module that only the build script could tell apart from another one.
fn by_script(package: &str) -> Elsewhere {
    Elsewhere::Unreadable {
        package: package.to_string(),
        error: "only its build script could say what has this name, and nobody knows what it says"
            .to_string(),
    }
}

fn visibility_of(node: &ImportNode) -> &VisibilityKind {
    match &node.kind {
        ImportKind::ExternCrate(visibility) | ImportKind::UseStatement(visibility) => visibility,
    }
}

/// `r#` does not make it another name.
pub(super) fn plain(name: &str) -> &str {
    name.trim_start_matches("r#")
}

/// A crate that a macro can come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Home {
    /// A target of the package that is parsed.
    Own(Target),
    /// The library of a package in [`Packages`].
    Package(Number),
}

/// Own targets have the numbers below this in the tokens of a macro.
const FIRST_PACKAGE: u32 = 1 << 31;

impl From<Home> for PackageIndex {
    fn from(home: Home) -> Self {
        Self(match home {
            Home::Own(target) => target as u32,
            Home::Package(number) => FIRST_PACKAGE + number,
        })
    }
}

impl From<PackageIndex> for Home {
    fn from(PackageIndex(index): PackageIndex) -> Self {
        match index.checked_sub(FIRST_PACKAGE) {
            Some(number) => Self::Package(number),
            None => Self::Own(index as Target),
        }
    }
}

/// How a name is used, which says what kind of macro it can mean.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum NameKind {
    /// `name!`
    #[default]
    Bang,
    /// In a `#[derive(..)]`. No `macro_rules!` is meant there.
    Derive,
    /// `#[name]`. As above.
    Attribute,
}

/// A function of a library of procedural macros, as others know it.
#[derive(Debug, Clone)]
pub(crate) struct Procedural {
    pub(crate) name: String,
    pub(crate) kind: NameKind,
    /// Of a derive: the attributes that it reads. They are no macros.
    pub(crate) helpers: Vec<String>,
}

/// What a path means.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Meant {
    Macro {
        definition: Definition,
        is_sure: bool,
        /// The crate that `$crate` in it means.
        home: Home,
    },
    BuiltIn(BuiltIn),
    /// Something that has no definition to expand.
    Elsewhere(Elsewhere),
}

impl Meant {
    /// What a definition means for someone who uses it in this way.
    pub(super) fn defined(
        definition: &Definition,
        is_sure: bool,
        home: Home,
        kind: NameKind,
    ) -> Self {
        if !definition.is_built_in() {
            return Self::Macro {
                definition: definition.clone(),
                is_sure,
                home,
            };
        }
        let name = definition.name();
        let known = match kind {
            NameKind::Bang => {
                let standard = || {
                    Self::Elsewhere(Elsewhere::StandardMacro {
                        package: "core".to_string(),
                        name: name.to_string(),
                    })
                };
                Some(BuiltIn::from_name(name).map_or_else(standard, Self::BuiltIn))
            }
            NameKind::Derive => BuiltinDerive::from_name(name)
                .map(|derive| Self::Elsewhere(Elsewhere::Derive(derive))),
            NameKind::Attribute => None,
        };
        known.unwrap_or_else(|| Self::Elsewhere(Elsewhere::Standard("core".to_string())))
    }
}

/// A macro of the compiler that this crate expands itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BuiltIn {
    Include,
    CfgSelect,
}

impl BuiltIn {
    /// `name`: that in the standard library, whatever the call says.
    pub(super) fn from_name(name: &str) -> Option<Self> {
        match name {
            "include" => Some(Self::Include),
            "cfg_select" => Some(Self::CfgSelect),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Elsewhere {
    /// In a package that comes with the compiler.
    Standard(String),
    /// A `name!` in such a package. A `use` can give it another name in the text.
    StandardMacro {
        package: String,
        name: String,
    },
    NotOnDisk(String),
    Procedural {
        package: String,
        name: String,
        /// See [`Procedural::helpers`].
        helpers: Vec<String>,
        /// See [`CallOutcome::ExpandedVersionGuess`].
        is_guess: bool,
        /// See [`Packages::is_compared`].
        is_compared: bool,
    },
    /// It is built into the compiler.
    Derive(BuiltinDerive),
    /// The package has no macro of this name.
    Missing(String),
    /// A `use` says the name and can bring a macro that nobody has read: see [`Names::before_prelude`]. `error` has the line.
    BehindUse {
        package: String,
        error: String,
    },
    /// It can be in this package, whose manifest or some file has an error.
    Unreadable {
        package: String,
        error: String,
    },
    /// The attribute `derive` of `core`, maybe under another name.
    DeriveList,
    /// This reading of a dependency leaves out what is in others.
    NotAsked,
}

impl Elsewhere {
    /// See [`MacroCall::is_compared`](crate::parser::nodes::MacroCall::is_compared).
    pub(super) fn is_compared(&self) -> bool {
        matches!(
            self,
            Self::Procedural {
                is_compared: true,
                is_guess: false,
                ..
            }
        )
    }
}

/// What is known about a name at some time.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Answer<T> {
    Found(T),
    /// It may still become known.
    Unknown,
    /// These have to be read first.
    Needs(Vec<Needed>),
}

/// A macro path at one place.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Question {
    pub(super) module: Module,
    pub(super) path: Vec<String>,
    /// The crate that `$crate` means, if the path starts with it.
    pub(super) home: Option<Home>,
    pub(super) builds: Builds,
    pub(super) kind: NameKind,
}

/// A package by the name that it has in the text.
struct Dependency {
    /// Its own name.
    package: String,
    spec: DependencySpec,
    asked: AskedFeatures,
    is_renamed: bool,
    there: Builds,
    /// Without tests, and in them.
    found: [OnceLock<Result<Number, Elsewhere>>; 2],
}

/// The names in all modules of the package, by target.
pub(crate) struct Names {
    package: String,
    version_of_package: String,
    folder: PathBuf,
    as_dependency: Option<AsDependency>,
    targets: Vec<HashMap<Vec<String>, Contents>>,
    library: Option<(String, Target)>,
    /// Whether each target is the library or a program.
    are_products: Vec<bool>,
    /// Whether names lead to other packages. Not while a dependency is read by itself.
    asks_others: bool,
    /// Of a dependency: the calls that are not expanded, since their macro is of another package or not known.
    /// With their arguments.
    outside: Vec<(Question, String)>,
    /// The names that these can make.
    made_outside: OnceLock<HashSet<String>>,
    /// Of a dependency: all definitions, by name.
    definitions: HashMap<String, Vec<Definition>>,
    /// The functions of a library of procedural macros, with [`Procedural::helpers`].
    procedural: HashMap<(String, NameKind), Vec<String>>,
    /// Why a file of a dependency was not read, for the first of them.
    error: Option<String>,
    dependencies: BTreeMap<String, Dependency>,
    /// The names that a definition or a `use` gives to something that can be a macro, in any module. Another
    /// one can only come from another package.
    macro_names: HashSet<String>,
    /// Whether a `use name::*` can lead to another package.
    leads_outside: bool,
    /// Whether some file was not read to its end.
    has_unread_rest: bool,
    /// In edition 2015 the path of a `use` starts at the root. By target.
    uses_start_at_root: Vec<bool>,
    /// Grows with each name.
    pub(super) version: usize,
}

/// The features that `package` asks for of the dependency that it calls `name`.
pub(super) fn asked_of(package: &CrateContext, name: &str, spec: &DependencySpec) -> AskedFeatures {
    let passed_on = package.cfg.passed_on(&package.features, name);
    let features = spec.features().unwrap_or_default().iter().cloned();
    AskedFeatures::These {
        names: features.chain(passed_on.map(str::to_string)).collect(),
        default: spec.has_default_features() != Some(false),
    }
}

impl Names {
    pub(super) fn new(package: &CrateContext, as_dependency: Option<AsDependency>) -> Self {
        let mut targets = package.targets.iter();
        let is_library = |kind: &TargetKind| matches!(kind, TargetKind::Lib);
        let library = targets.position(|target| is_library(&target.kind));
        let library = library.map(|index| (package.targets[index].name.replace('-', "_"), index));
        let normal = package.dependencies.inner_map().iter();
        // Those for tests are not there when others use the package.
        let dev = package.dev_dependencies.inner_map().iter();
        let dev = dev.filter(|_| as_dependency.is_none());
        let mut dependencies: BTreeMap<String, Dependency> = BTreeMap::new();
        for (name, spec) in normal.chain(dev) {
            let there = package.builds_with(name);
            let more = asked_of(package, name, spec);
            match dependencies.entry(name.replace('-', "_")) {
                // The same package for tests, too
                Place::Occupied(mut known) => {
                    let own = &mut known.get_mut().there;
                    own.normal |= there.normal;
                    own.test |= there.test;
                    if let AskedFeatures::These { names, default } = &mut known.get_mut().asked
                        && let AskedFeatures::These {
                            names: more,
                            default: has_default,
                        } = more
                    {
                        names.extend(more);
                        *default |= has_default;
                    }
                }
                Place::Vacant(place) => {
                    place.insert(Dependency {
                        package: spec.package().unwrap_or(name).to_string(),
                        spec: spec.clone(),
                        asked: more,
                        is_renamed: spec.package().is_some(),
                        there,
                        found: Default::default(),
                    });
                }
            }
        }
        let asks_others = as_dependency
            .as_ref()
            .is_none_or(|this| this.expands_others);
        let editions = package.targets.iter().map(|target| target.edition);
        Self {
            package: package.name.clone(),
            version_of_package: package.version.clone(),
            folder: package.root_path.clone(),
            as_dependency,
            targets: package.targets.iter().map(|_| HashMap::new()).collect(),
            are_products: (package.targets.iter())
                .map(|target| target.kind.is_product())
                .collect(),
            library,
            asks_others,
            outside: Vec::new(),
            made_outside: OnceLock::new(),
            definitions: HashMap::new(),
            procedural: HashMap::new(),
            error: None,
            dependencies,
            macro_names: HashSet::new(),
            leads_outside: false,
            has_unread_rest: false,
            uses_start_at_root: editions
                .map(|edition| edition == cargo_toml::Edition::E2015)
                .collect(),
            version: 0,
        }
    }

    pub(super) fn add(&mut self, named: Named) {
        let Named { module, kind } = named;
        let path = module.path.clone();
        let contents = self.targets[module.target].entry(module.path).or_default();
        match kind {
            NamedKind::Root => contents.is_read = true,
            NamedKind::Hidden(hides) => {
                if let Hides::Name(name) = &hides {
                    self.macro_names.insert(plain(name).to_string());
                }
                contents.hidden.push(hides);
            }
            NamedKind::Unread(by) => {
                // No name becomes known, so nobody who waits has to look again.
                contents.unread.insert(by);
                return;
            }
            NamedKind::Module(name, entry) => {
                contents
                    .modules
                    .entry(name.clone())
                    .or_default()
                    .push(entry);
                let module = Module {
                    target: module.target,
                    path,
                };
                let child = module.child(&name);
                self.targets[child.target].entry(child.path).or_default();
            }
            NamedKind::Type(name, entry) => contents.types.entry(name).or_default().push(entry),
            NamedKind::Macro(name, entry) => {
                self.macro_names.insert(name.clone());
                contents.macros.entry(name).or_default().push(entry);
            }
            NamedKind::Import(_, entry) if entry.value.kind == Leaf::Glob => {
                let first = entry.value.path.first().map(|first| plain(first));
                let is_here = matches!(first, Some("crate" | DOLLAR_CRATE | "self" | "super"));
                self.leads_outside |= !is_here || entry.value.home.is_some();
                contents.globs.push(entry);
            }
            NamedKind::Import(name, entry) => {
                if entry.value.kind == Leaf::Name {
                    self.macro_names.insert(name.clone());
                }
                if entry.value.macro_use.is_some() {
                    contents.macro_uses.push(entry.clone());
                }
                contents.imports.entry(name).or_default().push(entry);
            }
        }
        self.version += 1;
    }

    pub(super) fn add_procedural(&mut self, procedural: Procedural) {
        let name = plain(&procedural.name).to_string();
        self.macro_names.insert(name.clone());
        let helpers = procedural.helpers;
        self.procedural.insert((name, procedural.kind), helpers);
    }

    pub(super) fn note_unread_rest(&mut self) {
        self.has_unread_rest = true;
    }

    pub(crate) fn note_error(&mut self, error: String) {
        self.error = Some(error);
    }

    pub(super) fn package_of_text(&self) -> &str {
        &self.package
    }

    pub(super) fn error(&self) -> Option<&String> {
        self.error.as_ref()
    }

    pub(super) fn add_all(&mut self, names: Vec<Named>, definitions: &[Definition]) {
        for name in names {
            self.add(name);
        }
        for definition in definitions {
            self.add_definition(definition);
        }
    }

    pub(super) fn add_definition(&mut self, definition: &Definition) {
        if self.as_dependency.is_some() {
            let known = self.definitions.entry(definition.name().to_string());
            known.or_default().push(definition.clone());
        }
    }

    pub(super) fn add_outside(&mut self, calls: Vec<(Question, String)>) {
        self.outside.extend(calls);
    }

    /// Whether a call of this macro can make a module, a macro or a `use`, whatever its argument is. `true` if
    /// that is not known.
    pub(super) fn can_declare(&self, definition: &Definition) -> bool {
        let read = || {
            let reached = self.reached(definition);
            reached.iter().any(|one| {
                words(one.text()).any(|word| match word.is_called() {
                    true => {
                        !self.definitions.contains_key(word.text)
                            && !EXPRESSIONS.contains(&word.text)
                    }
                    false => word.declares(),
                })
            })
        };
        *definition.declares().get_or_init(read)
    }

    /// This macro and all that it can call here. A name in it counts without a `!` too, since it can be passed on
    /// to a macro that calls it.
    fn reached(&self, definition: &Definition) -> Vec<Definition> {
        let mut reached = vec![definition.clone()];
        let mut next = 0;
        while let Some(definition) = reached.get(next).cloned() {
            for other in self.mentioned(definition.text()) {
                if !reached.contains(other) {
                    reached.push(other.clone());
                }
            }
            next += 1;
        }
        reached
    }

    fn mentioned<'a>(&'a self, text: &'a str) -> impl Iterator<Item = &'a Definition> {
        words(text).flat_map(|word| self.definitions.get(word.text).into_iter().flatten())
    }

    /// The words in all macros that a call of this one reaches. `None` if it can make no name.
    pub(super) fn words_to_declare(&self, definition: &Definition) -> Option<Vec<String>> {
        let reached = self
            .can_declare(definition)
            .then(|| self.reached(definition))?;
        let texts = reached.iter().flat_map(|one| words(one.text()));
        Some(texts.map(|word| word.text.to_string()).collect())
    }

    /// Whether a macro can make a module, a macro or a `use` from this argument, if it can not do that by itself.
    pub(super) fn has_declaration(&self, argument: &str) -> bool {
        words(argument).any(|word| word.declares())
            || self.mentioned(argument).any(|one| self.can_declare(one))
    }

    /// From now on names lead to other packages too.
    pub(super) fn open(&mut self) {
        self.asks_others = true;
    }

    /// Whether a macro of another package that is called here can make something of this name.
    pub(super) fn others_can_make(&self, packages: &Packages, name: &str) -> Answer<bool> {
        if let Some(made) = self.made_outside.get() {
            return Answer::Found(made.contains(name));
        }
        let trail = Trail {
            lines: Vec::new(),
            is_shallow: true,
            at_root: false,
            kind: NameKind::Bang,
        };
        let (mut made, mut needs) = (HashSet::new(), Vec::new());
        let mut read: Vec<(Definition, bool)> = Vec::new();
        for (call, argument) in &self.outside {
            let who = (call.module.target, call.builds.shown());
            let mut search = Search::new(self, packages, who, &trail);
            let start = Start {
                module: &call.module,
                home: call.home,
                is_use: false,
            };
            let found = search.called(start, &call.path);
            match search.answer(found) {
                Answer::Found(Meant::Macro {
                    definition, home, ..
                }) => {
                    let known = read.iter().find(|(one, _)| *one == definition);
                    let can_declare = known.map(|(_, can_declare)| *can_declare);
                    let can_declare = can_declare.unwrap_or_else(|| {
                        let words = match home {
                            Home::Own(_) => self.words_to_declare(&definition),
                            Home::Package(number) => packages.words_to_declare(number, &definition),
                        };
                        let can_declare = words.is_some();
                        made.extend(words.into_iter().flatten());
                        read.push((definition, can_declare));
                        can_declare
                    });
                    // The name can be in the macro, in one that it reaches, or in the argument.
                    match can_declare {
                        true => made.extend(words(argument).map(|word| word.text.to_string())),
                        false => made.extend(declarations(argument).map(str::to_string)),
                    }
                    for passed_on in self.mentioned(argument) {
                        let words = self.words_to_declare(passed_on);
                        made.extend(words.into_iter().flatten());
                    }
                }
                Answer::Found(Meant::BuiltIn(_) | Meant::Elsewhere(_)) | Answer::Unknown => {}
                Answer::Needs(more) => needs.extend(more),
            }
        }
        match needs.is_empty() {
            true => Answer::Found(self.made_outside.get_or_init(|| made).contains(name)),
            false => Answer::Needs(needs),
        }
    }

    pub(super) fn is_2015(&self, target: Target) -> bool {
        self.uses_start_at_root[target]
    }

    /// The crate of this target, as others know it.
    pub(super) fn home(&self, target: Target) -> Home {
        match &self.as_dependency {
            Some(dependency) => Home::Package(dependency.number),
            None => Home::Own(target),
        }
    }

    /// The name of another crate than the one that asks. A target sees no other one of its package than the library.
    pub(super) fn crate_name(&self, home: Home, packages: &Packages) -> String {
        let name = match home {
            Home::Own(_) => self.library.as_ref().map(|(name, _)| name.clone()),
            Home::Package(number) => self.package_name(number, packages),
        };
        name.expect("only a library gives macros to others")
    }

    /// By which name the code here can call this package. If the name of its library means another package here, or could,
    /// that is its [unique name](Packages::unique_name).
    fn package_name(&self, number: Number, packages: &Packages) -> Option<String> {
        let library = packages.library(number)?;
        let folder = packages.folder(number);
        let is_meant = |dependency: &Dependency| match self.way_to(dependency, packages, AS_LIBRARY)
        {
            Way::Package(found, _) => Some(packages.folder(found) == folder),
            Way::Closed(Elsewhere::NotAsked) => None,
            _ => Some(false),
        };
        if let Some(dependency) = self.dependencies.get(&library) {
            return match is_meant(dependency) {
                Some(false) => packages.unique_name(number),
                _ => Some(library),
            };
        }
        if !packages.has_other_versions(number) {
            return Some(library);
        }
        let mut renamed = self.dependencies.iter().filter(|(_, own)| own.is_renamed);
        let renamed = renamed.find(|(_, own)| {
            own.package.replace('-', "_") == library && is_meant(own) == Some(true)
        });
        match renamed {
            Some((name, _)) => Some(name.clone()),
            None => packages.unique_name(number),
        }
    }

    /// What is meant, as far as the names are known.
    pub(super) fn find(&self, packages: &Packages, question: &Question) -> Answer<Meant> {
        let who = (question.module.target, question.builds.shown());
        let start = Start {
            module: &question.module,
            home: question.home,
            is_use: false,
        };
        if question.kind != NameKind::Bang {
            let mut trail = Trail::of(question);
            trail.at_root = true;
            let mut search = Search::new(self, packages, who, &trail);
            let found = search.called(start, &question.path);
            match search.sure(found) {
                Answer::Unknown => {}
                answer => return answer,
            }
        }
        let mut search = Search::new(self, packages, who, &Trail::of(question));
        let found = search.called(start, &question.path);
        let found = search.if_sure(found);
        match (search.missing.take(), &question.path[..]) {
            (Some(why), [name]) if found.is_none() => {
                let behind = search.behind_use_around(plain(name), &question.module);
                search.answer(Some(Meant::Elsewhere(behind.unwrap_or(why))))
            }
            (Some(why), _) if found.is_none() => search.answer(Some(Meant::Elsewhere(why))),
            _ => search.answer(found),
        }
    }

    /// Why a name alone may not be that of the prelude, if no macro of this name is found. Two things go before the prelude
    /// without a word, and may bring a macro that nobody has read:
    /// - a `use` that says the name, in the module or in a block around: [`Search::behind_use`],
    /// - a `#[macro_use] extern crate`.
    ///
    /// Nothing else can: if the inner meaning of a name is not the outer one, rustc refuses it (E0659) where a glob brings the
    /// inner one (`AmbiguityKind::GlobVsOuter`), where a macro makes it (`MoreExpandedVsOuter`), and where one of them is a
    /// built-in attribute such as `inline` (`BuiltinAttr`). That is `maybe_push_ambiguity` in rustc_resolve/src/ident.rs. A `use`
    /// in the text is none of these, whatever makes the macro that it leads to.
    pub(super) fn before_prelude(
        &self,
        packages: &Packages,
        question: &Question,
    ) -> Option<Elsewhere> {
        let [name] = &question.path[..] else {
            return None;
        };
        let who = (question.module.target, question.builds.shown());
        let mut search = Search::new(self, packages, who, &Trail::of(question));
        let why = search.behind_use_around(plain(name), &question.module);
        why.or_else(|| {
            search.macro_of_extern_crate(plain(name), &question.module);
            search.before_prelude
        })
    }

    /// For a block in a function, whose imports are not among the names here: why a `use` of this path in it may bring a macro
    /// that nobody has read, if none is found there. See [`Self::before_prelude`].
    pub(super) fn behind_path(
        &self,
        packages: &Packages,
        question: &Question,
    ) -> Option<Elsewhere> {
        let who = (question.module.target, question.builds.shown());
        let mut search = Search::new(self, packages, who, &Trail::of(question));
        let start = Start {
            module: &question.module,
            home: question.home,
            is_use: false,
        };
        search.behind_path(start, &question.path, &mut Vec::new())
    }

    /// Whether the last answer for a name of the prelude was too early: a `use` below the call, or in a file that came later,
    /// counts for it too.
    pub(super) fn is_behind_use(
        &self,
        packages: &Packages,
        question: &Question,
    ) -> Option<Elsewhere> {
        let [name] = &question.path[..] else {
            return None;
        };
        let why = (is_standard(plain(name))).then(|| self.before_prelude(packages, question))?;
        why.filter(|why| matches!(why, Elsewhere::BehindUse { .. }))
    }

    /// Why something in this package may be made by what nobody reads.
    fn can_be_made(&self, packages: &Packages, builds: Builds) -> Option<Elsewhere> {
        if let Some(reader) = &self.as_dependency {
            return packages.can_be_made(reader.number);
        }
        if self.has_open_module() {
            return Some(by_script(&self.package));
        }
        let mut dependencies = self.dependencies.values().filter(|own| {
            let Builds { normal, test } = own.there;
            (builds.normal && normal) || (builds.test && test) || !builds.has_any()
        });
        dependencies.find_map(|own| match self.way_to(own, packages, builds) {
            Way::Package(number, _) => packages.can_be_made(number),
            Way::Module(_) | Way::Type | Way::Closed(Elsewhere::Standard(_)) => None,
            // The build does not have it: it is optional, or for another system.
            Way::Closed(Elsewhere::NotOnDisk(_)) if packages.build().has_all => None,
            Way::Closed(why) => Some(why),
        })
    }

    /// Whether only the build script could say which names some module has.
    pub(super) fn has_open_module(&self) -> bool {
        let mut modules = self.targets.iter().flat_map(HashMap::values);
        modules.any(|contents| contents.hidden.contains(&Hides::Any))
    }

    /// Of a package that is read: why it may give others more macros than are known. Those that a macro of its own or of a
    /// dependency makes are looked for by their name. Only what a procedural macro makes cannot be known, and a library of
    /// those gives nothing else.
    pub(super) fn can_have_more(&self) -> Option<&str> {
        let mut dependencies = self.dependencies.iter();
        let dependency = dependencies.find(|(_, own)| own.there.normal);
        match self.procedural.is_empty() {
            true => dependency.map(|(name, _)| &**name),
            false => None,
        }
    }

    /// What is meant if nothing more becomes known: a name of the standard library, or one that can come from
    /// a package that is not on disk.
    pub(super) fn fallback(&self, packages: &Packages, question: &Question) -> Option<Meant> {
        if let [name] = &question.path[..]
            && question.kind == NameKind::Bang
            && is_standard(plain(name))
        {
            if let Some(other) = self.before_prelude(packages, question) {
                return Some(Meant::Elsewhere(other));
            }
            return Some(match BuiltIn::from_name(plain(name)) {
                Some(built_in) => Meant::BuiltIn(built_in),
                None => Meant::Elsewhere(Elsewhere::StandardMacro {
                    package: "std".to_string(),
                    name: plain(name).to_string(),
                }),
            });
        }
        let who = (question.module.target, question.builds.shown());
        let mut search = Search::new(self, packages, who, &Trail::of(question));
        let start = Start {
            module: &question.module,
            home: question.home,
            is_use: false,
        };
        search.called(start, &question.path);
        let why = search.before_prelude.or(search.not_read);
        let why = why.or_else(|| match question.kind {
            // Whoever waits for a `name!` would go on too early.
            NameKind::Bang => None,
            NameKind::Derive | NameKind::Attribute => self.before_prelude(packages, question),
        });
        why.map(Meant::Elsewhere)
    }

    /// The built-in derive that a name in a `#[derive(..)]` means, or what else it is.
    ///
    /// A name that is found nowhere is that of the prelude, but for [`Self::before_prelude`].
    pub(super) fn derive(
        &self,
        packages: &Packages,
        question: &Question,
    ) -> Result<BuiltinDerive, Elsewhere> {
        if let Some(other) = self.hides_derive(packages, question) {
            return Err(other);
        }
        let in_prelude = || match &question.path[..] {
            [name] => BuiltinDerive::from_name(plain(name))
                .filter(|_| self.before_prelude(packages, question).is_none()),
            _ => None,
        };
        match self.find(packages, question) {
            Answer::Found(Meant::Elsewhere(Elsewhere::Derive(derive))) => Ok(derive),
            Answer::Found(Meant::Elsewhere(elsewhere)) => Err(elsewhere),
            Answer::Found(Meant::Macro { .. } | Meant::BuiltIn(_)) => {
                unreachable!("no `name!` is a derive")
            }
            Answer::Unknown | Answer::Needs(_) => {
                in_prelude().ok_or_else(|| match self.fallback(packages, question) {
                    Some(Meant::Elsewhere(elsewhere)) => elsewhere,
                    _ => Elsewhere::NotAsked,
                })
            }
        }
    }

    /// What `derive` itself means at the place of this derive, if that is not the one of `core`. It is a macro of the prelude
    /// like any other, and none of the built-in attributes that rustc keeps free.
    fn hides_derive(&self, packages: &Packages, question: &Question) -> Option<Elsewhere> {
        let question = Question {
            path: vec!["derive".to_string()],
            home: None,
            kind: NameKind::Attribute,
            ..question.clone()
        };
        match self.find(packages, &question) {
            // `use core::prelude::v1::derive;`, and `core` itself, which defines it.
            Answer::Found(Meant::Elsewhere(Elsewhere::DeriveList | Elsewhere::Standard(_))) => None,
            Answer::Found(Meant::Elsewhere(other)) => Some(other),
            Answer::Found(Meant::Macro { .. } | Meant::BuiltIn(_)) => {
                unreachable!("no `name!` is an attribute")
            }
            Answer::Unknown | Answer::Needs(_) => self.before_prelude(packages, &question),
        }
    }

    /// The macro that others find at `path::name`.
    pub(super) fn macro_from_outside(
        &self,
        packages: &Packages,
        path: &[String],
        name: &str,
        trail: &Trail,
    ) -> Answer<Meant> {
        let mut search = Search::new(self, packages, (0, AS_LIBRARY), trail);
        let found = match search.from_outside(path) {
            Some(Way::Module(module)) => search.macro_in(&module, name, None),
            Some(Way::Package(number, path)) => search.macro_of(number, &path, name),
            Some(Way::Closed(elsewhere)) => Some(Meant::Elsewhere(elsewhere)),
            Some(Way::Type) | None => None,
        };
        if trail.at_root {
            return search.sure(found);
        }
        let found = search.if_sure(found);
        let is_open = |found: &Meant| matches!(found, Meant::Elsewhere(Elsewhere::NotAsked));
        search.answer(found.filter(|found| !is_open(found)))
    }

    /// The module that others find at `path`.
    pub(super) fn module_from_outside(
        &self,
        packages: &Packages,
        path: &[String],
        trail: &Trail,
    ) -> Answer<Way> {
        let mut search = Search::new(self, packages, (0, AS_LIBRARY), trail);
        let found = search.from_outside(path);
        let found = found.filter(|_| !search.has_doubt);
        let found = match search.is_open {
            true => found.map(|_| Way::Closed(by_script(&self.package))),
            false => found,
        };
        let found = found.map(|way| match (way, self.home(0)) {
            (Way::Module(module), Home::Package(number)) => Way::Package(number, module.path),
            (way, _) => way,
        });
        search.answer(found.filter(|way| !matches!(way, Way::Closed(Elsewhere::NotAsked))))
    }

    /// The packages that a name here was found to lead to.
    pub(super) fn found_packages(&self) -> impl Iterator<Item = Number> {
        let dependencies = self.dependencies.values();
        let found = dependencies.flat_map(|dependency| &dependency.found);
        found.filter_map(|found| found.get()?.as_ref().ok().copied())
    }

    /// The package that a name in the text means, for something that these builds have.
    fn way_to(&self, dependency: &Dependency, packages: &Packages, builds: Builds) -> Way {
        if !self.asks_others {
            return Way::Closed(Elsewhere::NotAsked);
        }
        let in_tests = builds.test && !builds.normal;
        let found = dependency.found[in_tests as usize].get_or_init(|| {
            let dependent = Dependent {
                name: &self.package,
                version: &self.version_of_package,
                folder: &self.folder,
            };
            let Dependency { package, spec, .. } = dependency;
            let part = packages.part(self.as_dependency.as_ref(), &self.folder, in_tests);
            packages.find(package, spec, &dependency.asked, (&dependent, part))
        });
        match found {
            Ok(number) => Way::Package(*number, Vec::new()),
            Err(why) => Way::Closed(why.clone()),
        }
    }
}

/// Who uses a library has it without its tests, also in the tests of its package.
const AS_LIBRARY: Builds = Builds {
    normal: true,
    test: false,
};

/// Where a path starts.
#[derive(Clone, Copy)]
struct Start<'a> {
    module: &'a Module,
    home: Option<Home>,
    is_use: bool,
}

/// What the names before the last one of a path mean.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Way {
    Module(Module),
    /// A module of another package, by the names from its root. It may not exist.
    Package(Number, Vec<String>),
    /// A type or trait, or a variant of an enum. No macro is in it.
    Type,
    Closed(Elsewhere),
}

/// What a `use` that says a name does to the globs beside it, if it brings nothing to the one who asks.
enum BeforeGlobs {
    /// It has the name for something of the same namespace, so no glob brings that.
    Stops,
    /// Nobody knows.
    Perhaps(Elsewhere),
}

/// Each way to call a macro. They share one namespace.
const KINDS: [NameKind; 3] = [NameKind::Bang, NameKind::Derive, NameKind::Attribute];

/// A `use` line, by its address, that is followed for a name.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Line {
    import: *const Import,
    name: String,
    is_macro: bool,
    /// Who has to see what a glob gives.
    viewer: Option<Module>,
}

/// A search for one path. Each `use` line is followed once for each name, so that lines that lead to each
/// other end. This holds across packages too: only a `use` line leads from one to the next.
struct Search<'a> {
    names: &'a Names,
    packages: &'a Packages,
    /// The target that asks, and for which builds.
    target: Target,
    builds: Builds,
    /// With [`Self::has_doubt`] for it.
    known: HashMap<Line, (Option<Meaning>, bool)>,
    trail: Trail,
    needs: Vec<Needed>,
    /// Why a package that a path names does not give the macro.
    missing: Option<Elsewhere>,
    /// Why a package that can have the name was not read.
    not_read: Option<Elsewhere>,
    /// See [`Names::before_prelude`].
    before_prelude: Option<Elsewhere>,
    /// Whether [`Self::behind_use`] has an answer for the name that is called.
    is_behind: bool,
    /// Of a search with [`Trail::at_root`]: a place that comes first could have the name, and is not read.
    has_doubt: bool,
    /// Whether something on the way is an [`Entry::is_open`].
    is_open: bool,
    /// Whether [`Self::behind_use`] is not worked out, but taken for so wherever a `use` says the name. For a search that is
    /// made to answer that.
    takes_for_hidden: bool,
    /// Whether a module on the way is in a file that is not open yet.
    passed_unread: bool,
    /// Whether that is why nobody knows if a `use` stops the globs beside it. Then there is no answer yet.
    is_too_early: bool,
    /// Whether the search is only for what a `use` leads to, see [`Self::macro_before_globs`]. It is asked for each kind.
    is_for_import: bool,
}

#[derive(Clone)]
enum Meaning {
    Macro(Meant),
    Way(Way),
}

impl<'a> Search<'a> {
    fn new(
        names: &'a Names,
        packages: &'a Packages,
        (target, builds): (Target, Builds),
        trail: &Trail,
    ) -> Self {
        Self {
            names,
            packages,
            target,
            builds,
            known: HashMap::new(),
            trail: Trail {
                lines: trail.lines.clone(),
                is_shallow: trail.is_shallow,
                at_root: trail.at_root,
                kind: trail.kind,
            },
            needs: Vec::new(),
            missing: None,
            not_read: None,
            before_prelude: None,
            is_behind: false,
            has_doubt: false,
            is_open: false,
            takes_for_hidden: false,
            passed_unread: false,
            is_too_early: false,
            is_for_import: false,
        }
    }

    /// `found`, if nothing on the way can lead elsewhere.
    fn if_sure(&self, found: Option<Meant>) -> Option<Meant> {
        match found {
            Some(Meant::Macro {
                definition, home, ..
            }) if self.is_open => Some(Meant::Macro {
                definition,
                is_sure: false,
                home,
            }),
            Some(Meant::BuiltIn(_) | Meant::Elsewhere(_)) if self.is_open => {
                Some(Meant::Elsewhere(by_script(&self.names.package)))
            }
            found => found,
        }
    }

    /// Something that has to be read can change what is found, so it comes first.
    fn answer<T>(self, found: Option<T>) -> Answer<T> {
        match found {
            _ if !self.needs.is_empty() => Answer::Needs(self.needs),
            _ if self.is_too_early => Answer::Unknown,
            Some(found) => Answer::Found(found),
            None => Answer::Unknown,
        }
    }

    /// The answer of a search with [`Trail::at_root`]: a procedural macro that no other place can hide.
    fn sure(self, found: Option<Meant>) -> Answer<Meant> {
        let is_sure = !self.has_doubt && !self.is_open;
        let is_procedural =
            |found: &Meant| matches!(found, Meant::Elsewhere(Elsewhere::Procedural { .. }));
        self.answer(found.filter(|found| is_sure && is_procedural(found)))
    }

    /// Notes that a place could have the name, if these are not all names of the package.
    fn doubt(&mut self) {
        let reader = self.names.as_dependency.as_ref();
        self.has_doubt |= reader.is_some_and(|reader| reader.only_root);
    }

    fn take<T>(&mut self, answer: Answer<T>) -> Option<T> {
        match answer {
            Answer::Found(found) => Some(found),
            Answer::Unknown => {
                self.has_doubt |= self.trail.at_root;
                None
            }
            // What waits for this package, and so for this answer, cannot be read before it.
            Answer::Needs(needs) => {
                let reader = self.names.as_dependency.as_ref();
                let waits =
                    |number: &Number| reader.is_some_and(|reader| reader.above.contains(number));
                let needs = needs.into_iter().filter(|(number, _)| !waits(number));
                self.needs.extend(needs);
                None
            }
        }
    }

    fn macro_of(&mut self, number: Number, path: &[String], name: &str) -> Option<Meant> {
        let answer = self.packages.macro_in(number, path, name, &self.trail);
        let mut found = self.take(answer);
        if let Some(Meant::Elsewhere(Elsewhere::Procedural { is_guess, .. })) = &mut found {
            *is_guess |= self.packages.is_guess(number);
        }
        found
    }

    fn contents(&self, module: &Module) -> Option<&'a Contents> {
        self.names.targets[module.target].get(&module.path)
    }

    /// The same for a module in which a name is looked up.
    fn enter(&mut self, module: &Module) -> Option<&'a Contents> {
        let contents = self.contents(module);
        self.passed_unread |= !module.is_block() && contents.is_some_and(|own| !own.is_read);
        if contents.is_none() {
            self.doubt();
        }
        contents
    }

    fn has<T>(&self, entry: &Entry<T>, target: Target) -> bool {
        entry.builds.has_all_of(match target == self.target {
            true => self.builds,
            false => AS_LIBRARY,
        })
    }

    fn is_there<T>(&self, entry: &Entry<T>, viewer: Viewer, home: &Module) -> bool {
        self.has(entry, home.target) && entry.seen.by(viewer, home)
    }

    /// The macro at the end of a path.
    fn called(&mut self, start: Start, path: &[String]) -> Option<Meant> {
        let (begin, path) = self.begin(start, path);
        let (name, way) = path.split_last()?;
        let name = plain(name);
        if !way.is_empty() {
            return match self.way_from(start, begin, way)? {
                Way::Module(module) => self.macro_in(&module, name, Some(start.module)),
                Way::Package(number, path) => {
                    let found = self.macro_of(number, &path, name);
                    if found.is_none() {
                        self.missing = Some(self.packages.why_missing(number));
                    }
                    found
                }
                Way::Type => None,
                Way::Closed(Elsewhere::Standard(_)) if self.trail.kind == NameKind::Derive => {
                    let derive = BuiltinDerive::from_name(name)?;
                    Some(Meant::Elsewhere(Elsewhere::Derive(derive)))
                }
                Way::Closed(Elsewhere::Standard(package)) if self.trail.kind == NameKind::Bang => {
                    Some(match BuiltIn::from_name(name) {
                        Some(built_in) => Meant::BuiltIn(built_in),
                        None => Meant::Elsewhere(Elsewhere::StandardMacro {
                            package,
                            name: name.to_string(),
                        }),
                    })
                }
                Way::Closed(Elsewhere::Standard(_)) if name == "derive" => {
                    Some(Meant::Elsewhere(Elsewhere::DeriveList))
                }
                // Another one could pass for one that makes nothing
                Way::Closed(Elsewhere::Standard(_)) if !is_harmless_in_core(name) => {
                    Some(Meant::Elsewhere(Elsewhere::NotAsked))
                }
                Way::Closed(elsewhere) => Some(Meant::Elsewhere(elsewhere)),
            };
        }
        let mut module = match begin {
            Begin::Root | Begin::RootAndPackages => Module::root(start.module.target),
            Begin::Scope => start.module.clone(),
            // A package is no macro.
            Begin::Packages | Begin::Crate => return None,
        };
        // Of a block further in
        let mut behind = None;
        loop {
            let found = self.macro_in(&module, name, Some(start.module));
            if found.is_some() {
                return behind.map(Meant::Elsewhere).or(found);
            }
            behind = behind.or_else(|| self.behind_use(&module, name));
            self.is_behind |= behind.is_some();
            if begin != Begin::Scope {
                return None;
            }
            if !module.is_block() {
                let found = self.macro_of_extern_crate(name, start.module);
                return found.map(|found| behind.map_or(found, Meant::Elsewhere));
            }
            module.path.pop();
        }
    }

    /// The same as [`Self::behind_use`], for the module and for the blocks around the name.
    fn behind_use_around(&mut self, name: &str, viewer: &Module) -> Option<Elsewhere> {
        let mut module = viewer.clone();
        loop {
            let why = self.behind_use(&module, name);
            if why.is_some() || !module.is_block() {
                return why;
            }
            module.path.pop();
        }
    }

    /// Of a module in which no macro of this name is found: why a `use` in it that says the name may bring one all the same. In
    /// Rust such a `use` goes before a glob, before what is further out, and before the prelude. A type of this name is no
    /// answer: a macro can stand beside it.
    fn behind_use(&mut self, module: &Module, name: &str) -> Option<Elsewhere> {
        self.behind_lines(module, name, &mut Vec::new())
    }

    /// Who may see a line is not asked: also one that nobody else sees goes before the globs of its module.
    fn behind_lines(
        &mut self,
        module: &Module,
        name: &str,
        seen: &mut Vec<(Module, String)>,
    ) -> Option<Elsewhere> {
        let contents = self.contents(module)?;
        let mut all = contents.imports.get(name)?.iter();
        all.find_map(|entry| {
            let import = &*entry.value;
            if import.kind != Leaf::Name || !self.has(entry, module.target) {
                return None;
            }
            if self.takes_for_hidden {
                return Some(Elsewhere::NotAsked);
            }
            let start = Start {
                module,
                home: import.home,
                is_use: true,
            };
            self.behind_path(start, &import.path, seen)
        })
    }

    /// Why there may be a macro at the end of this path of a `use` that nobody has read.
    fn behind_path(
        &mut self,
        start: Start,
        path: &[String],
        seen: &mut Vec<(Module, String)>,
    ) -> Option<Elsewhere> {
        let (begin, path) = self.begin(start, path);
        let (name, way) = path.split_last()?;
        let name = plain(name);
        let why = match way {
            [] if begin == Begin::Packages => self.behind_way(None),
            [] => {
                let mut module = match begin {
                    Begin::Root | Begin::RootAndPackages => Module::root(start.module.target),
                    Begin::Scope | Begin::Packages | Begin::Crate => start.module.clone(),
                };
                loop {
                    let why = self.behind_module(&module, name, seen);
                    if why.is_some() || !module.is_block() {
                        break why;
                    }
                    module.path.pop();
                }
            }
            way => match self.way_from(start, begin, way) {
                Some(Way::Module(module)) => self.behind_module(&module, name, seen),
                other => self.behind_way(other),
            },
        }?;
        Some(self.behind_line(path, BRINGS, why))
    }

    /// `brings`: what this line can do.
    fn behind_line(&self, path: &[String], brings: &str, why: Elsewhere) -> Elsewhere {
        let line = Front::of(path).1.join("::");
        let (package, error) = match why {
            // The first line on the way is the one that the text beside the name has.
            Elsewhere::BehindUse { package, error } => {
                let last = error.rsplit_once(BRINGS).map(|(_, why)| why.to_string());
                (package, last.unwrap_or(error))
            }
            Elsewhere::Unreadable { package, error } => (package, error),
            Elsewhere::NotOnDisk(package) => (package, "it is not on disk".to_string()),
            Elsewhere::Missing(package) | Elsewhere::Standard(package) => {
                (package, "its macros are not all known".to_string())
            }
            Elsewhere::StandardMacro { .. }
            | Elsewhere::Procedural { .. }
            | Elsewhere::Derive(_)
            | Elsewhere::DeriveList
            | Elsewhere::NotAsked => (
                self.names.package.clone(),
                "its macros are not all known".to_string(),
            ),
        };
        Elsewhere::BehindUse {
            package,
            error: format!("`use {line}`{brings}{error}"),
        }
    }

    /// What the `use` lines of a module that say `name` do to its globs, if none gives a macro to the one who asks. In rustc
    /// (rustc_resolve/src/imports.rs) `best_decl` takes the own name before that of a glob, and only then `resolve_glob_import`
    /// asks who may see it. So such a line stops the globs also if the viewer may not see it, or if its macro is called in
    /// another way.
    fn macro_before_globs(&mut self, home: &Module, name: &str) -> Option<BeforeGlobs> {
        let named = self.contents(home)?.imports.get(name)?;
        let mut perhaps = None;
        for entry in named {
            if entry.value.kind != Leaf::Name || !self.has(entry, home.target) {
                continue;
            }
            for kind in KINDS {
                let found = match kind == self.trail.kind {
                    true => self.follow(entry, home, name, true, Some(home)),
                    false if self.is_for_import => None,
                    false => self.follow_as(kind, entry, home, name),
                };
                let Some(Meaning::Macro(found)) = found else {
                    continue;
                };
                match self.doubt_about(&entry.value, found) {
                    None => {
                        self.is_open |= entry.is_open;
                        return Some(BeforeGlobs::Stops);
                    }
                    Some(why) => perhaps = perhaps.or(Some(why)),
                }
            }
        }
        let perhaps = perhaps.or_else(|| self.behind_use(home, name));
        self.is_too_early |= self.passed_unread;
        perhaps.map(BeforeGlobs::Perhaps)
    }

    /// As [`Self::follow`], for a macro of another kind.
    fn follow_as(
        &mut self,
        kind: NameKind,
        entry: &Entry<Arc<Import>>,
        home: &Module,
        name: &str,
    ) -> Option<Meaning> {
        let trail = Trail {
            kind,
            ..self.trail.clone()
        };
        let who = (self.target, self.builds);
        let mut search = Search::new(self.names, self.packages, who, &trail);
        search.takes_for_hidden = self.takes_for_hidden;
        search.is_for_import = true;
        let found = search.follow(entry, home, name, true, Some(home));
        self.needs.append(&mut search.needs);
        self.has_doubt |= search.has_doubt;
        self.passed_unread |= search.passed_unread;
        self.is_open |= found.is_some() && search.is_open;
        found
    }

    /// Why what a line leads to may be no macro at all. `None` if it surely is one.
    fn doubt_about(&self, import: &Import, found: Meant) -> Option<Elsewhere> {
        let why = match found {
            Meant::Macro { is_sure, home, .. } => {
                let is_guess =
                    matches!(home, Home::Package(number) if self.packages.is_guess(number));
                (!is_sure || is_guess).then_some(Elsewhere::NotAsked)
            }
            Meant::BuiltIn(_) => None,
            Meant::Elsewhere(found) => match &found {
                Elsewhere::Derive(_) | Elsewhere::DeriveList => None,
                Elsewhere::Procedural { is_guess, .. } => is_guess.then_some(Elsewhere::NotAsked),
                // Further in, a function can have the name too: `std::ptr::write`.
                Elsewhere::StandardMacro { name, .. } => {
                    let in_path = import.path.iter().filter(|name| !name.is_empty());
                    (!is_standard(name) || in_path.count() != 2).then_some(found)
                }
                Elsewhere::Standard(_)
                | Elsewhere::NotOnDisk(_)
                | Elsewhere::Missing(_)
                | Elsewhere::BehindUse { .. }
                | Elsewhere::Unreadable { .. }
                | Elsewhere::NotAsked => Some(found),
            },
        }?;
        Some(self.behind_line(&import.path, BRINGS, why))
    }

    /// The same as [`Self::macro_before_globs`] for modules, which share their namespace with types and traits.
    fn module_before_globs(&mut self, home: &Module, name: &str) -> Option<BeforeGlobs> {
        let named = self.contents(home)?.imports.get(name)?;
        let mut perhaps = None;
        for entry in named {
            if !self.has(entry, home.target) {
                continue;
            }
            let import = &*entry.value;
            // What a line means does not hang on the line itself (`ignore_import` in rustc_resolve/src/ident.rs): the first `x`
            // of `use x::x;` can come by a glob beside it. While another one is looked for that hangs on it, it has no answer.
            let is_it = |line: &Line| line.import == import && line.name == name;
            let mut lines = self.trail.lines.iter();
            if let Some(at) = lines.position(is_it) {
                if at + 1 < self.trail.lines.len() {
                    let why = self.behind_line(&import.path, BRINGS_MODULE, Elsewhere::NotAsked);
                    perhaps = perhaps.or(Some(why));
                }
                continue;
            }
            let found = self.follow(entry, home, name, false, Some(home));
            let why = match (found, &import.kind) {
                (_, Leaf::ExternCrate | Leaf::OnlyModule)
                | (Some(Meaning::Way(Way::Module(_) | Way::Package(..) | Way::Type)), _) => {
                    self.is_open |= entry.is_open;
                    return Some(BeforeGlobs::Stops);
                }
                // It can be the path of a function.
                (Some(Meaning::Way(Way::Closed(why))), _) => Some(why),
                // Of a dependency, not every call is expanded that makes a type.
                _ if self.names.as_dependency.is_some() => Some(Elsewhere::NotAsked),
                _ if self.takes_for_hidden => Some(Elsewhere::NotAsked),
                _ => {
                    let start = Start {
                        module: home,
                        home: import.home,
                        is_use: true,
                    };
                    self.trail.lines.push(Line {
                        import,
                        name: name.to_string(),
                        is_macro: false,
                        viewer: None,
                    });
                    let why = self.behind_path(start, &import.path, &mut Vec::new());
                    self.trail.lines.pop();
                    why
                }
            };
            let why = why.map(|why| self.behind_line(&import.path, BRINGS_MODULE, why));
            perhaps = perhaps.or(why);
        }
        self.is_too_early |= self.passed_unread;
        perhaps.map(BeforeGlobs::Perhaps)
    }

    /// The same for a path that does not end in a module of this package.
    fn behind_way(&self, way: Option<Way>) -> Option<Elsewhere> {
        match way {
            Some(Way::Package(number, _)) => self.packages.can_give_more(number),
            Some(Way::Closed(Elsewhere::Standard(_))) => None,
            Some(Way::Closed(why)) => Some(why),
            // An unread macro can make the module.
            Some(Way::Module(_) | Way::Type) | None => {
                self.names.can_be_made(self.packages, self.builds)
            }
        }
    }

    /// Whether something is called in the module whose output is not known, and can be a `use`. The derives and attributes of
    /// `std` make none, and neither does one that [`KnownMacro`] has.
    fn has_unread_macro(&mut self, module: &Module, contents: &Contents) -> bool {
        contents.unread.iter().any(|by| match by {
            UnreadMacro::Derive(path) => {
                let list = ["derive".to_string()];
                !self.makes_no_use(module, path, NameKind::Derive)
                    || !self.makes_no_use(module, &list, NameKind::Attribute)
            }
            UnreadMacro::Attribute(path) => !self.makes_no_use(module, path, NameKind::Attribute),
            UnreadMacro::Call => true,
        })
    }

    fn makes_no_use(&mut self, module: &Module, path: &[String], kind: NameKind) -> bool {
        let trail = Trail {
            kind,
            ..Trail::default()
        };
        let who = (self.target, self.builds);
        let mut search = Search::new(self.names, self.packages, who, &trail);
        search.takes_for_hidden = true;
        let start = Start {
            module,
            home: None,
            is_use: false,
        };
        let found = search.called(start, path);
        let found = search.if_sure(found);
        let is_hidden = search.before_prelude.is_some()
            || search.is_behind
            || search.not_read.is_some()
            || search.missing.is_some();
        self.needs.append(&mut search.needs);
        match (found, path, kind) {
            (Some(Meant::Elsewhere(found)), ..) => match &found {
                Elsewhere::Derive(_) | Elsewhere::DeriveList | Elsewhere::Standard(_) => true,
                Elsewhere::Procedural { package, name, .. } => {
                    let is_known = KnownMacro::find(package, name).is_some()
                        || ModelledDerive::find(package, name)
                            .is_some_and(ModelledDerive::is_for_item);
                    found.is_compared() && is_known
                }
                Elsewhere::StandardMacro { .. }
                | Elsewhere::NotOnDisk(_)
                | Elsewhere::Missing(_)
                | Elsewhere::BehindUse { .. }
                | Elsewhere::Unreadable { .. }
                | Elsewhere::NotAsked => false,
            },
            (Some(Meant::Macro { .. } | Meant::BuiltIn(_)), ..) => false,
            (None, [name], NameKind::Derive) => {
                !is_hidden && BuiltinDerive::from_name(plain(name)).is_some()
            }
            // One of `std`, or a word such as `serde`: rustc refuses it if no macro here reads it, and each of these is asked
            // too. What a glob can bring is asked beside this.
            (None, [_], NameKind::Attribute) => !is_hidden,
            (None, ..) => false,
        }
    }

    /// Why a module of this package may have a macro of this name that nobody has read. A `use` that brings it stands in the
    /// module itself, or an unread macro that is called there makes it. A macro that such a one defines is no answer: rustc refuses
    /// each `use` of it (`MoreExpandedVsOuter`).
    fn behind_module(
        &mut self,
        module: &Module,
        name: &str,
        seen: &mut Vec<(Module, String)>,
    ) -> Option<Elsewhere> {
        let place = (module.clone(), name.to_string());
        if seen.contains(&place) {
            return None;
        }
        seen.push(place);
        let whole = |search: &Self| search.names.can_be_made(search.packages, search.builds);
        let Some(contents) = self.contents(module) else {
            return whole(self);
        };
        if contents.hidden.contains(&Hides::Any) {
            return Some(by_script(&self.names.package));
        }
        if (self.names.has_unread_rest || self.has_unread_macro(module, contents))
            && let Some(why) = whole(self)
        {
            return Some(why);
        }
        if let Some(why) = self.behind_lines(module, name, seen) {
            return Some(why);
        }
        contents.globs.iter().find_map(|entry| {
            if !self.has(entry, module.target) {
                return None;
            }
            let start = Start {
                module,
                home: entry.value.home,
                is_use: true,
            };
            match self.way(start, &entry.value.path) {
                Some(Way::Module(module)) => self.behind_module(&module, name, seen),
                other => self.behind_way(other),
            }
        })
    }

    /// The macros of `#[macro_use] extern crate`, which is always at the root. The last one that has it counts.
    fn macro_of_extern_crate(&mut self, name: &str, viewer: &Module) -> Option<Meant> {
        let contents = self.contents(&Module::root(viewer.target))?;
        let mut is_certain = !contents.hidden.contains(&Hides::Prelude);
        if !is_certain {
            let why = by_script(&self.names.package);
            self.before_prelude.get_or_insert(why);
        }
        for entry in contents.macro_uses.iter().rev() {
            let import = &*entry.value;
            let macro_use = import
                .macro_use
                .as_ref()
                .expect("only those are in the list");
            if !self.has(entry, viewer.target) || !macro_use.has(name) {
                continue;
            }
            if entry.is_open {
                is_certain = false;
                let why = by_script(&self.names.package);
                self.before_prelude.get_or_insert(why);
            }
            let found = match self.extern_crate(import, viewer.target) {
                Way::Module(root) => {
                    let found = self.macro_in(&root, name, Some(viewer));
                    if found.is_none() && self.names.can_have_more().is_some() {
                        self.before_prelude.get_or_insert(Elsewhere::NotAsked);
                    }
                    found
                }
                Way::Package(number, path) => {
                    let found = self.macro_of(number, &path, name);
                    if found.is_none()
                        && let Some(why) = self.packages.can_have_more(number)
                    {
                        self.before_prelude.get_or_insert(why);
                    }
                    found
                }
                Way::Type => None,
                Way::Closed(elsewhere) if matches!(macro_use, MacroUse::Only(_)) => {
                    Some(Meant::Elsewhere(elsewhere))
                }
                Way::Closed(Elsewhere::Standard(_)) => None,
                Way::Closed(elsewhere) => {
                    is_certain = false;
                    self.before_prelude.get_or_insert(elsewhere.clone());
                    self.note_absent(elsewhere);
                    None
                }
            };
            if let Some(mut found) = found {
                if let Meant::Macro { is_sure, .. } = &mut found {
                    *is_sure &= is_certain;
                }
                return Some(found);
            }
            self.doubt();
        }
        None
    }

    fn note_absent(&mut self, elsewhere: Elsewhere) {
        if let Elsewhere::NotOnDisk(_) | Elsewhere::Unreadable { .. } = elsewhere {
            self.not_read.get_or_insert(elsewhere);
        }
    }

    fn macro_in(&mut self, home: &Module, name: &str, viewer: Viewer) -> Option<Meant> {
        if !self.names.leads_outside && !self.names.macro_names.contains(name) {
            self.doubt();
            return None;
        }
        let contents = self.enter(home)?;
        for entry in contents.macros.get(name).into_iter().flatten() {
            let definition = &entry.value.definition;
            let can_be = self.trail.kind == NameKind::Bang || definition.is_built_in();
            if can_be && self.is_there(entry, viewer, home) {
                let home = self.names.home(home.target);
                return Some(Meant::defined(
                    definition,
                    entry.value.is_sure,
                    home,
                    self.trail.kind,
                ));
            }
        }
        if contents.hides(name) {
            return Some(Meant::Elsewhere(by_script(&self.names.package)));
        }
        // Only one of these can have a macro of this name, so a doubt about another one does not matter.
        let had_doubt = self.has_doubt;
        let has_named = contents.imports.contains_key(name);
        for entry in contents.imports.get(name).into_iter().flatten() {
            if self.is_there(entry, viewer, home) && entry.value.kind == Leaf::Name {
                self.has_doubt = had_doubt;
                if let Some(Meaning::Macro(found)) = self.follow(entry, home, name, true, viewer) {
                    self.is_open |= entry.is_open;
                    return Some(found);
                }
            }
        }
        if has_named {
            self.doubt();
        }
        // One that the viewer may not see, or that is called in another way, stops the globs all the same.
        let own = contents.macros.get(name).into_iter().flatten();
        let mut own = own.filter(|entry| self.has(entry, home.target));
        let is_own = own.clone().next().is_some();
        let is_surely_own = own.any(|entry| entry.value.is_sure && !entry.is_open);
        for entry in contents.globs.iter().filter(|_| !is_surely_own) {
            if self.is_there(entry, viewer, home) {
                // Also if it has the name: what is not read can have a line that says it.
                self.doubt();
                if let Some(Meaning::Macro(found)) = self.follow(entry, home, name, true, viewer) {
                    if is_own {
                        self.is_open = true;
                        break;
                    }
                    match self.macro_before_globs(home, name) {
                        Some(BeforeGlobs::Stops) => break,
                        Some(BeforeGlobs::Perhaps(why)) => return Some(Meant::Elsewhere(why)),
                        None => {}
                    }
                    self.is_open |= entry.is_open || contents.hidden.contains(&Hides::Any);
                    return Some(found);
                }
            }
        }
        // Rust has these only for other crates.
        let is_library =
            matches!(&self.names.library, Some((_, library)) if *library == home.target);
        let is_outside = viewer.is_none_or(|viewer| viewer.target != home.target);
        if !is_library || !is_outside || !home.path.is_empty() {
            return None;
        }
        let asked = (name.to_string(), self.trail.kind);
        self.names.procedural.get(&asked).map(|helpers| {
            let helpers = helpers.clone();
            let package = format!("{} {}", self.names.package, self.names.version_of_package);
            let name = name.to_string();
            let reader = self.names.as_dependency.as_ref();
            Meant::Elsewhere(Elsewhere::Procedural {
                package,
                name,
                helpers,
                is_guess: false,
                is_compared: reader.is_some_and(|own| self.packages.is_compared(own.number)),
            })
        })
    }

    /// What a `use` line in the module `home` gives for a name. What a glob gives, both its own module and the
    /// viewer have to see. A line that names it gives it to all that see the line.
    fn follow(
        &mut self,
        entry: &Entry<Arc<Import>>,
        home: &Module,
        name: &str,
        is_macro: bool,
        viewer: Viewer,
    ) -> Option<Meaning> {
        let import = &*entry.value;
        let viewer = match import.kind {
            Leaf::Glob => both(viewer, home),
            _ => None,
        };
        let key = Line {
            import,
            name: name.to_string(),
            is_macro,
            viewer: viewer.clone(),
        };
        let viewer = viewer.as_ref();
        if let Some((known, has_doubt)) = self.known.get(&key) {
            self.has_doubt |= has_doubt;
            return known.clone();
        }
        // As in rustc, a line does not help to find what itself means, also not as a module on the way to a macro:
        // the first `a` of `use a::a` is never this `a`.
        let mut lines = self.trail.lines.iter();
        if lines.any(|line| line.import == key.import && line.name == key.name) {
            return None;
        }
        let had_doubt = std::mem::take(&mut self.has_doubt);
        self.trail.lines.push(key.clone());
        let start = Start {
            module: home,
            home: import.home,
            is_use: true,
        };
        let found = match (&import.kind, is_macro) {
            (Leaf::ExternCrate, _) => Some(Meaning::Way(self.extern_crate(import, home.target))),
            (Leaf::Glob, _) => match self.way(start, &import.path) {
                Some(Way::Module(module)) if is_macro => {
                    let found = self.macro_in(&module, name, viewer);
                    found.map(Meaning::Macro)
                }
                Some(Way::Module(module)) => {
                    self.module_in(&module, name, viewer).map(Meaning::Way)
                }
                Some(Way::Package(number, path)) if is_macro => {
                    self.macro_of(number, &path, name).map(Meaning::Macro)
                }
                Some(Way::Package(number, mut path)) => {
                    path.push(name.to_string());
                    let answer = self.packages.module_in(number, &path, &self.trail);
                    self.take(answer).map(Meaning::Way)
                }
                Some(Way::Type) => None,
                Some(Way::Closed(elsewhere)) => {
                    self.note_absent(elsewhere);
                    None
                }
                None => None,
            },
            (_, true) => self.called(start, &import.path).map(Meaning::Macro),
            (_, false) => self.existing(start, &import.path).map(Meaning::Way),
        };
        self.trail.lines.retain(|line| *line != key);
        self.known.insert(key, (found.clone(), self.has_doubt));
        self.has_doubt |= had_doubt;
        found
    }

    /// What a name of a crate means in this target. An `extern crate` at the root counts everywhere.
    fn package(&self, name: &str, target: Target) -> Option<Way> {
        let root = Module::root(target);
        let imports = self.contents(&root).map(|contents| &contents.imports);
        let imports = imports.and_then(|imports| imports.get(name));
        for entry in imports.into_iter().flatten() {
            if entry.value.kind == Leaf::ExternCrate && self.has(entry, target) {
                if entry.is_open {
                    return Some(Way::Closed(by_script(&self.names.package)));
                }
                return Some(self.extern_crate(&entry.value, target));
            }
        }
        if self
            .contents(&root)
            .is_some_and(|contents| contents.hides(name))
        {
            return Some(Way::Closed(by_script(&self.names.package)));
        }
        // `alloc` and `test` need an `extern crate`.
        let is_known = |way: &Way| match way {
            Way::Closed(Elsewhere::Standard(name)) => !matches!(&**name, "alloc" | "test"),
            _ => true,
        };
        self.listed(name).filter(is_known)
    }

    fn extern_crate(&self, import: &Import, target: Target) -> Way {
        self.package_itself(&import.path[0], target)
    }

    /// What `extern crate name` means: no other `extern crate` counts for it.
    fn package_itself(&self, name: &str, target: Target) -> Way {
        match plain(name) {
            "self" => Way::Module(Module::root(target)),
            package => {
                let absent = || Way::Closed(Elsewhere::NotOnDisk(package.to_string()));
                self.listed(package).unwrap_or_else(absent)
            }
        }
    }

    /// Whether the code that asks has this dependency.
    fn has_dependency(&self, dependency: &Dependency) -> bool {
        let Builds { normal, test } = self.builds;
        let there = dependency.there;
        match self.names.are_products[self.target] {
            // A file under `#![cfg(..)]` can be in no build, and names what its build would have.
            _ if !normal && !test => true,
            true if normal => there.normal,
            // Tests, examples and benchmarks have what is for tests.
            _ => there.test,
        }
    }

    /// The library of this package, or another one from the manifest.
    fn listed(&self, name: &str) -> Option<Way> {
        if let Some((library, target)) = &self.names.library
            && library == name
        {
            return Some(Way::Module(Module::root(*target)));
        }
        let dependencies = &self.names.dependencies;
        let of_name = dependencies.get(name);
        let of_name = |is_there: bool| of_name.filter(|own| self.has_dependency(own) == is_there);
        if let Some(dependency) = of_name(true) {
            return Some(self.names.way_to(dependency, self.packages, self.builds));
        }
        if BUILT_IN.contains(&name) {
            return Some(Way::Closed(Elsewhere::Standard(name.to_string())));
        }
        // What names one that is not there is in no build, such as an example with `required-features`.
        if let Some(dependency) = of_name(false) {
            return Some(self.names.way_to(dependency, self.packages, self.builds));
        }
        // A library can have another name than its package.
        let mut others = dependencies.values().filter(|other| !other.is_renamed);
        others.find_map(|dependency| {
            let way = self.names.way_to(dependency, self.packages, self.builds);
            match way {
                Way::Package(number, _) => (self.packages.library(number)? == name).then_some(way),
                _ => None,
            }
        })
    }

    /// As [`Self::way`], but a path into another package has to lead to a module there. `use bitflags::bitflags`
    /// brings a macro and no module, so `bitflags` in a path is still the package.
    fn existing(&mut self, start: Start, path: &[String]) -> Option<Way> {
        match self.way(start, path)? {
            Way::Package(number, path) => {
                let answer = self.packages.module_in(number, &path, &self.trail);
                self.take(answer)
            }
            way => Some(way),
        }
    }

    /// Where the first name of a path is looked up, and the names. [`DOLLAR_CRATE`] stays one of them.
    fn begin<'p>(&self, start: Start, path: &'p [String]) -> (Begin, &'p [String]) {
        let in_2015 = self.names.is_2015(start.module.target);
        match Front::of(path) {
            (Front::Crate, _) => (Begin::Crate, path),
            (front, names) => (front.begin(start.is_use, in_2015), names),
        }
    }

    /// The module that a path means.
    fn way(&mut self, start: Start, path: &[String]) -> Option<Way> {
        let (begin, path) = self.begin(start, path);
        self.way_from(start, begin, path)
    }

    fn way_from(&mut self, start: Start, begin: Begin, path: &[String]) -> Option<Way> {
        let target = match start.home {
            None => start.module.target,
            Some(home) if home == self.names.home(start.module.target) => start.module.target,
            Some(Home::Own(target)) => target,
            Some(Home::Package(number)) => return Some(Way::Package(number, path[1..].to_vec())),
        };
        let Some((first, mut rest)) = path.split_first() else {
            // `use ::*;` and `use *;` in edition 2015
            let is_root = matches!(begin, Begin::Root | Begin::RootAndPackages);
            return is_root.then(|| Way::Module(Module::root(target)));
        };
        let viewer = Some(start.module);
        let way = match plain(first) {
            "crate" | DOLLAR_CRATE => Way::Module(Module::root(target)),
            "self" => Way::Module(start.module.nearest()),
            "super" => {
                let mut module = start.module.nearest();
                module.path.pop()?;
                Way::Module(module)
            }
            EXTERN_CRATE => {
                let (package, after) = rest.split_first()?;
                rest = after;
                self.package_itself(package, target)
            }
            name => {
                let mut module = match begin {
                    Begin::Root | Begin::RootAndPackages => Module::root(target),
                    Begin::Scope => start.module.clone(),
                    Begin::Packages | Begin::Crate => {
                        let package = self.package(name, target)?;
                        return self.go_on(package, rest, viewer);
                    }
                };
                let mut found = self.module_in(&module, name, viewer);
                while found.is_none() && module.is_block() {
                    module.path.pop();
                    found = self.module_in(&module, name, viewer);
                }
                found.or_else(|| self.package(name, target))?
            }
        };
        self.go_on(way, rest, viewer)
    }

    /// The module that others find at this path.
    fn from_outside(&mut self, path: &[String]) -> Option<Way> {
        self.go_on(Way::Module(Module::root(0)), path, None)
    }

    fn go_on(&mut self, mut way: Way, rest: &[String], viewer: Viewer) -> Option<Way> {
        for name in rest {
            way = match way {
                Way::Module(mut module) if plain(name) == "super" => {
                    module.path.pop()?;
                    Way::Module(module)
                }
                Way::Module(module) => self.module_in(&module, plain(name), viewer)?,
                Way::Package(number, mut path) => {
                    path.push(plain(name).to_string());
                    Way::Package(number, path)
                }
                // A variant
                Way::Type => return Some(way),
                Way::Closed(_) => return Some(way),
            };
        }
        Some(way)
    }

    fn module_in(&mut self, home: &Module, name: &str, viewer: Viewer) -> Option<Way> {
        let contents = self.enter(home)?;
        let mut modules = contents.modules.get(name).into_iter().flatten();
        if let Some(entry) = modules.find(|entry| self.is_there(entry, viewer, home)) {
            self.is_open |= entry.is_open;
            return Some(Way::Module(home.child(name)));
        }
        let mut types = contents.types.get(name).into_iter().flatten();
        if let Some(entry) = types.find(|entry| self.is_there(entry, viewer, home)) {
            self.is_open |= entry.is_open;
            return Some(Way::Type);
        }
        if contents.hides(name) {
            return Some(Way::Closed(by_script(&self.names.package)));
        }
        for entry in contents.imports.get(name).into_iter().flatten() {
            if self.is_there(entry, viewer, home) {
                if let Some(Meaning::Way(found)) = self.follow(entry, home, name, false, viewer) {
                    self.is_open |= entry.is_open;
                    return Some(found);
                }
                self.doubt();
            }
        }
        // One that the viewer may not see stops the globs all the same.
        let modules = contents.modules.get(name).into_iter().flatten();
        let own = modules.chain(contents.types.get(name).into_iter().flatten());
        let mut own = own.filter(|entry| self.has(entry, home.target));
        let is_own = own.clone().next().is_some();
        let is_surely_own = own.any(|entry| !entry.is_open);
        for entry in contents.globs.iter().filter(|_| !is_surely_own) {
            if self.is_there(entry, viewer, home) {
                self.doubt();
                if let Some(Meaning::Way(found)) = self.follow(entry, home, name, false, viewer) {
                    if is_own {
                        self.is_open = true;
                        return None;
                    }
                    match self.module_before_globs(home, name) {
                        Some(BeforeGlobs::Stops) => return None,
                        Some(BeforeGlobs::Perhaps(why)) => return Some(Way::Closed(why)),
                        None => {}
                    }
                    let can_hide = contents.hidden.contains(&Hides::Any);
                    self.is_open |= entry.is_open || can_hide || contents.hides_type(name);
                    return Some(found);
                }
            }
        }
        None
    }
}
