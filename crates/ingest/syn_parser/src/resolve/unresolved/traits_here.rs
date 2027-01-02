//! Which traits are in scope at a place, as only their methods can be called with a dot.

use super::{
    outside::{Hidden, OutsideGlob, OutsidePath},
    *,
};
use crate::parser::code::Front;
use crate::parser::nodes::TraitNodeId;
use std::{collections::VecDeque, rc::Rc};

/// An import, if it is in the graph, and a path in another package that it can mean, from the name of that package on.
type OutsideImport = (Option<ImportNodeId>, Vec<String>);

/// What a `use` that is not in the graph would bring.
enum Used {
    /// Something of this package, with the traits among it.
    Here(Vec<TraitNodeId>),
    /// Something of another package.
    Outside,
    Unknown,
}

/// Where the path of such a `use` starts.
enum Start<'a, 'p> {
    /// Here, with the names that are left.
    Here(Place<'a>, &'p [String]),
    Outside,
    Unknown,
}

pub(super) fn is_path_word(name: &str) -> bool {
    matches!(name, "crate" | "self" | "super")
}

/// The names that mean something else in front of a glob import, among the types.
type HiddenNames<'a> = FxHashMap<&'a str, Vec<Hidden>>;

/// `None` if it is not known. What `use other::Glow;` brings can be a function, a const or a macro, and then the trait `Glow` of a
/// glob import is in scope beside it: `best_decl` in `rustc_resolve/src/imports.rs` has one answer for each namespace.
fn is_hidden(names: &HiddenNames<'_>, name: &str) -> Option<bool> {
    let mut is_known = true;
    for hidden in names.get(name).into_iter().flatten() {
        match hidden {
            Hidden::In(Namespace::Type) => return Some(true),
            Hidden::In(Namespace::Value | Namespace::Macro) => {}
            Hidden::Outside(_) | Hidden::Unsure => is_known = false,
        }
    }
    is_known.then_some(false)
}

/// Whether what hides `name` can only be the thing at `path`. Then one that leads there too is hidden if it is a type, and is no
/// trait if it is none.
fn is_same(names: &HiddenNames<'_>, name: &str, path: &OutsidePath) -> bool {
    let is_it = |hidden: &Hidden| matches!(hidden, Hidden::Outside(own) if own == path);
    names.get(name).is_some_and(|all| all.iter().all(is_it))
}

/// A module whose names come through, and by which glob imports.
#[derive(Clone)]
struct Way<'a> {
    place: Place<'a>,
    /// See [`ways`].
    users: Vec<Place<'a>>,
    /// The names that hide those of the glob imports on the way.
    hidden: Rc<HiddenNames<'a>>,
}

impl Way<'_> {
    /// Whether all that comes through by the other way comes through by this one.
    fn lets_through(&self, other: &Self) -> bool {
        let is_hidden = |(name, all): (&&str, &Vec<Hidden>)| {
            let known = other.hidden.get(name);
            known.is_some_and(|known| all.iter().all(|hidden| known.contains(hidden)))
        };
        sees_all_of(&self.users, &other.users) && self.hidden.iter().all(is_hidden)
    }
}

/// How many ways by one glob import are followed if each can let something through that those before it do not. Their number can
/// double with each module. With more of them, the traits there are a doubt.
const MAX_WAYS: usize = 32;

/// The names that a block of code has itself, among the types. As in a module, they stand in front of those that its
/// `use path::*` lines bring.
#[derive(Debug, Clone, Default)]
pub(in crate::resolve) struct InFront {
    pub(in crate::resolve) names: Vec<(String, Hidden)>,
    /// Whether the block can have any other name too.
    pub(in crate::resolve) has_unread: bool,
}

