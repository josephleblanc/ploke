//! `cargo xtask compare-rustc --packages <library> [<name>@<version>..]`: whether the records of outside packages have each
//! trait, type, impl, method, function and const that rustdoc sees in them, and nothing else. `library` is the source of
//! `std`. It is about the packages of the workspace in this folder, with the features of its build.
//!
//! As for `--std`, this needs `RUSTC_BOOTSTRAP=1`, and only names are compared. rustdoc sets `cfg(doc)`.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use itertools::Itertools;
use syn_parser::resolve::impls::{PackageItems, PackageRecords, StdRecord};
use syn_parser::{KnownPackages, parse_workspace};

use super::standard::{Lines, add, against, differences, lines_of};
use super::{XtaskError, failed};

/// Large ones that the code of ploke calls most, with many macros, features and generic impls.
const PACKAGES: [&str; 24] = [
    "tokio@1.52.3",
    "serde@1.0.228",
    "serde_core@1.0.228",
    "serde_json@1.0.149",
    "syn@2.0.100",
    "cozo@0.7.6",
    "ratatui@0.29.0",
    "egui@0.34.3",
    "epaint@0.34.3",
    "itertools@0.14.0",
    "petgraph@0.8.3",
    "regex@1.11.1",
    "reqwest@0.13.3",
    "uuid@1.16.0",
    "chrono@0.4.44",
    "tracing-core@0.1.36",
    "indexmap@2.14.0",
    "hashbrown@0.17.1",
    "quote@1.0.40",
    "proc-macro2@1.0.106",
    "crossterm@0.29.0",
    "http@1.3.1",
    "futures-util@0.3.31",
    "clap_builder@4.5.53",
];

/// Each difference whose cause is known, below its cause, as `tokio extra fn f`.
const EXPLAINED: &str = include_str!("packages.txt");

/// Has rustdoc write JSON, and beside it the features.
const WRAPPER: &str = r#"#!/bin/sh
case " $* " in *" --crate-name "*) ;; *) exec rustdoc "$@";; esac
echo "$*" > "$(dirname "$0")/$CARGO_PKG_NAME.arguments"
RUSTC_BOOTSTRAP=1 exec rustdoc "$@" -Zunstable-options --output-format=json --document-private-items \
    --document-hidden-items --cap-lints=allow
"#;

pub fn compare(library: &str, std: StdRecord, packages: &[&str]) -> Result<(), XtaskError> {
    let packages = match packages {
        [] => &PACKAGES[..],
        some => some,
    };
    let root = std::env::current_dir().map_err(|e| failed(".", e))?;
    let parsed = parse_workspace(&root, None).map_err(|e| failed(root.display(), e))?;
    let first = parsed
        .crates
        .first()
        .ok_or_else(|| failed(library, "no package"))?;
    let known = KnownPackages::default();
    let mut records = PackageRecords::new(&known, &first.crate_context, Some(std));
    for package in &parsed.crates {
        let context = &package.crate_context;
        let graph = package.parser_output.merged_graph.as_ref();
        let of = records.known_to(graph.ok_or_else(|| failed(&context.name, "no graph"))?);
        of.map_err(|e| failed(&context.name, e))?;
    }
    let mut own: BTreeMap<String, Vec<PackageItems>> = BTreeMap::new();
    for items in records.items() {
        own.entry(items.name.replace(' ', "@"))
            .or_default()
            .push(items);
    }

    let target = std::env::var_os("CARGO_TARGET_DIR").unwrap_or("target".into());
    let target = PathBuf::from(target);
    let work = std::path::absolute("target/compare-rustc/packages");
    let work = work.map_err(|e| failed("target", e))?;
    write_all(&work, packages)?;
    println!(
        "{:<24}{:>8}{:>10}{:>10}  macro calls not expanded",
        "package", "items", "missing", "extra"
    );
    let (mut found, mut all) = (Vec::new(), 0);
    for package in packages {
        let (name, _) = package
            .split_once('@')
            .ok_or_else(|| failed(package, "no version"))?;
        let features = features_of(&work, name)?;
        let same = own.get(*package).into_iter().flatten();
        let same = same.filter(|own| own.features == features).at_most_one();
        let Ok(Some(own)) = same else {
            let others = own.get(*package).into_iter().flatten();
            let others = others.map(|own| {
                let mut differing = own.features.symmetric_difference(&features);
                differing.join(" ")
            });
            println!(
                "{package:<24}not judged, other features: {}",
                others.collect_vec().join(" | ")
            );
            continue;
        };
        let file = target.join(format!("doc/{}.json", name.replace('-', "_")));
        let text = std::fs::read(&file).map_err(|e| failed(file.display(), e))?;
        let json = serde_json::from_slice(&text).map_err(|e| failed(file.display(), e))?;
        let (mut seen, mut lines) = (Lines::new(), Lines::new());
        add(&mut seen, lines_of(&json, &own.folder, None)?);
        add(
            &mut lines,
            own.lines.iter().filter(|line| *line != "const _").cloned(),
        );
        let differing = differences(&seen, &lines);
        let count = |what: &str| {
            differing
                .iter()
                .filter(|line| line.starts_with(what))
                .count()
        };
        let items: usize = seen.values().sum();
        println!(
            "{package:<24}{items:>8}{:>10}{:>10}  {}",
            count("missing "),
            count("extra "),
            own.unread
                .iter()
                .counts()
                .iter()
                .map(|(name, count)| format!("{name} {count}"))
                .sorted()
                .join(", "),
        );
        all += items;
        found.extend(differing.iter().map(|line| format!("{name} {line}")));
    }
    // The causes of packages that are not asked about are no news.
    let names = packages
        .iter()
        .filter_map(|package| Some(package.split_once('@')?.0));
    let names: BTreeSet<_> = names.collect();
    let explained = EXPLAINED.lines().filter(|line| {
        let name = line.split_once(' ').map_or("", |(name, _)| name);
        names.contains(name)
    });
    let unexplained = against(&found, &explained.collect_vec().join("\n"));
    println!(
        "rustdoc has {all} items. Different are {}, not explained {}",
        found.len(),
        unexplained.len()
    );
    unexplained.iter().for_each(|line| println!("{line}"));
    match unexplained.is_empty() {
        true => Ok(()),
        false => Err(XtaskError::new("a record is not what rustdoc sees")),
    }
}

/// One JSON file for each package, in `doc`.
fn write_all(work: &Path, packages: &[&str]) -> Result<(), XtaskError> {
    std::fs::create_dir_all(work).map_err(|e| failed(work.display(), e))?;
    let wrapper = work.join("rustdoc");
    std::fs::write(&wrapper, WRAPPER).map_err(|e| failed(wrapper.display(), e))?;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| failed(wrapper.display(), e))?;
    let mut cargo = Command::new("cargo");
    cargo
        .args(["doc", "--locked", "--no-deps", "--lib"])
        .args(packages.iter().flat_map(|package| ["-p", package]))
        .env("RUSTDOC", &wrapper)
        .env_remove("RUSTC_BOOTSTRAP");
    let status = cargo.status().map_err(|e| failed("cargo", e))?;
    match status.success() {
        true => Ok(()),
        false => Err(failed("cargo doc", "failed")),
    }
}

fn features_of(work: &Path, name: &str) -> Result<BTreeSet<String>, XtaskError> {
    let file = work.join(format!("{name}.arguments"));
    let text = std::fs::read_to_string(&file).map_err(|e| failed(file.display(), e))?;
    let features = text.split("feature=\"").skip(1);
    let features = features.filter_map(|rest| Some(rest.split_once('"')?.0.to_string()));
    Ok(features.collect())
}
