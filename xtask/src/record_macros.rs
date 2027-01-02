//! `cargo xtask record-macros [folder]`: builds the workspace in the folder, by default that of the current one, and writes down
//! what each of its procedural macros gets and makes. Reading its packages then finds the code that they make.
//!
//! The build is `cargo check --workspace --all-targets` in a target folder of its own. This program stands in for rustc: a package
//! with macros is compiled with a recorder around each of them (`record_macros/wrapper.rs`), and all else as it is.
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-recorded-macros.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cargo_metadata::{DependencyKind, Message, Metadata, MetadataCommand, Package, PackageId};
use syn_parser::parser::macro_records::{Ground, MacroSource, RecordFolder};

use crate::XtaskError;
use crate::compare_rustc::failed;

mod wrapper;

pub use wrapper::stand_in;

const USAGE: &str = "usage: cargo xtask record-macros [folder of the workspace]";

/// The packages whose macros may run.
///
/// Running a macro is running foreign code, so each maker of this says why that is allowed. There is one now: the build of the
/// workspace runs them in any case. A judgement of the source of a macro belongs here as another maker, and then
/// [`Self::from_build`] has to go.
#[derive(Debug, PartialEq, Eq)]
struct RunPermit {
    /// By name and version.
    packages: BTreeSet<String>,
}

/// One package of a [`RunPermit`].
struct Permitted<'a> {
    label: &'a str,
}

const PERMIT: &str = "permit";

impl RunPermit {
    /// Each `cargo build` of the workspace with this lock file runs these macros already.
    fn from_build(metadata: &Metadata) -> Self {
        let macros = metadata.packages.iter().filter(|it| has_macros(it));
        Self {
            packages: macros.map(label).collect(),
        }
    }

    fn for_package(&self, label: &str) -> Option<Permitted<'_>> {
        let label = self.packages.get(label)?;
        Some(Permitted { label })
    }

    /// For the processes that stand in for rustc.
    fn write(&self, folder: &Path) -> io::Result<()> {
        let lines: String = self.packages.iter().map(|it| format!("{it}\n")).collect();
        std::fs::write(folder.join(PERMIT), lines)
    }

    /// What [`Self::write`] has left in this folder.
    fn read(folder: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(folder.join(PERMIT))?;
        Ok(Self {
            packages: text.lines().map(str::to_string).collect(),
        })
    }
}

fn has_macros(package: &Package) -> bool {
    package.targets.iter().any(|target| target.is_proc_macro())
}

fn label(package: &Package) -> String {
    format!("{} {}", package.name, package.version)
}

pub fn run(arguments: Vec<String>) -> Result<(), XtaskError> {
    let folder = match &arguments[..] {
        [] => PathBuf::from("."),
        [folder] if !folder.starts_with('-') => PathBuf::from(folder),
        _ => return Err(XtaskError::new(USAGE)),
    };
    let metadata = MetadataCommand::new().current_dir(&folder).exec();
    let metadata = metadata.map_err(|e| failed("cargo metadata", e))?;
    let workspace = metadata.workspace_root.as_std_path();
    let records = RecordFolder::of(workspace);
    let records = records.ok_or_else(|| failed("the settings of Cargo", "cannot be read"))?;
    let ground = ground_of(&metadata)?;
    let macros = sources_of(&metadata)?;

    let permit = RunPermit::from_build(&metadata);
    let work = records.path().join("build");
    let shown = |e| failed(work.display(), e);
    start_anew(&work, wrapper::VERSION).map_err(shown)?;
    permit.write(&work).map_err(shown)?;
    let calls = build(&metadata, &work)?;
    // An edit during the build can be in some of the records and not in others.
    if ground != ground_of(&metadata)? || macros != sources_of(&metadata)? {
        return Err(failed("the workspace", "has changed during the build"));
    }
    for (caller, text) in &calls {
        let count = text.lines().filter(|line| line.starts_with("CALL\t"));
        println!("{caller}: {} calls", count.count());
    }
    println!(
        "{} packages with macros, {} that call them",
        macros.len(),
        calls.len()
    );
    records
        .write(ground, macros, &calls)
        .map_err(|e| failed(records.path().display(), e))
}

