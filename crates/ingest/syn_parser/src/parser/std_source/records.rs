//! The records of the standard library that a machine has. This only uses a file that is there. Who makes one does that in a
//! process of its own, since it takes a gigabyte, which the process does not give back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::StdVersion;
use crate::parser::{Lost, UnreadFile};
use crate::resolve::impls::{StdRecord, Unfit};

/// Those in one folder. Each is loaded once, and all packages share it.
#[derive(Debug)]
pub struct StdRecords {
    folder: PathBuf,
    unbuilt: Option<StdVersion>,
    loaded: Mutex<HashMap<StdVersion, Arc<StdRecord>>>,
}

/// What a package is read with.
#[derive(Debug, Clone)]
pub struct UsedStd {
    pub version: StdVersion,
    pub record: Arc<StdRecord>,
}

impl StdRecords {
    pub fn in_folder(folder: PathBuf) -> Self {
        Self {
            folder,
            unbuilt: None,
            loaded: Mutex::default(),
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

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Takes `version` for a package where Cargo has not built anything, so nothing says with what it will be. Only for tools
    /// that compare with this very compiler.
    pub fn for_unbuilt(self, version: StdVersion) -> Self {
        Self {
            unbuilt: Some(version),
            ..self
        }
    }

    /// `built`: what the package was built with. `None` if there is no file for it. The next call looks again.
    pub(crate) fn load(&self, built: Option<&StdVersion>) -> Result<Option<UsedStd>, UnreadFile> {
        let Some(version) = built.or(self.unbuilt.as_ref()) else {
            return Ok(None);
        };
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
                let error = "it is damaged, or is not what its name says";
                Err(unread(path, error.to_string()))
            }
            Err(error) => Err(unread(self.folder.clone(), error.to_string())),
        }
    }
}
