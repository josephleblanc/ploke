//! The entries of the list, by the paths where they are defined. rustc says these: see `xtask/reach/doors.rs`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::path::Path;
use std::process::Command;

use cargo_metadata::{MetadataCommand, Package};
use itertools::Itertools;

use super::names::{Name, is_std};
use crate::XtaskError;
use crate::compare_rustc::failed;
use crate::reach::lists::{Forbidden, plain};

const NAMED: &str = "xtask/reach/doors.rs";
const FOLDER: &str = "target/compare-rustc/doors";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Door {
    pub kind: String,
    /// As in the list.
    pub path: String,
}

#[derive(Debug, Default)]
pub struct Doors {
    defined: HashMap<String, Door>,
    /// Entries that leave no function in machine code.
    pub unseen: Vec<String>,
    /// Entries of packages or features that are not in the build.
    pub elsewhere: Vec<String>,
}

impl Doors {
    /// `root` is the folder of this repository. Entries of outside packages are asked only for programs of its own workspace.
    pub fn ask(root: &Path, forbidden: &Forbidden, with_outside: bool) -> Result<Self, XtaskError> {
        let packages = match with_outside {
            true => packages(root)?,
            false => BTreeMap::new(),
        };
        let mut said: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
        let asked = forbidden
            .entries()
            .filter_map(|(_, entry)| entry.split_once("::"));
        let asked: BTreeSet<_> = asked.map(|(package, _)| package.to_string()).collect();
        let used = packages.iter().filter(|(name, _)| asked.contains(*name));
        let used: Vec<_> = used.collect();
        // A package can be there in two versions. Each is asked once.
        let runs = used
            .iter()
            .map(|(_, versions)| versions.len())
            .max()
            .unwrap_or(1);
        for run in 0..runs {
            for line in answer(root, &used, run)?.lines() {
                let (entry, rest) = line.split_once('\t').ok_or_else(|| failed(NAMED, line))?;
                let (how, name) = rest.split_once('\t').ok_or_else(|| failed(NAMED, line))?;
                let known = said.entry(plain(entry)).or_default();
                known.insert((how.to_string(), name.to_string()));
            }
        }
        let mut doors = Self::default();
        let mut wrong = Vec::new();
        for (kind, entry) in forbidden.entries() {
            let door = Door {
                kind: kind.to_string(),
                path: entry.to_string(),
            };
            let package = entry.split("::").next().unwrap_or_default();
            if !is_std(package) && !packages.contains_key(package) {
                doors.elsewhere.push(format!("{entry}: no such package"));
                continue;
            }
            // Of a whole package the functions that it exports from another one are not here.
            if entry == package {
                doors.defined.entry(entry.to_string()).or_insert(door);
                continue;
            }
            let Some(known) = said.remove(entry) else {
                wrong.push(format!(
                    "`{entry}` is on the list, and {NAMED} does not name it"
                ));
                continue;
            };
            for (how, name) in known {
                let name = Name::read(&name);
                let path = match &how[..] {
                    "path" => name.path,
                    "trait" => match name.of_trait {
                        Some(by) => by,
                        None => {
                            wrong.push(format!(
                                "`{entry}`: `{}` is no method of a trait",
                                name.path
                            ));
                            continue;
                        }
                    },
                    "unseen" => {
                        doors.unseen.push(entry.to_string());
                        continue;
                    }
                    _ => {
                        doors.elsewhere.push(format!("{entry}: its feature is off"));
                        continue;
                    }
                };
                doors.defined.entry(plain(&path)).or_insert(door.clone());
            }
        }
        let unknown = said
            .keys()
            .map(|entry| format!("{NAMED} names `{entry}`, which is not on the list"));
        wrong.extend(unknown);
        match wrong.is_empty() {
            true => Ok(doors),
            false => Err(XtaskError::new(wrong.join("\n"))),
        }
    }

