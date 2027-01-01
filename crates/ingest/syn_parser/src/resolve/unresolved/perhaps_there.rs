//! The names that something without a node can have in the module or block where it stands.
//!
//! What is further out may only be taken for certain if nothing nearer can be there: a name of the module hides that of a glob
//! import, of a package, of a built-in type and of the prelude, and a name of a block hides all that is around it
//! (`resolve_ident_in_lexical_scope` and `visit_scopes` in `rustc_resolve/src/ident.rs`). So a lookup that goes past a place asks
//! here first. Of an item that only the build script could bring, the text says which names it has. Of a macro call that is not
//! expanded, or a file that is not there, nobody knows any.

use syn::{ForeignItem, Item, Meta, UseTree, punctuated::Punctuated};

use super::*;
use crate::parser::{
    nodes::UnreadItem,
    visitor::{attribute_processing::unclear_attribute, rustversion::Decided},
};

/// The derives of the standard library. Each makes only impls.
const STD_DERIVES: [&str; 9] = [
    "Clone",
    "Copy",
    "Debug",
    "Default",
    "Eq",
    "Hash",
    "Ord",
    "PartialEq",
    "PartialOrd",
];

/// A name that can be there, or any name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PerhapsThere {
    /// `None` for any.
    pub(super) name: Option<String>,
    pub(super) namespaces: Namespaces,
    pub(super) visibility: VisibilityKind,
    /// An `extern crate` line. In the root it is a name for the whole crate.
    pub(super) is_package: bool,
    /// The builds that can have it. `None` for all.
    pub(super) builds: Option<Builds>,
    pub(super) why: Why,
}

impl PerhapsThere {
    fn named(name: String, namespaces: Namespaces, visibility: &syn::Visibility) -> Self {
        Self {
            name: Some(name),
            namespaces,
            visibility: seen_by(visibility),
            is_package: false,
            builds: None,
            why: Why::ByScript,
        }
    }

    pub(super) fn any(why: Why) -> Self {
        Self {
            name: None,
            namespaces: Namespaces::ALL,
            visibility: VisibilityKind::Public,
            is_package: false,
            builds: None,
            why,
        }
    }

    pub(super) fn can_be(&self, name: &str, namespace: Namespace) -> bool {
        self.namespaces.has(namespace) && self.name.as_ref().is_none_or(|own| own == name)
    }

    /// What `item` can be called in the place where it stands.
    pub(super) fn of_item(item: &UnreadItem) -> Vec<Self> {
        let parsed = syn::parse_str::<Item>(&item.text);
        match (item.cause, parsed) {
            // The name of the module has a node. Nobody knows what is in it.
            (UnreadCause::NoFile(_), _) => vec![Self::any(Why::Unread)],
            (UnreadCause::Syntax, Ok(Item::TraitAlias(item))) => {
                let name = item.ident.to_string();
                let named = Self::named(name, Namespaces::TYPES, &item.vis);
                vec![Self {
                    why: Why::Unread,
                    ..named
                }]
            }
            (UnreadCause::Syntax, _) => vec![Self::any(Why::Unread)],
            (UnreadCause::Script, Ok(item)) => of_left_out(&item),
            (UnreadCause::Script, Err(_)) => vec![Self::any(Why::ByScript)],
        }
    }
}

