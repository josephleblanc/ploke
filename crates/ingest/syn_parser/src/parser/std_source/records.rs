//! The records of the standard library that a machine has. One that is missing is made at the moment when a package is read
//! that needs it, if the program can do that: see [`StdMaker`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{StdMaker, StdVersion};
use crate::parser::{Lost, UnreadFile};
use crate::resolve::impls::{StdRecord, Unfit};

/// Those in one folder. Each is loaded once, and all packages share it.
#[derive(Debug)]
pub struct StdRecords {
    folder: PathBuf,
    unbuilt: Option<StdVersion>,
    maker: Option<StdMaker>,
    loaded: Mutex<HashMap<StdVersion, Arc<StdRecord>>>,
    /// Those that could not be made, with the reason, so that not each scan tries it for seconds. Held while one is made.
    failed: Mutex<HashMap<StdVersion, UnreadFile>>,
}

/// What is known of the packages that one can use. The other members of its workspace are not among them.
#[derive(Debug, Clone, Default)]
pub struct Used {
    /// `None` before the files are parsed, and if whoever parses has no record of it: then ploke knows only a part of the
    /// standard library.
    pub std: Option<UsedStd>,
    /// The same with the other packages: see [`PackageRecords::add_to`](crate::resolve::impls::PackageRecords::add_to).
    /// `None` if they were not read: then nothing is known of them.
    pub packages: Option<Arc<StdRecord>>,
    /// What decides what is in `packages`, if that came from files: see
    /// [`RecordScan::add_to`](crate::resolve::impls::RecordScan::add_to).
    pub(crate) keys: Option<String>,
}

/// The standard library that a package is read with.
#[derive(Debug, Clone)]
pub struct UsedStd {
    pub version: StdVersion,
    pub record: Arc<StdRecord>,
}

impl Used {
    /// All of it in one.
    pub(crate) fn record(&self) -> Option<&StdRecord> {
        let std = self.std.as_ref().map(|std| &*std.record);
        self.packages.as_deref().or(std)
    }
}

/// A record is missing and can be made.
pub(crate) struct ToBeMade;

impl StdRecords {
    pub fn in_folder(folder: PathBuf) -> Self {
        Self {
            folder,
            unbuilt: None,
            maker: None,
            loaded: Mutex::default(),
            failed: Mutex::default(),
        }
    }

    /// Those in the cache folder of the user: `ploke/std` in `$XDG_CACHE_HOME`, or in `.cache` of the home folder. `None` if
    /// there is no such folder. Tests do not use this, since what they find would depend on the machine.
    pub fn of_user() -> Option<Self> {
        let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
        let cache = cache.filter(|folder| folder.is_absolute());
        let cache = cache.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")));
        Some(Self::in_folder(cache?.join("ploke/std")))
    }

    /// Those that are missing are made by `maker`. Without this only those are used that are there.
    pub fn made_by(self, maker: StdMaker) -> Self {
        Self {
            maker: Some(maker),
            ..self
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The folder, and the program that makes records.
    pub(crate) fn program(&self) -> Option<(&Path, &Path)> {
        let maker = self.maker.as_ref()?;
        Some((&self.folder, maker.program()))
    }

    pub(crate) fn unbuilt(&self) -> Option<&StdVersion> {
        self.unbuilt.as_ref()
    }

    /// Takes `version` for a package where Cargo has not built anything, so nothing says with what it will be. Only for tools
    /// that compare with this very compiler.
    pub fn for_unbuilt(self, version: StdVersion) -> Self {
        Self {
            unbuilt: Some(version),
            ..self
        }
    }

    /// The record of `version`, which is made if it is missing. That takes seconds, and other callers wait for it. The error
    /// says why there is none.
    pub fn get(&self, version: &StdVersion) -> Result<UsedStd, UnreadFile> {
        if let Some(used) = self.load(version)? {
            return Ok(used);
        }
        let mut failed = self.failed.lock().expect("no thread stops in between");
        if let Some(used) = self.load(version)? {
            return Ok(used);
        }
        if let Some(error) = failed.get(version) {
            return Err(error.clone());
        }
        let missing = |error: &str| UnreadFile {
            path: version.file_in(&self.folder),
            error: error.to_string(),
            lost: Lost::StdTypes,
        };
        let maker = self.maker.as_ref();
        let maker = maker.ok_or_else(|| {
            missing("There is no record of the standard library, and this program makes none.")
        })?;
        // If something has to be installed first, the next scan sees it.
        let installed = maker.installed(version)?;
        let made = maker.make(&self.folder, version, installed);
        let made = made.and_then(|()| {
            let used = self.load(version)?;
            used.ok_or_else(|| {
                missing("The record of the standard library is not there after it was made.")
            })
        });
        made.inspect_err(|error| {
            failed.insert(version.clone(), error.clone());
        })
    }

    /// The same for a package. `built`: what it was built with, as in `CrateContext::std_version`.
    pub(crate) fn get_or_make(
        &self,
        built: &Result<StdVersion, UnreadFile>,
    ) -> Result<UsedStd, UnreadFile> {
        self.get(self.version_of(built)?)
    }

    /// The record for a package if it is there. This makes none and does not wait for one that is being made.
    pub(crate) fn look_for(
        &self,
        built: &Result<StdVersion, UnreadFile>,
    ) -> Result<Option<UsedStd>, ToBeMade> {
        let Ok(version) = self.version_of(built) else {
            return Ok(None);
        };
        match self.load(version) {
            Ok(None) => {}
            // A damaged one is no record, and is not made again as long as it is there.
            found => return Ok(found.ok().flatten()),
        }
        let has_failed = match self.failed.try_lock() {
            Ok(failed) => failed.contains_key(version),
            // One is being made.
            Err(_) => false,
        };
        let maker = self.maker.as_ref();
        match maker.is_some_and(|maker| !has_failed && maker.installed(version).is_ok()) {
            true => Err(ToBeMade),
            false => Ok(None),
        }
    }

    fn version_of<'a>(
        &'a self,
        built: &'a Result<StdVersion, UnreadFile>,
    ) -> Result<&'a StdVersion, UnreadFile> {
        match (built, &self.unbuilt) {
            (Ok(version), _) | (Err(_), Some(version)) => Ok(version),
            (Err(error), None) => Err(error.clone()),
        }
    }

    /// `None` if there is no file for it. The next call looks again.
    fn load(&self, version: &StdVersion) -> Result<Option<UsedStd>, UnreadFile> {
        let used = |record: &Arc<StdRecord>| UsedStd {
            version: version.clone(),
            record: record.clone(),
        };
        // The others wait, so that they do not load it too.
        let mut loaded = self.loaded.lock().expect("no thread stops in between");
        if let Some(record) = loaded.get(version) {
            return Ok(Some(used(record)));
        }
        let unread = |path: PathBuf, error: String| UnreadFile {
            path,
            error,
            lost: Lost::StdTypes,
        };
        match StdRecord::load(&self.folder, version) {
            Ok(Ok(record)) => {
                let record = loaded.entry(version.clone()).insert_entry(Arc::new(record));
                Ok(Some(used(record.get())))
            }
            Ok(Err(Unfit::Missing)) => Ok(None),
            Ok(Err(Unfit::Other(path))) => {
                let error = "This record of the standard library is damaged. Delete it, and ploke makes it again.";
                Err(unread(path, error.to_string()))
            }
            Err(error) => Err(unread(self.folder.clone(), error.to_string())),
        }
    }
}
