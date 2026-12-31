//! The library and its unit tests are two builds. What only one of them has neither answers for code of the other nor hides
//! something from it. rustc 1.101 runs `on` in the normal build of each program here, and `off` in that of the tests.

use super::switched_off::calls;

/// What `ask` runs when it is in both builds, only in that of the tests, and only in the normal one. `ASK` in `lib` is where
/// the function stands.
fn asked(lib: &str) -> [String; 3] {
    ["", "#[cfg(test)]", "#[cfg(not(test))]"].map(|own| {
        let found = calls(&lib.replace("ASK", &format!("{own} pub fn ask")), &[]);
        found.concat()
    })
}

const ON: &str = "/// on\n pub fn";
const OFF: &str = "/// off\n pub fn";

// `b::*` gives way to a name that is written out, but only where that one is.
#[test]
fn a_name_beside_a_glob() {
    let b = format!("mod b {{ {ON} run() {{}} }} use b::*;");
    let of_function = format!("{b} #[cfg(test)] {OFF} run() {{}} ASK() {{ run() }}");
    let of_import =
        format!("{b} mod a {{ {OFF} run() {{}} }} #[cfg(test)] use a::run; ASK() {{ run() }}");
    let of_type = format!(
        "mod b {{ pub struct Cup; impl Cup {{ {ON} fill() {{}} }} }} use b::*; #[cfg(test)] pub struct Cup; #[cfg(test)] impl Cup {{ {OFF} fill() {{}} }} ASK() {{ Cup::fill() }}"
    );
    let of_alias = format!(
        "mod b {{ pub struct Loud; impl Loud {{ {ON} go() {{}} }} pub type Cup = Loud; }} use b::*; pub struct Soft; impl Soft {{ {OFF} go() {{}} }} #[cfg(test)] type Cup = Soft; ASK() {{ Cup::go() }}"
    );
    // `ask` in an impl that both builds have.
    let of_method = format!(
        "{b} #[cfg(test)] {OFF} run() {{}} pub struct Cup; impl Cup {{ ASK() {{ run() }} }}"
    );
    for lib in [of_function, of_import, of_type, of_alias, of_method] {
        assert_eq!(asked(&lib), ["?", "off", "on"], "{lib}");
    }
}

// The whole import, or the module that it reads, is there for one build.
#[test]
fn what_a_glob_brings_to_one_build() {
    let a = format!("mod a {{ {OFF} run() {{}} }}");
    let of_import = format!(
        "{a} {ON} run() {{}} mod m {{ #[cfg(test)] pub use crate::a::*; }} ASK() {{ use crate::m::*; run() }}"
    );
    // Why a name is not in `m` is said for all who ask, so the import is a doubt for normal code too.
    assert_eq!(asked(&of_import), ["?", "off", "?"]);
    let of_function = format!(
        "mod m {{ #[cfg(test)] {OFF} run() {{}} }} {ON} run() {{}} ASK() {{ use crate::m::*; run() }}"
    );
    assert_eq!(asked(&of_function), ["?", "off", "on"]);
    // A name that it does not bring is as sure as before.
    let other = format!("{a} #[cfg(test)] use a::*; {ON} go() {{}} ASK() {{ go() }}");
    assert_eq!(asked(&other), ["on", "on", "on"]);
}

// `mod extra` with all that is in it.
#[test]
fn what_stands_in_a_module_for_one_build() {
    let lib = format!(
        "#[cfg(test)] mod extra {{ {OFF} run() {{}} }} mod b {{ pub mod extra {{ {ON} run() {{}} }} }} use b::*; ASK() {{ crate::extra::run() }}"
    );
    assert_eq!(asked(&lib), ["?", "off", "on"]);
}

// Who asks about a type has it, so what is in the same build as its type is no doubt.
#[test]
fn an_impl_as_its_type() {
    let lib = format!(
        "#[cfg(test)] pub struct Cup; #[cfg(test)] impl Cup {{ {OFF} fill(&self) {{}} }} #[cfg(test)] pub fn ask(cup: &Cup) {{ cup.fill() }}"
    );
    assert_eq!(calls(&lib, &[]), ["off"]);
}

