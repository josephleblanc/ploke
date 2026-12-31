//! A package whose tests use another one that depends on it. Cargo builds the library once for the tests in files of their own,
//! examples and programs, so what comes back is what the graph has. The unit tests are in another build of the library, and
//! there the two are different types: rustc 1.101 takes each program here, and refuses the last one (E0308).

use ploke_core::Answer;
use syn_parser::{
    KnownPackages,
    parser::{bodies::UseKind, graph::GraphAccess, nodes::AnyNodeId},
    resolve::{
        impls::PackageRecords,
        type_resolution_v2::bodies::{BodyCause, LeadTo, resolve_with},
    },
    try_run_phases_and_merge,
};

use super::dependency_macros::write_files;

const LIBRARY: &str = "
    pub struct Cup;
    impl Cup {
        /// Cup::new
        pub fn new() -> Cup { Cup }
        /// Cup::take
        pub fn take(&self) -> u8 { 1 }
    }
    pub trait Far {
        /// Far::far
        fn far(&self) -> u8 { 1 }
    }
    impl Far for Cup {}
    pub struct Held<T>(pub T);
    impl<T> Held<T> {
        /// Held::inner
        pub fn inner(&self) -> &T { &self.0 }
    }
    pub enum Mode { On(Cup), Off }
    /// make
    pub fn make() -> Cup { Cup }";

/// Depends on the library.
const NEAR: &str = "
    pub use app::{Cup as Mug, Far, Mode, make};
    pub fn cup() -> app::Cup { app::Cup }
    pub fn held() -> Option<app::Held<app::Cup>> { None }
    pub struct Bowl;
    impl app::Far for Bowl {}
    pub trait Lit { fn lit(&self) -> u8 { 1 } }
    impl Lit for app::Cup {}
    impl<T> Lit for app::Held<T> {}
    pub fn far_of(x: impl app::Far) -> u8 { x.far() }";

/// Depends on `near`, and not on the library by itself.
const NEXT: &str = "
    pub fn cup() -> near::Mug { near::cup() }
    pub struct Dish;
    impl near::Far for Dish {}";

/// The calls in the function `ask` of `code`, which stands in the file `place` of the package `app`: the docs of what it
/// runs, a path for what is in another package, or why it is open.
fn calls(place: &str, code: &str) -> Vec<String> {
    let folder = tempfile::tempdir().expect("a folder");
    let library = match place {
        "src/lib.rs" => format!("{LIBRARY}\n#[cfg(test)] mod tests {{ use super::*; {code} }}"),
        _ => LIBRARY.to_string(),
    };
    let app = "app 2024\n[dev-dependencies]\nnear = { path = \"../near\" }\nnext = { path = \"../next\" }\n";
    let near = "near 2024\n[dependencies]\napp = { path = \"../app\" }\n";
    let next = "next 2024\n[dependencies]\nnear = { path = \"../near\" }\n";
    let mut files = vec![
        ("app/Cargo.toml", app),
        ("app/src/lib.rs", &library),
        ("near/Cargo.toml", near),
        ("near/src/lib.rs", NEAR),
        ("next/Cargo.toml", next),
        ("next/src/lib.rs", NEXT),
    ];
    let place = format!("app/{place}");
    if place != "app/src/lib.rs" {
        files.push((&place, code));
    }
    write_files(folder.path(), &files);
    let mut output = try_run_phases_and_merge(&folder.path().join("app")).expect("a package");
    let graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    let context = graph.crate_context.as_ref().expect("a manifest");
    let packages = KnownPackages::default();
    let mut records = PackageRecords::new(&packages, context, None);
    let known = records.known_to(&graph).expect("records");
    assert_eq!(records.missing().count(), 0);
    let bodies = resolve_with(&graph, &trees, Some(&known))
        .expect("bodies")
        .1;

    let functions = graph.functions().iter();
    let mut docs: Vec<_> = functions
        .map(|node| (AnyNodeId::from(node.id), &node.docstring))
        .collect();
    let of_impls = graph.impls().iter().flat_map(|node| &node.methods);
    let of_traits = graph.traits().iter().flat_map(|node| &node.methods);
    docs.extend(
        of_impls
            .chain(of_traits)
            .map(|node| (node.id.into(), &node.docstring)),
    );
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = AnyNodeId::from(ask.expect("`ask`").id);
    let mut bodies = bodies.bodies.iter();
    let body = bodies.find(|body| AnyNodeId::from(body.owner) == ask);
    let uses = body.expect("a body").uses.iter();
    let uses = uses.filter(|one| matches!(one.kind, UseKind::Call | UseKind::MethodCall));
    let says = uses.map(|one| match &one.leads {
        Answer::All(found) => match &found[..] {
            [lead] => match &lead.to {
                LeadTo::Item(id) => {
                    let own = docs.iter().find(|(own, _)| *own == AnyNodeId::from(*id));
                    let own = own.and_then(|(_, text)| text.as_deref());
                    own.unwrap_or("a struct").trim().to_string()
                }
                LeadTo::Outside(path) => path.join("::"),
                other => format!("{other:?}"),
            },
            other => format!("{} things", other.len()),
        },
        Answer::AtLeast(some) => match some.gaps().first() {
            Some(BodyCause::NoType(gap)) => format!("? {}", gap.label()),
            other => format!("? {other:?}"),
        },
    });
    says.collect()
}

