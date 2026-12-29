//! A file that `#[path]` mounts under another name, with modules in files of their own.
#![allow(dead_code)]

mod beside;

mod around {
    mod deep;

    struct InAround;
}
