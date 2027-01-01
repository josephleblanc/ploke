//! What code sees of the packages that it depends on.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use itertools::Itertools;

use super::{super::PackageRecords, *};
use crate::{
    parser::{KnownPackages, Unrecorded, bodies::UseKind},
    resolve::{
        impls::{Method, TraitRef, handed::Running, take_codes},
        module_tree::ModuleTree,
        type_resolution_v2::bodies::{BodyTargetId, How, Lead, LeadTo, resolve_types_and_bodies},
    },
};

const BASE: &str = "
    pub struct Lamp;
    pub struct Wire;
    pub trait Glow { fn glow(&self) -> u8 { 1 } }
    impl Glow for Lamp {}
    impl Glow for u16 {}
    impl Lamp { pub fn wire(&self) -> Wire { Wire } }
    impl Clone for Wire { fn clone(&self) -> Self { Wire } }
    impl Copy for Wire {}
    pub mod parts {
        pub struct Bulb;
        pub enum Colour { Red, Blue(u8) }
    }
    mod off;
    mod inner { pub struct Hidden; }
    pub fn hidden() -> inner::Hidden { loop {} }
    pub trait Give<T> { fn give(self) -> u8; }
    impl Give<u8> for &Lamp { fn give(self) -> u8 { 1 } }
    pub trait Make<T> { fn make(&self) -> T; }
    impl Make<u8> for Lamp { fn make(&self) -> u8 { 1 } }
    impl Make<u8> for Wire { fn make(&self) -> u8 { 1 } }
    pub struct Dark;
    pub struct Dusk;
    pub struct Raw(*const u8);
    const _: () = { impl Glow for Dusk {} };
    pub fn go() {
        mod hidden {
            use crate::{Dark, Glow};
            impl Glow for Dark {}
            impl Dark { pub fn wire(&self) -> u8 { 1 } }
            // No macro is called on a part of an item, so this makes nothing.
            struct Own { #[gone::part] a: u8 }
            impl Glow for Own {}
        }
    }";
/// Nothing but a body is not read.
const MURKY: &str = "pub struct Mist; pub fn go() { gone::make!(); }";
const ASIDE: &str = "
    pub struct Pier;
    impl base::Give<Pier> for base::Lamp { fn give(self) -> u8 { 1 } }
    impl base::Make<Pier> for base::Lamp { fn make(&self) -> Pier { Pier } }
    impl Drop for Pier { fn drop(&mut self) {} }";
/// Its impl names no type or trait of others alone, so only its own type says that it can be here.
const ABOVE: &str = "
    pub struct Fog;
    pub fn go() {
        mod hidden {
            use crate::Fog;
            impl base::Give<Fog> for base::Lamp { fn give(self) -> u8 { 1 } }
            impl base::Make<Fog> for base::Wire { fn make(&self) -> Fog { Fog } }
        }
    }";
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
    pub mod front { pub use lights::*; struct Lamp; use lights::parts::Bulb as Wire; }
    pub mod again { pub use super::front::*; }
    pub mod value { pub use lights::*; fn Lamp() {} }
    pub mod twice { pub use super::front::*; pub use lights::*; }
    pub mod torn { pub use super::front::*; pub use gone::*; }
    pub mod dark { pub use lights::*; trait Glow {} }
    pub mod dim { pub use lights::*; pub trait Glow {} }
    pub mod named { pub use lights::*; fn Glow() {} }
    pub fn count(x: u8) -> gone::Count { loop {} }";
const NOISY: &str = "
    pub use gone::*;
    #[macro_export]
    macro_rules! quiet { () => {} }
    absent::make!();
    pub struct Loud(*const u8);
    impl Loud { #[gone::swap] pub fn own(&self) -> u8 { 1 } }
    pub enum Ring { Raw(*const u8), None }
    pub union Bulk { raw: *const u8, at: usize }
    pub type Plain = Loud;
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

/// A package with this text that depends on all of these, read with `record` in place of that of the standard library.
/// `noisy` and `still`: the names of these two.
fn parsed_with_packages(
    ([noisy, still], record): ([&str; 2], &Arc<StdRecord>),
    text: &str,
) -> (ParsedCodeGraph, Vec<ModuleTree>) {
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
    let known = std::fs::read_to_string(&manifest).expect("a file");
    std::fs::write(manifest, known + "[lib]\nproc-macro = true\n").expect("a file");
    write(folder, "middle", &["lights = base", "maker"], MIDDLE);
    write(folder, noisy, &[], NOISY);
    write(folder, still, &[], STILL);
    write(folder, "murky", &["base"], MURKY);
    write(folder, "above", &["base"], ABOVE);
    write(folder, "aside", &["base"], ASIDE);
    write(folder, "beyond", &["aside"], "pub use aside::Pier as Far;");
    write(folder, "idle", &["aside"], "pub struct Calm;");
    let uses = [
        "above", "aside", "base", "beyond", "idle", "middle", "murky", noisy, still,
    ];
    write(folder, "top", &uses, text);
    let has_script = text.contains("cfg(loud)");
    if has_script {
        // It is never run, so nobody knows whether it says `loud`.
        std::fs::write(folder.join("top/build.rs"), "fn main() {}").expect("a file");
    }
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
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, record);
    let context = graph.crate_context.as_ref().expect("a context");
    let packages = KnownPackages::in_home(folder.join("cargo"));
    let mut records = PackageRecords::new(&packages, context);
    records.add_to(&mut graph).expect("records");
    for missing in records.missing() {
        // There is none of a package whose script has not run.
        if !(has_script && missing.name == "top") {
            assert_eq!(&missing.name, "gone");
            assert_eq!(missing.why, Unrecorded::NotOnDisk);
        }
    }
    let made: Vec<_> = records.counts().map(|(name, ..)| name).collect();
    if has_script {
        return (graph, trees);
    }
    // `top` twice: only the tests need `helper`, and that needs `top` too.
    assert_eq!(made.len(), 13, "{made:?}");
    (graph, trees)
}

fn with_packages_called(
    called: [&str; 2],
    library: &str,
    types: &[&str],
    ask: impl FnOnce(&Impls<'_>, &[Ty]),
) {
    with_packages_record((called, &SMALL), library, types, ask);
}

/// The same, read with `record` in place of the list of `std` written by hand.
fn with_packages_record(
    called: ([&str; 2], &Arc<StdRecord>),
    library: &str,
    types: &[&str],
    ask: impl FnOnce(&Impls<'_>, &[Ty]),
) {
    with_packages_taken(called, library, types, false, ask)
}

/// The same where the code is taken out of the graph first, as the app and `check-reach` do before they ask for impls.
fn with_packages_without_code(library: &str, types: &[&str], ask: impl FnOnce(&Impls<'_>, &[Ty])) {
    with_packages_taken((["noisy", "still"], &SMALL), library, types, true, ask)
}

fn with_packages_taken(
    called: ([&str; 2], &Arc<StdRecord>),
    library: &str,
    types: &[&str],
    take: bool,
    ask: impl FnOnce(&Impls<'_>, &[Ty]),
) {
    let asks = types.iter().enumerate();
    let asks = asks.map(|(at, ty)| format!("fn ask{at}(x: {ty}) {{}}\n"));
    let text = format!("{library}\n{}", asks.collect::<String>());
    let (mut graph, trees) = parsed_with_packages(called, &text);
    if take {
        take_codes(&mut graph);
    }
    let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let impls = member.impls(&[]).expect("impls").remove(0);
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

/// `base::Glow::glow(&Mine)` runs our impl. Where the package itself has the function, it stays that of any impl.
#[test]
fn a_call_by_the_path_of_a_trait_of_a_package_is_that_of_our_impl() {
    let text = "
        pub struct Mine;
        impl base::Glow for Mine { fn glow(&self) -> u8 { 2 } }
        impl base::Make<u16> for Mine { fn make(&self) -> u16 { 2 } }
        impl base::Make<u8> for Mine { fn make(&self) -> u8 { 3 } }
        pub struct Plain;
        impl base::Glow for Plain {}
        fn go() {
            base::Glow::glow(&Mine);
            let _: u16 = base::Make::make(&Mine);
            base::Make::<u8>::make(&Mine);
            base::Glow::glow(&Plain);
            base::Glow::glow(&base::Lamp);
        }";
    let (graph, trees) = parsed_with_packages((["noisy", "still"], &SMALL), text);
    let (_, all) = resolve_types_and_bodies(&graph, &trees).expect("the code");
    let uses = all.bodies.iter().flat_map(|body| &body.uses);
    let calls = uses.filter(|one| one.kind == UseKind::Call);
    let found = calls.map(|one| match &one.leads {
        Answer::All(leads) => match &leads[..] {
            [
                Lead {
                    how: How::AnyImpl,
                    to: LeadTo::Outside(path),
                },
            ] => path.join("::"),
            [
                Lead {
                    how: How::One,
                    to: LeadTo::Item(BodyTargetId::Method(id)),
                },
            ] => {
                let of = graph
                    .impls()
                    .iter()
                    .position(|node| node.methods.iter().any(|own| own.id == *id));
                format!("impl {}", of.expect("its impl"))
            }
            other => format!("{other:?}"),
        },
        open => format!("{open:?}"),
    });
    let wanted = [
        "impl 0",
        "impl 1",
        "impl 2",
        "base::Glow::glow",
        "base::Glow::glow",
    ];
    assert_eq!(found.collect::<Vec<_>>(), wanted);
}

/// `$crate` is the package of the macro, also where that name means another version of it.
#[test]
fn a_macro_means_its_own_package() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    let package = |place: &str, name: &str, version: &str, uses: &str, text: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n[dependencies]\n{uses}"
        );
        let root = folder.join(place);
        std::fs::create_dir_all(root.join("src")).expect("a folder");
        std::fs::write(root.join("Cargo.toml"), manifest).expect("a file");
        std::fs::write(root.join("src/lib.rs"), text).expect("a file");
    };
    let first = "
        pub struct Lamp;
        #[macro_export] macro_rules! make { ($name:ident) => { pub fn $name(x: $crate::Lamp) {} } }";
    package("first", "bits", "1.0.0", "", first);
    package("second", "bits", "2.0.0", "", "pub struct Lamp;");
    let middle = "bits = { path = \"../first\" }\n";
    let text = "pub use bits::{make, Lamp}; make!(low);";
    package("middle", "middle", "0.1.0", middle, text);
    let library = "
        middle::make!(made);
        fn first(x: middle::Lamp) {}
        fn second(x: bits::Lamp) {}";
    let uses = "middle = { path = \"../middle\" }\nbits = { path = \"../second\" }\n";
    package("top", "top", "0.1.0", uses, library);
    let uses =
        "middle = { path = \"../middle\" }\nold = { package = \"bits\", path = \"../first\" }\n";
    package(
        "renamed",
        "renamed",
        "0.1.0",
        uses,
        &library.replace("bits::", "old::"),
    );

    for (package, is_same) in [("top", false), ("renamed", true)] {
        let mut output = try_run_phases_and_merge(&folder.join(package)).expect("a package");
        let mut graph = output.extract_merged_graph().expect("a graph");
        let trees = output.extract_module_trees();
        read_with(&mut graph, &SMALL);
        let context = graph.crate_context.as_ref().expect("a context");
        let packages = KnownPackages::in_home(folder.join("cargo"));
        let mut records = PackageRecords::new(&packages, context);
        records.add_to(&mut graph).expect("records");
        let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
        let impls = member.impls(&[]).expect("impls").remove(0);
        let type_in = |name: &str| {
            let mut nodes = graph.functions().iter();
            let node = nodes.find(|node| node.name == name).expect("a function");
            let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
            let ty = impls.type_at(&site, node.parameters[0].type_id);
            ty.expect("a type")
        };
        assert_eq!(type_in("made"), type_in("first"), "{package}");
        assert_eq!(type_in("made") == type_in("second"), is_same, "{package}");
        assert!(!matches!(type_in("made"), Ty::Outside { .. }), "{package}");
    }
}

/// `pub use other::*` does not bring what the module has a name for, though others cannot use that name.
#[test]
fn a_private_name_hides_that_of_a_glob_import() {
    let own = |module: &str| {
        format!(
            "use middle::{module}::*; use own::*; mod own {{ pub struct Lamp; pub struct Wire; }}"
        )
    };
    for module in ["front", "again"] {
        let types = ["Lamp", "own::Lamp", "Wire", "own::Wire", "parts::Bulb"];
        with_packages(&own(module), &types, |impls, types| {
            assert!(!matches!(types[1], Ty::Outside { .. }));
            assert_eq!(types[0], types[1], "{module}");
            assert_eq!(types[2], types[3], "{module}");
            assert_eq!(impls.text(&types[4]), "base::parts::Bulb");
        });
    }
    let types = [
        "base::Lamp",
        // The function hides only the value `Lamp`.
        "middle::value::Lamp",
        "middle::twice::Lamp",
        // `gone` can have a `Lamp`.
        "middle::torn::Lamp",
    ];
    with_packages("", &types, |impls, types| {
        assert_eq!(types[1], types[0]);
        assert_eq!(types[2], types[0]);
        assert_eq!(impls.text(&types[3]), "middle::torn::Lamp");
    });
}

/// The same for a trait, whose methods are then not in scope.
#[test]
fn a_hidden_trait_brings_no_methods() {
    let library = "
        mod m0 { use base::*; fn all() {} }
        mod m1 { use middle::named::*; fn named() {} }
        mod m2 { use base::*; use base::Glow; fn same() {} }
        mod m3 { use base::*; fn Glow() {} fn beside() {} }
        mod m4 { use middle::dark::*; fn dark() {} }
        mod m5 { use middle::dim::*; fn dim() {} }
        mod m6 { use base::*; pub trait Glow {} fn own() {} }
        mod m7 { use super::m6::*; fn inner() {} }
        mod m8 { use base::*; use middle::Own as Glow; fn other() {} }";
    with_packages(library, &["base::Lamp"], |impls, types| {
        let is_found = |name: &str| {
            let mut nodes = impls.functions.values();
            let node = nodes.find(|node| node.name == name).expect("a function");
            let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
            let found = impls.method(&site, &types[0], "glow", &[]);
            match found.expect("an answer") {
                Answer::All(_) => true,
                Answer::AtLeast(some) if matches!(some.gaps(), [Doubt::NothingFits]) => false,
                other => panic!("{name}: {other:?}"),
            }
        };
        for name in ["all", "named", "same", "beside"] {
            assert!(is_found(name), "{name}");
        }
        for name in ["dark", "dim", "own", "inner", "other"] {
            assert!(!is_found(name), "{name}");
        }
    });
}

/// The packages that a target does not name for certain are the same whether its code is in the graph or was taken out of
/// it. Code names packages in several ways here, so that the second read has to get them from what `take_codes` keeps.
#[test]
fn a_target_names_the_same_packages_with_and_without_its_code() {
    let library = "use base::Give;
        fn a() { aside::Pier; }
        fn b() { use aside::Pier as Thing; let _ = Thing; }
        fn c() { extern crate aside as other; let _ = other::Pier; }
        fn d() { let f = || idle::Calm; let _ = f; }
        const E: aside::Pier = aside::Pier;
        macro_rules! name { () => { above::Fog } }
        fn f() { let _ = name!(); }
        fn ask(x: base::Lamp) {}";
    let unnamed = |take: bool| -> BTreeSet<String> {
        let (mut graph, trees) = parsed_with_packages((["noisy", "still"], &SMALL), library);
        take.then(|| take_codes(&mut graph));
        let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
        let impls = member.impls(&[]).expect("impls").remove(0);
        assert_eq!(
            graph.graph.codes.is_empty(),
            take,
            "the code is out of the graph only when it was taken"
        );
        let known = impls.links.known;
        [
            "above", "aside", "beyond", "idle", "middle", "murky", "noisy", "still",
        ]
        .into_iter()
        .filter(|name| match known.names.get(*name) {
            Some(Some(package)) => impls.unnamed.contains(package),
            _ => false,
        })
        .map(str::to_string)
        .collect()
    };
    let with_code = unnamed(false);
    for named in ["above", "aside", "idle"] {
        assert!(
            !with_code.contains(named),
            "{named} is named in code: {with_code:?}"
        );
    }
    assert!(with_code.contains("murky"), "{with_code:?}");
    assert_eq!(
        unnamed(true),
        with_code,
        "the code was taken out of the graph"
    );
}

/// What each target of a package names, as rustc loads it: the code of the target, and the library beside it when the target
/// names the library (`resolve_crate_deps`), but not the code of the library alone, nor that of another target. rustc 1.101.0 ran
/// the programs `package_named_in_code_*` in `tests/rustc_reach/fool.txt`. Read with all the code in the graph and with the code
/// taken out of it before the impls are asked for: the same answers.
#[test]
fn a_target_names_what_its_code_names_and_what_the_library_it_loads_names() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    write(folder, "base", &[], BASE);
    write(folder, "aside", &["base"], ASIDE);
    // The library names `aside` in code, in a function that nobody calls.
    let library =
        "use base::Give; pub fn names() { aside::Pier; } pub fn lib_ask(x: base::Lamp) {}";
    write(folder, "top", &["aside", "base"], library);
    // A binary that names the library, and one that does not.
    let uses = "use base::Give; fn bin_uses(x: base::Lamp) { top::names(); } fn main() {}";
    let alone = "use base::Give; fn bin_alone(x: base::Lamp) {} fn main() {}";
    // A test target that names `aside` in code, and one that only names the library.
    let names = "use base::Give; fn test_names(x: base::Lamp) { aside::Pier; } #[test] fn t() {}";
    let loads = "use base::Give; fn test_loads(x: base::Lamp) { top::names(); } #[test] fn t() {}";
    for (path, text) in [
        ("src/bin/uses.rs", uses),
        ("src/bin/alone.rs", alone),
        ("tests/names.rs", names),
        ("tests/library.rs", loads),
    ] {
        let file = folder.join("top").join(path);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("the folder");
        std::fs::write(file, text).expect("a file");
    }
    let unnamed = |take: bool| -> BTreeMap<&'static str, bool> {
        let mut output = try_run_phases_and_merge(&folder.join("top")).expect("a package");
        let mut graph = output.extract_merged_graph().expect("a graph");
        let trees = output.extract_module_trees();
        read_with(&mut graph, &SMALL);
        let context = graph.crate_context.as_ref().expect("a context");
        let packages = KnownPackages::in_home(folder.join("cargo"));
        let mut records = PackageRecords::new(&packages, context);
        records.add_to(&mut graph).expect("records");
        take.then(|| take_codes(&mut graph));
        let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
        let impls = member.impls(&[]).expect("impls");
        let ask = |impls: &Impls<'_>, name: &str| -> bool {
            let mut nodes = impls.functions.values();
            let node = nodes.find(|node| node.name == name).expect("a function");
            let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
            let ty = impls
                .type_at(&site, node.parameters[0].type_id)
                .expect("a type");
            match impls.method(&site, &ty, "give", &[]).expect("an answer") {
                Answer::AtLeast(some) => some.gaps().iter().any(|gap| {
                    impls
                        .reason(gap)
                        .contains("which the code does not name for certain")
                }),
                _ => false,
            }
        };
        impls
            .iter()
            .zip(&trees)
            .map(|(impls, tree)| {
                let root = tree.modules().get(&tree.root()).and_then(|m| m.file_path());
                let file = root
                    .and_then(|path| path.file_name())
                    .and_then(|n| n.to_str());
                let name = match file {
                    Some("lib.rs") => "lib_ask",
                    Some("uses.rs") => "bin_uses",
                    Some("alone.rs") => "bin_alone",
                    Some("names.rs") => "test_names",
                    Some("library.rs") => "test_loads",
                    other => panic!("a target without a file: {other:?}"),
                };
                (name, ask(impls, name))
            })
            .collect()
    };
    let expected = BTreeMap::from([
        ("lib_ask", false),
        ("bin_uses", false),
        ("bin_alone", true),
        ("test_names", false),
        ("test_loads", false),
    ]);
    assert_eq!(unnamed(false), expected);
    assert_eq!(
        unnamed(true),
        expected,
        "the code was taken out of the graphs"
    );
}

