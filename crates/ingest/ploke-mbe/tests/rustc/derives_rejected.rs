//! Derives that rustc refuses while it expands. `derives_rejected.txt` has the line and the message of each, and
//! `../derives.rs` compares. `make.sh` has saved it.
#![feature(derive_const)]
#![allow(unused)]
#![crate_type = "lib"]

trait Tr { type Item; const LEN: usize; }
macro_rules! ty { () => { u8 }; }
macro_rules! len { () => { 1 }; }

// ---- What a derive can be on ----

#[derive(Clone)]
fn function() {}

#[derive(Clone)]
type Alias = u8;

#[derive(Clone)]
trait Trait {}

#[derive(Debug)]
union OfDebug { a: u8 }

#[derive(Default)]
union OfDefault { a: u8 }

#[derive(Hash)]
union OfHash { a: u8 }

#[derive(PartialEq)]
union OfPartialEq { a: u8 }

#[derive(PartialOrd)]
union OfPartialOrd { a: u8 }

#[derive(Ord)]
union OfOrd { a: u8 }

// ---- The list ----

#[derive("Clone")]
struct Text;

#[derive(Clone(a))]
struct Arguments;

#[derive(Clone = "a")]
struct Value;

#[derive]
struct Bare;

#[derive = "Clone"]
struct Assigned;

// ---- Macros in fields ----

#[derive(Clone)]
struct MacroType<T>(T, ty!());

#[derive(Clone)]
struct MacroLength<T>(T, [u8; len!()]);

/// Not refused, as nothing is searched.
#[derive(Clone)]
struct MacroAlone<'a, const N: usize>(&'a u8, ty!(), [u8; len!()]);

// ---- `#[default]` ----

#[derive(Default)]
enum NoDefault { A, B }

#[derive(Default)]
enum Empty {}

#[derive(Default)]
enum Two { #[default] A, #[default] B }

#[derive(Default)]
enum Fields { #[default] A(u8) }

#[derive(Default)]
enum NoFields { #[default] A {} }

#[derive(Default)]
enum Open { #[default] #[non_exhaustive] A }

#[derive(Default)]
enum Twice { #[default] #[default] A }

#[derive(Default)]
enum WithArguments { #[default(1)] A }

#[derive(Default)]
struct OnField { #[default] a: u8 }

#[derive(Default)]
enum OnFieldToo { #[default] A, B(#[default] u8) }

#[derive(Default)]
#[default]
struct OnItem;

#[derive(Default)]
struct OnParameter<#[default] T>(T);

// ---- Later in rustc, but without an impl ----

#[derive(Clone)]
#[repr(packed)]
enum PackedEnum { A }
