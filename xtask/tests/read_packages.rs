//! `cargo xtask read-packages` from outside: two runs over small packages, and what the second says about the first.

use std::path::Path;
use std::process::{Command, Output};

fn package(folder: &Path, name: &str, library: &str) {
    let dir = folder.join(name);
    std::fs::create_dir_all(dir.join("src")).expect("folders");
    let manifest =
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.join("src/lib.rs"), library).expect("library");
}

fn read(folder: &Path, args: &[&str]) -> (Output, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("read-packages")
        .args(args)
        .args(["kept", "other", "broken"])
        .current_dir(folder)
        .output()
        .expect("the program runs");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    (output, text)
}

#[test]
fn a_run_says_what_differs_from_an_earlier_one() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    package(root, "kept", "pub fn stays() {}\n");
    package(root, "other", "pub fn first() {}\npub fn second() {}\n");
    package(root, "broken", "pub fn (\n");

    let (output, text) = read(root, &["--out", "one"]);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("broken: refused: "), "{text}");
    assert!(text.contains("3 packages in"), "{text}");
    assert!(text.contains("1 refused, 2 stored"), "{text}");

    // Nothing differs, and another limit is no reason not to compare times
    let args = ["--out", "two", "--against", "one", "--limit", "100"];
    let (output, text) = read(root, &args);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("times as much"), "{text}");
    assert!(
        text.contains("Rows are the same in 2 of 2 packages."),
        "{text}"
    );

    package(root, "other", "pub fn first() {}\npub fn third() {}\n");
    package(root, "broken", "pub fn repaired() {}\n");
    let (output, text) = read(root, &["--out", "three", "--against", "two"]);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("broken\n    was refused: "), "{text}");
    assert!(text.contains("    now stored"), "{text}");
    assert!(
        text.contains("Rows are the same in 1 of 2 packages."),
        "{text}"
    );
    assert!(
        text.contains("function: 1 gone, 1 new, 0 changed, in other"),
        "{text}"
    );
    let rows = std::fs::read_to_string(root.join("three/differences/function.txt")).expect("rows");
    assert!(
        rows.contains("other\t-\t") && rows.contains("\"second\""),
        "{rows}"
    );
    assert!(
        rows.contains("other\t+\t") && rows.contains("\"third\""),
        "{rows}"
    );

    // A package that is lost is an error
    package(root, "kept", "pub fn (\n");
    let (output, text) = read(root, &["--out", "four", "--against", "three"]);
    assert!(!output.status.success(), "{text}");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("not stored any more: kept"), "{error}");
}

#[test]
fn a_package_that_takes_too_long_does_not_end_the_run() {
    let folder = tempfile::tempdir().expect("a folder");
    for name in ["kept", "other", "broken"] {
        package(folder.path(), name, "pub fn a() {}\n");
    }
    let (output, text) = read(folder.path(), &["--out", "one", "--limit", "0"]);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("3 not finished"), "{text}");
}