/// As in rustc, which has run both programs. Once with all the code in the graph, and once with the code of the functions taken
/// out before the impls are asked for, as the app and `check-reach` do: the answers have to be the same.
#[test]
fn a_package_counts_only_if_code_names_it() {
    let reasons = |take: bool, library: &str| {
        let mut reasons = String::new();
        let ask = |impls: &Impls<'_>, types: &[Ty]| {
            let mut nodes = impls.functions.values();
            let node = nodes.find(|node| node.name == "go").expect("a function");
            let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
            let found = impls.method(&site, &types[0], "give", &[]);
            if let Answer::AtLeast(some) = found.expect("an answer") {
                let gaps = some.gaps().iter().map(|gap| impls.reason(gap));
                reasons = gaps.collect::<Vec<_>>().join(", ");
            }
        };
        match take {
            true => with_packages_without_code(library, &["base::Lamp"], ask),
            false => with_packages(library, &["base::Lamp"], ask),
        }
        reasons
    };
    let unnamed = "impl in aside, which the code does not name for certain";
    for take in [false, true] {
        for library in [
            "use base::Give; fn go() {}",
            // Another `aside` than the package.
            "use base::Give; mod aside { pub struct Pier; } fn go() { aside::Pier; }",
            "use base::Give; fn go() { mod aside { pub struct Pier; } aside::Pier; }",
            // `idle` only has it in its `Cargo.toml`.
            "use base::Give; use idle::Calm; fn go() {}",
            // Code that no build has.
            "use base::Give; #[cfg(any())] fn names() { aside::Pier; } fn go() {}",
        ] {
            let found = reasons(take, library);
            assert!(found.contains(unnamed), "take {take}, {library}: {found}");
        }
        for library in [
            "use base::Give; use aside as _; fn go() {}",
            "use base::Give; fn go() { aside::Pier; }",
            "use base::Give; fn go() { use aside::Pier; }",
            "use base::Give; fn go() { use aside::Pier as Thing; let _ = Thing; }",
            "use base::Give; fn go() { use aside::Pier as _; }",
            "use base::Give; fn go() { extern crate aside as other; let _ = other::Pier; }",
            "use base::Give; fn go() { extern crate aside; let _ = aside::Pier; }",
            "use base::Give; fn go() { let _: aside::Pier; }",
            "use base::Give; fn go() { let f = || aside::Pier; let _ = f; }",
            "use base::Give; const C: aside::Pier = aside::Pier; fn go() {}",
            "use base::Give; static S: aside::Pier = aside::Pier; fn go() {}",
            "use base::Give; macro_rules! name { () => { aside::Pier } } fn go() { let _ = name!(); }",
            "use base::Give; fn go() { let aside::Pier = aside::Pier; }",
            "use base::Give; fn go() { fn _f(x: aside::Pier) {} }",
            "use base::Give; fn go() { let _ = aside::Pier::drop; }",
            // `go` is dead code: it still names the package.
            "use base::Give; #[allow(dead_code)] fn go() { aside::Pier; }",
            "use base::Give; pub struct Own { pier: aside::Pier } fn go() {}",
            "use base::Give; extern crate aside as other; fn go() {}",
            "use base::Give; extern crate aside; fn go() {}", // It names `aside` itself.
            "use base::Give; use beyond::Far; fn go() {}",
        ] {
            let found = reasons(take, library);
            assert!(!found.contains(unnamed), "take {take}, {library}: {found}");
        }
    }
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