fn of_left_out(item: &Item) -> Vec<PerhapsThere> {
    let any = || vec![PerhapsThere::any(Why::ByScript)];
    let named = |name: &syn::Ident, namespaces, visibility| {
        let named = PerhapsThere::named(name.to_string(), namespaces, visibility);
        // `const _: () = ..;` and `extern crate lamp as _;` have no name.
        match name == "_" {
            true => Vec::new(),
            false => vec![named],
        }
    };
    let (attributes, found) = match item {
        Item::Const(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::VALUES, &item.vis),
        ),
        Item::Static(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::VALUES, &item.vis),
        ),
        Item::Fn(item) => (
            &item.attrs,
            named(&item.sig.ident, Namespaces::VALUES, &item.vis),
        ),
        Item::Enum(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::TYPES, &item.vis),
        ),
        Item::Mod(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::TYPES, &item.vis),
        ),
        Item::Trait(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::TYPES, &item.vis),
        ),
        Item::TraitAlias(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::TYPES, &item.vis),
        ),
        Item::Type(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::TYPES, &item.vis),
        ),
        Item::Union(item) => (
            &item.attrs,
            named(&item.ident, Namespaces::TYPES, &item.vis),
        ),
        Item::Struct(item) => {
            let has_braces = matches!(item.fields, syn::Fields::Named(_));
            let namespaces = Namespaces::new(true, !has_braces, false);
            (&item.attrs, named(&item.ident, namespaces, &item.vis))
        }
        Item::ExternCrate(item) => {
            let name = item.rename.as_ref().map_or(&item.ident, |(_, name)| name);
            let mut found = named(name, Namespaces::TYPES, &item.vis);
            found.iter_mut().for_each(|own| own.is_package = true);
            (&item.attrs, found)
        }
        Item::ForeignMod(item) => {
            let names = item.items.iter().map(|item| match item {
                ForeignItem::Fn(item) => named(&item.sig.ident, Namespaces::VALUES, &item.vis),
                ForeignItem::Static(item) => named(&item.ident, Namespaces::VALUES, &item.vis),
                ForeignItem::Type(item) => named(&item.ident, Namespaces::TYPES, &item.vis),
                _ => any(),
            });
            (&item.attrs, names.flatten().collect())
        }
        Item::Impl(item) => (&item.attrs, Vec::new()),
        Item::Macro(item) => {
            let found = match &item.ident {
                Some(name) => named(name, Namespaces::MACROS, &syn::Visibility::Inherited),
                None => any(),
            };
            (&item.attrs, found)
        }
        Item::Use(item) => {
            let mut found = Vec::new();
            add_used(&item.tree, None, &item.vis, &mut found);
            (&item.attrs, found)
        }
        // `Item::Verbatim`, and what a later version of `syn` knows
        _ => return any(),
    };
    match can_make_items(attributes) {
        true => any(),
        false => found,
    }
}

/// `around`: the name before `::`, which `self` stands for.
fn add_used(
    tree: &UseTree,
    around: Option<&syn::Ident>,
    visibility: &syn::Visibility,
    found: &mut Vec<PerhapsThere>,
) {
    let mut add = |name: &syn::Ident, namespaces| {
        if name != "_" {
            found.push(PerhapsThere::named(
                name.to_string(),
                namespaces,
                visibility,
            ));
        }
    };
    match tree {
        UseTree::Path(path) => add_used(&path.tree, Some(&path.ident), visibility, found),
        UseTree::Group(group) => {
            let trees = group.items.iter();
            trees.for_each(|tree| add_used(tree, around, visibility, found));
        }
        UseTree::Name(own) if own.ident == "self" => {
            if let Some(around) = around {
                add(around, Namespaces::TYPES);
            }
        }
        UseTree::Name(own) => add(&own.ident, Namespaces::ALL),
        UseTree::Rename(own) if own.ident == "self" => add(&own.rename, Namespaces::TYPES),
        UseTree::Rename(own) => add(&own.rename, Namespaces::ALL),
        UseTree::Glob(_) => found.push(PerhapsThere {
            visibility: seen_by(visibility),
            ..PerhapsThere::any(Why::ByScript)
        }),
    }
}

/// Whether one of the attributes is a macro that can make other items, or this one with another name.
fn can_make_items(attributes: &[syn::Attribute]) -> bool {
    let is_of_std = |path: &syn::Path| {
        let name = path.get_ident();
        name.is_some_and(|name| STD_DERIVES.iter().any(|own| name == own))
    };
    let makes_impls = |attribute: &syn::Attribute| match &attribute.meta {
        Meta::List(list) if list.path.is_ident("derive") => {
            let paths =
                list.parse_args_with(Punctuated::<syn::Path, syn::Token![,]>::parse_terminated);
            paths.is_ok_and(|paths| paths.iter().all(is_of_std))
        }
        _ => !attribute.path().is_ident("derive"),
    };
    unclear_attribute(attributes, &Decided::default()).is_some()
        || !attributes.iter().all(makes_impls)
}

fn seen_by(visibility: &syn::Visibility) -> VisibilityKind {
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
