//! Where the names of the packages lead that a record is made of: to each other, and into the records of the packages below
//! them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ploke_core::IdTrait;
use uuid::Uuid;

use super::{
    super::{Member, OutsideLinks, is_of_std},
    Known,
    tree::{LAST_PRELUDE, NamedItem, There},
};
use crate::{
    parser::nodes::{
        AnyNodeId, AnyTypeId, AsAnyNodeId, EnumNode, ModuleNodeId, PrimaryNodeId, VariantNodeId,
    },
    resolve::unresolved::{
        Importable, Namespace, UnresolvedTypeSource,
        outside::{ExportTo, Exports, Hidden, MoreNames},
    },
};

type Offers<'e> = BTreeMap<&'e str, Vec<&'e ExportTo>>;

/// Packages from crates.io that `std` is made of depend on these. Each has only `pub use core::*;`, or the same of `alloc`.
pub(super) const OTHER_NAMES: [(&str, &str); 2] = [
    ("rustc_std_workspace_core", "core"),
    ("rustc_std_workspace_alloc", "alloc"),
];

/// What some libraries offer to each other.
pub(super) struct Shelf<'e> {
    /// The packages below, if there are any.
    below: Option<&'e Known>,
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
    /// An item of a package below.
    Below(NamedItem),
}

impl Named {
    /// The ID of the item. One of a package below has none.
    pub(super) fn id(self) -> Option<AnyNodeId> {
        match self {
            Self::Type(id) | Self::Value(id) | Self::Macro(id) => Some(id.as_any()),
            Self::Variant(id) => Some(id.into()),
            Self::Below(_) => None,
        }
    }

    fn of(to: &ExportTo) -> Option<Self> {
        Some(match to {
            ExportTo::Type(Importable::Item(id)) => Self::Type(*id),
            ExportTo::Value(Importable::Item(id)) => Self::Value(*id),
            ExportTo::Macro(Importable::Item(id)) => Self::Macro(*id),
            ExportTo::Value(Importable::Variant(id)) => Self::Variant(*id),
            ExportTo::Type(_) | ExportTo::Macro(_) | ExportTo::Outside(_) | ExportTo::Hidden(_) => {
                return None;
            }
        })
    }

    fn space(self) -> Namespace {
        match self {
            Self::Type(_) => Namespace::Type,
            Self::Value(_) | Self::Variant(_) => Namespace::Value,
            Self::Macro(_) => Namespace::Macro,
            Self::Below(item) => match item {
                NamedItem::Module(_) | NamedItem::Type(_) | NamedItem::Trait(_) => Namespace::Type,
                NamedItem::Constructor(..) | NamedItem::Function(_) | NamedItem::Value(_) => {
                    Namespace::Value
                }
                NamedItem::Macro => Namespace::Macro,
            },
        }
    }

    /// Whether other names can be in it. A trait has some too, but no path ends in one of these.
    fn is_place(self) -> bool {
        matches!(
            self,
            Self::Type(_) | Self::Below(NamedItem::Module(_) | NamedItem::Type(_))
        )
    }
}

/// The paths that are being followed. A `pub use` can lead back to itself through a glob import.
type Open = Vec<(ModuleNodeId, String)>;

/// What is at a path, and whether it can be more. Made only in this file, so that nobody who asks loses the doubt.
#[derive(Default)]
pub(super) struct Found {
    pub(super) named: Vec<Named>,
    /// Whether it can be more than that.
    is_open: bool,
}

impl Found {
    fn all(named: Vec<Named>) -> Self {
        Self {
            named,
            is_open: false,
        }
    }

    fn unknown() -> Self {
        Self {
            named: Vec::new(),
            is_open: true,
        }
    }

    fn of(there: There) -> Self {
        match there {
            There::Items(items) => Self::all(items.into_iter().map(Named::Below).collect()),
            There::Nothing => Self::default(),
            There::Unknown => Self::unknown(),
        }
    }
}

