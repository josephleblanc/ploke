//! Gives the code that turns source into rows a hash, so that rows written by other code are known to
//! be out of date.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

fn main() {
    let mut files = Vec::new();
    for dir in ["src", "../syn_parser/src"] {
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

fn add_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read source folder") {
        let path = entry.expect("read source folder").path();
        if path.is_dir() {
            add_files(&path, files);
        } else {
            files.push(path);
        }
    }
}
