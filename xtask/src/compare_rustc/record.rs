//! What rustc sees in a package: its items after macro expansion and `cfg`, with their origins.
//!
//! The lists are saved in `tests/rustc_items`, so that comparing compiles nothing. Making them
//! needs the `rustc-dev` component of the installed compiler, since only rustc knows which macro
//! wrote an item. See `driver.rs`.

use std::collections::BTreeMap;
use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::Lines;

use quote::ToTokens;
use tempfile::TempDir;

use super::origin::Origin;
use super::{SAVED, failed, labels, package_dir};
use crate::error::XtaskError;

const DRIVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/compare_rustc/driver.rs");
/// Marks the one call of rustc that the driver takes over. It also ends that call after expansion.
const MARK: &str = "-Zno-analysis";
/// Starts the line with the origin of the items below it.
const ORIGIN: &str = "= ";

/// How often each item occurs, for each origin. An item is its kind and path, such as
/// `fn crate::a::b`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recorded(BTreeMap<String, BTreeMap<Origin, usize>>);

impl Recorded {
    fn add(&mut self, item: String, origin: Origin, count: usize) {
        *self.0.entry(item).or_default().entry(origin).or_default() += count;
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &BTreeMap<Origin, usize>)> {
        self.0
            .iter()
            .map(|(item, origins)| (item.as_str(), origins))
    }

    pub fn total(&self) -> usize {
        self.0.values().flat_map(BTreeMap::values).sum()
    }

    /// The saved list of a package.
    pub fn read(package: &str) -> Result<Self, XtaskError> {
        let path = Path::new(SAVED).join(format!("{package}.txt"));
        let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
        Self::parse(&text).map_err(|e| failed(path.display(), e))
    }

    pub fn parse(text: &str) -> Result<Self, XtaskError> {
        let mut recorded = Self::default();
        let mut origin = None;
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            if let Some(text) = line.strip_prefix(ORIGIN) {
                origin = Some(text.parse::<Origin>().map_err(|e| failed(line, e))?);
                continue;
            }
            let (count, item) = line
                .split_once(' ')
                .and_then(|(count, item)| Some((count.parse().ok()?, item)))
                .ok_or_else(|| failed(line, "cannot read this line"))?;
            let origin = origin
                .clone()
                .ok_or_else(|| failed(line, "no origin above"))?;
            recorded.add(item.to_string(), origin, count);
        }
        Ok(recorded)
    }
}

impl fmt::Display for Recorded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut sections: BTreeMap<&Origin, Vec<(&str, usize)>> = BTreeMap::new();
        for (item, origins) in self.iter() {
            for (origin, count) in origins {
                sections.entry(origin).or_default().push((item, *count));
            }
        }
        for (origin, items) in sections {
            writeln!(f, "{ORIGIN}{origin}")?;
            for (item, count) in items {
                writeln!(f, "{count} {item}")?;
            }
        }
        Ok(())
    }
}

/// A rustc that stops after expansion and says where each item comes from.
pub struct Recorder {
    work: TempDir,
}

