//! Where a path starts to be looked up: rule 4 of `design-names.md`.

use super::{AskedBy, ModuleNames, Namespace, Place};
use crate::error::SynParserError;
use crate::parser::code::{Begin, Front, is_path_word};
use crate::parser::nodes::{ImportNodeId, ModuleNodeId};

/// A path as it is written.
pub(in crate::resolve) struct Asked<'p> {
    path: &'p [String],
    start: Start<'p>,
    /// How many of its words say where it starts.
    words: usize,
}

/// Where its next name is looked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Start<'p> {
    /// What the asker has in scope.
    Scope,
    /// `crate`, `self` or `super`
    Module(ModuleNodeId),
    /// The root of this package, and nothing else.
    Root,
    /// The root of this package, and then the packages.
    RootAndPackages,
    Packages,
    /// The library of this name, of `$crate`. The name is one of the words.
    Crate(&'p str),
}

/// A `super` goes up from this module, which is the root.
#[derive(Debug)]
pub(in crate::resolve) struct NoParent(pub(in crate::resolve) ModuleNodeId);

impl<'p> Asked<'p> {
    /// `is_use`: whether it is the path of a `use`.
    pub(in crate::resolve) fn new(
        user: Place<'_>,
        path: &'p [String],
        is_use: bool,
    ) -> Result<Self, NoParent> {
        let tree = user.names.tree;
        let (front, names) = Front::of(path);
        let in_front = path.len() - names.len();
        let keywords = names.iter().take_while(|name| is_path_word(name)).count();
        let begin = front.begin(is_use, tree.paths_from_root());
        if keywords > 0 && begin != Begin::Packages && begin != Begin::Crate {
            let mut module = match front {
                Front::Nothing | Front::Scope => user.module,
                // `use ::{self as top};` of edition 2015
                Front::Colons | Front::Root | Front::Packages | Front::Crate => tree.root(),
            };
            for word in &names[..keywords] {
                module = match word.as_str() {
                    "crate" => tree.root(),
                    "super" => tree.get_parent_module_id(module).ok_or(NoParent(module))?,
                    _ => module,
                };
            }
            return Ok(Self {
                path,
                start: Start::Module(module),
                words: in_front + keywords,
            });
        }
        let (start, words) = match (begin, names.first()) {
            (Begin::Scope, _) => (Start::Scope, in_front),
            (Begin::Root, _) => (Start::Root, in_front),
            (Begin::RootAndPackages, _) => (Start::RootAndPackages, in_front),
            (Begin::Crate, Some(library)) => (Start::Crate(library), in_front + 1),
            (Begin::Packages, _) | (Begin::Crate, None) => (Start::Packages, in_front),
        };
        Ok(Self { path, start, words })
    }

    pub(super) fn start(&self) -> Start<'p> {
        self.start
    }

    /// The names after the start.
    pub(super) fn names(&self) -> &'p [String] {
        &self.path[self.words..]
    }

    /// Whether it is one name of what is in scope.
    pub(in crate::resolve) fn is_name(&self) -> bool {
        self.start == Start::Scope && self.names().len() == 1
    }

    /// `user`, as it asks for the name at this place in the path. It makes a difference in a `use`: its first name can be one of
    /// what is in scope, and each other one is a name of a module, also the first in edition 2015.
    pub(in crate::resolve) fn user_at<'a>(&self, user: Place<'a>, index: usize) -> Place<'a> {
        match user.asked_by() {
            AskedBy::Use if index > self.words || self.start != Start::Scope => {
                user.asking(AskedBy::UseInside)
            }
            AskedBy::Use | AskedBy::UseInside | AskedBy::Code | AskedBy::Type => user,
        }
    }
}

