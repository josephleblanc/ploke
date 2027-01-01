//! The files with the records of outside packages. Cargo never changes a finished download, so its record is made once.
//!
//! The name of a file is the hash of all that decides what is in it: [`Packages::key_text`], the same of all packages below,
//! the standard library and the code of ploke that reads. Some files are only known to be read afterwards, by `include!` or a
//! `mod` line that leads elsewhere. So they stand in the file with their hashes, as in the dep-info of Cargo, and are compared
//! before it is used.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use ploke_core::file_hash::FileHash;

use super::file::{READER, note_use, write_whole};
use crate::{
    discovery::CrateContext,
    error::SynParserError,
    parser::{ParsedCodeGraph, std_source::md5::md5},
};

#[cfg(doc)]
use crate::parser::expand::Packages;

/// The hash of what decides a record.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Key(String);

impl Key {
    pub(super) fn of(parts: &[&str]) -> Self {
        let mut text = READER.to_string();
        for part in parts {
            text += &format!("\n{} {part}", part.len());
        }
        Self(hex(&FileHash::from_bytes(text.as_bytes()).0))
    }

    pub(super) fn text(&self) -> &str {
        &self.0
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What is in a file.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Kept {
    /// The packages that the bytes name by their place here. The first is the package itself.
    pub(super) packages: Vec<Key>,
    /// See [`Reach::loaded`](super::Reach::loaded).
    pub(super) loaded: Vec<Key>,
    pub(super) read: Vec<AlsoRead>,
    /// The bytes of the record, or why ploke cannot read the package, so that nobody tries it again.
    pub(super) record: Result<Vec<u8>, String>,
}

/// A file that the key does not cover, as it was. `None` if it was not there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AlsoRead {
    path: String,
    hash: Option<String>,
}

impl AlsoRead {
    fn now(path: &Path) -> Result<Option<String>, SynParserError> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Some(hex(&FileHash::from_bytes(&bytes).0))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(at(path, &error)),
        }
    }

    /// Those of `graph`. `found`: what discovery says of the package. `is_download`: whether nothing in its folder changes.
    /// `None` if one has a path that cannot be written down, or cannot be read again.
    pub(super) fn of(
        graph: &ParsedCodeGraph,
        found: &CrateContext,
        is_download: bool,
    ) -> Option<Vec<Self>> {
        let is_covered = |path: &Path| match is_download {
            true => path.starts_with(&found.root_path),
            false => found.files.iter().any(|file| file == path),
        };
        let calls = graph.graph.macro_calls.iter();
        let included = calls.filter_map(|call| call.included.as_ref());
        let included = included.map(|file| (&*file.path, file.hash.map(|hash| hex(&hash.0))));
        let mut all = Vec::new();
        for (path, hash) in included.filter(|(path, _)| !is_covered(path)) {
            all.push((path, hash));
        }
        let files = graph.crate_context.iter().flat_map(|of| &of.files);
        for path in files.filter(|path| !is_covered(path)) {
            all.push((path, Self::now(path).ok()?));
        }
        let all = all.into_iter().map(|(path, hash)| {
            let path = path.to_str().filter(|path| !path.contains('\n'))?;
            let path = path.to_string();
            Some(Self { path, hash })
        });
        all.collect()
    }
}

fn at(path: &Path, error: &std::io::Error) -> SynParserError {
    SynParserError::InternalState(format!("the record {}: {error}", path.display()))
}

impl Kept {
    fn path(folder: &Path, key: &Key) -> PathBuf {
        folder.join(&key.0)
    }

    /// The file of `key` in `folder`. `None` if there is none, or if it has to be made again.
    pub(super) fn load(folder: &Path, key: &Key) -> Result<Option<Self>, SynParserError> {
        let path = Self::path(folder, key);
        let all = match std::fs::read(&path) {
            Ok(all) => all,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(at(&path, &error)),
        };
        let Some(kept) = Self::from_file(all, key) else {
            return Ok(None);
        };
        for file in &kept.read {
            if AlsoRead::now(Path::new(&file.path))? != file.hash {
                return Ok(None);
            }
        }
        note_use(&path);
        Ok(Some(kept))
    }

    pub(super) fn store(&self, folder: &Path, key: &Key) -> Result<(), SynParserError> {
        let path = Self::path(folder, key);
        write_whole(&path, &self.to_file(key)).map_err(|error| at(&path, &error))
    }

