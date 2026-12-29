//! What is indexed, edited and asked for: packages from cargo's cache, and generated ones whose
//! size can be chosen.

use std::fmt::{self, Write as _};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::build::{copy_changes, tree_hash};
use super::{PerfError, file_error};

/// A package of cargo's cache.
#[derive(Clone, Copy)]
pub struct Package {
    /// Name and version, as the folder is called.
    pub name: &'static str,
    /// Of all its files, as `tree_hash` gives it.
    pub hash: &'static str,
    file: &'static str,
    /// The function whose body has the edited line, and its module.
    function: &'static str,
    module: &'static str,
    line: &'static str,
    search: &'static str,
}

/// The edit adds this word to the line, so that search can be asked for it.
const WORD: &str = "zanzibar";

const PACKAGES: &[Package] = &[
    Package {
        name: "petgraph-0.8.3",
        hash: "0921c52d8cd356dd9293360cab142baff103b3ca6bc1ac3eebf9c91b24f54bb1",
        file: "src/algo/mod.rs",
        function: "is_cyclic_undirected",
        module: "crate::algo",
        line: "    let mut edge_sets = UnionFind::new(g.node_bound());\n    for edge in g.edge_references() {",
        search: "union find of the edges of an undirected graph",
    },
    Package {
        name: "semver-1.0.27",
        hash: "98e07fd13788e4af0da16e1738178281c04a0899efc45490c9a15c52986f9e6d",
        file: "src/eval.rs",
        function: "matches_req",
        module: "crate::eval",
        line: "    for cmp in &req.comparators {\n        if !matches_impl(cmp, ver) {",
        search: "does a version match all comparators",
    },
];

/// The size of a generated input. Files import from each other with globs, and have the kinds of
/// items for which ploke looks names up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Shape {
    /// In each crate, besides `lib.rs`.
    pub files: usize,
    /// Functions changed by one rescan, each in a file of its own.
    pub edited: usize,
    /// Crates in the workspace. With one, there is no workspace.
    pub crates: usize,
    /// Rescans before the measured one, each after a change of one function.
    pub earlier: usize,
    /// Whether to make the search index, which takes the most time by far, and to ask questions.
    pub search: bool,
}

#[derive(Clone, Copy)]
pub enum Input {
    Package(&'static Package),
    Generated(Shape),
}

impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Package(package) => f.write_str(package.name),
            Self::Generated(shape) => shape.fmt(f),
        }
    }
}

/// What the driver is told: `Plan` in `xtask/perf/driver/src/main.rs`.
#[derive(Serialize)]
pub struct Plan {
    folder: PathBuf,
    rescans: Vec<Vec<Edit>>,
    word: &'static str,
    questions: Option<Questions>,
}

#[derive(Serialize)]
struct Questions {
    item: Item,
    search: String,
}

#[derive(Serialize)]
struct Edit {
    file: PathBuf,
    old: String,
    new: String,
}

#[derive(Serialize)]
struct Item {
    name: String,
    file: PathBuf,
    kind: &'static str,
    module: String,
}

pub fn names() -> Vec<&'static str> {
    PACKAGES.iter().map(|package| package.name).collect()
}

pub fn find(name: &str) -> Result<&'static Package, PerfError> {
    let found = PACKAGES.iter().find(|package| package.name == name);
    found.ok_or_else(|| PerfError::UnknownInput(name.to_string()))
}

impl Input {
    /// Makes `folder`, which must be empty, a fresh copy.
    pub fn write_to(&self, folder: &Path, registry: &Path) -> Result<Plan, PerfError> {
        match self {
            Self::Package(package) => package.copy_to(folder, registry),
            Self::Generated(shape) => shape.write_to(folder),
        }
    }
}

impl Package {
    fn copy_to(&self, folder: &Path, registry: &Path) -> Result<Plan, PerfError> {
        let path = registry.join(self.name);
        let hash = tree_hash(&path)?;
        if hash != self.hash {
            return Err(PerfError::InputChanged { path, hash });
        }
        copy_changes(&path, folder)?;
        let edit = Edit {
            file: self.file.into(),
            old: self.line.to_string(),
            new: format!("    let _ = \"{WORD}\";{}", self.line.trim_start()),
        };
        Ok(Plan {
            folder: folder.to_path_buf(),
            rescans: vec![vec![edit]],
            word: WORD,
            questions: Some(Questions {
                item: Item {
                    name: self.function.to_string(),
                    file: self.file.into(),
                    kind: "function",
                    module: self.module.to_string(),
                },
                search: self.search.to_string(),
            }),
        })
    }
}

