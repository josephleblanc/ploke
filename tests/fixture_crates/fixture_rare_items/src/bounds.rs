//! Every kind of bound that a type or a generic parameter can have.
#![allow(dead_code)]

macro_rules! byte {
    () => {
        u8
    };
}

pub fn bounds<'a, T: ?Sized + 'a>(
    _: &'a T,
    _: &(dyn for<'b> Fn(&'b byte![]) + 'a),
    _: byte! {},
) -> impl Sized + use<'a, T> {
}
