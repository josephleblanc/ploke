//! What the names in a package mean in the others of the same run, before the packages are stored.

use std::sync::{Mutex, PoisonError};

use super::*;

/// Packages with only the rows that say where their names lead.
pub struct Linked {
    db: Db<MemStorage>,
    packages: Packages,
}

impl Linked {
    /// `db` has the packages and the links between them.
    pub fn read(db: Db<MemStorage>, crates: &BTreeSet<Uuid>) -> Result<Self, TransformError> {
        let packages = Packages::read(&db, crates)?;
        Ok(Self { db, packages })
    }

    pub fn links_of(&self, user: Uuid) -> Result<OutsideLinks, TransformError> {
        outside_links(&self.db, user)
    }

    /// The packages that `user` depends on, also through others.
    pub fn used_by(&self, user: Uuid) -> BTreeSet<Uuid> {
        let mut found = BTreeSet::from([user]);
        let mut next = vec![user];
        while let Some(at) = next.pop() {
            let dependencies = self.packages.dependencies.get(&at).into_iter().flatten();
            for dependency in dependencies {
                if let Ok(id) = self.packages.named(at, &dependency.name)
                    && found.insert(id)
                {
                    next.push(id);
                }
            }
        }
        // With a dev-dependency it can lead back.
        found.remove(&user);
        found
    }

    pub fn names_in(&self, user: Uuid) -> NamesIn<'_> {
        NamesIn {
            linked: self,
            user,
            state: Mutex::default(),
        }
    }
}

/// Follows the paths in the code of one package. Several threads can ask at once.
pub struct NamesIn<'l> {
    linked: &'l Linked,
    user: Uuid,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    offers: HashMap<Uuid, Offers>,
    /// Code names the same item again and again.
    known: HashMap<Vec<Vec<String>>, Option<Vec<Uuid>>>,
    /// The first one. Whoever asks gets no item then, and `finish` tells of it.
    error: Option<TransformError>,
}

impl NamesIn<'_> {
    /// The items of other packages at `paths`. None if one of them can lead to something that is not known.
    pub fn lead_to(&self, paths: &[Vec<String>]) -> Option<Vec<Uuid>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = state.known.get(paths) {
            return known.clone();
        }
        let found = self.follow(paths, &mut state.offers);
        let found = found.unwrap_or_else(|error| {
            state.error.get_or_insert(error);
            None
        });
        state.known.insert(paths.to_vec(), found.clone());
        found
    }

    fn follow(
        &self,
        paths: &[Vec<String>],
        offers: &mut HashMap<Uuid, Offers>,
    ) -> Result<Option<Vec<Uuid>>, TransformError> {
        let mut lookup = Lookup {
            db: &self.linked.db,
            packages: &self.linked.packages,
            offers,
            names: Names::OF_ITEMS,
            open: Vec::new(),
        };
        let mut found = BTreeSet::new();
        for path in paths {
            match lookup.follow(self.user, path)? {
                Ok(items) => found.extend(items.into_iter().map(|item| item.id)),
                Err(gap) if code::is_nowhere(&gap) => {}
                Err(_) => return Ok(None),
            }
        }
        Ok(Some(found.into_iter().collect()))
    }

    pub fn finish(self) -> Result<(), TransformError> {
        let state = self.state.into_inner();
        let state = state.unwrap_or_else(PoisonError::into_inner);
        state.error.map_or(Ok(()), Err)
    }
}