impl Shape {
    fn write_to(&self, folder: &Path) -> Result<Plan, PerfError> {
        let write = |path: PathBuf, text: String| {
            let parent = path.parent().expect("a file is in a folder");
            fs::create_dir_all(parent).map_err(file_error(parent))?;
            fs::write(&path, text).map_err(file_error(&path))
        };
        let workspace = self.crates > 1;
        let root = |index: usize| match workspace {
            true => PathBuf::from(format!("part{index}")),
            false => PathBuf::new(),
        };
        for index in 0..self.crates {
            let root = folder.join(root(index));
            let manifest = format!(
                "[package]\nname = \"part{index}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"
            );
            write(root.join("Cargo.toml"), manifest)?;
            let modules = (0..self.files).map(|at| format!("pub mod m{at};\n"));
            write(root.join("src/lib.rs"), modules.collect())?;
            for at in 0..self.files {
                write(root.join(format!("src/m{at}.rs")), self.source(at))?;
            }
        }
        if workspace {
            let mut manifest = "[workspace]\nresolver = \"2\"\nmembers = [".to_string();
            for index in 0..self.crates {
                write!(manifest, "\"part{index}\", ").expect("a string can be written to");
            }
            write(folder.join("Cargo.toml"), manifest + "]\n")?;
        }

        let file = |at: usize| root(0).join(format!("src/m{at}.rs"));
        let edit = |at: usize, old: &str, new: &str| Edit {
            file: file(at),
            old: format!("let number = {old};"),
            new: format!("let number = {new};"),
        };
        let earlier = |round: usize| {
            let (old, new) = (round.to_string(), (round + 1).to_string());
            vec![edit(0, &old, &new)]
        };
        let mut rescans: Vec<_> = (0..self.earlier).map(earlier).collect();
        let last = (0..self.edited).map(|at| match at {
            0 => edit(0, &self.earlier.to_string(), &format!("\"{WORD}\".len()")),
            _ => edit(at, "0", "1"),
        });
        rescans.push(last.collect());
        Ok(Plan {
            folder: folder.to_path_buf(),
            rescans,
            word: WORD,
            questions: self.search.then(|| Questions {
                item: Item {
                    name: "run0".to_string(),
                    file: file(0),
                    kind: "function",
                    module: "crate::m0".to_string(),
                },
                search: "run an item and add its number".to_string(),
            }),
        })
    }

    fn source(&self, at: usize) -> String {
        let (next, after) = ((at + 1) % self.files, (at + 2) % self.files);
        format!(
            r#"//! Items that use those of the next two files.

use crate::m{next}::*;
use crate::m{after}::{{Kind{after}, Shape{after}}};
use std::fmt;

pub const SIZE{at}: usize = {at};

pub type Pair{at}<T> = (Item{at}<T>, Kind{next});

#[derive(Debug, Clone, PartialEq)]
pub enum Kind{at} {{
    Empty,
    Sized(usize),
    Named {{ name: String }},
}}

/// Holds a value and a kind of another file.
#[derive(Debug, Clone)]
pub struct Item{at}<T> {{
    pub value: T,
    pub kind: Kind{next},
    pub others: Vec<Kind{after}>,
}}

pub trait Shape{at} {{
    type Out;

    fn area(&self, by: &Kind{next}) -> usize;
    fn out(self) -> Self::Out;
}}

impl<T: Clone> Shape{at} for Item{at}<T> {{
    type Out = T;

    fn area(&self, by: &Kind{next}) -> usize {{
        if &self.kind == by {{ SIZE{next} }} else {{ self.others.len() }}
    }}

    fn out(self) -> T {{
        self.value
    }}
}}

impl<T> Item{at}<T> {{
    pub fn new(value: T, kind: Kind{next}) -> Self {{
        Self {{ value, kind, others: Vec::new() }}
    }}

    pub fn push(&mut self, other: Kind{after}) -> &mut Self {{
        self.others.push(other);
        self
    }}
}}

impl<T: fmt::Display> fmt::Display for Item{at}<T> {{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {{
        write!(f, "{{}} of {{}}", self.value, SIZE{at})
    }}
}}

pub fn run{at}<S: Shape{next}>(shape: S, item: &Item{next}<u32>) -> (S::Out, usize)
where
    Item{next}<u32>: Shape{next},
{{
    let number = 0;
    let more = item.others.len() + number;
    (shape.out(), more)
}}

pub fn first{at}(pair: Pair{at}<u8>) -> Option<Item{at}<u8>> {{
    let (item, kind) = pair;
    (kind == Kind{next}::Empty).then_some(item)
}}
"#
        )
    }
}
