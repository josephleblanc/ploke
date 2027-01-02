//! The ways by which glob imports lead from the code that asks for a name to a module.
//!
//! A name comes through if each module on the way may see it, and it is enough that one way lets it through: `select_glob_decl` in
//! `rustc_resolve/src/imports.rs` keeps the widest visibility. So a glob import is looked through again if the modules on another
//! way may see more. Not for each way, as modules that all have `pub use` of each other give more ways than anybody can walk.

use super::*;

/// `users`, and `place`, whose glob import leads on. The first of them is the code that asks, which also says what the build is.
/// Of the modules after it there is just one for each target, the innermost one around all: visibility asks no more of a module than
/// whether it is in another one (`is_accessible_from` in `rustc_resolve/src/lib.rs`), and several are in a module if that one is.
pub(super) fn through<'a>(users: &[Place<'a>], place: Place<'a>) -> Vec<Place<'a>> {
    let mut all = users.to_vec();
    let same = all[1..].iter_mut().find(|user| user.is_in(place.names));
    let Some(user) = same else {
        all.push(place);
        return all;
    };
    let tree = place.names.tree;
    let around = tree.with_parents(place.module);
    let common = tree.with_parents(user.module);
    let common = common.into_iter().find(|module| around.contains(module));
    *user = place.names.at(common.unwrap_or(tree.root()));
    all
}

/// The glob imports that were looked through for one name, each with those who did.
pub(super) struct Ways<'a> {
    /// The imports that do not count, as their own path is asked for.
    pub(super) open: FxHashSet<ImportNodeId>,
    seen: FxHashMap<ImportNodeId, Vec<Vec<Place<'a>>>>,
}

impl<'a> Ways<'a> {
    pub(super) fn new(open: FxHashSet<ImportNodeId>) -> Self {
        Self {
            open,
            seen: FxHashMap::default(),
        }
    }

    /// Whether `users` can get more through `glob` than those before them. In a circle nobody does.
    pub(super) fn enter(&mut self, glob: ImportNodeId, users: &[Place<'a>]) -> bool {
        if self.open.contains(&glob) {
            return false;
        }
        let seen = self.seen.entry(glob).or_default();
        if seen.iter().any(|known| sees_all_of(known, users)) {
            return false;
        }
        seen.push(users.to_vec());
        true
    }
}

/// Whether `users` see all that `others` see. The same code asks for both.
pub(super) fn sees_all_of(users: &[Place<'_>], others: &[Place<'_>]) -> bool {
    users[1..].iter().all(|user| {
        let mut same = others[1..].iter();
        let same = same.find(|other| other.is_in(user.names));
        let tree = user.names.tree;
        same.is_some_and(|other| tree.with_parents(user.module).contains(&other.module))
    })
}
