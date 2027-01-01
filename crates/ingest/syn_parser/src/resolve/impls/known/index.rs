//! Where an impl or a method in a record can be. There are thousands of them, and almost none fits.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use super::{
    super::{
        ImplDef, ImplKey,
        ty::{StdId, TraitKey, TraitRef, Ty, TypeKey},
    },
    Items, StdItem,
    stored::{Bytes, In, List, Out, Stored, stored},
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
    /// A type of the code that asks, or a parameter in it. No other package has an impl for only that.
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
            Ty::Item(TypeKey::Own(_), _) | Ty::Param(_) | Ty::Opaque(..) | Ty::Code(_) => {
                Self::Other
            }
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

stored!(enum Head {
    0 = Item(id),
    1 = Builtin(name),
    2 = Reference(is_mutable),
    3 = Pointer(is_mutable),
    4 = Slice,
    5 = Array,
    6 = Tuple(len),
    7 = Function,
    8 = Never,
    9 = Object,
    10 = Other,
});

#[derive(Clone)]
pub(super) struct ByHead<T> {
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

impl<T: Stored> Stored for ByHead<T> {
    fn put(&self, to: &mut Out) {
        let Self { of_any, by_head } = self;
        of_any.put(to);
        by_head.put(to);
    }

    fn take(from: &mut In<'_>) -> Self {
        let of_any = Stored::take(from);
        let mut by_head: BTreeMap<Head, Vec<T>> = BTreeMap::new();
        for (head, all) in Vec::<(Head, Vec<T>)>::take(from) {
            // A type of the code itself is no other head than any more of them.
            let head = match head {
                Head::Item(id) if from.own_type(id).is_some() => Head::Other,
                head => head,
            };
            by_head.entry(head).or_default().extend(all);
        }
        Self { of_any, by_head }
    }
}

impl<T: Copy + Ord> ByHead<T> {
    pub(super) fn add(&mut self, of: &Ty, value: T) {
        match Head::of_impl(of) {
            Some(head) => self.by_head.entry(head).or_default().push(value),
            None => self.of_any.push(value),
        }
    }

    pub(super) fn extend(&mut self, other: &Self) {
        self.of_any.extend(&other.of_any);
        for (head, all) in &other.by_head {
            self.by_head.entry(*head).or_default().extend(all);
        }
    }

    /// Those that can be about `ty`, in the order of the source.
    pub(super) fn about(&self, ty: Option<&Ty>) -> Vec<T> {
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
    /// The traits, also of other packages, that have an impl here, with the place of each in `impls`.
    pub(super) traits: HashMap<StdId, usize>,
    pub(super) impls: List<ByHead<StdId>>,
    /// What impls without a trait have, by the number of its name in the bytes.
    pub(super) items: List<ByHead<StdItem>>,
    /// Those of a stored record. The hand-written table has no such items.
    pub(super) names: Option<Arc<Bytes>>,
}

impl Index {
    /// Without the items, which have a place only by the numbers of their names.
    pub(super) fn of(impls: &List<ImplDef>) -> Self {
        Self::without(impls, &HashSet::new())
    }

    /// The same without these impls.
    pub(super) fn without(impls: &List<ImplDef>, hidden: &HashSet<StdId>) -> Self {
        let mut by_trait: BTreeMap<StdId, ByHead<StdId>> = BTreeMap::new();
        for def in impls.iter() {
            if let Some(TraitRef { key, .. }) = &def.of_trait
                && let (TraitKey::Std(of_trait), ImplKey::Std(id)) = (key, def.key)
                && !hidden.contains(&id)
            {
                by_trait
                    .entry(*of_trait)
                    .or_default()
                    .add(&def.self_type, id);
            }
        }
        let (traits, impls): (Vec<_>, Vec<_>) = by_trait.into_iter().unzip();
        Self {
            traits: traits.into_iter().zip(0..).collect(),
            impls: impls.into(),
            ..Self::default()
        }
    }

    /// What impls without a trait have, for each of `names`, which are sorted. Each item is asked with whether it is public.
    pub(super) fn items_by(
        names: &[String],
        impls: &List<ImplDef>,
        items: &List<Items>,
        is_offered: fn(bool) -> bool,
    ) -> List<ByHead<StdItem>> {
        let mut by_name: Vec<ByHead<StdItem>> = names.iter().map(|_| ByHead::default()).collect();
        for (def, own) in impls.iter().zip(items.iter()) {
            let ImplKey::Std(at) = def.key else {
                continue;
            };
            if def.of_trait.is_some() {
                continue;
            }
            let methods = own.methods.iter().zip(0..);
            let methods = methods.filter(|(own, _)| is_offered(own.is_public));
            let methods = methods.map(|(own, of)| (&own.name, StdItem::OfImpl(at, of)));
            let consts = own.consts.iter().zip(0..);
            let consts = consts.filter(|(own, _)| is_offered(own.is_public));
            let consts = consts.map(|(own, of)| (&own.name, StdItem::ConstOfImpl(at, of)));
            for (name, item) in methods.chain(consts) {
                // The first time, the names are not known yet.
                if let Ok(number) = names.binary_search(name) {
                    by_name[number].add(&def.self_type, item);
                }
            }
        }
        by_name.into()
    }

    /// The impls of the trait that can be about `ty`, or all of them.
    pub(super) fn impls(&self, id: StdId, ty: Option<&Ty>) -> Vec<StdId> {
        let at = self.traits.get(&id);
        at.map_or(Vec::new(), |at| self.impls[*at].about(ty))
    }

    /// What impls without a trait can give `ty` as `name`.
    pub(super) fn items(&self, ty: &Ty, name: &str) -> Vec<StdItem> {
        let number = self.names.as_ref().and_then(|names| names.number_of(name));
        number.map_or(Vec::new(), |at| self.items[at].about(Some(ty)))
    }
}
