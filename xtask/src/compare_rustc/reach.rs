//! `--record-reach`: what each small package in `tests/rustc_reach/cases.txt` runs, for the test `what_start_reaches` in
//! `ploke-db`.
//!
//! rustc is asked twice: the program is run, and `-Zprint-mono-items` lists the functions that it needs. A case with a
//! `protect.txt` has no door: there it is a door that rustc compiles a function of the protected code into the program.
//! A case with a `refuse.txt` is a door by what it declares (`xtask/src/reach/programs.rs`).
//!
//! Of the functions that rustc lists, the file keeps those of the program's own packages: the one that was compiled, which
//! rustc names without its package, and the other members of the workspace. What belongs to any other package is left out, and
//! which packages those are is asked of Cargo and of the toolchain, not listed here.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use super::failed;
use crate::error::XtaskError;
use crate::reach::is_below;

const CASES: &str = "tests/rustc_reach/cases.txt";
const RAN: &str = "tests/rustc_reach/ran.txt";
const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                        [features]\noff = []\n[workspace]\n";

/// Asks for the cases in `CASES`, and writes to `RAN`.
pub(super) fn record() -> Result<(), XtaskError> {
    record_file(CASES, RAN)
}

pub fn record_file(cases: &str, ran_file: &str) -> Result<(), XtaskError> {
    let file = cases;
    let cases = std::fs::read_to_string(file).map_err(|e| failed(file, e))?;
    // Each file of cases gets a folder of its own: the same name can be a case in two of them.
    let stem = Path::new(file)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("cases");
    let mut text = String::from(
        "# Case, whether it runs the door, and the functions of its own packages that rustc compiles into it. Made by\n\
         # `cargo xtask check-reach --programs --ask-rustc`\n",
    );
    for case in cases.split("\n== ").skip(1) {
        let (name, files) = case.split_once('\n').ok_or_else(|| failed(file, case))?;
        let folder = std::path::absolute(
            Path::new("target/compare-rustc/reach")
                .join(stem)
                .join(name),
        );
        let folder = folder.map_err(|e| failed(name, e))?;
        write_case(&folder, files).map_err(|e| failed(name, e))?;
        let cargo = |args: &[&str]| -> Result<String, XtaskError> {
            let output = Command::new("cargo")
                .args(args)
                .current_dir(&folder)
                .env("RUSTC_BOOTSTRAP", "1")
                .env("CARGO_TARGET_DIR", folder.join("target"))
                .output()
                .map_err(|e| failed("cargo", e))?;
            match output.status.success() {
                true => String::from_utf8(output.stdout).map_err(|e| failed(name, e)),
                false => Err(failed(name, String::from_utf8_lossy(&output.stderr))),
            }
        };
        let print = ["-Zprint-mono-items=yes", "-Zmir-opt-level=0"];
        let asked = [
            &[
                "rustc",
                "--offline",
                "--quiet",
                "-p",
                "app",
                "--bin",
                "app",
                "--",
            ][..],
            &print,
        ];
        let listed = cargo(&asked.concat())?;
        let others = others(&folder, name)?;
        let functions: BTreeSet<_> = listed
            .lines()
            .filter_map(|line| own_function(line, &others))
            .collect();
        let functions: Vec<_> = functions.into_iter().collect();
        // The paths of the `protect` and `enter` lines, as the check reads them: rustc prints a name of the package without
        // `app::` in front.
        let lines: Vec<String> = std::fs::read_to_string(folder.join("protect.txt"))
            .map(|text| text.lines().map(str::trim).map(str::to_string).collect())
            .unwrap_or_default();
        let path_of = |word: &str| {
            lines
                .iter()
                .filter_map(|line| line.strip_prefix(word).map(str::trim))
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let (protected, entries) = (path_of("protect "), path_of("enter "));
        let as_check = |function: &str| match function.strip_prefix('<') {
            Some(rest) => format!("<app::{rest}"),
            None => format!("app::{function}"),
        };
        // A program with `unsafe` says in `refuse.txt` what the check has to refuse: that is a door, whether or not it prints.
        let declared = folder.join("refuse.txt").exists();
        let ran = match (protected.is_empty(), declared) {
            (true, false) => cargo(&["run", "--offline", "--quiet", "-p", "app"])?.contains("DOOR"),
            (true, true) => {
                cargo(&["run", "--offline", "--quiet", "-p", "app"])?;
                true
            }
            (false, _) => functions.iter().any(|function| {
                let function = as_check(function);
                protected.iter().any(|path| is_below(&function, path))
                    && !entries.iter().any(|path| is_below(&function, path))
            }),
        };
        let ran = if ran { "door" } else { "-" };
        // The next run starts anew, and together they are more than 10 GB.
        std::fs::remove_dir_all(folder.join("target")).map_err(|e| failed(name, e))?;
        writeln!(text, "{name}\t{ran}\t{}", functions.join("; ")).expect("write to a string");
    }
    std::fs::write(ran_file, text).map_err(|e| failed(ran_file, e))
}

/// The files of a case, each after a line `--- src/main.rs`.
pub fn write_case(folder: &Path, files: &str) -> std::io::Result<()> {
    let _ = std::fs::remove_dir_all(folder);
    let mut has_manifest = false;
    for file in format!("\n{files}").split("\n--- ").skip(1) {
        let (path, text) = file.split_once('\n').unwrap_or((file, ""));
        has_manifest |= path == "Cargo.toml";
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap_or(folder))?;
        std::fs::write(path, text)?;
    }
    match has_manifest {
        true => Ok(()),
        false => std::fs::write(folder.join("Cargo.toml"), MANIFEST),
    }
}

