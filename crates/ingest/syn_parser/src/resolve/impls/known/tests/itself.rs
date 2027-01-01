//! What the code of the standard library itself means.

use super::*;
use crate::parser::bodies::UseKind;
use crate::resolve::type_resolution_v2::bodies::{BodyTargetId, LeadTo, resolve_types_and_bodies};

/// Each call in `text`, which stands in the package at `number`, with what it leads to.
fn calls_in(number: usize, text: &str) -> Vec<String> {
    uses_in(number, text, &[UseKind::Call, UseKind::MethodCall])
}

fn uses_in(number: usize, text: &str, kinds: &[UseKind]) -> Vec<String> {
    let (_, all) = PACKAGES[number];
    let all = format!("{all}\npub mod ours {{ {text} }}");
    let mut texts = PACKAGES;
    texts[number].1 = &all;
    let (_folder, source) = small(&texts);
    let names = source.packages().expect("the manifest of `std`");
    let packages = names.into_iter().map(|name| {
        let package = source.read(name);
        package.unwrap_or_else(|error| panic!("{error}")).output
    });
    let mut packages: Vec<_> = packages.collect();
    let version = StdVersion {
        release: "1.101.0".into(),
        commit: "abc".into(),
        target: "x".into(),
    };
    StdRecord::add_to_itself(&version, &mut packages).expect("a record");
    let output = packages.swap_remove(number);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let (_, code) = resolve_types_and_bodies(graph, &output.module_trees).expect("the code");
    let uses = code.bodies.iter().flat_map(|body| &body.uses);
    let calls = uses.filter(|one| kinds.contains(&one.kind));
    let lines = calls.map(|one| {
        let Answer::All(leads) = &one.leads else {
            return format!("{}: {:?}", one.path.join("::"), one.leads);
        };
        let to = leads.iter().map(|lead| match &lead.to {
            LeadTo::Outside(path) => format!("{:?} {}", lead.how, path.join("::")),
            LeadTo::Item(BodyTargetId::Variant(_)) => "a variant".to_string(),
            to => format!("{to:?}"),
        });
        format!(
            "{}: {}",
            one.path.join("::"),
            to.collect::<Vec<_>>().join(", ")
        )
    });
    lines.collect()
}

#[test]
fn an_item_all_is_one_type_in_its_own_code() {
    let calls = calls_in(
        PACKAGES.len() - 1,
        "use core::pin::pin;
        pub trait Twice { fn twice(&self) -> u8; }
        impl Twice for u8 { fn twice(&self) -> u8 { *self } }
        struct Bulb { watt: u8 }
        pub struct Lamp<T> { bulb: Bulb, more: T }
        impl<T> Lamp<T> {
            fn bulb(&self) -> &Bulb { &self.bulb }
            pub fn glow(&self) -> u8 { self.bulb().watt.twice() }
            pub fn most(&self) -> u8 where T: Twice { self.more.twice() }
        }
        pub enum Shade { Dark(u8) }
        type Other = Shade;
        impl Shade { pub fn new() -> Self { Self::Dark(1) } pub fn old() -> Other { Other::Dark(1) } }
        pub fn first(all: crate::vec::Vec<Shade>) { drop(crate::option::Option::Some(Shade::new())); }",
    );
    let expected = [
        "bulb: One std::ours::Lamp::bulb",
        "twice: One std::ours::Twice::twice",
        "twice: AnyImpl std::ours::Twice::twice",
        "Self::Dark: a variant",
        "Other::Dark: a variant",
        "drop: One std::prelude::v1::drop",
        "crate::option::Option::Some: One core::option::Option::Some",
        "Shade::new: One std::ours::Shade::new",
    ];
    assert_eq!(calls, expected);
}

#[test]
fn core_names_itself() {
    let calls = calls_in(
        0,
        "pub mod fmt { mod rt { pub struct Argument; impl Argument { pub fn new_display() {} } } }
        pub fn go() { ::core::ours::fmt::rt::Argument::new_display(); }",
    );
    let expected = "::core::ours::fmt::rt::Argument::new_display: One core::ours::fmt::rt::Argument::new_display";
    assert_eq!(calls.last().map(String::as_str), Some(expected));
}

#[test]
fn the_question_mark_of_a_parameter_asks_the_trait() {
    let text = "use crate::ops::Try;
        pub fn twice<R: Try<Output = u8>>(one: R, more: R) -> R { let a = one?; R::from_output(a.max(more?)) }";
    let found = uses_in(0, text, &[UseKind::Operator]);
    assert_eq!(
        found[found.len() - 2..],
        [": AnyImpl std::ops::Try::branch, AnyImpl std::ops::FromResidual::from_residual"; 2]
    );
}

#[test]
fn all_of_std_sees_what_a_format_is_made_of() {
    let text = "pub fn go() { ::core::fmt::rt::Argument::new_display(&1u8).show(); }";
    for number in [0, PACKAGES.len() - 1] {
        let calls = calls_in(number, text);
        let expected = [
            "::core::fmt::rt::Argument::new_display: One core::fmt::rt::Argument::new_display",
            "show: One std::fmt::rt::Argument::show",
        ];
        assert_eq!(calls[calls.len() - 2..], expected);
    }
}

#[test]
fn a_parameter_has_the_constants_of_its_trait() {
    let text = "pub trait Props: Sized { const MOST: usize = 1; }
        impl<T> Props for T {}
        pub fn first<T>(x: usize) -> usize { let all = [T::MOST, <T as Props>::MOST]; all[x].count_ones_of() }
        trait Ones { fn count_ones_of(self) -> usize; }
        impl Ones for usize { fn count_ones_of(self) -> usize { self } }";
    let calls = calls_in(PACKAGES.len() - 1, text);
    assert_eq!(
        calls.last().map(String::as_str),
        Some("count_ones_of: One std::ours::Ones::count_ones_of")
    );
}

/// What stays open in `std` is a closed list, and none of it gives a type a method.
#[test]
fn a_derive_that_only_the_compiler_has_hides_no_method() {
    let calls = calls_in(
        0,
        "#[rustc_builtin_macro]
        pub macro ConstParamTy($item:item) {}
        #[derive(ConstParamTy)]
        pub enum Order { Relaxed }
        pub trait Search { fn search(&mut self) -> u8; }
        pub trait Pattern { type Searcher: Search; fn start(self) -> Self::Searcher; }
        impl Search for u8 { fn search(&mut self) -> u8 { *self } }
        impl Pattern for u8 { type Searcher = u8; fn start(self) -> u8 { self } }
        pub fn find<P: Pattern>(of: P) -> u8 { of.start().search() }",
    );
    assert_eq!(
        calls,
        [
            "iter: One std::primitive::slice::iter",
            "start: AnyImpl std::ours::Pattern::start",
            "search: AnyImpl std::ours::Search::search",
        ]
    );
}
