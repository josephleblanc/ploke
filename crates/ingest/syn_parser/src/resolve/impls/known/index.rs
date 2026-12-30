//! Where an impl or a method of the standard library can be. There are thousands of them, and almost none fits.

use std::collections::{BTreeMap, HashMap};

use super::{
    super::{
        ImplDef,
        ty::{StdId, TraitKey, TraitRef, Ty, TypeKey},
    },
    Items, StdItem,
};

/// The outermost layer of a type. Two types with different ones are never the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Head {
    Item(StdId),
    Builtin(&'static str),
    Reference(bool),
    Pointer(bool),
    Slice,
    Array,
    Tuple(usize),
    Function,
    Never,
    Object,
    /// A type of the package or a parameter in it. `std` has no impl for only that.
    Other,
}

impl Head {
    /// `None` if it can be any of these.
    fn of(ty: &Ty) -> Option<Self> {
        Some(match ty {
            Ty::Item(TypeKey::Std(id), _) => Self::Item(*id),
            Ty::Builtin(name) => Self::Builtin(name),
            Ty::Reference(is_mutable, _) => Self::Reference(*is_mutable),
            Ty::Pointer(is_mutable, _) => Self::Pointer(*is_mutable),
            Ty::Slice(_) => Self::Slice,
            Ty::Array(..) => Self::Array,
            Ty::Tuple(parts) => Self::Tuple(parts.len()),
            Ty::Function { .. } => Self::Function,
            Ty::Never => Self::Never,
            Ty::Object(_) => Self::Object,
            Ty::Item(TypeKey::Own(_), _) | Ty::Param(_) | Ty::Opaque(..) => Self::Other,
            Ty::Outside { .. } | Ty::Assoc(_) | Ty::Var(_) | Ty::Open(_) => return None,
        })
    }

    /// The same for the type of an impl, where a parameter stands for any type.
    fn of_impl(ty: &Ty) -> Option<Self> {
        match ty {
            Ty::Param(_) => None,
            ty => Self::of(ty),
        }
    }
}

struct ByHead<T> {
    of_any: Vec<T>,
    by_head: BTreeMap<Head, Vec<T>>,
}

impl<T> Default for ByHead<T> {
    fn default() -> Self {
        Self {
            of_any: Vec::new(),
            by_head: BTreeMap::new(),
        }
    }
}

impl<T: Copy + Ord> ByHead<T> {
    fn add(&mut self, of: &Ty, value: T) {
        match Head::of_impl(of) {
            Some(head) => self.by_head.entry(head).or_default().push(value),
            None => self.of_any.push(value),
        }
    }

    /// Those that can be about `ty`, in the order of the source.
    fn about(&self, ty: Option<&Ty>) -> Vec<T> {
        let mut found = self.of_any.clone();
        match ty.and_then(Head::of) {
            Some(head) => found.extend(self.by_head.get(&head).into_iter().flatten()),
            None => found.extend(self.by_head.values().flatten()),
        }
        found.sort_unstable();
        found
    }
}

#[derive(Default)]
pub(super) struct Index {
    /// The impls of each trait.
    impls: HashMap<StdId, ByHead<u32>>,
    /// What impls without a trait have, by its name.
    items: HashMap<String, ByHead<StdItem>>,
}

impl Index {
    pub(super) fn of(impls: &[ImplDef], items: &[Items]) -> Self {
        let mut index = Self::default();
        for (def, at) in impls.iter().zip(0..) {
            if let Some(TraitRef { key, .. }) = &def.of_trait {
                if let TraitKey::Std(id) = key {
                    let same = index.impls.entry(*id).or_default();
                    same.add(&def.self_type, at);
                }
                continue;
            }
            let Some(own) = items.get(at as usize) else {
                continue;
            };
            let methods = own.methods.iter().zip(0..);
            let methods = methods.filter(|(own, _)| own.is_public);
            let methods = methods.map(|(own, of)| (&own.name, StdItem::OfImpl(at, of)));
            let consts = own.consts.iter().zip(0..);
            let consts = consts.filter(|(own, _)| own.is_public);
            let consts = consts.map(|(own, of)| (&own.name, StdItem::ConstOfImpl(at, of)));
            for (name, item) in methods.chain(consts) {
                let same = index.items.entry(name.clone()).or_default();
                same.add(&def.self_type, item);
            }
        }
        index
    }

    /// The impls of the trait that can be about `ty`, or all of them.
    pub(super) fn impls(&self, id: StdId, ty: Option<&Ty>) -> Vec<u32> {
        self.impls.get(&id).map_or(Vec::new(), |of| of.about(ty))
    }

    /// What impls without a trait can give `ty` as `name`.
    pub(super) fn items(&self, ty: &Ty, name: &str) -> Vec<StdItem> {
        self.items
            .get(name)
            .map_or(Vec::new(), |of| of.about(Some(ty)))
    }
}
