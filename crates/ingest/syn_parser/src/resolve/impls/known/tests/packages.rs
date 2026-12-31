//! What code sees of the packages that it depends on.

use std::path::Path;

use super::{super::PackageRecords, *};
use crate::parser::{KnownPackages, Unrecorded};

const BASE: &str = "
    pub struct Lamp;
    pub struct Wire;
    pub trait Glow { fn glow(&self) -> u8 { 1 } }
    impl Glow for Lamp {}
    impl Glow for u16 {}
    impl Lamp { pub fn wire(&self) -> Wire { Wire } }
    pub mod parts {
        pub struct Bulb;
        pub enum Colour { Red, Blue(u8) }
    }
    mod off;
    mod inner { pub struct Hidden; }
    pub fn hidden() -> inner::Hidden { loop {} }";
const MIDDLE: &str = "
    pub use lights::Lamp as Light;
    pub use lights::parts::*;
    pub use lights::Glow;
    pub use maker::*;
    pub trait Shine { fn shine(&self) -> u32; }
    impl Shine for Light { fn shine(&self) -> u32 { 1 } }
    pub struct Own;
    impl lights::Glow for Own {}
    pub fn bulb() -> Option<Bulb> { None }
    pub fn count(x: u8) -> gone::Count { loop {} }";
const NOISY: &str = "
    pub use gone::*;
    #[macro_export]
    macro_rules! quiet { () => {} }
    absent::make!();
    pub struct Loud;
    impl Loud { #[gone::swap] pub fn own(&self) -> u8 { 1 } }
    #[gone::swap] pub trait Dim: Clone { type Out: Clone; fn dim(&self) -> u8 { 1 } }
    #[gone::swap] pub type Same = Loud;";
/// All that it depends on is known, and that is nothing.
const STILL: &str = "
    mod lost;
    pub struct Calm;";

/// Writes a package that depends on others in the same folder: `name`, or `name = other` for another name in the code.
fn write(folder: &Path, name: &str, uses: &[&str], text: &str) {
    let uses = uses.iter().map(|line| match line.split_once(" = ") {
        Some((name, package)) => {
            format!("{name} = {{ package = \"{package}\", path = \"../{package}\" }}\n")
        }
        None => format!("{line} = {{ path = \"../{line}\" }}\n"),
    });
    let mut uses: String = uses.collect();
    if text != STILL {
        uses += "gone = \"1\"\n";
    }
    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{uses}"
    );
    let root = folder.join(name);
    std::fs::create_dir_all(root.join("src")).expect("a folder");
    std::fs::write(root.join("Cargo.toml"), manifest).expect("a file");
    std::fs::write(root.join("src/lib.rs"), text).expect("a file");
}

