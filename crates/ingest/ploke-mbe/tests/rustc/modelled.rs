//! One type or more for each attribute that `modelled.rs` has to know. See `make.sh`.
#![allow(dead_code, unused_imports)]
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use thiserror::Error;

pub mod packages {
    pub use serde as passed_on;
}
pub trait Has {
    type Out;
    const N: usize;
}
fn write<T, S: serde::Serializer>(_: &T, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_unit()
}
fn read<'de, T, D: serde::Deserializer<'de>>(_: D) -> Result<T, D::Error> {
    Err(serde::de::Error::custom("no"))
}
fn preset<T>() -> T {
    panic!()
}

// The header.
#[derive(Serialize, Deserialize)]
struct Plain {
    a: u8,
}
#[derive(Serialize, Deserialize)]
struct Unit;
#[derive(Serialize, Deserialize)]
struct Tuple(u8, String);
#[derive(Serialize, Deserialize)]
enum Never {}
#[derive(Serialize, Deserialize)]
pub(crate) struct Params<'a, 'b: 'a, T: Clone + 'a, U = u8, const N: usize = 1>
where
    T: Copy,
    U: ?Sized,
{
    #[serde(skip)]
    far: PhantomData<&'b ()>,
    near: Cow<'a, str>,
    many: Vec<T>,
    more: Box<U>,
}
#[derive(Serialize, Deserialize)]
struct Phantom<T, U>(PhantomData<T>, std::marker::PhantomData<Vec<U>>);
#[derive(Serialize, Deserialize)]
struct Unused<T>(#[serde(skip)] Vec<T>, u8);
#[derive(Serialize, Deserialize)]
#[serde(bound(deserialize = "T::Out: Deserialize<'de>, T: Has"))]
struct Path<T: Has> {
    first: T::Out,
}
#[derive(Serialize)]
struct Paths<T: Has, U> {
    first: T::Out,
    second: Option<T::Out>,
    third: <U as IntoIterator>::Item,
    fourth: (T, [U; 2]),
}
#[derive(Serialize)]
struct Inside<'a, A, B, C: ?Sized, D, E>(
    &'a A,
    fn(B) -> u8,
    Box<dyn Holds<C>>,
    BTreeMap<u8, (D, u8)>,
    [E; 1],
)
where
    fn(B) -> u8: Serialize,
    dyn Holds<C>: Serialize;
trait Holds<T: ?Sized> {}
#[derive(Serialize, Deserialize)]
struct List<T> {
    value: u8,
    next: Option<Box<Self>>,
    more: PhantomData<T>,
}
#[derive(Serialize, Deserialize)]
struct r#Raw<r#T> {
    r#type: r#T,
}
#[derive(Serialize, Deserialize)]
enum Ways<A, B, C, D> {
    One(A),
    #[serde(skip)]
    Two(B),
    Three {
        c: C,
    },
    #[serde(skip_deserializing)]
    Four(D),
}

// Of the container.
#[derive(Serialize, Deserialize)]
#[serde(rename = "Other", deny_unknown_fields, expecting = "a thing", rename_all = "camelCase")]
struct Renamed<T> {
    a_b: T,
}
#[derive(Serialize, Deserialize)]
#[serde(rename(serialize = "A", deserialize = "B"), rename_all_fields = "camelCase")]
enum RenamedWays<T> {
    A { a_b: T },
}
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct Clear<T> {
    inner: T,
    #[serde(skip)]
    other: PhantomData<u8>,
}
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Preset<T> {
    a: T,
    #[serde(skip)]
    b: Option<T>,
}
#[derive(Serialize, Deserialize)]
#[serde(default = "preset")]
struct PresetBy<T, U> {
    a: T,
    #[serde(skip)]
    b: U,
}
#[derive(Serialize, Deserialize)]
#[serde(bound = "T: Has + Clone, T::Out: Serialize + for<'x> Deserialize<'x>")]
struct Bound<T: Has>(T::Out);
#[derive(Serialize, Deserialize)]
#[serde(bound = "")]
struct NoBound<T>(PhantomData<T>);
#[derive(Serialize, Deserialize)]
#[serde(bound(serialize = "T: Serialize + Copy"))]
struct BoundOneWay<T>(T);
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Untagged<T> {
    A(T),
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "t", content = "c")]
enum Tagged<T> {
    A(T),
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(from = "Plain", into = "Plain")]
struct Through<T: Clone> {
    a: PhantomData<T>,
    b: Option<T>,
}
#[derive(Deserialize)]
#[serde(try_from = "u8")]
struct Tried(u8);
struct Far<T> {
    a: T,
}
#[derive(Serialize, Deserialize)]
#[serde(remote = "Far")]
pub(crate) struct Near<T> {
    a: T,
}
#[derive(Serialize, Deserialize)]
#[serde(remote = "Self")]
struct Own<'a, T> {
    a: &'a str,
    b: T,
}
#[derive(Serialize, Deserialize)]
#[serde(crate = "crate::packages::passed_on")]
struct Elsewhere<T>(T);
#[derive(Deserialize)]
#[serde(field_identifier)]
enum FieldName {
    A,
}
#[derive(Deserialize)]
#[serde(variant_identifier)]
enum VariantName {
    A,
}

