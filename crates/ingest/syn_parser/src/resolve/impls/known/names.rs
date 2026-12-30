//! Names between the packages of the standard library, which are followed in memory. For other packages the database does it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ploke_core::IdTrait;
use uuid::Uuid;

use super::{
    super::{Member, OutsideLinks},
    tree::LAST_PRELUDE,
};
use crate::{
    parser::nodes::{
        AnyNodeId, AnyTypeId, AsAnyNodeId, EnumNode, ModuleNodeId, PrimaryNodeId, VariantNodeId,
    },
    resolve::unresolved::{
        Importable, UnresolvedTypeSource,
        outside::{ExportTo, Exports, MoreNames},
    },
};

type Offers<'e> = BTreeMap<&'e str, Vec<&'e ExportTo>>;

/// Packages from crates.io that `std` is made of depend on these. Each has only `pub use core::*;`, or the same of `alloc`.
const OTHER_NAMES: [(&str, &str); 2] = [
    ("rustc_std_workspace_core", "core"),
    ("rustc_std_workspace_alloc", "alloc"),
];

/// What some libraries offer to each other.
pub(super) struct Shelf<'e> {
    roots: HashMap<&'e str, ModuleNodeId>,
    names: HashMap<ModuleNodeId, Offers<'e>>,
    more: HashMap<ModuleNodeId, Vec<&'e MoreNames>>,
    enums: HashMap<PrimaryNodeId, &'e EnumNode>,
}

/// An item, with the namespace in which it has the name.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Named {
    Type(PrimaryNodeId),
    Value(PrimaryNodeId),
    Macro(PrimaryNodeId),
    /// A variant is in both, and here only as a value.
    Variant(VariantNodeId),
}

impl Named {
    /// The ID of the item.
    pub(super) fn id(self) -> AnyNodeId {
        match self {
            Self::Type(id) | Self::Value(id) | Self::Macro(id) => id.as_any(),
            Self::Variant(id) => id.into(),
        }
    }

    fn of(to: &ExportTo) -> Option<Self> {
        Some(match to {
            ExportTo::Type(Importable::Item(id)) => Self::Type(*id),
            ExportTo::Value(Importable::Item(id)) => Self::Value(*id),
            ExportTo::Macro(Importable::Item(id)) => Self::Macro(*id),
            ExportTo::Value(Importable::Variant(id)) => Self::Variant(*id),
            ExportTo::Type(_) | ExportTo::Macro(_) | ExportTo::Outside(_) => return None,
        })
    }

    fn space(self) -> u8 {
        match self {
            Self::Type(_) => 0,
            Self::Value(_) | Self::Variant(_) => 1,
            Self::Macro(_) => 2,
        }
    }
}

/// The paths that are being followed. A `pub use` can lead back to itself through a glob import.
type Open = Vec<(ModuleNodeId, String)>;

impl<'e> Shelf<'e> {
    pub(super) fn new(
        exports: impl IntoIterator<Item = &'e Exports>,
        enums: impl IntoIterator<Item = &'e EnumNode>,
    ) -> Self {
        let mut shelf = Self {
            roots: HashMap::new(),
            names: HashMap::new(),
            more: HashMap::new(),
            enums: HashMap::new(),
        };
        for exports in exports {
            let library = exports.library.iter();
            shelf
                .roots
                .extend(library.map(|(name, root)| (&name[..], *root)));
            for export in &exports.names {
                let names = shelf.names.entry(export.module).or_default();
                names.entry(&export.name).or_default().push(&export.to);
            }
            for (module, more) in &exports.more {
                shelf.more.entry(*module).or_default().push(more);
            }
        }
        for (other, name) in OTHER_NAMES {
            if let Some(root) = shelf.root(name) {
                shelf.roots.insert(other, root);
            }
        }
        let enums = enums.into_iter();
        shelf.enums.extend(enums.map(|node| (node.id.into(), node)));
        shelf
    }

    /// All that `path` means. Nothing if a name in it is not known.
    pub(super) fn at(&self, path: &[String]) -> Vec<Named> {
        let found = self.follow(path, &mut Open::new());
        // ploke calls each name of a prelude this way, also one that came with a later edition. The three packages are all
        // of the latest one.
        if let ([library, prelude, version, name], true) = (path, found.is_empty())
            && prelude == "prelude"
            && version == "v1"
        {
            let path = [library, prelude, LAST_PRELUDE, name].map(str::to_string);
            return self.follow(&path, &mut Open::new());
        }
        found
    }

