//! What a path in code means in the standard library.

use std::collections::BTreeMap;

use cargo_toml::Edition;

use super::{StdId, stored::List};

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
    pub(super) roots: BTreeMap<String, StdId>,
    pub(super) modules: List<BTreeMap<String, Vec<NamedItem>>>,
}

/// An item with the name that a module gives it. A name can stand for one in each namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NamedItem {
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

impl Tree {
    /// What the last name of `path` stands for. Nothing if a name is not there.
    pub(super) fn at(&self, path: &[String]) -> &[NamedItem] {
        // ploke calls each name of a prelude this way, also one that came with a later edition.
        if let [library, prelude, version, name] = path
            && prelude == "prelude"
            && version == "v1"
        {
            let last = [library, prelude, LAST_PRELUDE].map(str::to_string);
            return self.module(&last).map_or(&[], |id| self.named(id, name));
        }
        let Some((last, around)) = path.split_last() else {
            return &[];
        };
        self.module(around).map_or(&[], |id| self.named(id, last))
    }

    /// The names in the module at `path`, or none if it is an enum or the like. `None` if nothing is there.
    pub(super) fn inside(&self, path: &[String]) -> Option<Vec<NamedItem>> {
        match self.module(path) {
            Some(id) => {
                let names = self.modules[id.at()].values();
                Some(names.flatten().copied().collect())
            }
            None => (!self.at(path).is_empty()).then(Vec::new),
        }
    }

    fn module(&self, path: &[String]) -> Option<StdId> {
        let (library, names) = path.split_first()?;
        let mut module = *self.roots.get(library)?;
        for name in names {
            let mut inner = self.named(module, name).iter();
            module = inner.find_map(|item| match item {
                NamedItem::Module(id) => Some(*id),
                _ => None,
            })?;
        }
        Some(module)
    }

    fn named(&self, module: StdId, name: &str) -> &[NamedItem] {
        let found = self.modules[module.at()].get(name);
        found.map_or(&[], |found| &found[..])
    }
}