    /// The door that a function is, or is below. The longest path decides.
    pub fn of(&self, name: &Name) -> Option<&Door> {
        let by_path = |path: &str| {
            let path = plain(path);
            let mut part = &path[..];
            loop {
                if let Some(door) = self.defined.get(part) {
                    return Some(door);
                }
                part = part.rsplit_once("::")?.0;
            }
        };
        by_path(&name.path).or_else(|| by_path(&name.in_trait()?))
    }
}

type Version = (Package, BTreeSet<String>);

/// All packages of the build, by the names that code has for them, with the features that are on.
fn packages(root: &Path) -> Result<BTreeMap<String, Vec<Version>>, XtaskError> {
    let target = "x86_64-unknown-linux-gnu".to_string();
    let metadata = MetadataCommand::new()
        .current_dir(root)
        .other_options([
            "--locked".into(),
            "--offline".into(),
            "--filter-platform".into(),
            target,
        ])
        .exec()
        .map_err(|e| failed("cargo metadata", e))?;
    let resolve = metadata
        .resolve
        .as_ref()
        .ok_or_else(|| failed("cargo metadata", "no packages"))?;
    let mut packages: BTreeMap<String, Vec<Version>> = BTreeMap::new();
    for node in &resolve.nodes {
        let package = metadata[&node.id].clone();
        let features = node
            .features
            .iter()
            .map(|feature| feature.to_string())
            .collect();
        let name = package.name.replace('-', "_");
        packages.entry(name).or_default().push((package, features));
    }
    for versions in packages.values_mut() {
        versions.sort_by(|a, b| a.0.version.cmp(&b.0.version));
        let all: BTreeSet<_> = versions
            .iter()
            .flat_map(|(_, features)| features.clone())
            .collect();
        for (package, features) in versions {
            *features = all
                .iter()
                .filter(|feature| package.features.contains_key(*feature))
                .cloned()
                .collect();
        }
    }
    Ok(packages)
}

/// Builds and runs the program that names the entries. It has the versions of the workspace.
fn answer(
    root: &Path,
    used: &[(&String, &Vec<Version>)],
    run: usize,
) -> Result<String, XtaskError> {
    let folder = root.join(FOLDER);
    let mut manifest = String::from(
        "[package]\nname = \"doors\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
         [[bin]]\nname = \"doors\"\npath = \"main.rs\"\n[workspace]\n[features]\noutside = []\n\
         [profile.dev]\ndebug = false\nincremental = false\n[dependencies]\n",
    );
    for (name, versions) in used {
        let (package, features) = &versions[run.min(versions.len() - 1)];
        let features = features
            .iter()
            .map(|feature| format!("{feature:?}"))
            .join(", ");
        manifest += &format!(
            "{name} = {{ package = \"{}\", version = \"={}\", default-features = false, features = [{features}] }}\n",
            package.name, package.version
        );
    }
    let put = |from: &str, to: &str| {
        std::fs::copy(root.join(from), folder.join(to)).map_err(|e| failed(from, e))
    };
    std::fs::create_dir_all(&folder).map_err(|e| failed(FOLDER, e))?;
    // All use the same files: another one, in a thread or a program, must not change them before this has its answer.
    let alone = File::create(folder.join("in-use")).map_err(|e| failed(FOLDER, e))?;
    alone.lock().map_err(|e| failed(FOLDER, e))?;
    std::fs::write(folder.join("Cargo.toml"), manifest).map_err(|e| failed(FOLDER, e))?;
    put(NAMED, "main.rs")?;
    put("Cargo.lock", "Cargo.lock")?;
    let mut command = Command::new("cargo");
    command.args(["run", "--offline", "--quiet"]);
    if !used.is_empty() {
        command.args(["--features", "outside"]);
    }
    let output = command
        .current_dir(&folder)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_TARGET_DIR", folder.join("target"))
        .output()
        .map_err(|e| failed("cargo", e))?;
    drop(alone);
    match output.status.success() {
        true => String::from_utf8(output.stdout).map_err(|e| failed(NAMED, e)),
        false => Err(failed(NAMED, String::from_utf8_lossy(&output.stderr))),
    }
}
