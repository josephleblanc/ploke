//! A constant as an argument of a type: section 12 of `design-outside-signatures.md`. rustc is asked the same.

use syn_parser::resolve::impls::{Arg, Ty};

use super::impls_of_type::{compare_with_reasons, impls, item, parse};

const LIB: &str = "#![allow(overflowing_literals)]
pub trait Tr {} pub trait Of<const N: usize> {}
pub struct A<const N: usize>; pub struct W<T>(T); pub struct N;
pub const MAX: usize = 8; pub const LEN: usize = 8; pub mod m { pub const MAX: usize = 9; pub const SAME: usize = 8; }
pub use m::SAME as OTHER; pub struct O; impl O { pub const N: usize = 8; }
";

const CONSTANTS: &str = "constants";

#[test]
fn a_literal_is_its_value() {
    let lib = format!("{LIB}impl Tr for A<8> {{}}");
    compare_with_reasons(
        &lib,
        &[
            ("A<8>: Tr", ""),
            ("A<0x8>: Tr", ""),
            ("A<0b1000>: Tr", ""),
            ("A<8usize>: Tr", ""),
            ("A<0_8>: Tr", ""),
            ("A<{ 8 }>: Tr", ""),
            ("A<{ { 8 } }>: Tr", ""),
            ("A<9>: Tr", ""),
            ("A<{ 9 }>: Tr", ""),
            // `usize` has 32 bits on some computers.
            ("A<4294967304>: Tr", CONSTANTS),
            ("A<{ (8) }>: Tr", CONSTANTS),
            ("A<{ 4 + 4 }>: Tr", CONSTANTS),
            ("A<{ 4 + 5 }>: Tr", CONSTANTS),
            ("A<{ O::N }>: Tr", CONSTANTS),
            ("A<MAX>: Tr", CONSTANTS),
            ("A<{ m::MAX }>: Tr", CONSTANTS),
            ("A<{ usize::MAX }>: Tr", CONSTANTS),
            ("A<{ ::std::primitive::usize::MIN }>: Tr", CONSTANTS),
        ],
    );
}

#[test]
fn a_value_is_read_for_the_type_of_its_parameter() {
    let lib = "#![allow(overflowing_literals)]
pub type Small = i8; pub trait Tr {} pub struct I<const N: i8>; pub struct U<const N: u8>; pub struct By<const N: Small>;
pub struct C<const N: char>; pub struct B<const N: bool>; pub struct L<const N: i128>;
impl Tr for I<-1> {} impl Tr for I<0> {} impl Tr for U<0> {} impl Tr for By<-1> {} impl Tr for U<97> {}
impl Tr for C<'a'> {} impl Tr for B<true> {} impl Tr for L<-1> {}";
    compare_with_reasons(
        lib,
        &[
            ("I<-1>: Tr", ""),
            ("I<{ -1 }>: Tr", ""),
            ("I<-0>: Tr", ""),
            ("I<1>: Tr", ""),
            ("I<127>: Tr", ""),
            ("I<-128>: Tr", ""),
            // Each of them is another value for an `i8`.
            ("I<255>: Tr", CONSTANTS),
            ("I<0xff>: Tr", CONSTANTS),
            ("I<128>: Tr", CONSTANTS),
            ("I<-129>: Tr", CONSTANTS),
            ("U<255>: Tr", ""),
            ("U<256>: Tr", CONSTANTS),
            ("U<b'a'>: Tr", ""),
            ("U<b'b'>: Tr", ""),
            // Nobody has looked what `Small` is.
            ("By<-1>: Tr", ""),
            ("By<255>: Tr", CONSTANTS),
            ("By<1>: Tr", CONSTANTS),
            ("C<'a'>: Tr", ""),
            ("C<'\\x61'>: Tr", ""),
            ("C<'b'>: Tr", ""),
            ("B<true>: Tr", ""),
            ("B<false>: Tr", ""),
            ("L<0xffffffffffffffffffffffffffffffff>: Tr", CONSTANTS),
            ("L<5>: Tr", ""),
        ],
    );
}

#[test]
fn a_constant_of_the_package_is_itself() {
    let lib =
        format!("{LIB}impl Tr for A<MAX> {{}} impl Of<MAX> for O {{}} impl Tr for [u8; LEN] {{}}");
    compare_with_reasons(
        &lib,
        &[
            ("A<MAX>: Tr", ""),
            ("A<{ MAX }>: Tr", ""),
            ("A<{ crate::MAX }>: Tr", ""),
            ("A<{ self::MAX }>: Tr", ""),
            ("O: Of<MAX>", ""),
            ("[u8; LEN]: Tr", ""),
            ("[u8; { LEN }]: Tr", ""),
            ("A<LEN>: Tr", CONSTANTS),
            ("A<OTHER>: Tr", CONSTANTS),
            ("A<{ m::MAX }>: Tr", CONSTANTS),
            ("A<8>: Tr", CONSTANTS),
            ("O: Of<8>", CONSTANTS),
            ("[u8; 8]: Tr", CONSTANTS),
            ("[u8; 9]: Tr", CONSTANTS),
            ("W<u8>: Tr", ""),
        ],
    );
}

