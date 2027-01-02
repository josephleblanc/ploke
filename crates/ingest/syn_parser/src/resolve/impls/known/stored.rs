//! The record as bytes, for the file and for the memory.
//!
//! A program asks for a small part of the standard library. So the bytes stay as they are, and an entry of a [`List`] is
//! made from them when it is first asked for. rustc does the same with its `.rmeta` (`LazyTable` in
//! `rustc_metadata/src/rmeta/table.rs`).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::{Index as At, IndexMut},
    sync::{Arc, OnceLock},
};

use super::{
    super::{
        ImplDef, ImplKey,
        args::{ConstPlace, ConstValue, Literal, ParamKind},
        in_code::{Header, Of},
        lives::Lives,
        lower::internal,
        ty::{
            Arg, AssocOf, CodePlace, CodeTy, Const, Doubt, Goal, OpaqueId, OpenId, PackageId,
            ParamKey, StdId, TraitKey, TraitRef, Ty, TypeKey,
        },
    },
    AssocType, Code, Field, Gap, Home, Index, Items, Known, KnownConst, KnownFn, KnownTrait,
    KnownType, Param, Record, StdItem, Step, StepArg,
    tree::{Module, NamedItem, Tree},
};
use crate::{
    error::SynParserError,
    parser::nodes::{
        AnyNodeId, AnyTypeId, ConstNodeId, GenericParamNodeId, ImplNodeId, MacroCallNodeId,
        OrdinaryTypeDefId, TraitNodeId,
    },
    resolve::unresolved::{BUILTIN_TYPES, Importable},
};

/// Each number has four bytes, the lowest first.
const WIDTH: usize = 4;

/// Something with a form in bytes. `take` reads what `put` wrote. The bytes are checked before that, so anything else in them
/// is a fault of ploke, and stops it.
pub(in super::super) trait Stored: Sized {
    fn put(&self, to: &mut Out);
    fn take(from: &mut In<'_>) -> Self;
}

// ---- Bytes ----

/// The bytes of a record. In front stand all names, in order and each once.
pub(super) struct Bytes {
    all: Arc<Vec<u8>>,
    names: Place,
    /// The number of each package that something here is of, in this run. The first is the package of the record.
    packages: Vec<PackageId>,
    /// What is read as an item of the code itself.
    ours: Option<Arc<Ours>>,
}

/// The nodes of items, by the keys that the record of their package has for them.
#[derive(Default)]
pub(super) struct Ours {
    pub(super) types: HashMap<StdId, OrdinaryTypeDefId>,
    pub(super) traits: HashMap<StdId, TraitNodeId>,
    /// All that a path can lead to.
    pub(super) items: HashMap<NamedItem, Importable>,
}

/// Where a list is: the start of each entry and the end of the last one, then the entries.
#[derive(Clone, Copy)]
struct Place {
    start: usize,
    len: usize,
}

impl Bytes {
    fn number(&self, at: usize) -> usize {
        let bytes = self.all[at..at + WIDTH].try_into().expect("four bytes");
        u32::from_le_bytes(bytes) as usize
    }

    fn list(&self, start: usize) -> Place {
        Place {
            start: start + WIDTH,
            len: self.number(start),
        }
    }

    fn entry(&self, of: Place, at: usize) -> std::ops::Range<usize> {
        assert!(at < of.len, "{at} of {}", of.len);
        let start = of.start + at * WIDTH;
        self.number(start)..self.number(start + WIDTH)
    }

    fn name(&self, number: usize) -> &str {
        let bytes = &self.all[self.entry(self.names, number)];
        std::str::from_utf8(bytes).expect("a name")
    }

    pub(super) fn all_names(&self) -> Vec<String> {
        let names = (0..self.names.len).map(|number| self.name(number).to_string());
        names.collect()
    }

    pub(super) fn number_of(&self, name: &str) -> Option<usize> {
        let (mut from, mut to) = (0, self.names.len);
        while from < to {
            let middle = (from + to) / 2;
            match self.name(middle).cmp(name) {
                std::cmp::Ordering::Less => from = middle + 1,
                std::cmp::Ordering::Equal => return Some(middle),
                std::cmp::Ordering::Greater => to = middle,
            }
        }
        None
    }
}

/// Reads one entry.
pub(in super::super) struct In<'b> {
    of: &'b Bytes,
    at: usize,
}

