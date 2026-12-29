//! Macro calls in each place where an item can stand.
#![allow(dead_code, unused_doc_comments)]

/// Takes anything, and expands to nothing.
#[cfg(not(feature = "absent"))]
#[rustfmt::skip]
macro_rules! nothing {
    ($($token:tt)*) => {};
}

nothing!();

/// A path with two names, attributes and a condition.
#[cfg(not(feature = "absent"))]
std::thread_local! {
    static LOCAL: u8 = 1;
}

#[cfg(feature = "absent")]
nothing!(switched off);

struct Owner;

impl Owner {
    nothing!(in an impl);
}

trait Named {
    #[cfg(not(feature = "missing"))]
    nothing! { in a trait }
}

#[cfg(not(feature = "absent"))]
mod inner {
    #[cfg(not(feature = "missing"))]
    nothing!(in a module);
}

#[cfg(not(feature = "absent"))]
unsafe extern "C" {
    #[cfg(not(feature = "missing"))]
    nothing!(in an extern block);
}

const IN_CONST: () = {
    unsafe extern "C" {
        nothing!(in a const);
    }
};

static IN_STATIC: () = {
    unsafe extern "C" {
        nothing!(in a static);
    }
};
