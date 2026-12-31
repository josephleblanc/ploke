//! Gives the code that reads source a hash, so that a record of the standard library that other code has made is not used.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

fn main() {
    let mut files = Vec::new();
    // `ploke-mbe` expands macros, `ploke-core` makes the IDs, and `Cargo.lock` has the version of `syn`. The features are not
    // here: the program that makes a record and the one that uses it can have others.
    for dir in [
        "src",
        "../ploke-mbe/src",
        "../../ploke-core/src",
        "../../../proc_macros/syn_parser",
        "../../../Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={dir}");
        add_files(Path::new(dir), &mut files);
    }
    files.sort();
    let mut hasher = DefaultHasher::new();
    for file in files {
        file.hash(&mut hasher);
        std::fs::read(&file).expect("read source").hash(&mut hasher);
    }
    println!("cargo:rustc-env=READER_HASH={:016x}", hasher.finish());
}

fn add_files(path: &Path, files: &mut Vec<PathBuf>) {
    if !path.is_dir() {
        files.push(path.to_path_buf());
        return;
    }
    for entry in std::fs::read_dir(path).expect("read source folder") {
        add_files(&entry.expect("read source folder").path(), files);
    }
}
