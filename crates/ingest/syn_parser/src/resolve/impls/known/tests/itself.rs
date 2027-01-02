//! What the code of the standard library itself means.

use super::*;
use crate::parser::bodies::UseKind;
use crate::resolve::type_resolution_v2::bodies::{BodyTargetId, LeadTo, resolve_types_and_bodies};

/// Each call in `text`, which stands in the package at `number`, with what it leads to.
fn calls_in(number: usize, text: &str) -> Vec<String> {
    uses_in(number, text, &[UseKind::Call, UseKind::MethodCall])
}

/// The package at `number`, with `text` as its module `ours`, and the record that it has.
fn with_ours(number: usize, text: &str) -> (crate::ParserOutput, Arc<StdRecord>) {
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
    let context = graph.crate_context.as_ref().expect("a package");
    let record = context.used.std.as_ref().expect("its record");
    let record = record.record.clone();
    (output, record)
}

fn uses_in(number: usize, text: &str, kinds: &[UseKind]) -> Vec<String> {
    let (output, _) = with_ours(number, text);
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
        "pub mod fmt { pub(crate) mod rt { pub struct Argument; impl Argument { pub fn new_display() {} } } }
        pub fn go() { ::core::ours::fmt::rt::Argument::new_display(); }",
    );
    let expected = "::core::ours::fmt::rt::Argument::new_display: One std::ours::fmt::rt::Argument::new_display";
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
    // An item of the code itself has the name that `std` gives it.
    for (number, package) in [(0, "std"), (PACKAGES.len() - 1, "core")] {
        let calls = calls_in(number, text);
        let path = "fmt::rt::Argument::new_display";
        let expected = [
            format!("::core::{path}: One {package}::{path}"),
            "show: One std::fmt::rt::Argument::show".to_string(),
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

/// A module of `hashbrown` and one of `core` are opened by a glob import in `std`. Where the first can have a `Lamp` of `rayon`,
/// which is in no record, the record does not say that the one of the second is meant. A macro call that is not expanded would
/// do the same, but with one a package of `std` is refused.
#[test]
fn a_type_is_open_in_the_record_if_another_path_can_have_it() {
    let open = |first: &str| {
        let more = [
            format!("pub mod first {{ {first} }}"),
            "pub mod second { pub struct Lamp; }".to_string(),
            "pub mod ours { use hashbrown::first::*; use core::second::*; pub fn go(x: Lamp) {} }"
                .to_string(),
        ];
        let all = PACKAGES.map(|(name, text)| match name {
            "hashbrown" => (name, format!("{text}\n{}", more[0])),
            "core" => (name, format!("{text}\n{}", more[1])),
            "std" => (name, format!("{text}\n{}", more[2])),
            _ => (name, text.to_string()),
        });
        let (_folder, source) = small(&all.each_ref().map(|(name, text)| (*name, &text[..])));
        let record = record_of(&source);
        let open = record
            .open()
            .iter()
            .filter(|(what, _)| what.contains("Lamp"));
        open.map(|(what, _)| what.clone()).collect::<Vec<_>>()
    };
    for first in [
        "",
        "pub struct Other;",
        "pub use core::second::*;",
        "pub use rayon::Other;",
    ] {
        assert_eq!(open(first), [""; 0], "{first}");
    }
    let (named, by_glob) = ("type core::second::Lamp", "name Lamp (glob?)");
    for (first, why) in [
        ("pub use rayon::Lamp;", named),
        (
            "pub mod inner { pub use rayon::Lamp; } pub use self::inner::*;",
            named,
        ),
        ("pub use rayon::*;", by_glob),
        (
            "pub mod inner { pub use rayon::*; } pub use self::inner::*;",
            by_glob,
        ),
        ("pub use rayon::*; pub use core::second::*;", by_glob),
    ] {
        assert_eq!(open(first), [why], "{first}");
    }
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

/// What each function in `text` runs, and why there can be more.
fn steps_in(text: &str) -> Vec<String> {
    steps_of(PACKAGES.len() - 1, text)
}

fn steps_of(number: usize, text: &str) -> Vec<String> {
    let (output, record) = with_ours(number, text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let (_, code) = resolve_types_and_bodies(graph, &output.module_trees).expect("the code");
    let lines = code.bodies.iter().filter_map(|body| {
        let node = graph.find_node_unique(body.owner.into()).expect("a node");
        let name = node.name().strip_prefix("go_")?;
        let steps = body.std_runs.as_ref().expect("code of `std` has them");
        let mut runs: Vec<_> = steps.runs.iter().map(|run| record.text_of(run)).collect();
        runs.sort();
        runs.dedup();
        runs.extend(steps.gaps.iter().map(|gap| format!("? {gap}")));
        Some(format!("{name}: {}", runs.join(", ")))
    });
    lines.collect()
}

#[test]
fn a_step_is_the_function_that_runs() {
    let steps = steps_in(
        "use crate::vec::Vec; use crate::boxed::Box;
        pub trait Lit { fn lit(&self) -> u8; fn twice(&self) -> u8 { self.lit() } }
        pub struct Lamp; pub struct Bulb;
        impl Lit for Lamp { fn lit(&self) -> u8 { 1 } }
        impl Lit for Bulb { fn lit(&self) -> u8 { 1 } fn twice(&self) -> u8 { 2 } }
        impl Drop for Lamp { fn drop(&mut self) {} }
        impl crate::ops::Deref for Bulb { type Target = Lamp; fn deref(&self) -> &Lamp { loop {} } }
        pub fn all<T: Lit>(of: T) -> u8 { of.twice() }
        impl Bulb { fn own(&self) {} }
        pub fn go_path() { all(Bulb); }
        pub fn go_own(x: &Bulb) { x.own(); }
        pub fn go_method(x: &Bulb) { x.lit(); }
        pub fn go_default(x: &Lamp) { x.twice(); }
        pub fn go_deref(x: &Bulb) -> &Lamp { x }
        pub fn go_param<T: Lit>(x: &T) { x.lit(); }
        pub fn go_handed<T: Lit>(x: T) { all(x); }
        pub fn go_object(x: &dyn Lit) { x.lit(); }
        pub fn go_pointer(x: fn()) { x(); }
        pub fn go_closure() { let f = |x: &Bulb| x.own(); f(&Bulb); }
        pub fn go_drop(x: Lamp) {}
        pub fn go_drop_param<T>(x: T) {}
        pub struct Shelf<T: ?Sized>(*const T);
        impl<T: ?Sized> Drop for Shelf<T> { fn drop(&mut self) {} }
        pub fn go_drop_object(x: Shelf<dyn Lit>) {}
        pub fn go_value() -> fn(&Bulb) { Bulb::own }
        pub fn go_asked(x: impl FnOnce(u8) -> u8) { x(1); }
        #[rustc_intrinsic] pub fn compiler();
        pub fn go_compiler() { compiler(); }
        impl Lit for usize { fn lit(&self) -> u8 { 1 } }
        impl Lit for i8 { fn lit(&self) -> u8 { 1 } }
        #[repr(i8)] pub enum Kind { A = -1, B }
        pub fn go_metadata(x: <[u8] as crate::ptr::Pointee>::Metadata) { x.lit(); }
        pub fn go_discriminant(x: <Kind as crate::marker::DiscriminantKind>::Discriminant) { x.lit(); }
        pub trait Thin = crate::ptr::Pointee<Metadata = ()> + crate::marker::PointeeSized;
        pub fn thin<T: ?Sized + Thin>(x: *const T) {}
        pub fn go_thin(x: *const u8) { thin(x); }
        pub fn go_of_trait(x: &Bulb) { Lit::lit(x); }
        pub fn go_of_self(x: u8) { Kind::some(x); }
        pub trait Make { fn some(x: u8) -> Self; }
        impl Make for Kind { fn some(x: u8) -> Self { Self::A } }
        impl Make for i8 { fn some(x: u8) -> Self { 1 } }
        pub fn go_given(x: u8) -> i8 { let made = Make::some(x); made }
        pub enum Empty {}
        pub enum Perhaps<T> { One(T), None }
        impl<T> crate::ops::Try for Perhaps<T> {
            type Output = T;
            type Residual = Perhaps<Empty>;
            fn from_output(output: T) -> Self { Self::One(output) }
            fn branch(self) -> crate::ops::ControlFlow<Perhaps<Empty>, T> { loop {} }
        }
        impl<T> crate::ops::FromResidual<Perhaps<Empty>> for Perhaps<T> {
            fn from_residual(residual: Perhaps<Empty>) -> Self { Self::None }
        }
        pub fn go_try(x: Perhaps<u8>) -> Perhaps<i8> { x?; Perhaps::None }
        pub fn go_range() { 1..=2u8; }
        pub struct Count;
        impl crate::iter::Iterator for Count { type Item = u8; fn next(&mut self) -> Option<u8> { loop {} } }
        pub fn go_each(x: Count) { for y in x {} }
        pub fn apply<F: FnOnce(&Bulb)>(f: F) { f(&Bulb); }
        pub fn go_inner() { fn inner(x: &Bulb) { x.own(); } apply(inner); }
        pub trait Take<T> { fn take(&self, x: T) {} }
        impl Take<u8> for Bulb { fn take(&self, x: u8) {} }
        impl Take<i8> for Bulb { fn take(&self, x: i8) {} }
        pub fn go_with_args(x: &Bulb) { Take::<u8>::take(x, 1); }
        impl crate::cmp::PartialEq<str> for str { fn eq(&self, other: &str) -> bool { loop {} } }
        pub fn go_of_std(x: &str) { crate::cmp::PartialEq::<str>::eq(x, x); }
        pub fn go_text(x: &str) { match x { \"a\" => {} _ => {} } }
        pub mod far {
            fn near() {}
            pub(crate) macro reach() { near() }
        }
        pub fn go_macro() { far::reach!(); }",
    );
    let expected = [
        "path: <std::ours::Bulb as ours::Lit>::*, std::ours::all",
        "own: <std::ours::Bulb>::own",
        "method: <std::ours::Bulb as ours::Lit>::lit",
        "default: <std::ours::Lamp as ours::Lit>::*, ours::Lit::twice",
        "deref: <std::ours::Bulb as ops::Deref>::deref",
        "param: ",
        "handed: std::ours::all",
        "object: ours::Lit behind dyn std::ours::Lit",
        "pointer: ops::FnOnce behind fn()",
        "closure: <std::ours::Bulb>::own",
        "drop: <std::ours::Lamp as ops::Drop>::drop",
        "drop_param: ",
        "drop_object: <std::ours::Shelf<T> as ops::Drop>::drop, ops::Drop behind dyn std::ours::Lit",
        "value: <std::ours::Bulb>::own",
        "asked: ",
        "compiler: std::ours::compiler",
        "metadata: <usize as ours::Lit>::lit",
        "discriminant: <i8 as ours::Lit>::lit",
        "thin: <Any as ours::Thin>::*, std::ours::thin",
        "of_trait: <std::ours::Bulb as ours::Lit>::lit",
        "of_self: <std::ours::Kind as ours::Make>::some",
        "given: <i8 as ours::Make>::some",
        "try: <std::ours::Perhaps<T> as ops::FromResidual<std::ours::Perhaps<std::ours::Empty>>>::from_residual, <std::ours::Perhaps<T> as ops::Try>::branch",
        "range: <std::ops::RangeInclusive<Idx>>::new",
        "each: <I as iter::IntoIterator>::into_iter, <std::ours::Count as iter::Iterator>::next",
        "inner: std::ours::apply, std::ours::{fn go_inner}::inner",
        "with_args: <std::ours::Bulb as ours::Take<u8>>::take",
        "of_std: <str as cmp::PartialEq<str>>::eq",
        "text: <str as cmp::PartialEq<str>>::eq",
        "macro: std::ours::far::near",
    ];
    assert_eq!(steps, expected);
}

/// rustc takes the most special impl once the types are known.
#[test]
fn a_step_is_each_impl_that_can_be_the_most_special_one() {
    let steps = steps_in(
        "pub trait Spec { fn spec(self); }
        impl<T> Spec for T { default fn spec(self) {} }
        impl Spec for u8 { fn spec(self) {} }
        pub fn go_any<T>(x: T) { x.spec(); }
        pub fn go_one(x: u16) { x.spec(); }",
    );
    let any = "any: <T as ours::Spec>::spec, <u8 as ours::Spec>::spec";
    assert_eq!(steps, [any, "one: <T as ours::Spec>::spec"]);
}

/// `assert_unsafe_precondition!`, `const_eval_select!` and `const_panic!` of `core`, with functions in the code that they make.
#[test]
fn a_macro_of_core_leads_to_what_is_private_there() {
    let steps = steps_of(
        0,
        r#"
        pub(crate) const fn allowed() -> bool { true }
        pub fn fail() {}
        macro_rules! check {
            ($kind:ident, ($($name:ident:$ty:ty = $arg:expr),*$(,)?) => $e:expr $(,)?) => {{
                const fn inner($($name:$ty),*) { if !$e { ::core::ours::fail(); } }
                if ::core::ours::$kind() { inner($($arg,)*); }
            }};
        }
        pub fn go_check(x: u8) { check!(allowed, (y: u8 = x) => y == 1) }
        pub macro select {
            (@capture$([$($binders:tt)*])? { $($arg:ident : $ty:ty = $val:expr),* $(,)? } $( -> $ret:ty )? :
                if const $(#[$a:meta])* $compiletime:block else $(#[$b:meta])* $runtime:block) => {{
                #[inline] $(#[$b])* fn runtime$(<$($binders)*>)?($($arg: $ty),*) $( -> $ret )? { $runtime }
                #[inline] $(#[$a])* const fn compiletime$(<$($binders)*>)?($($arg: $ty),*) $( -> $ret )? { $(let _ = $arg;)* $compiletime }
                select(($($val,)*), compiletime, runtime)
            }},
            (@capture$([$($binders:tt)*])? { $($arg:ident : $ty:ty),* $(,)? } $( -> $ret:ty )? :
                if const $(#[$a:meta])* $compiletime:block else $(#[$b:meta])* $runtime:block) => {
                $crate::ours::select!(@capture$([$($binders)*])? { $($arg : $ty = $arg),* } $(-> $ret)? :
                    if const $(#[$a])* $compiletime else $(#[$b])* $runtime)
            },
        }
        #[rustc_intrinsic] pub const fn select<A: crate::marker::Tuple, F, G, R>(args: A, a: F, b: G) -> R
            where F: FnOnce<A, Output = R>, G: FnOnce<A, Output = R>;
        pub fn go_select(x: u8) -> bool { select!(@capture { x: u8 } -> bool: if const { fail(); true } else { allowed() }) }
        pub macro stop {
            ($a:literal, $b:literal, $($arg:ident : $ty:ty = $val:expr),* $(,)?) => {{
                const fn do_stop($($arg: $ty),*) -> ! {
                    $crate::ours::select!(@capture { $($arg: $ty = $arg),* } -> !: if const { loop { fail() } } else { loop { allowed(); } })
                }
                do_stop($($val),*)
            }},
        }
        pub fn go_stop(x: u8) { stop!("a", "{y:?}", y: u8 = x) }
        "#,
    );
    let expected = [
        "check: core::ours::allowed, core::ours::fail",
        "select: core::ours::allowed, core::ours::fail, core::ours::select",
        "stop: core::ours::allowed, core::ours::fail, core::ours::select",
    ];
    assert_eq!(steps, expected);
}
