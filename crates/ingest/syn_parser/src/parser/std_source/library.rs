//! The source files that a compiled library names: `libcore-<hash>.rmeta` of the toolchain.

use std::collections::{BTreeMap, BTreeSet};

use super::StdError;

/// Ends each text in the file.
const TEXT_END: u8 = 0xc1;
/// After the path of a file: what the path is good for, `0` for MD5, and the length of the place for the sum.
const IS_MD5: [u8; 3] = [0x3b, 0, 32];

/// Where rustc had the source of a library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Rust's repository: `/rustc/<commit>/library/core/src/lib.rs`.
    Rust,
    /// A package from crates.io: `/cargo/registry/<number>/hashbrown-0.17.1/src/lib.rs`.
    Registry,
}

/// The source files by their path from the root of Rust's repository, `library/core/src/lib.rs`, or of the registry, with
/// their MD5.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFiles {
    /// The commit that all of them are from, or the number of the registry.
    pub commit: String,
    pub sums: BTreeMap<String, [u8; 16]>,
}

impl LibraryFiles {
    /// `library`: the bytes of an `.rmeta`. rustc 1.101 writes `/rustc/<commit>/library/core/src/lib.rs` and its MD5. If
    /// another version writes something else, this is an error.
    pub fn of(library: &[u8], origin: Origin) -> Result<Self, StdError> {
        let root: &[u8] = match origin {
            Origin::Rust => b"/rustc/",
            Origin::Registry => b"/cargo/registry/",
        };
        let error = |error: String| StdError::Library(error);
        let mut commits = BTreeSet::new();
        let mut found: BTreeMap<String, Option<[u8; 16]>> = BTreeMap::new();
        let mut rest = library;
        while let Some(start) = position(rest, root) {
            rest = &rest[start + root.len()..];
            let Some(end) = rest.iter().position(|byte| *byte == TEXT_END) else {
                break;
            };
            let Ok(path) = std::str::from_utf8(&rest[..end]) else {
                continue;
            };
            let Some((commit, path)) = path.split_once('/') else {
                continue;
            };
            // Text in the docs can start like this too.
            let is_commit = commit.bytes().all(|byte| byte.is_ascii_hexdigit());
            if !is_commit || !path.ends_with(".rs") {
                continue;
            }
            commits.insert(commit.to_string());
            let sum = found.entry(plain(path)).or_default();
            // The path is there twice, and the sum is after the second one.
            let Some(after) = rest[end + 1..].strip_prefix(&IS_MD5) else {
                continue;
            };
            let place = after.get(..32).map(|place| place.split_at(16));
            let Some((value, [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])) = place else {
                continue;
            };
            let value = value.try_into().expect("16 bytes");
            if sum.replace(value).is_some_and(|old| old != value) {
                return Err(error(format!("`{path}` has two sums")));
            }
        }
        let mut commits = commits.into_iter();
        let (Some(commit), None) = (commits.next(), commits.next()) else {
            return Err(error("it does not name one commit".to_string()));
        };
        let sums = found.into_iter().map(|(path, sum)| match sum {
            Some(sum) => Ok((path, sum)),
            None => Err(error(format!("`{path}` has no MD5 that ploke can read"))),
        });
        Ok(Self {
            commit,
            sums: sums.collect::<Result<_, _>>()?,
        })
    }
}

/// `library/core/src/../../stdarch/a.rs`, from a `#[path]`, without the way back.
fn plain(path: &str) -> String {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn position(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    let mut from = 0;
    loop {
        from += bytes[from..].iter().position(|byte| *byte == wanted[0])?;
        if bytes[from..].starts_with(wanted) {
            return Some(from);
        }
        from += 1;
    }
}

/// What rustc writes for a file. `root`: `/rustc/<commit>`. `kind`: 0 for MD5.
#[cfg(any(test, feature = "test_tables"))]
pub(super) fn entry(root: &str, path: &str, kind: u8, sum: [u8; 16]) -> Vec<u8> {
    let name = format!("{root}/{path}");
    let mut bytes = [name.as_bytes(), &[TEXT_END, b'J'], name.as_bytes()].concat();
    bytes.extend([TEXT_END, IS_MD5[0], kind, IS_MD5[2]]);
    bytes.extend(sum);
    bytes.extend([0; 16]);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(commit: &str, path: &str, kind: u8) -> Vec<u8> {
        super::entry(commit, path, kind, [7; 16])
    }

    #[test]
    fn each_named_file_has_its_sum() {
        let library = [
            b"rust\0\xc1/rustc/no".to_vec(),
            entry("/rustc/abc", "library/core/src/x/../lib.rs", 0),
            entry("/rustc/abc", "library/core/src/doc.md", 9),
        ]
        .concat();
        let files = LibraryFiles::of(&library, Origin::Rust).expect("reads");
        assert_eq!(files.commit, "abc");
        let expected = [("library/core/src/lib.rs".to_string(), [7; 16])];
        assert_eq!(files.sums, expected.into());
    }

    #[test]
    fn what_another_rustc_could_write_is_an_error() {
        let known = entry("/rustc/abc", "a.rs", 0);
        let other_kind = [known.clone(), entry("/rustc/abc", "b.rs", 2)].concat();
        let two_commits = [known, entry("/rustc/abd", "b.rs", 0)].concat();
        for library in [other_kind, two_commits, b"rust".to_vec()] {
            let error = LibraryFiles::of(&library, Origin::Rust).unwrap_err();
            assert!(matches!(error, StdError::Library(_)), "{error}");
        }
    }
}
