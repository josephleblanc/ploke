//! As deep as rustc goes, and one deeper: 128 calls in each other are allowed. `depth.txt` holds the one error.
#![crate_type = "lib"]

/// Calls itself once for each token of the list.
macro_rules! down {
    () => {};
    ($a:tt $($rest:tt)*) => { down! { $($rest)* } };
}
down! {
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
}
down! {
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
    a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a a
}
