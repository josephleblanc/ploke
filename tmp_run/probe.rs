#![allow(dead_code, unused)]
use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
pub trait Shape { fn sides(&self) -> u8 { 1 } }
pub struct Lamp;
impl Shape for Lamp {}

pub mod block {
    fn stop() -> ! { loop {} }
    fn one(a: bool) -> usize { let n = if a { 1usize } else { stop() }; n }
    fn two(a: Option<u8>) -> u8 { match a { Some(a) => a, None => { std::process::exit(1) } } }
    fn three(a: Option<u8>) { let b: u8 = match a { Some(a) => a, None => { panic!("none") } }; }
    fn four(a: bool) { let all = if a { vec![1u8] } else { panic!("none") }; }
}
pub mod number {
    fn one(all: &mut [Vec<String>], n: usize, k: usize) { let mut own = vec![0; n]; let at = own[k]; let one = &all[k][at]; own[k] += 1; }
    fn two(all: Vec<u8>) -> u8 { let at = 3; let b = at; all[b] }
    pub struct Held { all: Box<[usize]> }
    fn three(k: usize) -> Held { let all = vec![0; k].into_boxed_slice(); Held { all } }
    fn four(k: usize) -> Held { let own = vec![0, 1]; let all = own.into_boxed_slice(); Held { all } }
    pub struct Code;
    impl TryFrom<u16> for Code { type Error = u8; fn try_from(_: u16) -> Result<Code, u8> { Ok(Code) } }
    impl<'a> TryFrom<&'a str> for Code { type Error = u8; fn try_from(_: &'a str) -> Result<Code, u8> { Ok(Code) } }
    fn status<T>(t: T) where T: TryInto<Code>, <T as TryInto<Code>>::Error: Into<u32> {}
    fn five() { let n = 200; status(n); }
    pub struct Wide(u64);
    impl From<u64> for Wide { fn from(a: u64) -> Wide { Wide(a) } }
    fn six() { let n = 7; let w: Wide = n.into(); }
    fn seven() { let n = 7; let w = Wide::from(n); }
    pub struct With<I> { all: Box<[usize]>, iter: I }
    fn eight<I>(iter: I, k: usize) -> With<I> where I: Iterator, I::Item: Clone { let all = vec![0; k].into_boxed_slice(); With { all, iter } }
    fn nine<I: Iterator<Item: Clone>>(iter: I) -> With<I> { let all = Box::new([0, 1]); With { all, iter } }
    fn ten<T: Clone>(k: usize) -> Vec<usize> { let all = vec![0; k]; all }
    fn same<T: Clone>(t: T) -> T { t }
    fn eleven<I: Iterator>(iter: I) -> u8 where I::Item: Clone { let n = 5; same(n) }
    fn twelve<I: Iterator>(iter: I) -> u8 { let n = 5; same(n) }
    fn thirteen<I>(iter: I, k: usize) -> Vec<usize> where I: Iterator, I::Item: Clone { let all = vec![0; k]; all }
    fn fourteen<I>(k: usize) -> Box<[usize]> where I: Iterator, I::Item: Clone { let all = vec![0; k].into_boxed_slice(); all }
    fn many<T: Clone>(t: T, k: usize) -> Vec<T> { Vec::new() }
    fn fifteen<I>(iter: I) -> With<I> where I: Iterator, I::Item: Clone { let all = many(0, 3).into_boxed_slice(); With { all, iter } }
}
pub mod pinned {
    use super::*;
    fn one() -> Pin<Box<dyn Future<Output = u8>>> { Box::pin(async { 1 }) }
    fn two() -> Pin<Rc<dyn Shape>> { Rc::pin(Lamp) }
    fn three() { let own: Pin<Box<dyn Shape>> = Box::pin(Lamp); }
    fn four() -> Box<dyn Fn() -> u8> { Box::new(|| 1) }
    fn five() { let own: Rc<dyn Fn(u8) -> u8> = Rc::new(|a| a); }
    fn six() -> Pin<Box<dyn Future<Output = u8>>> { let own = async { 1u8 }; Box::pin(own) }
}
pub mod tail {
    use super::*;
    pub struct Own<T: ?Sized>(u8, T);
    impl<T> Own<T> { fn new(t: T) -> Self { Own(1, t) } }
    fn one() -> Box<Own<dyn Shape>> { Box::new(Own::new(Lamp)) }
    fn two() -> Rc<RefCell<dyn Shape>> { Rc::new(RefCell::new(Lamp)) }
    fn three() -> Box<Own<dyn Shape>> { Box::new(Own(1, Lamp)) }
    fn four(own: &Own<Lamp>) -> &Own<dyn Shape> { own }
}
pub mod missing {
    use super::*;
    pub struct Own<A, B = u8>(Option<A>, Option<B>);
    impl<A, B> Own<A, B> { fn new() -> Self { Own(None, None) } }
    fn one() { let mut own = Own::<_>::new(); own.0 = Some(1u16); let b = own.1; }
    fn two() { let mut all = HashMap::<_, _>::default(); all.insert(1u8, 2u8); }
    pub struct Graph<N, I = u32>(Vec<N>, I);
    impl<N, I: Default> Default for Graph<N, I> { fn default() -> Self { Graph(Vec::new(), I::default()) } }
    fn three() { let mut own = Graph::<_>::default(); own.0.push("a"); let b = own.1; }
    pub struct Index<I>(I);
    impl<I> From<I> for Index<I> { fn from(i: I) -> Self { Index(i) } }
    impl<N, I> Graph<N, I> { fn put<T: Into<Index<I>>>(&mut self, n: N, t: T) {} fn set(&mut self, i: I) {} }
    fn four() { let mut own = Graph::<_>::default(); own.put("a", 5); }
    fn five() { let mut own = Graph::<_>::default(); own.set(7); own.0.push('a'); }
}
