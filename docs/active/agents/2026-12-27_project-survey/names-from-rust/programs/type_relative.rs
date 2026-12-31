// names.resolution.type-relative (a placeholder in the Reference): own function of a type before one of a trait; variant before both.
trait T { fn run() { println!("T::run") } fn only() { println!("T::only") } }
struct S; impl S { fn run() { println!("S::run") } } impl T for S {}
#[allow(dead_code, non_camel_case_types)] enum E { run(u8), Other } impl E { fn other() { println!("E::other") } }
impl T for E {}
fn main() { S::run(); S::only(); <S as T>::run(); let _: fn(u8) -> E = E::run; <E as T>::run(); E::other() }
