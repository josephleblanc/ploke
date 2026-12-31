pub struct C { i: Box<[usize]>, b: bool }
pub fn go(k: usize) -> C { let i = vec![0; k].into_boxed_slice(); C { i, b: true } }
---
pub struct Code(u16); pub struct Bad; impl TryFrom<u16> for Code { type Error = Bad; fn try_from(x: u16) -> Result<Self, Bad> { Err(Bad) } }
impl<'a> TryFrom<&'a str> for Code { type Error = Bad; fn try_from(x: &'a str) -> Result<Self, Bad> { Err(Bad) } }
impl<'a> TryFrom<&'a [u8]> for Code { type Error = Bad; fn try_from(x: &'a [u8]) -> Result<Self, Bad> { Err(Bad) } }
pub struct Err2; impl From<Bad> for Err2 { fn from(x: Bad) -> Self { Err2 } }
pub struct B; impl B { pub fn status<T>(self, x: T) -> B where T: TryInto<Code>, <T as TryInto<Code>>::Error: Into<Err2> { self } }
pub fn go() { let b = B.status(200); }
---
use std::future::Future; use std::pin::Pin;
pub fn go() -> Pin<Box<dyn Future<Output = u8>>> { Box::pin(async move { 1u8 }) }
---
pub fn go(on: bool) -> usize { let a = if on { 1 } else { panic!("x") }; let b = match on { true => 2usize, _ => { panic!("y") } }; let c = { return 3 }; a + b }
---
use std::marker::PhantomData; pub struct Dir; pub struct G<N, E, Ty = Dir, Ix = u32>(PhantomData<(N, E, Ty, Ix)>);
impl<N, E, Ty, Ix: Copy> Default for G<N, E, Ty, Ix> { fn default() -> Self { G(PhantomData) } }
impl<N, E, Ty, Ix> G<N, E, Ty, Ix> { fn add(&mut self, n: N) -> Ix { loop {} } fn edge(&mut self, a: Ix, e: E) {} }
pub fn go() { let mut g = G::<_, _>::default(); let a = g.add("a"); g.edge(a, ()); }
---
pub trait Shape { fn a(&self) -> u8; } impl Shape for u8 { fn a(&self) -> u8 { 1 } } pub struct No<T: ?Sized>(std::mem::ManuallyDrop<T>); impl<T> No<T> { fn new(x: T) -> Self { No(std::mem::ManuallyDrop::new(x)) } }
pub struct I { inner: Box<No<dyn Shape>> }
pub fn go() -> I { I { inner: Box::new(No::new(3u8)) } }
