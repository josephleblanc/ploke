//! For code of the standard library itself: the keys that its items have in the record.
//!
//! In the code of `core`, `Option` is an item of the package, while a literal or an operator leads to what the record has. So
//! that one type does not have two keys, the items get those of the record: as `Option`, `crate::option::Option` or
//! `core::option::Option`, and by what `core::prelude::v1::Some` makes. Such code is read as if it stood outside of its own
//! package: fields, methods and impls come from the record, and those that are private too, for who may name them.

use std::{collections::HashMap, sync::Arc};

use super::{
    super::{
        AssocId,
        lower::internal,
        ty::{PackageId, StdId, TraitKey, TypeKey},
    },
    Known, Record, StdItem, StdRecord,
    file::{bytes_of_std, of_std},
    make::record_of,
    names::OTHER_NAMES,
};
use crate::{
    ParserOutput,
    error::SynParserError,
    parser::{
        bodies::BodyOwnerId,
        nodes::{FunctionNodeId, MethodNodeId, OrdinaryTypeDefId, TraitNodeId},
        std_source::{StdVersion, UsedStd},
    },
};

#[derive(Debug, Clone)]
pub(super) struct Keys {
    pub(super) types: HashMap<OrdinaryTypeDefId, StdId>,
    /// The same the other way round.
    pub(super) nodes: HashMap<StdId, OrdinaryTypeDefId>,
    pub(super) traits: HashMap<TraitNodeId, StdId>,
    pub(super) functions: HashMap<FunctionNodeId, StdId>,
    /// Those of traits and impls.
    pub(super) methods: HashMap<MethodNodeId, StdItem>,
    /// What is in an impl without a trait and not public. Only the code of the package itself can name these, and not all of it.
    pub(super) private: HashMap<StdItem, AssocId>,
    /// Whether each place in the code lists the functions of `std` that run there: see `Impls::lists_runs`. Without it the code
    /// is read for the record, which keeps what a function does for any types.
    pub(super) lists_runs: bool,
}

impl StdRecord {
    /// Makes the record of `packages` and gives it to each of them. Each can use those before it, and the last one is `std`.
    pub fn add_to_itself(
        version: &StdVersion,
        packages: &mut [ParserOutput],
    ) -> Result<(), SynParserError> {
        let sources = packages.iter().map(|output| {
            let graph = output.merged_graph.as_ref();
            let graph = graph.ok_or_else(|| internal("a package without a graph"))?;
            Ok((graph, &output.module_trees[..]))
        });
        let sources = sources.collect::<Result<Vec<_>, SynParserError>>()?;
        let record = record_of(&sources)?;
        let keys = record.keys.clone();
        let keys = keys.ok_or_else(|| internal("a record of `std` without keys"))?;
        // Only one from bytes finds what an impl without a trait has: see `Index::items`.
        let record = Arc::new(of_std(bytes_of_std(&record)?).for_itself(&keys));
        for output in packages {
            let graph = output.merged_graph.as_mut();
            let context = graph.and_then(|graph| graph.crate_context.as_mut());
            let context = context.ok_or_else(|| internal("a package without a name"))?;
            context.used.std = Some(UsedStd {
                version: version.clone(),
                record: record.clone(),
            });
        }
        Ok(())
    }

    /// The function with the code of `owner`, which is code of `std`. `None` for a const, a static and a macro.
    pub fn item_of(&self, owner: BodyOwnerId) -> Option<StdItem> {
        match owner {
            BodyOwnerId::Function(id) => self.0.own_function(id),
            BodyOwnerId::Method(id) => self.0.own_method(id),
            BodyOwnerId::Const(_)
            | BodyOwnerId::Static(_)
            | BodyOwnerId::AssocConst(_)
            | BodyOwnerId::Macro(_) => None,
        }
    }
}

impl Known {
    /// The same for the code that `record` was made of.
    pub(super) fn of_source(record: Record, keys: Arc<Keys>) -> Self {
        Self {
            keys: Some(keys),
            ..Self::of_std(record)
        }
    }

    /// The same, where each place lists what runs there.
    fn for_itself(mut self, keys: &Keys) -> StdRecord {
        self.std_mut().offer_private();
        // `libc` and `hashbrown` too
        let roots = self.std().tree.roots.keys().cloned();
        let names = roots.chain(OTHER_NAMES.map(|(other, _)| other.to_string()));
        let names = names.map(|name| (name, Some(PackageId::STD))).collect();
        StdRecord(Self {
            names,
            keys: Some(Arc::new(Keys {
                lists_runs: true,
                ..keys.clone()
            })),
            ..self
        })
    }

    /// Whether code of the package itself is read: see [`Keys`].
    pub(in crate::resolve::impls) fn is_of_source(&self) -> bool {
        self.keys.is_some()
    }

    pub(in crate::resolve::impls) fn lists_runs(&self) -> bool {
        self.keys.as_ref().is_some_and(|keys| keys.lists_runs)
    }

    /// The node of an item that is not public: who can name it, its visibility says. `None` if everyone can.
    pub(in crate::resolve::impls) fn private_node(&self, item: StdItem) -> Option<AssocId> {
        self.keys.as_ref()?.private.get(&item).copied()
    }

    /// The key of a type of the graph.
    pub(in crate::resolve::impls) fn key_of_type(&self, id: OrdinaryTypeDefId) -> TypeKey {
        let keys = self.keys.as_ref();
        let at = keys.and_then(|keys| keys.types.get(&id));
        at.map_or(TypeKey::Own(id), |at| TypeKey::Std(*at))
    }

    /// The key of a trait of the graph.
    pub(in crate::resolve::impls) fn key_of_trait(&self, id: TraitNodeId) -> TraitKey {
        let keys = self.keys.as_ref();
        let at = keys.and_then(|keys| keys.traits.get(&id));
        at.map_or(TraitKey::Own(id), |at| TraitKey::Std(*at))
    }

    /// The type of the graph that has this key.
    pub(in crate::resolve::impls) fn node_of_type(
        &self,
        key: TypeKey,
    ) -> Option<OrdinaryTypeDefId> {
        match key {
            TypeKey::Own(id) => Some(id),
            TypeKey::Std(id) => self.keys.as_ref()?.nodes.get(&id).copied(),
        }
    }

    /// A function of the code, by its key in the record. Only where each place lists what runs there.
    pub(in crate::resolve::impls) fn own_function(&self, id: FunctionNodeId) -> Option<StdItem> {
        let keys = self.keys.as_ref().filter(|keys| keys.lists_runs)?;
        Some(StdItem::Function(*keys.functions.get(&id)?))
    }

    pub(in crate::resolve::impls) fn own_method(&self, id: MethodNodeId) -> Option<StdItem> {
        let keys = self.keys.as_ref().filter(|keys| keys.lists_runs)?;
        keys.methods.get(&id).copied()
    }
}
