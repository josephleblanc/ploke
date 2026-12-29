//! Which tokens go into `tracking_hash`: the rule behind [`HashOf::Source`](syn_parser::parser::expect::HashOf).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use ploke_common::fixtures_crates_dir;
use ploke_core::TrackingHash;
use syn_parser::discovery::run_discovery_phase;
use syn_parser::parser::expect::{SourceFile, hash_of_item};
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::TypeDefNode;
use syn_parser::parser::{ParsedCodeGraph, analyze_files_parallel};

type Hashed<'a> = (&'static str, &'a str, (usize, usize), Option<TrackingHash>);

/// The kind, the name, the span and the hash of every item of a module, except files.
fn hashed(graph: &ParsedCodeGraph) -> Vec<Hashed<'_>> {
    let mut out: Vec<Hashed<'_>> = Vec::new();
    macro_rules! add {
        ($kind:literal, $nodes:expr) => {{
            for node in $nodes {
                out.push(($kind, &*node.name, node.span, node.tracking_hash));
            }
        }};
    }
    add!("fn", graph.functions());
    add!("const", graph.consts());
    add!("static", graph.statics());
    add!("trait", graph.traits());
    add!("macro", graph.macros());
    for node in graph.defined_types() {
        match node {
            TypeDefNode::Struct(node) => add!("struct", [node]),
            TypeDefNode::Enum(node) => add!("enum", [node]),
            TypeDefNode::Union(node) => add!("union", [node]),
            TypeDefNode::TypeAlias(node) => add!("type", [node]),
        }
    }
    let modules = graph.modules().iter().filter(|node| !node.is_file_based());
    let modules: Vec<_> = modules.collect();
    add!("mod", modules);
    let owners = graph
        .impls()
        .iter()
        .map(|node| (&node.methods, &node.assoc_consts, &node.assoc_types));
    let traits = graph
        .traits()
        .iter()
        .map(|node| (&node.methods, &node.assoc_consts, &node.assoc_types));
    for (methods, consts, types) in owners.chain(traits) {
        add!("method", methods);
        add!("assoc const", consts);
        add!("assoc type", types);
    }
    out
}

/// Every kind that `hashed` lists.
const KINDS: [&str; 13] = [
    "assoc const",
    "assoc type",
    "const",
    "enum",
    "fn",
    "macro",
    "method",
    "mod",
    "static",
    "struct",
    "trait",
    "type",
    "union",
];

/// The kinds of the items in a package whose hash is that of their text, and the items for which it is not.
fn compare(package: &Path) -> (BTreeSet<&'static str>, Vec<String>) {
    let found = run_discovery_phase(None, &[package.to_path_buf()]).expect("a package");
    let (mut same, mut others) = (BTreeSet::new(), Vec::new());
    for graph in analyze_files_parallel(&found, 0) {
        let graph = graph.expect("the file parses");
        let file = SourceFile::read(package, &graph.file_path, graph.crate_namespace);
        let file = file.expect("the file is there");
        for (kind, name, (start, end), hash) in hashed(&graph) {
            let expected = hash_of_item(&file.text[start..end], &file).expect("an item");
            if hash == Some(expected) {
                same.insert(kind);
            } else {
                others.push(format!("{kind} {name}"));
            }
        }
    }
    (same, others)
}

