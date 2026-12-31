//! What the process does that makes the records of all packages.

use std::{collections::BTreeMap, path::Path, time::SystemTime};

use super::{
    super::{NoRecord, process::make},
    in_folder::built_with,
    packages::{download, locked},
    *,
};
use crate::{
    KnownPackages,
    discovery::run_discovery_phase,
    parser::{Unrecorded, std_source::StdRecords},
};

/// The records in `folder`, each with the time when it was made.
fn records_in(folder: &Path) -> BTreeMap<String, SystemTime> {
    let files = std::fs::read_dir(folder).expect("the folder").flatten();
    let files = files.map(|file| {
        let name = file.file_name().into_string().expect("a name");
        let made = file.metadata().and_then(|file| file.modified());
        (name, made.expect("a time"))
    });
    files.filter(|(name, _)| name != "lock").collect()
}

#[test]
fn all_that_can_be_made_is_made_once() {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    let home = folder.join("cargo");
    download(&home, "low", &[], "", "pub struct Lamp;");
    download(&home, "good", &["low = \"1\""], "", "pub use low::Lamp;");
    download(&home, "broken", &[], "", "pub struct {");
    download(&home, "above", &["broken = \"1\""], "", "pub struct Fog;");

    let app = folder.join("app");
    for (name, uses) in [("one", "good"), ("two", "above")] {
        let root = app.join(name);
        std::fs::create_dir_all(root.join("src")).expect("a folder");
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             [dependencies]\n{uses} = \"1\"\n"
        );
        std::fs::write(root.join("Cargo.toml"), manifest).expect("a file");
        // The code of the workspace itself is not read.
        std::fs::write(root.join("src/lib.rs"), "fn {").expect("a file");
    }
    let manifest = "[workspace]\nresolver = \"2\"\nmembers = [\"one\", \"two\"]\n";
    std::fs::write(app.join("Cargo.toml"), manifest).expect("a file");
    let own = |name: &str, uses: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\ndependencies = [\"{uses}\"]\n"
        )
    };
    let lock = [
        "version = 4\n".to_string(),
        locked("above", "\"broken\""),
        locked("broken", ""),
        locked("good", "\"low\""),
        locked("low", ""),
        own("one", "good"),
        own("two", "above"),
    ];
    std::fs::write(app.join("Cargo.lock"), lock.concat()).expect("a file");
    built_with(&app, "abc");

    let one = app.join("one");
    let found = run_discovery_phase(None, std::slice::from_ref(&one)).expect("the package");
    let version = found.crate_contexts[&one].std_version.as_ref();
    let std = folder.join("std");
    let (_source, small) = small_source();
    let made = StdRecord::make(&std, version.expect("a toolchain"), &small);
    made.unwrap_or_else(|error| panic!("{error}"));
    let known = KnownPackages::in_home(home).with_std(StdRecords::in_folder(std));

    let kept = folder.join("kept");
    let run = || {
        let missing = make(&app, &known, &kept).expect("records");
        let [NoRecord { from, name, why }] = &missing[..] else {
            panic!("{missing:?}");
        };
        assert_eq!((&from[..], &name[..]), ("above", "broken"));
        assert!(matches!(why, Unrecorded::Refused(_)), "{why:?}");
        records_in(&kept)
    };
    let first = run();
    assert_eq!(first.len(), 3, "{first:?}");
    assert_eq!(run(), first);

    // Stopped while it wrote one of them.
    let lost = first.keys().next().expect("a record");
    let path = kept.join(lost);
    std::fs::rename(&path, kept.join(format!("{lost}.part1"))).expect("the file");
    let again = run();
    assert!(again.keys().eq(first.keys()), "{again:?}");
    let same = first.iter().filter(|(name, made)| again[*name] == **made);
    let same: Vec<_> = same.map(|(name, _)| name).collect();
    assert!(
        first
            .keys()
            .filter(|name| *name != lost)
            .all(|name| same.contains(&name))
    );
}
