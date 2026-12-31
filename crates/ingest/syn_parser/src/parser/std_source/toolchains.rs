//! Finds the installed toolchain that a package was built with.
//!
//! Its commit decides, and nothing of what the package says is run. rustup's own `rustc` is not asked: it can download a
//! toolchain that the folder it is started in names.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::{StdVersion, sysroot};

/// The toolchains on this machine.
#[derive(Debug, Clone)]
pub(super) struct Toolchains {
    /// The folder of rustup.
    rustup: Option<PathBuf>,
    /// `$PATH`, for a rustc that is installed without rustup.
    path: Option<OsString>,
    answers: Arc<Mutex<HashMap<PathBuf, Answer>>>,
}

/// What a rustc has said of itself. It is asked again if its file is another one.
#[derive(Debug, Clone)]
struct Answer {
    changed: Option<SystemTime>,
    /// Its commit and its folder. `None` if it does not work.
    found: Option<(String, PathBuf)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Toolchain {
    pub rustc: PathBuf,
    pub root: PathBuf,
    /// As rustup calls it. `None` if it is not from there.
    pub name: Option<String>,
}

impl Toolchains {
    pub(super) fn of_user() -> Self {
        let rustup = std::env::var_os("RUSTUP_HOME").filter(|folder| !folder.is_empty());
        let rustup = rustup.map(PathBuf::from);
        let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".rustup"));
        Self {
            rustup: rustup.or_else(home),
            path: std::env::var_os("PATH"),
            answers: Arc::default(),
        }
    }

    /// Only those that rustup has in this folder.
    pub(super) fn in_folder(rustup: PathBuf) -> Self {
        Self {
            rustup: Some(rustup),
            path: None,
            answers: Arc::default(),
        }
    }

    /// Where these are looked for, to name it to the user.
    pub(super) fn folder(&self) -> PathBuf {
        let folder = self.rustup.as_ref().map(|rustup| rustup.join("toolchains"));
        folder.unwrap_or_else(|| PathBuf::from("toolchains"))
    }

    /// Those whose rustc is of the commit of `version`. rustup can have one release under several names, such as `stable` and
    /// `1.101.0`, each with components of its own.
    pub(super) fn find(&self, version: &StdVersion) -> Vec<Toolchain> {
        let mut all = self.of_rustup();
        all.extend(self.of_path().map(|rustc| (rustc, None)));
        let same = all.into_iter().filter_map(|(rustc, name)| {
            let (commit, root) = self.ask(&rustc)?;
            (commit == version.commit).then_some(Toolchain { rustc, root, name })
        });
        same.collect()
    }

    fn of_rustup(&self) -> Vec<(PathBuf, Option<String>)> {
        let folders = std::fs::read_dir(self.folder()).into_iter().flatten();
        let folders = folders.flatten().map(|folder| {
            let name = folder.file_name().to_string_lossy().into_owned();
            (program(&folder.path().join("bin"), "rustc"), Some(name))
        });
        let mut found: Vec<_> = folders.filter(|(rustc, _)| rustc.is_file()).collect();
        found.sort();
        found
    }

    /// The `rustc` that a shell would start, if it is not rustup.
    fn of_path(&self) -> Option<PathBuf> {
        let folders = std::env::split_paths(self.path.as_ref()?);
        let mut programs = folders
            .filter(|folder| folder.is_absolute())
            .map(|folder| program(&folder, "rustc"));
        let rustc = programs.find(|rustc| rustc.is_file())?;
        // rustup puts itself there under each name, as a link or as a copy beside its own file.
        let real = rustc.canonicalize().ok()?;
        let is_rustup = real.file_stem().is_some_and(|name| name == "rustup")
            || program(rustc.parent()?, "rustup").is_file();
        (!is_rustup).then_some(rustc)
    }

    fn ask(&self, rustc: &Path) -> Option<(String, PathBuf)> {
        let changed = rustc.metadata().and_then(|file| file.modified()).ok();
        let mut answers = self.answers.lock().expect("no thread stops in between");
        if let Some(answer) = answers.get(rustc)
            && answer.changed == changed
        {
            return answer.found.clone();
        }
        let version = StdVersion::ask(rustc, None).ok();
        let found = version.and_then(|version| Some((version.commit, sysroot(rustc).ok()?)));
        let answer = Answer {
            changed,
            found: found.clone(),
        };
        answers.insert(rustc.to_path_buf(), answer);
        found
    }
}

fn program(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::parser::std_source::small;

    fn version(commit: &str) -> StdVersion {
        let said = small::SAID.replace("commit-hash: abc", &format!("commit-hash: {commit}"));
        StdVersion::of_text(&said, None).expect("a version")
    }

    #[test]
    fn a_toolchain_is_found_by_its_commit() {
        let folder = tempfile::tempdir().expect("a folder");
        small::toolchain(folder.path(), "stable-small");
        let toolchains = Toolchains::in_folder(folder.path().to_path_buf());
        let found = toolchains.find(&version("abc"));
        let [found] = &found[..] else {
            panic!("{found:?}");
        };
        assert_eq!(found.name.as_deref(), Some("stable-small"));
        assert_eq!(found.root, folder.path().join("toolchains/stable-small"));
        assert_eq!(toolchains.find(&version("abd")), []);
    }

    /// `$PATH` has the rustc of a system without rustup. rustup's own one is left out.
    #[test]
    fn rustup_is_not_started() {
        let folder = tempfile::tempdir().expect("a folder");
        small::toolchain(folder.path(), "system");
        let bin = folder.path().join("toolchains/system/bin");
        let of_path = |bin: &Path| Toolchains {
            rustup: None,
            path: Some(bin.into()),
            answers: Arc::default(),
        };
        let found = of_path(&bin).find(&version("abc"));
        let found: Vec<_> = found.into_iter().map(|one| (one.rustc, one.name)).collect();
        assert_eq!(found, [(bin.join("rustc"), None)]);

        let copies = folder.path().join("copies");
        std::fs::create_dir(&copies).expect("a folder");
        std::fs::copy(bin.join("rustc"), copies.join("rustup")).expect("a file");
        symlink("rustup", copies.join("rustc")).expect("a link");
        assert_eq!(of_path(&copies).find(&version("abc")), []);
        std::fs::remove_file(copies.join("rustc")).expect("removed");
        std::fs::copy(bin.join("rustc"), copies.join("rustc")).expect("a file");
        assert_eq!(of_path(&copies).find(&version("abc")), []);
    }
}
