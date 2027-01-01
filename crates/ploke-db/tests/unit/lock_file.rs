//! Which packages from crates.io a workspace has is said by its lock file and by the manifests of all members. A change there
//! changes members whose own files stay the same. `user` and `far` use `lamps`, and only `own` uses `alone`.

use std::collections::BTreeMap;
use std::path::Path;

use ploke_db::Database;
use syn_parser::discovery::discover_with_packages;
use syn_parser::{
    KnownPackages, ParseWorkspaceConfig, parse_crate_with_packages, parse_workspace_with_packages,
};
use tempfile::TempDir;

use super::links_between_packages::{assert_same_rows, write};

const MEMBERS: [(&str, &str, &str); 3] = [
    (
        "user",
        "lamps = \"1\"",
        "lamps::lamp!(); lamps::ring!();\npub fn own() {}\n",
    ),
    ("far", "lamps = \"1\"", "pub struct Far;\n"),
    ("own", "alone = \"1\"", "alone::only!();\n"),
];

/// What the macro of a version makes. `ring` is only there with a feature.
fn library(makes: &str) -> String {
    format!(
        "#[macro_export] macro_rules! lamp {{ () => {{ pub struct {makes}; }} }}
#[macro_export] macro_rules! only {{ () => {{ pub struct {makes}; }} }}
#[cfg(feature = \"loud\")] #[macro_export] macro_rules! ring {{ () => {{ pub struct Loud; }} }}\n"
    )
}

fn lock(lamps: &str, alone: &str) -> String {
    let members = MEMBERS.map(|(name, needs, _)| {
        let needs = needs.split(' ').next().expect("a name");
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\ndependencies = [\"{needs}\"]\n"
        )
    });
    let downloads = [("lamps", lamps), ("alone", alone)].map(|(name, version)| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
        )
    });
    format!("version = 4\n{}{}", members.concat(), downloads.concat())
}

fn manifest(name: &str, needs: &str) -> String {
    format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{needs}\n"
    )
}

fn workspace() -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let shared = "[workspace]\nresolver = \"2\"\nmembers = [\"user\", \"far\", \"own\"]\n";
    write(root, "Cargo.toml", shared);
    write(root, "rust-toolchain", "1.101.0\n");
    for (name, needs, text) in MEMBERS {
        write(root, &format!("{name}/Cargo.toml"), &manifest(name, needs));
        write(root, &format!("{name}/src/lib.rs"), text);
    }
    for name in ["lamps", "alone"] {
        for (version, makes) in [("1.0.0", "Old"), ("1.1.0", "New")] {
            let folder = format!("home/registry/src/index.crates.io-1/{name}-{version}");
            let text = format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n[features]\nloud = []\n"
            );
            write(root, &format!("{folder}/Cargo.toml"), &text);
            write(root, &format!("{folder}/.cargo-ok"), "{\"v\":1}");
            write(root, &format!("{folder}/src/lib.rs"), &library(makes));
        }
    }
    write(root, "Cargo.lock", &lock("1.0.0", "1.0.0"));
    folder
}

struct Stored {
    folder: TempDir,
    known: KnownPackages,
    db: Database,
}

impl Stored {
    fn new() -> Self {
        let folder = workspace();
        let known = KnownPackages::in_home(folder.path().join("home"));
        let db = Self::index(folder.path(), &known);
        Self { folder, known, db }
    }

    fn index(root: &Path, known: &KnownPackages) -> Database {
        let config = ParseWorkspaceConfig::default();
        let parsed = parse_workspace_with_packages(root, &config, known).expect("it parses");
        let db = Database::init_with_schema().expect("database");
        db.store_workspace(parsed).expect("stored");
        db
    }

    fn is_current(&self, member: &str) -> bool {
        let root = self.folder.path().join(member);
        let found = discover_with_packages(&root, &self.known).expect("found");
        let context = found.get_crate_context(&root).expect("its context");
        let is_current = self.db.is_crate_current(context, &self.known);
        is_current.expect("an answer")
    }

