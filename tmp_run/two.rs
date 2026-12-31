pub trait Two<A> { fn plain(&self, a: A) {} }
pub fn go<T: Two<u8> + Two<u16>>(x: T) { let a = Default::default(); x.plain(a); let b: u16 = a; }
---
pub trait Two<A> { fn plain(&self, a: A) {} }
pub fn go<T: Two<u8> + Two<u16>>(x: &T) { x.plain(3u16); let c = 1; x.plain(c); let d: u8 = c; }
---
pub trait Two<A> { fn plain(&self, a: A) -> A; }
pub fn go(x: impl Two<u8> + Two<u16>, y: &(dyn Two<u8>)) { let a = Default::default(); let r = x.plain(a); let b: u16 = r; let e = y.plain(Default::default()); }
---
pub trait Two<A> { fn plain(&self, a: A) {} }
pub fn go<T>(x: T) where T: Two<u8>, T: Two<u16> { x.plain(Default::default()); x.plain(1u8); T::plain(&x, 2u16); let f = 3; T::plain(&x, f); let g: u16 = f; }
