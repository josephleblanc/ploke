// The items of an `impl` belong to the trait's item of the same name and the same namespace.
trait T { type Item; fn Item() { println!("T::Item, the trait's own") } }
struct S; impl T for S { type Item = u8; }
struct U; impl T for U { type Item = u8; fn Item() { println!("U::Item") } }
fn main() { <S as T>::Item(); <U as T>::Item(); }
