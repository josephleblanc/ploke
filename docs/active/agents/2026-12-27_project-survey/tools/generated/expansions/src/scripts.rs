//! Recorded build script runs in a target folder -> a table for the stand-ins, and what kinds there are.
use crate::hash;
use std::{fs, path::Path};
fn copy(from: &Path, to: &Path) -> Vec<String> {
    fs::create_dir_all(to).unwrap();
    let mut names = vec![];
    for e in fs::read_dir(from).unwrap() { let e = e.unwrap(); let n = e.file_name().into_string().unwrap(); if n == ".gen-key" { continue } if e.path().is_dir() { names.extend(copy(&e.path(), &to.join(&n))) } else { fs::copy(e.path(), to.join(&n)).unwrap(); names.push(n) } }
    names
}
pub fn run(target: &Path, to: &Path) {
    let (mut n, mut kinds) = (0, std::collections::BTreeMap::<&str, Vec<String>>::new());
    for e in walkdir::WalkDir::new(target.join("debug/build")).min_depth(3).max_depth(3).into_iter().filter_map(Result::ok).filter(|e| e.file_name() == "run") {
        let out = e.path().parent().unwrap().join("out");
        let Ok(key) = fs::read_to_string(out.join(".gen-key")) else { println!("not recorded: {}", out.display()); continue };
        let dir = to.join(format!("{:016x}", hash(key.split("\n\n").next().unwrap())));
        if dir.exists() { println!("same key twice: {}", out.display()) }
        let files = copy(&out, &dir.join("out"));
        let text = fs::read_to_string(e.path().join("stdout")).unwrap();
        fs::write(dir.join("stdout"), &text).unwrap(); fs::write(dir.join("key"), &key).unwrap();
        n += 1;
        let name = key.lines().find_map(|l| l.strip_prefix("CARGO_MANIFEST_DIR=")).unwrap().rsplit('/').next().unwrap().to_string();
        let has = |p: &str| text.lines().any(|l| l.replace("::", ":").starts_with(p));
        let kind = if files.iter().any(|f| f.ends_with(".a")) { "C library built" } else if files.iter().any(|f| f.ends_with(".rs")) { "Rust file written" } else if files.iter().any(|f| f.ends_with(".json") || f.ends_with(".bin")) { "data file written" } else if has("cargo:rustc-link") { "links a system library" } else if has("cargo:rustc-cfg") { "settings (cfg)" } else if has("cargo:rustc-env") { "settings (env)" } else { "nothing on this platform" };
        kinds.entry(kind).or_default().push(name);
    }
    println!("{n} runs recorded");
    for (k, mut v) in kinds { v.sort(); v.dedup(); println!("{k}: {} packages: {}", v.len(), v.join(" ")); }
}