impl Recorder {
    pub fn build() -> Result<Self, XtaskError> {
        let work = tempfile::tempdir().map_err(|e| failed("temporary folder", e))?;
        let compiler = Command::new("rustc").args(["--print", "sysroot"]).output();
        let compiler = compiler.map_err(|e| failed("rustc", e))?.stdout;
        let compiler = String::from_utf8(compiler).map_err(|e| failed("rustc", e))?;
        let compiler = compiler.trim();
        let driver = work.path().join("driver");
        // `RUSTC_BOOTSTRAP` makes a stable compiler accept what is otherwise for nightly ones.
        let built = Command::new("rustc")
            .args(["--edition", "2024", "-L"])
            .arg(format!("native={compiler}/lib"))
            .args([DRIVER, "-o"])
            .arg(&driver)
            .env("RUSTC_BOOTSTRAP", "1")
            .output()
            .map_err(|e| failed("rustc", e))?;
        if !built.status.success() {
            return Err(XtaskError::validation(format!(
                "{DRIVER} did not compile: {}",
                String::from_utf8_lossy(&built.stderr)
            ))
            .with_recovery(
                "It needs `rustup component add rustc-dev`, and follows the rustc that is installed",
            ));
        }
        // Build scripts look for a nightly compiler and set other `cfg`s, so only the call that
        // records may act as one.
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *{MARK}*) shift\n\
             export RUSTC_BOOTSTRAP=1 LD_LIBRARY_PATH='{compiler}/lib'\n\
             exec '{}' --sysroot '{compiler}' \"$@\";; esac\nexec \"$@\"\n",
            driver.display()
        );
        let wrapper = work.path().join("rustc");
        std::fs::write(&wrapper, script).map_err(|e| failed(wrapper.display(), e))?;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| failed(wrapper.display(), e))?;
        Ok(Self { work })
    }

    /// Records a published package and saves its list.
    pub fn save(&self, package: &str) -> Result<(), XtaskError> {
        let recorded = self.record(&package_dir(package)?)?;
        let version = Command::new("rustc").arg("--version").output();
        let version = version.map_err(|e| failed("rustc", e))?.stdout;
        let version = String::from_utf8_lossy(&version);
        let text =
            format!("# Library of {package}, default features, expanded by {version}{recorded}");
        let path = Path::new(SAVED).join(format!("{package}.txt"));
        std::fs::write(&path, text).map_err(|e| failed(path.display(), e))?;
        println!("{}: {} items", path.display(), recorded.total());
        Ok(())
    }

    /// The items of the package in this folder, of its library with the default features.
    pub fn record(&self, source: &Path) -> Result<Recorded, XtaskError> {
        let package = source.display();
        let folder = tempfile::tempdir_in(&self.work).map_err(|e| failed(&package, e))?;
        let copy = copy_package(source, folder.path())?;
        let output = Command::new("cargo")
            .args(["rustc", "--lib", "--", MARK])
            .current_dir(&copy)
            .env("RUSTC_WORKSPACE_WRAPPER", self.work.path().join("rustc"))
            .env("PLOKE_RECORD", folder.path())
            .env_remove("RUSTC_BOOTSTRAP")
            // Set but empty, it wins over every other source of flags. The driver relies on that:
            // a `--cfg` that is no feature then comes from the build script.
            .env("CARGO_ENCODED_RUSTFLAGS", "")
            .env("CARGO_TARGET_DIR", self.work.path().join("target"))
            .output()
            .map_err(|e| failed("cargo", e))?;
        if !output.status.success() {
            return Err(failed(&package, String::from_utf8_lossy(&output.stderr)));
        }
        let read = |name: &str| {
            let text = std::fs::read_to_string(folder.path().join(name));
            text.map_err(|e| failed(format!("{package}: {name}"), e))
        };
        let (expanded, origins) = (read("expanded.rs")?, read("origins")?);
        let file = syn::parse_file(&expanded).map_err(|e| failed(&package, e))?;
        let mut listing = Listing {
            origins: origins.lines(),
            recorded: Recorded::default(),
        };
        listing.items(&file.items, "crate")?;
        match listing.origins.next() {
            Some(line) => Err(failed(line, "rustc names an item that its source lacks")),
            None => Ok(listing.recorded),
        }
    }
}

/// Copies a package so that it builds alone, and returns the folder.
fn copy_package(source: &Path, into: &Path) -> Result<PathBuf, XtaskError> {
    let copy = into.join("package");
    let copied = Command::new("cp").arg("-r").args([source, &copy]).status();
    if !copied.map_err(|e| failed("cp", e))?.success() {
        return Err(failed(source.display(), "could not be copied"));
    }
    let manifest = copy.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).map_err(|e| failed(manifest.display(), e))?;
    let text = without_test_packages(&text).map_err(|e| failed(manifest.display(), e))?;
    std::fs::write(&manifest, text).map_err(|e| failed(manifest.display(), e))?;
    let _ = std::fs::remove_file(copy.join("Cargo.lock"));
    Ok(copy)
}

/// The manifest without the packages that only tests use, which would have to be downloaded.
pub fn without_test_packages(manifest: &str) -> Result<String, toml::de::Error> {
    let mut manifest: toml::Table = toml::from_str(manifest)?;
    let mut removed: Vec<toml::Value> = manifest.remove("dev-dependencies").into_iter().collect();
    let targets = manifest
        .get_mut("target")
        .and_then(|value| value.as_table_mut());
    for (_, target) in targets.into_iter().flatten() {
        let target = target.as_table_mut();
        removed.extend(target.and_then(|target| target.remove("dev-dependencies")));
    }
    // A feature may turn on a feature of such a package, as `package/feature`.
    let removed: Vec<_> = removed
        .iter()
        .filter_map(|value| value.as_table())
        .collect();
    let features = manifest
        .get_mut("features")
        .and_then(|value| value.as_table_mut());
    for (_, enabled) in features.into_iter().flatten() {
        if let Some(enabled) = enabled.as_array_mut() {
            enabled.retain(|feature| {
                let package = feature.as_str().and_then(|feature| feature.split_once('/'));
                !package.is_some_and(|(package, _)| {
                    removed.iter().any(|removed| removed.contains_key(package))
                })
            });
        }
    }
    // Otherwise Cargo looks for a workspace in the folders above.
    manifest.insert("workspace".to_string(), toml::Table::new().into());
    Ok(manifest.to_string())
}

