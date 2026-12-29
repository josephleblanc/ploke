/// Has sides.
pub trait Shape: Sized {
    const SIDES: usize;
    /// Of the area.
    type Unit: Copy;
    fn area(&self) -> Self::Unit;
    #[cfg(not(feature = "dim"))]
    fn double(&self) -> usize { Self::SIDES * 2 }
}
/// Hidden.
pub(crate) mod inner {
    pub struct Unit;
    pub(in crate::shapes) struct Pair(pub u8, pub(super) super::super::Lamp<'static, 'static>);
    macro_rules! dim { () => {}; }
}
