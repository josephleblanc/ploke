//! The same for `libc`, a package from crates.io. Its macros make most of its types.

#![crate_name = "libc"]
#![crate_type = "rlib"]
#![no_core]

extern crate rustc_std_workspace_core as core;

pub type c_int = core::ffi::c_int;
pub type pid_t = c_int;

macro_rules! s {
    ($($(#[$attr:meta])* pub struct $name:ident { $($field:tt)* })*) => {
        $(
            #[::core::prelude::v1::derive(::core::clone::Clone, ::core::marker::Copy)]
            $(#[$attr])*
            pub struct $name { $($field)* }
        )*
    };
}

s! {
    #[repr(C)]
    pub struct timespec {
        pub tv_sec: i64,
        pub tv_nsec: i64,
    }
}
