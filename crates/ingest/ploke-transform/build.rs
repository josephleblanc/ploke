//! Gives the code that turns source into rows a hash, so that rows written by other code are known to
//! be out of date.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

fn main() {
    let mut files = Vec::new();
    // Everything here can change a row: `ploke-core` makes the IDs, and `Cargo.lock` has the version of `syn`.
    for dir in [
        "src",
        "../syn_parser/src",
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
    println!("cargo:rustc-env=INGEST_CODE_HASH={:016x}", hasher.finish());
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
