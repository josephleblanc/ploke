//! The packages that are indexed, and the line that is edited in each.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::PerfError;
use super::build::{copy_changes, tree_hash};

pub struct Input {
    /// Name and version, as in cargo's cache, where the package comes from.
    pub name: &'static str,
    hash: &'static str,
    file: &'static str,
    /// The function whose body has the edited line.
    function: &'static str,
    line: &'static str,
}

/// The edit adds this word to the line, so that search can be asked for it.
const WORD: &str = "zanzibar";

const INPUTS: &[Input] = &[
    Input {
        name: "petgraph-0.8.3",
        hash: "0921c52d8cd356dd9293360cab142baff103b3ca6bc1ac3eebf9c91b24f54bb1",
        file: "src/algo/mod.rs",
        function: "is_cyclic_undirected",
        line: "    let mut edge_sets = UnionFind::new(g.node_bound());\n    for edge in g.edge_references() {",
    },
    Input {
        name: "semver-1.0.27",
        hash: "98e07fd13788e4af0da16e1738178281c04a0899efc45490c9a15c52986f9e6d",
        file: "src/eval.rs",
        function: "matches_req",
        line: "    for cmp in &req.comparators {\n        if !matches_impl(cmp, ver) {",
    },
];

/// What the driver is told: `Edit` in `xtask/perf/driver/src/main.rs`.
#[derive(Serialize)]
pub struct Edit {
    package: PathBuf,
    file: &'static str,
    function: &'static str,
    old: &'static str,
    new: String,
    word: &'static str,
}

pub fn names() -> Vec<&'static str> {
    INPUTS.iter().map(|input| input.name).collect()
}

pub fn find(name: &str) -> Result<&'static Input, PerfError> {
    let found = INPUTS.iter().find(|input| input.name == name);
    found.ok_or_else(|| PerfError::UnknownInput(name.to_string()))
}

impl Input {
    /// Makes `folder` a fresh copy of the package.
    pub fn copy_to(&self, folder: &Path, registry: &Path) -> Result<Edit, PerfError> {
        let path = registry.join(self.name);
        let hash = tree_hash(&path)?;
        if hash != self.hash {
            return Err(PerfError::InputChanged { path, hash });
        }
        copy_changes(&path, folder)?;
        Ok(Edit {
            package: folder.to_path_buf(),
            file: self.file,
            function: self.function,
            old: self.line,
            new: format!("    let _ = \"{WORD}\";{}", self.line.trim_start()),
            word: WORD,
        })
    }
}
