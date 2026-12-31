//! `cargo xtask with-std <command> [arguments]`: runs another command of `xtask` with the record of the standard library of
//! this machine's rustc. If there is none, it is made first, by `cargo xtask make-std-record` in a process of its own: that
//! takes a gigabyte. Without `with-std` a command only knows the part of the standard library that ploke has in itself, so
//! that what it finds is the same on each machine.
//!
//! The source is the component `rust-src` of the toolchain, or the folder `library` that `PLOKE_RUST_LIBRARY` names. Nothing
//! is downloaded.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Instant;

use syn_parser::KnownPackages;
use syn_parser::parser::std_source::{StdRecords, StdSource, StdVersion};
use syn_parser::resolve::impls::{StdRecord, Unfit};

use crate::XtaskError;
use crate::compare_rustc::failed;

/// The folder with the record, for the command that `with-std` starts and for those that this one starts.
const FOLDER: &str = "PLOKE_XTASK_STD";

/// What to read packages with. Each call gives the same, so that the record is loaded once.
pub fn known_packages() -> Result<&'static KnownPackages, XtaskError> {
    static KNOWN: OnceLock<KnownPackages> = OnceLock::new();
    if let Some(known) = KNOWN.get() {
        return Ok(known);
    }
    let known = KnownPackages::default();
    let known = match std::env::var_os(FOLDER).map(PathBuf::from) {
        Some(folder) => {
            let version = of_machine()?;
            if !is_there(&folder, &version)? {
                return Err(failed(folder.display(), "no record that fits"));
            }
            known.with_std(StdRecords::in_folder(folder).for_unbuilt(version))
        }
        None => known,
    };
    Ok(KNOWN.get_or_init(|| known))
}

fn of_machine() -> Result<StdVersion, XtaskError> {
    StdVersion::ask(Path::new("rustc"), None).map_err(|e| failed("rustc", e))
}

fn is_there(folder: &Path, version: &StdVersion) -> Result<bool, XtaskError> {
    let found = StdRecord::load(folder, version).map_err(|e| failed(folder.display(), e))?;
    Ok(match found {
        Ok(_) => true,
        Err(Unfit::Missing) => false,
        Err(Unfit::Other(path)) => {
            eprintln!("{} is damaged", path.display());
            false
        }
    })
}

fn folder() -> Result<PathBuf, XtaskError> {
    let records = StdRecords::of_user().ok_or_else(|| failed("HOME", "not set"))?;
    Ok(records.folder().to_path_buf())
}

pub fn run_with(args: Vec<String>) -> Result<(), XtaskError> {
    if args.is_empty() {
        return Err(XtaskError::new(
            "Usage: cargo xtask with-std <command> [arguments]",
        ));
    }
    let folder = folder()?;
    if !is_there(&folder, &of_machine()?)? {
        start(&["make-std-record".to_string()], None)?;
    }
    start(&args, Some(&folder))
}

fn start(args: &[String], folder: Option<&Path>) -> Result<(), XtaskError> {
    let this = std::env::current_exe().map_err(|e| failed("xtask", e))?;
    let mut command = Command::new(this);
    command.args(args);
    command.envs(folder.map(|folder| (FOLDER, folder)));
    let status = command.status().map_err(|e| failed(&args[0], e))?;
    match status.success() {
        true => Ok(()),
        false => Err(failed(&args[0], status)),
    }
}

/// Makes the record again if there is one.
pub fn make(args: Vec<String>) -> Result<(), XtaskError> {
    if !args.is_empty() {
        return Err(XtaskError::new("Usage: cargo xtask make-std-record"));
    }
    let (folder, version) = (folder()?, of_machine()?);
    let start = Instant::now();
    let source = std::env::var_os("PLOKE_RUST_LIBRARY").map(PathBuf::from);
    let source = StdSource::of_toolchain(Path::new("rustc"), &version, source);
    let source = source.map_err(|e| failed("the standard library", e))?;
    StdRecord::make(&folder, &version, &source).map_err(|e| failed("the standard library", e))?;
    let seconds = start.elapsed().as_secs_f32();
    println!(
        "Record of the standard library {} in {}, {seconds:.1} s",
        version.release,
        folder.display()
    );
    Ok(())
}