const SAME: &str = "fn ask(is: bool) {
    let cup = if is { near::cup() } else { Cup::new() };
    cup.take();
    let far = if is { next::cup() } else { cup };
    far.take();
    far.far();
}";

#[test]
fn beside_the_library_it_is_the_same_type() {
    let expected = [
        "near::cup",
        "Cup::new",
        "Cup::take",
        "next::cup",
        "Cup::take",
        "Far::far",
    ];
    let code = format!("use app::{{Cup, Far}}; {SAME}");
    assert_eq!(calls("tests/it.rs", &code), expected);
    let main = format!("{code} fn main() {{}}");
    for place in ["examples/shown.rs", "benches/fast.rs"] {
        assert_eq!(calls(place, &main), expected, "{place}");
    }
}

#[test]
fn what_is_in_other_types_is_the_same_too() {
    let code = "fn ask() {
        if let Some(held) = near::held() { held.inner().take(); }
        if let near::Mode::On(cup) = near::Mode::Off { cup.take(); }
        near::Mug::new().take();
        near::make().take();
    }";
    let expected = [
        "near::held",
        "Held::inner",
        "Cup::take",
        "Cup::take",
        "Cup::new",
        "Cup::take",
        // The path is looked up when both packages are stored, as for any function.
        "near::make",
        "Cup::take",
    ];
    assert_eq!(calls("tests/it.rs", code), expected);
}

// A trait of the library for a type of the other package, and the other way round.
#[test]
fn the_other_package_has_impls_for_the_library() {
    let code = "use app::Far; use near::Lit; fn ask() {
        near::Bowl.far();
        next::Dish.far();
        app::Cup.lit();
        app::Held(1).lit();
        near::far_of(app::Cup);
        near::far_of(near::Bowl);
    }";
    let expected = [
        "Far::far",
        "Far::far",
        "near::Lit::lit",
        "a struct",
        "near::Lit::lit",
        "near::far_of",
        "near::far_of",
    ];
    assert_eq!(calls("tests/it.rs", code), expected);
    // By the name that the other package has for the trait.
    let code = "use near::Far; fn ask() { near::Bowl.far(); app::Cup.far(); }";
    assert_eq!(calls("tests/it.rs", code), ["Far::far", "Far::far"]);
}

#[test]
fn in_the_unit_tests_it_is_another_type() {
    let code =
        "fn ask() { near::cup().take(); Cup::new().take(); near::Bowl.far(); near::cup().far(); }";
    let expected = ["near::cup", "app::Cup::take", "Cup::new", "Cup::take"];
    let found = calls("src/lib.rs", code);
    assert_eq!(found[..4], expected);
    // rustc: no method `far` for `Bowl` and `near::Mug`, as `Far` of this build is another trait.
    for call in &found[4..] {
        assert_ne!(call, "Far::far");
    }
    // rustc: `if` and `else` have incompatible types. So the code does not compile, and nothing is said about its types.
    let apart = "? types that contradict each other";
    let expected = ["near::cup", "Cup::new", apart, "next::cup", apart, apart];
    assert_eq!(calls("src/lib.rs", SAME), expected);
}