    fn follow(&self, path: &[String], open: &mut Open) -> Vec<Named> {
        let [library, names @ ..] = path else {
            return Vec::new();
        };
        let Some(root) = self.roots.get(&library[..]) else {
            return Vec::new();
        };
        let mut found = vec![Named::Type((*root).into())];
        for name in names {
            let mut types = found.iter().filter_map(|named| match named {
                Named::Type(id) => Some(*id),
                _ => None,
            });
            found = match types.next() {
                Some(id) => self.inside(id, name, open),
                None => Vec::new(),
            };
        }
        found
    }

    /// What `name` is in a module or an enum.
    fn inside(&self, id: PrimaryNodeId, name: &str, open: &mut Open) -> Vec<Named> {
        if let Some(node) = self.enums.get(&id) {
            let mut variants = node.variants.iter();
            let found = variants.find(|own| own.name == name);
            return found
                .map(|own| Named::Variant(own.id))
                .into_iter()
                .collect();
        }
        let PrimaryNodeId::Module(module) = id else {
            return Vec::new();
        };
        let step = (module, name.to_string());
        if open.contains(&step) {
            return Vec::new();
        }
        open.push(step);
        let mut found = Vec::new();
        let own = self.names.get(&module).and_then(|names| names.get(name));
        for to in own.into_iter().flatten() {
            match to {
                ExportTo::Outside(path) => found.extend(self.follow(path, open)),
                to => found.extend(Named::of(to)),
            }
        }
        // A name of the module itself comes before the same one of a glob import, in each namespace.
        let own: Vec<u8> = found.iter().map(|named| named.space()).collect();
        for target in self.globs_of(module, open) {
            let more = self.inside(target, name, open).into_iter();
            found.extend(more.filter(|named| !own.contains(&named.space())));
        }
        open.pop();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The modules and enums that `pub use path::*` in `module` opens.
    fn globs_of(&self, module: ModuleNodeId, open: &mut Open) -> Vec<PrimaryNodeId> {
        let mut targets = Vec::new();
        for more in self.more.get(&module).into_iter().flatten() {
            if let MoreNames::Glob(path) = more {
                let found = self.follow(path, open).into_iter();
                targets.extend(found.filter_map(|named| match named {
                    Named::Type(id) => Some(id),
                    _ => None,
                }));
            }
        }
        targets
    }

    pub(super) fn root(&self, library: &str) -> Option<ModuleNodeId> {
        self.roots.get(library).copied()
    }

    /// Every name in `module` that others can use.
    pub(super) fn names_in(&self, module: ModuleNodeId) -> BTreeMap<String, Vec<Named>> {
        let mut names = BTreeSet::new();
        self.add_names(module.into(), &mut names, &mut BTreeSet::new());
        let named = names.into_iter().map(|name| {
            let found = self.inside(module.into(), name, &mut Open::new());
            (name.to_string(), found)
        });
        named.collect()
    }

    fn add_names<'s>(
        &'s self,
        id: PrimaryNodeId,
        names: &mut BTreeSet<&'s str>,
        seen: &mut BTreeSet<PrimaryNodeId>,
    ) {
        if !seen.insert(id) {
            return;
        }
        if let Some(node) = self.enums.get(&id) {
            names.extend(node.variants.iter().map(|own| &own.name[..]));
        }
        if let PrimaryNodeId::Module(module) = id {
            names.extend(
                self.names
                    .get(&module)
                    .into_iter()
                    .flat_map(|own| own.keys()),
            );
            for target in self.globs_of(module, &mut Open::new()) {
                self.add_names(target, names, seen);
            }
        }
    }

    /// Where each name leads that `member` uses of the other libraries.
    pub(super) fn links_of(&self, member: &Member<'_>) -> OutsideLinks {
        let mut paths: HashMap<Uuid, Vec<&Vec<String>>> = HashMap::new();
        for target in &member.targets {
            for missed in &target.report.unresolved {
                let source = match missed.source {
                    UnresolvedTypeSource::Ordinary(id) => AnyTypeId::from(id),
                    UnresolvedTypeSource::Trait(id) => id.into(),
                    UnresolvedTypeSource::Macro(_) => continue,
                };
                paths
                    .entry(source.uuid())
                    .or_default()
                    .extend(&missed.outside);
            }
            for (import, path) in target.scopes.names_outside() {
                let source = AnyNodeId::from(import).uuid();
                paths.entry(source).or_default().push(path);
            }
        }
        let mut links = OutsideLinks::default();
        for (source, paths) in paths {
            // Several paths of one name come from glob imports, and only one of these has it.
            let found = paths.into_iter().map(|path| self.at(path));
            let mut found: Vec<_> = found.filter(|found| !found.is_empty()).collect();
            found.dedup();
            if let [found] = &found[..] {
                let ids = found.iter().map(|named| named.id().uuid());
                links.items.insert(source, ids.collect());
            }
        }
        links
    }
}
