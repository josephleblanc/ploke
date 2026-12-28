//! The path of a source file as its package sees it.

use std::fmt;
use std::path::{Component, Path, PathBuf};

/// The path from the folder of a package to one of its source files, such as `src/lib.rs`.
///
/// IDs are made from this and not from the path on this machine, so that one package has the same IDs in every folder it is
/// checked out in. A file outside the package, which `#[path]` allows, starts with `..`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PackagePath(PathBuf);

/// One of the two paths is absolute and the other is not, so nothing leads from one to the other.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("no path leads from the package folder {} to the file {}", package.display(), file.display())]
pub struct NoPathInPackage {
    pub package: PathBuf,
    pub file: PathBuf,
}

impl PackagePath {
    /// Compares the paths as written. It does not look at the disk, so give both in the same form.
    pub fn new(package: &Path, file: &Path) -> Result<Self, NoPathInPackage> {
        if package.is_absolute() != file.is_absolute() {
            return Err(NoPathInPackage {
                package: package.to_path_buf(),
                file: file.to_path_buf(),
            });
        }
        let (from, to) = (plain(package), plain(file));
        let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
        let up = from[shared..].iter().map(|_| Component::ParentDir);
        let down = to[shared..].iter().copied();
        Ok(Self(up.chain(down).collect()))
    }

    pub fn as_path(&self) -> &Path {
        &self.0
    }

    /// The bytes that go into an ID: the parts with `/` between them, on every platform.
    pub(crate) fn id_bytes(&self) -> Vec<u8> {
        let parts: Vec<&[u8]> = self
            .0
            .components()
            .map(|part| part.as_os_str().as_encoded_bytes())
            .collect();
        parts.join(&b"/"[..])
    }
}

impl fmt::Display for PackagePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.display().fmt(f)
    }
}

/// The parts of a path without `.` and without `name/..`.
fn plain(path: &Path) -> Vec<Component<'_>> {
    let mut parts = Vec::new();
    for part in path.components() {
        match (part, parts.last()) {
            (Component::CurDir, _) => {}
            (Component::ParentDir, Some(Component::Normal(_))) => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(package: &str, file: &str) -> String {
        let path = PackagePath::new(Path::new(package), Path::new(file));
        path.expect("a path").to_string()
    }

    #[test]
    fn the_folder_of_the_package_does_not_matter() {
        assert_eq!(path("/a/b", "/a/b/src/lib.rs"), "src/lib.rs");
        assert_eq!(path("/c", "/c/src/lib.rs"), "src/lib.rs");
        assert_eq!(path("c/./d/../e/", "c/e/src/lib.rs"), "src/lib.rs");
    }

    #[test]
    fn a_file_outside_the_package_goes_up() {
        assert_eq!(path("/a/b", "/a/shared/x.rs"), "../shared/x.rs");
        assert_eq!(path("/a/b", "/a/b/src/../../shared/x.rs"), "../shared/x.rs");
    }

    #[test]
    fn an_absolute_and_a_relative_path_do_not_mix() {
        assert!(PackagePath::new(Path::new("/a"), Path::new("a/src/lib.rs")).is_err());
        assert!(PackagePath::new(Path::new("a"), Path::new("/a/src/lib.rs")).is_err());
    }
}