impl<'b> In<'b> {
    pub(super) fn byte(&mut self) -> u8 {
        self.at += 1;
        self.of.all[self.at - 1]
    }

    /// Seven bits in each byte, the lowest first. The highest bit says that more follow.
    fn number(&mut self) -> usize {
        let (mut number, mut shift) = (0, 0);
        loop {
            let byte = self.byte();
            number |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return number;
            }
            shift += 7;
        }
    }

    fn name(&mut self) -> &'b str {
        let number = self.number();
        self.of.name(number)
    }

    /// The type of the code itself that has this key.
    pub(super) fn own_type(&self, id: StdId) -> Option<OrdinaryTypeDefId> {
        self.of.ours.as_ref()?.types.get(&id).copied()
    }

    fn own_trait(&self, id: StdId) -> Option<TraitNodeId> {
        self.of.ours.as_ref()?.traits.get(&id).copied()
    }
}

/// Writes a record.
pub(in super::super) struct Out {
    pub(super) bytes: Vec<u8>,
    names: Names,
    /// As in [`Bytes`]. In the bytes a package is its place here, so that they hold in another run too.
    packages: Vec<PackageId>,
    /// What has no place in a record.
    wrong: Option<String>,
}

enum Names {
    /// The first time, only the names are looked for.
    Found(BTreeSet<String>),
    Numbers(HashMap<String, usize>),
    /// Names stand in the bytes themselves, and also in the place of all numbers. See [`Known::text_of`].
    Text(Arc<Known>),
}

impl Known {
    /// What a record has of `one`, with names for what is a number there. So two builds of a package, which have other
    /// numbers, have the same bytes for what is the same in both.
    pub(super) fn text_of(self: &Arc<Self>, one: &impl Stored) -> Vec<u8> {
        let mut out = Out {
            bytes: Vec::new(),
            names: Names::Text(self.clone()),
            packages: Vec::new(),
            wrong: None,
        };
        one.put(&mut out);
        out.bytes
    }
}

impl Out {
    fn number(&mut self, mut number: usize) {
        while number > 0x7f {
            self.bytes.push(number as u8 | 0x80);
            number >>= 7;
        }
        self.bytes.push(number as u8);
    }

    fn name(&mut self, name: &str) {
        let number = match &mut self.names {
            Names::Found(all) => {
                all.insert(name.to_string());
                0
            }
            Names::Numbers(all) => all[name],
            Names::Text(_) => {
                self.bytes.extend(name.as_bytes());
                self.bytes.push(0);
                return;
            }
        };
        self.number(number);
    }

    /// `None` if numbers are written.
    fn text(&self) -> Option<Arc<Known>> {
        match &self.names {
            Names::Text(known) => Some(known.clone()),
            Names::Found(_) | Names::Numbers(_) => None,
        }
    }

    fn fixed(&mut self, at: usize, number: usize) {
        let number = u32::try_from(number).expect("a record is small");
        self.bytes[at..at + WIDTH].copy_from_slice(&number.to_le_bytes());
    }

    fn room(&mut self, numbers: usize) -> usize {
        let at = self.bytes.len();
        self.bytes.resize(at + numbers * WIDTH, 0);
        at
    }

    fn list<T>(&mut self, len: usize, all: impl Iterator<Item = T>, put: impl Fn(&mut Self, T)) {
        let start = self.room(len + 2);
        self.fixed(start, len);
        for (one, at) in all.zip(1..) {
            self.fixed(start + at * WIDTH, self.bytes.len());
            put(self, one);
        }
        self.fixed(start + (len + 1) * WIDTH, self.bytes.len());
    }
}

// ---- Lists ----

/// A list in the record.
pub(in super::super) struct List<T>(Entries<T>);

enum Entries<T> {
    Made(Vec<T>),
    Stored {
        bytes: Arc<Bytes>,
        place: Place,
        /// Those that somebody has asked for.
        read: Box<[OnceLock<Box<T>>]>,
    },
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self(Entries::Made(Vec::new()))
    }
}

impl<T> From<Vec<T>> for List<T> {
    fn from(all: Vec<T>) -> Self {
        Self(Entries::Made(all))
    }
}

impl<T> List<T> {
    pub(super) fn len(&self) -> usize {
        match &self.0 {
            Entries::Made(all) => all.len(),
            Entries::Stored { place, .. } => place.len,
        }
    }

