// edition: 2021
// After tests/ui/imports/remove-unused-private-import-errors.rs: a private import hides one namespace
// of a glob, for a user that cannot see the import.
#![allow(dead_code, unused_imports)]
use span::Ident;
fn main() {
    use ast::*;
    let _ = Ident(1, 2);
    println!("value: {}", std::any::type_name_of_val(&Ident));
    Ident::x();
}
mod ast {
    pub use self::Kind::*;
    use super::span::Ident;
    pub enum Kind { Ident(u8, u8) }
}
mod span {
    pub struct Ident {}
    impl Ident { pub fn x() { println!("span::Ident::x"); } }
}
