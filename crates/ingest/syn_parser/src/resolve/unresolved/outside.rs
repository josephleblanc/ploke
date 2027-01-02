//! What a package names of others, and what it offers to them.
//!
//! Packages are parsed alone, so a link between two of them is made later, from what is collected here: on one side the
//! paths that lead out, on the other the names of the library that `pub` lets others see. rustc keeps the same list in
//! the metadata of a crate, so that reading a name of it does not need its source.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use super::*;
use crate::parser::code::Front;
use crate::parser::expand::BUILT_IN;

pub use crate::parser::expand::{Dependency, DependencyKind, PackageSource};
use crate::parser::nodes::MacroKind;

/// A path that starts with the name of a dependency: `["serde", "de", "Error"]`.
pub type OutsidePath = Vec<String>;

/// What `format_args!` makes names items of this module. It is private, and rustc does not ask that of its own macros: for it
/// they are language items.
pub(crate) const FORMAT: [&str; 3] = ["core", "fmt", "rt"];

/// The names of a library that other packages can use.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Exports {
    /// The name of the library and its root module.
    pub library: Option<(String, ModuleNodeId)>,
    pub names: Vec<Export>,
    pub more: Vec<(ModuleNodeId, MoreNames)>,
}

/// A name in a module that others can reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub module: ModuleNodeId,
    pub name: String,
    pub to: ExportTo,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExportTo {
    Type(Importable),
    Value(Importable),
    Macro(Importable),
    /// `pub use other::Name`. What kinds of items that brings is known only to the other package.
    Outside(OutsidePath),
    /// The module has this name, and others get nothing by it: also not what `pub use other::*` would bring by this name.
    /// Listed only beside such a glob import, or if something that is not read can have the name as a value or macro.
    Hidden(Hidden),
}

/// `use path::*`, where `path` leads to another package.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct OutsideGlob {
    pub path: OutsidePath,
    /// The names that it does not bring, as there is another one in front of it.
    pub without: Vec<(String, Hidden)>,
}

impl OutsideGlob {
    /// For a path that can be anything.
    pub(in crate::resolve) fn all(path: OutsidePath) -> Self {
        Self {
            path,
            without: Vec::new(),
        }
    }

    /// Puts other names in the place of those that its paths have.
    pub(in crate::resolve) fn set_names(&mut self, here: &impl Fn(&[String]) -> Vec<String>) {
        self.path = here(&self.path);
        for (_, hidden) in &mut self.without {
            if let Hidden::Outside(path) = hidden {
                *path = here(path);
            }
        }
    }

    /// Whether it does not bring the trait `name`. `is_type`: whether there is a type, trait or module at a path of another
    /// package. `None` if that is not known.
    pub(in crate::resolve) fn hides(
        &self,
        name: &str,
        is_type: impl Fn(&[String]) -> Option<bool>,
    ) -> Option<bool> {
        let all = self.without.iter().filter(|(own, _)| own == name);
        let mut found = Some(false);
        for (_, hidden) in all {
            let is_hidden = match hidden {
                Hidden::In(namespace) => Some(*namespace == Namespace::Type),
                // `use other::Glow;` beside `use other::*;`
                Hidden::Outside(path) => match path.split_last() {
                    Some((last, around)) if last == name && *around == self.path[..] => Some(true),
                    _ => is_type(path),
                },
                Hidden::Unsure => None,
            };
            match is_hidden {
                Some(true) => return Some(true),
                Some(false) => {}
                None => found = None,
            }
        }
        found
    }
}

/// Where a name hides that of a glob import.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hidden {
    In(Namespace),
    /// `use other::Name`, in each namespace in which that is something.
    Outside(OutsidePath),
    /// It hides it from only some of the glob imports, or perhaps it does not.
    Unsure,
}

/// What can give a module names that are not listed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum MoreNames {
    /// `pub use other::*`
    Glob(OutsidePath),
    /// A macro call that is not expanded, or an item that is not read.
    Macro,
    /// A macro call that is not expanded, and makes no item with a name as far as ploke knows the macro. So it hides none.
    OnlyImpls,
}

type Offered = BTreeMap<String, Vec<ExportTo>>;

