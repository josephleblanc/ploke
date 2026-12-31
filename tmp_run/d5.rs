// D5 from open to known is equal, ok:yes
fn id<T: Default>() -> T { T::default() } fn one<T>(_: &T, _: T) {} pub fn go() { let a = id(); let _s: &'static str = a; one(&a, "x"); }
//---
// D5 from open to known is no deref, ok:no
fn id<T: Default>() -> T { T::default() } fn one<T>(_: &T, _: T) {} pub fn go(s: &'static String) { let a = id(); let _s: &'static str = a; one(&a, s); }
//---
// D5 both open, later one is known: equal, ok:no
fn id<T>() -> T { todo!() } fn one<T>(_: &T, _: T) {} fn opt<T>(_: &T) -> Option<T> { None } pub fn go(s: &'static String) { let b = id(); let a; a = b; one(&b, s); let _x: Option<&'static str> = opt(&a); }
//---
// D5 the same with one type, ok:yes
fn id<T>() -> T { todo!() } fn one<T>(_: &T, _: T) {} fn opt<T>(_: &T) -> Option<T> { None } pub fn go(s: &'static String) { let b = id(); let a; a = b; one(&b, s); let _x: Option<&'static String> = opt(&a); }
//---
// D7 what x[i] gives is char, ok:yes
use std::ops::Index; pub struct Own<T>(T); impl Index<usize> for Own<u8> { type Output = bool; fn index(&self, _: usize) -> &bool { &true } } impl Index<usize> for Own<u16> { type Output = char; fn index(&self, _: usize) -> &char { &'a' } } fn open<T>() -> Own<T> { todo!() } fn part<T>(a: &Own<T>) -> &Own<T> { a } fn one<T: Default>() -> T { T::default() } fn same<T>(_: &Own<T>, _: T) {} pub fn go() { let a = open(); let x = part(&a); let i = &x[one()]; same(&a, 1u16); let _c: Option<&char> = Some(i); }
//---
// D7 the same with x[0], ok:yes
use std::ops::Index; pub struct Own<T>(T); impl Index<usize> for Own<u8> { type Output = bool; fn index(&self, _: usize) -> &bool { &true } } impl Index<usize> for Own<u16> { type Output = char; fn index(&self, _: usize) -> &char { &'a' } } fn open<T>() -> Own<T> { todo!() } fn part<T>(a: &Own<T>) -> &Own<T> { a } fn same<T>(_: &Own<T>, _: T) {} pub fn go() { let a = open(); let x = part(&a); let i = &x[0]; same(&a, 1u16); let _c: Option<&char> = Some(i); }
//---
// D7 x[0] = .. with IndexMut, ok:yes
use std::ops::{Index, IndexMut}; pub struct Own<T>(T); impl Index<usize> for Own<u8> { type Output = bool; fn index(&self, _: usize) -> &bool { &true } } impl Index<usize> for Own<u16> { type Output = char; fn index(&self, _: usize) -> &char { &'a' } } impl IndexMut<usize> for Own<u8> { fn index_mut(&mut self, _: usize) -> &mut bool { todo!() } } impl IndexMut<usize> for Own<u16> { fn index_mut(&mut self, _: usize) -> &mut char { todo!() } } fn open<T>() -> Own<T> { todo!() } fn one<T: Default>() -> T { T::default() } fn eq<T>(_: &T, _: &T) {} fn same<T>(_: &Own<T>, _: T) {} pub fn go() { let mut a = open(); let v = one(); a[0] = v; same(&a, 1u16); eq(&v, &'c'); }
//---
// D7 the head of x is open, ok:no
fn id<T>() -> T { todo!() } fn same<T>(_: &T, _: T) {} pub fn go() { let a = id(); let _i = &a[0usize]; same(&a, vec![1u8]); }
//---
// D10 a method on a value that never comes, ok:yes
#[allow(unreachable_code)] pub fn go() -> String { let x = panic!(); x.clone() }
//---
// extern "C" has Fn, ok:?
fn take<F: Fn()>(_: F) {} extern "C" fn c() {} pub fn go() { take(c); }
//---
// unsafe has not, ok:no
fn take<F: Fn()>(_: F) {} unsafe fn c() {} pub fn go() { take(c); }
