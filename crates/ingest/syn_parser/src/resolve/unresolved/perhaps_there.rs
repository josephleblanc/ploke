//! The names that something without a node can have in the module or block where it stands.
//!
//! What is further out may only be taken for certain if nothing nearer can be there: a name of the module hides that of a glob
//! import, of a package, of a built-in type and of the prelude, and a name of a block hides all that is around it
//! (`resolve_ident_in_lexical_scope` and `visit_scopes` in `rustc_resolve/src/ident.rs`). So a lookup that goes past a place asks
//! here first. Of an item that only the build script could bring, the text says which names it has. Of a macro call that is not
//! expanded, or a file that is not there, nobody knows any.

use syn::{ForeignItem, Item, UseTree, ext::IdentExt as _};

use super::*;
use crate::parser::{
    nodes::{LocalStatic, UnreadItem, seen_by},
    visitor::attribute_processing::can_be_macro,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PerhapsNamed {
    /// Without `r#`.
    One(String),
    /// A file that is missing, or an item that cannot be read.
    Any,
    /// Any, by a macro call that is not expanded.
    Made,
    /// What the module at this path has: `use path::*`.
    Glob(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PerhapsThere {
    pub(super) name: PerhapsNamed,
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
            name: PerhapsNamed::One(name),
            namespaces,
            visibility: seen_by(visibility),
            is_package: false,
            builds: None,
            why: Why::ByScript,
        }
    }

    pub(super) fn any(name: PerhapsNamed, why: Why) -> Self {
        Self {
            name,
            namespaces: Namespaces::ALL,
            visibility: VisibilityKind::Public,
            is_package: false,
            builds: None,
            why,
        }
    }

    /// A name that `thread_local!` makes: a const of the type `LocalKey`.
    pub(super) fn of_static(own: &LocalStatic) -> Self {
        Self {
            namespaces: Namespaces::VALUES,
            visibility: own.visibility.clone(),
            ..Self::any(PerhapsNamed::One(own.name.clone()), Why::Unread)
        }
    }

    pub(super) fn can_be(&self, name: &str, namespace: Namespace) -> bool {
        let name = name.trim_start_matches("r#");
        self.namespaces.has(namespace)
            && match &self.name {
                PerhapsNamed::One(own) => own == name,
                PerhapsNamed::Any | PerhapsNamed::Made | PerhapsNamed::Glob(_) => true,
            }
    }

    /// What `item` can be called in the place where it stands.
    pub(super) fn of_item(item: &UnreadItem) -> Vec<Self> {
        let parsed = syn::parse_str::<Item>(&item.text);
        match (item.cause, parsed) {
            // The name of the module has a node. Nobody knows what is in it.
            (UnreadCause::NoFile(_), _) => vec![Self::any(PerhapsNamed::Any, Why::Unread)],
            (UnreadCause::Syntax, Ok(Item::TraitAlias(item))) => {
                let name = item.ident.unraw().to_string();
                let named = Self::named(name, Namespaces::TYPES, &item.vis);
                vec![Self {
                    why: Why::Unread,
                    ..named
                }]
            }
            (UnreadCause::Syntax, _) => vec![Self::any(PerhapsNamed::Any, Why::Unread)],
            (UnreadCause::Script, Ok(item)) => of_left_out(&item),
            (UnreadCause::Script, Err(_)) => vec![Self::any(PerhapsNamed::Any, Why::ByScript)],
        }
    }
}

fn of_left_out(item: &Item) -> Vec<PerhapsThere> {
    let any = || vec![PerhapsThere::any(PerhapsNamed::Any, Why::ByScript)];
    let named = |name: &syn::Ident, namespaces, visibility| {
        let named = PerhapsThere::named(name.unraw().to_string(), namespaces, visibility);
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
            let start = item.leading_colon.map(|_| String::new());
            let start: Vec<_> = start.into_iter().collect();
            add_used(&item.tree, &start, &item.vis, &mut found);
            (&item.attrs, found)
        }
        // `Item::Verbatim`, and what a later version of `syn` knows
        _ => return any(),
    };
    match attributes.iter().any(|own| can_be_macro(&own.meta)) {
        // The macro can leave the item as it is, or make others.
        true => [found, any()].concat(),
        false => found,
    }
}