/// The packages that are not the program's own: those of the build that are no member of its workspace, and those of the
/// toolchain, which rustc links without Cargo knowing them.
fn others(folder: &Path, name: &str) -> Result<BTreeSet<String>, XtaskError> {
    let metadata = cargo_metadata::MetadataCommand::new()
        .current_dir(folder)
        .other_options(["--offline".to_string()])
        .exec()
        .map_err(|e| failed(name, e))?;
    let members: BTreeSet<_> = metadata
        .workspace_members
        .iter()
        .filter_map(|id| metadata.packages.iter().find(|package| &package.id == id))
        .map(|package| package.name.replace('-', "_"))
        .collect();
    let mut others: BTreeSet<_> = metadata
        .packages
        .iter()
        .map(|package| package.name.replace('-', "_"))
        .filter(|package| !members.contains(package))
        .collect();
    let libdir = Command::new("rustc")
        .arg("--print")
        .arg("target-libdir")
        .output()
        .map_err(|e| failed("rustc --print target-libdir", e))?;
    let libdir = match libdir.status.success() {
        true => String::from_utf8(libdir.stdout)
            .map_err(|e| failed("rustc --print target-libdir", e))?,
        false => {
            return Err(failed(
                "rustc --print target-libdir",
                String::from_utf8_lossy(&libdir.stderr),
            ));
        }
    };
    let libs = std::fs::read_dir(libdir.trim()).map_err(|e| failed(libdir.trim(), e))?;
    for lib in libs.filter_map(Result::ok) {
        let lib = lib.file_name().to_string_lossy().into_owned();
        if let Some(lib) = lib.strip_prefix("lib") {
            if let Some((package, _)) = lib.split_once('-') {
                others.insert(package.to_string());
            }
        }
    }
    Ok(others)
}

/// The function in a line such as `MONO_ITEM fn <L as T>::go @@ app.1-cgu.0[Internal]`, if a package of the program has it.
fn own_function(line: &str, others: &BTreeSet<String>) -> Option<String> {
    let (name, _) = line.strip_prefix("MONO_ITEM fn ")?.split_once(" @@ ")?;
    let made = [" - shim", "::precondition_check"];
    if made.iter().any(|made| name.contains(made)) {
        return None;
    }
    is_own(name, others).then(|| name.to_string())
}