// An impl is asked by all of the target, so these are open for each code.
#[test]
fn an_impl_or_an_item_of_it() {
    let start = format!(
        "pub struct Cup; pub trait Fill {{ fn fill(&self); }} impl Fill for Cup {{ {} fill(&self) {{}} }}",
        ON.replace("pub ", "")
    );
    let ask = "ASK() { Cup::fill(&Cup) }";
    let impls = [
        format!("#[cfg(test)] impl Cup {{ {OFF} fill(&self) {{}} }}"),
        format!("impl Cup {{ #[cfg(test)] {OFF} fill(&self) {{}} }}"),
        format!("#[cfg(test)] mod extra {{ impl crate::Cup {{ {OFF} fill(&self) {{}} }} }}"),
    ];
    for own in impls {
        let lib = format!("{start} {own} {ask}");
        assert_eq!(asked(&lib), ["?", "?", "?"], "{lib}");
    }
    let given = format!(
        "pub struct Cup; pub trait Fill {{ {} fill(&self) {{}} }} impl Fill for Cup {{ #[cfg(test)] {} fill(&self) {{}} }} ASK() {{ Fill::fill(&Cup) }}",
        ON.replace("pub ", ""),
        OFF.replace("pub ", "")
    );
    assert_eq!(asked(&given), ["any on", "any on", "any on"]);
}

// `Soft::go` for `Lid` comes before the method of the `Cup` in it, where `Soft` is in scope. Which traits are in scope is
// asked for a module, so this is open for each code in it.
#[test]
fn a_trait_in_scope() {
    let lib = format!(
        "pub struct Cup; impl Cup {{ {ON} go(&self) {{}} }} pub struct Lid(Cup); impl std::ops::Deref for Lid {{ type Target = Cup; fn deref(&self) -> &Cup {{ &self.0 }} }} mod m {{ pub trait Soft {{ {} go(&self) {{}} }} impl Soft for crate::Lid {{}} }} #[cfg(test)] use m::Soft; ASK(lid: &Lid) {{ lid.go() }}",
        OFF.replace("pub ", "")
    );
    assert_eq!(asked(&lib), ["?", "?", "?"]);
}

// Only a trait can bring methods, so another import for tests says nothing about `cup.go()`.
#[test]
fn an_import_that_is_no_trait() {
    let lib = format!(
        "pub struct Cup; impl Cup {{ {ON} go(&self) {{}} }} pub struct Lid(Cup); impl std::ops::Deref for Lid {{ type Target = Cup; fn deref(&self) -> &Cup {{ &self.0 }} }} mod m {{ pub struct Other; pub mod n {{ pub struct More; }} }} #[cfg(test)] use m::Other; #[cfg(test)] use m::n::*; ASK(lid: &Lid) {{ lid.go() }}"
    );
    assert_eq!(asked(&lib), ["on", "on", "on"]);
}

// One part of the code that is in one build can change the type of any other.
#[test]
fn a_part_of_the_code_itself() {
    let cups = format!(
        "pub struct Cup; impl Cup {{ {ON} go(&self) {{}} }} pub struct Lid; impl Lid {{ {OFF} go(&self) {{}} }}"
    );
    let run = format!("mod a {{ {OFF} run() {{}} }} {ON} run() {{}}");
    let all = [
        format!("{run} pub fn ask() {{ #[cfg(test)] use crate::a::run; run() }}"),
        format!("{run} pub fn ask() {{ #[cfg(test)] fn run() {{}} run() }}"),
        format!("{run} pub fn ask() {{ #[cfg(test)] let run = || (); run() }}"),
        format!("{cups} pub fn ask() {{ let cup = Cup; #[cfg(test)] let cup = Lid; cup.go() }}"),
    ];
    for lib in all {
        assert_eq!(calls(&lib, &[]), ["?"], "{lib}");
    }
    // What both builds have is no doubt.
    let lib = format!("{run} pub fn ask() {{ #[cfg(any(test, not(test)))] let one = 1; run() }}");
    assert_eq!(calls(&lib, &[]), ["on"]);
}

#[test]
fn a_field_of_one_build() {
    let lib = format!(
        "pub struct Cup; impl Cup {{ {ON} go(&self) {{}} }} pub struct Lid; impl Lid {{ {OFF} go(&self) {{}} }} pub struct Case {{ #[cfg(test)] pub it: Lid, #[cfg(not(test))] pub it: Cup, pub other: Cup }} pub fn ask(case: &Case) {{ case.it.go(); case.other.go() }}"
    );
    assert_eq!(calls(&lib, &[]), ["?", "on"]);
}
