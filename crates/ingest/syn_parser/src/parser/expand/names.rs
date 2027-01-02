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

use ploke_mbe::{BuiltinDerive, PackageIndex};

use super::Hides;
use super::packages::{AsDependency, BUILT_IN, Dependent, Needed, Number, Packages, Trail};
use super::scope::{Builds, Definition};
use super::words::{declarations, words};
use crate::discovery::{CrateContext, DependencyMap as _, DependencySpec, TargetKind};
use crate::parser::code::lower::EXTERN_CRATE;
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
pub(super) fn is_standard(name: &str) -> bool {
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
    modules: HashMap<String, Vec<Entry<()>>>,
    macros: HashMap<String, Vec<Entry<Macro>>>,
    imports: BTreeMap<String, Vec<Entry<Arc<Import>>>>,
    globs: Vec<Entry<Arc<Import>>>,
    /// Those with `#[macro_use]`, in the order of the text.
    macro_uses: Vec<Entry<Arc<Import>>>,
    /// By what is left out of the module.
    hidden: Vec<Hides>,
}

/// A name that becomes known.
pub(super) struct Named {
    module: Module,
    kind: NamedKind,
}

enum NamedKind {
    /// Nothing but the module itself.
    Root,
    Module(String, Entry<()>),
    Macro(String, Entry<Macro>),
    Import(String, Entry<Arc<Import>>),
    Hidden(Hides),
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
            // The text has the name of the crate.
            path.retain(|name| !name.is_empty());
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
}

