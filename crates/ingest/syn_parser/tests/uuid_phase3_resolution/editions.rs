//! Edition 2015 has a visitor of its own, `code_visitor_syn1.rs`. For source that means the same in every edition it has to
//! give the same graph as `code_visitor.rs`.
//!
//! Before this file, only small texts written for it went through both: type syntax, hashes, macro calls, `extern` blocks.
//! Here a copy of each fixture is parsed with its own edition and then with 2015. So what the tables and `file_relations.rs`
//! say about a fixture holds for both visitors, except for what is listed here.

use std::collections::BTreeSet;
use std::path::Path;

use ploke_common::fixtures_crates_dir;
use ploke_test_tables::fixtures::{FixtureFile, fixture_names};
use ploke_test_tables::graphs::{self, Contents};
use ploke_test_tables::names::Names;
use ploke_test_tables::{parsed_fixture, relations};
use serde_json::json;
use syn_parser::discovery::run_discovery_phase;
use syn_parser::parser::analyze_files_parallel;
use syn_parser::parser::graph::CodeGraph;
use syn_parser::parser::relations::SyntacticRelation::ImportedBy;
use syn_parser::{ModuleTree, ParsedCodeGraph};

/// A value that the visitor for 2015 has wrong. For the trait of an impl, see [`with_named_traits`].
struct Fault {
    file: &'static str,
    /// How the item starts in the message.
    item: &'static str,
    path: &'static str,
    reason: &'static str,
}

const TYPED_SELF: &str = "`self` with a type is not taken for a receiver";
const FAULTS: &[Fault] = &[
    // `fn boxed(self: Box<Self>)`
    Fault {
        file: "fixture_rare_items/src/parts.rs",
        item: "impls: impl<'a, T, const N: usize> Holder<'a, T, N>",
        path: "methods[3].parameters[0].is_self",
        reason: TYPED_SELF,
    },
    // `fn in_full(self: &mut Self)`
    Fault {
        file: "fixture_rare_items/src/parts.rs",
        item: "impls: impl<'a, T, const N: usize> Holder<'a, T, N>",
        path: "methods[5].parameters[0].is_self",
        reason: TYPED_SELF,
    },
];

/// Words that `syn` 1 does not know. Both editions get the file with blanks in their place, so that the rest is compared.
///
/// `safe` is an error. For `unsafe`, see [`an_unsafe_extern_block_is_lost_in_edition_2015`].
const UNKNOWN_WORDS: &[(&str, &str, &str)] = &[
    ("fixture_rare_items/src/functions.rs", "safe", "safe fn"),
    (
        "fixture_rare_items/src/functions.rs",
        "unsafe",
        "unsafe extern \"C\" {",
    ),
    (
        "fixture_rare_items/src/macro_calls.rs",
        "unsafe",
        "unsafe extern \"C\" {",
    ),
    (
        "fixture_rare_items/src/stray.rs",
        "unsafe",
        "unsafe extern \"C\" {",
    ),
    ("fixture_rare_items/src/values.rs", "safe", "safe static"),
    (
        "fixture_rare_items/src/values.rs",
        "unsafe",
        "unsafe extern \"C\" {",
    ),
];

/// Imports in inner modules whose path starts with no keyword. From 2018 on it starts in the module, and in 2015 in the root
/// of the crate, where these names are not. So no link is right in 2015.
const FROM_ROOT: &[(&str, &str)] = &[
    ("fixture_edge_cases", "use utils::Helper as UtilityHelper"),
    ("fixture_edge_cases", "use restricted::RestrictedItem"),
    (
        "fixture_spp_edge_cases_no_cfg",
        "use b::c::func as pub_func",
    ),
    ("fixture_spp_edge_cases_no_cfg", "use b::c::func"),
    ("fixture_spp_edge_cases_no_cfg", "use c::func"),
    (
        "fixture_spp_edge_cases_no_cfg",
        "use b_private::c::func as priv_func",
    ),
];

/// Only the visitor for 2015 can read this, so it tells which of them ran.
const ONLY_2015: &str = "struct Bare(Box<Fn() + Send>);";

