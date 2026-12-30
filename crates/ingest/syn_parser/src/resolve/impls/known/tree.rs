//! What a path in code means in the standard library.

use std::collections::BTreeMap;

use super::StdId;

/// The modules that others can reach, by their names. The first ones are the roots.
#[derive(Default)]
pub(super) struct Tree {
    pub(super) roots: BTreeMap<String, u32>,
    pub(super) modules: Vec<BTreeMap<String, Vec<NamedItem>>>,
}

/// An item with the name that a module gives it. A name can stand for one in each namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NamedItem {
    Module(u32),
    Type(StdId),
    Trait(StdId),
    /// `Some(..)`, and the name of a struct as a value.
    Constructor(StdId, Option<u32>),
    Function(u32),
    /// A const or static.
    Value(u32),
    Macro,
}

impl Tree {
    /// What the last name of `path` stands for. Nothing if a name is not there.
    pub(super) fn at(&self, path: &[String]) -> &[NamedItem] {
        let [library, names @ .., last] = path else {
            return &[];
        };
        let Some(root) = self.roots.get(library) else {
            return &[];
        };
        let mut module = *root;
        for name in names {
            let mut inner = self.named(module, name).iter();
            let inner = inner.find_map(|item| match item {
                NamedItem::Module(id) => Some(*id),
                _ => None,
            });
            match inner {
                Some(inner) => module = inner,
                None => return &[],
            }
        }
        self.named(module, last)
    }

    fn named(&self, module: u32, name: &str) -> &[NamedItem] {
        let found = self.modules[module as usize].get(name);
        found.map_or(&[], |found| &found[..])
    }
}