impl Contents {
    fn hides(&self, name: &str) -> bool {
        let is_it = |one: &Hides| matches!(one, Hides::Name(own) if plain(own) == name);
        self.hidden.iter().any(is_it)
    }
}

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
    /// It can be in this package, whose manifest or some file has an error.
    Unreadable {
        package: String,
        error: String,
    },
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
            NamedKind::Root => {}
            NamedKind::Hidden(hides) => {
                if let Hides::Name(name) = &hides {
                    self.macro_names.insert(plain(name).to_string());
                }
                contents.hidden.push(hides);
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
            NamedKind::Macro(name, entry) => {
                self.macro_names.insert(name.clone());
                contents.macros.entry(name).or_default().push(entry);
            }
            NamedKind::Import(_, entry) if entry.value.kind == Leaf::Glob => {
                let first = entry.value.path.first().map(|first| plain(first));
                let is_here = matches!(first, Some("crate" | "$crate" | "self" | "super"));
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
        match search.missing.take() {
            Some(why) if found.is_none() => search.answer(Some(Meant::Elsewhere(why))),
            _ => search.answer(found),
        }
    }

    /// Why a name alone may not be that of the prelude, if no module has it: a `#[macro_use] extern crate` goes before the
    /// prelude without a word, and its package may have more macros than are known.
    ///
    /// Nothing else that is not read can hide a name of the prelude. For one that a glob brings, rustc refuses the name
    /// (`AmbiguityKind::GlobVsOuter`, E0659), and so it does for one that a macro makes (`MoreExpandedVsOuter`).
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
        search.macro_of_extern_crate(plain(name), &question.module);
        search.before_prelude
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
            None => None,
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
    Closed(Elsewhere),
}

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
    /// Of a search with [`Trail::at_root`]: a place that comes first could have the name, and is not read.
    has_doubt: bool,
    /// Whether something on the way is an [`Entry::is_open`].
    is_open: bool,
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
            has_doubt: false,
            is_open: false,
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
        let (name, way) = path.split_last()?;
        let name = plain(name);
        if !way.is_empty() {
            return match self.way(start, way)? {
                Way::Module(module) => self.macro_in(&module, name, Some(start.module)),
                Way::Package(number, path) => {
                    let found = self.macro_of(number, &path, name);
                    if found.is_none() {
                        self.missing = Some(self.packages.why_missing(number));
                    }
                    found
                }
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
                // Under another name `derive` itself would pass for one that makes nothing
                Way::Closed(Elsewhere::Standard(_)) if !is_harmless_in_core(name) => {
                    Some(Meant::Elsewhere(Elsewhere::NotAsked))
                }
                Way::Closed(elsewhere) => Some(Meant::Elsewhere(elsewhere)),
            };
        }
        let mut module = match start.is_use && self.names.uses_start_at_root[start.module.target] {
            true => Module::root(start.module.target),
            false => start.module.clone(),
        };
        loop {
            let found = self.macro_in(&module, name, Some(start.module));
            if found.is_some() {
                return found;
            }
            if !module.is_block() {
                return self.macro_of_extern_crate(name, start.module);
            }
            module.path.pop();
        }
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
        let Some(contents) = self.contents(home) else {
            self.doubt();
            return None;
        };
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
        let mut has_other = false;
        for entry in contents.imports.get(name).into_iter().flatten() {
            if self.is_there(entry, viewer, home) && entry.value.kind == Leaf::Name {
                self.has_doubt = had_doubt;
                if let Some(Meaning::Macro(found)) = self.follow(entry, home, name, true, viewer) {
                    self.is_open |= entry.is_open;
                    return Some(found);
                }
                has_other = true;
            }
        }
        if has_other {
            self.doubt();
        }
        for entry in &contents.globs {
            if self.is_there(entry, viewer, home) {
                // Also if it has the name: what is not read can have a line that says it.
                self.doubt();
                if let Some(Meaning::Macro(found)) = self.follow(entry, home, name, true, viewer) {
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

    /// The module that a path means.
    fn way(&mut self, start: Start, path: &[String]) -> Option<Way> {
        let target = match start.home {
            None => start.module.target,
            Some(home) if home == self.names.home(start.module.target) => start.module.target,
            Some(Home::Own(target)) => target,
            Some(Home::Package(number)) => return Some(Way::Package(number, path[1..].to_vec())),
        };
        let (first, mut rest) = path.split_first()?;
        let viewer = Some(start.module);
        let uses_start_at_root = self.names.uses_start_at_root[target];
        let way = match plain(first) {
            "crate" | "$crate" => Way::Module(Module::root(target)),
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
            // `::name`
            "" if rest.is_empty() => {
                uses_start_at_root.then(|| Way::Module(Module::root(target)))?
            }
            "" => {
                let (package, after) = rest.split_first()?;
                rest = after;
                let root = Module::root(target);
                match uses_start_at_root {
                    true => self
                        .module_in(&root, plain(package), Some(&root))
                        .or_else(|| self.package(plain(package), target))?,
                    false => self.package(plain(package), target)?,
                }
            }
            name => {
                let mut module = match start.is_use && uses_start_at_root {
                    true => Module::root(target),
                    false => start.module.clone(),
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
                Way::Closed(_) => return Some(way),
            };
        }
        Some(way)
    }

    fn module_in(&mut self, home: &Module, name: &str, viewer: Viewer) -> Option<Way> {
        let Some(contents) = self.contents(home) else {
            self.doubt();
            return None;
        };
        let mut modules = contents.modules.get(name).into_iter().flatten();
        if let Some(entry) = modules.find(|entry| self.is_there(entry, viewer, home)) {
            self.is_open |= entry.is_open;
            return Some(Way::Module(home.child(name)));
        }
        if contents.hides(name) {
            return Some(Way::Closed(by_script(&self.names.package)));
        }
        let named = contents.imports.get(name).into_iter().flatten();
        for entry in named.chain(&contents.globs) {
            if self.is_there(entry, viewer, home) {
                if entry.value.kind == Leaf::Glob {
                    self.doubt();
                }
                if let Some(Meaning::Way(found)) = self.follow(entry, home, name, false, viewer) {
                    let is_glob = entry.value.kind == Leaf::Glob;
                    let can_hide = is_glob && contents.hidden.contains(&Hides::Any);
                    self.is_open |= entry.is_open || can_hide;
                    return Some(found);
                }
                self.doubt();
            }
        }
        None
    }
}
