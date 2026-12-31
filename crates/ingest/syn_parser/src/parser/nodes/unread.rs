use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{ItemSpan, MacroCallOwner, ModuleNodeId};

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
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UnreadCause {
    /// Syntax of a newer Rust, or what only an attribute macro turns into Rust, such as `const LIMIT: u8;` in an `impl`.
    #[error("its syntax is not known")]
    Syntax,
    /// `mod name;` without `name.rs` and `name/mod.rs`, or with a `#[path]` that leads out of the package. This module is in the
    /// graph, without items.
    #[error("the package has no file for it")]
    NoFile(ModuleNodeId),
}

impl UnreadItem {
    /// `trait Name = Bounds;` makes no impl and no value. It is a name for the bounds, and nobody can implement it.
    pub(crate) fn is_trait_alias(&self) -> bool {
        self.cause == UnreadCause::Syntax
            && matches!(syn::parse_str(&self.text), Ok(syn::Item::TraitAlias(_)))
    }
}

impl UnreadCause {
    pub fn kind_str(self) -> &'static str {
        match self {
            Self::Syntax => "Syntax",
            Self::NoFile(_) => "NoFile",
        }
    }
}
