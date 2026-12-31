// D5 late &String does not become &str for both, ok:no
fn id<T: Default>() -> T { T::default() } fn both<T>(_: &T, _: &T) {} pub fn go(s: &'static String) { let a = id(); let _s: &'static str = a; both(&a, &s); }
//---
// D10 x is !, ok:yes
#[allow(unreachable_code)] pub fn go(c: bool) { let x = if c { return } else { panic!() }; let y: Option<fn() -> !> = None; fn same<T>(_: &Option<fn() -> T>, _: T) {} same(&y, x); }
