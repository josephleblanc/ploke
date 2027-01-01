//! For code of the standard library itself: the keys that its items have in the record.
//!
//! In the code of `core`, `Option` is an item of the package, while a literal or an operator leads to what the record has. So
//! that one type does not have two keys, the items get those of the record. Such code is read as if it stood outside of its own
//! package and could see all that is private there: fields, methods and impls come from the record.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use super::{
    super::{
        ImplKey,
        lower::internal,
        ty::{PackageId, StdId, TraitKey, Ty, TypeKey},
    },
    Known, StdItem, StdRecord,
    index::ByHead,
    make::{Numbers, Source},
    names::OTHER_NAMES,
};
use crate::{
    ParserOutput,
    error::SynParserError,
    parser::{
        nodes::{OrdinaryTypeDefId, TraitNodeId},
        std_source::{StdVersion, UsedStd},
    },
};

pub(super) struct Keys {
    types: HashMap<OrdinaryTypeDefId, StdId>,
    traits: HashMap<TraitNodeId, StdId>,
    nodes: HashMap<StdId, OrdinaryTypeDefId>,
    /// What impls without a trait have and no other package can use, by its name.
    private: BTreeMap<String, ByHead<StdItem>>,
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
        let record = Arc::new(Self::of(&sources)?.for_itself(&sources));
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

    /// This record for the code that it was made from: `sources` are the same, in the same order.
    fn for_itself(&self, sources: &[Source<'_>]) -> Self {
        let Numbers { types, traits, .. } = Numbers::of_sources(sources, PackageId::STD);
        let mut private: BTreeMap<String, ByHead<StdItem>> = BTreeMap::new();
        let record = self.0.std();
        for (def, own) in record.impls.iter().zip(record.items.iter()) {
            let (ImplKey::Std(at), None) = (def.key, &def.of_trait) else {
                continue;
            };
            let methods = own.methods.iter().zip(0..);
            let methods = methods.filter(|(own, _)| !own.is_public);
            let methods = methods.map(|(own, of)| (&own.name, StdItem::OfImpl(at, of)));
            let consts = own.consts.iter().zip(0..);
            let consts = consts.filter(|(own, _)| !own.is_public);
            let consts = consts.map(|(own, of)| (&own.name, StdItem::ConstOfImpl(at, of)));
            for (name, item) in methods.chain(consts) {
                let of_name = private.entry(name.clone()).or_default();
                of_name.add(&def.self_type, item);
            }
        }
        let keys = Keys {
            nodes: types.iter().map(|(id, at)| (*at, *id)).collect(),
            types,
            traits,
            private,
        };
        // `libc` and `hashbrown` too
        let roots = record.tree.roots.keys().cloned();
        let names = roots.chain(OTHER_NAMES.map(|(other, _)| other.to_string()));
        Self(Known {
            names: names.map(|name| (name, Some(PackageId::STD))).collect(),
            keys: Some(Arc::new(keys)),
            ..self.0.clone()
        })
    }
}

impl Known {
    /// Whether the code that asks is that of the standard library.
    pub(in crate::resolve::impls) fn is_for_itself(&self) -> bool {
        self.keys.is_some()
    }

    pub(in crate::resolve::impls) fn type_key(&self, id: OrdinaryTypeDefId) -> TypeKey {
        let at = self.keys.as_ref().and_then(|keys| keys.types.get(&id));
        at.map_or(TypeKey::Own(id), |at| TypeKey::Std(*at))
    }

    pub(in crate::resolve::impls) fn own_trait_key(&self, id: TraitNodeId) -> TraitKey {
        let at = self.keys.as_ref().and_then(|keys| keys.traits.get(&id));
        at.map_or(TraitKey::Own(id), |at| TraitKey::Std(*at))
    }

    /// The item of the code that `ty` is.
    pub(in crate::resolve::impls) fn own_def(&self, ty: &Ty) -> Option<OrdinaryTypeDefId> {
        match ty {
            Ty::Item(TypeKey::Own(id), _) => Some(*id),
            Ty::Item(TypeKey::Std(at), _) => self.keys.as_ref()?.nodes.get(at).copied(),
            _ => None,
        }
    }

    pub(super) fn private_items(&self, ty: &Ty, name: &str) -> Vec<StdItem> {
        let of_name = self.keys.as_ref().and_then(|keys| keys.private.get(name));
        of_name.map_or(Vec::new(), |all| all.about(Some(ty)))
    }
}
