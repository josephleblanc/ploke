//! Rare forms of consts and statics.
#![allow(dead_code)]

/// Attributes, a condition,
/// and a value with a block.
#[deprecated]
#[allow(unused)]
#[cfg(not(feature = "absent"))]
pub(in crate::values) const LIST: &[u8] = &{
    let list = [1, 2]; // Not in the value.
    list
};

const _: () = ();

#[cfg(not(feature = "absent"))]
unsafe extern "C" {
    /// A condition of its own, besides that of the block.
    #[cfg(not(feature = "missing"))]
    #[link_name = "current_value"]
    pub static mut CURRENT: u8;
    safe static LIMIT: i32;
}
