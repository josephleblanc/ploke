//! The macros that a path names (`crate::a::m!`), and those that a `use` brings into a module.
//!
//! As in rustc, a name without a path is looked up in the text above the call first, see [`super::scope`].
//! After that, the order of the text does not matter. The names that are written in a file are known when the
//! file is opened, those that a call makes when it is expanded. A name that is not known yet may still come,
//! so whoever asks has to wait.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use super::scope::{Builds, Definition};
use crate::discovery::{CrateContext, DependencyMap, TargetKind};
use crate::parser::nodes::{ImportKind, ImportNode};
use crate::parser::types::VisibilityKind;

/// The number of a target of the package. Each target is a crate of its own.
pub(super) type Target = usize;

/// The macros of the standard library that need no `use` and can stand in the place of an item.
const STANDARD: [&str; 4] = ["cfg_select", "compile_error", "include", "thread_local"];

/// Packages that need no line in the manifest.
const BUILT_IN: [&str; 5] = ["alloc", "core", "proc_macro", "std", "test"];

/// A module, or a block in one, by its path below the root of the target.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        child.path.push(name.to_string());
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
            VisibilityKind::Restricted(path) => match path.first().map(String::as_str) {
                Some("crate") => Self::Below(path.len() - 1),
                Some("self") => Self::Below(depth),
                Some("super") => Self::Below(home.nearest().path.len().saturating_sub(path.len())),
                // Edition 2015 has no `crate` in front
                _ => Self::Below(path.len()),
            },
        }
    }

    fn by(self, viewer: &Module, home: &Module) -> bool {
        match self {
            Self::Everywhere => true,
            Self::Below(depth) => {
                viewer.target == home.target && viewer.path.starts_with(&home.path[..depth])
            }
        }
    }
}

/// A leaf of a `use`, or an `extern crate`.
#[derive(Debug)]
struct Import {
    /// The first name is `crate` for `$crate`, too. Then `home` is its crate.
    path: Vec<String>,
    home: Option<Target>,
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
    /// `use a::{self}` brings only the module.
    OnlyModule,
    Glob,
    ExternCrate,
}

#[derive(Debug, Clone)]
struct Entry<T> {
    value: T,
    builds: Builds,
    seen: Seen,
}

/// A definition that is known in a module, and whether it is sure to be there.
#[derive(Debug, Clone)]
struct Macro {
    definition: Definition,
    is_sure: bool,
}

#[derive(Default)]
struct Contents {
    macros: HashMap<String, Vec<Entry<Macro>>>,
    imports: BTreeMap<String, Vec<Entry<Arc<Import>>>>,
    globs: Vec<Entry<Arc<Import>>>,
}

/// A name that becomes known.
pub(super) struct Named {
    module: Module,
    kind: NamedKind,
}

enum NamedKind {
    Module,
    Macro(String, Entry<Macro>),
    Import(String, Entry<Arc<Import>>),
}

impl Named {
    /// `false` for a macro that may not be there.
    pub(super) fn is_sure(&self) -> bool {
        !matches!(&self.kind, NamedKind::Macro(_, entry) if !entry.value.is_sure)
    }

    pub(super) fn module(module: Module) -> Self {
        let kind = NamedKind::Module;
        Self { module, kind }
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
        };
        Self {
            module: Module::root(target),
            kind: NamedKind::Macro(definition.name().to_string(), entry),
        }
    }

    /// `home`: the crate that `$crate` means, if the path starts with it.
    pub(super) fn import(
        node: &ImportNode,
        home: Option<Target>,
        module: &Module,
        builds: Builds,
    ) -> Self {
        let kind = match node.kind {
            ImportKind::ExternCrate(_) => Leaf::ExternCrate,
            _ if node.is_glob => Leaf::Glob,
            _ if node.is_self_import => Leaf::OnlyModule,
            _ => Leaf::Name,
        };
        let import = Import {
            path: node.source_path.clone(),
            home,
            macro_use: MacroUse::new(node).filter(|_| kind == Leaf::ExternCrate),
            kind,
        };
        let entry = Entry {
            value: Arc::new(import),
            builds,
            seen: Seen::new(visibility_of(node), module),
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
    ) -> Self {
        let entry = Entry {
            value: Macro {
                definition: found.definition.clone(),
                is_sure: found.is_sure,
            },
            builds,
            seen: Seen::new(visibility_of(node), module),
        };
        Self {
            module: module.clone(),
            kind: NamedKind::Macro(plain(&node.visible_name).to_string(), entry),
        }
    }
}

