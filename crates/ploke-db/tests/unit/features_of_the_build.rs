//! With which features a package of a workspace is read: those that the build of the workspace turns on.

use std::collections::BTreeMap;
use std::path::Path;

use ploke_db::Database;

use super::links_between_packages::{assert_like_new, index, store, text, write};

/// `lamps` has a feature that is off by default, one that is on, one that nobody asks for, and an optional dependency.
fn workspace(root: &Path, asked: &str) {
    let members = "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"lamps\", \"small\"]\n";
    write(root, "Cargo.toml", members);
    let member = |name: &str, rest: &str| {
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}"
        );
        write(root, &format!("{name}/Cargo.toml"), &manifest);
        let text = match name {
            "app" => "pub use lamps::here;\n",
            _ => "pub fn here() {}\n",
        };
        write(root, &format!("{name}/src/lib.rs"), text);
    };
    member(
        "lamps",
        "[features]\ndefault = [\"base\"]\nbase = []\nextra = [\"more\"]\nmore = []\nunused = []\n\
         [dependencies]\nsmall = { path = \"../small\", optional = true }\n",
    );
    member("small", "");
    member("app", &app(asked));
}

fn app(asked: &str) -> String {
    format!("[dependencies]\nlamps = {{ path = \"../lamps\", features = [{asked}] }}\n")
}

/// Each feature with whether it was on when the package was read, the same for its tests, and whether the build turns it on.
fn features(db: &Database, package: &str) -> BTreeMap<String, String> {
    let script = format!(
        "?[name, is_on, in_tests, in_build] := *crate_context {{ id, name: '{package}' @ 'NOW' }},
            *crate_feature {{ owner_id: id, name, is_on, in_tests, in_build @ 'NOW' }}"
    );
    let rows = db.raw_query(&script).expect("the features").rows;
    let rows = rows.iter();
    rows.map(|row| {
        (
            text(&row[0]),
            format!("{:?} {:?} {:?}", row[1], row[2], row[3]),
        )
    })
    .collect()
}

fn expected(features: &[(&str, &str)]) -> BTreeMap<String, String> {
    let features = features.iter();
    features
        .map(|(name, on)| (name.to_string(), on.to_string()))
        .collect()
}

const ONLY_DEFAULT: [(&str, &str); 5] = [
    ("base", "true true true"),
    ("default", "true true true"),
    ("extra", "false false false"),
    ("more", "false false false"),
    ("unused", "false false false"),
];

#[test]
fn what_another_member_asks_for_is_known() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    workspace(root, "");
    assert_eq!(features(&index(root), "lamps"), expected(&ONLY_DEFAULT));

    // An optional dependency is a feature that is in no `[features]`.
    workspace(root, "\"extra\", \"small\"");
    let mut asked = expected(&ONLY_DEFAULT);
    for name in ["extra", "more", "small"] {
        asked.insert(name.to_string(), "true true true".to_string());
    }
    let db = index(root);
    assert_eq!(features(&db, "lamps"), asked);
    assert_eq!(features(&db, "small"), expected(&[]));

    // Only the tests of `app` ask for it.
    let for_tests = app("\"extra\"").replace("[dep", "[dev-dep");
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    write(
        root,
        "app/Cargo.toml",
        &(manifest.to_string() + &*for_tests),
    );
    let mut in_tests = expected(&ONLY_DEFAULT);
    for name in ["extra", "more"] {
        in_tests.insert(name.to_string(), "false true true".to_string());
    }
    assert_eq!(features(&index(root), "lamps"), in_tests);
    workspace(root, "\"extra\", \"small\"");

    // Reading `lamps` alone, as after an edit, gives the same.
    write(
        root,
        "lamps/src/lib.rs",
        "pub fn here() {}\npub fn there() {}\n",
    );
    store(&db, &root.join("lamps"));
    assert_eq!(features(&db, "lamps"), asked);
    assert_like_new(&db, root);
}

/// The lock file has a package that is not on disk, so nobody can read what it asks of `lamps`.
#[test]
fn what_nobody_can_know_is_not_said_to_be_off() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    workspace(root, "\"extra\"");
    let absent = "ploke-is-not-on-disk";
    let needs = format!("{}{absent} = \"1\"\n", app("\"extra\""));
    let manifest =
        format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{needs}");
    write(root, "app/Cargo.toml", &manifest);
    let package = |name: &str, version: &str, rest: &str| {
        format!("[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n{rest}\n")
    };
    let registry = "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
                    dependencies = [\"lamps 0.1.0\"]\n";
    let lock = [
        "version = 4\n\n".to_string(),
        package(
            "app",
            "0.1.0",
            &format!("dependencies = [\"lamps\", \"{absent}\"]\n"),
        ),
        package("lamps", "0.1.0", "dependencies = [\"small\"]\n"),
        package(absent, "1.0.0", registry),
        package("small", "0.1.0", ""),
    ];
    write(root, "Cargo.lock", &lock.concat());

    let known = features(&index(root), "lamps");
    assert_eq!(known["extra"], "true true true");
    assert_eq!(known["base"], "true true true");
    assert_eq!(known["unused"], "false false null");
    // In no table, so only this row says that it can be on.
    assert_eq!(known["small"], "false false null");
}
