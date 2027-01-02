//! `cargo xtask with-std <command> [arguments]`: runs another command of `xtask` with the record of the standard library of
//! this machine's rustc. If there is none, it is made first, in the same way and place as by ploke: see [`StdMaker`].
//! Without `with-std` a command only knows the part of the standard library that ploke has in itself, so that what it finds
//! is the same on each machine.
//!
//! The source is the component `rust-src` of the toolchain, or the folder `library` that `PLOKE_RUST_LIBRARY` names. Nothing
//! is downloaded.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use syn_parser::error::SynParserError;
use syn_parser::parser::std_source::{StdMaker, StdRecords, StdVersion};
use syn_parser::resolve::module_tree::PathNormalize as _;
use syn_parser::{KnownPackages, ParsedWorkspace};
#[cfg(test)]
use syn_parser::{parser::std_source::StdSource, resolve::impls::StdRecord};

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
    let known = match std::env::var_os(FOLDER).map(PathBuf::from) {
        Some(folder) => {
            let version = StdVersion::ask(Path::new("rustc"), None);
            let version = version.map_err(|e| failed("rustc", e))?;
            let records = StdRecords::in_folder(folder).made_by(maker()?);
            let found = records.get(&version);
            found.map_err(|unread| failed(unread.path.display(), unread.error))?;
            with_record(records, version)
        }
        None => KnownPackages::default(),
    };
    Ok(KNOWN.get_or_init(|| known))
}

/// The packages with the record of `std` in the folder of `records`, for the release `version`.
fn with_record(records: StdRecords, version: StdVersion) -> KnownPackages {
    KnownPackages::default()
        .with_records(records.folder().with_file_name("packages"))
        .with_std(records.for_unbuilt(version))
}

/// The same as `with-std` gives a command, for a test of this crate: what the programs make `std` run of theirs is judged
/// with the record of the standard library of the toolchain that built this. The record is loaded from where `with-std`
/// keeps it, and made here and now if it is not there: that takes about a minute and a gigabyte, once for each code that
/// reads. The error says when the component `rust-src` is missing.
#[cfg(test)]
pub(crate) fn known_with_std() -> Result<KnownPackages, XtaskError> {
    let records = StdRecords::of_user().ok_or_else(|| failed("HOME", "not set"))?;
    let version = StdVersion::ask(Path::new("rustc"), None);
    let version = version.map_err(|e| failed("rustc", e))?;
    let folder = records.folder().to_path_buf();
    let read = || StdSource::of_toolchain(Path::new("rustc"), &version, None);
    StdRecord::load_or_make(&folder, &version, read).map_err(|e| failed(folder.display(), e))?;
    Ok(with_record(records, version))
}

/// Adds what is known of outside packages to members that were read together. What has no file is made first, so nothing that
/// ploke could still find out is missing after this. Without `with-std` nothing is added.
pub fn add_packages(parsed: &mut ParsedWorkspace, known: &KnownPackages) -> Result<(), XtaskError> {
    let error = |e: SynParserError| failed("outside packages", e);
    let members = parsed
        .crates
        .iter()
        .map(|of| of.crate_context.root_path.normalize());
    let members: BTreeSet<_> = members.collect();
    let mut add = || {
        let mut scan = known.scan_records(members.clone());
        let mut graphs = parsed.crates.iter_mut();
        graphs.try_for_each(|of| match &mut of.parser_output.merged_graph {
            Some(graph) => scan.add_to(graph).map_err(error),
            None => Ok(()),
        })
    };
    add()?;
    let unmade = known.take_unmade();
    if unmade.is_empty() {
        return Ok(());
    }
    known.make(&unmade).map_err(error)?;
    add()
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
