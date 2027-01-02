//! `cargo xtask compare-rustc --members`: the members of the workspace in this folder, each with the features that
//! `cargo build --workspace` gives it.
//!
//! A library that also runs while others are compiled, for a procedural macro, can have other features there. The items that only
//! such a one has, or has with another signature, are counted as `elsewhere`.
//!
//! Cargo checks the workspace for this. What rustc makes of each member is kept in `target/compare-rustc/members`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use syn_parser::KnownPackages;
use syn_parser::discovery::locate_workspace_manifest;

use super::*;

/// Runs rustc, and once more for the source of a library after expansion. The first line of that file has the arguments.
/// Only the second run may act as a nightly compiler: build scripts look for that.
pub(super) const WRAPPER: &str = r#"#!/bin/sh
"$@" || exit
case " $* " in
    *" --test "*) exit 0;;
    *" --crate-type lib "*|*" --crate-type proc-macro "*) ;;
    *) exit 0;;
esac
for argument in "$@"; do
    case "$argument" in metadata=*) unit=${argument#metadata=};; esac
done
file="$(dirname "$0")/$CARGO_PKG_NAME-$unit.rs"
{ echo "// $*"; RUSTC_BOOTSTRAP=1 "$@" -Zunpretty=expanded; } > "$file.new" && mv "$file.new" "$file"
"#;

/// The library of a member as rustc has it, with these features.
pub(super) struct Expanded {
    pub(super) features: BTreeSet<String>,
    pub(super) is_test: bool,
    pub(super) text: String,
}

impl Expanded {
    fn items(&self, name: &str) -> Result<Items, XtaskError> {
        let file = syn::parse_file(&self.text).map_err(|e| failed(name, e))?;
        let mut items = Items::new();
        add_items(&file.items, "crate", &mut items)?;
        Ok(items)
    }
}

/// Has Cargo check the workspace, with `script` for each call of rustc. What that writes is in the folder. `more` stands
/// behind `cargo check --workspace`.
pub(super) fn check_workspace(
    name: &str,
    script: &str,
    more: &[&str],
) -> Result<PathBuf, XtaskError> {
    let folder = Path::new("target/compare-rustc").join(name);
    let folder = std::path::absolute(&folder).map_err(|e| failed(folder.display(), e))?;
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    let wrapper = folder.join("rustc");
    std::fs::write(&wrapper, script).map_err(|e| failed(wrapper.display(), e))?;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| failed(wrapper.display(), e))?;
    let checked = Command::new("cargo")
        .args(["check", "--workspace"])
        .args(more)
        .env("RUSTC_WORKSPACE_WRAPPER", &wrapper)
        .env_remove("RUSTC_BOOTSTRAP")
        .status();
    match checked.map_err(|e| failed("cargo", e))?.success() {
        true => Ok(folder),
        false => Err(failed("cargo check --workspace", "failed")),
    }
}

/// What rustc made of the package `name`, once for each set of features.
pub(super) fn expanded(folder: &Path, name: &str) -> Result<Vec<Expanded>, XtaskError> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|e| failed(folder.display(), e))? {
        let path = entry.map_err(|e| failed(folder.display(), e))?.path();
        let file = path.file_stem().and_then(|file| file.to_str());
        let of = file.and_then(|file| file.rsplit_once('-'));
        if of.is_none_or(|(package, _)| package != name)
            || path.extension().is_none_or(|end| end != "rs")
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
        let arguments = text.lines().next().unwrap_or_default();
        // Cargo asks rustc for the names of files so.
        if arguments.contains(" --crate-name ___ ") {
            continue;
        }
        all.push(Expanded {
            features: features_in(arguments),
            is_test: arguments.contains(" --test "),
            text,
        });
    }
    Ok(all)
}

/// Those in the arguments of rustc.
pub(super) fn features_in(arguments: &str) -> BTreeSet<String> {
    let features = arguments.split("--cfg feature=\"").skip(1);
    let features = features.filter_map(|rest| Some(rest.split_once('"')?.0.to_string()));
    features.collect()
}