/// Pairs the items of the expanded source with the driver's lines, which have the same order.
struct Listing<'a> {
    origins: Lines<'a>,
    recorded: Recorded,
}

impl Listing<'_> {
    fn add(&mut self, kind: &str, name: &str, path: String) -> Result<(), XtaskError> {
        let line = self.origins.next().unwrap_or_default();
        let origin = match line.split('\t').collect::<Vec<_>>()[..] {
            [its_kind, its_name, origin] if (its_kind, its_name) == (kind, name) => origin,
            _ => {
                let problem = format!("rustc's list has `{line}` at the place of `{kind} {path}`");
                return Err(failed("different order", problem));
            }
        };
        let origin = origin.parse().map_err(|e| failed(line, e))?;
        self.recorded.add(format!("{kind} {path}"), origin, 1);
        Ok(())
    }

    fn items(&mut self, items: &[syn::Item], module: &str) -> Result<(), XtaskError> {
        for item in items {
            let (kind, name) = match item {
                syn::Item::Const(item) => ("const", &item.ident),
                syn::Item::Enum(item) => ("enum", &item.ident),
                syn::Item::Fn(item) => ("fn", &item.sig.ident),
                syn::Item::Static(item) => ("static", &item.ident),
                syn::Item::Struct(item) => ("struct", &item.ident),
                syn::Item::Type(item) => ("type", &item.ident),
                syn::Item::Union(item) => ("union", &item.ident),
                syn::Item::Mod(item) => ("mod", &item.ident),
                syn::Item::Trait(item) => ("trait", &item.ident),
                syn::Item::Macro(item) => match &item.ident {
                    Some(name) => ("macro", name),
                    None => {
                        let text = item.to_token_stream().to_string();
                        let problem = format!("macro call left after expansion: {text}");
                        return Err(failed(module, problem));
                    }
                },
                syn::Item::Impl(item) => {
                    let label = labels::of_source(item);
                    self.add("impl", "", format!("{module}::{label}"))?;
                    for part in &item.items {
                        let (kind, name) = match part {
                            syn::ImplItem::Const(part) => ("assoc const", &part.ident),
                            syn::ImplItem::Fn(part) => ("method", &part.sig.ident),
                            syn::ImplItem::Type(part) => ("assoc type", &part.ident),
                            other => return Err(not_known(module, other)),
                        };
                        let path = format!("{module}::{label}::{name}");
                        self.add(kind, &name.to_string(), path)?;
                    }
                    continue;
                }
                syn::Item::ForeignMod(item) => {
                    for part in &item.items {
                        let (kind, name) = match part {
                            syn::ForeignItem::Fn(part) => ("fn", &part.sig.ident),
                            syn::ForeignItem::Static(part) => ("static", &part.ident),
                            syn::ForeignItem::Type(part) => ("extern type", &part.ident),
                            other => return Err(not_known(module, other)),
                        };
                        self.add(kind, &name.to_string(), format!("{module}::{name}"))?;
                    }
                    continue;
                }
                syn::Item::Use(_) | syn::Item::ExternCrate(_) => continue,
                other => return Err(not_known(module, other)),
            };
            let path = format!("{module}::{name}");
            self.add(kind, &name.to_string(), path.clone())?;
            match item {
                syn::Item::Mod(item) => {
                    let (_, items) = item
                        .content
                        .as_ref()
                        .ok_or_else(|| failed(&path, "a module without a body after expansion"))?;
                    self.items(items, &path)?;
                }
                syn::Item::Trait(item) => {
                    for part in &item.items {
                        let (kind, name) = match part {
                            syn::TraitItem::Const(part) => ("assoc const", &part.ident),
                            syn::TraitItem::Fn(part) => ("method", &part.sig.ident),
                            syn::TraitItem::Type(part) => ("assoc type", &part.ident),
                            other => return Err(not_known(module, other)),
                        };
                        self.add(kind, &name.to_string(), format!("{path}::{name}"))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn not_known(module: &str, item: &impl ToTokens) -> XtaskError {
    let text = item.to_token_stream();
    failed(module, format!("`syn` cannot read this item: {text}"))
}