    /// Stores one member. Returns how many rows were written for each that was stored. Each is as in a new database then.
    #[track_caller]
    fn store(&self, member: &str) -> BTreeMap<String, usize> {
        let read = |root: &Path| parse_crate_with_packages(root, &self.known);
        let root = self.folder.path().join(member);
        let stored = self.db.store_member(&root, &self.known, &read);
        let stored = stored.expect("stored");
        assert!(stored.unread.is_empty(), "{:?}", stored.unread);
        let fresh = KnownPackages::in_home(self.folder.path().join("home"));
        assert_same_rows(&self.db, &Self::index(self.folder.path(), &fresh));
        for (name, ..) in MEMBERS {
            assert!(self.is_current(name), "{name}");
        }
        let packages = stored.packages.into_iter().map(|(root, change)| {
            let change = change.unwrap_or_else(|error| panic!("{}: {error}", root.display()));
            let name = root.file_name().expect("a folder").to_string_lossy();
            (name.into_owned(), change.rows)
        });
        packages.collect()
    }

    /// The structs of a member.
    fn structs(&self, member: &str) -> Vec<String> {
        let script = format!(
            "?[name] := *crate_context{{ name: '{member}', id @ 'NOW' }}, *crate_ids{{ namespace: id, relation: 'struct', ids }},
                struct in ids, *struct{{ id: struct, name @ 'NOW' }}"
        );
        let rows = self.db.raw_query(&script).expect("structs").rows;
        let names = rows.iter().map(|row| row[0].get_str().expect("a name"));
        names.map(str::to_string).collect()
    }
}

/// `own` is asked for, which does not have the package. Then back again.
#[test]
fn another_version_in_the_lock_file_only_is_seen() {
    let stored = Stored::new();
    assert_eq!(stored.structs("user"), ["Old"]);
    for (version, makes) in [("1.1.0", "New"), ("1.0.0", "Old")] {
        write(stored.folder.path(), "Cargo.lock", &lock(version, "1.0.0"));
        assert!(!stored.is_current("user"));
        stored.store("own");
        assert_eq!(stored.structs("user"), [makes]);
        assert_eq!(stored.structs("own"), ["Old"]);
    }
}

/// Cargo compiles `lamps` once for both, so the macro is there for `user` too: resolver 2 keeps features apart only for
/// another platform, for build scripts and macros, and for tests.
#[test]
fn a_feature_that_another_member_asks_for_is_seen() {
    let stored = Stored::new();
    let asks = "lamps = { version = \"1\", features = [\"loud\"] }";
    for (needs, structs) in [(asks, &["Loud", "Old"][..]), ("lamps = \"1\"", &["Old"])] {
        write(
            stored.folder.path(),
            "far/Cargo.toml",
            &manifest("far", needs),
        );
        assert!(!stored.is_current("user"), "{needs}");
        stored.store("far");
        assert_eq!(stored.structs("user"), structs);
    }
}

/// Each version is a guess then, and what a macro of one makes is not certain.
#[test]
fn a_lock_file_that_is_removed_is_seen() {
    let stored = Stored::new();
    std::fs::remove_file(stored.folder.path().join("Cargo.lock")).expect("removed");
    assert!(!stored.is_current("user"));
    let rows = stored.store("own");
    assert!(rows["user"] > 0, "{rows:?}");
    write(stored.folder.path(), "Cargo.lock", &lock("1.0.0", "1.0.0"));
    let rows = stored.store("own");
    assert!(rows["user"] > 0, "{rows:?}");
    assert_eq!(stored.structs("user"), ["Old"]);
}

/// The whole lock file counts for each member, so the others are read again. Nothing of theirs is different.
#[test]
fn a_package_of_one_member_changes_no_item_of_the_others() {
    let stored = Stored::new();
    write(stored.folder.path(), "Cargo.lock", &lock("1.0.0", "1.1.0"));
    let rows = stored.store("user");
    assert_eq!(stored.structs("own"), ["New"]);
    assert_eq!(stored.structs("user"), ["Old"]);
    // The hash of what each was read from.
    assert_eq!((rows["user"], rows["far"]), (1, 1));
}

/// Without a change outside, nobody looks at the others.
#[test]
fn an_edit_of_one_member_leaves_the_others() {
    let stored = Stored::new();
    let text = "lamps::lamp!(); lamps::ring!();\npub fn own() { let _ = 1; }\n";
    write(stored.folder.path(), "user/src/lib.rs", text);
    let rows = stored.store("user");
    assert_eq!(rows.into_keys().collect::<Vec<_>>(), ["user"]);
}
