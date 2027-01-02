//! What the procedural macros of a workspace made in a build that wrote it down: `cargo xtask record-macros`.
//!
//! The records lie in the folder of the build. They count only as long as everything is as it was in that build: see [`Ground`].
//! One that does not count is as if it were not there.
//!
//! The design is `docs/active/agents/2026-12-27_project-survey/design-recorded-macros.md`.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use cargo_toml::Edition;
use ploke_core::file_hash::FileHash;
use ploke_mbe::{RecordedCall, Tokens, key_of};
use serde::{Deserialize, Serialize};

use crate::discovery::build_script::{cargo_home, config_files, release_of, target_folder};
use crate::parser::expand::add_files;

const FOLDER: &str = "ploke-macros";
const INDEX: &str = "index.json";
/// Goes up with each change of how the recorder writes or of what has to be the same.
const FORMAT: u32 = 1;

/// What decides what a build makes of the same source: the release of rustc, and files such as the lock file, the manifests and
/// the settings of Cargo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ground {
    release: String,
    /// `None` for a file that was not there. It would count if it came.
    files: BTreeMap<PathBuf, Option<FileHash>>,
}

impl Ground {
    /// As it is now for the workspace in this folder. `release`: that of its rustc. `manifests`: those of its packages.
    pub fn of(
        workspace: &Path,
        release: String,
        manifests: impl IntoIterator<Item = PathBuf>,
    ) -> io::Result<Self> {
        let workspace = std::path::absolute(workspace)?;
        let own = ["Cargo.toml", "Cargo.lock"].map(|name| workspace.join(name));
        let toolchain = workspace.ancestors().flat_map(|folder| {
            ["rust-toolchain", "rust-toolchain.toml"].map(|name| folder.join(name))
        });
        let home = cargo_home();
        let settings = config_files(&workspace, home.as_deref()).flatten();
        let files = own.into_iter().chain(toolchain).chain(settings);
        let files = files.chain(manifests).map(|file| {
            let hash = hash_of(&file)?;
            Ok((file, hash))
        });
        Ok(Self {
            release,
            files: files.collect::<io::Result<_>>()?,
        })
    }

    pub fn still_holds(&self) -> bool {
        let mut files = self.files.iter();
        files.all(|(file, hash)| hash_of(file).is_ok_and(|now| now == *hash))
    }
}

fn hash_of(file: &Path) -> io::Result<Option<FileHash>> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(FileHash::from_bytes(&bytes))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A package whose macros were recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroSource {
    /// The one that its code is written in: rustc reads what it makes by that.
    edition: Edition,
    /// `None` for a download, whose text the lock file names by its checksum. Else its folder, and those of the packages that it
    /// needs by their path.
    own: Option<BTreeMap<PathBuf, FileHash>>,
}

impl MacroSource {
    pub fn download(edition: Edition) -> Self {
        Self { edition, own: None }
    }

    pub fn own(edition: Edition, folders: impl IntoIterator<Item = PathBuf>) -> io::Result<Self> {
        let folders = folders.into_iter().map(|folder| {
            let hash = hash_of_folder(&folder)?;
            Ok((folder, hash))
        });
        Ok(Self {
            edition,
            own: Some(folders.collect::<io::Result<_>>()?),
        })
    }

    fn still_holds(&self) -> bool {
        let mut own = self.own.iter().flatten();
        own.all(|(folder, hash)| hash_of_folder(folder).is_ok_and(|now| now == *hash))
    }
}

/// Of all files in it but those in a `target`, with their names.
fn hash_of_folder(folder: &Path) -> io::Result<FileHash> {
    let mut files = Vec::new();
    // It can lead anywhere, and its target can change.
    let link = || io::Error::other(format!("`{}` has a link", folder.display()));
    add_files(folder, &mut files)?.ok_or_else(link)?;
    files.sort();
    let mut lines = String::new();
    for file in files {
        let hash = FileHash::from_bytes(&std::fs::read(&file)?);
        lines += &format!("{:?} {hash}\n", file.strip_prefix(folder).unwrap_or(&file));
    }
    Ok(FileHash::from_bytes(lines.as_bytes()))
}

#[derive(Serialize, Deserialize)]
struct Index {
    format: u32,
    ground: Ground,
    /// By name and version: `serde_derive 1.0.228`.
    macros: BTreeMap<String, MacroSource>,
    /// For each package that calls one, by name and version, the hash of the file with its calls.
    callers: BTreeMap<String, FileHash>,
}

