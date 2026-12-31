use std::ops;
use std::pin::Pin;
pub struct Values<T>(Vec<T>);
impl<T> ops::Index<usize> for Values<T> { type Output = T; fn index(&self, at: usize) -> &T { self.0.index(at) } }
pub fn a(mut this: Pin<&mut &[u8]>, amt: usize) { *this = &this[amt..]; }
pub fn b(this: &[u8], amt: usize) -> &[u8] { &this[amt..] }
---
use std::fmt;
pub struct Inner; pub struct Outer { inner: Inner }
impl fmt::Debug for Inner { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { Ok(()) } }
impl fmt::Debug for Outer { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { self.inner.fmt(f) } }
mod hid { pub trait Says { fn say(&self) -> u8; } }
impl hid::Says for u8 { fn say(&self) -> u8 { 3 } }
impl hid::Says for Inner { fn say(&self) -> u8 { fn no() {} 5u8.say() } }
---
use std::pin::Pin;
pub trait Eats { fn eat(self: Pin<&mut Self>, amt: usize); }
impl Eats for &[u8] { fn eat(mut self: Pin<&mut Self>, amt: usize) { *self = &self[amt..]; } }
---
use std::pin::Pin;
pub fn go() { struct Own; impl std::ops::Index<Own> for &[u8] { type Output = u8; fn index(&self, at: Own) -> &u8 { &self[0] } } }
pub fn b(this: &[u8], amt: usize, map: &std::collections::HashMap<String, u8>, key: &String) { let x = &this[amt..]; let y = this[amt]; let z = map["f"]; let u = map[key]; }
