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
    /// Under a `cfg` that only the build script can set, and nobody knows what it says. This counts as if it does not.
    #[error("only the build script can say whether it is there")]
    Script,
}

impl UnreadItem {
    /// The paths of a `use` that is not in the graph, since only the build script can say whether it is there. That of
    /// `use a::*` ends with `*`, and that of `use ::a` begins with an empty name.
    pub(crate) fn perhaps_used(&self) -> Option<Vec<Vec<String>>> {
        match (self.cause, syn::parse_str(&self.text)) {
            (UnreadCause::Script, Ok(syn::Item::Use(item))) => {
                let start = item.leading_colon.map(|_| String::new());
                let mut paths = Vec::new();
                add_paths(&item.tree, start.into_iter().collect(), &mut paths);
                Some(paths)
            }
            _ => None,
        }
    }

    /// `trait Name = Bounds;` makes no impl and no value. It is a name for the bounds, and nobody can implement it.
    pub(crate) fn is_trait_alias(&self) -> bool {
        self.cause == UnreadCause::Syntax
            && matches!(syn::parse_str(&self.text), Ok(syn::Item::TraitAlias(_)))
    }
}

fn add_paths(tree: &syn::UseTree, around: Vec<String>, paths: &mut Vec<Vec<String>>) {
    let with = |name: String| [&around[..], &[name]].concat();
    match tree {
        syn::UseTree::Path(path) => add_paths(&path.tree, with(path.ident.to_string()), paths),
        syn::UseTree::Group(group) => {
            for tree in &group.items {
                add_paths(tree, around.clone(), paths);
            }
        }
        syn::UseTree::Glob(_) => paths.push(with("*".to_string())),
        syn::UseTree::Name(own) if own.ident == "self" => paths.push(around),
        syn::UseTree::Name(own) => paths.push(with(own.ident.to_string())),
        syn::UseTree::Rename(own) if own.ident == "self" => paths.push(around),
        syn::UseTree::Rename(own) => paths.push(with(own.ident.to_string())),
    }
}

impl UnreadCause {
    pub fn kind_str(self) -> &'static str {
        match self {
            Self::Syntax => "Syntax",
            Self::NoFile(_) => "NoFile",
            Self::Script => "Script",
        }
    }
}
