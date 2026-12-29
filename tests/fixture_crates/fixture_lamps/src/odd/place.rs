#[cfg(not(test))]
pub fn found(call: unsafe extern "C" fn(u8), any: *mut [u8], odd: (u8)) {}
macro_rules! byte { () => { u8 }; }
pub type Byte = byte!();
