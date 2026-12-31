//! `cargo xtask clean-target` from outside, on a small package that was built with two sets of features.

use std::fs::{self, File};
use std::path::Path;
use std::process::Command;

fn run(folder: &Path, program: &str, args: &[&str]) -> (bool, String) {
    let output = Command::new(program)
        .args(args)
        .current_dir(folder)
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_INCREMENTAL", "1")
        .output()
        .expect("the program runs");
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8_lossy(&text).into(),
    )
}

fn clean(folder: &Path, args: &[&str]) -> (bool, String) {
    let args = [
        &["clean-target", "--hours", "0", "--command", "build"],
        args,
    ];
    run(folder, env!("CARGO_BIN_EXE_xtask"), &args.concat())
}

fn build(folder: &Path, args: &[&str]) -> String {
    let (built, text) = run(folder, "cargo", &[&["build", "--offline"], args].concat());
    assert!(built, "{text}");
    text
}

fn count(folder: &Path) -> usize {
    fs::read_dir(folder).expect("folder").count()
}

#[test]
fn only_what_no_command_uses_is_deleted() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = &fs::canonicalize(folder.path()).expect("a folder");
    fs::create_dir(root.join("src")).expect("folder");
    let manifest = "[package]\nname = \"two-ways\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nextra = []\n";
    fs::write(root.join("Cargo.toml"), manifest).expect("manifest");
    fs::write(root.join("src/lib.rs"), "pub fn lamp() {}\n").expect("source");
    let units = root.join("target/debug/build/two-ways");
    let sessions = root.join("target/debug/incremental");

    build(root, &[]);
    build(root, &["--features", "extra"]);
    assert_eq!((count(&units), count(&sessions)), (2, 2));

    // While Cargo works here, nothing happens
    let lock = File::open(root.join("target/debug/.cargo-lock")).expect("lock file");
    lock.lock_shared().expect("lock");
    let (done, text) = clean(root, &[]);
    assert!(!done && text.contains("Cargo is at work here"), "{text}");
    drop(lock);

    let (done, text) = clean(root, &["--dry-run"]);
    assert!(
        done && text.contains("would delete 1 folders of build"),
        "{text}"
    );
    assert_eq!((count(&units), count(&sessions)), (2, 2));

    // Also right after an edit, when Cargo would have to compile
    fs::write(root.join("src/lib.rs"), "pub fn desk() {}\n").expect("source");
    let (done, text) = clean(root, &[]);
    assert!(
        done && text.contains("deleted 1 folders of build"),
        "{text}"
    );
    assert!(text.contains("deleted 1 folders of incremental"), "{text}");
    assert_eq!((count(&units), count(&sessions)), (1, 1));

    assert!(build(root, &[]).contains("Compiling"));
    let (done, text) = clean(root, &[]);
    assert!(
        done && text.contains("deleted 0 folders of build"),
        "{text}"
    );
    assert!(text.contains("deleted 0 folders of incremental"), "{text}");
    assert!(!build(root, &[]).contains("Compiling"));
    assert_eq!((count(&units), count(&sessions)), (1, 1));
}

/// Cargo gives a finished program a second name directly in `target/debug`. As long as it is there, deleting the unit frees nothing.
#[test]
fn finished_programs_of_no_command_are_deleted() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = &fs::canonicalize(folder.path()).expect("a folder");
    fs::create_dir_all(root.join("examples")).expect("folder");
    fs::create_dir(root.join("src")).expect("folder");
    let manifest = "[package]\nname = \"lamp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    fs::write(root.join("Cargo.toml"), manifest).expect("manifest");
    fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("source");
    fs::write(root.join("examples/desk.rs"), "fn main() {}\n").expect("source");
    let program = root.join("target/debug/lamp");
    let example = root.join("target/debug/examples/desk");

    build(root, &[]);
    build(root, &["--example", "desk"]);
    assert!(program.exists() && example.exists());

    let (done, text) = clean(root, &["--dry-run"]);
    assert!(done && text.contains("would delete 1 programs"), "{text}");
    assert!(program.exists() && example.exists());

    let (done, text) = clean(root, &[]);
    assert!(done && text.contains("deleted 1 programs"), "{text}");
    assert!(program.exists() && !example.exists());
    assert!(!build(root, &[]).contains("Compiling"));
}