#[derive(Debug, Clone, Default)]
pub(in crate::resolve) struct TraitsHere {
    pub(in crate::resolve) own: Vec<TraitNodeId>,
    /// Names from other packages. Each may be a trait.
    pub(in crate::resolve) outside: Vec<OutsideImport>,
    /// Modules of other packages whose names are all here.
    pub(in crate::resolve) globs: Vec<(Option<ImportNodeId>, OutsideGlob)>,
    /// What only one of the two builds of the code here has in scope. There it is certain, so a trait among these is known by
    /// its name.
    pub(in crate::resolve) in_one: Option<Box<TraitsHere>>,
    /// What nobody knows to be there. It can also be another trait than the one that its path leads to.
    pub(in crate::resolve) perhaps: Option<Box<TraitsHere>>,
}

/// A glob import that the code has in scope, with the line that has it.
type GlobHere = (Option<ImportNodeId>, OutsideGlob);

/// What both builds have, and what only one has.
struct Split<T> {
    both: Vec<T>,
    one: Vec<T>,
}

impl<T: Clone + PartialEq> Split<T> {
    fn of(one: Vec<T>, other: Vec<T>) -> Self {
        let more = other.iter().filter(|own| !one.contains(own)).cloned();
        let more: Vec<T> = more.collect();
        let (both, mut some): (Vec<T>, Vec<T>) =
            one.into_iter().partition(|own| other.contains(own));
        some.extend(more);
        Self { both, one: some }
    }
}

impl Split<GlobHere> {
    /// The same line is in both builds also if an item that only one of them has hides one of its names, such as `mod tests`. Then
    /// both have all its other names: `resolve_glob_import` in `rustc_resolve/src/imports.rs` takes name by name, and `best_decl`
    /// there puts what the module has itself before the glob import for this one name. What just one of them hides is in `one`.
    fn of_globs(one: Vec<GlobHere>, mut other: Vec<GlobHere>) -> Self {
        let (mut both, mut some) = (Vec::new(), Vec::new());
        for (id, glob) in one {
            // One line can be there several times, by several ways that each leave out other names.
            let is_line = |(own, of): &GlobHere| *own == id && of.path == glob.path;
            let same = other.iter().position(|(own, of)| *own == id && *of == glob);
            let Some(at) = same.or_else(|| other.iter().position(is_line)) else {
                some.push((id, glob));
                continue;
            };
            let (_, twin) = other.swap_remove(at);
            if twin == glob {
                both.push((id, glob));
                continue;
            }
            let mut without = [&glob.without[..], &twin.without].concat();
            without.sort_unstable();
            without.dedup();
            let path = glob.path.clone();
            both.push((id, OutsideGlob { path, without }));
            some.extend([(id, glob), (id, twin)]);
        }
        some.extend(other);
        Self { both, one: some }
    }
}

impl TraitsHere {
    /// What is perhaps in scope.
    fn perhaps(&mut self) -> &mut Self {
        self.perhaps.get_or_insert_default()
    }

    fn is_empty(&self) -> bool {
        let Self {
            own,
            outside,
            globs,
            in_one,
            perhaps,
        } = self;
        let more = in_one.iter().chain(perhaps);
        own.is_empty()
            && outside.is_empty()
            && globs.is_empty()
            && more.into_iter().all(|more| more.is_empty())
    }

    fn sort(&mut self) {
        self.own.sort_unstable();
        self.own.dedup();
        self.outside.sort_unstable();
        self.outside.dedup();
        self.globs.sort_unstable();
        self.globs.dedup();
        for more in self.in_one.iter_mut().chain(&mut self.perhaps) {
            more.sort();
        }
    }

    /// For one build. What is there for certain, by one way, is not perhaps there by another one.
    fn finish(&mut self) {
        if let Some(perhaps) = &mut self.perhaps {
            perhaps.own.retain(|id| !self.own.contains(id));
            perhaps.outside.retain(|line| !self.outside.contains(line));
        }
        self.perhaps.take_if(|perhaps| perhaps.is_empty());
        self.sort();
    }