// Of a variant.
#[derive(Serialize, Deserialize)]
#[serde(tag = "t")]
enum Variants<A, B> {
    #[serde(rename = "a", alias = "x", rename_all = "camelCase")]
    A {
        a_b: A,
    },
    #[serde(bound(serialize = "B: Serialize + Clone", deserialize = "B: Deserialize<'de> + Clone"))]
    B {
        b: B,
    },
    #[serde(other)]
    C,
}
#[derive(Serialize, Deserialize)]
enum VariantsBy<A, B, C, D> {
    #[serde(serialize_with = "write", deserialize_with = "read")]
    A(A),
    #[serde(skip_serializing)]
    B(B),
    #[serde(bound = "D: Has<Out = u8> + Serialize + for<'x> Deserialize<'x>")]
    D(D),
    #[serde(untagged)]
    C(C),
}
#[derive(Serialize, Deserialize)]
enum VariantBorrow<'a> {
    #[serde(borrow)]
    A(Cow<'a, str>),
    B(u8),
}

// Of a field.
#[derive(Serialize, Deserialize)]
struct Fields<A, B, C, D, E, F, G, H> {
    #[serde(rename = "x", alias = "y", default)]
    a: A,
    #[serde(default = "preset")]
    b: B,
    #[serde(skip_serializing)]
    c: C,
    #[serde(skip_deserializing)]
    d: D,
    #[serde(skip_serializing_if = "Option::is_none")]
    e: Option<E>,
    #[serde(serialize_with = "write")]
    f: F,
    #[serde(deserialize_with = "read")]
    g: G,
    #[serde(flatten)]
    h: H,
}
#[derive(Serialize, Deserialize)]
struct FieldBounds<A, B, C> {
    #[serde(bound = "A: Serialize + for<'x> Deserialize<'x> + Copy")]
    a: A,
    #[serde(bound(deserialize = "B: Deserialize<'de> + Default"))]
    b: B,
    #[serde(skip, default = "preset")]
    c: C,
}
#[derive(Serialize)]
#[serde(remote = "Far")]
struct Getter {
    #[serde(getter = "Far::get")]
    a: u8,
}
impl<T> Far<T> {
    fn get(&self) -> u8 {
        0
    }
}

// What is borrowed.
#[derive(Serialize, Deserialize)]
struct Borrows<'a, 'b, 'c, 'd, 'e> {
    a: &'a str,
    b: Option<&'b [u8]>,
    #[serde(borrow)]
    c: Cow<'c, str>,
    d: Cow<'d, str>,
    #[serde(borrow = "'e")]
    e: Pair<'e, 'd>,
}
#[derive(Serialize, Deserialize)]
struct Pair<'a, 'b>(#[serde(borrow)] Cow<'a, str>, Cow<'b, str>);
#[derive(Serialize, Deserialize)]
struct Forever {
    a: &'static str,
}

// `thiserror` 2.
#[derive(Debug, Error)]
#[error("plain")]
struct Fault;
#[derive(Debug, Error)]
#[error("{0} {1:?} {{2}}")]
struct Numbered<T, U, V>(T, U, V);
#[derive(Debug, Error)]
#[error("{a} {a:?} {b:>5x} {c:#X} {d:o} {e:b} {f:e} {g:E} {h:p}")]
struct Formats<A, B, C, D, E, F, G, H> {
    a: A,
    b: B,
    c: C,
    d: D,
    e: E,
    f: F,
    g: G,
    h: *const H,
}
#[derive(Debug, Error)]
#[error("{shown} {} {b}", .a.len(), shown = .a, b = 1)]
struct Arguments<T: AsRef<str>, U> {
    a: String,
    b: Vec<T>,
    c: Option<U>,
}
#[derive(Debug, Error)]
#[error("{0}")]
struct Reference<'a, T>(&'a T);
#[derive(Debug, Error)]
#[error(transparent)]
struct ClearFault<T>(Box<T>)
where
    Box<T>: std::error::Error;
#[derive(Debug, Error)]
#[error("x")]
struct Sourced<T: std::error::Error + 'static> {
    source: T,
}
#[derive(Debug, Error)]
#[error("x")]
struct Optional<T: std::error::Error + 'static>(#[source] Option<T>);
#[derive(Debug, Error)]
enum Faults<'a, T, U: Clone, const N: usize>
where
    T: Copy,
{
    #[error("io")]
    Io(#[from] std::io::Error),
    #[error("maybe {0:?}")]
    Maybe(#[from] Option<std::fmt::Error>),
    #[error("{field} of {name}")]
    Field { field: T, name: &'a str },
    #[error("{0}")]
    Other(U, [u8; N]),
    #[error(transparent)]
    Any(Box<dyn std::error::Error + Send + Sync>),
}
#[derive(Debug, Error)]
enum AllClear<T: std::error::Error + 'static> {
    #[error(transparent)]
    A(T),
    #[error(transparent)]
    B(#[from] std::io::Error),
}
#[derive(Debug, Error)]
enum NeverFault {}
#[derive(Debug, Error)]
#[error("for all: {0:?}")]
enum ForAll<T, U> {
    A(T),
    #[error("b")]
    B(U),
}
#[derive(Debug, Error)]
enum ByFunction<T> {
    #[error(fmt = show)]
    A(T),
}
fn show<T>(_: &T, _: &mut std::fmt::Formatter) -> std::fmt::Result {
    Ok(())
}
#[derive(Debug, Error)]
enum NoDisplay {
    A(#[source] std::io::Error),
}
impl std::fmt::Display for NoDisplay {
    fn fmt(&self, _: &mut std::fmt::Formatter) -> std::fmt::Result {
        Ok(())
    }
}
#[derive(Debug, Error)]
#[error("traced")]
struct Traced {
    #[from]
    source: std::io::Error,
    #[backtrace]
    trace: Option<Backtrace>,
}
#[derive(Debug, Error)]
#[error("traced")]
struct TracedBy(std::backtrace::Backtrace);
// Only the nightly compiler has what the method needs, so rustc shows it and then refuses it.
use std::backtrace::Backtrace;
