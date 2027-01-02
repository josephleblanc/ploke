//! Which impls of a package apply to a type, and whether a type has a trait. rustc is asked the same.

use std::process::Command;

use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::nodes::{ItemSpan, OrdinaryTypeDefId, TypeDefNode};
use syn_parser::resolve::impls::{
    Applying, Arg, Const, Doubt, Impls, ParamKey, Ty, impls_of_trees,
};
use syn_parser::{GraphAccess, ModuleTree};

pub(super) fn parse(lib: &str) -> (ParsedCodeGraph, Vec<ModuleTree>) {
    parse_files(lib, &[])
}

/// `others`: files beside `lib.rs`.
pub(super) fn parse_files(
    lib: &str,
    others: &[(&str, &str)],
) -> (ParsedCodeGraph, Vec<ModuleTree>) {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest = "[package]\nname = \"impls\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nhttp = \"1\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), lib).expect("source");
    for (name, text) in others {
        std::fs::write(dir.path().join("src").join(name), text).expect("source");
    }
    // Without a known release, no answer is whole.
    std::fs::write(dir.path().join("rust-toolchain"), "1.101.0\n").expect("toolchain");
    let mut output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    (graph, trees)
}

/// The item `name`, also if it is an alias.
pub(super) fn item(graph: &ParsedCodeGraph, name: &str) -> OrdinaryTypeDefId {
    let mut items = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == name => Some(OrdinaryTypeDefId::from(node.id)),
        TypeDefNode::TypeAlias(node) if node.name == name => Some(node.id.into()),
        _ => None,
    });
    items.next().expect("the item")
}

pub(super) fn impls<'a>(graph: &'a ParsedCodeGraph, trees: &'a [ModuleTree]) -> Impls<'a> {
    let mut impls = impls_of_trees(graph, trees).expect("impls");
    impls.remove(0)
}

/// Each impl that applies to the item `name`, as its header and what the answer says about it.
fn impls_of(name: &str, lib: &str) -> Vec<String> {
    let (graph, trees) = parse(lib);
    let impls = impls(&graph, &trees);
    let asked = impls.type_of(item(&graph, name)).expect("type");
    let found = impls.applying_to(&asked).expect("an answer");
    let show = |found: Applying| {
        let mut nodes = graph.impls().iter().filter(|node| node.id == found.imple);
        let ItemSpan::Written { place, .. } = nodes.next().expect("the impl").span else {
            panic!("no macros here");
        };
        let mut text = lib[place.range()]
            .split(" {")
            .next()
            .expect("text")
            .to_string();
        for (_, value) in &found.only_for {
            text += &format!(" | only {}", shown(value));
        }
        text += &" | if".repeat(found.conditions.len());
        text += &" | doubt".repeat(found.doubts.len());
        text
    };
    found.into_iter().map(show).collect()
}

fn shown(value: &Arg) -> String {
    match value {
        Arg::Type(Ty::Builtin(name)) => name.to_string(),
        Arg::Type(Ty::Param(ParamKey::Own(_))) => "a parameter".to_string(),
        Arg::Type(Ty::Assoc(_)) => "an associated type".to_string(),
        Arg::Const(Const::Value(value)) => value.to_string(),
        other => format!("{other:?}"),
    }
}

/// `asked` is the item in the first line, and an impl with `// yes` behind it applies. What the answer has to say more
/// follows in the comment.
#[track_caller]
fn check(name: &str, lib: &str) {
    let expected: Vec<_> = lib
        .lines()
        .filter_map(|line| {
            let (code, says) = line.split_once("// yes")?;
            Some(format!("{}{says}", code.split(" {").next()?))
        })
        .collect();
    assert_eq!(impls_of(name, lib), expected, "{lib}");
}

/// What ploke says of a `Type: Trait`, or why it does not, and what rustc says.
struct Judged {
    answer: Result<bool, Vec<String>>,
    of_rustc: bool,
}

/// Asks ploke and rustc whether each `Type: Trait` of `asked` holds.
#[track_caller]
fn judge(lib: &str, asked: &[&str]) -> Vec<Judged> {
    let mut own = lib.to_string();
    let mut judged = format!("#![allow(warnings)]\n{lib}\n");
    judged += "trait AskNot { const IS: bool = false; }\nimpl<T: ?Sized> AskNot for T {}\n";
    for (at, asked) in asked.iter().enumerate() {
        let (ty, of_trait) = asked.split_once(": ").expect("a type and a trait");
        own += &format!("\npub struct Ask{at} where {asked};");
        judged += &format!(
            "const _: () = {{ struct AskIs<T: ?Sized>(std::marker::PhantomData<T>); impl<T: ?Sized + {of_trait}> AskIs<T> {{ const IS: bool = true; }} \
             assert!(<AskIs<{ty}>>::IS, \"ask {at} is no\"); }};\n"
        );
    }
    let (graph, trees) = parse(&own);
    let impls = impls(&graph, &trees);
    let answers = asked.iter().enumerate().map(|(at, _)| {
        let id = item(&graph, &format!("Ask{at}"));
        let OrdinaryTypeDefId::Struct(id) = id else {
            panic!("not a struct");
        };
        let goals = impls.asked_by(id.into()).expect("bounds");
        let answer = impls.hold(&[], &goals).expect("an answer");
        answer.map_err(|doubts| doubts.iter().map(|doubt| impls.reason(doubt)).collect())
    });
    let answers: Vec<Result<bool, Vec<String>>> = answers.collect();

    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, &judged).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .arg("--out-dir")
        .args([dir.path(), &file])
        .envs(
            judged
                .contains("#![feature")
                .then_some(("RUSTC_BOOTSTRAP", "1")),
        )
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    let count = errors
        .lines()
        .filter(|line| line.starts_with("error["))
        .count();
    let refused = |at: usize| {
        errors.contains(&format!("ask {at} is no\n"))
            || errors.contains(&format!("ask {at} is no'"))
    };
    let no: Vec<_> = (0..asked.len()).filter(|at| refused(*at)).collect();
    assert_eq!(count, no.len(), "rustc has other errors:\n{errors}");

    let judged = answers.into_iter().enumerate().map(|(at, answer)| Judged {
        answer,
        of_rustc: !no.contains(&at),
    });
    judged.collect()
}