    /// What both have, and what only one has in `in_one`.
    fn of_both([mut one, mut other]: [Self; 2]) -> Self {
        let mut perhaps = Self::default();
        for of_one in [one.perhaps.take(), other.perhaps.take()] {
            let of_one = of_one.map(|of_one| *of_one).unwrap_or_default();
            perhaps.own.extend(of_one.own);
            perhaps.outside.extend(of_one.outside);
            perhaps.globs.extend(of_one.globs);
        }
        perhaps.sort();
        let own = Split::of(one.own, other.own);
        let outside = Split::of(one.outside, other.outside);
        let globs = Split::of_globs(one.globs, other.globs);
        let mut in_one = Self {
            own: own.one,
            outside: outside.one,
            globs: globs.one,
            in_one: None,
            perhaps: None,
        };
        in_one.sort();
        let if_any = |more: Self| (!more.is_empty()).then(|| Box::new(more));
        Self {
            own: own.both,
            outside: outside.both,
            globs: globs.both,
            in_one: if_any(in_one),
            perhaps: if_any(perhaps),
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

    /// The traits that `use path::*` in the code of `asker` brings, where `path` leads to `place`: only those that `asker` may see,
    /// and that nothing in the same block hides.
    pub(in crate::resolve) fn traits_through(
        &'a self,
        place: Place<'a>,
        asker: Place<'a>,
        in_front: &InFront,
    ) -> Result<TraitsHere, SynParserError> {
        let mut hidden = HiddenNames::default();
        for (name, why) in &in_front.names {
            hidden.entry(name).or_default().push(why.clone());
        }
        let through = |asker: Place<'a>| {
            let mut found = TraitsHere::default();
            place.add_traits(asker, &hidden, &mut found)?;
            found.finish();
            Ok(found)
        };
        let builds = asker.builds();
        if !(builds.normal && builds.test) {
            return through(asker);
        }
        let [normal, test] = [true, false].map(|normal| {
            let only = Some(Builds {
                normal,
                test: !normal,
            });
            through(Place { only, ..asker })
        });
        Ok(TraitsHere::of_both([normal?, test?]))
    }

    /// The names of the items with a node in the block `key` of the code of `user`, and what else the graph knows to be there.
    pub(in crate::resolve) fn names_of_block(
        &'a self,
        key: BlockKey,
        user: Place<'a>,
    ) -> Result<InFront, SynParserError> {
        let here = Place {
            block: Some(key),
            ..self.at(user.module)
        };
        let mut hidden = HiddenNames::default();
        here.add_own_names(user, &mut hidden)?;
        let names = hidden.into_iter().flat_map(|(name, all)| {
            let all = all.into_iter();
            all.map(|hidden| (name.to_string(), hidden))
        });
        let mut names: Vec<_> = names.collect();
        let all = self.index.perhaps_there.get(&here.scope());
        for own in all.into_iter().flatten() {
            if let PerhapsNamed::One(name) = &own.name
                && own.can_be(name, Namespace::Type)
            {
                names.push((name.clone(), Hidden::Unsure));
            }
        }
        // No item has an empty name.
        let has_unread = self.doubt_in_block(key, ("", Namespace::Type), user)?;
        Ok(InFront {
            names,
            has_unread: has_unread.is_some(),
        })
    }

    /// As in rustc, nothing further in hides a trait that is further out: `traits_in_scope` in `rustc_resolve/src/lib.rs` goes
    /// through each block and module, and never stops.
    fn traits_of(&'a self, place: Place<'a>) -> Result<TraitsHere, SynParserError> {
        let mut found = TraitsHere::default();
        let mut next = Some(place);
        while let Some(place) = next {
            place.add_traits(place, &HiddenNames::default(), &mut found)?;
            next = place.outer();
        }
        found.finish();
        Ok(found)
    }

    /// The path of an import as it is written. It leads to no known package, so what it brings in can be any trait.
    fn path_of(&self, id: PrimaryNodeId) -> Option<OutsideImport> {
        let PrimaryNodeId::Import(id) = id else {
            return None;
        };
        let import = self.import(id)?;
        Some((Some(id), import.source_path().to_vec()))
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

    /// The traits that `asker` gets here, also by the glob imports here. `hidden` has the names that hide them.
    fn add_traits(
        self,
        asker: Place<'a>,
        hidden: &HiddenNames<'a>,
        found: &mut TraitsHere,
    ) -> Result<(), SynParserError> {
        let mut seen: FxHashMap<ImportNodeId, Vec<Way<'a>>> = FxHashMap::default();
        // The shortest ways come first: the longer ones hide more.
        let mut next = VecDeque::from([Way {
            place: self,
            users: vec![asker],
            hidden: Rc::new(hidden.clone()),
        }]);
        while let Some(way) = next.pop_front() {
            for (glob, inner) in way.place.add_traits_of(&way, found)? {
                let seen = seen.entry(glob).or_default();
                if seen.iter().any(|known| known.lets_through(&inner)) {
                    continue;
                }
                if seen.len() == MAX_WAYS {
                    let any = OutsideGlob::all(Vec::new());
                    found.perhaps().globs.push((Some(glob), any));
                    continue;
                }
                seen.push(inner.clone());
                next.push_back(inner);
            }
        }
        Ok(())
    }

    /// Those that are here itself, and where the glob imports lead on to.
    fn add_traits_of(
        self,
        way: &Way<'a>,
        found: &mut TraitsHere,
    ) -> Result<Vec<(ImportNodeId, Way<'a>)>, SynParserError> {
        let (users, hidden) = (&way.users[..], &*way.hidden);
        let mut next = Vec::new();
        let own = self.all_named(users[0]);
        for (name, ids) in own {
            let is_sure = match is_hidden(hidden, name) {
                Some(true) => continue,
                Some(false) => true,
                None => false,
            };
            for id in ids {
                if self.sight_of(id, Namespace::Type, users)? == Sight::No {
                    continue;
                }
                let Some(binding) = self.names.binding(id, Namespace::Type, users[0], 0)? else {
                    continue;
                };

                if binding.is_undecided() {
                    let perhaps = found.perhaps();
                    perhaps.outside.extend(self.names.path_of(id));
                    if let PrimaryNodeId::Trait(id) = id {
                        perhaps.own.push(id);
                    }
                    continue;
                }
                let found = match is_sure {
                    true => &mut *found,
                    false => found.perhaps(),
                };
                for (_, item) in &binding.items {
                    if let Importable::Item(PrimaryNodeId::Trait(id)) = item {
                        found.own.push(*id);
                    }
                }
                if let PrimaryNodeId::Import(id) = id
                    && binding.is_open()
                {
                    let ends = self.names.ends_of_import(id)?.into_iter();
                    let ends = ends.filter(|path| !is_same(hidden, name, path));
                    found.outside.extend(ends.map(|path| (Some(id), path)));
                }
            }
        }
        self.add_perhaps_used(found)?;
        let mut globs = self.globs(users[0]).peekable();
        if globs.peek().is_none() {
            return Ok(next);
        }
        let mut inner_hidden = hidden.clone();
        self.add_own_names(users[0], &mut inner_hidden)?;
        let inner_hidden = Rc::new(inner_hidden);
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
        let inner_users = through(users, self);
        for glob in globs {
            if !self.is_visible(glob.into(), users)? {
                continue;
            }
            match self.names.read_by(glob) {
                _ if self.names.undecided_glob(glob, users[0]).is_some() => {
                    let path = self.names.path_of(glob.into());
                    let path = path.map(|(id, path)| (id, outside(path)));
                    found.perhaps().globs.extend(path);
                }
                Some(place) => next.push((
                    glob,
                    Way {
                        place,
                        users: inner_users.clone(),
                        hidden: inner_hidden.clone(),
                    },
                )),
                None => {
                    let ends = self.names.ends_of_import(glob)?.into_iter();
                    let globs = ends.map(|path| (Some(glob), outside(path)));
                    found.globs.extend(globs);
                }
            }
        }
        Ok(next)
    }

    /// The traits of each `use` that is not in the graph, and is perhaps in the code.
    fn add_perhaps_used(self, found: &mut TraitsHere) -> Result<(), SynParserError> {
        let paths = self.names.index.perhaps_used.get(&self.module);
        for path in paths.into_iter().flatten().filter(|_| self.block.is_none()) {
            let perhaps = found.perhaps();
            match &path[..] {
                [around @ .., last] if last == "*" => {
                    let glob = OutsideGlob::all(around.to_vec());
                    perhaps.globs.push((None, glob));
                }
                path => match self.perhaps_used(path)? {
                    Used::Here(traits) => perhaps.own.extend(traits),
                    Used::Outside => perhaps.outside.push((None, path.to_vec())),
                    Used::Unknown => {
                        // No package has this path, so it can be any trait
                        let path = [&["self".to_string()], path].concat();
                        perhaps.outside.push((None, path));
                    }
                },
            }
        }
        Ok(())
    }

    /// Where the path of a `use` starts that is not in the graph.
    fn start_of_perhaps<'p>(self, path: &'p [String]) -> Result<Start<'a, 'p>, SynParserError> {
        let (front, mut path) = Front::of(path);
        let front = match front {
            // That of a `use` in edition 2015
            Front::Nothing if self.names.tree.paths_from_root() => Front::Colons,
            Front::Nothing | Front::Colons | Front::Crate => front,
        };
        let mut place = self;
        let words = path.iter().take_while(|name| is_path_word(name)).count();
        if words > 0 {
            for word in &path[..words] {
                place = match &word[..] {
                    "crate" => place.names.at(place.names.tree.root()),
                    "super" => {
                        let tree = place.names.tree;
                        let around = tree.declaration_of(place.module).unwrap_or(place.module);
                        match tree.get_parent_module_id(around) {
                            Some(around) => place.names.at(around),
                            None => return Ok(Start::Unknown),
                        }
                    }
                    _ => place,
                };
                place = place.definition();
            }
            path = &path[words..];
        } else if let Some(first) = path.first() {
            match self.names.first_word(self, first, front, None)? {
                FirstWord::Here(here) => place = here,
                FirstWord::Crate(root) => (place, path) = (root, &path[1..]),
                FirstWord::Elsewhere => return Ok(Start::Outside),
            }
        }
        Ok(Start::Here(place, path))
    }

    /// The module that `path`, which stands before the `*` of a `use` that is not in the graph, leads to. `None` if it is not one
    /// of this package for certain.
    pub(super) fn perhaps_module(
        self,
        path: &[String],
    ) -> Result<Option<Place<'a>>, SynParserError> {
        let Start::Here(mut place, names) = self.start_of_perhaps(path)? else {
            return Ok(None);
        };
        let start = path.len() - names.len();
        for (at, name) in names.iter().enumerate() {
            let found = place.lookup(name, Namespace::Type, self.at_name(start + at), None)?;
            place = match &found[..] {
                [one] if !one.is_open() => match one.items[..] {
                    [(names, Importable::Item(PrimaryNodeId::Module(id)))] => {
                        names.at(id).definition()
                    }
                    _ => return Ok(None),
                },
                _ => return Ok(None),
            };
        }
        Ok(Some(place))
    }