    fn to_file(&self, key: &Key) -> Vec<u8> {
        let Self {
            packages,
            loaded,
            read,
            record,
        } = self;
        let bytes = match record {
            Ok(bytes) => bytes,
            Err(why) => why.as_bytes(),
        };
        let is_refused = usize::from(record.is_err());
        let counts = [packages.len(), loaded.len(), read.len(), is_refused];
        let mut rest = format!("{}\n", counts.map(|count| count.to_string()).join(" "));
        for key in packages.iter().chain(loaded) {
            rest += &format!("{}\n", key.0);
        }
        for AlsoRead { path, hash } in read {
            rest += &format!("{} {path}\n", hash.as_deref().unwrap_or("-"));
        }
        let mut rest = rest.into_bytes();
        rest.extend(bytes);
        let mut all = head(key).into_bytes();
        all.extend(md5(&rest));
        all.extend(rest);
        all
    }

    /// `None` if it is not the file of `key`, or not all of it.
    fn from_file(mut all: Vec<u8>, key: &Key) -> Option<Self> {
        let rest = all.strip_prefix(head(key).as_bytes())?;
        let (sum, mut rest) = rest.split_first_chunk::<16>()?;
        if md5(rest) != *sum {
            return None;
        }
        let mut line = || {
            let end = rest.iter().position(|byte| *byte == b'\n')?;
            let (line, more) = rest.split_at(end);
            rest = &more[1..];
            std::str::from_utf8(line).ok()
        };
        let counts = line()?.split(' ').map(str::parse);
        let counts: Vec<usize> = counts.collect::<Result<_, _>>().ok()?;
        let [packages, loaded, read, is_refused] = counts[..] else {
            return None;
        };
        let mut keys = |count| {
            let keys = (0..count).map(|_| Some(Key(line()?.to_string())));
            keys.collect::<Option<Vec<_>>>()
        };
        let (packages, loaded) = (keys(packages)?, keys(loaded)?);
        let read = (0..read).map(|_| {
            let (hash, path) = line()?.split_once(' ')?;
            Some(AlsoRead {
                path: path.to_string(),
                hash: (hash != "-").then(|| hash.to_string()),
            })
        });
        let read = read.collect::<Option<_>>()?;
        let start = all.len() - rest.len();
        all.drain(..start);
        all.shrink_to_fit();
        Some(Self {
            packages,
            loaded,
            read,
            record: match is_refused {
                0 => Ok(all),
                _ => Err(String::from_utf8(all).ok()?),
            },
        })
    }
}

fn head(key: &Key) -> String {
    format!("ploke package {READER}\n{}\n", key.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gives_what_was_written() {
        let folder = tempfile::tempdir().expect("a folder");
        let read = folder.path().join("made by a script");
        std::fs::write(&read, "1").expect("a file");
        let key = Key::of(&["a"]);
        let hash = AlsoRead::now(&read).expect("it can be read");
        let path = read.to_str().expect("a path").to_string();
        let kept = Kept {
            packages: vec![key.clone(), Key::of(&["b"])],
            loaded: vec![Key::of(&["b"])],
            read: vec![AlsoRead { path, hash }],
            record: Ok(b"any\nbytes\n".to_vec()),
        };
        kept.store(folder.path(), &key).expect("it is written");
        let load = |key: &Key| Kept::load(folder.path(), key).expect("it can be read");
        assert_eq!(load(&key), Some(kept));
        assert_eq!(load(&Key::of(&["b"])), None);

        let other = Key::of(&["c"]);
        let refused = Kept {
            packages: Vec::new(),
            loaded: Vec::new(),
            read: Vec::new(),
            record: Err("expected `;`\nin a file".to_string()),
        };
        refused.store(folder.path(), &other).expect("it is written");
        assert_eq!(load(&other), Some(refused));

        // One byte is another.
        let path = Kept::path(folder.path(), &key);
        let all = std::fs::read(&path).expect("the file");
        for at in 0..all.len() {
            let mut other = all.clone();
            other[at] ^= 1;
            assert_eq!(Kept::from_file(other, &key), None, "{at}");
        }
        assert_eq!(Kept::from_file(all[..all.len() - 1].to_vec(), &key), None);
        // What it has read is another now.
        std::fs::write(&read, "2").expect("a file");
        assert_eq!(load(&key), None);
        std::fs::remove_file(&read).expect("the file");
        assert_eq!(load(&key), None);
    }

    #[test]
    fn a_key_tells_where_a_part_ends() {
        assert_ne!(Key::of(&["ab", "c"]), Key::of(&["a", "bc"]));
        assert_ne!(Key::of(&["a\n1 b"]), Key::of(&["a", "b"]));
    }
}