fn visibility_of(node: &ImportNode) -> &VisibilityKind {
    match &node.kind {
        ImportKind::ExternCrate(visibility) | ImportKind::UseStatement(visibility) => visibility,
    }
}

/// `r#` does not make it another name.
fn plain(name: &str) -> &str {
    name.trim_start_matches("r#")
}

/// What a path means.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Meant {
    Macro {
        definition: Definition,
        is_sure: bool,
        /// The crate that `$crate` in it means.
        home: Target,
    },
    /// Something in another package.
    OtherPackage(String),
}

/// A macro path at one place.
#[derive(Debug, Clone)]
pub(super) struct Question {
    pub(super) module: Module,
    pub(super) path: Vec<String>,
    /// The crate that `$crate` means, if the path starts with it.
    pub(super) home: Option<Target>,
    pub(super) builds: Builds,
}

/// The names in all modules of the package, by target.
pub(super) struct Names {
    targets: Vec<HashMap<Vec<String>, Contents>>,
    library: Option<(String, Target)>,
    packages: HashSet<String>,
    /// The names that a definition or a `use` gives to something that can be a macro, in any module. No glob
    /// leads to another one.
    macro_names: HashSet<String>,
    /// In edition 2015 the path of a `use` starts at the root.
    uses_start_at_root: bool,
    /// Grows with each name.
    pub(super) version: usize,
}

impl Names {
    pub(super) fn new(package: &CrateContext) -> Self {
        let mut targets = package.targets.iter();
        let is_library = |kind: &TargetKind| matches!(kind, TargetKind::Lib);
        let library = targets.position(|target| is_library(&target.kind));
        let library = library.map(|index| (package.targets[index].name.replace('-', "_"), index));
        let dependencies = package.dependencies.inner_map().keys();
        let dependencies = dependencies.chain(package.dev_dependencies.inner_map().keys());
        let packages = dependencies.map(|name| name.replace('-', "_"));
        Self {
            targets: package.targets.iter().map(|_| HashMap::new()).collect(),
            library,
            packages: packages.chain(BUILT_IN.map(str::to_string)).collect(),
            macro_names: HashSet::new(),
            uses_start_at_root: package.edition == cargo_toml::Edition::E2015,
            version: 0,
        }
    }

    pub(super) fn add(&mut self, named: Named) {
        let Named { module, kind } = named;
        let contents = self.targets[module.target].entry(module.path).or_default();
        match kind {
            NamedKind::Module => {}
            NamedKind::Macro(name, entry) => {
                self.macro_names.insert(name.clone());
                contents.macros.entry(name).or_default().push(entry);
            }
            NamedKind::Import(_, entry) if entry.value.kind == Leaf::Glob => {
                contents.globs.push(entry);
            }
            NamedKind::Import(name, entry) => {
                if entry.value.kind == Leaf::Name {
                    self.macro_names.insert(name.clone());
                }
                contents.imports.entry(name).or_default().push(entry);
            }
        }
        self.version += 1;
    }

    /// What is meant, as far as the names are known. `None` if it is not found.
    pub(super) fn find(&self, question: &Question) -> Option<Meant> {
        let mut search = Search {
            names: self,
            builds: question.builds.shown(),
            known: HashMap::new(),
        };
        let start = Start {
            module: &question.module,
            home: question.home,
            is_use: false,
        };
        search.called(start, &question.path)
    }

    /// What is meant if nothing more becomes known: a name of the standard library, or one from a package that
    /// the manifest gives only for some platforms.
    pub(super) fn fallback(&self, question: &Question) -> Option<Meant> {
        let (mut first, mut rest) = question.path.split_first()?;
        if first.is_empty() {
            (first, rest) = rest.split_first()?;
        }
        let first = plain(first);
        if rest.is_empty() {
            let is_standard = STANDARD.contains(&first);
            return is_standard.then(|| Meant::OtherPackage("std".to_string()));
        }
        let is_here = ["crate", "self", "super"].contains(&first);
        (!is_here).then(|| Meant::OtherPackage(first.to_string()))
    }
}