    fn perhaps_used(self, path: &[String]) -> Result<Used, SynParserError> {
        let all = path.len();
        let (mut place, path) = match self.start_of_perhaps(path)? {
            Start::Here(place, path) => (place, path),
            Start::Outside => return Ok(Used::Outside),
            Start::Unknown => return Ok(Used::Unknown),
        };
        let mut traits = Vec::new();
        for (at, name) in path.iter().enumerate() {
            let user = self.at_name(all - path.len() + at);
            let found = place.lookup(name, Namespace::Type, user, None)?;
            let is_known = !found.is_empty() && found.iter().all(|one| !one.is_open());
            let items: Vec<_> = found.iter().flat_map(|one| &one.items).collect();
            if !is_known {
                return Ok(Used::Unknown);
            }
            if at + 1 == path.len() {
                let of_trait = |(_, item): &&(_, _)| match item {
                    Importable::Item(PrimaryNodeId::Trait(id)) => Some(*id),
                    _ => None,
                };
                traits.extend(items.iter().filter_map(of_trait));
            } else if let [(names, Importable::Item(PrimaryNodeId::Module(id)))] = items[..] {
                place = names.at(*id).definition();
            } else {
                return Ok(Used::Unknown);
            }
        }
        Ok(Used::Here(traits))
    }
}