/// As [`with_types`], in a package that depends on `base`, `middle`, `noisy` and `still`.
fn with_packages(library: &str, types: &[&str], ask: impl FnOnce(&Impls<'_>, &[Ty])) {
    with_packages_called(["noisy", "still"], library, types, ask);
}

/// `called`: the names of `noisy` and `still`.
fn with_packages_called(
    [noisy, still]: [&str; 2],
    library: &str,
    types: &[&str],
    ask: impl FnOnce(&Impls<'_>, &[Ty]),
) {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    write(folder, "base", &[], BASE);
    let off = "#![cfg(feature = \"off\")] impl crate::Glow for u32 {}";
    std::fs::write(folder.join("base/src/off.rs"), off).expect("a file");
    write(
        folder,
        "maker",
        &[],
        "#[proc_macro_derive(Make)] pub fn make() {}",
    );
    let manifest = folder.join("maker/Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("a file");
    std::fs::write(manifest, text + "[lib]\nproc-macro = true\n").expect("a file");
    write(folder, "middle", &["lights = base", "maker"], MIDDLE);
    write(folder, noisy, &[], NOISY);
    write(folder, still, &[], STILL);
    let asks = types.iter().enumerate();
    let asks = asks.map(|(at, ty)| format!("fn ask{at}(x: {ty}) {{}}\n"));
    let text = format!("{library}\n{}", asks.collect::<String>());
    write(folder, "top", &["base", "middle", noisy, still], &text);
    // Its tests use a package that depends on it.
    write(
        folder,
        "helper",
        &["top"],
        "pub use top::*; pub struct Held; pub trait Show {}",
    );
    let manifest = folder.join("top/Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("a file");
    let more = "[dev-dependencies]\nhelper = { path = \"../helper\" }\n";
    std::fs::write(manifest, text + more).expect("a file");

    let mut output = try_run_phases_and_merge(&folder.join("top")).expect("a package");
    let graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    let context = graph.crate_context.as_ref().expect("a context");
    let packages = KnownPackages::in_home(folder.join("cargo"));
    let std = StdRecord(SMALL.0.clone());
    let mut records = PackageRecords::new(&packages, context, Some(std));
    let known = records.known_to(&graph).expect("records");
    for missing in records.missing() {
        assert_eq!(&missing.name, "gone");
        assert_eq!(missing.why, Unrecorded::NotOnDisk);
    }
    let made: Vec<_> = records.counts().map(|(name, ..)| name).collect();
    assert_eq!(made.len(), 7, "{made:?}");

    let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let impls = member.impls_with(&[], &known).expect("impls").remove(0);
    let types = (0..types.len()).map(|at| {
        let mut nodes = graph.functions().iter();
        let node = nodes.find(|node| node.name == format!("ask{at}"));
        let node = node.expect("the question");
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = node.parameters[0].type_id;
        impls.type_at(&site, ty).expect("a type")
    });
    let types: Vec<_> = types.collect();
    ask(&impls, &types);
}

#[test]
fn a_type_is_the_same_by_each_name() {
    let types = [
        "base::Lamp",
        "middle::Light",
        "middle::Bulb",
        "middle::Colour",
        "Bulb",
        "noisy::Loud",
        "gone::Thing",
        "noisy::Thing",
        "u8",
    ];
    with_packages("use middle::*;", &types, |impls, types| {
        let found: Vec<_> = types.iter().map(|ty| impls.text(ty)).collect();
        let expected = [
            "base::Lamp",
            "base::Lamp",
            "base::parts::Bulb",
            "base::parts::Colour",
            "base::parts::Bulb",
            "noisy::Loud",
            "gone::Thing",
            "noisy::Thing",
            // `middle` has no `u8` of its own.
            "u8",
        ];
        assert_eq!(found, expected);
        assert_eq!(types[0], types[1]);
        // It can come from `gone`, so nobody knows it.
        assert!(matches!(types[7], Ty::Outside { .. }));
    });
}

#[test]
fn an_impl_counts_wherever_it_is() {
    let library = "
        pub struct Mine;
        impl middle::Glow for Mine {}
        fn both() where base::Lamp: middle::Shine {}
        fn other() where middle::Own: base::Glow {}
        fn mine() where Mine: base::Glow {}
        fn number() where u16: middle::Glow {}
        fn none() where middle::Own: middle::Shine {}
        fn no_number() where u8: middle::Glow {}
        fn off() where u32: middle::Glow {}
        fn noisy() where noisy::Loud: base::Glow {}
        fn unread() where base::Lamp: gone::Blink {}";
    with_packages(library, &[], |impls, _| {
        let holds = |name: &str| {
            let own = impls.functions.values().find(|node| node.name == name);
            let site = impls.site(CodeOwner::Function(own.expect("a function").id));
            let site = site.expect("a site");
            let goals = site.known();
            impls.hold(&[], goals).expect("an answer")
        };
        for name in ["both", "other", "mine", "number"] {
            assert_eq!(holds(name), Ok(true), "{name}");
        }
        for name in ["none", "no_number", "off"] {
            assert_eq!(holds(name), Ok(false), "{name}");
        }
        let because = |name: &str| {
            let doubts = holds(name).expect_err(name);
            let doubts = doubts.iter().map(|doubt| impls.reason(doubt));
            doubts.collect::<Vec<_>>()
        };
        assert_eq!(because("noisy"), ["macro call absent::make! in noisy"]);
        assert_eq!(because("unread"), ["trait gone::Blink"]);
    });
}

/// Whether what the function `name` asks for holds, or why nobody knows.
fn answer_of(impls: &Impls<'_>, name: &str) -> Result<bool, String> {
    let own = impls.functions.values().find(|node| node.name == name);
    let site = impls.site(CodeOwner::Function(own.expect("a function").id));
    let site = site.expect("a site");
    let answer = impls.hold(&[], site.known()).expect("an answer");
    answer.map_err(|doubts| {
        let reasons = doubts.iter().map(|doubt| impls.reason(doubt));
        reasons.collect::<Vec<_>>().join(", ")
    })
}

/// An impl can be in the package of the type only if that depends on the package of the trait. The numbers of the packages
/// follow their names, and say nothing of that.
#[test]
fn what_a_package_can_name_does_not_follow_its_name() {
    for [noisy, still] in [["noisy", "still"], ["a_noisy", "a_still"]] {
        let library = format!(
            "
            fn below() where {noisy}::Loud: base::Glow {{}}
            fn none() where {still}::Calm: base::Glow {{}}
            fn of_std() where {still}::Calm: Clone {{}}"
        );
        with_packages_called([noisy, still], &library, &[], |impls, _| {
            let answers = ["below", "none", "of_std"].map(|name| answer_of(impls, name));
            let below = Err(format!("macro call absent::make! in {noisy}"));
            let of_std = Err(format!("item mod lost ; that is not read in {still}"));
            assert_eq!(answers, [below, Ok(false), of_std]);
        });
    }
}

/// `mod lost;` without a file can hold any impl and any name.
#[test]
fn a_file_that_is_not_read_can_hold_anything() {
    let code = "
        use lost::*;
        struct Cup;
        trait Own {}
        fn own() where Cup: Own {}
        fn std() where Cup: Clone {}";
    let unread = || Err("item that is not read: mod lost ;".to_string());
    for (line, expected) in [
        ("mod lost;", unread()),
        ("mod lost { #[cfg(windows)] mod off; }", Ok(false)),
    ] {
        with_packages(&format!("{line}{code}"), &[], |impls, _| {
            for name in ["own", "std"] {
                assert_eq!(answer_of(impls, name), expected, "{name}: {line}");
            }
        });
    }
}

#[test]
fn a_method_of_another_package_is_found() {
    let types = [
        "middle::Light",
        "&base::Lamp",
        "Box<middle::Own>",
        "middle::Own",
        "noisy::Loud",
    ];
    let names = ["glow", "wire", "glow", "shine", "loud"];
    // `Make` is only a macro.
    with_packages(
        "use middle::{Glow, Make, Shine};",
        &types,
        |impls, types| {
            let expected = [
                "u8",
                "base::Wire",
                "u8",
                "nothing",
                "? macro call absent::make! in noisy",
            ];
            assert_eq!(given(impls, types, &names), expected);
        },
    );
}

/// What an item says that an attribute macro gets is open in the record of its package too.
#[test]
fn what_an_attribute_macro_gets_is_open_in_another_package() {
    let types = ["noisy::Same", "noisy::Loud"];
    with_packages("", &types, |impls, types| {
        assert!(matches!(types[0], Ty::Open(_)), "{:?}", types[0]);
        let found = given(impls, &types[1..], &["own"]);
        assert!(found[0].starts_with('?'), "{found:?}");
    });
}

/// rustc takes this, and only inside of the impl.
#[test]
fn the_trait_of_an_impl_is_imported_in_it() {
    let library = "
        mod far { pub trait Far { fn far(&self) -> u8; } }
        impl far::Far for base::Lamp { fn far(&self) -> u8 { 1 } }
        impl far::Far for u8 { fn far(&self) -> u8 { base::Lamp.far() } }";
    with_packages(library, &["base::Lamp"], |impls, types| {
        assert_eq!(given(impls, types, &["far"]), ["nothing"]);
        let nodes = impls.links.impl_nodes.values();
        let mut sites = nodes.flat_map(|node| &node.methods).map(|node| {
            let site = impls.site(CodeOwner::Method(node.id));
            site.expect("a site")
        });
        let site = sites.find(|site| impls.self_type(site) == Some(&Ty::Builtin("u8")));
        let found = impls.method(&site.expect("an impl"), &types[0], "far", &[]);
        let Answer::All(found) = found.expect("an answer") else {
            panic!("the method is not found");
        };
        assert!(found.meant().is_some());
    });
}

/// The unit tests of `top` are in another build of it than the one that `helper` has. So `helper::Mine` is not `Mine`, and
/// `helper` has no impl for either. For its other tests see `own_library.rs`.
#[test]
fn a_package_below_its_own_unit_tests_has_other_types() {
    let library = "
        pub struct Mine;
        pub trait Far { fn far(&self) -> u8; }
        impl Far for Mine { fn far(&self) -> u8 { 1 } }";
    with_packages(library, &["Mine", "helper::Mine"], |impls, types| {
        assert_eq!(given(impls, types, &["far", "far"]), ["u8", "nothing"]);
    });
    let library = "pub trait Far {} pub struct Mine; fn held() where helper::Held: Far {} fn shown() where Mine: helper::Show {} fn other() where helper::Held: base::Glow {}";
    with_packages(library, &[], |impls, _| {
        for name in ["held", "shown", "other"] {
            assert_eq!(answer_of(impls, name), Ok(false), "{name}");
        }
    });
}
