//! What the process does that makes the records of all packages.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{Duration, SystemTime},
};

use super::{
    super::{NoRecord, PackageRecords, process::make},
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
        let missing = make(std::slice::from_ref(&app), &known, &kept).expect("records");
        let [NoRecord { from, name, why }] = &missing[..] else {
            panic!("{missing:?}");
        };
        assert_eq!((&from[..], &name[..]), ("above", "broken"));
        assert!(matches!(why, Unrecorded::Refused(_)), "{why:?}");
        records_in(&kept)
    };
    // What a program can say that reads no package itself.
    let look = || {
        let found = run_discovery_phase(None, std::slice::from_ref(&app.join("two")));
        let mut context = found.expect("the package").crate_contexts[&app.join("two")].clone();
        context.read_with(known.std_record(&context).expect("a record"));
        let records = PackageRecords::new(&known, &context);
        let mut records = records.with_files(kept.clone(), &context).only_files();
        records.make_below(&context).expect("an answer");
        let missing = records
            .missing()
            .map(|one| (one.name.clone(), one.why.clone()));
        missing.collect::<Vec<_>>()
    };
    let not_made = look();
    let is_unmade = |why: &Unrecorded| matches!(why, Unrecorded::NotMade(_));
    assert!(not_made.iter().all(|(_, why)| is_unmade(why)));
    assert_eq!(not_made.len(), 2, "{not_made:?}");

    let first = run();
    // That of `broken` says why there is none.
    assert_eq!(first.len(), 4, "{first:?}");
    assert_eq!(run(), first);
    let [(name, Unrecorded::Refused(_))] = &look()[..] else {
        panic!("{:?}", look());
    };
    assert_eq!(name, "broken");

    // One that nobody has used for long goes, and that of another reader sooner. This run uses the others.
    let old = |name: &str, reader: &str, days: u64| {
        let path = kept.join(name);
        std::fs::write(&path, format!("ploke package {reader}\n{name}\n")).expect("a file");
        let file = std::fs::File::options().append(true).open(&path);
        let then = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60);
        file.and_then(|file| file.set_modified(then))
            .expect("a time");
    };
    old("own", READER, 2);
    old("own and old", READER, 31);
    old("other", "another", 0);
    old("other and old", "another", 2);
    std::fs::write(kept.join("something else"), "").expect("a file");
    for name in first.keys() {
        let file = std::fs::File::options().append(true).open(kept.join(name));
        let then = SystemTime::now() - Duration::from_secs(40 * 24 * 60 * 60);
        file.and_then(|file| file.set_modified(then))
            .expect("a time");
    }
    let mut left: BTreeSet<_> = first.keys().cloned().collect();
    left.extend(["other", "own", "something else"].map(String::from));
    assert_eq!(run().into_keys().collect::<BTreeSet<_>>(), left);
    for name in ["other", "own", "something else"] {
        std::fs::remove_file(kept.join(name)).expect("it is there");
    }
    let first = run();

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