fn package(edition: &str, lib: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let manifest =
        format!("[package]\nname = \"hashes\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
    fs::create_dir(folder.path().join("src")).expect("src");
    fs::write(folder.path().join("src/lib.rs"), lib).expect("lib.rs");
    folder
}

#[test]
fn a_hash_is_that_of_the_text_in_the_fixtures() {
    let (mut kinds, mut others) = (BTreeSet::new(), Vec::new());
    for entry in fs::read_dir(fixtures_crates_dir()).expect("the fixtures") {
        let folder = entry.expect("an entry").path();
        if folder.join("Cargo.toml").exists() {
            let (same, different) = compare(&folder);
            kinds.extend(same);
            others.extend(different);
        }
    }
    assert_eq!(kinds, BTreeSet::from(KINDS));
    // Has a `cfg_attr` that applies: see `an_active_cfg_attr_adds_to_the_hash`.
    assert_eq!(others, ["mod common_file"]);
}

#[test]
fn a_hash_is_that_of_the_text_in_each_edition() {
    let lib = r#"
/// Doc.
#[derive(Debug)]
pub struct Lamp<'a, T: Clone + 'a> { // comment
    #[cfg(any())]
    off: ::std::vec::Vec<Vec<u8>>,
    pub on: &'a T,
}
pub enum Color { Red = 1, #[cfg(any())] Blue }
pub union Bits { a: u8 }
pub type Lamps<'a> = Vec<Lamp<'a, u8>>;
pub const LIMIT: u8 = 1 << 2;
pub static mut COUNT: u8 = 0;
pub trait Glow<'a>: Clone { type Out: Clone; const WATT: u8; fn glow(&'a self) -> &'a u8; }
impl<'a> Glow<'a> for u8 { type Out = u8; const WATT: u8 = 5; fn glow(&'a self) -> &'a u8 { self } }
#[macro_export]
macro_rules! lamp { ($($x:expr),*) => { $($x;)* } }
pub mod inner { #[cfg(any())] fn off() {} pub fn on() {} }
extern "C" { pub fn strlen(text: *const u8) -> usize; fn printf(format: *const u8, ...); pub static mut CURRENT: u8; }
"#;
    for edition in ["2015", "2021"] {
        let (kinds, others) = compare(package(edition, lib).path());
        assert_eq!(others, Vec::<String>::new(), "edition {edition}");
        assert_eq!(kinds, BTreeSet::from(KINDS), "edition {edition}");
    }
}

/// The hash of the only struct in `lib`, and what `hash_of_item` gives for `text` in the same file.
fn struct_hashes(lib: &str, text: &str) -> (TrackingHash, TrackingHash) {
    let folder = package("2021", lib);
    let found = run_discovery_phase(None, &[folder.path().to_path_buf()]).expect("a package");
    let mut graphs = analyze_files_parallel(&found, 0).into_iter();
    let graph = graphs.next().expect("a file").expect("it parses");
    let file = SourceFile::read(folder.path(), &graph.file_path, graph.crate_namespace);
    let hash = hash_of_item(text, &file.expect("the file is there")).expect("an item");
    match graph.defined_types() {
        [TypeDefNode::Struct(node)] => (node.tracking_hash.expect("a struct has a hash"), hash),
        other => panic!("not one struct: {other:?}"),
    }
}

#[test]
fn a_hash_covers_all_tokens_of_the_item_and_nothing_else() {
    let struct_hash = |lib| struct_hashes(lib, lib).0;
    let hash = struct_hash("struct Lamp { on: u8 }");
    let same = "// Comment.\n\nstruct Lamp { // Comment.\n    on: u8\n}";
    assert_eq!(struct_hash(same), hash);
    let others = [
        "struct Lamp { on: u8, }",
        "/// Doc.\nstruct Lamp { on: u8 }",
        "#[cfg(all())]\nstruct Lamp { on: u8 }",
        "struct Lamp { #[cfg(any())] off: u8, on: u8 }",
    ];
    for other in others {
        assert_ne!(struct_hash(other), hash, "{other}");
    }
    // Also a change in a part that is switched off.
    let changed = struct_hash("struct Lamp { #[cfg(any())] off: u16, on: u8 }");
    assert_ne!(changed, struct_hash(others[3]));
}

#[test]
fn an_active_cfg_attr_adds_to_the_hash() {
    let lib = "#[cfg_attr(all(), allow(unused))] struct Lamp;";
    let (hash, text_hash) = struct_hashes(lib, lib);
    assert_ne!(hash, text_hash);
    let added = "#[cfg_attr(all(), allow(unused))] #[allow(unused)] struct Lamp;";
    let (hash, added_hash) = struct_hashes(lib, added);
    assert_eq!(hash, added_hash);

    let inactive = "#[cfg_attr(any(), allow(unused))] struct Lamp;";
    let (hash, text_hash) = struct_hashes(inactive, inactive);
    assert_eq!(hash, text_hash);
}