/// Where a path starts.
#[derive(Clone, Copy)]
struct Start<'a> {
    module: &'a Module,
    home: Option<Target>,
    is_use: bool,
}

/// What the names before the last one of a path mean.
#[derive(Clone)]
enum Way {
    Module(Module),
    OtherPackage(String),
}

/// A search for one path. Each `use` line is followed once for each name, so that lines that lead to each
/// other end.
struct Search<'a> {
    names: &'a Names,
    builds: Builds,
    known: HashMap<(*const Import, String, bool), Option<Meaning>>,
}

#[derive(Clone)]
enum Meaning {
    Macro(Meant),
    Way(Way),
}

impl<'a> Search<'a> {
    fn contents(&self, module: &Module) -> Option<&'a Contents> {
        self.names.targets[module.target].get(&module.path)
    }

    fn is_there<T>(&self, entry: &Entry<T>, viewer: &Module, home: &Module) -> bool {
        entry.builds.has_all_of(self.builds) && entry.seen.by(viewer, home)
    }

    /// The macro at the end of a path.
    fn called(&mut self, start: Start, path: &[String]) -> Option<Meant> {
        let (name, way) = path.split_last()?;
        let name = plain(name);
        if !way.is_empty() {
            return match self.way(start, way)? {
                Way::Module(module) => self.macro_in(&module, name, start.module),
                Way::OtherPackage(package) => Some(Meant::OtherPackage(package)),
            };
        }
        let mut module = match start.is_use && self.names.uses_start_at_root {
            true => Module::root(start.module.target),
            false => start.module.clone(),
        };
        loop {
            let found = self.macro_in(&module, name, start.module);
            if found.is_some() {
                return found;
            }
            if !module.is_block() {
                return self.macro_of_extern_crate(name, start.module);
            }
            module.path.pop();
        }
    }

    /// The macros of `#[macro_use] extern crate`, which is always at the root.
    fn macro_of_extern_crate(&mut self, name: &str, viewer: &Module) -> Option<Meant> {
        let contents = self.contents(&Module::root(viewer.target))?;
        for Entry { value, builds, .. } in contents.imports.values().flatten() {
            let Some(macro_use) = &value.macro_use else {
                continue;
            };
            if !builds.has_all_of(self.builds) || !macro_use.has(name) {
                continue;
            }
            match self.extern_crate(value, viewer.target) {
                Way::Module(root) => {
                    let found = self.macro_in(&root, name, viewer);
                    if found.is_some() {
                        return found;
                    }
                }
                Way::OtherPackage(package) if matches!(macro_use, MacroUse::Only(_)) => {
                    return Some(Meant::OtherPackage(package));
                }
                // Its names are not known.
                Way::OtherPackage(_) => {}
            }
        }
        None
    }

    fn macro_in(&mut self, home: &Module, name: &str, viewer: &Module) -> Option<Meant> {
        if !self.names.macro_names.contains(name) {
            return None;
        }
        let contents = self.contents(home)?;
        for entry in contents.macros.get(name).into_iter().flatten() {
            if self.is_there(entry, viewer, home) {
                return Some(Meant::Macro {
                    definition: entry.value.definition.clone(),
                    is_sure: entry.value.is_sure,
                    home: home.target,
                });
            }
        }
        for entry in contents.imports.get(name).into_iter().flatten() {
            if self.is_there(entry, viewer, home)
                && entry.value.kind == Leaf::Name
                && let Some(Meaning::Macro(found)) = self.follow(entry, home, name, true)
            {
                return Some(found);
            }
        }
        for entry in &contents.globs {
            if self.is_there(entry, viewer, home)
                && let Some(Meaning::Macro(found)) = self.follow(entry, home, name, true)
            {
                return Some(found);
            }
        }
        None
    }

    /// What a `use` line in the module `home` gives for a name.
    fn follow(
        &mut self,
        entry: &Entry<Arc<Import>>,
        home: &Module,
        name: &str,
        is_macro: bool,
    ) -> Option<Meaning> {
        let import = &*entry.value;
        let key = (std::ptr::from_ref(import), name.to_string(), is_macro);
        if let Some(known) = self.known.get(&key) {
            return known.clone();
        }
        self.known.insert(key.clone(), None);
        let start = Start {
            module: home,
            home: import.home,
            is_use: true,
        };
        let found = match (&import.kind, is_macro) {
            (Leaf::ExternCrate, _) => Some(Meaning::Way(self.extern_crate(import, home.target))),
            (Leaf::Glob, _) => match self.way(start, &import.path) {
                Some(Way::Module(module)) if is_macro => {
                    self.macro_in(&module, name, home).map(Meaning::Macro)
                }
                Some(Way::Module(module)) => self.module_in(&module, name, home).map(Meaning::Way),
                // Its names are not known.
                Some(Way::OtherPackage(_)) | None => None,
            },
            (_, true) => self.called(start, &import.path).map(Meaning::Macro),
            (_, false) => self.way(start, &import.path).map(Meaning::Way),
        };
        self.known.insert(key, found.clone());
        found
    }

    /// What a name of a crate means in this target. An `extern crate` at the root counts everywhere.
    fn package(&self, name: &str, target: Target) -> Option<Way> {
        let root = Module::root(target);
        let imports = self.contents(&root).map(|contents| &contents.imports);
        let imports = imports.and_then(|imports| imports.get(name));
        for Entry { value, builds, .. } in imports.into_iter().flatten() {
            if value.kind == Leaf::ExternCrate && builds.has_all_of(self.builds) {
                return Some(self.extern_crate(value, target));
            }
        }
        self.listed(name)
    }

    fn extern_crate(&self, import: &Import, target: Target) -> Way {
        match plain(&import.path[0]) {
            "self" => Way::Module(Module::root(target)),
            package => {
                let listed = self.listed(package);
                listed.unwrap_or_else(|| Way::OtherPackage(package.to_string()))
            }
        }
    }

    /// The library of this package, or another one from the manifest.
    fn listed(&self, name: &str) -> Option<Way> {
        if let Some((library, target)) = &self.names.library
            && library == name
        {
            return Some(Way::Module(Module::root(*target)));
        }
        let is_known = self.names.packages.contains(name);
        is_known.then(|| Way::OtherPackage(name.to_string()))
    }

    /// The module that a path means.
    fn way(&mut self, start: Start, path: &[String]) -> Option<Way> {
        let target = start.home.unwrap_or(start.module.target);
        let (first, mut rest) = path.split_first()?;
        let mut way = match plain(first) {
            "crate" => Way::Module(Module::root(target)),
            "self" => Way::Module(start.module.nearest()),
            "super" => {
                let mut module = start.module.nearest();
                module.path.pop()?;
                Way::Module(module)
            }
            // `::name`
            "" => {
                let (package, after) = rest.split_first()?;
                rest = after;
                let root = Module::root(target);
                match self.names.uses_start_at_root {
                    true => self
                        .module_in(&root, plain(package), &root)
                        .or_else(|| self.package(plain(package), target))?,
                    false => self.package(plain(package), target)?,
                }
            }
            name => {
                let mut module = match start.is_use && self.names.uses_start_at_root {
                    true => Module::root(target),
                    false => start.module.clone(),
                };
                let mut found = self.module_in(&module, name, start.module);
                while found.is_none() && module.is_block() {
                    module.path.pop();
                    found = self.module_in(&module, name, start.module);
                }
                found.or_else(|| self.package(name, target))?
            }
        };
        for name in rest {
            let Way::Module(module) = &way else {
                return Some(way);
            };
            way = match plain(name) {
                "super" => {
                    let mut module = module.clone();
                    module.path.pop()?;
                    Way::Module(module)
                }
                name => self.module_in(&module.clone(), name, start.module)?,
            };
        }
        Some(way)
    }

    fn module_in(&mut self, home: &Module, name: &str, viewer: &Module) -> Option<Way> {
        let child = home.child(name);
        if self.contents(&child).is_some() {
            return Some(Way::Module(child));
        }
        let contents = self.contents(home)?;
        let named = contents.imports.get(name).into_iter().flatten();
        for entry in named.chain(&contents.globs) {
            if self.is_there(entry, viewer, home)
                && let Some(Meaning::Way(found)) = self.follow(entry, home, name, false)
            {
                return Some(found);
            }
        }
        None
    }
}