/// Whether a package of the program has the function. rustc names the package that it compiled nowhere in the path, and every
/// other package as the first word. An impl is in the package of its type or of its trait (`impl G for ext::L` is ours when `G`
/// is), and an impl inside of code, `<impl L>::go`, in the package of the code around it.
fn is_own(name: &str, others: &BTreeSet<String>) -> bool {
    match name.strip_prefix('<') {
        // rustc prints `<impl Trait for Type>::m` when the impl is beside neither the type nor the trait
        // (`default_print_impl_path`, `rustc_middle/src/ty/print/mod.rs`): in code, or in the package that has neither, which
        // is the one compiled. An impl of `std` is beside its type or its trait, or has the path of `std` in front.
        Some(rest) if rest.starts_with("impl ") => true,
        Some(rest) => match rest.split_once(" as ") {
            Some((ty, of_trait)) => is_local(ty, others) || is_local(of_trait, others),
            None => is_local(rest, others),
        },
        None => is_local(name, others),
    }
}

/// Whether a path in what rustc prints is of a package of the program. A primitive type, a tuple, a slice, a function pointer
/// and a reference to one of those are of `core`, which rustc names by nothing. So are `dyn` and a reference to a type of another
/// package: what follows the word says whose it is.
fn is_local(path: &str, others: &BTreeSet<String>) -> bool {
    let path = path
        .trim()
        .trim_start_matches('&')
        .trim_start_matches("mut ")
        .trim_start_matches("dyn ")
        .trim_start_matches('{')
        .trim_start_matches("closure@");
    // `<Type as Trait>::Name`: a type written by its trait.
    if let Some(inside) = path.strip_prefix('<') {
        let inside = match inside.split_once(" as ") {
            Some((ty, _)) => ty,
            None => inside.split_once('>').map_or(inside, |(ty, _)| ty),
        };
        return is_local(inside, others);
    }
    let forms = ["!", "[", "(", "fn("];
    let names = [
        "str", "bool", "char", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32",
        "i64", "i128", "isize", "f16", "f32", "f64", "f128",
    ];
    let first = path.split([':', '<', ' ']).next().unwrap_or_default();
    !forms.iter().any(|form| path.starts_with(form))
        && !names.contains(&first)
        && !others.contains(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The packages of a program `app` and `ext` that are not its own: `std` and a package `other`.
    fn others() -> BTreeSet<String> {
        ["std", "core", "alloc", "other"]
            .map(String::from)
            .into_iter()
            .collect()
    }

    /// What rustc prints is of a package of the program when the type or the trait of its impl is, and for an impl inside of
    /// code. A type of `std` with a type of the program as argument is not, nor is what `std` prints in the form of an impl.
    #[test]
    fn a_function_is_of_the_program_by_its_type_or_its_trait() {
        let others = others();
        let own = [
            "door",
            "start::inner",
            "<L as T>::go",
            "<L<u16> as ext::Go>::go",
            "<u8 as a::t::Go>::go",
            "<ext::L as T>::go",
            "<impl L>::go",
            "hide::<impl H>::hi",
            "m::<impl G>::go",
            "ext::route::<fn() {door}>",
        ];
        for name in own {
            assert!(is_own(name, &others), "{name}");
        }
        // Taken for ours, since the type is: `std` writes the impl, a blanket one, and the name does not say so. The judge
        // lists such a function as not matched, and that is no fault.
        assert!(is_own(
            "<L as core::slice::sort::stable::quicksort::IsFreeze>::is_freeze",
            &others
        ));
        // An impl of the program for a type of `std`: rustc prints it in the form of an impl, as it is beside neither.
        assert!(is_own(
            "<impl std::cmp::PartialOrd<L> for f64>::partial_cmp",
            &others
        ));
        let not = [
            "std::io::_print",
            "<usize as std::iter::Step>::forward_unchecked",
            "<f64 as std::cmp::PartialOrd<L>>::lt",
            "<bool as std::default::Default>::default",
            "other::run",
            "<other::G as other::T>::go",
            "core::ptr::drop_in_place::<L>",
        ];
        for name in not {
            assert!(!is_own(name, &others), "{name}");
        }
    }
}