impl<'a> ModuleNames<'a> {
    /// The place in this package where the names of `asked` are looked up, and the number of words before them. `None` if it starts
    /// in another package, or if it can.
    ///
    /// As in rustc, the names of the module come first, also those of its glob imports, and then the packages. What a glob import
    /// of another package brings is not known here, so it can be such a name. Not in `use` (`skip` is the import): rustc refuses a
    /// name there that a glob import and a package have (E0659), or the package does not count (`is_of_glob`). After `$crate` it is
    /// the library of that name, and nothing that the place has: no `extern crate other as name;`.
    pub(in crate::resolve) fn start_of(
        &'a self,
        user: Place<'a>,
        asked: &Asked<'_>,
        skip: Option<ImportNodeId>,
    ) -> Result<Option<(usize, Place<'a>)>, SynParserError> {
        let words = asked.words;
        let place = match asked.start {
            Start::Module(module) => return Ok(Some((words, self.at(module).definition()))),
            Start::Crate(name) => return Ok(self.library_root(name).map(|root| (words, root))),
            Start::Scope => Some(user),
            Start::Root | Start::RootAndPackages => Some(self.at(self.tree.root())),
            Start::Packages => None,
        };
        let Some(name) = asked.names().first() else {
            return Ok(place.map(|place| (words, place)));
        };
        let root = self.crate_root(name, user);
        if let Some(place) = place {
            let is_crate = root.is_some() || self.is_crate_name(name);
            if !is_crate || !place.lookup(name, Namespace::Type, user, skip)?.is_empty() {
                return Ok(Some((words, place)));
            }
            let is_open = match skip {
                Some(_) => self.is_of_glob(asked, user)?,
                None => self.has_outside_globs(place, user)?,
            };
            if is_open {
                return Ok(None);
            }
        }
        Ok(root.map(|root| (words + 1, root)))
    }

    /// Whether the first name of `asked`, which the root does not have itself, can be one that a glob import there brings from another
    /// package.
    pub(super) fn is_of_glob(
        &'a self,
        asked: &Asked<'_>,
        user: Place<'a>,
    ) -> Result<bool, SynParserError> {
        let root = self.at(self.tree.root());
        Ok(self.can_be_of_glob(asked, user) && self.has_outside_globs(root, user)?)
    }

    /// The same if there is such an import, also if a package has the name. So it is in edition 2015, where only the names of the root
    /// count: a package is one of them by `extern crate`.
    pub(super) fn can_be_of_glob(&self, asked: &Asked<'_>, user: Place<'_>) -> bool {
        let mut names = asked.names().iter();
        asked.start == Start::Root
            && names
                .next()
                .is_some_and(|name| self.root_line(name, user) != RootLine::There)
    }

    /// Whether the root has `extern crate name;`, also one that nobody wrote (`inject` in
    /// `rustc_builtin_macros/src/standard_library_imports.rs`): `std`, or `core` with `#![no_std]`, or none with `#![no_core]`.
    pub(super) fn root_line(&self, name: &str, user: Place<'_>) -> RootLine {
        if let Some(line) = self.declared_package(name, user) {
            return match self.undecided_for(line.id.into(), user) {
                Some(_) => RootLine::Perhaps,
                None => RootLine::There,
            };
        }
        let root = self.tree.modules().get(&self.tree.root());
        let attributes = root.and_then(|root| root.file_attrs()).unwrap_or_default();
        let has = |name: &str| attributes.iter().any(|own| own.name == name);
        let is_core = has("no_std");
        // It adds one of them in some builds.
        let is_open = attributes.iter().any(|own| {
            let mut args = own.args.iter();
            own.name == "cfg_attr"
                && args.any(|arg| arg.contains("no_std") || arg.contains("no_core"))
        });
        match name {
            _ if has("no_core") => RootLine::No,
            "std" | "core" if is_open => RootLine::Perhaps,
            "std" if !is_core => RootLine::There,
            "core" if is_core => RootLine::There,
            _ => RootLine::No,
        }
    }
}

/// See [`ModuleNames::root_line`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RootLine {
    There,
    Perhaps,
    No,
}
