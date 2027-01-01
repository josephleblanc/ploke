use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use syn::ext::IdentExt as _;

use super::{ItemSpan, MacroCallOwner, ModuleNodeId};
use crate::parser::visitor::attribute_processing::{can_be_macro, item_attributes};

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

    /// The names that the module has if the item is there, without those that a `*` brings: see [`Self::perhaps_used`]. `None` if
    /// any name can be among them.
    pub(crate) fn names(&self) -> Option<Vec<String>> {
        match self.cause {
            // What is in the file.
            UnreadCause::NoFile(_) => None,
            UnreadCause::Syntax | UnreadCause::Script => names_of(&self.text),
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

/// The names that the item brings to its module, without those of a `*`. `None` if any name can be among them.
fn names_of(text: &str) -> Option<Vec<String>> {
    let item = syn::parse_str(text).ok()?;
    let mut attributes = item_attributes(&item).iter();
    if attributes.any(|own| can_be_macro(&own.meta)) {
        return None;
    }
    let name = match &item {
        syn::Item::Const(item) => &item.ident,
        syn::Item::Enum(item) => &item.ident,
        syn::Item::Fn(item) => &item.sig.ident,
        syn::Item::Mod(item) => &item.ident,
        syn::Item::Static(item) => &item.ident,
        syn::Item::Struct(item) => &item.ident,
        syn::Item::Trait(item) => &item.ident,
        syn::Item::TraitAlias(item) => &item.ident,
        syn::Item::Type(item) => &item.ident,
        syn::Item::Union(item) => &item.ident,
        // `macro_rules! name`
        syn::Item::Impl(_) => return Some(Vec::new()),
        syn::Item::Macro(item) if item.ident.is_some() => return Some(Vec::new()),
        syn::Item::ForeignMod(item) => {
            let names = item.items.iter().map(|item| match item {
                syn::ForeignItem::Fn(item) => Some(item.sig.ident.unraw().to_string()),
                syn::ForeignItem::Static(item) => Some(item.ident.unraw().to_string()),
                syn::ForeignItem::Type(item) => Some(item.ident.unraw().to_string()),
                _ => None,
            });
            return names.collect();
        }
        syn::Item::ExternCrate(item) => match &item.rename {
            Some((_, name)) => name,
            None => &item.ident,
        },
        syn::Item::Use(item) => {
            let mut names = Vec::new();
            add_names(&item.tree, None, &mut names);
            return Some(names);
        }
        _ => return None,
    };
    Some(vec![name.unraw().to_string()])
}

/// The names that `tree` brings in, without those of a `*`. `around`: what `self` stands for.
fn add_names(tree: &syn::UseTree, around: Option<&syn::Ident>, names: &mut Vec<String>) {
    let name = match tree {
        syn::UseTree::Path(path) => return add_names(&path.tree, Some(&path.ident), names),
        syn::UseTree::Group(group) => {
            let all = group.items.iter();
            return all.for_each(|tree| add_names(tree, around, names));
        }
        syn::UseTree::Glob(_) => return,
        syn::UseTree::Rename(name) => &name.rename,
        syn::UseTree::Name(name) if name.ident == "self" => around.unwrap_or(&name.ident),
        syn::UseTree::Name(name) => &name.ident,
    };
    names.push(name.unraw().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_every_kind_of_item() {
        for (text, names) in [
            ("const a: u8 = 1;", "a"),
            ("enum a { B }", "a"),
            ("fn r#a() {}", "a"),
            ("#[cfg(loud)] #[inline] fn a() {}", "a"),
            ("mod a { fn b() {} }", "a"),
            ("static a: u8 = 1;", "a"),
            ("struct a { b: u8 }", "a"),
            ("trait a { fn b(); }", "a"),
            ("trait a = Send;", "a"),
            ("type a = u8;", "a"),
            ("union a { b: u8 }", "a"),
            ("extern crate a;", "a"),
            ("extern crate b as a;", "a"),
            ("extern \"C\" { fn a(); static b: u8; type c; }", "a b c"),
            (
                "use b::{a, c as d, e::{self, f}, g::*, self as h};",
                "a d e f h",
            ),
            // No name that a path could have here.
            ("impl a { fn b() {} }", ""),
            ("macro_rules! a { () => {} }", ""),
        ] {
            let found = names_of(text).map(|names| names.join(" "));
            assert_eq!(found.as_deref(), Some(names), "{text}");
        }
        // Any name.
        for text in [
            "#[make] fn a() {}",
            "#[derive(Make)] struct a;",
            "#[cfg_attr(unix, make)] fn a() {}",
            "a!();",
            "extern \"C\" { a!(); }",
            "pub macro a() {}",
            "what?",
        ] {
            assert_eq!(names_of(text), None, "{text}");
        }
    }
}
