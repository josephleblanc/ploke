//! Items with derives that rustc accepts. `derives_<release>.txt` holds what it makes of them, and `../derives.rs` compares.
//! `make.sh` has saved it.
#![allow(unused, dead_code)]
#![crate_type = "lib"]

use std::fmt::Debug;
use std::marker::PhantomData;

pub trait Tr {
    type Item;
    type Of<'a>;
    const LEN: usize;
}
pub trait Sub<T: ?Sized> {}

// ---- Kinds of items ----

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct Unit;

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct EmptyBraces {}

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
struct Tuple(u8, pub u16);

#[derive(Clone, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Named {
    a: u8,
    pub b: String,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Fieldless {
    A,
    B = 7,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Mixed {
    A,
    B(u8, String),
    C { x: Vec<u8> },
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Never {}

#[derive(Clone, Copy, Eq)]
union Bits {
    a: u32,
    b: [u8; 4],
}
impl PartialEq for Bits {
    fn eq(&self, other: &Self) -> bool {
        false
    }
}

#[derive(Clone, Copy)]
union GenericUnion<T: Tr + Copy, const N: usize>
where
    T::Item: Copy,
{
    a: T,
    b: [T::Item; N],
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
enum Numbered {
    A = 3,
    B = 7,
}

/// `r#` is not part of a name that is shown.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum FiveWords {
    A,
    Second,
    r#type,
    Fourth {},
    Z(),
}

#[derive(Debug, PartialEq, PartialOrd)]
struct FourFields(u8, String, u8, String);

#[derive(Debug, PartialEq, Hash)]
struct SixFields {
    a: String,
    r#type: u8,
    c: String,
    d: (),
    e: &'static &'static str,
    f: &'static bool,
}

#[derive(Debug, PartialEq)]
enum SixInVariants {
    A(u8, u8, u8, u8, u8, String),
    B {
        a: u8,
        b: u8,
        c: u8,
        d: u8,
        e: u8,
        f: u8,
    },
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum OnlyVariant {
    A { x: String, y: u8 },
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
enum AllFull {
    A(String),
    B(u8, u8),
}

/// More than one between two that have fields, so the numbers of the variants are compared first.
#[derive(Hash, PartialEq, Eq, PartialOrd, Ord)]
enum FarApart {
    A(u8),
    B,
    C,
    D(u8),
    E(u8),
}

#[derive(Hash, PartialEq, Eq, PartialOrd, Ord)]
enum Close {
    A(u8),
    B,
    C(u8),
    D(u8),
}

/// The last field has no size.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Tail {
    a: u8,
    rest: [String],
}

/// What is compared first goes by the name of the type.
#[derive(PartialEq)]
struct Names<'a> {
    text: String,
    a: bool,
    b: char,
    c: i8,
    d: i16,
    e: i32,
    f: i64,
    g: i128,
    h: isize,
    i: u8,
    j: u16,
    k: u32,
    l: u64,
    m: u128,
    n: usize,
    o: f32,
    p: f64,
    q: &'a &'a u8,
    r: (),
    s: &'a str,
    t: std::primitive::u8,
    u: (u8),
    v: [u8; 1],
    w: *const u8,
}

// ---- Parameters ----

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
struct OneType<T>(T);

#[derive(Clone, Debug, PartialEq)]
struct Everything<'a, 'b: 'a, 'c: 'a + 'b, T: Debug + 'a, U: ?Sized, const N: usize, const B: bool>(
    &'a [T; N],
    &'b str,
    &'c (),
    Box<U>,
);

#[derive(Clone, Debug, Default)]
struct Defaults<T = u8, U: Default = Vec<T>, const N: usize = 3> {
    t: T,
    u: U,
}

#[derive(Clone)]
struct Trailing<'a, T: Debug + 'a +, U:,>(&'a T, PhantomData<U>);

#[derive(Clone)]
struct EmptyList<>(u8);

#[derive(Clone, Copy)]
struct OnlyConst<const N: usize>([u8; N]);

#[derive(Clone, Copy)]
struct OnlyLifetime<'a>(&'a u8);

#[derive(Debug)]
struct HigherRanked<F: for<'x> Fn(&'x u8) -> &'x u8, G>(F, G)
where
    G: for<'y> Fn(&'y u8);

#[derive(Clone, PartialEq)]
struct RawName<r#type>(r#type, Vec<r#type>);

#[derive(Clone)]
struct RawProjection<T: Tr>(r#T::Item);

// ---- Predicates ----

#[derive(Clone, PartialEq, Hash)]
struct Where<'a, T, U>
where
    T: Debug + ?Sized,
    'a: 'static,
    Vec<U>: Debug,
    U: 'a,
    for<'x> &'x U: PartialEq<&'x U>,
{
    t: &'a T,
    u: U,
}

#[derive(Clone)]
struct EmptyWhere<T>(T)
where;

// ---- Fields that name a type of a parameter ----

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
struct Projection<T: Tr>(T::Item);

#[derive(Clone, Debug)]
struct Twice<T: Tr>(T::Item, Vec<T::Item>, Option<(T::Item, u8)>);

/// No bound for this one.
#[derive(Clone)]
struct Qualified<T: Tr<Item = u8>>(<T as Tr>::Item);

#[derive(Clone)]
struct QualifiedInside<T: Tr, U: Tr<Item = u8>>(<U as Tr>::Item, Vec<<T as Tr>::Item>, T::Item)
where
    T::Item: Clone;

/// A trait that is named like the parameter.
#[derive(Clone)]
struct Confused<Tr: self::Tr<Item = u8>>(<Tr as self::Tr>::Item, PhantomData<Tr>);

#[derive(Clone, Debug)]
struct OfPointer<T: Tr>(for<'a> fn(&'a u8, T::Of<'a>), fn(T::Item) -> T::Item);

#[derive(Debug)]
struct Nested<T: Tr>(for<'a> fn(&'a u8, for<'b> fn(T::Of<'a>, &'b T::Of<'b>)));