    fn made(&mut self) -> &mut Vec<T> {
        match &mut self.0 {
            Entries::Made(all) => all,
            Entries::Stored { .. } => unreachable!("a stored record does not change"),
        }
    }

    pub(super) fn push(&mut self, one: T) {
        self.made().push(one);
    }

    fn at(bytes: &Arc<Bytes>, start: usize) -> Self {
        let place = bytes.list(start);
        Self(Entries::Stored {
            bytes: bytes.clone(),
            place,
            read: (0..place.len).map(|_| OnceLock::new()).collect(),
        })
    }
}

impl<T: Stored> List<T> {
    /// All of them. That reads each one, and it stays in memory.
    pub(in super::super) fn iter(&self) -> impl Iterator<Item = &T> {
        (0..self.len()).map(|at| &self[at])
    }

    fn put(&self, to: &mut Out) {
        to.list(self.len(), self.iter(), |to, one| one.put(to));
    }
}

impl<T: Stored> At<usize> for List<T> {
    type Output = T;

    fn index(&self, at: usize) -> &T {
        match &self.0 {
            Entries::Made(all) => &all[at],
            Entries::Stored { bytes, place, read } => read[at].get_or_init(|| {
                let entry = bytes.entry(*place, at);
                let mut from = In {
                    of: bytes,
                    at: entry.start,
                };
                let one = T::take(&mut from);
                assert_eq!(from.at, entry.end, "the end of entry {at}");
                Box::new(one)
            }),
        }
    }
}

impl<T: Stored> IndexMut<usize> for List<T> {
    fn index_mut(&mut self, at: usize) -> &mut T {
        &mut self.made()[at]
    }
}

// ---- The whole ----

impl Record {
    /// The record of `package` in bytes, and the packages that something in it is of, with `package` as the first.
    pub(super) fn to_bytes(
        &self,
        package: PackageId,
    ) -> Result<(Vec<u8>, Vec<PackageId>), SynParserError> {
        let mut out = Out {
            bytes: Vec::new(),
            names: Names::Found(BTreeSet::new()),
            packages: vec![package],
            wrong: None,
        };
        self.put(&mut out, &[]);
        let Names::Found(names) = out.names else {
            unreachable!("they are looked for");
        };
        let names: Vec<_> = names.into_iter().collect();
        let numbers = names.iter().cloned().zip(0..).collect();
        out.names = Names::Numbers(numbers);
        out.bytes.clear();
        self.put(&mut out, &names);
        match out.wrong {
            Some(wrong) => Err(internal(format!("`{wrong}` in a record"))),
            None => Ok((out.bytes, out.packages)),
        }
    }

    /// `names` are all that the record has.
    fn put(&self, out: &mut Out, names: &[String]) {
        let Self {
            is_whole,
            index:
                Index {
                    traits: of_traits,
                    impls: index,
                    ..
                },
            types,
            traits,
            impls,
            items,
            functions,
            consts,
            type_paths,
            trait_paths,
            tree: Tree { roots, modules },
            open,
            found,
            unread,
            hidden,
            gaps,
            params,
            keys: _,
        } = self;
        let starts = out.room(SECTIONS);
        let mut section = 0;
        let mut start = |out: &mut Out| {
            out.fixed(starts + section * WIDTH, out.bytes.len());
            section += 1;
        };
        start(out);
        out.list(names.len(), names.iter(), |to, name| {
            to.bytes.extend(name.as_bytes())
        });
        start(out);
        is_whole.put(out);
        roots.put(out);
        type_paths.put(out);
        trait_paths.put(out);
        open.put(out);
        found.put(out);
        unread.put(out);
        hidden.put(out);
        let mut sorted: Vec<_> = of_traits.iter().map(|(id, at)| (*at, *id)).collect();
        sorted.sort_unstable();
        sorted.put(out);
        start(out);
        types.put(out);
        start(out);
        traits.put(out);
        start(out);
        impls.put(out);
        start(out);
        items.put(out);
        start(out);
        functions.put(out);
        start(out);
        consts.put(out);
        start(out);
        params.put(out);
        start(out);
        gaps.put(out);
        start(out);
        modules.put(out);
        start(out);
        index.put(out);
        start(out);
        Index::items_by(names, impls, items, |is_public| is_public).put(out);
        assert_eq!(section, SECTIONS);
    }

