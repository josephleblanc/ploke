use std::fmt::{self, Display, Error};
struct Lamp;
impl Display for Lamp { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { Ok(()) } }
fn one() -> std::fmt::Result { Ok(()) }
fn two() -> fmt::Result { Ok(()) }
fn three(f: &mut fmt::Formatter<'_>, lamp: Lamp) { let b = lamp.fmt(f); }
fn four(f: &mut fmt::Formatter<'_>, lamp: Lamp) { let b: Result<(), Error> = one(); }
