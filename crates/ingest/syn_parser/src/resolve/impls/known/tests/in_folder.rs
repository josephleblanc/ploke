//! Which record a package is read with. Each test says where its records are, so none of them depends on what the machine has.

use std::path::Path;

use super::*;
use crate::{
    KnownPackages, ParsedCodeGraph,
    discovery::run_discovery_phase,
    parse_crate_with_packages,
    parser::{Lost, std_source::StdRecords},
    resolve::type_resolution_v2::bodies::{How, Lead, LeadTo, resolve_types_and_bodies},
};

const CODE: &str =
    "use std::process::Command; pub trait Make { fn new(name: &str) -> Self; fn fly(); }
    impl Make for Command { fn new(name: &str) -> Self { loop {} } fn fly() {} }
    pub fn go() { Command::new(\"ls\"); Command::fly(); }";

/// As Cargo leaves a package after a build with a rustc of this commit.
fn built_with(folder: &Path, commit: &str) {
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
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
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
        let hash = of.inputs_hash(now, []).expect("a hash");
        let (graph, _) = read(app.path(), of);
        assert_eq!(context(&graph).inputs_hash, Some(hash));
        (graph, hash)
    };
    let (graph, before) = hash(&by_hand);
    assert!(context(&graph).used_std.is_none());
    // A folder without a file is the same as none.
    assert_eq!(hash(&known).1, before);

    make_record(records.path(), &graph);
    let (graph, with) = hash(&known);
    assert!(context(&graph).used_std.is_some());
    assert_ne!(with, before);
    assert_eq!(hash(&by_hand).1, before);

    // Another toolchain, of which there is no record.
    built_with(app.path(), "abd");
    let (graph, other) = hash(&known);
    assert!(context(&graph).used_std.is_none());
    assert_ne!(other, with);

    // Without a build nothing names one.
    std::fs::remove_dir_all(app.path().join("target")).expect("removed");
    let (graph, _) = hash(&known);
    assert!(context(&graph).used_std.is_none());
    let version = StdVersion {
        release: "1.101.0".to_string(),
        commit: "abc".to_string(),
        target: context(&graph).cfg.triple().to_string(),
    };
    let records = StdRecords::in_folder(records.path().to_path_buf()).for_unbuilt(version);
    let (graph, _) = hash(&KnownPackages::default().with_std(records));
    assert!(context(&graph).used_std.is_some());
}

#[test]
fn all_packages_share_one_record() {
    let (app, other) = (package(), package());
    let records = tempfile::tempdir().expect("a folder");
    let known = known(records.path());
    make_record(records.path(), &read(app.path(), &known).0);
    let record = |folder: &Path| {
        let (graph, _) = read(folder, &known);
        let used = context(&graph).used_std.clone().expect("a record");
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
    assert!(context.used_std.is_none());
    let unread: Vec<_> = context.unread_files.iter().collect();
    assert_eq!(unread.len(), 1);
    assert_eq!((&unread[0].path, unread[0].lost), (&file, Lost::StdTypes));
}

/// A trait of the package has functions for `Command` too. The list that is written by hand does not know the own ones of
/// `Command`, so it can be either.
#[test]
fn a_record_says_whose_function_it_is() {
    let (app, records) = (package(), tempfile::tempdir().expect("a folder"));
    let known = known(records.path());
    let answers = || {
        let (graph, trees) = read(app.path(), &known);
        let (_, code) = resolve_types_and_bodies(&graph, &trees).expect("the bodies");
        let uses = code.bodies.iter().flat_map(|body| &body.uses);
        let calls = uses.filter(|one| one.path.first() == Some(&"Command"));
        let calls = calls.map(|one| {
            let is_own = |lead: &Lead| matches!(lead.to, LeadTo::Item(_));
            let text = match &one.leads {
                Answer::All(all) => match &all[..] {
                    [lead] if lead.how == How::One && is_own(lead) => "of the trait",
                    [lead] if lead.how == How::One => "of `Command`",
                    _ => "several",
                },
                Answer::AtLeast(_) => "open",
            };
            format!("{}: {text}", one.path.join("::"))
        });
        calls.collect::<Vec<_>>()
    };
    assert_eq!(answers(), ["Command::new: open", "Command::fly: open"]);
    make_record(records.path(), &read(app.path(), &known).0);
    assert_eq!(
        answers(),
        ["Command::new: of `Command`", "Command::fly: of the trait"]
    );
}
