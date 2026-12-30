//! `--binary --bottom`: what lies at the bottom of `std`, and who gets there without a line of `forbidden.txt` on the way. A name
//! at the bottom that can stop the loop, with such a way to it, is missing on that list or has a reason there.
//!
//! The bottom is what `std` calls and does not define: C functions and the instructions of `std::arch`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use itertools::Itertools;

use super::cut::Cuts;
use super::doors::Doors;
use super::program::{Entry, Program};
use crate::XtaskError;
use crate::compare_rustc::failed;

/// How many functions of `std` are printed for a name.
const SHOWN: usize = 12;

/// `files` are our programs. `std` itself is read, too: most of its functions are not in them.
pub fn print(
    files: &[PathBuf],
    doors: &Doors,
    cut: &Cuts,
    ours: &HashSet<String>,
) -> Result<(), XtaskError> {
    let library = library()?;
    let all: Vec<_> = files.iter().chain([&library]).collect();
    let programs: Vec<_> = std::thread::scope(|scope| {
        let read = |file| scope.spawn(move || Program::bottom(file, doors, cut, ours));
        let running: Vec<_> = all.iter().map(|file| read(file)).collect();
        let ends = running.into_iter().map(|one| one.join().expect("no panic"));
        ends.collect::<Result<_, _>>()
    })?;
    // For each name our functions, and those of `std` that are called from outside of it, or by nobody.
    let mut found: BTreeMap<String, (BTreeSet<&str>, BTreeSet<&str>)> = BTreeMap::new();
    for program in &programs {
        for (entry, function, is_ours) in program.first() {
            if let Entry::Foreign(name) = entry {
                let (own, of_std) = found.entry(name.clone()).or_default();
                if is_ours { own } else { of_std }.insert(function);
            }
        }
    }
    println!(
        "Panics are not followed, and a call of a `dyn` or of a function in a value is not seen."
    );
    println!("name\tfunctions of ours\tfunctions of `std` above it\tsome of them");
    for (name, (own, of_std)) in &found {
        let some = of_std.iter().take(SHOWN).join(", ");
        println!("{name}\t{}\t{}\t{some}", own.len(), of_std.len());
    }
    Ok(())
}

/// The shared library of `std`, which has all of its functions without type arguments.
fn library() -> Result<PathBuf, XtaskError> {
    let output = Command::new("rustc")
        .args(["--print", "target-libdir"])
        .output()
        .map_err(|e| failed("rustc", e))?;
    let folder = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let files = std::fs::read_dir(Path::new(&folder)).map_err(|e| failed(&folder, e))?;
    let mut files = files.filter_map(|file| Some(file.ok()?.path()));
    let is_std = |file: &PathBuf| {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("libstd-") && name.ends_with(".so")
    };
    let library = files.find(is_std);
    library.ok_or_else(|| failed(&folder, "no `libstd` as a shared library"))
}
