use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{ItemSpan, MacroCallOwner};

/// Code in the place of an item for which the graph has no node, or not all of what it stands for.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct UnreadItem {
    /// The code without its docs.
    pub text: String,
    /// From the folder of the package: `src/lib.rs`.
    pub file: PathBuf,
    /// Where the item belongs.
    pub owner: MacroCallOwner,
    pub span: ItemSpan,
    pub cfgs: Vec<String>,
    pub cause: UnreadCause,
}

/// Why an item is not in the graph.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnreadCause {
    /// Syntax of a newer Rust, or what only an attribute macro turns into Rust, such as `const LIMIT: u8;` in an `impl`.
    #[error("its syntax is not known")]
    Syntax,
    /// `mod name;` without a file in the package, and those that it can stand for, from the folder of the package:
    /// `name.rs` and `name/mod.rs`, or the one of its `#[path]`. The module is in the graph, without items.
    #[error("the package has no file for it ({})", .0.iter().map(|file| format!("`{}`", file.display())).collect::<Vec<_>>().join(" or "))]
    NoFile(Vec<PathBuf>),
}

impl UnreadCause {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Syntax => "Syntax",
            Self::NoFile(_) => "NoFile",
        }
    }
}