    /// The record that [`Self::to_bytes`] wrote. The bytes are known to be the same.
    pub(super) fn from_bytes(all: Vec<u8>, packages: Vec<PackageId>) -> Self {
        Self::open(Bytes {
            all: Arc::new(all),
            packages,
            names: Place { start: 0, len: 0 },
            ours: None,
        })
    }

    /// The same record, where the items in `ours` are those of the code itself. `None` for one that is not from bytes.
    pub(super) fn with_ours(&self, ours: &Arc<Ours>) -> Option<Self> {
        let bytes = self.index.names.as_ref()?;
        Some(Self::open(Bytes {
            all: bytes.all.clone(),
            packages: bytes.packages.clone(),
            names: bytes.names,
            ours: Some(ours.clone()),
        }))
    }

    fn open(mut bytes: Bytes) -> Self {
        let starts: Vec<_> = (0..SECTIONS).map(|at| bytes.number(at * WIDTH)).collect();
        bytes.names = bytes.list(starts[0]);
        let bytes = Arc::new(bytes);
        let mut from = In {
            of: &bytes,
            at: starts[1],
        };
        Self {
            is_whole: Stored::take(&mut from),
            tree: Tree {
                roots: Stored::take(&mut from),
                modules: List::at(&bytes, starts[10]),
            },
            type_paths: Stored::take(&mut from),
            trait_paths: Stored::take(&mut from),
            open: Stored::take(&mut from),
            found: Stored::take(&mut from),
            unread: Stored::take(&mut from),
            hidden: Stored::take(&mut from),
            types: List::at(&bytes, starts[2]),
            traits: List::at(&bytes, starts[3]),
            impls: List::at(&bytes, starts[4]),
            items: List::at(&bytes, starts[5]),
            functions: List::at(&bytes, starts[6]),
            consts: List::at(&bytes, starts[7]),
            params: List::at(&bytes, starts[8]),
            gaps: List::at(&bytes, starts[9]),
            keys: None,
            index: Index {
                traits: Vec::<(usize, StdId)>::take(&mut from)
                    .into_iter()
                    .map(|(at, id)| (id, at))
                    .collect(),
                impls: List::at(&bytes, starts[11]),
                items: List::at(&bytes, starts[12]),
                names: Some(bytes.clone()),
            },
        }
    }
}

const SECTIONS: usize = 13;

// ---- Each part ----

impl Stored for bool {
    fn put(&self, to: &mut Out) {
        to.bytes.push(u8::from(*self));
    }

    fn take(from: &mut In<'_>) -> Self {
        from.byte() == 1
    }
}

impl Stored for u32 {
    fn put(&self, to: &mut Out) {
        to.number(*self as usize);
    }

    fn take(from: &mut In<'_>) -> Self {
        from.number() as u32
    }
}

impl Stored for usize {
    fn put(&self, to: &mut Out) {
        to.number(*self);
    }

    fn take(from: &mut In<'_>) -> Self {
        from.number()
    }
}

impl Stored for u128 {
    fn put(&self, to: &mut Out) {
        to.bytes.extend(self.to_le_bytes());
    }

    fn take(from: &mut In<'_>) -> Self {
        Self::from_le_bytes(std::array::from_fn(|_| from.byte()))
    }
}

impl Stored for char {
    fn put(&self, to: &mut Out) {
        u32::from(*self).put(to);
    }

    fn take(from: &mut In<'_>) -> Self {
        Self::from_u32(Stored::take(from)).expect("it was one")
    }
}

impl Stored for String {
    fn put(&self, to: &mut Out) {
        to.name(self);
    }

    fn take(from: &mut In<'_>) -> Self {
        from.name().to_string()
    }
}

/// The name of a type like `u8`.
impl Stored for &'static str {
    fn put(&self, to: &mut Out) {
        to.name(self);
    }

    fn take(from: &mut In<'_>) -> Self {
        let name = from.name();
        let found = BUILTIN_TYPES.into_iter().find(|own| *own == name);
        found.unwrap_or_else(|| panic!("no type is called `{name}`"))
    }
}

impl<T: Stored> Stored for Option<T> {
    fn put(&self, to: &mut Out) {
        self.is_some().put(to);
        if let Some(value) = self {
            value.put(to);
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        bool::take(from).then(|| T::take(from))
    }
}

impl<T: Stored> Stored for Box<T> {
    fn put(&self, to: &mut Out) {
        (**self).put(to);
    }