impl<'e> Shelf<'e> {
    pub(super) fn new(
        exports: impl IntoIterator<Item = &'e Exports>,
        enums: impl IntoIterator<Item = &'e EnumNode>,
        below: Option<&'e Known>,
    ) -> Self {
        let mut shelf = Self {
            below,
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

    /// All that `path` means, and whether it can be more.
    pub(super) fn at(&self, path: &[String]) -> Found {
        let found = self.follow(path, &mut Open::new());
        // ploke calls each name of a prelude this way, also one that came with a later edition. The three packages are all
        // of the latest one.
        if let ([library, prelude, version, name], true) = (path, found.named.is_empty())
            && prelude == "prelude"
            && version == "v1"
        {
            let path = [library, prelude, LAST_PRELUDE, name].map(str::to_string);
            let last = self.follow(&path, &mut Open::new());
            return Found {
                named: last.named,
                is_open: found.is_open || last.is_open,
            };
        }
        found
    }

    fn follow(&self, path: &[String], open: &mut Open) -> Found {
        let [library, names @ ..] = path else {
            return Found::unknown();
        };
        let Some(root) = self.roots.get(&library[..]) else {
            let there = self.below.map(|below| below.there(path));
            return there.map_or_else(Found::unknown, Found::of);
        };
        let mut found = Found::all(vec![Named::Type((*root).into())]);
        for name in names {
            let place = found.named.iter().copied().find(|named| named.is_place());
            found = match place {
                Some(place) => self.inside(place, name, open),
                // Nothing is here, so nothing is further along the path either. It stays what it was: nothing for sure, or
                // not known.
                None if found.named.is_empty() => found,
                None => Found::unknown(),
            };
        }
        found
    }

    /// What `name` is in a module or an enum.
    fn inside(&self, place: Named, name: &str, open: &mut Open) -> Found {
        let id = match (place, self.below) {
            (Named::Type(id), _) => id,
            (Named::Below(item), Some(below)) => return Found::of(below.inside_of(&[item], name)),
            _ => return Found::unknown(),
        };
        if let Some(node) = self.enums.get(&id) {
            let own = node.variants.iter().filter(|own| own.name == name);
            return Found::all(own.map(|own| Named::Variant(own.id)).collect());
        }
        let PrimaryNodeId::Module(module) = id else {
            return Found::unknown();
        };
        let step = (module, name.to_string());
        if open.contains(&step) {
            return Found::default();
        }
        open.push(step);
        let found = self.inside_module(module, name, open);
        open.pop();
        found
    }

    fn inside_module(&self, module: ModuleNodeId, name: &str, open: &mut Open) -> Found {
        let mut found = Found::default();
        // A name of the module itself comes before the same one of a glob import, in each namespace.
        let mut taken: Vec<Namespace> = Vec::new();
        let mut is_unsure = false;
        let own = self.names.get(&module).and_then(|names| names.get(name));
        for to in own.into_iter().flatten() {
            match to {
                ExportTo::Outside(path) => {
                    let there = self.follow(path, open).named;
                    found.is_open |= there.is_empty();
                    found.named.extend(there);
                }
                ExportTo::Hidden(Hidden::In(namespace)) => taken.push(*namespace),
                ExportTo::Hidden(Hidden::Outside(path)) => {
                    let there = self.follow(path, open).named;
                    is_unsure |= there.is_empty();
                    taken.extend(there.iter().map(|named| named.space()));
                }
                ExportTo::Hidden(Hidden::Unsure) => is_unsure = true,
                to => found.named.extend(Named::of(to)),
            }
        }
        // Which of the names of the glob imports are hidden is not known.
        if is_unsure {
            found.is_open = true;
            return found;
        }
        taken.extend(found.named.iter().map(|named| named.space()));
        let more = self.more.get(&module).into_iter().flatten();
        // What nobody has read would hide the same name of a glob import, and can have it if none of these has.
        let has_unread = more
            .into_iter()
            .any(|more| matches!(more, MoreNames::Macro));
        let (targets, is_known) = self.globs_of(module, open);
        // A type of the module itself is certain. Beside a function of it, the type can still come from there.
        found.is_open |= (has_unread || !is_known) && !taken.contains(&Namespace::Type);
        for target in targets {
            let more = self.inside(target, name, open);
            found.is_open |= more.is_open;
            if has_unread {
                found.is_open |= !more.named.is_empty();
                continue;
            }
            let more = more.named.into_iter();
            let more = more.filter(|named| !taken.contains(&named.space()));
            found.named.extend(more);
        }
        found.named.sort_unstable();
        found.named.dedup();
        found
    }

    /// The modules and enums that `pub use path::*` in `module` opens, and whether these are all.
    fn globs_of(&self, module: ModuleNodeId, open: &mut Open) -> (Vec<Named>, bool) {
        let (mut targets, mut is_known) = (Vec::new(), true);
        for more in self.more.get(&module).into_iter().flatten() {
            if let MoreNames::Glob(path) = more {
                let found = self.follow(path, open).named.into_iter();
                let before = targets.len();
                targets.extend(found.filter(|named| named.is_place()));
                is_known &= targets.len() > before;
            }
        }
        (targets, is_known)
    }

    /// Whether the module can have names that nobody has read, and whether it has macros that are not listed. See
    /// [`Module`](super::tree::Module).
    pub(super) fn unlisted(&self, module: ModuleNodeId) -> (bool, bool) {
        let (mut is_open, mut more_macros) = (false, false);
        let mut seen = HashSet::from([module]);
        let mut next = vec![module];
        while let Some(module) = next.pop() {
            for more in self.more.get(&module).into_iter().flatten() {
                let MoreNames::Glob(path) = more else {
                    is_open = true;
                    continue;
                };
                let found = self.follow(path, &mut Open::new()).named;
                match (found.iter().find(|named| named.is_place()), self.below) {
                    (Some(Named::Type(PrimaryNodeId::Module(id))), _) => {
                        if seen.insert(*id) {
                            next.push(*id);
                        }
                    }
                    (Some(Named::Below(NamedItem::Module(id))), Some(below)) => {
                        let module = below.module(*id);
                        is_open |= module.is_open;
                        more_macros |= module.more_macros;
                    }
                    (Some(_), _) => {}
                    (None, _) => is_open = true,
                }
            }
        }
        (is_open, more_macros)
    }

    /// Whether no type is at `path`, which starts with a library that is read.
    fn has_no_type(&self, path: &[String]) -> bool {
        let Some((_, around)) = path.split_last() else {
            return false;
        };
        let named = self.at(around).named;
        if named.is_empty() {
            // Nothing is in a module that is not there.
            return around.len() > 1 && self.has_no_type(around);
        }
        let is_known = named.iter().any(|named| match named {
            Named::Type(PrimaryNodeId::Module(id)) => !self.unlisted(*id).0,
            _ => false,
        });
        // `use core::*` also brings the module `u8`, and the type `u8` is meant all the same.
        let is_module = |named: &Named| matches!(named, Named::Type(PrimaryNodeId::Module(_)));
        let found = self.at(path).named.into_iter();
        let mut found = found.filter(|named| named.space() == Namespace::Type);
        is_known && found.all(|named| is_module(&named))
    }

    pub(super) fn libraries(&self) -> Vec<&'e str> {
        let others = OTHER_NAMES.map(|(other, _)| other);
        let own = self.roots.keys().copied();
        own.filter(|name| !others.contains(name)).collect()
    }

    pub(super) fn root(&self, library: &str) -> Option<ModuleNodeId> {
        self.roots.get(library).copied()
    }

    /// Every name in `module` that others can use. Of one without an item, only that it can be there is known.
    pub(super) fn names_in(&self, module: ModuleNodeId) -> BTreeMap<String, Vec<Named>> {
        let mut names = BTreeSet::new();
        let place = Named::Type(module.into());
        self.add_names(place, &mut names, &mut BTreeSet::new());
        let named = names.into_iter().filter_map(|name| {
            let found = self.inside(Named::Type(module.into()), name, &mut Open::new());
            let is_there = found.is_open || !found.named.is_empty();
            is_there.then(|| (name.to_string(), found.named))
        });
        named.collect()
    }

    fn add_names<'s>(
        &'s self,
        place: Named,
        names: &mut BTreeSet<&'s str>,
        seen: &mut BTreeSet<Named>,
    ) {
        if !seen.insert(place) {
            return;
        }
        let id = match (place, self.below) {
            (Named::Type(id), _) => id,
            (Named::Below(item), Some(below)) => {
                names.extend(below.names_of(item));
                return;
            }
            _ => return,
        };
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
            for target in self.globs_of(module, &mut Open::new()).0 {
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
            let is_std = |path: &[String]| is_of_std(path, &paths);
            let mut others = paths.iter().filter(|path| !is_std(path)).peekable();
            if others.peek().is_some() && others.all(|path| self.has_no_type(path)) {
                links.of_std.insert(source);
            }
            // Several paths of one name come from glob imports, and only one of these has it. A path that can have more
            // makes the items doubtful, as a name that a macro call made comes before what a glob import brings.
            let found: Vec<_> = paths.iter().map(|path| self.at(path)).collect();
            let is_open = found.iter().any(|found| found.is_open);
            let mut found: Vec<_> = found
                .into_iter()
                .filter(|found| !found.named.is_empty())
                .map(|found| found.named)
                .collect();
            found.dedup();
            if !is_open && let [found] = &found[..] {
                let ids = found.iter().filter_map(|named| named.id());
                let ids = ids.map(|id| id.uuid());
                links.items.insert(source, ids.collect());
            }
        }
        links
    }
}
