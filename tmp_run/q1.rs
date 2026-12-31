use std::ptr::NonNull; pub struct Own<T: ?Sized> { pub ptr: NonNull<T> }
impl<T: ?Sized> Own<T> { pub fn go(ptr: Box<T>) -> Self { Own { ptr: unsafe { NonNull::new_unchecked(Box::into_raw(ptr)) } } } }
---
use std::iter::Fuse; pub struct I<I, J> { i: Fuse<I>, j: Fuse<J>, n: bool }
pub fn go<A: IntoIterator, B: IntoIterator>(i: A, j: B) -> I<A::IntoIter, B::IntoIter> { I { i: i.into_iter().fuse(), j: j.into_iter().fuse(), n: false } }
---
pub struct G<N, E, Ty = u8, Ix = u32>(Vec<(N, E, Ty, Ix)>);
impl<N, E, Ty, Ix: Copy> Default for G<N, E, Ty, Ix> { fn default() -> Self { G(Vec::new()) } }
impl<N, E, Ty, Ix> G<N, E, Ty, Ix> { fn add(&mut self, n: N) -> Ix { loop {} } fn edge(&mut self, a: Ix, e: E) {} }
pub fn go() { let mut g = G::<_, _>::default(); let a = g.add("a"); g.edge(a, ()); }
---
use std::str::FromStr; pub struct P; impl P { fn uri(&self) -> &u8 { &1 } } 
pub fn go(p: &P, s: &str) -> u8 { p.uri().clone() }
pub fn test() { assert_eq!(go(&P, "a"), 1); }
