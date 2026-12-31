//! `cargo xtask with-std <command> [arguments]`: runs another command of `xtask` with the record of the standard library of
//! this machine's rustc. If there is none, it is made first, in the same way and place as by ploke: see [`StdMaker`].
//! Without `with-std` a command only knows the part of the standard library that ploke has in itself, so that what it finds
//! is the same on each machine.
//!
//! The source is the component `rust-src` of the toolchain, or the folder `library` that `PLOKE_RUST_LIBRARY` names. Nothing
//! is downloaded.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use syn_parser::KnownPackages;
use syn_parser::parser::std_source::{StdMaker, StdRecords, StdVersion};

use crate::XtaskError;
use crate::compare_rustc::failed;

/// The folder of the record, for the command that `with-std` starts and for those that this one starts.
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
            let version = StdVersion::ask(Path::new("rustc"), None);
            let version = version.map_err(|e| failed("rustc", e))?;
            let records = StdRecords::in_folder(folder).made_by(maker()?);
            let found = records.get(&version);
            found.map_err(|unread| failed(unread.path.display(), unread.error))?;
            known.with_std(records.for_unbuilt(version))
        }
        None => known,
    };
    Ok(KNOWN.get_or_init(|| known))
}

fn maker() -> Result<StdMaker, XtaskError> {
    let maker = StdMaker::of_this_program().map_err(|e| failed("xtask", e))?;
    let maker = maker.telling(|version| {
        eprintln!(
            "Making the record of the standard library {}",
            version.release
        );
    });
    Ok(match std::env::var_os("PLOKE_RUST_LIBRARY") {
        Some(library) => maker.with_source(library.into()),
        None => maker,
    })
}

pub fn run_with(args: Vec<String>) -> Result<(), XtaskError> {
    if args.is_empty() {
        return Err(XtaskError::new(
            "Usage: cargo xtask with-std <command> [arguments]",
        ));
    }
    let records = StdRecords::of_user().ok_or_else(|| failed("HOME", "not set"))?;
    let this = std::env::current_exe().map_err(|e| failed("xtask", e))?;
    let mut command = Command::new(this);
    command.args(&args).env(FOLDER, records.folder());
    let status = command.status().map_err(|e| failed(&args[0], e))?;
    match status.success() {
        true => Ok(()),
        false => Err(failed(&args[0], status)),
    }
}