/// A package parsed with one edition.
struct Parsed {
    files: Vec<ParsedCodeGraph>,
    trees: Vec<ModuleTree>,
}

fn parse(package: &Path) -> Parsed {
    let found = run_discovery_phase(None, &[package.to_path_buf()]);
    let found = found.unwrap_or_else(|error| panic!("{}: {error:?}", package.display()));
    let files = analyze_files_parallel(&found, 0).into_iter();
    let files = files.map(|file| file.unwrap_or_else(|error| panic!("{error:?}")));
    let mut files: Vec<_> = files.collect();
    files.sort_by(|one, two| one.file_path.cmp(&two.file_path));
    let merged = ParsedCodeGraph::merge_targets(files.clone());
    let (_, trees) = merged.unwrap_or_else(|error| panic!("{}: {error:?}", package.display()));
    Parsed { files, trees }
}

/// The package with its own edition and with 2015.
fn parse_twice(fixture: &str) -> (Parsed, Parsed) {
    let folder = tempfile::tempdir().expect("a folder");
    let package = folder.path().join(fixture);
    copy(&fixtures_crates_dir().join(fixture), &package);
    for (file, word, place) in UNKNOWN_WORDS {
        if let Ok(file) = Path::new(file).strip_prefix(fixture) {
            let blank = place.replacen(word, &" ".repeat(word.len()), 1);
            replace(&package.join(file), place, &blank);
        }
    }
    let manifest = package.join("Cargo.toml");
    if fixture == "fixture_path_resolution" {
        // The copy has no workspace around it.
        replace(&manifest, "workspace = true", "version = \"1\"");
    }
    let own = parse(&package);

    let text = std::fs::read_to_string(&manifest).expect("a manifest");
    let edition = text
        .lines()
        .find(|line| line.starts_with("edition"))
        .expect("an edition");
    replace(&manifest, edition, "edition = \"2015\"");
    let bare = package.join("src/only_2015.rs");
    std::fs::write(&bare, ONLY_2015).expect("a file");
    let mut old = parse(&package);
    let count = old.files.len();
    old.files.retain(|file| file.file_path != bare);
    assert_eq!(
        old.files.len(),
        count - 1,
        "{fixture}: the file for 2015 is parsed"
    );
    (own, old)
}

fn replace(file: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(file).expect("a file of the fixture");
    assert!(text.contains(from), "{} has no `{from}`", file.display());
    std::fs::write(file, text.replace(from, to)).expect("a copy");
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("a new folder");
    for entry in std::fs::read_dir(from).expect("a folder of a fixture") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        match entry.file_type().expect("a type").is_dir() {
            true => copy(&entry.path(), &target),
            false => drop(std::fs::copy(entry.path(), target).expect("a copy")),
        }
    }
}

/// The names are those of the fixture itself, whose items have the same IDs.
fn names(fixture: &str) -> Names {
    let mut names = Names::default();
    for graph in parsed_fixture(fixture) {
        names.add_file(&FixtureFile::of_graph(fixture, graph));
    }
    names
}

/// `old` with the trait of each impl as a type with a name.
///
/// This is a known fault: the visitor for 2015 makes a trait bound of `Tr` in `impl Tr for S`, and the other one a named
/// type, so that the same source has other types.
fn with_named_traits(own: &CodeGraph, old: &CodeGraph) -> CodeGraph {
    let mut value = serde_json::to_value(old).expect("a graph can be written");
    for (index, node) in old.impls.iter().enumerate() {
        let own = own.impls.iter().find(|own| own.id == node.id);
        let Some((new, old)) = own.and_then(|own| own.trait_type.zip(node.trait_type)) else {
            continue;
        };
        let (new, old) = (json!(new), json!(old));
        let [new_id, old_id] = [&new["Named"], &old["TraitBound"]];
        let is_fault = !new_id.is_null() && !old_id.is_null();
        assert!(
            is_fault,
            "the types are {new} and {old}. If they are equal now, remove this"
        );
        let types = value["type_graph"].as_array_mut().expect("a list");
        let mut bounds = types
            .iter_mut()
            .filter(|node| node["TraitBound"]["id"] == *old_id);
        let bound = bounds.next().expect("the type of the trait");
        let mut named = bound["TraitBound"].take();
        named["id"] = new_id.clone();
        *bound = json!({ "Named": named });
        value["impls"][index]["trait_type"] = new;
    }
    serde_json::from_value::<CodeGraph>(value).expect("a graph")
}