struct Opaque<T: ?Sized>(PhantomData<T>);
impl<T: ?Sized> Clone for Opaque<T> {
    fn clone(&self) -> Self {
        todo!()
    }
}
#[derive(Clone)]
struct OfObject<T: Tr>(Opaque<dyn for<'a> Sub<T::Of<'a>>>, Opaque<dyn Sub<T::Item>>);

#[derive(Clone)]
struct InParens<T: Tr>((T::Item), (Vec<(T::Item)>));

#[derive(Clone)]
struct InArray<T: Tr<Item = u8>>([u8; { std::mem::size_of::<u8>() }], [T::Item; 2], T);

#[derive(Clone, PartialEq)]
enum OfVariants<T: Tr, U> {
    A(T::Item),
    B { x: U, y: Box<T::Item> },
    C,
}

/// The first name is no parameter here.
#[derive(Clone)]
struct Outside<T: Tr>(PhantomData<crate::Unit>, T::Item);

/// The first field begins with the package, not with the parameter.
#[derive(Clone)]
struct Rooted<std>(::std::vec::Vec<std>);

// ---- `#[default]` ----

#[derive(Default)]
enum Pick {
    A(u8),
    #[default]
    B,
}

#[derive(Clone, Default)]
enum PickGeneric<T: Tr, U: Debug> {
    #[default]
    None,
    Some(T::Item, U),
}

// ---- `packed` ----

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
#[repr(C, packed)]
struct Packed(u8, u32);

#[repr(packed(2))]
#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, PartialOrd, Ord)]
struct PackedGeneric<T: Debug, U: Tr>(T, U::Item);

#[repr(C, align(8))]
#[derive(Clone)]
struct Aligned<T>(T);

#[repr(packed)]
#[derive(Clone, Copy)]
union PackedUnion<T: Copy> {
    a: T,
}

// ---- Which derives an item has ----

#[derive(Clone)]
#[derive(Copy)]
struct CopyLater(u8);

#[derive(Copy)]
#[derive(Clone)]
struct CopyBefore(u8);

#[derive(Copy, Clone)]
struct CopyFirst(u8);

#[derive(Clone)]
struct CopyByHand(u8);
impl Copy for CopyByHand {}

#[derive(Ord, Eq, PartialEq)]
#[derive(PartialOrd)]
struct OrdBefore(u8);

#[derive(PartialOrd)]
#[derive(Ord, Eq, PartialEq)]
struct OrdLater(u8);

#[derive(PartialOrd, Ord, Eq, PartialEq)]
struct OrdOfType<T>(T);

#[derive()]
struct Nothing;

#[derive(std::clone::Clone, ::core::fmt::Debug, core::hash::Hash,)]
struct Paths(u8);

#[::core::prelude::v1::derive(Clone)]
struct DeriveByPath(u8);

// ---- Conditions ----

#[derive(Clone)]
#[cfg_attr(all(), derive(Debug), cfg_attr(not(any()), derive(Hash)))]
#[cfg_attr(any(), derive(PartialEq))]
#[cfg_attr(all(), repr(packed))]
#[cfg_attr(any(), repr(C))]
struct Conditional<#[cfg(all())] T: Tr<Item = u8> + Copy, #[cfg(any())] U>
where
    T::Item: Copy,
{
    #[cfg(any())]
    gone: U,
    #[cfg(all())]
    here: T::Item,
    #[cfg_attr(all(), cfg(any()))]
    gone_too: Vec<T::Item>,
    t: T,
}

#[derive(Default, Eq, PartialEq)]
enum ConditionalPick {
    #[cfg(any())]
    #[default]
    Gone,
    #[cfg_attr(all(), default)]
    Here,
    #[cfg_attr(any(), default)]
    Plain(#[cfg(any())] u8),
}

// ---- Attributes ----

/// Not copied.
#[allow(non_camel_case_types)]
#[derive(Clone, Debug)]
#[warn(missing_docs)]
#[must_use]
#[deny(unused_must_use)]
#[expect(clippy::all)]
#[cfg_attr(all(), allow(clippy::needless_lifetimes))]
struct attributes<#[allow(unused)] 'a, #[allow(unused)] T>(&'a T);

// ---- Items that macros make ----

macro_rules! item {
    ($(#[$meta:meta])* $name:ident $bound:path, $ty:ty, $vis:vis, $n:expr) => {
        $(#[$meta])*
        #[derive(Clone)]
        $vis struct $name<T: $bound + Debug, U>($vis $ty, T, U, [u8; $n])
        where
            Option<$ty>: Debug;
    };
}
macro_rules! whole { ($item:item) => { $item }; }
item! { #[derive(Debug)] OfMacro Tr, T::Item, pub, 1 + 2 }
item! { #[derive(PartialEq)] OfMacroVec Tr, Vec<T::Item>, , 1 }
whole! { #[derive(Clone, Debug)] pub struct Whole<T: Tr>(T::Item); }

macro_rules! named_by_parameter {
    ($t:ident, $first:ty, $item:ident) => {
        #[derive(Clone)]
        struct ByParameter<$t: Tr>($first, $t::$item);
    };
}
named_by_parameter! { X, Option<X::Item>, Item }

mod inner {
    #[derive(Debug)]
    pub struct Inside<'a>(&'a u8);
}

fn body() {
    #[derive(Clone)]
    struct InBody<T>(T);
}