/// The members of the workspace in `root`, each with its name.
pub(super) fn members(root: &Path) -> Result<Vec<(PathBuf, String)>, XtaskError> {
    let (_, manifest) = locate_workspace_manifest(root).map_err(|e| failed(root.display(), e))?;
    let members = manifest.workspace.map(|found| found.members);
    let members = members.ok_or_else(|| failed(root.display(), "no workspace"))?;
    let named = members.into_iter().map(|member| {
        let manifest = member.join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest).map_err(|e| failed(manifest.display(), e))?;
        let text: toml::Table = toml::from_str(&text).map_err(|e| failed(manifest.display(), e))?;
        let name = text
            .get("package")
            .and_then(|one| one.get("name")?.as_str());
        let name = name.ok_or_else(|| failed(manifest.display(), "no name"))?;
        Ok((member, name.to_string()))
    });
    named.collect()
}

pub(super) fn compare() -> Result<(), XtaskError> {
    let folder = check_workspace("members", WRAPPER, &[])?;
    let root = std::env::current_dir().map_err(|e| failed("this folder", e))?;
    let known = KnownPackages::default();
    let mut lines = Vec::new();
    for (member, name) in members(&root)? {
        let name = &name[..];
        let rustc = expanded(&folder, name)?;
        if rustc.is_empty() {
            lines.push(format!("{name:<20} no library"));
            continue;
        }
        let features = known.features_of_builds([(&*member, name, "")]).remove(0);
        let features = features.ok_or_else(|| failed(name, "not in the build"))?;
        // The library can also run while others are compiled, with other features
        let same = rustc.iter().find(|one| one.features == features.normal);
        let same = same.ok_or_else(|| {
            let of_rustc: Vec<_> = rustc.iter().map(|one| &one.features).collect();
            let normal = &features.normal;
            failed(
                name,
                format!("read with {normal:?}, rustc has {of_rustc:?}"),
            )
        })?;
        let items = same.items(name)?;
        let mut only_others = Items::new();
        for other in rustc.iter().filter(|one| one.features != features.normal) {
            only_others.extend(by_name(&minus(&other.items(name)?, &items)));
        }

        let ploke = ploke_items(&member)?;
        let differs = differing(&items, &ploke);
        let (items, ploke) = (by_name(&items), by_name(&ploke));
        let (derived, missing): (Vec<_>, Vec<_>) = minus(&items, &ploke)
            .into_iter()
            .partition(|(item, _)| item.ends_with(DERIVED));
        let extra: Vec<_> = minus(&ploke, &items).into_iter().collect();
        for (sign, items) in [("missing", &missing), ("extra", &extra)] {
            for (item, count) in items {
                println!("{name}\t{sign}\t{count}\t{item}");
            }
        }
        // ploke has no word for these: the graph is that of one set of features
        for (item, count) in &only_others {
            println!("{name}\telsewhere\t{count}\t{item}");
        }
        for (item, rustc, ploke) in &differs {
            println!("{name}\tdiffers\t{item}\t{rustc}\t{ploke}");
        }
        let count = |items: &[(String, usize)]| items.iter().map(|(_, count)| count).sum::<usize>();
        lines.push(format!(
            "{name:<20} {:>6} {:>6} {:>8} {:>8} {:>6} {:>8} {:>9}",
            items.values().sum::<usize>(),
            ploke.values().sum::<usize>(),
            count(&derived),
            count(&missing),
            count(&extra),
            differs.len(),
            only_others.values().sum::<usize>(),
        ));
    }
    println!(
        "{:<20} {:>6} {:>6} {:>8} {:>8} {:>6} {:>8} {:>9}",
        "crate", "rustc", "ploke", "derived", "missing", "extra", "differs", "elsewhere"
    );
    lines.iter().for_each(|line| println!("{line}"));
    Ok(())
}