    fn take(from: &mut In<'_>) -> Self {
        Box::new(T::take(from))
    }
}

impl<T: Stored> Stored for Vec<T> {
    fn put(&self, to: &mut Out) {
        to.number(self.len());
        self.iter().for_each(|one| one.put(to));
    }

    fn take(from: &mut In<'_>) -> Self {
        (0..from.number()).map(|_| T::take(from)).collect()
    }
}

impl<A: Stored, B: Stored> Stored for (A, B) {
    fn put(&self, to: &mut Out) {
        self.0.put(to);
        self.1.put(to);
    }

    fn take(from: &mut In<'_>) -> Self {
        (A::take(from), B::take(from))
    }
}

impl<A: Stored, B: Stored, C: Stored> Stored for (A, B, C) {
    fn put(&self, to: &mut Out) {
        self.0.put(to);
        self.1.put(to);
        self.2.put(to);
    }

    fn take(from: &mut In<'_>) -> Self {
        (A::take(from), B::take(from), C::take(from))
    }
}

impl<K: Stored + Ord, T: Stored> Stored for BTreeMap<K, T> {
    fn put(&self, to: &mut Out) {
        to.number(self.len());
        for (key, value) in self {
            key.put(to);
            value.put(to);
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        (0..from.number()).map(|_| Stored::take(from)).collect()
    }
}

impl<T: Stored> Stored for HashMap<String, T> {
    fn put(&self, to: &mut Out) {
        let sorted: BTreeMap<_, _> = self.iter().collect();
        to.number(sorted.len());
        for (key, value) in sorted {
            key.put(to);
            value.put(to);
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        (0..from.number()).map(|_| Stored::take(from)).collect()
    }
}

/// Writes the parts one after the other. A part or variant that is not named here is an error of the compiler.
macro_rules! stored {
    (struct $name:ident { $($field:ident),* $(,)? }) => {
        impl Stored for $name {
            fn put(&self, to: &mut Out) {
                let Self { $($field),* } = self;
                $($field.put(to);)*
            }

            fn take(from: &mut In<'_>) -> Self {
                $(let $field = Stored::take(from);)*
                Self { $($field),* }
            }
        }
    };
    (enum $name:ident {
        $($tag:literal = $variant:ident $(($($part:ident),*))? $({$($field:ident),*})?),* $(,)?
    }) => {
        impl Stored for $name {
            fn put(&self, to: &mut Out) {
                match self {
                    $(Self::$variant $(($($part),*))? $({$($field),*})? => {
                        to.bytes.push($tag);
                        $($($part.put(to);)*)?
                        $($($field.put(to);)*)?
                    })*
                }
            }

            fn take(from: &mut In<'_>) -> Self {
                match from.byte() {
                    $($tag => {
                        $($(let $part = Stored::take(from);)*)?
                        $($(let $field = Stored::take(from);)*)?
                        Self::$variant $(($($part),*))? $({$($field),*})?
                    })*
                    tag => panic!("{tag} is no {}", stringify!($name)),
                }
            }
        }
    };
}
pub(super) use stored;

/// IDs of nodes. The record outlives the graph that it was made from, so it has none.
macro_rules! never_stored {
    ($($name:ident),*) => {
        $(impl Stored for $name {
            fn put(&self, to: &mut Out) {
                to.wrong.get_or_insert_with(|| format!("{self:?}"));
            }

            fn take(_: &mut In<'_>) -> Self {
                unreachable!("{} is not written", stringify!($name))
            }
        })*
    };
}

never_stored!(
    AnyNodeId,
    AnyTypeId,
    CodePlace,
    CodeTy,
    ConstNodeId,
    ConstPlace,
    GenericParamNodeId,
    ImplNodeId,
    MacroCallNodeId,
    OrdinaryTypeDefId,
    TraitNodeId
);

/// Only the place in the package, whose number is another one in each run.
impl Stored for StdId {
    fn put(&self, to: &mut Out) {
        // Whoever has a name for it writes that.
        if to.text().is_some() {
            return;
        }
        let known = to.packages.iter().position(|own| *own == self.package);
        let package = known.unwrap_or_else(|| {
            to.packages.push(self.package);
            to.packages.len() - 1
        });
        // Most are of the package itself, and need no more room.
        let is_other = package > 0;
        to.number(self.at() << 1 | usize::from(is_other));
        if is_other {
            to.number(package);
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        let number = from.number();
        let package = match number & 1 {
            0 => 0,
            _ => from.number(),
        };
        StdId::new(from.of.packages[package], number >> 1)
    }
}

/// The only one that a bound in a record can have.
impl Stored for Doubt {
    fn put(&self, to: &mut Out) {
        match self {
            Doubt::Type(id) => id.put(to),
            _ => {
                to.wrong.get_or_insert_with(|| format!("{self:?}"));
            }
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        Doubt::Type(Stored::take(from))
    }
}

/// As `stored!`, but for what is an item of the code itself.
impl Stored for TypeKey {
    fn put(&self, to: &mut Out) {
        match (self, to.text()) {
            (Self::Own(id), _) => id.put(to),
            (Self::Std(id), Some(known)) => to.name(&known.type_of(*id).home_path()),
            (Self::Std(id), None) => id.put(to),
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        let id = Stored::take(from);
        from.own_type(id).map_or(Self::Std(id), Self::Own)
    }
}

impl Stored for TraitKey {
    fn put(&self, to: &mut Out) {
        match self {
            Self::Own(id) => id.put(to),
            Self::Std(id) => {
                to.bytes.push(0);
                match to.text() {
                    Some(known) => to.name(&known.trait_of(*id).home_path()),
                    None => id.put(to),
                }
            }
            Self::Outside { path } => {
                to.bytes.push(1);
                path.put(to);
            }
            Self::Unnamed(id) => {
                to.bytes.push(2);
                id.put(to);
            }
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        match from.byte() {
            0 => {
                let id = Stored::take(from);
                from.own_trait(id).map_or(Self::Std(id), Self::Own)
            }
            1 => Self::Outside {
                path: Stored::take(from),
            },
            2 => Self::Unnamed(Stored::take(from)),
            tag => panic!("{tag} is no trait"),
        }
    }
}

/// As `stored!`, but as text it is a name.
impl Stored for ParamKey {
    fn put(&self, to: &mut Out) {
        match self {
            Self::Own(id) => {
                to.bytes.push(0);
                id.put(to);
            }
            Self::Std(id) => {
                to.bytes.push(1);
                match to.text() {
                    Some(known) => to.name(known.param_name(*id)),
                    None => id.put(to),
                }
            }
            Self::SelfOf(key) => {
                to.bytes.push(2);
                key.put(to);
            }
            Self::Object => to.bytes.push(3),
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        match from.byte() {
            0 => Self::Own(Stored::take(from)),
            1 => Self::Std(Stored::take(from)),
            2 => Self::SelfOf(Stored::take(from)),
            3 => Self::Object,
            tag => panic!("{tag} is no parameter"),
        }
    }
}

/// As `stored!`, but as text it is the reason.
impl Stored for OpenId {
    fn put(&self, to: &mut Out) {
        match self {
            Self::Written(id) => {
                to.bytes.push(0);
                id.put(to);
            }
            Self::Code(number) => {
                to.bytes.push(1);
                number.put(to);
            }
            Self::Std(id) => {
                to.bytes.push(2);
                match to.text() {
                    Some(known) => known.gap(*id).put(to),
                    None => id.put(to),
                }
            }
            Self::Unread => to.bytes.push(3),
            Self::Macro(id) => {
                to.bytes.push(4);
                id.put(to);
            }
            Self::Const(at) => {
                to.bytes.push(5);
                at.put(to);
            }
            Self::InCode(at) => {
                to.bytes.push(6);
                at.put(to);
            }
        }
    }

