use std::pin::Pin;
pub fn a(mut this: Pin<&mut &[u8]>, amt: usize) { *this = &this[amt..]; }
pub fn b(mut this: &mut &[u8], amt: usize) { *this = &this[amt..]; }
pub fn c(mut this: &mut &[u8], amt: usize) { let x = &this[amt]; }
pub fn d(mut this: Pin<&mut &[u8]>, amt: usize) { let x = &this[amt]; let y = &**this; let z = &y[amt..]; let k = y[..amt].len(); }
