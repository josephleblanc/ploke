//! Which items of an expansion stand in the call word for word, so that an edit of them is an edit of the file.

use ploke_mbe::{Edition, PackageIndex, Rules, Tokens};
use syn::Item;
use syn::spanned::Spanned;

/// For each item that the call makes, its text in the file, or `None` if the macro made it.
fn places(rules: &str, call: &str) -> Vec<Option<String>> {
    let file = format!("// a line before\nmacro_rules! m {{ {rules} }}\nm! {{ {call} }}\n");
    let inside = |start: &str| {
        let start = file.find(start).expect("the start") + start.len();
        let end = file[start..].find("}\n").expect("the end") + start;
        Tokens::lex(&file, start..end).expect("tokens")
    };
    let definition = Rules::new(inside("macro_rules! m {"), Edition::E2021);
    let argument = inside("\nm! {");
    let made = definition
        .expect("a definition")
        .expand(&argument, PackageIndex(0));
    let made = made.expect("a result");
    let items = syn::parse_file(made.text()).expect("items").items;
    let place = |item: &dyn Spanned| {
        let place = made.restated(item.span().byte_range(), &argument)?;
        place.is_whole.then(|| file[place.bytes].to_string())
    };
    let mut places = Vec::new();
    for item in &items {
        places.push(place(item));
        if let Item::Impl(item) = item {
            places.extend(item.items.iter().map(|item| place(item)));
        }
    }
    places
}

#[track_caller]
fn assert_places(rules: &str, call: &str, expected: &[Option<&str>]) {
    let expected: Vec<_> = expected
        .iter()
        .map(|text| text.map(str::to_string))
        .collect();
    assert_eq!(places(rules, call), expected);
}

#[test]
fn an_item_that_is_passed_through_is_written() {
    assert_places(
        "($($i:item)*) => { $(#[cfg(unix)] #[doc = \"made\"] $i)* }",
        "/// One.\n pub fn a() { /* here */ b(1 + 2) }  #[inline] fn c() {}",
        &[
            Some("/// One.\n pub fn a() { /* here */ b(1 + 2) }"),
            Some("#[inline] fn c() {}"),
        ],
    );
}

#[test]
fn an_item_that_is_put_together_again_is_written() {
    assert_places(
        "($(#[$a:meta])* $v:vis struct $n:ident { $($f:ident: $t:ty = $_e:expr),* }) => { }; \
         ($(#[$a:meta])* $v:vis struct $n:ident { $($f:ident: $t:ty),* }) => { \
            #[made] $(#[$a])* $v struct $n { $($f: $t),* } impl $n { fn new() {} } }",
        "#[derive(Clone)] pub struct S { a: Vec<u8>, b: u8 }",
        &[
            Some("#[derive(Clone)] pub struct S { a: Vec<u8>, b: u8 }"),
            None,
            None,
        ],
    );
}

#[test]
fn an_item_with_a_word_more_or_less_is_made() {
    // Without the word `full`
    assert_places(
        "(pub struct $n:ident full { $($f:tt)* }) => { pub struct $n { $($f)* } }",
        "pub struct S full { a: u8 }",
        &[None],
    );
    // With `pub` in front
    assert_places("($i:item) => { pub $i }", "fn a() {}", &[None]);
    // Without something that stands in front of it and belongs to it
    assert_places(
        "(#[$a:meta] $($r:tt)*) => { $($r)* }",
        "#[pin] struct S;",
        &[None],
    );
    for call in [
        "pub fn a() {}",
        "pub(crate) fn a() {}",
        "/// Doc.\n fn a() {}",
    ] {
        assert_places(
            "(pub fn $($r:tt)*) => { fn $($r)* }; (pub(crate) $($r:tt)*) => { $($r)* }; (#[$a:meta] $($r:tt)*) => { $($r)* }",
            call,
            &[None],
        );
    }
    // After something that does not
    assert_places(
        "($a:ident, $($r:tt)*) => { $($r)* }",
        "name, fn a() {}",
        &[Some("fn a() {}")],
    );
    // In another order
    assert_places(
        "($a:ident $b:ident) => { struct $b { $a: u8 } }",
        "a B",
        &[None],
    );
}

/// The docs and `#[repr(C)]` are part of the item, so an edit gets them too.
#[test]
fn attributes_of_the_call_count_and_those_of_the_macro_do_not() {
    let call = "/// Docs.\n #[repr(C)] pub struct S;";
    for made in [
        "$(#[$a])* #[derive(Clone)] pub struct $n;",
        "#[derive(Clone)] $(#[$a])* pub struct $n;",
        "$(#[$a])* pub struct $n;",
    ] {
        assert_places(
            &format!("($(#[$a:meta])* pub struct $n:ident;) => {{ {made} }}"),
            call,
            &[Some(call)],
        );
    }
    // Part of the attribute is from the call, so `struct S;` alone is not the item.
    assert_places(
        "($a:ident struct $n:ident;) => { #[derive($a)] struct $n; }",
        "Clone struct S;",
        &[None],
    );
}

#[test]
fn each_item_of_an_impl_is_asked_alone() {
    assert_places(
        "($($body:tt)*) => { impl Handle { $($body)* fn made() {} } }",
        "fn a() {} const B: u8 = 1;",
        &[None, Some("fn a() {}"), Some("const B: u8 = 1;"), None],
    );
}

#[test]
fn an_item_of_the_definition_is_made() {
    assert_places(
        "(struct $n:ident;) => { struct $n; struct Other; }",
        "struct Lamp;",
        &[Some("struct Lamp;"), None],
    );
}
