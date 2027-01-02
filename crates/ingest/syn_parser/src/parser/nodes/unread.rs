use std::path::PathBuf;

use proc_macro2::TokenStream;
use serde::{Deserialize, Serialize};
use syn::{
    Token,
    ext::IdentExt as _,
    parse::{ParseStream, Parser as _},
};

use super::{ItemSpan, MacroCallOwner, ModuleNodeId, VisibilityKind};
use crate::parser::code::Front;
use crate::parser::visitor::attribute_processing::can_be_macro;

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
    /// The paths of a `use` that is not in the graph, since only the build script can say whether it is there. `None` for anything
    /// else. That of `use a::*` ends with `*`, and the word of a [`Front`] stands before its names. The text above does not tell
    /// a `$crate` from the name of its library.
    pub perhaps_used: Option<Vec<Vec<String>>>,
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
    /// The name that it gives to the impl in which it stands. `None` if that can be any: a macro call, or what an attribute changes.
    pub(crate) fn name_in_impl(&self) -> Option<String> {
        let (attributes, name) = match syn::parse_str::<syn::ImplItem>(&self.text).ok()? {
            syn::ImplItem::Const(item) => (item.attrs, item.ident),
            syn::ImplItem::Fn(item) => (item.attrs, item.sig.ident),
            syn::ImplItem::Type(item) => (item.attrs, item.ident),
            // `ImplItem::Macro`, `ImplItem::Verbatim`, and what a later version of `syn` knows
            _ => return None,
        };
        let is_changed = attributes.iter().any(|own| can_be_macro(&own.meta));
        (!is_changed).then(|| name.unraw().to_string())
    }

    /// `trait Name = Bounds;` makes no impl and no value. It is a name for the bounds, and nobody can implement it.
    pub(crate) fn is_trait_alias(&self) -> bool {
        self.cause == UnreadCause::Syntax
            && matches!(syn::parse_str(&self.text), Ok(syn::Item::TraitAlias(_)))
    }
}

/// The paths of a `use`, see [`UnreadItem::perhaps_used`]. `front`: what stands before the first name of a part without `::`.
pub(crate) fn paths_of_use(
    tree: &syn::UseTree,
    around: Vec<String>,
    front: &impl Fn(&syn::Ident) -> Front,
    paths: &mut Vec<Vec<String>>,
) {
    let with = |name: &syn::Ident| {
        let start = match around.is_empty() {
            true => front(name).words(),
            false => around.clone(),
        };
        [start, vec![name.to_string()]].concat()
    };
    match tree {
        syn::UseTree::Path(path) => paths_of_use(&path.tree, with(&path.ident), front, paths),
        syn::UseTree::Group(group) => {
            for tree in &group.items {
                paths_of_use(tree, around.clone(), front, paths);
            }
        }
        syn::UseTree::Glob(_) => paths.push([around, vec!["*".to_string()]].concat()),
        syn::UseTree::Name(own) if own.ident == "self" => paths.push(around),
        syn::UseTree::Name(own) => paths.push(with(&own.ident)),
        syn::UseTree::Rename(own) if own.ident == "self" => paths.push(around),
        syn::UseTree::Rename(own) => paths.push(with(&own.ident)),
    }
}

/// A name that a call of `thread_local!` makes: a value, and no type.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct LocalStatic {
    /// Without `r#`.
    pub name: String,
    pub visibility: VisibilityKind,
}

/// The names in the brackets of a `thread_local!`: `pub static KEPT: u8 = 1; static OTHER: u8 = const { 2 }`. `None` for what its
/// rules do not take (`thread_local_process_attrs` in `library/std/src/thread/local.rs`), and if an attribute could change it.
pub(crate) fn local_statics(tokens: TokenStream) -> Option<Vec<LocalStatic>> {
    let read = |input: ParseStream| {
        let mut found = Vec::new();
        while !input.is_empty() {
            let attributes = input.call(syn::Attribute::parse_outer)?;
            if attributes.iter().any(|own| can_be_macro(&own.meta)) {
                return Ok(None);
            }
            let visibility = input.parse::<syn::Visibility>()?;
            input.parse::<Token![static]>()?;
            let name = input.parse::<syn::Ident>()?;
            input.parse::<Token![:]>()?;
            input.parse::<syn::Type>()?;
            input.parse::<Token![=]>()?;
            input.parse::<syn::Expr>()?;
            if !input.is_empty() {
                input.parse::<Token![;]>()?;
            }
            found.push(LocalStatic {
                name: name.unraw().to_string(),
                visibility: seen_by(&visibility),
            });
        }
        Ok(Some(found))
    };
    read.parse2(tokens).ok()?
}

pub(crate) fn seen_by(visibility: &syn::Visibility) -> VisibilityKind {
    match visibility {
        syn::Visibility::Public(_) => VisibilityKind::Public,
        syn::Visibility::Restricted(to) if to.path.is_ident("crate") => VisibilityKind::Crate,
        syn::Visibility::Restricted(to) => {
            let names = to.path.segments.iter();
            VisibilityKind::Restricted(names.map(|name| name.ident.to_string()).collect())
        }
        syn::Visibility::Inherited => VisibilityKind::Inherited,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_local_makes_the_names_in_its_brackets() {
        let names = |text: &str| {
            let all = local_statics(text.parse().expect("tokens"))?;
            let all = all
                .iter()
                .map(|own| format!("{}:{:?}", own.name, own.visibility));
            Some(all.collect::<Vec<_>>().join(" "))
        };
        for (text, wanted) in [
            ("", ""),
            ("static A: u8 = 1;", "A:Inherited"),
            (
                "/// One\n #[cfg(unix)] pub static A: Vec<u8> = Vec::new(); pub(crate) static r#B: u8 = const { 1 }",
                "A:Public B:Crate",
            ),
            (
                "pub(super) static A: u8 = { static B: u8 = 1; B };",
                "A:Restricted([\"super\"])",
            ),
        ] {
            assert_eq!(names(text).as_deref(), Some(wanted), "{text}");
        }
        // It would not take these, or nobody knows what comes out.
        for text in [
            "static A: u8;",
            "static mut A: u8 = 1;",
            "const A: u8 = 1;",
            "static A: u8 = 1; fn b() {}",
            "#[make] static A: u8 = 1;",
            "unix => { static A: u8 = 1; }",
        ] {
            assert_eq!(names(text), None, "{text}");
        }
    }
}