/// Empties the folder if something else than `version` has made what is in it.
fn start_anew(work: &Path, version: &str) -> io::Result<()> {
    let file = work.join("version");
    match std::fs::read_to_string(&file) {
        Ok(known) if known == version => return Ok(()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    match std::fs::remove_dir_all(work) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::create_dir_all(work)?;
    std::fs::write(file, version)
}

fn ground_of(metadata: &Metadata) -> Result<Ground, XtaskError> {
    let workspace = metadata.workspace_root.as_std_path();
    let asked = Command::new("rustc")
        .arg("-vV")
        .current_dir(workspace)
        .output();
    let said = asked.map_err(|e| failed("rustc", e))?.stdout;
    let said = String::from_utf8_lossy(&said).into_owned();
    let mut lines = said.lines();
    let release = lines.find_map(|line| line.strip_prefix("release: "));
    let release = release.ok_or_else(|| failed("rustc", "does not say its release"))?;
    // The features that a package gives to those that it needs are in its manifest.
    let own = metadata.packages.iter().filter(|it| it.source.is_none());
    let manifests = own.map(|package| package.manifest_path.clone().into_std_path_buf());
    Ground::of(workspace, release.to_string(), manifests)
        .map_err(|e| failed(workspace.display(), e))
}

/// The packages with macros, each with what its macros are built from.
fn sources_of(metadata: &Metadata) -> Result<BTreeMap<String, MacroSource>, XtaskError> {
    let macros = metadata.packages.iter().filter(|it| has_macros(it));
    let sources = macros.map(|package| {
        let edition = match package.edition {
            cargo_metadata::Edition::E2015 => cargo_toml::Edition::E2015,
            cargo_metadata::Edition::E2018 => cargo_toml::Edition::E2018,
            cargo_metadata::Edition::E2021 => cargo_toml::Edition::E2021,
            cargo_metadata::Edition::E2024 => cargo_toml::Edition::E2024,
            other => return Err(failed(&package.name, format!("has the edition {other}"))),
        };
        let own = own_folders(metadata, &package.id)?;
        let source = match own.is_empty() {
            true => MacroSource::download(edition),
            false => {
                MacroSource::own(edition, own).map_err(|error| failed(&package.name, error))?
            }
        };
        Ok((label(package), source))
    });
    sources.collect()
}

/// The folders of this package and of all that it is built from, without those whose text the lock file names.
fn own_folders(metadata: &Metadata, package: &PackageId) -> Result<Vec<PathBuf>, XtaskError> {
    let graph = metadata.resolve.as_ref();
    let graph = graph.ok_or_else(|| failed("cargo metadata", "has no dependencies"))?;
    let (mut left, mut seen) = (vec![package], BTreeSet::from([package]));
    let mut folders = Vec::new();
    while let Some(next) = left.pop() {
        let found = &metadata[next];
        if found.source.is_none() {
            let folder = found.manifest_path.parent().expect("a file has a folder");
            folders.push(folder.as_std_path().to_path_buf());
        }
        let node = graph.nodes.iter().find(|node| node.id == *next);
        let node = node.ok_or_else(|| failed(&found.name, "is not in the graph"))?;
        let is_built = |kind: DependencyKind| kind != DependencyKind::Development;
        for needed in &node.deps {
            if needed.dep_kinds.iter().any(|info| is_built(info.kind)) && seen.insert(&needed.pkg) {
                left.push(&needed.pkg);
            }
        }
    }
    Ok(folders)
}

/// Builds the workspace. Gives for each member that calls macros what was written down.
fn build(metadata: &Metadata, work: &Path) -> Result<BTreeMap<String, String>, XtaskError> {
    let this = std::env::current_exe().map_err(|e| failed("this program", e))?;
    let mut cargo = Command::new("cargo")
        .args(["check", "--workspace", "--all-targets"])
        .arg("--message-format=json-render-diagnostics")
        .arg("--target-dir")
        .arg(work.join("target"))
        .current_dir(&metadata.workspace_root)
        .env("RUSTC_WRAPPER", this)
        .env(wrapper::FOLDER, work)
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("RUSTC_BOOTSTRAP")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| failed("cargo", e))?;
    let output = io::BufReader::new(cargo.stdout.take().expect("it is piped"));
    // Cargo names what it did not have to build again too.
    let mut units = BTreeSet::new();
    for message in Message::parse_stream(output) {
        let message = message.map_err(|e| failed("cargo", e))?;
        let Message::CompilerArtifact(artifact) = message else {
            continue;
        };
        if !metadata.workspace_members.contains(&artifact.package_id)
            || artifact.target.is_custom_build()
        {
            continue;
        }
        let names = artifact
            .filenames
            .iter()
            .filter_map(|file| file.file_stem());
        // `libname-hash.rmeta`, or `.so` for macros.
        let unit = names.filter_map(|name| name.strip_prefix("lib")).next();
        let unit = unit.ok_or_else(|| failed(&artifact.target.name, "has no file"))?;
        units.insert((label(&metadata[&artifact.package_id]), unit.to_string()));
    }
    let status = cargo.wait().map_err(|e| failed("cargo", e))?;
    if !status.success() {
        return Err(failed("cargo check --workspace --all-targets", "failed"));
    }
    let mut calls: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (caller, unit) in units {
        let file = wrapper::record_of(work, &unit);
        let text = std::fs::read_to_string(&file).map_err(|e| failed(file.display(), e))?;
        if !text.is_empty() {
            calls.entry(caller).or_default().push(text);
        }
    }
    // The tests have most of the calls of the library once more.
    let calls = calls.into_iter().map(|(caller, texts)| {
        let mut seen = BTreeSet::new();
        let each = texts
            .iter()
            .flat_map(|text| text.split_inclusive("\nEND\n"));
        let text = each.filter(|call| seen.insert(*call)).collect();
        (caller, text)
    });
    Ok(calls.collect())
}

#[cfg(test)]
mod tests {
    use super::start_anew;

    #[test]
    fn another_recorder_starts_anew() {
        let folder = tempfile::tempdir().expect("a folder");
        let work = folder.path().join("build");
        let made = work.join("target");
        for (version, is_kept) in [("one", false), ("one", true), ("two", false), ("two", true)] {
            start_anew(&work, version).expect("a folder");
            assert_eq!(made.exists(), is_kept, "{version}");
            std::fs::create_dir_all(&made).expect("a folder");
        }
    }
}
