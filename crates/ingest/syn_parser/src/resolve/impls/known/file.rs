//! The file with the record of a toolchain. Reading the source takes seconds and a gigabyte, and the source of a toolchain
//! never changes. So it is read once, and every program and project after that uses the file.

use std::{
    fmt,
    fs::File,
    io::{ErrorKind, Read as _, Write as _},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use super::{
    super::ty::PackageId,
    Known, Record, StdRecord,
    make::{Source, record_of},
};
use crate::{
    error::SynParserError,
    parser::std_source::{StdError, StdSource, StdVersion, md5::md5},
};

/// The hash of the code that makes a record: see `build.rs`. A file that other code has made can lack what this code finds, or
/// have another form. So it has another name, and is not used.
pub(crate) const READER: &str = env!("READER_HASH");

/// Why there is no record in a file.
#[derive(Debug)]
pub enum Unfit {
    Missing,
    /// It is not what its name says, or has been changed.
    Other(PathBuf),
}

impl fmt::Debug for StdRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StdRecord").finish_non_exhaustive()
    }
}

impl StdVersion {
    /// Different for each toolchain, target and code that makes a record.
    pub fn label(&self) -> String {
        self.head_by(READER)
    }

    /// The file with the record in `folder`.
    pub fn file_in(&self, folder: &Path) -> PathBuf {
        self.file_by(folder, READER)
    }

    /// The first lines of the file. Different for each toolchain, target and `reader`.
    pub(super) fn head_by(&self, reader: &str) -> String {
        let Self {
            release,
            commit,
            target,
        } = self;
        format!("ploke std {reader}\n{release}\n{commit}\n{target}\n")
    }

    pub(super) fn file_by(&self, folder: &Path, reader: &str) -> PathBuf {
        let Self {
            release,
            commit,
            target,
        } = self;
        folder.join(format!("{release}-{commit}-{target}-{reader}"))
    }
}

impl StdRecord {
    /// `sources`: `core`, `alloc` and `std`, or others in their place. Each can use those before it.
    pub fn of(sources: &[Source<'_>]) -> Result<Self, SynParserError> {
        let bytes = bytes_of_std(&record_of(sources)?)?;
        let record = of_std(bytes);
        Ok(Self(record))
    }

    /// The record of `version` in `folder`.
    pub fn load(folder: &Path, version: &StdVersion) -> Result<Result<Self, Unfit>, StdError> {
        let path = version.file_by(folder, READER);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(Err(Unfit::Missing));
            }
            Err(error) => return Err(StdError::at(&path, error)),
        };
        Ok(match inside(bytes, version) {
            Some(bytes) => {
                note_use(&path);
                Ok(Self(of_std(bytes)))
            }
            None => Err(Unfit::Other(path)),
        })
    }

    /// Reads `source`, which has to be that of `version`, and writes the record of it into `folder`. One that is there is
    /// replaced.
    pub fn make(folder: &Path, version: &StdVersion, source: &StdSource) -> Result<Self, StdError> {
        let mut packages = Vec::new();
        for name in source.packages()? {
            let package = source.read(name)?;
            if let Some(found) = package.commit
                && found != version.commit
            {
                return Err(StdError::OtherVersion {
                    expected: version.commit.clone(),
                    found,
                });
            }
            packages.push(package.output);
        }
        let sources: Vec<_> = packages
            .iter()
            .map(|output| {
                let graph = output.merged_graph.as_ref();
                let graph = graph.expect("a package that is read has a graph");
                (graph, &output.module_trees[..])
            })
            .collect();
        let known = record_of(&sources).map_err(Box::new)?;
        let bytes = bytes_of_std(&known).map_err(Box::new)?;
        drop(known);
        drop(packages);

        let mut all = version.head_by(READER).into_bytes();
        all.extend(md5(&bytes));
        all.extend(&bytes);
        let path = version.file_by(folder, READER);
        write_whole(&path, &all).map_err(|error| StdError::at(&path, error))?;
        Ok(Self(of_std(bytes)))
    }

    /// The record of `version`, from `folder` if it is there and fits, else from the source. `source` is asked only then. Of
    /// several processes one makes it, and the others wait for that.
    pub fn load_or_make(
        folder: &Path,
        version: &StdVersion,
        source: impl FnOnce() -> Result<StdSource, StdError>,
    ) -> Result<Self, StdError> {
        if let Ok(record) = Self::load(folder, version)? {
            return Ok(record);
        }
        let _lock = lock(folder)?;
        match Self::load(folder, version)? {
            Ok(record) => Ok(record),
            Err(Unfit::Missing | Unfit::Other(_)) => {
                remove_parts(folder)?;
                remove_unused(folder)?;
                Self::make(folder, version, &source()?)
            }
        }
    }
}