/// `fn go() { mod hidden { impl Glow for Dark {} } }` counts for the whole program, also in another package.
#[test]
fn an_impl_inside_of_code_of_another_package_can_count() {
    let library = "
        use base::{Give, Glow, Make};
        pub struct Mine;
        fn dark() where base::Dark: Glow {}
        fn dusk() where base::Dusk: Glow {}
        fn wire() where base::Wire: Glow {}
        fn mine() where Mine: Glow {}
        fn mist() where murky::Mist: Glow {}";
    let types = [
        "base::Dark",
        "base::Dark",
        "&base::Dark",
        "base::Lamp",
        "base::Lamp",
        "base::Wire",
        "base::Wire",
        "Mine",
    ];
    // `give`: the impl in `base` is for `&Lamp`, and that in `above` comes before it. `make`: which impl it is decides what
    // comes out, so the one that is known does not.
    let names = [
        "glow", "wire", "wire", "give", "make", "make", "glow", "glow",
    ];
    with_packages(library, &types, |impls, types| {
        let asked = ["dark", "dusk", "wire", "mine", "mist"];
        let answers = asked.map(|name| answer_of(impls, name));
        let within = "impl inside of code in base";
        let unread = "code of go that is not read in murky";
        let [within_it, unread] = [within, unread].map(|why| Err(why.to_string()));
        let expected = [within_it, Ok(true), Ok(false), Ok(false), unread];
        assert_eq!(answers, expected);
        let open = format!("? {within}");
        let above = "? impl inside of code in above";
        let aside = "impl in aside, which the code does not name for certain";
        let both = format!("{above}, {aside}");
        let expected = [
            &open[..],
            &open,
            &open,
            &both,
            above,
            above,
            "nothing",
            "nothing",
        ];
        assert_eq!(given(impls, types, &names), expected);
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
            assert_eq!(answer_of(impls, "own"), expected, "{line}");
            // In the file can also be a `Clone` that comes before that of the prelude. rustc takes it.
            let of_std = answer_of(impls, "std");
            match (&of_std, &expected) {
                (Err(found), Err(own)) => {
                    let (other, same) = found.rsplit_once(", ").expect("two reasons");
                    assert!(other.contains("\"Clone\", \"macro?\""), "{other}");
                    assert_eq!(same, own);
                }
                _ => assert_eq!(of_std, expected, "{line}"),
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

/// Whoever calls `std` is told of which package it runs code: of an impl that it asks for, and of a value that it drops.
#[test]
fn code_of_a_package_that_std_runs_has_its_name() {
    let types = [
        "Mine",
        "middle::Own",
        "base::Wire",
        "aside::Pier",
        "[aside::Pier; 2]",
        "Option<(u8, beyond::Far)>",
        "Vec<base::Lamp>",
        "Vec<u8>",
    ];
    let library = "struct Mine; impl middle::Glow for Mine { fn glow(&self) -> u8 { 2 } }";
    let packages = |methods: &[Method]| {
        let names = methods.iter().filter_map(|method| match &method.runs {
            Runs::Package(name) => Some(name.clone()),
            Runs::One(_) => Some("ours".to_string()),
            _ => None,
        });
        names.collect::<BTreeSet<_>>().into_iter().join(" ")
    };
    with_packages(library, &types, |impls, types| {
        let glow = impls.by_trait.keys().next().expect("the trait").clone();
        // `Copy` has no method of its own.
        let copy = impls.trait_of_std("marker", "Copy");
        let traits = [&glow, &glow, &copy];
        let asked = types.iter().zip(traits).map(|(ty, of_trait)| {
            let mut solver = Solver::new(impls, &[]);
            let mut running = Running::default();
            let goal = ty.clone().has(TraitRef::plain(of_trait.clone()));
            let found = impls.through(&mut solver, vec![goal], &mut running);
            found.expect("an answer");
            packages(&running.methods)
        });
        let asked: Vec<_> = asked.collect();
        // Code of `std` asks for no trait of a package.
        assert_eq!(asked, ["ours", "", "base"]);
        let dropped = types[3..].iter().map(|ty| {
            let mut solver = Solver::new(impls, &[]);
            let found = impls.drops_of(&mut solver, ty).expect("an answer");
            match &*found {
                Answer::All(methods) => packages(methods),
                Answer::AtLeast(some) => panic!("{:?}", some.gaps()),
            }
        });
        assert_eq!(
            dropped.collect::<Vec<_>>(),
            ["aside", "aside", "aside", "", ""]
        );
    });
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

/// Writes a package as Cargo leaves a finished download.
pub(super) fn download(home: &Path, name: &str, uses: &[&str], features: &str, text: &str) {
    let uses: String = uses.iter().map(|line| format!("{line}\n")).collect();
    let root = home.join(format!("registry/src/index.crates.io-1/{name}-1.0.0"));
    std::fs::create_dir_all(root.join("src")).expect("a folder");
    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nedition = \"2021\"\n\
         [features]\n{features}\n[dependencies]\n{uses}"
    );
    std::fs::write(root.join("Cargo.toml"), manifest).expect("a file");
    std::fs::write(root.join("src/lib.rs"), text).expect("a file");
    std::fs::write(root.join(".cargo-ok"), "{\"v\":1}").expect("a file");
}

/// The lines of the lock file for a [`download`].
pub(super) fn locked(name: &str, below: &str) -> String {
    format!(
        "[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
         checksum = \"{name}\"\ndependencies = [{below}]\n"
    )
}

/// The files of the records after `top` in `folder` was read with those in `kept`, and what it says of `ask`.
fn kept_after(folder: &Path, kept: &Path, ask: &str) -> (BTreeSet<String>, Result<bool, String>) {
    let mut output = try_run_phases_and_merge(&folder.join("top")).expect("a package");
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, &SMALL);
    let context = graph.crate_context.as_ref().expect("a context");
    let packages = KnownPackages::in_home(folder.join("cargo"));
    let records = PackageRecords::new(&packages, context);
    let mut records = records.with_files(kept.to_path_buf(), context);
    records.add_to(&mut graph).expect("records");
    let missing = records.missing().map(|one| format!("{one:?}"));
    assert_eq!(missing.collect::<Vec<_>>(), Vec::<String>::new());
    let files = std::fs::read_dir(kept).into_iter().flatten().flatten();
    let files = files.map(|file| file.file_name().into_string().expect("a name"));
    let files = files.collect();
    let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let impls = member.impls(&[]).expect("impls").remove(0);
    (files, answer_of(&impls, ask))
}

#[test]
fn the_record_of_a_download_is_made_once() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    let home = folder.join("cargo");
    let kept = folder.join("kept");
    let lowest = "pub struct Lamp; #[cfg(feature = \"glow\")] impl Clone for Lamp {}";
    download(&home, "lowest", &[], "glow = []", lowest);
    let between = |alias: &str| {
        let uses = format!("{alias} = {{ package = \"lowest\", version = \"1\" }}");
        let text = format!("pub use {alias}::Lamp as Light; pub use maker::*;");
        download(&home, "between", &[&uses, "maker = \"1\""], "", &text);
    };
    let make = "#[proc_macro_derive(Make)] pub fn make() {}";
    download(&home, "maker", &[], "", make);
    let manifest = home.join("registry/src/index.crates.io-1/maker-1.0.0/Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("a file");
    std::fs::write(manifest, text + "[lib]\nproc-macro = true\n").expect("a file");
    between("lowest");
    download(
        &home,
        "highest",
        &["between = \"1\""],
        "",
        "pub use between::Light;",
    );
    let top = |more: &str| {
        write(
            folder,
            "top",
            &[],
            "fn own() where highest::Light: Clone {}",
        );
        let manifest = format!(
            "[package]\nname = \"top\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             [dependencies]\nhighest = \"1\"\n{more}"
        );
        std::fs::write(folder.join("top/Cargo.toml"), manifest).expect("a file");
        let own = if more.is_empty() {
            "\"highest\""
        } else {
            "\"highest\", \"lowest\""
        };
        let lock = [
            "version = 4\n".to_string(),
            locked("between", "\"lowest\", \"maker\""),
            locked("highest", "\"between\""),
            locked("lowest", ""),
            locked("maker", ""),
            format!("[[package]]\nname = \"top\"\nversion = \"0.1.0\"\ndependencies = [{own}]\n"),
        ];
        std::fs::write(folder.join("top/Cargo.lock"), lock.concat()).expect("a file");
    };
    top("");
    let read = || kept_after(folder, &kept, "own");
    let (first, answer) = read();
    assert_eq!(answer, Ok(false));
    assert_eq!(first.len(), 3, "{first:?}");
    let written = |name: &String| {
        let file = std::fs::metadata(kept.join(name)).expect("the file");
        file.modified().expect("a time")
    };
    let times: Vec<_> = first.iter().map(written).collect();

    // Nothing is made again, and what comes from the files says the same.
    assert_eq!(read(), (first.clone(), Ok(false)));
    assert_eq!(first.iter().map(written).collect::<Vec<_>>(), times);

    // Another feature of the lowest one: it is another build, and so are the two above.
    top("lowest = { version = \"1\", features = [\"glow\"] }");
    let (more, answer) = read();
    assert_eq!(answer, Ok(true));
    assert!(more.is_superset(&first));
    assert_eq!(more.len(), 6, "{more:?}");

    // The one in between calls the lowest by another name.
    top("");
    between("other");
    let (named, answer) = read();
    assert_eq!(answer, Ok(false));
    assert_eq!(named.len(), 8, "{named:?}");
}

/// The tests of `top` turn on a feature of `lowest`, so Cargo builds that twice. Code that is in both builds of `top` meets
/// each form of it.
#[test]
fn what_only_one_build_has_of_a_package_is_open() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    let home = folder.join("cargo");
    let kept = folder.join("kept");
    // A trait with another method keeps nothing else open.
    let lowest = "pub trait Shine {} pub trait Hum {} pub struct Lamp; pub struct Bulb;\n\
        impl Shine for Bulb {} impl Hum for Bulb {}\n\
        #[cfg(feature = \"glow\")] pub type Value = u8;\n\
        #[cfg(not(feature = \"glow\"))] pub type Value = u16;\n\
        pub trait Give { fn give(&self) -> Value; fn same(&self) -> u8; }\n\
        impl Give for Bulb { fn give(&self) -> Value { 1 } fn same(&self) -> u8 { 1 } }\n\
        #[cfg(feature = \"glow\")] impl Shine for Lamp {}\n\
        #[cfg(not(feature = \"glow\"))] impl Hum for Lamp {}";
    download(&home, "lowest", &[], "glow = []", lowest);
    let top = |more: &str| {
        let library = "fn both() where lowest::Bulb: lowest::Shine {}\n\
            fn neither() where lowest::Lamp: Copy {}\n\
            fn tests() where lowest::Lamp: lowest::Shine {}\n\
            fn normal() where lowest::Lamp: lowest::Hum {}";
        write(folder, "top", &[], library);
        let manifest = format!(
            "[package]\nname = \"top\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             [dependencies]\nlowest = \"1\"\n{more}"
        );
        std::fs::write(folder.join("top/Cargo.toml"), manifest).expect("a file");
        let lock = [
            "version = 4\n".to_string(),
            locked("lowest", ""),
            "[[package]]\nname = \"top\"\nversion = \"0.1.0\"\ndependencies = [\"lowest\"]\n"
                .to_string(),
        ];
        std::fs::write(folder.join("top/Cargo.lock"), lock.concat()).expect("a file");
    };
    let answers = || {
        ["both", "neither", "tests", "normal"].map(|ask| {
            let (_, answer) = kept_after(folder, &kept, ask);
            answer.ok()
        })
    };

    // One form only, so all of it is known.
    top("");
    assert_eq!(
        answers(),
        [Some(true), Some(false), Some(false), Some(true)]
    );

    top("[dev-dependencies]\nlowest = { version = \"1\", features = [\"glow\"] }\n");
    let two = [Some(true), Some(false), None, None];
    assert_eq!(answers(), two);
    // The same from the files.
    assert_eq!(answers(), two);
}

#[test]
fn who_has_the_same_packages_shares_what_is_known_of_them() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    write(folder, "base", &[], BASE);
    write(folder, "aside", &["base"], ASIDE);
    write(folder, "top", &["aside", "base"], "use base::Lamp;");
    let packages = KnownPackages::in_home(folder.join("cargo"));
    let mut records = None;
    let mut shared = |name: &str| {
        let mut output = try_run_phases_and_merge(&folder.join(name)).expect("a package");
        let mut graph = output.extract_merged_graph().expect("a graph");
        read_with(&mut graph, &SMALL);
        let context = graph.crate_context.as_ref().expect("a context");
        let records = records.get_or_insert_with(|| PackageRecords::new(&packages, context));
        records.add_to(&mut graph).expect("records");
        let context = graph.crate_context.expect("a context");
        let known = context.used.packages.expect("what it uses");
        known.0.shared.clone()
    };
    let [one, again, less] = ["top", "top", "aside"].map(&mut shared);
    assert!(std::sync::Arc::ptr_eq(&one, &again));
    assert!(!std::sync::Arc::ptr_eq(&one, &less));
}

/// An auto trait is decided by an impl, if the package of the type can have one that is not read, and else by what is in the
/// type (`disqualify_auto_trait_candidate_due_to_possible_impl` in rustc). The macro call in `noisy` can write
/// `unsafe impl Send for Loud`, and `impl Unpin for Loud` without `unsafe`. So the `*const u8` in `Loud` says nothing. Only
/// the package of the type can have such an impl for it (E0321), so nothing beside a type of `base` counts.
#[test]
fn unread_code_beside_a_type_of_another_package_leaves_auto_traits_open() {
    let library = "
        use noisy::{Bulk, Loud, Plain, Ring};
        pub struct Holds(Loud);
        pub type Alias = Plain;
        fn loud() where Loud: Send {}
        fn loud_sync() where Loud: Sync {}
        fn ring() where Ring: Send {}
        fn bulk() where Bulk: Sync {}
        fn plain() where Plain: Send {}
        fn alias() where Alias: Sync {}
        fn holds() where Holds: Send {}
        fn boxed() where Box<Loud>: Send {}
        fn calm() where still::Calm: Send {}
        fn raw() where base::Raw: Send {}
        fn lamp() where base::Lamp: Send {}
        fn wire() where base::Wire: Sync {}
        fn colour() where base::parts::Colour: Send {}";
    let open = [
        "loud",
        "loud_sync",
        "ring",
        "bulk",
        "plain",
        "alias",
        "holds",
    ];
    let unread = "macro call absent::make! in noisy";
    let lost = "item mod lost ; that is not read in still";
    for record in [&SMALL, &super::whole::WHOLE] {
        with_packages_record((["noisy", "still"], record), library, &[], |impls, _| {
            for name in open {
                assert_eq!(answer_of(impls, name), Err(unread.to_string()), "{name}");
            }
            // The list of `std` written by hand has no `Send` for `Box`.
            if !Arc::ptr_eq(record, &SMALL) {
                assert_eq!(answer_of(impls, "boxed"), Err(unread.to_string()));
            }
            // `mod lost;` of `still` can hold the impl too.
            assert_eq!(answer_of(impls, "calm"), Err(lost.to_string()));
            // The `*const u8` in `Raw` says "no", as `base` is read completely.
            assert_eq!(answer_of(impls, "raw"), Ok(false));
            for name in ["lamp", "wire", "colour"] {
                assert_eq!(answer_of(impls, name), Ok(true), "{name}");
            }
        });
    }
    // The list of `std` written by hand has no `Unpin` and no `UnwindSafe`.
    let library = "
        use noisy::Loud;
        use std::panic::{RefUnwindSafe, UnwindSafe};
        fn unpin() where Loud: Unpin {}
        fn unwind() where Loud: UnwindSafe {}
        fn ref_unwind() where &Loud: RefUnwindSafe {}
        fn raw_unpin() where base::Raw: Unpin {}";
    with_packages_record(
        (["noisy", "still"], &super::whole::WHOLE),
        library,
        &[],
        |impls, _| {
            for name in ["unpin", "unwind", "ref_unwind"] {
                assert_eq!(
                    answer_of(impls, name),
                    Err("macro call absent::make! in noisy".to_string()),
                    "{name}"
                );
            }
            assert_eq!(answer_of(impls, "raw_unpin"), Ok(true));
        },
    );
}

/// What a build can be without names no package for certain: rustc does not load it there, as with `--cfg test` off. rustc 1.101.0 ran `package_named_in_code_cfg_test_library` in `tests/rustc_reach/fool.txt`:
/// no door in the program, the door under `cargo test`. Read with the code and without it.
#[test]
fn code_that_can_be_missing_names_no_package() {
    let reasons = |take: bool, library: &str| {
        let mut reasons = String::new();
        let ask = |impls: &Impls<'_>, types: &[Ty]| {
            let mut nodes = impls.functions.values();
            let node = nodes.find(|node| node.name == "go").expect("a function");
            let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
            let found = impls.method(&site, &types[0], "give", &[]);
            if let Answer::AtLeast(some) = found.expect("an answer") {
                let gaps = some.gaps().iter().map(|gap| impls.reason(gap));
                reasons = gaps.collect::<Vec<_>>().join(", ");
            }
        };
        with_packages_taken(
            (["noisy", "still"], &SMALL),
            library,
            &["base::Lamp"],
            take,
            ask,
        );
        reasons
    };
    let unnamed = "impl in aside, which the code does not name for certain";
    for take in [false, true] {
        for library in [
            "use base::Give; #[cfg(test)] mod tests { fn names() { aside::Pier; } #[test] fn t() {} } fn go(x: base::Lamp) {}",
            "use base::Give; #[cfg(test)] fn names() { aside::Pier; } fn go(x: base::Lamp) {}",
            // A `use` that only tests have counted for the normal code before.
            "use base::Give; #[cfg(test)] use aside::Pier; fn go(x: base::Lamp) {}",
            "use base::Give; #[cfg(not(test))] use aside::Pier; fn go(x: base::Lamp) {}",
            "use base::Give; fn go(x: base::Lamp) { #[cfg(test)] aside::Pier; }",
            "use base::Give; fn go(x: base::Lamp) { #[cfg(test)] use aside::Pier; }",
            "use base::Give; fn go(x: base::Lamp) { #[cfg(not(test))] { aside::Pier; } }",
            // Only the build script could say whether these are there.
            "use base::Give; #[cfg(loud)] use aside::Pier; fn go(x: base::Lamp) {}",
            "use base::Give; #[cfg(loud)] fn names() { aside::Pier; } fn go(x: base::Lamp) {}",
            "use base::Give; #[cfg(loud)] mod some { use aside::Pier; } fn go(x: base::Lamp) {}",
            "use base::Give; #[cfg(loud)] mod some { mod deep { fn names() { aside::Pier; } } } fn go(x: base::Lamp) {}",
            "use base::Give; struct S; impl S { #[cfg(loud)] fn names() { aside::Pier; } } fn go(x: base::Lamp) {}",
            "use base::Give; fn go(x: base::Lamp) { #[cfg(loud)] aside::Pier; }",
            "use base::Give; fn go(x: base::Lamp) { #[cfg(loud)] use aside::Pier; }",
        ] {
            let found = reasons(take, library);
            assert!(found.contains(unnamed), "take {take}, {library}: {found}");
        }
        // A module that both builds have names it.
        let found = reasons(
            take,
            "use base::Give; mod tests { fn names() { aside::Pier; } } fn go(x: base::Lamp) {}",
        );
        assert!(!found.contains(unnamed), "take {take}: {found}");
    }
}