/// What others get by the names of a module.
#[derive(Default, Clone)]
struct Offers {
    names: Offered,
    more: Vec<MoreNames>,
    /// The paths of `pub use other::*`, each with the names that others do not get by it.
    globs: Vec<(OutsidePath, BTreeSet<(String, Hidden)>)>,
}

impl Offers {
    /// Puts the names that others do not get among the others.
    fn with_hidden(mut self) -> (Offered, Vec<MoreNames>) {
        // The same package can be there twice. What one of the two imports brings is not hidden.
        let mut globs: BTreeMap<OutsidePath, BTreeSet<(String, Hidden)>> = BTreeMap::new();
        for (path, names) in self.globs {
            match globs.entry(path) {
                Entry::Vacant(free) => {
                    free.insert(names);
                }
                Entry::Occupied(mut known) => known.get_mut().retain(|name| names.contains(name)),
            }
        }
        let mut hides: BTreeMap<_, usize> = BTreeMap::new();
        for name in globs.values().flatten() {
            *hides.entry(name.clone()).or_default() += 1;
        }
        let all = globs.len();
        for ((name, hidden), count) in hides {
            let targets = self.names.entry(name).or_default();
            // A name that this module offers itself comes before all glob imports.
            let is_offered = targets.iter().any(|to| match (to, &hidden) {
                (ExportTo::Type(_), Hidden::In(namespace)) => *namespace == Namespace::Type,
                (ExportTo::Value(_), Hidden::In(namespace)) => *namespace == Namespace::Value,
                (ExportTo::Macro(_), Hidden::In(namespace)) => *namespace == Namespace::Macro,
                (ExportTo::Outside(path), Hidden::Outside(hidden)) => path == hidden,
                _ => false,
            });
            let hidden = match count == all {
                true => ExportTo::Hidden(hidden),
                false => ExportTo::Hidden(Hidden::Unsure),
            };
            if !is_offered && !targets.contains(&hidden) {
                targets.push(hidden);
            }
        }
        self.names.retain(|_, targets| !targets.is_empty());
        self.more.extend(globs.into_keys().map(MoreNames::Glob));
        self.more.sort_unstable();
        self.more.dedup();
        (self.names, self.more)
    }
}

impl<'a> ModuleNames<'a> {
    /// The paths in dependencies that `path`, written in `user`, can mean. Empty if it stays in the package or leads to
    /// the standard library. There are several only if the name can come from more than one glob import, or from one and
    /// the prelude of `std`.
    ///
    /// Asked only for a path that has no link in the package. `skip` is as in [`Self::explain`].
    pub(in crate::resolve) fn outside(
        &'a self,
        user: Place<'a>,
        path: &[String],
        skip: Option<ImportNodeId>,
        namespaces: &[Namespace],
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let found = self.outside_or_std(user, path, skip, namespaces)?;
        let mut names = found.iter().map(|path| &path[0]);
        match names.any(|name| user.has_dependency(name)) {
            true => Ok(found),
            false => Ok(Vec::new()),
        }
    }

