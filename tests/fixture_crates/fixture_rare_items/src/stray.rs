//! No `mod` line leads to this file, so nothing of it is in the package. It has an item of each kind, a macro call and a
//! foreign type.

use std::fmt::Debug;

pub struct Lost<T: Debug>(T);
pub enum Choice {
    One { field: u8 },
}
pub union Bits {
    whole: u8,
}
pub type Alias = Lost<u8>;
pub trait Behaviour {
    type Out;
    const COUNT: u8;
    fn act(&self);
}
impl Behaviour for Bits {
    type Out = u8;
    const COUNT: u8 = 1;
    fn act(&self) {}
}
pub fn function(_: &[Choice]) {}
pub const NUMBER: u8 = 1;
pub static TEXT: &str = "";
const BLOCK: () = {
    struct InBlock;
};
macro_rules! nothing {
    () => {};
}
nothing!();
unsafe extern "C" {
    type Foreign;
}
mod inline {
    use super::Lost;
}