/// Where the records of a workspace lie.
#[derive(Debug)]
pub struct RecordFolder(PathBuf);

impl RecordFolder {
    /// `None` if the settings of Cargo cannot be read.
    pub fn of(workspace: &Path) -> Option<Self> {
        Some(Self(target_folder(workspace)?.join(FOLDER)))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    fn file_of(&self, caller: &str) -> PathBuf {
        self.0.join(format!("{}.calls", caller.replace(' ', "-")))
    }

    /// Puts these records in the place of those that are there. `calls` has for each package what the recorder wrote.
    pub fn write(
        &self,
        ground: Ground,
        macros: BTreeMap<String, MacroSource>,
        calls: &BTreeMap<String, String>,
    ) -> io::Result<()> {
        std::fs::create_dir_all(&self.0)?;
        let index = self.0.join(INDEX);
        // Without it nothing counts until all files are there.
        match std::fs::remove_file(&index) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut callers = BTreeMap::new();
        for (caller, text) in calls {
            std::fs::write(self.file_of(caller), text)?;
            callers.insert(caller.clone(), FileHash::from_bytes(text.as_bytes()));
        }
        let text = serde_json::to_string_pretty(&Index {
            format: FORMAT,
            ground,
            macros,
            callers,
        })?;
        let new = index.with_extension("new");
        std::fs::write(&new, text)?;
        std::fs::rename(new, index)
    }
}

/// The records of one workspace that count now.
#[derive(Debug)]
pub(crate) struct MacroRecords {
    folder: RecordFolder,
    /// Those whose source is as it was.
    macros: BTreeMap<String, MacroSource>,
    callers: BTreeMap<String, FileHash>,
}

impl MacroRecords {
    pub(crate) fn of(workspace: &Path) -> Option<Self> {
        let folder = RecordFolder::of(workspace)?;
        let text = std::fs::read_to_string(folder.0.join(INDEX)).ok()?;
        let Index {
            format: FORMAT,
            ground,
            mut macros,
            callers,
        } = serde_json::from_str(&text).ok()?
        else {
            return None;
        };
        if release_of(workspace)? != ground.release || !ground.still_holds() {
            return None;
        }
        macros.retain(|_, source| source.still_holds());
        Some(Self {
            folder,
            macros,
            callers,
        })
    }

    /// All that can change what is read in this package because of its records.
    pub(crate) fn key_text(&self, caller: &str) -> Option<String> {
        let hash = self.callers.get(caller)?;
        let macros: Vec<_> = self.macros.iter().collect();
        Some(format!("macros {hash} {macros:?}"))
    }

    /// What the macros made in this package. Empty if there is nothing that counts.
    pub(crate) fn of_caller(&self, caller: &str) -> CallerRecords {
        let found = || {
            let hash = self.callers.get(caller)?;
            let text = std::fs::read_to_string(self.folder.file_of(caller)).ok()?;
            (FileHash::from_bytes(text.as_bytes()) == *hash).then_some(text)
        };
        let text = found().unwrap_or_default();
        CallerRecords::read(text, &self.macros)
    }
}

/// How a macro is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum RecordedKind {
    Derive,
}

impl RecordedKind {
    /// As the recorder writes it.
    fn read(text: &str) -> Option<Self> {
        (text == "derive").then_some(Self::Derive)
    }
}

/// Of one package.
#[derive(Debug, Default)]
pub(crate) struct CallerRecords {
    text: String,
    /// By the macro and the hash of [`RecordedCall::key`].
    places: Places,
    editions: HashMap<String, Edition>,
}

/// Where a call is in the text.
#[derive(Debug)]
struct Place {
    /// The package that has the macro, by name and version.
    package: String,
    bytes: Range<usize>,
}

/// What the records say of a call.
#[derive(Debug)]
pub(crate) enum Recorded {
    Once {
        call: RecordedCall,
        /// That of the macro.
        edition: Edition,
        /// Whether no other package, and no other version of this one, has a macro of this name that got the same input. Then it is
        /// the one that was called, whoever asks.
        is_only: bool,
    },
    /// The same input, and more than one output.
    Differs,
    /// The macro was not asked this, or what it was asked does not count any more.
    Nothing,
}

const CALL: &str = "CALL\t";
const END: &str = "\nEND\n";

impl CallerRecords {
    /// A file that is not as the recorder writes it has no records.
    fn read(text: String, macros: &BTreeMap<String, MacroSource>) -> Self {
        let Some(places) = places_in(&text) else {
            return Self::default();
        };
        let editions = macros.iter();
        let editions = editions.map(|(name, source)| (name.clone(), source.edition));
        Self {
            text,
            places,
            editions: editions.collect(),
        }
    }