    /// The same, with paths that lead to the standard library.
    pub(in crate::resolve) fn outside_or_std(
        &'a self,
        user: Place<'a>,
        path: &[String],
        skip: Option<ImportNodeId>,
        namespaces: &[Namespace],
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let mut open = skip.into_iter().collect();
        let asked = (path, skip.is_some());
        let mut found = self.outside_paths(user, asked, namespaces, &mut open)?;
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// As [`Self::outside`], also for a path that leads to the standard library.
    pub(in crate::resolve) fn all_outside(
        &'a self,
        user: Place<'a>,
        path: &[String],
        namespaces: &[Namespace],
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let mut found =
            self.outside_paths(user, (path, false), namespaces, &mut FxHashSet::default())?;
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// The paths in other packages at which a type can be that the built-in type `name`, written in `user`, gives way to:
    /// `use other::*` comes before the types of the language. An item or a `use` with the name comes before both. It is not
    /// here, as this is asked only for a name that means no such item. `std` has no types with these names.
    pub(in crate::resolve) fn in_place_of_built_in(
        &'a self,
        user: Place<'a>,
        name: &str,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let place = user.definition();
        let (mut found, mut open) = (Vec::new(), FxHashSet::default());
        self.outside_globs(
            place,
            &[user],
            &mut Ways::new(FxHashSet::default()),
            &mut open,
            &mut found,
        )?;
        // The packages of `std` depend on each other.
        let context = self.index.graph.crate_context.as_ref();
        let is_std = context.is_some_and(|context| context.cfg.is_std());
        found.retain(|path| {
            let is_of_std = is_std && BUILT_IN.contains(&path[0].as_str());
            !is_of_std && user.has_dependency(&path[0])
        });
        found
            .iter_mut()
            .for_each(|path| path.push(name.to_string()));
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }

    /// `open` has the imports whose own paths are being followed. `is_use`: it is the path of an import. The order is that of
    /// [`Self::first_word`].
    fn outside_paths(
        &'a self,
        user: Place<'a>,
        (path, is_use): (&[String], bool),
        namespaces: &[Namespace],
        open: &mut FxHashSet<ImportNodeId>,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let user = match is_use {
            true => user.asking(AskedBy::Use),
            false => user,
        };
        let mut place = user;
        let mut rest = path;
        let mut is_first = true;
        let (front, names) = Front::of(path);
        match front {
            Front::Nothing => {}
            Front::Colons => {
                place = self.at(self.tree.root());
                rest = names;
                if !self.tree.paths_from_root()
                    && let Some((name, inside)) = names.split_first()
                {
                    if self.package_perhaps_there(name).is_some() {
                        return Ok(Vec::new());
                    }
                    match self.crate_root(name) {
                        Some(root) => (place, rest, is_first) = (root, inside, false),
                        None => return Ok(vec![without_self(names)]),
                    }
                }
            }
            Front::Crate => {
                let Some((name, inside)) = names.split_first() else {
                    return Ok(Vec::new());
                };
                match self.library_root(name) {
                    Some(root) => (place, rest, is_first) = (root, inside, false),
                    None => return Ok(vec![without_self(names)]),
                }
            }
        }
        while let [keyword, after @ ..] = rest
            && matches!(keyword.as_str(), "crate" | "self" | "super")
        {
            is_first = false;
            place = match keyword.as_str() {
                "crate" => self.at(self.tree.root()),
                "super" => match self.tree.get_parent_module_id(place.module) {
                    Some(parent) => self.at(parent),
                    None => return Ok(Vec::new()),
                },
                _ => self.at(place.module),
            };
            rest = after;
        }

        while let [name, after @ ..] = rest {
            place = place.definition();
            let user = user.at_name(path.len() - rest.len());
            let is_last = after.iter().all(|name| name == "self");
            let namespaces = match is_last {
                true => namespaces,
                false => &[Namespace::Type],
            };
            let mut found = Vec::new();
            let mut inner = None;
            let mut is_imported = false;
            for namespace in namespaces {
                // Only the import that is asked about is left out: the path of another may go through it.
                for binding in place.lookup_beside(name, *namespace, user, open)? {
                    if binding.is_undecided() {
                        return Ok(Vec::new());
                    }
                    if let Importable::Item(PrimaryNodeId::Import(id)) = binding.id
                        && binding.is_open()
                    {
                        found.extend(self.ends_of(id, open)?);
                        is_imported = true;
                    }
                    inner = inner.or(binding.items.iter().find_map(|(names, id)| match id {
                        Importable::Item(PrimaryNodeId::Module(id)) => Some(names.at(*id)),
                        _ => None,
                    }));
                }
            }
            if !is_last && let Some(inner) = inner {
                place = inner;
                rest = after;
                is_first = false;
                continue;
            }
            // The import comes before every other way to the name, and nobody knows where it leads.
            if found.is_empty() && is_imported {
                return Ok(found);
            }
            let is_first = std::mem::take(&mut is_first);
            if found.is_empty() && is_first && self.package_perhaps_there(name).is_some() {
                return Ok(Vec::new());
            }
            let mut packages = Vec::new();
            let root = self.crate_root(name).filter(|_| is_first);
            if found.is_empty() && is_first && root.is_none() {
                let declared = self.at(self.tree.root()).named(name, user);
                let mut declared = declared.filter_map(|id| match id {
                    PrimaryNodeId::Import(id) => self.import(id),
                    _ => None,
                });
                // Known in the whole package, as in rustc.
                if let Some(line) = declared.find(|import| import.is_extern_crate()) {
                    packages.push(line.source_path().to_vec());
                } else if self.is_crate_name(name) {
                    packages.push(vec![name.clone()]);
                }
            }
            let is_package = root.is_some() || !packages.is_empty();
            if found.is_empty() && !(is_use && is_package) {
                let mut globs = Vec::new();
                let mut ways = Ways::new(FxHashSet::default());
                if !self.outside_globs(place, &[user], &mut ways, open, &mut globs)? {
                    return Ok(Vec::new());
                }
                found.extend(globs.into_iter().map(|mut path| {
                    path.push(name.clone());
                    path
                }));
                // Without such a name in a glob import, it is that of the prelude.
                let is_value = is_last
                    && namespaces.contains(&Namespace::Value)
                    && PRELUDE_VALUES.contains(&name.as_str());
                let is_prelude = is_value || PRELUDE.contains(&name.as_str());
                if is_first && !is_package && is_prelude {
                    found.push(["std", "prelude", "v1", name].map(str::to_string).to_vec());
                }
            }
            if let Some(root) = root {
                if found.is_empty() {
                    place = root;
                    rest = after;
                    continue;
                }
                // The other packages know the library by its name. For this crate itself there is no such path.
                let library = self.index.own_library.iter();
                match library.filter(|_| !root.is_in(self)).next() {
                    Some(library) => packages.push(vec![library.clone()]),
                    None => return Ok(Vec::new()),
                }
            }
            found.append(&mut packages);
            for path in &mut found {
                path.extend(without_self(after));
            }
            return Ok(found);
        }
        Ok(Vec::new())
    }

    /// Where the import `id`, which leads to no item of the package, ends in others.
    pub(in crate::resolve) fn ends_of_import(
        &'a self,
        id: ImportNodeId,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        self.ends_of(id, &mut FxHashSet::default())
    }

    fn ends_of(
        &'a self,
        id: ImportNodeId,
        open: &mut FxHashSet<ImportNodeId>,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        if !open.insert(id) {
            return Ok(Vec::new());
        }
        let names = self.target_of(id);
        let mut found = Vec::new();
        let sources = names.sources_of(id);
        for source in &sources {
            if let Importable::Item(PrimaryNodeId::Import(source)) = source {
                found.extend(names.ends_of(*source, open)?);
            }
        }
        if sources.is_empty() {
            found = names.outside_of_import(id, open)?;
        }
        open.remove(&id);
        Ok(found)
    }

    fn outside_of_import(
        &'a self,
        id: ImportNodeId,
        open: &mut FxHashSet<ImportNodeId>,
    ) -> Result<Vec<OutsidePath>, SynParserError> {
        let (Some(import), Some(home)) = (self.import(id), self.homes.get(&id.into())) else {
            return Ok(Vec::new());
        };
        if import.is_extern_crate() {
            return Ok(vec![import.source_path().to_vec()]);
        }
        let base = self.base_of(*home, import);
        self.outside_paths(base, (import.source_path(), true), &Namespace::ALL, open)
    }

    /// Where the path of `import`, written in `module`, starts to be looked up.
    pub(in crate::resolve) fn base_of(
        &'a self,
        module: ModuleNodeId,
        import: &ImportNode,
    ) -> Place<'a> {
        match self.tree.paths_from_root() {
            true => self.at(self.tree.import_base(module, import)),
            false => self.around(import.id.into(), module),
        }
    }

    /// The modules of other packages of which a glob import brings `user` names in `place`, or in what is around that block. `None`
    /// if one of the glob imports is perhaps not there.
    pub(in crate::resolve) fn brought_from_outside(
        &'a self,
        place: Place<'a>,
        user: Place<'a>,
    ) -> Result<Option<Vec<OutsidePath>>, SynParserError> {
        let mut ways = Ways::new(FxHashSet::default());
        let mut open = FxHashSet::default();
        let mut found = Vec::new();
        let place = place.definition();
        let is_sure = self.outside_globs(place, &[user], &mut ways, &mut open, &mut found)?;
        Ok(is_sure.then_some(found))
    }

    /// Whether there can be such names.
    pub(super) fn has_outside_globs(
        &'a self,
        place: Place<'a>,
        user: Place<'a>,
    ) -> Result<bool, SynParserError> {
        let found = self.brought_from_outside(place, user)?;
        Ok(found.is_none_or(|found| !found.is_empty()))
    }

    /// The modules of dependencies whose names are also names of `place`. `false` if one of them is perhaps not there.
    fn outside_globs(
        &'a self,
        place: Place<'a>,
        users: &[Place<'a>],
        ways: &mut Ways<'a>,
        open: &mut FxHashSet<ImportNodeId>,
        found: &mut Vec<OutsidePath>,
    ) -> Result<bool, SynParserError> {
        let mut is_sure = true;
        let inner_users = through(users, place);
        for glob in place.globs(users[0]) {
            if open.contains(&glob)
                || !place.is_visible(glob.into(), users)?
                || !ways.enter(glob, &inner_users)
            {
                continue;
            }
            match place.names.read_by(glob) {
                Some(inner) => {
                    is_sure &= self.outside_globs(inner, &inner_users, ways, open, found)?;
                }
                None => {
                    open.insert(glob);
                    found.extend(place.names.outside_of_import(glob, open)?);
                    open.remove(&glob);
                    is_sure &= place.names.undecided_glob(glob, users[0]).is_none();
                }
            }
        }
        match place.outer() {
            Some(outer) => Ok(is_sure & self.outside_globs(outer, users, ways, open, found)?),
            None => Ok(is_sure),
        }
    }

    /// What the library offers. `self` has its names.
    pub(crate) fn exports(&'a self) -> Result<Exports, SynParserError> {
        let root = self.at(self.tree.root()).definition();
        let library = self.index.own_library.clone();
        let mut exports = Exports {
            library: library.map(|name| (name, root.module)),
            ..Exports::default()
        };
        let mut seen = FxHashSet::from_iter([root.module]);
        let mut open = vec![root];
        if self.index.is_std() && self.index.own_library.as_deref() == Some(FORMAT[0]) {
            let mut modules = self.tree.modules().values();
            let of_format = modules.find(|own| {
                let names = own.path.iter().skip(1);
                !own.is_decl() && names.eq(FORMAT[1..].iter())
            });
            open.extend(of_format.map(|own| self.at(own.id)));
        }
        while let Some(place) = open.pop() {
            let offers = self.offered_by(place, &mut FxHashMap::default())?;
            let (mut offered, more) = offers.with_hidden();
            if place.module == root.module {
                self.add_macros(&mut offered);
            }
            let more = more.into_iter().map(|more| (place.module, more));
            exports.more.extend(more);
            for (name, mut targets) in offered {
                targets.sort_unstable();
                targets.dedup();
                for to in targets {
                    if let ExportTo::Type(Importable::Item(PrimaryNodeId::Module(id))) = to
                        && seen.insert(id)
                    {
                        open.push(self.at(id));
                    }
                    exports.names.push(Export {
                        module: place.module,
                        name: name.clone(),
                        to,
                    });
                }
            }
        }
        exports.names.sort_unstable_by(|a, b| {
            let key = |export: &Export| (export.module, export.name.clone(), export.to.clone());
            key(a).cmp(&key(b))
        });
        exports.more.sort_unstable();
        Ok(exports)
    }

    /// The `pub` names of a module, with those that its glob imports bring. `known` has the modules that were asked before,
    /// and nothing for those that are being asked: modules can bring each other's names.
    fn offered_by(
        &'a self,
        place: Place<'a>,
        known: &mut FxHashMap<ModuleNodeId, Offers>,
    ) -> Result<Offers, SynParserError> {
        if let Some(known) = known.get(&place.module) {
            return Ok(known.clone());
        }
        known.insert(place.module, Offers::default());
        let Offers {
            names: mut offered,
            mut more,
            mut globs,
        } = Offers::default();
        let user = self.at(self.tree.root()).from_outside();
        let is_public = |id: PrimaryNodeId| {
            let named = self.index.items.get(&id);
            named.is_some_and(|named| *named.visibility == VisibilityKind::Public)
        };
        let has_unread = self.index.hides_globs.contains(&place.module);
        if has_unread {
            more.push(MoreNames::Macro);
        } else if self.index.with_unread.contains(&place.module) {
            more.push(MoreNames::OnlyImpls);
        }
        // A name of the module hides the same name of a glob import, also if others cannot see it.
        let mut hidden: FxHashSet<(&str, Option<Namespace>)> = FxHashSet::default();
        // Those that others cannot see. They matter only beside a glob import.
        let mut private: BTreeSet<(String, Hidden)> = BTreeSet::new();
        let has_globs = place.globs(user).into_iter().any(|id| is_public(id.into()));
        for (name, ids) in place.all_named(user) {
            let ids: Vec<_> = ids.collect();
            for id in &ids {
                if let PrimaryNodeId::Macro(own) = id
                    && let Some(node) = self.index.macro_rules.get(own)
                    && self.index.is_item_macro(node)
                    && node.is_exported()
                {
                    hidden.insert((name, Some(Namespace::Macro)));
                    let targets = offered.entry(name.to_string()).or_default();
                    targets.push(ExportTo::Macro(Importable::Item(*id)));
                }
            }
            // Other macros are not items of their module: see `add_macros`.
            let ids = ids
                .into_iter()
                .filter(|id| !matches!(id, PrimaryNodeId::Macro(_)));
            for id in ids.filter(|id| !self.is_off_for_others(*id)) {
                let mut is_outside = false;
                for namespace in Namespace::ALL {
                    let Some(binding) = self.binding(id, namespace, user, 0)? else {
                        continue;
                    };
                    if binding.is_undecided() {
                        match namespace {
                            // A trait or module can be what has this name, and who asks for those takes what is listed as all.
                            Namespace::Type => more.push(MoreNames::Macro),
                            // A `use` with a name brings this one name, in each namespace in which something has it
                            // (`ImportKind::Single` in `rustc_resolve/src/imports.rs`). So the module has no more names by it.
                            // Who asks for a value and gets no more than a type leaves the use open, and macros are looked for elsewhere.
                            Namespace::Value | Namespace::Macro => {
                                let targets = offered.entry(name.to_string()).or_default();
                                targets.push(ExportTo::Hidden(Hidden::Unsure));
                            }
                        }
                        hidden.insert((name, None));
                        private.insert((name.to_string(), Hidden::Unsure));
                    }
                    is_outside |= binding.is_open();
                    hidden.insert((name, Some(namespace)));
                    let sight = self.sight_of(id, namespace, user)?;
                    if sight == Sight::Unknown {
                        more.push(MoreNames::Macro);
                        private.insert((name.to_string(), Hidden::Unsure));
                    }
                    if sight == Sight::No && !(binding.is_open() && binding.items.is_empty()) {
                        private.insert((name.to_string(), Hidden::In(namespace)));
                    }
                    if sight == Sight::Yes {
                        let items = binding.items.iter();
                        let items = items.map(|(names, id)| names.defined(*id));
                        let targets = offered.entry(name.to_string()).or_default();
                        targets.extend(items.map(|item| in_namespace(namespace, item)));
                    }
                }
                if let (true, PrimaryNodeId::Import(import)) = (is_outside, id) {
                    hidden.insert((name, None));
                    if !is_public(id) && has_globs {
                        let ends = self.ends_of(import, &mut FxHashSet::default())?;
                        let is_unsure = ends.is_empty().then_some(Hidden::Unsure);
                        let hides = ends.into_iter().map(Hidden::Outside).chain(is_unsure);
                        private.extend(hides.map(|hides| (name.to_string(), hides)));
                    } else if is_public(id) {
                        let ends = self.ends_of(import, &mut FxHashSet::default())?;
                        let targets = offered.entry(name.to_string()).or_default();
                        targets.extend(ends.into_iter().map(ExportTo::Outside));
                    }
                }
            }
        }
        for glob in place.globs(user) {
            if !is_public(glob.into()) || self.is_off_for_others(glob.into()) {
                continue;
            }
            if self.undecided_glob(glob, user).is_some() {
                more.push(MoreNames::Macro);
                continue;
            }
            let Some(inner) = self.read_by(glob) else {
                // `pub use Mode::*;`
                for source in self.target_of(glob).sources_of(glob) {
                    let Importable::Variant(id) = source else {
                        continue;
                    };
                    let Some((_, node)) = self.index.variants.get(&id) else {
                        continue;
                    };
                    for namespace in Namespace::ALL {
                        let is_hidden = hidden.contains(&(node.name.as_str(), Some(namespace)));
                        if !is_hidden
                            && self.variant(id, namespace).is_some()
                            && self.sees_variant(id, namespace, user)? == Sight::Yes
                        {
                            if has_unread {
                                private.insert((node.name.clone(), Hidden::Unsure));
                                continue;
                            }
                            let targets = offered.entry(node.name.clone()).or_default();
                            targets.push(in_namespace(namespace, source));
                        }
                    }
                }
                let ends = self.outside_of_import(glob, &mut FxHashSet::from_iter([glob]))?;
                globs.extend(ends.into_iter().map(|path| (path, BTreeSet::new())));
                continue;
            };
            if inner.names.is_off_for_others(inner.module.into()) {
                continue;
            }
            let inner = self.offered_by(inner, known)?;
            more.extend(inner.more);
            globs.extend(inner.globs);
            for (name, targets) in inner.names {
                // As in `lookup_once`: an item that is not read would hide it.
                if has_unread {
                    if !hidden.iter().any(|(own, _)| *own == name) {
                        private.insert((name, Hidden::Unsure));
                    }
                    continue;
                }
                let targets = targets.into_iter().filter(|to| {
                    let namespace = match to {
                        ExportTo::Type(_) => Some(Namespace::Type),
                        ExportTo::Value(_) => Some(Namespace::Value),
                        ExportTo::Macro(_) => Some(Namespace::Macro),
                        ExportTo::Outside(_) | ExportTo::Hidden(_) => None,
                    };
                    !hidden.contains(&(name.as_str(), namespace))
                });
                let targets: Vec<_> = targets.collect();
                offered.entry(name).or_default().extend(targets);
            }
        }
        offered.retain(|_, targets| !targets.is_empty());
        for (_, names) in &mut globs {
            names.extend(private.iter().cloned());
        }
        let offers = Offers {
            names: offered,
            more,
            globs,
        };
        known.insert(place.module, offers.clone());
        Ok(offers)
    }

    /// For `mod name;`, the module of the file.
    fn defined(&'a self, id: Importable) -> Importable {
        match id {
            Importable::Item(PrimaryNodeId::Module(module)) => {
                Importable::Item(self.at(module).definition().module.into())
            }
            _ => id,
        }
    }

    /// `#[macro_export]` puts a macro into the root, wherever it stands. Procedural macros are always there.
    fn add_macros(&self, offered: &mut Offered) {
        let macros = self.index.graph.macros().iter();
        let is_there = |id| self.has(id) && !self.is_off_for_others(id);
        let macros = macros.filter(|node| !self.index.is_item_macro(node));
        for node in macros.filter(|node| is_there(node.id.into())) {
            let is_procedural = matches!(node.kind, MacroKind::ProcedureMacro { .. });
            if (is_procedural || node.is_exported())
                && let Some(name) = node.name_for_users()
            {
                let targets = offered.entry(name.to_string()).or_default();
                targets.push(ExportTo::Macro(Importable::Item(node.id.into())));
            }
        }
    }
}

fn in_namespace(namespace: Namespace, item: Importable) -> ExportTo {
    match namespace {
        Namespace::Type => ExportTo::Type(item),
        Namespace::Value => ExportTo::Value(item),
        Namespace::Macro => ExportTo::Macro(item),
    }
}

/// `use lamp::{self}` names `lamp`.
fn without_self(path: &[String]) -> OutsidePath {
    path.iter()
        .filter(|name| *name != "self")
        .cloned()
        .collect()
}
