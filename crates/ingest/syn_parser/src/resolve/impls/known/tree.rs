//! What a path in code means in another package.

use std::collections::BTreeMap;

use cargo_toml::Edition;

use super::{Known, StdId, names::OTHER_NAMES, stored::List};
use crate::resolve::{type_resolution_v2::BUILT_IN, unresolved::outside::FORMAT};

/// The prelude that has all names of the others.
pub(super) const LAST_PRELUDE: &str = "rust_2024";

/// The module of `std::prelude` for an edition.
pub(super) fn prelude_of(edition: Edition) -> &'static str {
    match edition {
        Edition::E2015 => "rust_2015",
        Edition::E2018 => "rust_2018",
        Edition::E2021 => "rust_2021",
        _ => LAST_PRELUDE,
    }
}

/// The modules that others can reach, by their names. The first ones are the roots.
#[derive(Default)]
pub(super) struct Tree {
    /// By the name of the library. The packages that the standard library is made of are in one record.
    pub(super) roots: BTreeMap<String, StdId>,
    pub(super) modules: List<Module>,
}

/// The names in a module that others can use, with where they lead. What a `pub use` brings is followed when the record is
/// made, also into other packages, as in the metadata of rustc.
#[derive(Default)]
pub(super) struct Module {
    /// Of a name without an item, only that it is there is known.
    pub(super) names: BTreeMap<String, Vec<NamedItem>>,
    /// Whether it can have names that are not here: from a macro call, or `pub use other::*` of a package without a record.
    pub(super) is_open: bool,
    /// Whether any other name can be that of a macro, from a package of procedural macros. Those are not listed.
    pub(super) more_macros: bool,
}

/// An item with the name that a module gives it. A name can stand for one in each namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(in crate::resolve::impls) enum NamedItem {
    Module(StdId),
    Type(StdId),
    Trait(StdId),
    /// `Some(..)`, and the name of a struct as a value.
    Constructor(StdId, Option<u32>),
    Function(StdId),
    /// A const or static.
    Value(StdId),
    Macro,
}

impl NamedItem {
    pub(super) fn as_trait(&self) -> Option<StdId> {
        match self {
            NamedItem::Trait(id) => Some(*id),
            _ => None,
        }
    }
}

/// What is at a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum There {
    /// Never empty.
    Items(Vec<NamedItem>),
    /// The package has no such name.
    Nothing,
    /// The package is not read, or something in it that decides this is not.
    Unknown,
}

impl There {
    fn of(items: &[NamedItem]) -> Self {
        match items.is_empty() {
            true => Self::Unknown,
            false => Self::Items(items.to_vec()),
        }
    }
}

impl Known {
    /// What the last name of `path` stands for. Nothing if a name is not there, or not known.
    pub(super) fn at(&self, path: &[String]) -> Vec<NamedItem> {
        match self.there(path) {
            There::Items(items) => items,
            There::Nothing | There::Unknown => Vec::new(),
        }
    }

    pub(super) fn there(&self, path: &[String]) -> There {
        // ploke calls each name of a prelude this way, also one that came with a later edition.
        if let [library, prelude, version, name] = path
            && prelude == "prelude"
            && version == "v1"
            && self.package_of(library) == Some(super::PackageId::STD)
        {
            let last = [library, prelude, LAST_PRELUDE, name].map(|name| name.to_string());
            return self.follow(&last);
        }
        self.follow(path)
    }

    /// Whether the package is read, and has nothing at `path`, in no namespace.
    pub(in crate::resolve::impls) fn is_absent(&self, path: &[String]) -> bool {
        match self.there(path) {
            There::Nothing => true,
            There::Items(_) | There::Unknown => false,
        }
    }

    fn follow(&self, path: &[String]) -> There {
        let Some((library, names)) = path.split_first() else {
            return There::Unknown;
        };
        let of_format = match names {
            [_, _, rest @ ..] if path[..3] == FORMAT => self.of_format().map(|root| (root, rest)),
            _ => None,
        };
        let Some((root, names)) = of_format.or_else(|| Some((self.root(library)?, names))) else {
            return There::Unknown;
        };
        let mut found = There::Items(vec![NamedItem::Module(root)]);
        for (at, name) in names.iter().enumerate() {
            let There::Items(around) = &found else {
                return found;
            };
            // After `use quote::quote`, `quote::ToTokens` is still in the package: nothing is inside of a macro.
            if at > 0 && around.iter().all(|item| *item == NamedItem::Macro) {
                return self.follow(&names[at - 1..]);
            }
            found = self.inside_of(around, name);
        }
        found
    }