#[test]
fn both_visitors_give_the_same_graph() {
    let mut messages = String::new();
    for fixture in fixture_names() {
        let (own, old) = parse_twice(&fixture);
        let names = names(&fixture);
        assert_eq!(own.files.len(), old.files.len(), "{fixture}");
        for (own, old) in own.files.iter().zip(&old.files) {
            assert_eq!(own.file_path, old.file_path);
            assert_eq!(own.undecided_cfgs, old.undecided_cfgs);
            let file = own
                .file_path
                .ancestors()
                .find(|path| path.ends_with(&fixture));
            let file = file.and_then(Path::parent).expect("the folder of the copy");
            let file = own
                .file_path
                .strip_prefix(file)
                .expect("a file of the copy");
            let found = Contents::of([&with_named_traits(&own.graph, &old.graph)]);
            let mut found = Contents::of([&own.graph]).differences(&found, &names);
            for fault in FAULTS.iter().filter(|fault| file.ends_with(fault.file)) {
                let count = found.len();
                found.retain(|one| {
                    !one.item.starts_with(fault.item) || one.value.path != fault.path
                });
                let message = "is no longer there, so remove it from `FAULTS`";
                assert_eq!(count - found.len(), 1, "`{}` {message}", fault.reason);
            }
            messages += &graphs::message(&found);
        }
    }
    assert!(messages.is_empty(), "\n{messages}");
}

#[test]
fn both_editions_link_the_same_modules_and_imports() {
    let mut messages = String::new();
    for fixture in fixture_names() {
        let (own, old) = parse_twice(&fixture);
        assert_eq!(own.trees.len(), old.trees.len(), "{fixture}");
        let names = names(&fixture);
        for own in &own.trees {
            let old = old.trees.iter().find(|old| old.root() == own.root());
            let [own, old] = [own, old.expect("a tree of the target")]
                .map(|tree| tree.tree_relations().iter().map(|relation| *relation.rel()));
            let own: BTreeSet<_> = own.collect();
            let mut wrong = relations::compare(own, old);
            let meant = FROM_ROOT.iter().filter(|(package, _)| *package == fixture);
            for (_, import) in meant {
                let count = wrong.len();
                wrong.retain(|one| {
                    let is_lost = matches!(one.relation, ImportedBy { .. }) && one.found == 0;
                    let name = names.of(one.relation.target());
                    !(is_lost && name.starts_with(&format!("{import} (")))
                });
                assert_ne!(count, wrong.len(), "`{import}` is linked in both editions");
            }
            messages += &relations::message(&wrong, &names);
        }
    }
    assert!(messages.is_empty(), "\n{messages}");
}

/// A known fault: Rust has `unsafe extern` in every edition, but `syn` 1 gives the block back as plain tokens. The visitor
/// for 2015 leaves it out with everything in it, and nothing tells.
#[test]
fn an_unsafe_extern_block_is_lost_in_edition_2015() {
    let functions = |edition: &str| {
        let package = tempfile::tempdir().expect("a folder");
        let manifest = format!(
            "[package]\nname = \"foreign\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n"
        );
        std::fs::write(package.path().join("Cargo.toml"), manifest).expect("a manifest");
        std::fs::create_dir(package.path().join("src")).expect("a folder");
        let text = "unsafe extern \"C\" { fn length(); }";
        std::fs::write(package.path().join("src/lib.rs"), text).expect("a file");
        parse(package.path()).files[0].graph.functions.len()
    };
    assert_eq!(functions("2021"), 1);
    assert_eq!(functions("2015"), 0, "the right number is 1");
}
