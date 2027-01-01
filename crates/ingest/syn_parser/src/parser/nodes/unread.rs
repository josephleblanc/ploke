use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{ItemSpan, MacroCallOwner, ModuleNodeId};
use crate::parser::visitor::{attribute_processing::unclear_attribute, rustversion::Decided};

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

    /// The name that it gives to the impl in which it stands. `None` if that can be any: a macro call, or what an attribute changes.
    pub(crate) fn name_in_impl(&self) -> Option<String> {
        let (attributes, name) = match syn::parse_str::<syn::ImplItem>(&self.text).ok()? {
            syn::ImplItem::Const(item) => (item.attrs, item.ident),
            syn::ImplItem::Fn(item) => (item.attrs, item.sig.ident),
            syn::ImplItem::Type(item) => (item.attrs, item.ident),
            // `ImplItem::Macro`, `ImplItem::Verbatim`, and what a later version of `syn` knows
            _ => return None,
        };
        let is_changed = unclear_attribute(&attributes, &Decided::default()).is_some();
        (!is_changed).then(|| name.to_string())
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
