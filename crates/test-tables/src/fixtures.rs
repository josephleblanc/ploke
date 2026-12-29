//! The fixture packages, each parsed once in a test program and shared read-only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ploke_common::fixtures_crates_dir;
use syn_parser::discovery::run_discovery_phase;
use syn_parser::parser::expect::SourceFile;
use syn_parser::parser::{ParsedCodeGraph, analyze_files_parallel};
use syn_parser::resolve::module_tree::ModuleTree;

use crate::ledger::names;

/// One value for each fixture, made when a test first asks for it and kept until the program ends.
///
/// A test that writes to the value needs one of its own.
pub struct PerFixture<T: 'static> {
    make: fn(&str) -> T,
    values: Mutex<BTreeMap<String, &'static OnceLock<T>>>,
}

impl<T> PerFixture<T> {
    pub const fn new(make: fn(&str) -> T) -> Self {
        Self {
            make,
            values: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn get(&self, fixture: &str) -> &'static T {
        // Two fixtures can be made at the same time: the map is only locked to find the place of the value.
        let place: &'static OnceLock<T> = *self
            .values
            .lock()
            .expect("nothing panics with the map locked")
            .entry(fixture.to_string())
            .or_insert_with(|| Box::leak(Box::default()));
        place.get_or_init(|| (self.make)(fixture))
    }
}

/// The files of a package in `tests/fixture_crates`, each parsed by itself.
pub fn parsed_fixture(name: &str) -> &'static [ParsedCodeGraph] {
    static PARSED: PerFixture<Vec<ParsedCodeGraph>> = PerFixture::new(parse_fixture);
    PARSED.get(name)
}

fn parse_fixture(name: &str) -> Vec<ParsedCodeGraph> {
    let package = fixtures_crates_dir().join(name);
    let found = run_discovery_phase(None, &[package])
        .unwrap_or_else(|error| panic!("discovery of the fixture {name}: {error:?}"));
    let files = analyze_files_parallel(&found, 0).into_iter();
    files
        .map(|file| file.unwrap_or_else(|error| panic!("a file of the fixture {name}: {error:?}")))
        .collect()
}

/// The package as it is stored: its files in one graph, and the module tree of each target.
pub fn merged_fixture(name: &str) -> &'static (ParsedCodeGraph, Vec<ModuleTree>) {
    static MERGED: PerFixture<(ParsedCodeGraph, Vec<ModuleTree>)> = PerFixture::new(|name| {
        ParsedCodeGraph::merge_targets(parsed_fixture(name).to_vec())
            .unwrap_or_else(|error| panic!("merging the fixture {name}: {error:?}"))
    });
    MERGED.get(name)
}

/// The packages directly in `tests/fixture_crates`, by the name of their folder.
pub fn fixture_names() -> Vec<String> {
    let folders = std::fs::read_dir(fixtures_crates_dir()).expect("the fixtures");
    let folders = folders.map(|entry| entry.expect("an entry"));
    let packages = folders.filter(|entry| entry.path().join("Cargo.toml").exists());
    let names = packages.map(|entry| entry.file_name().into_string().expect("a UTF-8 name"));
    let mut names: Vec<_> = names.collect();
    names.sort();
    names
}

/// A file of a fixture, with its text and what was parsed from it.
pub struct FixtureFile {
    /// From the root of the repository.
    pub path: PathBuf,
    pub graph: &'static ParsedCodeGraph,
    pub source: SourceFile,
}

impl FixtureFile {
    pub fn open(fixture: &str, file: &str) -> Self {
        let path = fixtures_crates_dir().join(fixture).join(file);
        let graph = parsed_fixture(fixture)
            .iter()
            .find(|graph| graph.file_path == path)
            .unwrap_or_else(|| panic!("{} was not parsed", path.display()));
        Self::of_graph(fixture, graph)
    }

    /// `graph` is one of [`parsed_fixture`].
    pub fn of_graph(fixture: &str, graph: &'static ParsedCodeGraph) -> Self {
        let package = fixtures_crates_dir().join(fixture);
        let path = &graph.file_path;
        let file = path.strip_prefix(&package).expect("a file of the fixture");
        let source = SourceFile::read(&package, path, graph.crate_namespace);
        let mut source = source.unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        source.names = names(graph, &source.text);
        Self {
            path: Path::new("tests/fixture_crates").join(fixture).join(file),
            graph,
            source,
        }
    }
}
