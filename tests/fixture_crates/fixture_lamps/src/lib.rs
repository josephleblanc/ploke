//! Lamps for sale.
/// Outlines.
pub mod shapes;
#[path = "odd/place.rs"]
mod placed;
pub(crate) use shapes::Shape as Form;
use shapes::*;

/// Gives light.
#[derive(Debug, PartialEq)]
#[cfg(not(feature = "dim"))]
pub struct Lamp<'a, 'b: 'a, T: Clone + Send = u8, const N: usize = 2> {
    /// Its name.
    pub name: &'a str,
    parts: [T; N],
    other: Option<&'b mut Lamp<'a, 'b>>,
}
impl<'a, 'b> Lamp<'a, 'b> {
    pub const WATTS: u32 = 60;
    /// Lights up.
    pub(crate) fn glow(&mut self, mut level: u8) -> bool { level += 1; level > 0 }
}
impl Form for Lamp<'_, '_> {
    const SIDES: usize = 4;
    type Unit = (u8, u16);
    fn area(&self) -> Self::Unit { (0, 0) }
}
#[repr(u8)]
pub(crate) enum Mode { Off = 3, Dim(u8), Bright { level: u16 } }
pub union Bits { whole: u32, half: [u16; 2] }
/// Many lamps.
pub type Lamps<'a> = Vec<Lamp<'a, 'a>>;
/// How many.
pub const COUNT: usize = 1 + 1;
static mut TOTAL: *const u8 = std::ptr::null();
/// Makes one.
#[macro_export]
macro_rules! lamp { () => {}; }
/// Sells them.
#[inline(always)]
pub fn sell<F: Fn(u8) -> u8, S: Form<Unit = u8>>(price: F, _: &dyn Iterator<Item = u8>, _shape: S) -> impl Iterator<Item = u8> where F: Send { std::iter::once(price(1)) }
const _: () = { fn hidden() -> ! { loop {} } };
use shapes::inner::{self, Unit as Nothing};
extern crate std as base;
#[cfg(feature = "dim")]
pub struct Gone;
impl Bits { pub fn taken(self: Box<Self>) {} }
pub struct Bulb { #[allow(dead_code)] on: bool }
pub trait Shade {
    #[deprecated]
    const DARK: bool;
    #[allow(unused)]
    type Cover<C>;
    #[must_use]
    fn over<L: Clone, const W: usize>(&self, light: L) -> [L; W];
}
use Mode::Off;
