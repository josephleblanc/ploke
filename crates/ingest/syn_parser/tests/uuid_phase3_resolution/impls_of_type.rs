//! Which impls of a package apply to a type, against what rustc accepts.

use syn_parser::GraphAccess;
use syn_parser::parser::nodes::{ItemSpan, OrdinaryTypeDefId, TypeDefNode};
use syn_parser::resolve::impls::{Applying, Arg, Const, PackageImpls, Ty};
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

/// Each impl that applies to the item `name`, as its header and what the answer says about it.
fn impls_of(name: &str, lib: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest = "[package]\nname = \"impls\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), lib).expect("source");
    let mut output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let reports = resolve_types_of_trees(&graph, &trees).expect("types resolve");
    let impls = PackageImpls::new(&graph, &reports[0], |_| true).expect("impls");

    let mut items = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == name => Some(OrdinaryTypeDefId::from(node.id)),
        TypeDefNode::TypeAlias(node) if node.name == name => Some(node.id.into()),
        _ => None,
    });
    let asked = impls
        .type_of(items.next().expect("the item"))
        .expect("type");
    let found = impls.applying_to(&asked);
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
        Arg::Type(Ty::Builtin(name)) => name.clone(),
        Arg::Type(Ty::Param(_)) => "a parameter".to_string(),
        Arg::Type(Ty::Open(_)) => "?".to_string(),
        Arg::Const(Const::Written(text)) => text.clone(),
        other => format!("{other:?}"),
    }
}

/// `asked` is the item in the first line, and an impl with `// yes` behind it applies. What the answer has to say more
/// follows in the comment.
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
        "pub struct Lamp; pub trait Tr {} pub trait Of<X> {} pub trait Shine {}
impl<T> Of<u8> for T {} // yes
impl<T: Shine + ?Sized> Of<u16> for T {} // yes | if
impl<T> Of<u32> for T where T: Shine + Tr, Vec<T>: Tr {} // yes | if | if | if
impl<T: Shine> Tr for &T {}
impl<T> Tr for Vec<T> {}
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
        "pub struct Lamp<T>(T); pub trait Of<X> {} pub trait Shape { type Unit; }
impl Of<u8> for <u8 as Shape>::Unit {} // yes | doubt
impl Of<u16> for Lamp<<u8 as Shape>::Unit> {} // yes | only ?
",
    );
}
