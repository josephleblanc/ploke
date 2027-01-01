//! Which record a package is read with. Each test says where its records are, so none of them depends on what the machine has.

use std::{collections::BTreeSet, path::Path};

use super::{
    packages::{download, locked},
    *,
};
use crate::{
    KnownPackages, ParsedCodeGraph,
    discovery::run_discovery_phase,
    parse_crate_with_packages,
    parser::{Lost, bodies::UseKind, std_source::StdRecords},
    resolve::impls::{Member, OutsideLinks, impls_of_trees},
    resolve::type_resolution_v2::bodies::{How, Lead, LeadTo, resolve_types_and_bodies},
};

const CODE: &str =
    "use std::process::Command; pub trait Make { fn new(name: &str) -> Self; fn fly(); }
    impl Make for Command { fn new(name: &str) -> Self { loop {} } fn fly() {} }
    pub fn go() { Command::new(\"ls\"); Command::fly(); }";

/// As Cargo leaves a package after a build with a rustc of this commit.
pub(super) fn built_with(folder: &Path, commit: &str) {
    let said = format!(
        "rustc 1.101.0 (abc 2026-12-22)\\nbinary: rustc\\ncommit-hash: {commit}\\nhost: x86_64-unknown-linux-gnu\\nrelease: 1.101.0\\n"
    );
    let info = format!(
        r#"{{"outputs":{{"1":{{"stdout":"{said}"}},"2":{{"stdout":"debug_assertions\n"}}}}}}"#
    );
    std::fs::create_dir_all(folder.join("target")).expect("a folder");
    std::fs::write(
        folder.join("target/.rustc_info.json"),
        info.replace("s\n", "s\\n"),
    )
    .expect("a file");
}

fn package() -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nother = \"1\"\n";
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a file");
    std::fs::write(folder.path().join("src/lib.rs"), CODE).expect("a file");
    built_with(folder.path(), "abc");
    folder
}

fn known(records: &Path) -> KnownPackages {
    KnownPackages::default().with_std(StdRecords::in_folder(records.to_path_buf()))
}

fn read(folder: &Path, known: &KnownPackages) -> (ParsedCodeGraph, Vec<crate::ModuleTree>) {
    let mut output = parse_crate_with_packages(folder, known).expect("the package parses");
    let graph = output.extract_merged_graph().expect("a graph");
    (graph, output.extract_module_trees())
}

fn context(graph: &ParsedCodeGraph) -> &crate::discovery::CrateContext {
    graph.crate_context.as_ref().expect("a context")
}

/// Writes the record of the small `std` for the toolchain that `graph` was built with.
fn make_record(records: &Path, graph: &ParsedCodeGraph) {
    let version = context(graph).std_version.as_ref().expect("a toolchain");
    let (_folder, source) = small_source();
    StdRecord::make(records, version, &source).unwrap_or_else(|error| panic!("{error}"));
}

/// Whether a crate has to be read again follows from the hash, as with another compiler.
#[test]
fn a_crate_is_read_again_when_a_record_comes_or_goes() {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    let by_hand = KnownPackages::default();
    let known = known(records.path());
    let hash = |of: &KnownPackages| {
        let roots = [app.path().to_path_buf()];
        let found = run_discovery_phase(None, &roots).expect("the package");
        let now = &found.crate_contexts[app.path()];
        let mut scan = of.scan_records(BTreeSet::new());
        let hash = scan.inputs_hash(now, []).expect("a hash");
        let (graph, _) = read(app.path(), of);
        assert_eq!(context(&graph).inputs_hash, Some(hash));
        (graph, hash)
    };
    let (graph, before) = hash(&by_hand);
    assert!(context(&graph).used.std.is_none());
    // A folder without a file is the same as none.
    assert_eq!(hash(&known).1, before);

    make_record(records.path(), &graph);
    let (graph, with) = hash(&known);
    assert!(context(&graph).used.std.is_some());
    assert_ne!(with, before);
    assert_eq!(hash(&by_hand).1, before);

    // Another toolchain, of which there is no record.
    built_with(app.path(), "abd");
    let (graph, other) = hash(&known);
    assert!(context(&graph).used.std.is_none());
    assert_ne!(other, with);

    // Without a build nothing names one.
    std::fs::remove_dir_all(app.path().join("target")).expect("removed");
    let (graph, _) = hash(&known);
    assert!(context(&graph).used.std.is_none());
    let version = StdVersion {
        release: "1.101.0".to_string(),
        commit: "abc".to_string(),
        target: context(&graph).cfg.triple().to_string(),
    };
    let records = StdRecords::in_folder(records.path().to_path_buf()).for_unbuilt(version);
    let (graph, _) = hash(&KnownPackages::default().with_std(records));
    assert!(context(&graph).used.std.is_some());
}

/// No file of the crate itself changes in any of these.
#[test]
fn a_crate_is_read_again_when_a_package_below_changes() {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    let folder = tempfile::tempdir().expect("a folder");
    let home = folder.path().join("cargo");
    make_record(records.path(), &read(app.path(), &known(records.path())).0);
    let known = || {
        let known = KnownPackages::in_home(home.clone());
        let known = known.with_std(StdRecords::in_folder(records.path().to_path_buf()));
        known.with_records(folder.path().join("packages"))
    };
    let hash = || {
        let roots = [app.path().to_path_buf()];
        let found = run_discovery_phase(None, &roots).expect("the package");
        let known = known();
        let mut scan = known.scan_records(BTreeSet::from(roots));
        let hash = scan.inputs_hash(&found.crate_contexts[app.path()], []);
        hash.expect("a hash")
    };
    let lock = |other: &str, below: &str| {
        let own = "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"other\"]\n";
        let text = ["version = 4\n", own, other, below].concat();
        std::fs::write(app.path().join("Cargo.lock"), text).expect("a file");
    };
    // The next version of a download, with the same text.
    let next = |name: &str| {
        let of =
            |version: &str| home.join(format!("registry/src/index.crates.io-1/{name}-{version}"));
        std::fs::create_dir_all(of("1.0.1").join("src")).expect("a folder");
        for file in ["Cargo.toml", "src/lib.rs", ".cargo-ok"] {
            let text = std::fs::read_to_string(of("1.0.0").join(file)).expect("a file");
            let text = text.replace("\"1.0.0\"", "\"1.0.1\"");
            std::fs::write(of("1.0.1").join(file), text).expect("a file");
        }
        locked(name, if name == "other" { "\"below\"" } else { "" }).replace("1.0.0", "1.0.1")
    };
    download(&home, "below", &[], "", "pub struct Lamp;");
    download(
        &home,
        "other",
        &["below = \"1\""],
        "",
        "pub use below::Lamp;",
    );
    let (other, below) = (locked("other", "\"below\""), locked("below", ""));

    lock(&other, &below);
    let first = hash();
    assert_eq!(hash(), first);
    lock(&next("other"), &below);
    let of_other = hash();
    assert_ne!(of_other, first);
    // Of a package that `app` cannot name itself.
    lock(&other, &next("below"));
    let of_below = hash();
    assert!(of_below != first && of_below != of_other);
    lock(&other, &below);
    assert_eq!(hash(), first);
}

/// No caller has to choose, so none can ask the list of ploke about a type of the record.
#[test]
fn the_impls_of_a_package_are_those_of_its_record() {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    let known = known(records.path());
    let (graph, trees) = read(app.path(), &known);
    let impls = impls_of_trees(&graph, &trees).expect("impls");
    assert!(std::ptr::eq(impls[0].links.known, super::super::known()));

    make_record(records.path(), &graph);
    let (graph, trees) = read(app.path(), &known);
    let used = context(&graph).used.std.as_ref().expect("a record");
    let impls = impls_of_trees(&graph, &trees).expect("impls");
    assert!(std::ptr::eq(impls[0].links.known, &used.record.0));
}

#[test]
fn all_packages_share_one_record() {
    let (app, other) = (package(), package());
    let records = tempfile::tempdir().expect("a folder");
    let known = known(records.path());
    make_record(records.path(), &read(app.path(), &known).0);
    let record = |folder: &Path| {
        let (graph, _) = read(folder, &known);
        let used = context(&graph).used.std.clone().expect("a record");
        used.record
    };
    let first = record(app.path());
    // It is not loaded a second time.
    std::fs::remove_dir_all(records.path()).expect("removed");
    assert!(std::sync::Arc::ptr_eq(&first, &record(other.path())));
}

#[test]
fn a_damaged_record_is_not_used_and_is_named() {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    let (graph, _) = read(app.path(), &KnownPackages::default());
    make_record(records.path(), &graph);
    let file = std::fs::read_dir(records.path()).expect("a folder").next();
    let file = file.expect("a file").expect("a file").path();
    let mut bytes = std::fs::read(&file).expect("the record");
    *bytes.last_mut().expect("a byte") ^= 1;
    std::fs::write(&file, bytes).expect("a file");

    let (graph, _) = read(app.path(), &known(records.path()));
    let context = context(&graph);
    assert!(context.used.std.is_none());
    let unread: Vec<_> = context.unread_files.iter().collect();
    assert_eq!(unread.len(), 1);
    assert_eq!((&unread[0].path, unread[0].lost), (&file, Lost::StdTypes));
}

/// A trait of the package has functions for `Command` too. The list that is written by hand does not know the own ones of
/// `Command`, so it can be either.
#[test]
fn a_record_says_whose_function_it_is() {
    let [by_hand, with_record] = calls_in(CODE);
    assert_eq!(by_hand, ["Command::new: open", "Command::fly: open"]);
    assert_eq!(
        with_record,
        [
            "Command::new: std::process::Command::new",
            "Command::fly: of the trait"
        ]
    );
}

/// What `Gate` is, nobody has read. It can be another name of a type of `std`, but `Gate::new` is that function then too. So
/// the record adds nothing, and not each `new` of `std`.
#[test]
fn a_record_adds_nothing_to_a_path_into_another_package() {
    let code = "pub trait Make { fn new() -> Self; } pub struct Lamp; impl Make for Lamp { fn new() -> Self { Lamp } }
        use other::Tool; type Door = other::Gate;
        pub fn go() { other::Gate::new(); Door::new(); }";
    // `Tool` can be a trait.
    let expected = [
        "other::Gate::new: other::Gate::new",
        "Door::new: one of other::Gate::new, other::Tool::new",
    ];
    assert_eq!(calls_in(code), [expected, expected]);
}

/// What code can add to the impls is told with the types of the record too: these are two paths of one type.
#[test]
fn hidden_impls_are_told_with_the_types_of_the_record() {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    let known = known(records.path());
    make_record(records.path(), &read(app.path(), &known).0);
    let told = |path: &str| {
        // What a macro call makes in code has no node.
        let code = format!(
            "macro_rules! same {{ ($($item:item)*) => {{ $($item)* }} }}
             pub trait Make {{}} pub fn go() {{ same! {{ impl Make for std::{path}<u8> {{}} }} }}"
        );
        std::fs::write(app.path().join("src/lib.rs"), code).expect("a file");
        let (graph, trees) = read(app.path(), &known);
        let package = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
        package.seen_in_code().expect("the impls in code")
    };
    assert_eq!(told("collections::Range"), told("ops::Range"));
    assert_ne!(told("ops::Range"), told("ops::RangeTo"));
}

/// What the calls in `code` lead to without a record and with one.
fn calls_in(code: &str) -> [Vec<String>; 2] {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    std::fs::write(app.path().join("src/lib.rs"), code).expect("a file");
    let known = known(records.path());
    let answers = || {
        let (graph, trees) = read(app.path(), &known);
        let (_, code) = resolve_types_and_bodies(&graph, &trees).expect("the bodies");
        let uses = code.bodies.iter().flat_map(|body| &body.uses);
        let calls = uses.filter(|one| one.kind == UseKind::Call);
        let calls = calls.map(|one| {
            let text = match &one.leads {
                Answer::All(all) => match &all[..] {
                    [Lead { how: How::One, to }] => match to {
                        LeadTo::Item(_) => "of the trait".to_string(),
                        LeadTo::Outside(path) => path.join("::"),
                        _ => format!("{to:?}"),
                    },
                    _ => {
                        let paths = all.iter().map(|lead| match &lead.to {
                            LeadTo::Outside(path) => path.join("::"),
                            to => format!("{to:?}"),
                        });
                        format!("one of {}", paths.collect::<Vec<_>>().join(", "))
                    }
                },
                Answer::AtLeast(_) => "open".to_string(),
            };
            format!("{}: {text}", one.path.join("::"))
        });
        calls.collect::<Vec<_>>()
    };
    let by_hand = answers();
    make_record(records.path(), &read(app.path(), &known).0);
    [by_hand, answers()]
}

/// Another package can pass on a trait of `std` under another name, and ploke has not read it. Then our impl can be meant.
#[test]
fn a_path_into_another_package_can_be_a_trait_that_we_implement() {
    let code = "pub struct Lamp;
        impl Clone for Lamp { fn clone(&self) -> Lamp { Lamp } }
        pub fn go(lamp: &Lamp) { other::Fork::clone(lamp); }";
    let expected = ["other::Fork::clone: open"];
    assert_eq!(calls_in(code), [expected, expected]);
}

/// Which impl of `From` it is, only the caller knows. It can be one of this package.
#[test]
fn a_bound_on_an_unread_type_can_be_met_by_our_impl() {
    let code =
        "pub struct Lamp; impl From<Lamp> for other::Gate { fn from(_: Lamp) -> Self { loop {} } }
        pub fn go<T>(light: T) where other::Gate: From<T> { other::Gate::from(light); }";
    // In the small `std`, only the prelude makes `From` public.
    let expected = ["convert", "prelude::v1"].map(|home| {
        [format!(
            "other::Gate::from: one of other::Gate::from, std::{home}::From::from"
        )]
    });
    assert_eq!(calls_in(code), expected);
}

/// Without a build nothing says for which Rust the package is. That is told where records are used at all.
#[test]
fn a_package_without_a_build_says_why_it_has_no_record() {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    std::fs::remove_dir_all(app.path().join("target")).expect("removed");
    let (graph, _) = read(app.path(), &known(records.path()));
    let [unread] = &context(&graph).unread_files[..] else {
        panic!("{:?}", context(&graph).unread_files);
    };
    assert_eq!(unread.path, app.path().join("target/.rustc_info.json"));
    assert_eq!(unread.lost, Lost::StdTypes);
    assert!(unread.error.contains("`cargo check`"), "{}", unread.error);
    let (graph, _) = read(app.path(), &KnownPackages::default());
    assert_eq!(context(&graph).unread_files, []);
}