    fn take(from: &mut In<'_>) -> Self {
        match from.byte() {
            0 => Self::Written(Stored::take(from)),
            1 => Self::Code(Stored::take(from)),
            2 => Self::Std(Stored::take(from)),
            3 => Self::Unread,
            4 => Self::Macro(Stored::take(from)),
            5 => Self::Const(Stored::take(from)),
            6 => Self::InCode(Stored::take(from)),
            tag => panic!("{tag} is no open type"),
        }
    }
}
stored!(enum OpaqueId { 0 = Written(id), 1 = Async(id), 2 = Std(number) });
stored!(enum ImplKey { 0 = Own(id), 1 = Std(number) });
stored!(enum Gap { 0 = Name(name, why), 1 = Macro(name), 2 = Form, 3 = Value });
stored!(enum Ty {
    0 = Item(key, args),
    1 = Param(key),
    2 = Var(number),
    3 = Builtin(name),
    4 = Outside { path, args },
    5 = Reference(is_mutable, inner),
    6 = Pointer(is_mutable, inner),
    7 = Slice(inner),
    8 = Array(inner, length),
    9 = Tuple(parts),
    10 = Function { parameters, output, is_unsafe, is_variadic, abi, lives },
    11 = Never,
    12 = Object(goals),
    13 = Opaque(id, goals),
    14 = Assoc(of),
    15 = Open(id),
    16 = Code(own),
});
stored!(struct AssocOf { subject, of_trait, name });

stored!(enum Arg { 0 = Type(ty), 1 = Const(value), 2 = Open(id) });
stored!(enum Const { 0 = Param(key), 1 = Var(number), 2 = Value(value), 3 = Open(id), 4 = Item(id) });
stored!(struct ConstValue { value, fits });
stored!(enum Literal { 0 = Int { is_negative, size }, 1 = Bool(value), 2 = Char(value) });
stored!(enum ParamKind { 0 = Type, 1 = Const(of), 2 = Unknown });
stored!(enum Goal { 0 = Has(ty, of_trait), 1 = Equal(of, ty), 2 = Unknown(doubt) });
stored!(enum Home { 0 = Public(library), 1 = Private(library) });
stored!(enum Code { 0 = NotRead, 1 = None, 2 = Steps(steps) });
stored!(enum Step { 0 = Call(item, args), 1 = Value(ty), 2 = Drop(ty), 3 = DropGiven(ty) });
stored!(enum StepArg { 0 = Is(arg), 1 = Function, 2 = Closure(held) });
stored!(struct Param { key, kind, default });
stored!(struct Field { variant, name, ty, is_public });
stored!(struct AssocType { bounds, default });
stored!(struct KnownConst { name, ty, feature, is_public, has_value });
stored!(struct Items { methods, consts });
stored!(struct Header { of, names, has_unread });
stored!(enum Of { 0 = Type(ty), 1 = Trait(of_trait, ty), 2 = TraitInCode });

/// The record has no lifetimes, so nothing is written.
impl Stored for Lives {
    fn put(&self, _: &mut Out) {}

