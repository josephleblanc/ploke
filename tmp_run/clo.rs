// kind comes from the bound, ok:no
fn once<F: FnOnce()>(f: F) -> F { f } fn is_fn<F: Fn()>(_: F) {} pub fn go() { is_fn(once(|| ())); }
//---
// kind from the body, ok:yes
fn is_fn<F: Fn()>(_: F) {} pub fn go() { let f = || (); is_fn(f); }
//---
// let closure: a later call gives the parameter, ok:yes
pub fn go() -> u8 { let f = |x| x; f(1u8) }
//---
// let closure: a later call is too late for a method, ok:no
pub fn go() -> usize { let f = |x| x.len(); f("a") }
//---
// result flows while the kind is open, ok:yes
pub fn go() -> usize { let f = |x: u8| x.to_string(); [1u8].into_iter().map(f).next().unwrap().len() }
//---
// closure gets the expected result, ok:yes
fn run<F: FnOnce() -> fn(&'static str) -> usize>(_: F) {} pub fn go() { run(|| |x| x.len()); }
//---
// async block does not, ok:no
fn run<F: Future<Output = fn(&'static str) -> usize>>(_: F) {} pub fn go() { run(async { |x| x.len() }); }
//---
// move that only reads is Fn, ok:yes
fn is_fn<F: Fn() -> usize>(_: F) {} pub fn go() { let s = String::new(); let f = move || s.len(); is_fn(f); }
//---
// a Copy value that is moved, ok:yes
fn is_fn<F: Fn() -> u8>(_: F) {} pub fn go() { let n = 1u8; let f = || { let m = n; m }; is_fn(f); }
//---
// a value that is moved, ok:no
fn is_fn<F: Fn() -> String>(_: F) {} pub fn go() { let n = String::new(); let f = || { let m = n; m }; is_fn(f); }
//---
// two functions in two arms, ok:yes
fn a(x: u8) -> u8 { x } fn b(x: u8) -> u8 { x } pub fn go(c: bool) -> u8 { let f = if c { a } else { b }; let g: fn(u8) -> u8 = f; g(1) }
//---
// a variable has the type of one function, ok:no
fn a(x: u8) -> u8 { x } fn b(x: u8) -> u8 { x } pub fn go() { let mut f = a; f = b; f(1); }
//---
// closures last, ok:yes
fn two<A, F: Fn(A) -> usize>(_: F, _: A) {} pub fn go() { two(|x| x.len(), "a"); }
//---
// closure in a block is not last, ok:no
fn two<A, F: Fn(A) -> usize>(_: F, _: A) {} pub fn go() { two({ |x| x.len() }, "a"); }
//---
// closure in parentheses is last, ok:yes
fn two<A, F: Fn(A) -> usize>(_: F, _: A) {} pub fn go() { two((|x| x.len()), "a"); }
//---
// a trait above, ok:yes
trait Handler: Fn(&'static str) -> usize {} impl<T: Fn(&'static str) -> usize> Handler for T {} fn take<H: Handler>(_: H) {} pub fn go() { take(|x| x.len()); }
//---
// a trait that has an impl for Fn types says nothing, ok:no
trait Handler {} impl<T: Fn(&'static str) -> usize> Handler for T {} fn take<H: Handler>(_: H) {} pub fn go() { take(|x| x.len()); }
//---
// function as a value, argument by the caller, ok:yes
pub fn go() -> usize { ["a"].into_iter().map(String::from).next().unwrap().len() }
//---
// closure without names from around becomes a pointer, ok:yes
pub fn go() -> usize { let f: fn(&'static str) -> usize = |x| x.len(); f("a") }
//---
// one that names something from around does not, ok:no
pub fn go() -> usize { let n = 1usize; let f: fn(&'static str) -> usize = |x| x.len() + n; f("a") }
//---
// Box::new for a dyn, ok:yes
pub fn go() -> Box<dyn Fn(&'static str) -> usize> { Box::new(|x| x.len()) }
//---
// impl Fn, ok:yes
pub fn go() -> impl Fn(&'static str) -> usize { |x| x.len() }
//---
// Clone by what it takes, ok:no
struct Lamp; fn copy<F: Clone>(_: F) {} pub fn go() { let l = Lamp; let f = move || { let _m = &l; }; copy(f); }
//---
// two closures of one text are two types, ok:no
fn same<T>(_: T, _: T) {} pub fn go() { let n = 1u8; same(|| n, || n); }
//---
// a field with type parameter F, ok:yes
struct Keep<F: Fn(&'static str) -> usize> { run: F } pub fn go() -> usize { let k = Keep { run: |x| x.len() }; (k.run)("a") }
