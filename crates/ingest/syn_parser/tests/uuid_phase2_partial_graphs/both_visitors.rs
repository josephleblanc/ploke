//! Files of edition 2015 are read with `syn` 1 and a visitor of their own (`code_visitor_syn1`). The same source has to
//! give the same graph there, so that the tables of rows, whose fixtures have later editions, hold for both.

use std::fmt::Debug;
use std::path::{Path, PathBuf};

use ploke_common::fixtures_crates_dir;
use syn_parser::discovery::run_discovery_phase;
use syn_parser::parser::graph::CodeGraph;
use syn_parser::parser::{ParsedCodeGraph, analyze_files_parallel};

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("folder of a fixture") {
        let entry = entry.expect("entry");
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if from.is_dir() {
            copy(&from, &to);
        } else {
            std::fs::copy(&from, &to).expect("copied");
        }
    }
}

pub fn parsed(root: &Path) -> Vec<ParsedCodeGraph> {
    let found = run_discovery_phase(None, &[root.to_path_buf()]);
    let found = found.unwrap_or_else(|error| panic!("{error}"));
    let files = analyze_files_parallel(&found, 0).into_iter();
    let mut files: Vec<_> = files.map(|file| file.expect("the file parses")).collect();
    files.sort_by(|a, b| a.file_path.cmp(&b.file_path));
    files
}

/// The name and the folder of each fixture that is a package.
pub fn fixture_packages() -> Vec<(String, PathBuf)> {
    let folders = std::fs::read_dir(fixtures_crates_dir()).expect("fixtures");
    let folders = folders.map(|entry| entry.expect("entry").path());
    let packages = folders.filter(|folder| folder.join("Cargo.toml").exists());
    let mut packages: Vec<_> = packages
        .map(|folder| {
            (
                folder.file_name().unwrap().to_string_lossy().to_string(),
                folder,
            )
        })
        .collect();
    packages.sort();
    packages
}

/// Every node, relation and type as text, with the name of its list.
pub fn printed(graph: &CodeGraph) -> Vec<String> {
    fn list<T: Debug>(all: &mut Vec<String>, name: &str, nodes: &[T]) {
        all.extend(nodes.iter().map(|node| format!("{name} {node:#?}")));
    }
    // Without `..`, so that the compiler asks about a new list.
    let CodeGraph {
        functions,
        defined_types,
        type_graph,
        impls,
        traits,
        relations,
        modules,
        consts,
        statics,
        macros,
        use_statements,
        macro_calls,
        foreign_types,
        unread_items,
    } = graph;
    let mut all = Vec::new();
    list(&mut all, "function", functions);
    list(&mut all, "type", defined_types);
    list(&mut all, "impl", impls);
    list(&mut all, "trait", traits);
    list(&mut all, "module", modules);
    list(&mut all, "const", consts);
    list(&mut all, "static", statics);
    list(&mut all, "macro", macros);
    list(&mut all, "use", use_statements);
    list(&mut all, "macro call", macro_calls);
    list(&mut all, "foreign type", foreign_types);
    list(&mut all, "unread item", unread_items);
    list(&mut all, "relation", relations);
    // Types are found by ID, and the visitors meet them in different orders.
    let mut types = Vec::new();
    list(&mut types, "type use", type_graph);
    types.sort();
    all.extend(types);
    all
}

/// The first line that differs, with the lines before it that say where it is.
fn first_difference(new: &str, old: &str) -> String {
    let (new, old): (Vec<_>, Vec<_>) = (new.lines().collect(), old.lines().collect());
    let same = new
        .iter()
        .zip(&old)
        .take_while(|(new, old)| new == old)
        .count();
    let name = new
        .iter()
        .find(|line| line.contains(" name: "))
        .map_or("", |line| line.trim());
    let line = |lines: &[&str]| {
        lines
            .get(same)
            .map_or("nothing", |line| line.trim())
            .to_string()
    };
    let above = new[..same].last().map_or("", |line| line.trim());
    format!(
        "{} {name} .. {above}\n    syn 2: {}\n    syn 1: {}",
        new[0],
        line(&new),
        line(&old)
    )
}

#[test]
fn edition_2015_gives_the_same_graph() {
    let mut differences = Vec::new();
    let mut compared = 0;
    for (name, folder) in fixture_packages() {
        let manifest = std::fs::read_to_string(folder.join("Cargo.toml")).expect("manifest");
        // The same folder for both, because IDs are made from its path.
        let place = tempfile::tempdir().expect("folder");
        // One fixture takes versions from the manifest of the workspace.
        let workspace = ploke_common::workspace_root().join("Cargo.toml");
        std::fs::copy(workspace, place.path().join("Cargo.toml")).expect("manifest");
        let root = place.path().join(&name);
        copy(&folder, &root);
        let later = parsed(&root);
        let editions = ["2021", "2024"].map(|year| format!("edition = \"{year}\""));
        let old = editions.iter().fold(manifest.clone(), |text, edition| {
            text.replace(edition, "edition = \"2015\"")
        });
        assert_ne!(manifest, old, "{name}: no later edition in the manifest");
        std::fs::write(root.join("Cargo.toml"), old).expect("manifest");
        let first = parsed(&root);

        assert_eq!(later.len(), first.len(), "{name}: number of files");
        for (new, old) in later.iter().zip(&first) {
            let file = new.file_path.strip_prefix(&root).unwrap().display();
            let (new, old) = (printed(&new.graph), printed(&old.graph));
            compared += new.len();
            if new.len() != old.len() {
                differences.push(format!(
                    "{name}/{file}: {} and {} nodes",
                    new.len(),
                    old.len()
                ));
            }
            let unlike = new.iter().zip(&old).filter(|(new, old)| new != old);
            differences.extend(
                unlike.map(|(new, old)| format!("{name}/{file}: {}", first_difference(new, old))),
            );
        }
    }
    assert!(compared > 1000, "only {compared} nodes compared");
    let count = differences.len();
    assert!(
        differences.is_empty(),
        "{count} differences:\n{}",
        differences.join("\n")
    );
}
