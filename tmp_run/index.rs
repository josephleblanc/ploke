use std::ops::{Deref, Index};
struct Wrap(Vec<String>);
impl Deref for Wrap { type Target = [String]; fn deref(&self) -> &[String] { &self.0 } }
impl Index<u8> for Wrap { type Output = str; fn index(&self, _: u8) -> &str { "" } }
impl Index<u16> for Wrap { type Output = str; fn index(&self, _: u16) -> &str { "" } }
fn go(w: Wrap) { let at = 1; &w[at]; let one: u8 = at; }
---
use std::ops::{Deref, Index};
struct Wrap(Vec<String>);
impl Deref for Wrap { type Target = [String]; fn deref(&self) -> &[String] { &self.0 } }
macro_rules! make { ($n:ty) => { impl Index<$n> for Wrap { type Output = str; fn index(&self, _: $n) -> &str { "" } } } }
fn hide() { make!(u8); }
fn go(w: Wrap) { let at = 1; &w[at]; }
---
use std::ops::{Deref, Index};
struct Wrap(Vec<String>);
struct Lamp;
struct Cup(Lamp);
impl Deref for Cup { type Target = Lamp; fn deref(&self) -> &Lamp { &self.0 } }
impl Index<&Lamp> for Wrap { type Output = str; fn index(&self, _: &Lamp) -> &str { "" } }
fn none<T>() -> T { loop {} }
fn go(w: Wrap, cup: Cup) { let mut at = none(); at = cup; &w[&at]; }
---
use std::ops::{Deref, Index};
struct Wrap(Vec<String>);
impl Deref for Wrap { type Target = [String]; fn deref(&self) -> &[String] { &self.0 } }
fn go(w: Wrap, list: &[u8]) { let at = 1; &w[at]; let to = 2; &list[..to]; }