/// Whoever reads at the same time sees the old file or the new one, never a part.
pub(super) fn write_whole(path: &Path, all: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = beside(path, &format!("{PART}{}", std::process::id()));
    let write = || {
        let mut file = File::create(&part)?;
        file.write_all(all)?;
        // Else the name can be on disk before the content, if the machine stops.
        file.sync_all()?;
        std::fs::rename(&part, path)
    };
    write().inspect_err(|_| {
        // On a full disk it would only be in the way.
        let _ = std::fs::remove_file(&part);
    })
}

/// Follows the name of a record in that of a file which is not written to its end. The number of the process is behind it.
const PART: &str = ".part";

fn beside(path: &Path, end: &str) -> PathBuf {
    let mut path = path.as_os_str().to_os_string();
    path.push(end);
    path.into()
}

/// Held until the file is closed, which the system does if the process is stopped. One for all records of the folder, so that
/// no two gigabytes are used at a time.
pub(super) fn lock(folder: &Path) -> Result<File, StdError> {
    std::fs::create_dir_all(folder).map_err(|error| StdError::at(folder, error))?;
    let path = folder.join("lock");
    let file = File::options().create(true).append(true).open(&path);
    let file = file.map_err(|error| StdError::at(&path, error))?;
    match file.lock() {
        // Some network drives have no locks. Then two processes can do the same work, and one file replaces the other.
        Err(error) if error.kind() != ErrorKind::Unsupported => Err(StdError::at(&path, error)),
        _ => Ok(file),
    }
}

const HOUR: Duration = Duration::from_secs(60 * 60);

/// After this time a file goes that nobody has used, with a record of this reader or of another one. There is a new reader
/// with each change of the code that reads, and two of them can be in use at the same time.
const UNUSED: [Duration; 2] = [HOUR.saturating_mul(24 * 30), HOUR.saturating_mul(24)];

/// Notes that the file at `path` is in use.
pub(super) fn note_use(path: &Path) {
    let now = SystemTime::now();
    let changed = path.metadata().and_then(|of| of.modified());
    if changed.is_ok_and(|then| now.duration_since(then).is_ok_and(|age| age < HOUR)) {
        return;
    }
    let file = File::options().append(true).open(path);
    // In a folder where nothing can be written, nothing is deleted either.
    if let Err(error) = file.and_then(|file| file.set_modified(now)) {
        log::debug!("{}: {error}", path.display());
    }
}

/// Deletes the records that nobody uses any more. The caller has the lock, so no other process makes one now. One that wants
/// to read such a file makes the record again.
pub(super) fn remove_unused(folder: &Path) -> Result<(), StdError> {
    let now = SystemTime::now();
    let entries = std::fs::read_dir(folder).map_err(|error| StdError::at(folder, error))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(is_own) = is_of_this_reader(&path) else {
            continue;
        };
        let changed = entry.metadata().and_then(|of| of.modified());
        let changed = changed.map_err(|error| StdError::at(&path, error))?;
        let unused = now.duration_since(changed).unwrap_or_default();
        if unused > UNUSED[usize::from(!is_own)] {
            std::fs::remove_file(&path).map_err(|error| StdError::at(&path, error))?;
        }
    }
    Ok(())
}

/// `None` if it is no record. Each begins with `ploke`, what it is of, and the reader.
fn is_of_this_reader(path: &Path) -> Option<bool> {
    let mut start = Vec::new();
    let file = File::open(path).ok()?;
    file.take(200).read_to_end(&mut start).ok()?;
    let line = start.split(|byte| *byte == b'\n').next()?;
    let line = std::str::from_utf8(line).ok()?;
    match line.split(' ').collect::<Vec<_>>()[..] {
        ["ploke", "std" | "package", reader] => Some(reader == READER),
        _ => None,
    }
}

/// What processes have left that were stopped while they wrote. None writes now, as the caller has the lock.
pub(super) fn remove_parts(folder: &Path) -> Result<(), StdError> {
    let entries = std::fs::read_dir(folder).map_err(|error| StdError::at(folder, error))?;
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().contains(PART) {
            let path = entry.path();
            std::fs::remove_file(&path).map_err(|error| StdError::at(&path, error))?;
        }
    }
    Ok(())
}

pub(super) fn of_std(bytes: Vec<u8>) -> Known {
    Known::of_std(Record::from_bytes(bytes, vec![PackageId::STD]))
}

pub(super) fn bytes_of_std(record: &Record) -> Result<Vec<u8>, SynParserError> {
    let (bytes, packages) = record.to_bytes(PackageId::STD)?;
    match packages[..] {
        [PackageId::STD] => Ok(bytes),
        _ => Err(SynParserError::InternalState(
            "the standard library uses another package".to_string(),
        )),
    }
}

/// The bytes of the record, if the file is that of `version` and nothing in it has changed.
fn inside(mut all: Vec<u8>, version: &StdVersion) -> Option<Vec<u8>> {
    let rest = all.strip_prefix(version.head_by(READER).as_bytes())?;
    let (sum, bytes) = rest.split_first_chunk::<16>()?;
    if md5(bytes) != *sum {
        return None;
    }
    let start = all.len() - bytes.len();
    all.drain(..start);
    all.shrink_to_fit();
    Some(all)
}
