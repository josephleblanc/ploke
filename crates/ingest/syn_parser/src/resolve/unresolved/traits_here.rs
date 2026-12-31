//! Which traits are in scope at a place, as only their methods can be called with a dot.

use super::{
    outside::{Hidden, OutsideGlob},
    *,
};
use crate::parser::nodes::TraitNodeId;

/// An import and a path in another package that it can mean, from the name of that package on.
type OutsideImport = (ImportNodeId, Vec<String>);

/// The names that mean something else further in, among the types.
type HiddenNames<'a> = FxHashMap<&'a str, Vec<Hidden>>;

/// What is perhaps not there hides nothing.
fn is_hidden(names: &HiddenNames<'_>, name: &str) -> bool {
    let mut all = names.get(name).into_iter().flatten();
    all.any(|hidden| *hidden != Hidden::Unsure)
}

#[derive(Debug, Clone, Default)]
pub(in crate::resolve) struct TraitsHere {
    pub(in crate::resolve) own: Vec<TraitNodeId>,
    /// Names from other packages. Each may be a trait.
    pub(in crate::resolve) outside: Vec<OutsideImport>,
    /// Modules of other packages whose names are all here.
    pub(in crate::resolve) globs: Vec<(ImportNodeId, OutsideGlob)>,
    /// What only one of the two builds of the code here has in scope.
    pub(in crate::resolve) in_one: Option<Box<TraitsHere>>,
}

impl TraitsHere {
    /// What both have, and the rest in `in_one`.
    fn of_both([one, other]: [Self; 2]) -> Self {
        fn split<T: Clone + PartialEq>(one: Vec<T>, other: Vec<T>) -> (Vec<T>, Vec<T>) {
            let more = other.iter().filter(|own| !one.contains(own)).cloned();
            let more: Vec<T> = more.collect();
            let (both, mut some): (Vec<T>, Vec<T>) =
                one.into_iter().partition(|own| other.contains(own));
            some.extend(more);
            (both, some)
        }
        let (own, some_own) = split(one.own, other.own);
        let (outside, some_outside) = split(one.outside, other.outside);
        let (globs, some_globs) = split(one.globs, other.globs);
        let some = Self {
            own: some_own,
            outside: some_outside,
            globs: some_globs,
            in_one: None,
        };
        let is_empty = some.own.is_empty() && some.outside.is_empty() && some.globs.is_empty();
        Self {
            own,
            outside,
            globs,
            in_one: (!is_empty).then(|| Box::new(some)),
        }
    }
}

impl<'a> ModuleNames<'a> {
    /// The traits that code in `place` can use, without those of the prelude. `use Shape as _;` counts too.
    pub(in crate::resolve) fn traits_at(
        &'a self,
        place: Place<'a>,
    ) -> Result<TraitsHere, SynParserError> {
        let builds = place.builds();
        if !(builds.normal && builds.test) {
            return self.traits_of(place);
        }
        let [normal, test] = [true, false].map(|normal| {
            let only = Some(Builds {
                normal,
                test: !normal,
            });
            self.traits_of(Place { only, ..place })
        });
        Ok(TraitsHere::of_both([normal?, test?]))
    }

    fn traits_of(&'a self, place: Place<'a>) -> Result<TraitsHere, SynParserError> {
        let mut found = TraitsHere::default();
        let mut hidden = HiddenNames::default();
        let user = place;
        let mut next = Some(place);
        while let Some(place) = next {
            let mut seen = FxHashSet::default();
            place.add_traits(&[place], &hidden, &mut seen, &mut found)?;
            next = place.outer();
            if next.is_some() {
                place.add_own_names(user, &mut hidden)?;
            }
        }
        found.own.sort_unstable();
        found.own.dedup();
        found.outside.sort_unstable();
        found.outside.dedup();
        found.globs.sort_unstable();
        found.globs.dedup();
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
    /// Those that hide the same name from others.
    fn add_own_names(
        self,
        user: Place<'a>,
        found: &mut HiddenNames<'a>,
    ) -> Result<(), SynParserError> {
        for (name, ids) in self.all_named(user).filter(|(name, _)| *name != "_") {
            for id in ids {
                let Some(binding) = self.names.binding(id, Namespace::Type, user, 0)? else {
                    continue;
                };
                let hidden = found.entry(name).or_default();
                if self.names.undecided_for(id, user).is_some() {
                    hidden.push(Hidden::Unsure);
                } else if !binding.items.is_empty() {
                    hidden.push(Hidden::In(Namespace::Type));
                } else if let PrimaryNodeId::Import(id) = id {
                    let ends = self.names.ends_of_import(id)?;
                    if ends.is_empty() {
                        hidden.push(Hidden::Unsure);
                    }
                    hidden.extend(ends.into_iter().map(Hidden::Outside));
                }
            }
        }
        Ok(())
    }

    /// `hidden` has the names that mean something else further in.
    fn add_traits(
        self,
        users: &[Place<'a>],
        hidden: &HiddenNames<'a>,
        seen: &mut FxHashSet<ImportNodeId>,
        found: &mut TraitsHere,
    ) -> Result<(), SynParserError> {
        let own = self.all_named(users[0]);
        for (_, ids) in own.filter(|(name, _)| !is_hidden(hidden, name)) {
            for id in ids {
                if self.sight_of(id, Namespace::Type, users)? == Sight::No {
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
                    && binding.is_open()
                {
                    let ends = self.names.ends_of_import(id)?.into_iter();
                    found.outside.extend(ends.map(|path| (id, path)));
                }
            }
        }
        let mut globs = self.globs(users[0]).peekable();
        if globs.peek().is_none() {
            return Ok(());
        }
        let mut inner_hidden = hidden.clone();
        self.add_own_names(users[0], &mut inner_hidden)?;
        let outside = |path: Vec<String>| {
            let without = inner_hidden.iter().flat_map(|(name, all)| {
                let all = all.iter().cloned();
                all.map(|hidden| (name.to_string(), hidden))
            });
            let mut without: Vec<_> = without.collect();
            without.sort_unstable();
            without.dedup();
            OutsideGlob { path, without }
        };
        let inner_users = [users, &[self]].concat();
        for glob in globs {
            if !self.is_visible(glob.into(), users)? || !seen.insert(glob) {
                continue;
            }
            match self.names.read_by(glob) {
                _ if self.names.undecided_glob(glob, users[0]).is_some() => {
                    let path = self.names.path_of(glob.into());
                    found
                        .globs
                        .extend(path.map(|(id, path)| (id, outside(path))));
                }
                Some(inner) => inner.add_traits(&inner_users, &inner_hidden, seen, found)?,
                None => {
                    let ends = self.names.ends_of_import(glob)?.into_iter();
                    found.globs.extend(ends.map(|path| (glob, outside(path))));
                }
            }
        }
        Ok(())
    }
}