    fn take(_: &mut In<'_>) -> Self {
        Self::UNSEEN
    }
}

impl Stored for TraitRef {
    fn put(&self, to: &mut Out) {
        let Self {
            key,
            args,
            lives: _,
        } = self;
        key.put(to);
        args.put(to);
    }

    fn take(from: &mut In<'_>) -> Self {
        let key = Stored::take(from);
        let args: Vec<Arg> = Stored::take(from);
        Self {
            key,
            lives: Lives::in_record(&args),
            args,
        }
    }
}

impl Stored for ImplDef {
    fn put(&self, to: &mut Out) {
        let Self {
            key,
            params,
            self_type,
            of_trait,
            is_negative,
            asks,
            assoc,
            lives: _,
        } = self;
        key.put(to);
        params.put(to);
        self_type.put(to);
        of_trait.put(to);
        is_negative.put(to);
        asks.put(to);
        assoc.put(to);
    }

    fn take(from: &mut In<'_>) -> Self {
        let mut def = Self {
            key: Stored::take(from),
            params: Stored::take(from),
            self_type: Stored::take(from),
            of_trait: Stored::take(from),
            is_negative: Stored::take(from),
            asks: Stored::take(from),
            assoc: Stored::take(from),
            lives: Lives::UNSEEN,
        };
        def.lives = Self::lives_in_record(&def.self_type, def.of_trait.as_ref());
        def
    }
}
stored!(struct KnownFn {
    name, params, asks, receiver, inputs, output, is_unsafe, feature, is_public, code,
});
stored!(struct KnownType {
    key, path, home, params, asks, alias, fields, variants, discriminant, is_union, is_partial,
});
stored!(struct KnownTrait {
    key, path, home, params, above, methods, consts, assoc, hidden_for, is_auto, is_unsafe,
    is_partial, is_open,
});
stored!(enum StdItem {
    0 = Function(at),
    1 = Const(at),
    2 = OfTrait(id, at),
    3 = ConstOfTrait(id, at),
    4 = OfImpl(id, at),
    5 = ConstOfImpl(id, at),
});
stored!(struct Module { names, is_open, more_macros });
stored!(enum NamedItem {
    0 = Module(at),
    1 = Type(id),
    2 = Trait(id),
    3 = Constructor(id, variant),
    4 = Function(at),
    5 = Value(at),
    6 = Macro,
});
