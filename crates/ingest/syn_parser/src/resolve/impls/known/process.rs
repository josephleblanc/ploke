//! Makes the records of all outside packages of a workspace in a process of its own, as [`StdMaker`] does for the standard
//! library: what it takes to read them is given back when it ends. It reads the manifests of the workspace, and none of its
//! code. Each record is a file as soon as it is made, so a stop loses only the current one.
//!
//! [`StdMaker`]: crate::parser::std_source::StdMaker

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use super::{
    NoRecord, PackageRecords,
    file::{READER, lock, remove_parts, remove_unused},
};
use crate::{
    discovery::{ManifestKind, discover_with_packages, try_parse_manifest},
    error::SynParserError,
    parser::{
        KnownPackages,
        std_source::{StdRecords, StdVersion},
    },
};

/// The first argument of the process. See [`make_if_asked`](crate::parser::std_source::make_if_asked).
pub(crate) const ARGUMENT: &str = "make-package-records";

/// The folders of both kinds of records.
#[derive(Debug, Clone)]
pub struct RecordFolders {
    /// The record of the standard library has to be there already.
    pub std: PathBuf,
    pub packages: PathBuf,
    /// See [`StdRecords::for_unbuilt`].
    pub unbuilt: Option<StdVersion>,
}

impl RecordFolders {
    /// Starts `program`, which has to begin with [`make_if_asked`](crate::parser::std_source::make_if_asked), and waits until
    /// it has made all records that the code in `roots` needs. Each is a package, or a workspace with all its members. None
    /// of them gets a record itself.
    pub fn make_by(&self, program: &Path, roots: &[PathBuf]) -> Result<(), SynParserError> {
        let mut command = Command::new(program);
        command.args([ARGUMENT, READER]);
        command.args([&self.std, &self.packages]);
        let unbuilt = self.unbuilt.as_ref();
        command.args(unbuilt.map_or(["", "", ""], |of| [&of.release, &of.commit, &of.target]));
        command.args(roots);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let failed = |why: String| {
            SynParserError::InternalState(format!("the records of packages were not made: {why}"))
        };
        let done = command.stderr(Stdio::piped()).output();
        let done = done.map_err(|error| failed(format!("{}: {error}", program.display())))?;
        let said = String::from_utf8_lossy(&done.stderr);
        if !done.status.success() {
            return Err(failed(format!("{}\n{}", done.status, said.trim())));
        }
        for line in said.lines() {
            log::warn!("{line}");
        }
        Ok(())
    }
}

/// `arguments`: as [`RecordFolders::make_by`] gives them. The result names the packages without a record.
pub(crate) fn make_as_told(arguments: &[OsString]) -> Result<Vec<String>, SynParserError> {
    let wrong = |why: &str| SynParserError::InternalState(why.to_string());
    let [reader, std, packages, release, commit, target, roots @ ..] = arguments else {
        return Err(wrong("ploke starts itself with this. It is no command"));
    };
    if reader != READER {
        return Err(wrong(
            "the program on disk is another one than the one that runs, and would make records that this one cannot use",
        ));
    }
    let text = |argument: &OsString| argument.to_string_lossy().into_owned();
    let version = StdVersion {
        release: text(release),
        commit: text(commit),
        target: text(target),
    };
    let records = StdRecords::in_folder(std.into());
    let records = match release.is_empty() {
        true => records,
        false => records.for_unbuilt(version),
    };
    let known = KnownPackages::default().with_std(records);
    let roots: Vec<_> = roots.iter().map(PathBuf::from).collect();
    let missing = make(&roots, &known, Path::new(packages))?;
    let missing = missing.iter();
    let lines = missing.map(|NoRecord { from, name, why }| {
        format!("no record of `{name}`, which `{from}` uses: {why:?}")
    });
    Ok(lines.collect())
}

/// Of several processes one works, and the others wait and then find what it has made.
pub(super) fn make(
    roots: &[PathBuf],
    known: &KnownPackages,
    folder: &Path,
) -> Result<Vec<NoRecord>, SynParserError> {
    let locked = lock(folder).and_then(|lock| remove_parts(folder).map(|()| lock));
    let _lock = locked.map_err(|error| SynParserError::InternalState(error.to_string()))?;
    let mut members = Vec::new();
    for root in roots {
        let workspace = try_parse_manifest(root, ManifestKind::WorkspaceRoot)?.workspace;
        members.extend(workspace.map_or_else(|| vec![root.clone()], |all| all.members));
    }
    let mut contexts = Vec::new();
    for member in members {
        for (_, mut context) in discover_with_packages(&member, known)?.crate_contexts {
            let std = known.std_record(&context);
            let std = std.map_err(|unread| SynParserError::InternalState(unread.error))?;
            context.read_with(std);
            contexts.push(context);
        }
    }
    let Some(first) = contexts.first() else {
        return Ok(Vec::new());
    };
    if first.used.std.is_none() {
        let name = &first.name;
        let why =
            format!("`{name}` has no record of the standard library, so its packages get none");
        return Err(SynParserError::InternalState(why));
    }
    let records = PackageRecords::new(known, first).with_files(folder.into(), first);
    let mut records = records.beside_code(contexts.iter());
    for context in &contexts {
        records.make_below(context)?;
    }
    let removed = remove_unused(folder);
    removed.map_err(|error| SynParserError::InternalState(error.to_string()))?;
    Ok(records.missing().cloned().collect())
}
