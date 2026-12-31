//! The records that some code can ask, and what was found in them. Members with the same packages have one of these together.

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, RwLock},
};

use super::{
    super::{
        in_code::Of,
        ty::{PackageId, StdId, TraitKey},
    },
    Record,
    index::ByHead,
};

#[derive(Default)]
pub(super) struct Shared {
    /// By the number of the package. `None` for one that the code does not depend on. The first is the standard library.
    pub(super) records: Vec<Option<Arc<Record>>>,
    /// The impls of the packages after the first, by their trait. As in rustc, all packages are gone through when something
    /// first asks about a trait (`trait_impls_of`): most traits are never asked about.
    impls: RwLock<HashMap<StdId, Arc<ByHead<StdId>>>>,
    hidden: OnceLock<HiddenPlaces>,
}

/// The impls of all packages that no list has, by their trait: the package and the place in [`Record::hidden`]. `None` for a
/// trait of the library, or one that nobody knows.
type HiddenPlaces = HashMap<Option<StdId>, Vec<(PackageId, usize)>>;

impl Shared {
    pub(super) fn new(records: Vec<Option<Arc<Record>>>) -> Self {
        Self {
            records,
            ..Self::default()
        }
    }

    pub(super) fn impls(&self, of_trait: StdId) -> Arc<ByHead<StdId>> {
        let is_poisoned = "no thread panics while it holds this";
        if let Some(known) = self.impls.read().expect(is_poisoned).get(&of_trait) {
            return known.clone();
        }
        let mut all = ByHead::default();
        for record in self.records.iter().skip(1).flatten() {
            let at = record.index.traits.get(&of_trait);
            if let Some(at) = at {
                all.extend(&record.index.impls[*at]);
            }
        }
        let mut impls = self.impls.write().expect(is_poisoned);
        impls.entry(of_trait).or_insert(Arc::new(all)).clone()
    }

    pub(super) fn hidden(&self) -> &HiddenPlaces {
        self.hidden.get_or_init(|| {
            let mut hidden = HiddenPlaces::new();
            for (record, package) in self.records.iter().zip(0..) {
                let headers = record.iter().flat_map(|record| &record.hidden);
                for (at, header) in headers.enumerate() {
                    let Of::Trait(of_trait, _) = &header.of else {
                        continue;
                    };
                    let id = of_trait.as_ref().and_then(|of| match of.key {
                        TraitKey::Std(id) => Some(id),
                        _ => None,
                    });
                    let all = hidden.entry(id).or_default();
                    all.push((PackageId(package), at));
                }
            }
            hidden
        })
    }
}
