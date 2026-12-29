//! Types that are rare in the signature of an item.
#![allow(dead_code)]

fn never_returns() -> ! {
    loop {}
}

macro_rules! byte {
    () => {
        u8
    };
}

type FromMacro = byte!();

// rustc parses `_` here, and then rejects it (E0121). So this one item keeps the package from compiling.
fn without_type(_value: _) {}
