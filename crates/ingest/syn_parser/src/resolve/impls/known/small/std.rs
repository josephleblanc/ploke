//! The same for `std`.

extern crate alloc as alloc_crate;

pub use alloc_crate::{boxed, slice, vec};
pub use core::{
    array, clone, cmp, future, iter, marker, mem, num, ops, option, pin, ptr, range, result, str,
};

pub mod alloc {
    pub use alloc_crate::alloc::*;
}

pub mod collections {
    // An old way to it, which comes before `ops` by its letters
    pub use crate::ops::Range;
    pub struct HashMap<K, V> {
        base: hashbrown::HashMap<K, V>,
    }
}

pub mod process {
    use crate::{io, path::Path, sys::Pid};
    pub struct Command {
        inner: Pid,
    }
    pub struct Child {
        pub id: u32,
        handle: Pid,
    }
    impl Command {
        pub fn new<S: AsPath>(program: S) -> Command { unsafe { loop {} } }
        pub fn spawn(&mut self) -> io::Result<Child> { loop {} }
    }
    pub trait AsPath {
        fn as_path(&self) -> &Path;
    }
}

mod sys {
    pub struct Pid(libc::pid_t);
    #[derive(Copy, Clone)]
    pub struct Time {
        t: libc::timespec,
    }
}

pub mod time {
    #[derive(Copy, Clone)]
    pub struct SystemTime(crate::sys::Time);
}

pub mod path {
    pub struct Path {
        inner: [u8],
    }
    impl Path {
        pub fn exists(&self) -> bool { true }
    }
}

pub mod io {
    pub struct Error {
        code: i32,
    }
    pub type Result<T> = crate::result::Result<T, Error>;
}

pub mod prelude {
    pub mod v1 {
        pub use core::prelude::rust_2024::*;
        pub use alloc_crate::{boxed::Box, vec::Vec};
    }
    pub mod rust_2015 {
        pub use super::v1::*;
    }
    pub mod rust_2018 {
        pub use super::v1::*;
    }
    pub mod rust_2021 {
        pub use super::v1::*;
    }
    pub mod rust_2024 {
        pub use super::v1::*;
        pub use core::future::IntoFuture;
    }
}
