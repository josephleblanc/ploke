//! What an item says besides its types: the words in front of it, and its lifetimes. Only nightly Rust has a negative impl,
//! an `auto` trait and a function with a block and `...`. `cargo build` does not see an item for tests, and the graph has
//! it.
#![allow(dead_code)]

/// Every kind of predicate.
pub struct Borrowed<'a, 'b, 'c, F>(&'a u8, &'b u8, &'c u8, F)
where
    'a: 'b + 'c,
    for<'x, 'y> F: Fn(&'x u8, &'y u8),
    for<> F: Clone,
    'b:,
    F: 'c;

pub struct Computed<const N: usize = { 1 + 2 }>([u8; N]);

pub struct Pointer(*const u8);

#[cfg(test)]
impl !Send for Pointer {}

unsafe impl Sync for Pointer {}

impl Pointer {
    pub const unsafe extern "system" fn qualified(&self) {}

    async fn later(&self) {}

    #[cfg(test)]
    unsafe extern "C" fn rest(&self, ...) {}
}

#[cfg(test)]
auto trait Quiet {}

extern fn default_abi() {}

#[cfg(test)]
unsafe extern "C" fn named_rest(first: u8, rest: ...) {}

/// May be moved.
///
/// The address stays.
#[allow(unused_qualifications)]
#[cfg(not(feature = "absent"))]
impl Unpin for Pointer {}

struct Signals;

impl Signals {
    /// Rust reads a method without a body, and an attribute macro like `#[zbus(signal)]` writes the body.
    #[signal(name = "Changed")]
    #[cfg(not(feature = "absent"))]
    pub async fn changed<T: Copy>(&self, to: &T) -> u8;
    #[cfg_attr(not(feature = "absent"), cfg(feature = "absent"))]
    fn switched_off(&self);
    fn empty(&self) {
        ;
    }
}