/// As [`judge`], and both have to say the same. With `?` in front, ploke must not decide it.
#[track_caller]
fn compare(lib: &str, asked: &[&str]) {
    let plain: Vec<_> = asked
        .iter()
        .map(|ask| ask.trim_start_matches('?'))
        .collect();
    let mut wrong = Vec::new();
    for (asked, Judged { answer, of_rustc }) in asked.iter().zip(judge(lib, &plain)) {
        let is_right = match (&answer, asked.starts_with('?')) {
            (Err(_), is_open) => is_open,
            (Ok(_), true) => false,
            (Ok(holds), false) => *holds == of_rustc,
        };
        if !is_right {
            let rustc = if of_rustc { "yes" } else { "no" };
            wrong.push(format!("{asked}: {answer:?}, rustc {rustc}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The same, where the reason has to be this one. An empty one: ploke has to decide it.
#[track_caller]
pub(super) fn compare_with_reasons(lib: &str, rows: &[(&str, &str)]) {
    let asked: Vec<_> = rows.iter().map(|(asked, _)| *asked).collect();
    let mut wrong = Vec::new();
    for ((asked, why), Judged { answer, of_rustc }) in rows.iter().zip(judge(lib, &asked)) {
        let is_right = match &answer {
            Ok(holds) => why.is_empty() && *holds == of_rustc,
            Err(reasons) => !why.is_empty() && reasons.iter().all(|reason| reason == why),
        };
        if !is_right {
            let rustc = if of_rustc { "yes" } else { "no" };
            wrong.push(format!("{asked}: {answer:?}, rustc {rustc}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn plain_type() {
    check(
        "Lamp",
        "pub struct Lamp; pub struct Desk; pub trait Tr {} pub trait Of<X> {}
mod inner { pub struct Lamp; impl super::Tr for Lamp {} }
pub type Light = Lamp;
impl Lamp {} // yes
impl Tr for Lamp {} // yes
impl Of<u8> for crate::Lamp {} // yes
impl Of<u16> for Light {} // yes
impl Tr for Desk {}
impl Of<Lamp> for Desk {}
impl Tr for &Lamp {}
impl Tr for [Lamp] {}
impl Tr for Vec<Lamp> {}
impl Of<u8> for u8 {}
",
    );
}

#[test]
fn blanket_impls_and_their_conditions() {
    check(
        "Lamp",
        "pub struct Lamp; pub struct Desk; pub trait Tr {} pub trait Of<X> {} pub trait Shine {}
impl Shine for Lamp {} // yes
impl<T> Of<u8> for T {} // yes
impl<T: Shine + ?Sized> Of<u16> for T {} // yes
impl<T> Of<u32> for T where T: Shine, [T; 1]: Tr {} // yes
impl<T> Of<u64> for T where T: Shine + Tr, [T; 1]: Tr {}
impl<T: Of<i8>> Of<i16> for T {}
impl<T: Shine> Tr for &T {}
impl<T> Tr for [T; 1] {}
",
    );
}

/// What is not known of a parameter stays as a condition.
#[test]
fn conditions_on_parameters() {
    check(
        "Lamp",
        "pub struct Lamp<T>(T); pub trait Tr {} pub trait Of<X> {} pub trait Shine {}
impl<T: Shine> Shine for Lamp<T> {} // yes | if
impl<T: Shine> Of<u8> for T {} // yes | if
impl<T> Of<u16> for Lamp<T> where T: Shine, [T; 1]: Shine {}
impl<T: Tr> Of<u32> for T {} // yes | only u8
impl Tr for Lamp<u8> {} // yes | only u8
",
    );
}

#[test]
fn arguments() {
    check(
        "Lamp",
        "pub struct Lamp<T, U = u8, const N: usize = 3>(T, U); pub trait Tr {} pub trait Of<X> {}
impl<A, B, const M: usize> Lamp<A, B, M> {} // yes
impl Tr for Lamp<u8, u16, 1> {} // yes | only u8 | only u16 | only 1
impl<A> Of<u8> for Lamp<A> {} // yes | only u8 | only 3
impl<A, const M: usize> Of<u16> for Lamp<A, A, M> {} // yes | only a parameter
",
    );
    // `Pair<X>` is `Lamp<X, X>`, and no impl for two different types fits it.
    check(
        "Pair",
        "pub struct Lamp<T, U>(T, U); pub trait Of<X> {} pub type Pair<X> = Lamp<X, X>;
impl<A> Of<u8> for Lamp<A, A> {} // yes
impl Of<u16> for Lamp<u8, u16> {}
impl Of<u32> for Lamp<u8, u8> {} // yes | only u8
impl<A> Of<u64> for Lamp<A, Vec<A>> {}
impl<A> Of<i8> for Pair<A> {} // yes
",
    );
}

/// The default of `U` names `T`.
#[test]
fn default_that_names_a_parameter() {
    check(
        "Plain",
        "pub struct Lamp<T, U = Vec<T>>(T, U); pub trait Of<X> {} pub type Plain<X> = Lamp<X>;
impl Of<u8> for Lamp<u8, Vec<u8>> {} // yes | only u8
impl Of<u16> for Lamp<u8, Vec<u16>> {}
impl<T> Of<u32> for Lamp<T> {} // yes
",
    );
}

#[test]
fn doubts() {
    check(
        "Lamp",
        "pub struct Lamp<T>(T); pub trait Of<X> {} 
impl Of<u8> for <std::net::IpAddr as std::str::FromStr>::Err {} // yes | doubt
impl Of<u16> for Lamp<<std::net::IpAddr as std::str::FromStr>::Err> {} // yes | only an associated type
impl Of<u32> for <u8 as std::str::FromStr>::Err {}
impl Of<u64> for Lamp<<Vec<u8> as IntoIterator>::Item> {} // yes | only u8
",
    );
}

const TRAITS: &str =
    "pub struct Lamp; pub struct Desk; pub struct Gen<T>(T); pub struct Num<const N: usize>;
pub trait Shine {} pub trait Of<X = u8> {} pub trait Unit { type Out; } pub trait Bright: Shine {}
";

#[test]
fn written_impls() {
    let lib = format!(
        "{TRAITS}impl Shine for Lamp {{}} impl Shine for u8 {{}} impl Of for Lamp {{}} impl Of<Lamp> for u16 {{}}
impl Shine for Gen<u8> {{}} impl<T> Of<T> for Gen<T> {{}} impl Shine for Num<3> {{}} impl Shine for [Lamp] {{}}
impl Shine for (Lamp, u8) {{}} impl Shine for &Lamp {{}} impl Shine for fn(u8) -> Lamp {{}} impl Shine for *const u8 {{}}"
    );
    compare(
        &lib,
        &[
            "Lamp: Shine",
            "Desk: Shine",
            "u8: Shine",
            "u16: Shine",
            "Lamp: Of",
            "Lamp: Of<u8>",
            "Lamp: Of<u16>",
            "u16: Of<Lamp>",
            "Gen<u8>: Shine",
            "Gen<u16>: Shine",
            "Gen<Lamp>: Of<Lamp>",
            "Gen<Lamp>: Of<Desk>",
            "Num<3>: Shine",
            "Num<{ 3 }>: Shine",
            "Num<4>: Shine",
            "[Lamp]: Shine",
            "[Desk]: Shine",
            "[Lamp; 2]: Shine",
            "(Lamp, u8): Shine",
            "(Lamp, u16): Shine",
            "(Lamp,): Shine",
            "&Lamp: Shine",
            "&mut Lamp: Shine",
            "&&Lamp: Shine",
            "fn(u8) -> Lamp: Shine",
            "fn(u8): Shine",
            "unsafe fn(u8) -> Lamp: Shine",
            "*const u8: Shine",
            "*mut u8: Shine",
        ],
    );
}

#[test]
fn blanket_impls() {
    let lib = format!(
        "{TRAITS}impl Shine for Lamp {{}} impl<T: Shine> Of for T {{}} impl<T: Shine + ?Sized> Shine for &T {{}}
impl<T> Bright for T where T: Shine + Copy {{}} impl<T: Of> Unit for T {{ type Out = [T; 2]; }}
impl<T, U> Of<U> for Gen<T> where T: Unit<Out = [Lamp; 2]>, U: Copy {{}} impl Shine for str {{}} impl Shine for [u8] {{}}
pub trait All {{}} impl<T> All for T {{}} pub trait Any {{}} impl<T: ?Sized> Any for T {{}}"
    );
    compare(
        &lib,
        &[
            "Lamp: Of",
            "Desk: Of",
            "&Lamp: Of",
            "&&Lamp: Of",
            "&Desk: Of",
            "&mut Lamp: Of",
            "Lamp: Bright",
            "&Lamp: Bright",
            "Gen<Lamp>: Of<u8>",
            "Gen<Lamp>: Of<Lamp>",
            "Gen<Desk>: Of<u8>",
            "Gen<&Lamp>: Of<u8>",
            "&str: Of",
            "str: Of",
            "&[u8]: Of",
            "&[u16]: Of",
            "str: All",
            "str: Any",
            "[u8]: All",
            "dyn All: All",
            "dyn Any: Any",
        ],
    );
}

#[test]
fn associated_types() {
    let lib = format!(
        "{TRAITS}impl Unit for Lamp {{ type Out = u8; }} impl Unit for Desk {{ type Out = Lamp; }} impl Shine for u8 {{}}
impl<T: Unit> Of for T where T::Out: Shine {{}} impl<T: Unit<Out = Lamp>> Bright for T where T: Shine {{}}
impl Shine for Desk {{}} impl Shine for <Lamp as Unit>::Out where Lamp: Copy {{}}
impl<T: Unit> Unit for Gen<T> {{ type Out = Gen<T::Out>; }} impl<T: Unit> Shine for Gen<T> where T::Out: Unit {{}}
pub trait Late {{ type A; type B; }} impl<T> Late for T where T: Unit {{ type A = T::Out; type B = <Self as Late>::A; }}
pub trait Last {{}} impl<T: Late<B = u8>> Last for T {{}}"
    );
    // The second impl of `Shine` for `u8` is refused by rustc, so it is not asked with it.
    let lib = lib.replace("impl Shine for <Lamp as Unit>::Out where Lamp: Copy {}", "");
    compare(
        &lib,
        &[
            "Lamp: Of",
            "Desk: Of",
            "Desk: Bright",
            "Lamp: Bright",
            "Gen<Lamp>: Shine",
            "Gen<Desk>: Shine",
            "Gen<Gen<Desk>>: Shine",
            "Lamp: Unit<Out = u8>",
            "Desk: Unit<Out = u8>",
            "<Desk as Unit>::Out: Unit",
            "<Lamp as Unit>::Out: Unit",
            "Lamp: Last",
            "Desk: Last",
        ],
    );
}

/// `I::Item` is that of a bound of `I`, also if the trait of the impl has an `Item`, and `Self::Item` is that of the trait.
#[test]
fn associated_types_with_the_same_name() {
    compare(
        "pub struct Lamp; pub trait Walk { type Item; type Own; } pub trait Turn { type Item; type Own; type Same; }
impl Walk for Lamp { type Item = u8; type Own = u16; }
impl<I: Walk> Turn for I { type Item = I::Item; type Own = u32; type Same = Self::Own; }",
        &[
            "Lamp: Turn<Item = u8>",
            "Lamp: Turn<Item = u16>",
            "Lamp: Turn<Same = u32>",
            "Lamp: Turn<Same = u16>",
        ],
    );
}

/// An impl that asks for itself never applies, and `Send` in a circle holds.
#[test]
fn circles() {
    let lib = "pub struct Node { next: Option2<Node>, all: *const u8 } pub struct Free { next: Option2<Free> }
pub enum Option2<T> { Some(*mut T), None } pub trait Shine {} pub trait Other {} pub struct Lamp;
impl<T: Other> Shine for T {} impl<T: Shine> Other for Gen<T> {} pub struct Gen<T>(T);
impl<T> Other for [T; 1] where [T; 1]: Shine {} unsafe impl<T: Send> Send for Option2<T> {} unsafe impl<T: Sync> Sync for Option2<T> {}";
    compare(
        lib,
        &[
            "Free: Send",
            "Free: Sync",
            "Node: Send",
            "[Lamp; 1]: Shine",
            "[Lamp; 1]: Other",
            "Gen<Lamp>: Shine",
        ],
    );
}

#[test]
fn rules_of_the_language() {
    let lib = "pub struct Lamp; pub struct Raw(*const u8); pub struct Gen<T: ?Sized>(T); pub enum Mode { A(Raw), B }
#[derive(Clone, Copy)] pub struct Small(u8); #[derive(Clone)] pub struct Of<T>(T); pub trait Tr {}
pub struct Sure(*const u8); unsafe impl Send for Sure {} pub struct Fixed(u8); unsafe impl<T> Send for Half<T> {}
pub struct Half<T>(T, *const u8); pub trait Up: Send {} pub struct Pinned(std::marker::PhantomPinned);
pub struct Shown(*const u8, u8); impl std::ops::Neg for Shown { type Output = u8; fn neg(self) -> u8 { 1 } }
unsafe impl Sync for Shown {}";
    compare(
        lib,
        &[
            "Lamp: Send",
            "Raw: Send",
            "Raw: Unpin",
            "Mode: Sync",
            "Gen<Raw>: Send",
            "Gen<Lamp>: Send",
            "&Lamp: Send",
            "Shown: Send",
            "Shown: Sync",
            "Shown: Unpin",
            "Shown: Clone",
            "&Raw: Send",
            "&mut Raw: Send",
            "&mut Lamp: Send",
            "(Lamp, Raw): Send",
            "[Raw; 2]: Send",
            "Sure: Send",
            "Sure: Sync",
            "Half<Raw>: Send",
            "Half<Raw>: Sync",
            "dyn Tr: Send",
            "dyn Tr + Send: Send",
            "dyn Up: Send",
            "dyn Up: Sync",
            "fn(Raw): Send",
            "u8: Sized",
            "str: Sized",
            "[u8]: Sized",
            "dyn Tr: Sized",
            "&str: Sized",
            "Gen<str>: Sized",
            "Gen<u8>: Sized",
            "(u8, u8): Copy",
            "(u8, Lamp): Copy",
            "Small: Copy",
            "Small: Clone",
            "Of<Small>: Clone",
            "Of<Lamp>: Clone",
            "Of<Small>: Copy",
            "Lamp: Clone",
            "&Lamp: Copy",
            "&mut Lamp: Copy",
            "&mut Lamp: Clone",
            "[Small; 4]: Copy",
            "[Lamp; 4]: Clone",
            "[Small]: Clone",
            "str: Clone",
            "fn(Lamp): Copy",
            "*const Lamp: Copy",
            "fn(u8) -> u16: Fn(u8) -> u16",
            "fn(u8) -> u16: Fn(u8) -> u8",
            "fn(u8) -> u16: FnOnce(u8) -> u16",
            "fn(u8) -> u16: Fn(u16) -> u16",
            "unsafe fn(u8): Fn(u8)",
            "&fn(u8): Fn(u8)",
            "Pinned: Unpin",
        ],
    );
}

#[test]
fn trait_objects() {
    let lib = format!(
        "{TRAITS}pub trait More<T>: Of<T> {{}} pub trait Kind: Unit<Out = u8> {{}}
impl<T: ?Sized + Shine> Of<u16> for T {{}} impl<T: ?Sized + Unit<Out = u8>> Of<i8> for T {{}} impl Of<i16> for dyn Bright {{}}"
    );
    compare(
        &lib,
        &[
            "dyn Shine: Shine",
            "dyn Bright: Shine",
            "dyn Shine: Bright",
            "dyn Bright: Of<u16>",
            "dyn Of<u8>: Of<u8>",
            "dyn Of<u8>: Of<i32>",
            "dyn More<i32>: Of<i32>",
            "dyn Unit<Out = u8>: Of<i8>",
            "dyn Unit<Out = u16>: Of<i8>",
            "dyn Kind: Of<i8>",
            "dyn Bright: Of<i16>",
            "dyn Bright + Send: Of<i16>",
            "dyn Shine: Of<i16>",
        ],
    );
}

/// `http` is another package. It can have an impl of `PartialEq` for `str` and its type, but nobody has one of `Fn`.
#[test]
fn types_of_other_packages() {
    let lib = "use http::Request; pub struct Lamp;
pub struct A0 where str: PartialEq<Request<u8>>; pub struct A1 where &'static str: Fn(Request<u8>); pub struct A2 where Lamp: Fn(Request<u8>);
pub struct A3 where fn(Request<u8>) -> u8: Fn(Request<u8>) -> u8; pub struct A4 where Request<u8>: Clone;";
    let (graph, trees) = parse(lib);
    let impls = impls(&graph, &trees);
    let expected = [None, Some(false), Some(false), Some(true), None];
    for (at, expected) in expected.into_iter().enumerate() {
        let OrdinaryTypeDefId::Struct(id) = item(&graph, &format!("A{at}")) else {
            panic!("a struct");
        };
        let goals = impls.asked_by(id.into()).expect("a question");
        let answer = impls.hold(&[], &goals).expect("an answer");
        assert_eq!(answer.ok(), expected, "A{at}");
    }
}

/// `lazy_static` has `pub use core::ops::Deref as __Deref`, and writes `impl lazy_static::__Deref for Lamp`. A trait of
/// another package can also have one of `std` above it. The items of an impl show which traits it cannot be of.
#[test]
fn traits_of_std_by_the_name_of_another_package() {
    let lib = "pub struct Lamp; pub struct Desk; pub struct Bare;
impl other::Follow for Lamp { type Target = u8; fn deref(&self) -> &u8 { &1 } }
impl other::Shape for Desk { fn area(&self) {} }
impl other::Mark for Bare {}

pub struct A0 where Lamp: std::ops::Deref; pub struct A1 where Lamp: Clone; pub struct A2 where Desk: std::ops::Deref;
pub struct A3 where Bare: std::ops::Deref; pub struct A4 where Bare: Eq; pub struct A5 where Desk: Clone;
pub struct A6<T: other::Shape>(T) where T: Clone; pub struct A7 where dyn other::Shape: std::fmt::Debug;";
    let (graph, trees) = parse(lib);
    let impls = impls(&graph, &trees);
    let no = Some(false);
    let expected = [None, no, no, no, None, no, None, None];
    for (at, expected) in expected.into_iter().enumerate() {
        let OrdinaryTypeDefId::Struct(id) = item(&graph, &format!("A{at}")) else {
            panic!("a struct");
        };
        let goals = impls.asked_by(id.into()).expect("a question");
        let (asked, known) = goals.split_last().expect("a goal");
        let asked = std::slice::from_ref(asked);
        let answer = impls.hold(known, asked).expect("an answer");
        assert_eq!(answer.ok(), expected, "A{at}");
    }
}

/// `other` can have `pub use std::marker::Send as Mark`, and only the build script decides what `Either` is. Then the fields do
/// not say whether a type is `Send`. An impl of `Send` needs `unsafe`, and is only allowed for an own type.
#[test]
fn an_impl_that_may_be_of_an_auto_trait_leaves_it_open() {
    let lib = "pub struct Raw(*const u8); pub struct Lamp; pub struct Pin(std::marker::PhantomPinned); pub struct Has(Raw);
unsafe impl other::Mark for Raw {} impl other::Mark for Lamp {} impl other::Mark for Pin {}
pub struct A0 where Raw: Send; pub struct A1 where Lamp: Send; pub struct A2 where Pin: Unpin; pub struct A3 where Pin: Send;
pub struct A4 where Has: Sync; pub struct A5 where Raw: Unpin; pub struct A6 where *const u8: Send;";
    let no = Some(false);
    let yes = Some(true);
    // `serde` is a package that this one depends on, and nobody knows what `other` is.
    for lib in [lib.to_string(), lib.replace("other::", "serde::")] {
        open_or(&lib, &[None, yes, None, yes, None, yes, no]);
    }
    let lib = "pub struct Raw(*const u8); pub struct Lamp; #[cfg(by_script)] pub type Either = Raw;
#[cfg(not(by_script))] pub type Either = Lamp; unsafe impl Send for Either {}
pub struct A0 where Raw: Send; pub struct A1 where Raw: Sync; pub struct A2 where *const u8: Send; pub struct A3 where u8: Send;";
    open_or(lib, &[None, no, no, yes]);
    // Nightly Rust: an impl that says no never has `unsafe`.
    let lib = "pub struct Raw(*const u8); pub struct Lamp; pub struct Desk; #[cfg(by_script)] pub type Either = Raw;
#[cfg(not(by_script))] pub type Either = Lamp; impl !Send for Either {} impl !other::Mark for Desk {}
pub struct A0 where Lamp: Send; pub struct A1 where Lamp: Sync; pub struct A2 where Desk: Sync; pub struct A3 where Vec<u8>: Send;";
    open_or(lib, &[None, yes, None, yes]);
}

/// In another build, the name in the header can be that of another type of this package. What the build script switched off is
/// not in the graph, so nobody knows which. It is none from elsewhere: only a type of the own package can have the impl (E0117).
#[test]
fn an_impl_for_a_name_that_another_own_type_can_have_leaves_that_open() {
    let no = Some(false);
    let lib = "pub mod a { pub struct Plain(*const u8); }
#[cfg(by_script)] pub use a::Plain as Raw;
#[cfg(not(by_script))] pub struct Raw(*const u8);
unsafe impl Send for Raw {} impl Clone for Raw { fn clone(&self) -> Self { loop {} } }
pub struct A0 where a::Plain: Send; pub struct A1 where a::Plain: Clone; pub struct A2 where Raw: Send; pub struct A3 where Raw: Clone;
pub struct A4 where a::Plain: Copy; pub struct A5 where a::Plain: Sync; pub struct A6 where *const u8: Send;
pub struct A7 where std::rc::Rc<u8>: Send;";
    for other in ["use a::Plain as Raw", "use a::*", "type Raw = a::Plain"] {
        let lib = lib.replace("use a::Plain as Raw", other);
        open_or(&lib, &[None, None, None, None, no, no, no, no]);
    }
}

/// Asks what `A0`, `A1` and so on ask for. `None`: ploke must not decide it. The build script of the package never ran.
#[track_caller]
fn open_or(lib: &str, expected: &[Option<bool>]) {
    let output = super::body_names::parse_with("2021", lib, |folder| {
        super::body_names::pin("1.101.0")(folder);
        std::fs::write(folder.join("build.rs"), "fn main() {}").expect("file");
    });
    let graph = output.merged_graph.as_ref().expect("a graph");
    let impls = impls(graph, &output.module_trees);
    for (at, expected) in expected.iter().enumerate() {
        let OrdinaryTypeDefId::Struct(id) = item(graph, &format!("A{at}")) else {
            panic!("a struct");
        };
        let goals = impls.asked_by(id.into()).expect("a question");
        let answer = impls.hold(&[], &goals).expect("an answer");
        assert_eq!(answer.ok(), *expected, "A{at}");
    }
}

/// A thread of a test has 2 MB of stack, and so has one of tokio.
#[test]
fn long_ways_come_to_an_end() {
    let nested = |depth: usize| format!("{}Lamp{}", "Gen<".repeat(depth), ">".repeat(depth));
    let lib = "pub struct Lamp; pub struct Gen<T>(T); pub trait Shine { type Out; } impl Shine for Lamp { type Out = u8; }
impl<T: Shine> Shine for Gen<T> { type Out = T::Out; } pub trait Other {} impl<T: Shine<Out = u8>> Other for T {}";
    let (near, far) = (nested(12), nested(60));
    let asked = [
        format!("{near}: Shine"),
        format!("{near}: Other"),
        format!("{near}: Send"),
        format!("{far}: Shine"),
        format!("{far}: Other"),
        format!("{far}: Send"),
    ];
    let asked: Vec<_> = asked.iter().map(String::as_str).collect();
    compare(lib, &asked);
}

/// `I::Item` is the one of `Walk`, and a line about `First<I::Item>` says nothing of `I`. Reading it to find that out asked for
/// `I::Item` again, until the whole package was refused (`serde_core`).
#[test]
fn a_line_about_an_alias_is_no_line_about_its_argument() {
    let lib = "pub struct Lamp; pub struct Desk; pub struct Gen<T>(T); pub struct Two<A, B>(A, B); pub trait Shine {} impl Shine for Lamp {}
pub trait Pair { type A; type B; } impl<A, B> Pair for Two<A, B> { type A = A; type B = B; }
pub type First<T> = <T as Pair>::A; pub type Second<T> = <T as Pair>::B; pub type Same<T> = T; pub type Both<T, U> = Two<T, U>;
pub trait Walk { type Item; } impl<T> Walk for Gen<T> { type Item = T; }
pub trait Less<T> {} impl<T, U> Less<T> for U {}
pub trait One {} impl<I> One for I where I: Walk, I::Item: Pair, First<I::Item>: Shine {}
pub trait Many {} impl<I> Many for I where First<I::Item>: Shine, Second<I::Item>: Shine, Both<I::Item, I::Item>: Less<I::Item>,
Two<I::Item, I::Item>: Less<Same<I::Item>>, Same<I::Item>: Less<Both<I::Item, I::Item>>, I: Walk, I::Item: Pair {}
pub trait Put {} impl<I: Less<u8> + Walk> Put for I where I: Less<I::Item>, Same<I>: Less<Same<I::Item>>, I::Item: Shine {}";
    compare(
        lib,
        &[
            "Gen<Two<Lamp, Desk>>: One",
            "Gen<Two<Desk, Lamp>>: One",
            "Gen<Lamp>: One",
            "Gen<Two<Lamp, Lamp>>: Many",
            "Gen<Two<Lamp, Desk>>: Many",
            "Gen<Lamp>: Put",
            "Gen<Desk>: Put",
            "Lamp: Put",
        ],
    );
}

/// The same without an alias of our own: nothing stopped the search (`digest`).
#[test]
fn many_lines_about_one_associated_type() {
    let lib = "pub struct Lamp; pub struct Desk; pub struct Gen<T>(T); pub struct Two<A, B>(A, B); pub trait Shine {} impl Shine for Lamp {}
pub trait Walk { type Item; } impl<T> Walk for Gen<T> { type Item = T; } impl<A: Shine, B> Shine for Two<A, B> {} pub trait Of {}
impl<I> Of for I where Two<I::Item, I::Item>: Shine, Two<I::Item, Two<I::Item, I::Item>>: Shine, Gen<I::Item>: Walk, I: Walk {}";
    compare(lib, &["Gen<Lamp>: Of", "Gen<Desk>: Of", "Lamp: Of"]);
}

/// How many bounds there are says nothing of a circle.
#[test]
fn many_bounds() {
    let count = 40;
    let mut lib = "pub struct Lamp; pub struct Desk; pub type Same<T> = T; pub trait Unit<T> { type Out; } pub trait Shine {}
impl Shine for Lamp {} impl<T, U> Unit<U> for T { type Out = T; } pub trait Last: Unit<Same<u8>> {} impl Last for Lamp {} impl Last for Desk {}\n"
        .to_string();
    let names: Vec<_> = (0..count).map(|at| format!("T{at}")).collect();
    for (at, name) in names.iter().enumerate() {
        let above = names.get(at + 1).map_or("Last", String::as_str);
        lib += &format!(
            "pub trait {name}: {above} {{}} impl {name} for Lamp {{}} impl {name} for Desk {{}}\n"
        );
    }
    lib += "pub trait Of {} impl<X: T0> Of for X where <X as Unit<u8>>::Out: Shine {}\n";
    lib += &format!(
        "pub trait All {{}} impl<X> All for X where X: {} + Unit<Same<u8>>, X: Shine {{}}",
        names.join(" + ")
    );
    compare(&lib, &["Lamp: Of", "Desk: Of", "Lamp: All", "Desk: All"]);

    lib += "pub struct Kept<X: T0>(X);";
    let (graph, trees) = parse(&lib);
    let OrdinaryTypeDefId::Struct(id) = item(&graph, "Kept") else {
        panic!("not a struct");
    };
    let bounds = impls(&graph, &trees).bounds_in(id.into()).expect("bounds");
    // `T0` to `T39`, `Last`, `Unit`, and `Sized`.
    assert_eq!(bounds.len(), count + 3);
}

/// Each `S0` asks for `S1` of a type that is not known yet, that for `S2`, and so on. Each step asked twice, so that 30 of them
/// were a thousand million questions.
#[test]
fn long_ways_with_an_open_type() {
    let count = 30;
    let mut lib = "pub struct Lamp; pub struct Desk; pub struct Gen<T>(T); pub trait Shine {} impl Shine for Lamp {}
pub trait Walk { type Item; } impl<T> Walk for Gen<T> { type Item = T; } pub trait Of {}
impl<T, U> Of for T where G0<U>: S0, T: Walk<Item = U> {}\n"
        .to_string();
    for at in 0..count {
        let next = at + 1;
        lib += &format!(
            "pub struct G{at}<T>(T); pub trait S{at} {{}} impl<T> S{at} for G{at}<T> where G{next}<T>: S{next} {{}}\n"
        );
    }
    lib += &format!(
        "pub struct G{count}<T>(T); pub trait S{count} {{}} impl<T: Shine> S{count} for G{count}<T> {{}}"
    );
    compare(&lib, &["Gen<Lamp>: Of", "Gen<Desk>: Of", "G0<Lamp>: S0"]);
}

/// Inside of the question about `Node`, `Link` is `Send` as long as `Node` is. That is no answer to keep: `Node` is not.
#[test]
fn what_holds_in_a_circle_is_not_kept() {
    let lib = "pub struct Node { next: Box<Link>, raw: *const u8 } pub struct Link { back: Option<Box<Node>> } pub struct Lamp;
pub struct NodeOf<T> { next: Box<LinkOf<T>>, own: T, raw: *const u8 } pub struct LinkOf<T> { back: Option<Box<NodeOf<T>>> }
pub trait Walk { type Item; } pub trait Num { type Out; } pub struct Gen<T, N>(T, N); pub struct One<T>(T);
impl<T, N> Walk for Gen<T, N> { type Item = T; } impl<T, N> Num for Gen<T, N> { type Out = N; } pub trait Pick<N> {}
impl<T> Pick<u8> for One<T> where NodeOf<T>: Send {} impl<T> Pick<u16> for One<T> where LinkOf<T>: Send {} impl<T> Pick<u32> for One<T> {}
pub trait Of {} impl<X, T, N> Of for X where One<T>: Pick<N>, X: Walk<Item = T> + Num<Out = N> {}";
    compare(
        lib,
        &[
            "Node: Send",
            "Link: Send",
            "NodeOf<Lamp>: Send",
            "LinkOf<Lamp>: Send",
            "LinkOf<u8>: Sync",
            "NodeOf<u8>: Sync",
            "Gen<Lamp, u8>: Of",
            "Gen<Lamp, u16>: Of",
            "Gen<Lamp, u32>: Of",
        ],
    );
}

/// `Node` is in `Link`, which is fine for `Send` alone. By the other way there is `Own` in between, and then it does not hold.
/// But if the field with `Link` comes first, rustc has that answer already as long as it looks at `Node`, and takes it.
#[test]
fn a_circle_depends_on_what_is_between() {
    let lib = "pub struct Node { next: Box<Link>, other: Part<Of<Link>> } pub struct Link { back: Option<Box<Node>> }
pub struct Part<T>(*const T); unsafe impl<T: Own> Send for Part<T> {} pub struct Of<T>(T); pub trait Own {} impl<T: Send> Own for Of<T> {}
pub struct Free { next: Box<Back> } pub struct Back { back: Option<Box<Free>> } pub struct Late { free: Free, other: Part<Of<Back>> }
pub struct First { other: Part<Of<Then>>, next: Box<Then> } pub struct Then { back: Option<Box<First>> }";
    compare(
        lib,
        &[
            "Node: Send",
            "Link: Send",
            "Free: Send",
            "Late: Send",
            "First: Send",
            "Then: Send",
        ],
    );
}

/// There are more questions than one question may lead to. That is no "no".
#[test]
fn the_limit_leaves_it_open() {
    let depth = |count: usize| format!("{}Zero{}", "Next<".repeat(count), ">".repeat(count));
    let lib =
        "pub struct Zero; pub struct Next<N>(N); pub trait Deep<N> {} impl<T> Deep<Zero> for T {}
impl<T, N> Deep<Next<N>> for T where (T, u8): Deep<N>, (T, u16): Deep<N>, (T, u32): Deep<N> {}";
    let asked = [
        format!("u8: Deep<{}>", depth(4)),
        format!("?u8: Deep<{}>", depth(9)),
    ];
    let asked: Vec<_> = asked.iter().map(String::as_str).collect();
    compare(lib, &asked);
}

/// What an item asks of its parameters is a part of each question in it: the same one has another answer elsewhere.
#[test]
fn promises_count_only_where_they_are_made() {
    let lib = "pub struct Lamp; pub struct Desk; pub struct Gen<T>(T); pub trait Shine {} pub trait Walk { type Item; }
impl Walk for Desk { type Item = Lamp; } pub trait Of {} impl<T: Walk<Item = U>, U> Of for T where Gen<U>: Shine {} pub trait Two {}
impl<T: Shine> Shine for Gen<T> {} impl<T: Of> Two for T {}
pub struct With<T>(T) where Lamp: Shine, Gen<T>: Shine; pub struct Without<T>(T); pub struct Ask(u8) where Desk: Two;";
    let (graph, trees) = parse(lib);
    let id = |name: &str| match item(&graph, name) {
        OrdinaryTypeDefId::Struct(id) => id.into(),
        _ => panic!("not a struct"),
    };
    // The two orders, each with what is kept from nothing.
    for order in [["With", "Without"], ["Without", "With"]] {
        let impls = impls(&graph, &trees);
        let goals = impls.asked_by(id("Ask")).expect("bounds");
        for name in order {
            let known = impls.bounds_in(id(name)).expect("bounds");
            let answer = impls.hold(&known, &goals).expect("an answer");
            assert_eq!(answer.ok(), Some(name == "With"), "{name} of {order:?}");
        }
    }
}

/// Cut down from `ndarray`. `S` stays unknown, and got another name each time that the goal was asked: once 20,000 times, with a
/// chain of names that filled the stack.
#[test]
fn another_name_for_an_unknown_is_no_news() {
    let lib = "pub struct Lamp; pub struct Desk; pub struct Own<T>(T); pub struct Base<S, D>(S, D); pub trait Data { type Elem; }
impl<A> Data for Own<A> { type Elem = A; } pub trait Dim {} impl Dim for Lamp {} pub trait Shine {} pub trait Walk { type Item; }
impl<A, S, D> Shine for Base<S, D> where S: Data<Elem = A>, D: Dim, A: Default {} impl<T> Walk for Vec<T> { type Item = T; }
pub trait Of {} impl<T, A> Of for T where Base<Own<A>, Lamp>: Shine, T: Walk<Item = A> {}
impl<A, D> Base<Own<A>, D> { pub fn new() -> Self { todo!() } } pub fn ask() { let _: Base<Own<u8>, Lamp> = Base::<Own<_>, Lamp>::default(); }
impl<A, S, D> Default for Base<S, D> where S: Data<Elem = A>, D: Dim, A: Default { fn default() -> Self { todo!() } }";
    compare(
        lib,
        &[
            "Vec<u8>: Of",
            "Vec<Desk>: Of",
            "Base<Own<u8>, Lamp>: Default",
        ],
    );
    let (graph, trees) = parse(lib);
    let site =
        syn_parser::resolve::type_resolution_v2::bodies::resolve_types_and_bodies(&graph, &trees);
    site.expect("the names in the code");
}

/// Each step asks about a larger type, once by one and once twice as large. rustc refuses both (E0275), so there is no right
/// answer, but it has to end, also with 2 MB of stack.
#[test]
fn types_that_grow_without_an_end() {
    let lib = "pub struct Lamp; pub struct Desk; pub struct Gen<T>(T); pub struct Both<T>(T); pub struct Open<T>(T);
pub trait Shine {} impl<T> Shine for Gen<T> where Gen<Gen<T>>: Shine {} impl<T> Shine for Both<T> where Both<(T, T)>: Shine {}
impl<T> Shine for Open<Gen<T>> where Open<T>: Shine {} pub trait Walk { type Item; } impl<T> Walk for Vec<T> { type Item = T; }
pub trait Of {} impl<T, A> Of for T where Open<A>: Shine, T: Walk<Item = A> {}
pub struct Ask0 where Gen<Lamp>: Shine; pub struct Ask1 where Both<Lamp>: Shine; pub struct Ask2 where Vec<Lamp>: Of;";
    let (graph, trees) = parse(lib);
    let impls = impls(&graph, &trees);
    for (at, expected) in [
        Err(vec![Doubt::TooDeep]),
        Err(vec![Doubt::TooDeep]),
        Ok(false),
    ]
    .into_iter()
    .enumerate()
    {
        let OrdinaryTypeDefId::Struct(id) = item(&graph, &format!("Ask{at}")) else {
            panic!("not a struct");
        };
        let goals = impls.asked_by(id.into()).expect("bounds");
        assert_eq!(
            impls.hold(&[], &goals).expect("an answer"),
            expected,
            "{at}"
        );
    }
}

/// Why `Unit` is not known is kept for all questions. The unknowns of the question that found it mean nothing in the next one.
#[test]
fn a_kept_reason_has_no_unknowns_of_another_question() {
    let lib = "pub trait Shine {} pub trait Shape { type Unit; }
impl<I, T> Shape for I where I: http::Give<Item = T>, T: Shine { type Unit = T; }
pub struct Ask where <http::Uri as Shape>::Unit: Shine;";
    let (graph, trees) = parse(lib);
    let impls = impls(&graph, &trees);
    let OrdinaryTypeDefId::Struct(id) = item(&graph, "Ask") else {
        panic!("not a struct");
    };
    let goals = impls.asked_by(id.into()).expect("bounds");
    let first = impls.hold(&[], &goals).expect("an answer");
    assert!(first.is_err(), "{first:?}");
    assert_eq!(impls.hold(&[], &goals).expect("an answer"), first);
}

/// `impl !Tr for Lamp` is no way to have the trait, whatever it asks, and an impl for other arguments still counts.
#[test]
fn negative_impls() {
    let lib = "#![feature(negative_impls)]
pub trait Tr {} pub struct Lamp; pub struct Raw; pub struct Gen<T>(T); pub struct Few<T>(T);
impl !Tr for Lamp {} impl<T: Copy> !Tr for Gen<T> {} impl Tr for Few<u8> {} impl !Tr for Few<u16> {}
impl !Send for Lamp {}";
    compare(
        lib,
        &[
            "Lamp: Tr",
            "Raw: Tr",
            "Gen<u8>: Tr",
            "Gen<Raw>: Tr",
            "Few<u8>: Tr",
            "Few<u16>: Tr",
            "Few<u32>: Tr",
            "Lamp: Send",
            "Gen<Lamp>: Send",
            "Raw: Send",
            "[u8]: Iterator",
            "Box<[u8]>: Iterator",
        ],
    );
}