    /// `package`: name and version. `name`: that of the macro there, and not the one that the caller gives it.
    pub(crate) fn find(
        &self,
        kind: RecordedKind,
        package: &str,
        name: &str,
        inputs: &[&Tokens],
    ) -> Recorded {
        let key = key_of(inputs);
        let asked = (kind, name.to_string(), FileHash::from_bytes(key.as_bytes()));
        let (Some(same), Some(edition)) = (self.places.get(&asked), self.editions.get(package))
        else {
            return Recorded::Nothing;
        };
        let (own, others): (Vec<_>, Vec<_>) = same.iter().partition(|it| it.package == package);
        let mut own = own.into_iter().map(|place| {
            let call = RecordedCall::read(self.text[place.bytes.clone()].lines());
            call.expect("it was read before")
        });
        let Some(first) = own.next().filter(|first| first.key() == key) else {
            return Recorded::Nothing;
        };
        match own.all(|other| other == first) {
            true => Recorded::Once {
                call: first,
                edition: *edition,
                is_only: others.is_empty(),
            },
            false => Recorded::Differs,
        }
    }
}

type Places = HashMap<(RecordedKind, String, FileHash), Vec<Place>>;

fn places_in(text: &str) -> Option<Places> {
    let mut places = Places::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let (head, _) = rest.split_once('\n')?;
        let length = rest.find(END)?;
        let words: Vec<_> = head.strip_prefix(CALL)?.split('\t').collect();
        let [package, kind, name] = words[..] else {
            return None;
        };
        let bytes = at + head.len() + 1..at + length;
        at += length + END.len();
        let call = RecordedCall::read(text[bytes.clone()].lines()).ok()?;
        if let Some(kind) = RecordedKind::read(kind) {
            let key = FileHash::from_bytes(call.key().as_bytes());
            let same = places.entry((kind, name.to_string(), key)).or_default();
            same.push(Place {
                package: package.to_string(),
                bytes,
            });
        }
    }
    Some(places)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is said of `Make` of `package` with the input `a`: what it made, and whether only this package was asked.
    fn said(calls: &[[&str; 3]], package: &str) -> String {
        let calls = calls.iter().map(|[package, name, lines]| {
            format!("CALL\t{package}\tderive\t{name}\n{lines}\nEND\n")
        });
        let known = ["make 1.0.0", "make 2.0.0"].map(|name| {
            let source = MacroSource::download(Edition::E2021);
            (name.to_string(), source)
        });
        let records = CallerRecords::read(calls.collect(), &BTreeMap::from(known));
        let input = Tokens::made("a").expect("a token");
        match records.find(RecordedKind::Derive, package, "Make", &[&input]) {
            Recorded::Once { call, is_only, .. } => {
                let made = call.answer(&[&input], Default::default(), Default::default());
                format!("{} {is_only}", made.expect("tokens").text())
            }
            Recorded::Differs => "differs".to_string(),
            Recorded::Nothing => "nothing".to_string(),
        }
    }

    #[test]
    fn a_record_answers_for_one_macro_and_one_input() {
        let one = ["make 1.0.0", "Make", "IN\ni a\nOUT\nc i x"];
        let other = ["make 2.0.0", "Make", "IN\ni a\nOUT\nc i y"];
        let first = "make 1.0.0";
        assert_eq!(said(&[one], first), "x true");
        assert_eq!(said(&[one, one], first), "x true");
        // Who is not sure of the version takes none then.
        assert_eq!(said(&[one, other], first), "x false");
        assert_eq!(said(&[other], first), "nothing");
        let second = ["make 1.0.0", "Make", "IN\ni a\nOUT\nc i z"];
        assert_eq!(said(&[one, second], first), "differs");
        let name = ["make 1.0.0", "Other", "IN\ni a\nOUT\nc i x"];
        let input = ["make 1.0.0", "Make", "IN\ni b\nOUT\nc i x"];
        assert_eq!(said(&[name, input], first), "nothing");
        // Its source has changed, so it is not among those that are known.
        let gone = ["make 3.0.0", "Make", "IN\ni a\nOUT\nc i x"];
        assert_eq!(said(&[gone], "make 3.0.0"), "nothing");
        // One call that nobody wrote, and the file says nothing any more.
        let wrong = ["make 1.0.0", "Make", "IN\ni a\nOUT\ni x"];
        assert_eq!(said(&[one, wrong], first), "nothing");
    }
}
