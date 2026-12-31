//! Which traits are in scope at a place, as only their methods can be called with a dot.

use super::*;
use crate::parser::nodes::TraitNodeId;

/// An import and a path in another package that it can mean, from the name of that package on.
type OutsideImport = (ImportNodeId, Vec<String>);

#[derive(Debug, Clone, Default)]
pub(in crate::resolve) struct TraitsHere {
    pub(in crate::resolve) own: Vec<TraitNodeId>,
    /// Names from other packages. Each may be a trait.
    pub(in crate::resolve) outside: Vec<OutsideImport>,
    /// Modules of other packages whose names are all here.
    pub(in crate::resolve) globs: Vec<OutsideImport>,
}

impl<'a> ModuleNames<'a> {
    /// The traits that code in `place` can use, without those of the prelude. `use Shape as _;` counts too.
    pub(in crate::resolve) fn traits_at(
        &'a self,
        place: Place<'a>,
    ) -> Result<TraitsHere, SynParserError> {
        let mut found = TraitsHere::default();
        let mut hidden = FxHashSet::default();
        let user = place;
        let mut next = Some(place);
        while let Some(place) = next {
            let mut seen = FxHashSet::default();
            place.add_traits(&[place], &hidden, &mut seen, &mut found)?;
            hidden.extend(place.own_names(user));
            next = place.outer();
        }
        found.own.sort_unstable();
        found.own.dedup();
        for paths in [&mut found.outside, &mut found.globs] {
            paths.sort_unstable();
            paths.dedup();
        }
        Ok(found)
    }

    /// The path of an import as it is written. It leads to no known package, so what it brings in can be any trait.
    fn path_of(&self, id: PrimaryNodeId) -> Option<OutsideImport> {
        let PrimaryNodeId::Import(id) = id else {
            return None;
        };
        let import = self.import(id)?;
        Some((id, import.source_path().to_vec()))
    }
}

impl<'a> Place<'a> {
    fn own_names(self, user: Place<'a>) -> impl Iterator<Item = &'a str> {
        let own = self.all_named(user).map(|(name, _)| name);
        own.filter(|name| *name != "_")
    }

    /// `hidden` has the names that mean something else further in.
    fn add_traits(
        self,
        users: &[Place<'a>],
        hidden: &FxHashSet<&'a str>,
        seen: &mut FxHashSet<ImportNodeId>,
        found: &mut TraitsHere,
    ) -> Result<(), SynParserError> {
        let own = self.all_named(users[0]);
        for (_, ids) in own.filter(|(name, _)| !hidden.contains(name)) {
            for id in ids {
                if !self.is_visible(id, users)? {
                    continue;
                }
                let Some(binding) = self.names.binding(id, Namespace::Type, users[0], 0)? else {
                    continue;
                };

                if binding.is_undecided() {
                    found.outside.extend(self.names.path_of(id));
                    continue;
                }
                for (_, item) in &binding.items {
                    if let Importable::Item(PrimaryNodeId::Trait(id)) = item {
                        found.own.push(*id);
                    }
                }
                if let PrimaryNodeId::Import(id) = id
                    && binding.items.is_empty()
                {
                    let ends = self.names.ends_of_import(id)?.into_iter();
                    found.outside.extend(ends.map(|path| (id, path)));
                }
            }
        }
        let mut inner_hidden = hidden.clone();
        inner_hidden.extend(self.own_names(users[0]));
        let inner_users = [users, &[self]].concat();
        for glob in self.globs(users[0]) {
            if !self.is_visible(glob.into(), users)? || !seen.insert(glob) {
                continue;
            }
            match self.names.read_by(glob) {
                Some(inner)
                    if inner
                        .names
                        .undecided_for(inner.module.into(), users[0])
                        .is_some() =>
                {
                    found.globs.extend(self.names.path_of(glob.into()));
                }
                Some(inner) => inner.add_traits(&inner_users, &inner_hidden, seen, found)?,
                None => {
                    let ends = self.names.ends_of_import(glob)?.into_iter();
                    found.globs.extend(ends.map(|path| (glob, path)));
                }
            }
        }
        Ok(())
    }
}