/// A parameter of the header takes any constant, and the type beside it that has its name is a type. rustc wants
/// braces there, as it takes `N` for the type.
#[test]
fn a_word_is_what_the_parameter_asks_for() {
    let lib = format!(
        "{LIB}pub trait Row<T> {{}} impl<const N: usize> Tr for (W<N>, A<{{ N }}>) {{}} impl<const N: usize> Row<A<{{ N }}>> for A<{{ N }}> {{}}"
    );
    compare_with_reasons(
        &lib,
        &[
            ("(W<N>, A<3>): Tr", ""),
            ("(W<N>, A<MAX>): Tr", ""),
            ("(W<O>, A<3>): Tr", ""),
            ("A<3>: Row<A<3>>", ""),
            ("A<3>: Row<A<4>>", ""),
            ("A<MAX>: Row<A<MAX>>", ""),
            ("A<MAX>: Row<A<LEN>>", CONSTANTS),
            // The same text in the same item has one value.
            ("A<{ 1 + 2 }>: Row<A<{ 1 + 2 }>>", ""),
            ("A<{ 1 + 2 }>: Row<A<{ 2 + 1 }>>", CONSTANTS),
        ],
    );
}

/// One argument that is open does not open the type: a type that differs elsewhere is another one.
#[test]
fn only_the_constant_is_open() {
    let lib = format!(
        "{LIB}pub struct P<T, const N: usize>(T); impl Tr for P<u8, {{ 4 + 4 }}> {{}} impl Tr for A<{{ O::N }}> {{}}"
    );
    compare_with_reasons(
        &lib,
        &[
            ("P<u8, 8>: Tr", CONSTANTS),
            ("P<u16, 8>: Tr", ""),
            ("A<8>: Tr", CONSTANTS),
            ("O: Tr", ""),
            ("W<A<8>>: Tr", ""),
            ("u8: Tr", ""),
        ],
    );
}

#[test]
fn the_default_of_a_constant() {
    let lib = format!(
        "{LIB}pub struct D<const N: usize, const M: usize = N>; pub struct E<const N: usize = MAX>; pub struct F<const N: usize = 8>;
impl Tr for D<8> {{}} impl Tr for E {{}} impl Tr for F {{}}"
    );
    compare_with_reasons(
        &lib,
        &[
            ("D<8, 8>: Tr", ""),
            ("D<8, 9>: Tr", ""),
            ("D<9>: Tr", ""),
            ("E<MAX>: Tr", ""),
            ("E: Tr", ""),
            ("E<8>: Tr", CONSTANTS),
            ("F<8>: Tr", ""),
            ("F<9>: Tr", ""),
        ],
    );
}

/// `line!()` is another number on the next line, so the same text in the same item can have two values.
#[test]
fn a_text_with_a_macro_is_never_the_same() {
    let lib = format!(
        "{LIB}pub trait Row<T> {{}} impl<const N: usize> Row<A<{{ N }}>> for A<{{ N }}> {{}}"
    );
    let asked = [
        "A<{ line!() as usize }>: Row<A<{ line!() as usize }>>",
        "A<{ 1 + line!() as usize }>: Row<A<{ 1 + line!() as usize }>>",
        "A<{ { let n = line!(); n as usize } }>: Row<A<{ { let n = line!(); n as usize } }>>",
    ];
    compare_with_reasons(&lib, &asked.map(|asked| (asked, CONSTANTS)));
}

/// If nobody has read the package of the type, one word can be a constant, unless it is a type of ours. A path of two words
/// is a type for rustc (`visit_generic_arg`, `rustc_resolve/src/late.rs`).
#[test]
fn only_one_word_can_be_a_constant() {
    for (argument, is_type) in [
        ("Lamp", true),
        ("http::uri::Uri", true),
        ("Vec<u8>", true),
        ("&'static Uri", true),
        ("Uri", false),
    ] {
        let lib =
            format!("use http::Uri; pub struct Lamp; pub type Asked = http::Request<{argument}>;");
        let (graph, trees) = parse(&lib);
        let asked = impls(&graph, &trees)
            .type_of(item(&graph, "Asked"))
            .expect("type");
        let Ty::Outside { args, .. } = &asked else {
            panic!("{argument}: {asked:?}");
        };
        let found = match &args[..] {
            [Arg::Type(_)] => true,
            [Arg::Open(Some(_))] => false,
            other => panic!("{argument}: {other:?}"),
        };
        assert_eq!(found, is_type, "{argument}");
    }
}