    /// What `name` is in what stands in front of it.
    pub(super) fn inside_of(&self, around: &[NamedItem], name: &str) -> There {
        for item in around {
            match *item {
                NamedItem::Module(id) => {
                    let module = self.module(id);
                    return match module.names.get(name) {
                        Some(items) => There::of(items),
                        None if module.is_open => There::Unknown,
                        None if module.more_macros => There::of(&[NamedItem::Macro]),
                        None => There::Nothing,
                    };
                }
                NamedItem::Type(id) => {
                    let mut variants = self.type_of(id).variants.iter().zip(0..);
                    let own = variants.find(|(own, _)| *own == name);
                    // `io::Result::Ok` has the variants of another type, and `Vec::new` is in an impl.
                    return match own {
                        Some((_, at)) => There::of(&[NamedItem::Constructor(id, Some(at))]),
                        None => There::Unknown,
                    };
                }
                _ => {}
            }
        }
        There::Nothing
    }

    pub(super) fn module(&self, id: StdId) -> &Module {
        &self.record(id).tree.modules[id.at()]
    }

    /// The names that `use item::*` brings.
    pub(super) fn names_of(&self, item: NamedItem) -> Vec<&str> {
        match item {
            NamedItem::Module(id) => self.module(id).names.keys().map(String::as_str).collect(),
            NamedItem::Type(id) => self
                .type_of(id)
                .variants
                .iter()
                .map(String::as_str)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether the package is read, and has no type or trait at `path`.
    pub(in crate::resolve::impls) fn has_no_type(&self, path: &[String]) -> bool {
        match self.there(path) {
            // The path that ploke gives to a type that is built in.
            _ if path.starts_with(&BUILT_IN.map(str::to_string)) => false,
            // `use other::*` can also bring a module `u8`, and the type `u8` is meant all the same.
            There::Items(items) => !items
                .iter()
                .any(|item| matches!(item, NamedItem::Type(_) | NamedItem::Trait(_))),
            There::Nothing => true,
            There::Unknown => false,
        }
    }

    /// What `path` means if a name before its last one is at most that of a macro: nothing is inside of a macro, so the name is
    /// that of a package. See [`Self::follow`].
    pub(in crate::resolve::impls) fn behind_macro<'p>(
        &self,
        path: &'p [String],
    ) -> Option<&'p [String]> {
        let is_macro = |at: &usize| match self.there(&path[..*at]) {
            There::Items(items) => items.iter().all(|item| *item == NamedItem::Macro),
            There::Nothing | There::Unknown => false,
        };
        let at = (2..path.len()).find(is_macro)?;
        Some(&path[at - 1..])
    }

    /// The type or trait at `path`, whatever the path.
    pub(in crate::resolve::impls) fn named_by(&self, path: &[String]) -> Option<NamedItem> {
        let mut items = self.at(path).into_iter();
        items.find(|item| matches!(item, NamedItem::Type(_) | NamedItem::Trait(_)))
    }

    /// The module [`FORMAT`]. It is private, so it is a root of its own: no path in a module and no glob import leads to it.
    fn of_format(&self) -> Option<StdId> {
        let package = self.package_of(FORMAT[0])?;
        let roots = &self.record_of(package)?.tree.roots;
        roots.get(&FORMAT.join("::")).copied()
    }

    /// The root module of what code calls `library`.
    pub(super) fn root(&self, library: &str) -> Option<StdId> {
        let package = self.package_of(library)?;
        let roots = &self.record_of(package)?.tree.roots;
        match package {
            super::PackageId::STD => {
                let mut others = OTHER_NAMES.into_iter();
                let other = others.find(|(other, _)| *other == library);
                roots.get(other.map_or(library, |(_, own)| own)).copied()
            }
            // Its own name can be another one.
            _ => roots.values().next().copied(),
        }
    }

    /// The items with a name in the module at `path`, or none if it is an enum or the like, and the names of which nothing
    /// is known, with `*` if there can be more.
    pub(super) fn all_in(&self, path: &[String]) -> (Vec<(&str, NamedItem)>, Vec<&str>) {
        let items = self.at(path);
        let module = items.iter().find_map(|item| match item {
            NamedItem::Module(id) => Some(self.module(*id)),
            _ => None,
        });
        match module {
            Some(module) => {
                let items = module.names.iter();
                let items = items.flat_map(|(name, all)| all.iter().map(|item| (&name[..], *item)));
                (items.collect(), module.unread())
            }
            None if items.is_empty() => (Vec::new(), vec!["*"]),
            None => (Vec::new(), Vec::new()),
        }
    }
}

impl Module {
    fn unread(&self) -> Vec<&str> {
        let unread = self.names.iter().filter(|(_, items)| items.is_empty());
        let unread = unread.map(|(name, _)| &name[..]);
        unread.chain(self.is_open.then_some("*")).collect()
    }
}

impl Tree {
    /// The names in the module at `path` that lead to nothing known, and `*` if there can be more. `None` if there is no such
    /// module in this package.
    pub(super) fn unread_in(&self, path: &[&str]) -> Option<Vec<&str>> {
        let (library, names) = path.split_first()?;
        let mut found = self.roots.get(*library).copied();
        for name in names {
            let inner = found.and_then(|id| self.modules[id.at()].names.get(*name));
            found = inner.into_iter().flatten().find_map(|item| match item {
                NamedItem::Module(id) => Some(*id),
                _ => None,
            });
        }
        Some(self.modules[found?.at()].unread())
    }
}