/// `around`: the names before `::`, with an empty one in front for `::a`. `self` stands for the last of them.
fn add_used(
    tree: &UseTree,
    around: &[String],
    visibility: &syn::Visibility,
    found: &mut Vec<PerhapsThere>,
) {
    let mut add = |name: String, namespaces| {
        if name != "_" {
            found.push(PerhapsThere::named(name, namespaces, visibility));
        }
    };
    let of = |name: &syn::Ident| name.unraw().to_string();
    match tree {
        UseTree::Path(path) => {
            let around = [around, &[path.ident.to_string()]].concat();
            add_used(&path.tree, &around, visibility, found);
        }
        UseTree::Group(group) => {
            let trees = group.items.iter();
            trees.for_each(|tree| add_used(tree, around, visibility, found));
        }
        UseTree::Name(own) if own.ident == "self" => {
            if let Some(name) = around.last() {
                add(name.trim_start_matches("r#").to_string(), Namespaces::TYPES);
            }
        }
        UseTree::Name(own) => add(of(&own.ident), Namespaces::ALL),
        UseTree::Rename(own) if own.ident == "self" => add(of(&own.rename), Namespaces::TYPES),
        UseTree::Rename(own) => add(of(&own.rename), Namespaces::ALL),
        UseTree::Glob(_) => {
            let glob = PerhapsNamed::Glob(around.to_vec());
            found.push(PerhapsThere {
                visibility: seen_by(visibility),
                ..PerhapsThere::any(glob, Why::ByScript)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each name with the namespaces that it is in: `t`, `v` and `m`.
    fn names_of(text: &str) -> Option<String> {
        let all = of_left_out(&syn::parse_str(text).expect("an item"));
        let names = all.iter().map(|own| match &own.name {
            PerhapsNamed::One(name) => {
                let Namespaces {
                    types,
                    values,
                    macros,
                } = own.namespaces;
                let kinds = [(types, "t"), (values, "v"), (macros, "m")];
                let kinds = kinds.iter().filter(|(is_in, _)| *is_in);
                let kinds: String = kinds.map(|(_, kind)| *kind).collect();
                Some(format!("{name}:{kinds}"))
            }
            PerhapsNamed::Glob(path) => Some(format!("{}::*", path.join("::"))),
            PerhapsNamed::Any | PerhapsNamed::Made => None,
        });
        let names: Option<Vec<_>> = names.collect();
        names.map(|names| names.join(" "))
    }

    #[test]
    fn the_names_of_every_kind_of_item() {
        for (text, names) in [
            ("const a: u8 = 1;", "a:v"),
            ("const _: u8 = 1;", ""),
            ("enum a { B }", "a:t"),
            ("fn r#a() {}", "a:v"),
            ("#[cfg(loud)] #[inline] fn a() {}", "a:v"),
            ("mod a { fn b() {} }", "a:t"),
            ("static a: u8 = 1;", "a:v"),
            ("struct a { b: u8 }", "a:t"),
            ("struct a(u8);", "a:tv"),
            ("struct a;", "a:tv"),
            ("trait a { fn b(); }", "a:t"),
            ("trait a = Send;", "a:t"),
            ("type a = u8;", "a:t"),
            ("union a { b: u8 }", "a:t"),
            ("extern crate a;", "a:t"),
            ("extern crate b as a;", "a:t"),
            ("extern crate b as _;", ""),
            (
                "extern \"C\" { fn a(); static b: u8; type c; }",
                "a:v b:v c:t",
            ),
            (
                "use b::{a, c as d, e::{self, f}, g::*, self as h, i as _};",
                "a:tvm d:tvm e:t f:tvm b::g::* h:t",
            ),
            ("use ::b::*;", "::b::*"),
            ("impl a { fn b() {} }", ""),
            ("macro_rules! a { () => {} }", "a:m"),
        ] {
            assert_eq!(names_of(text).as_deref(), Some(names), "{text}");
        }
        // Any name.
        for text in [
            "#[make] fn a() {}",
            "#[derive(Make)] struct a;",
            "#[cfg_attr(unix, make)] fn a() {}",
            "a!();",
            "extern \"C\" { a!(); }",
            "pub macro a() {}",
        ] {
            assert_eq!(names_of(text), None, "{text}");
        }
    }

    /// Any name by the macro does not count for each who asks, and the own one does.
    #[test]
    fn an_item_with_an_attribute_macro_keeps_its_name() {
        for text in ["#[make] fn a() {}", "#[derive(Make)] struct a;"] {
            let all = of_left_out(&syn::parse_str(text).expect("an item"));
            let names: Vec<_> = all.into_iter().map(|own| own.name).collect();
            let own = PerhapsNamed::One("a".to_string());
            assert_eq!(names, [own, PerhapsNamed::Any], "{text}");
        }
    }
}
