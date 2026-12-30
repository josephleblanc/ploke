//! Adds the attributes that `#[cfg_attr(condition, ..)]` stands for, as rustc does before it looks at
//! any other attribute, and those that a condition of `rustversion` stands for.
//!
//! The `cfg_attr` stays where it is and the attributes follow it. So the text and the position of an
//! item are as they were written, and whatever reads `cfg` or `path` finds them.
//!
//! This covers files, the items in modules, impls, traits and the block of a const, as in
//! `const _: () = { impl .. };`, and fields and variants.

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;

use super::cfg_evaluator::{ActiveCfg, parse_condition};
use super::rustversion::{Active, Declared, Inner};

/// The attributes in `condition, first, second` if the condition holds in a normal build.
fn active_attributes(
    arguments: TokenStream,
    active: &ActiveCfg,
) -> Result<Vec<TokenStream>, String> {
    let mut parts = vec![TokenStream::new()];
    for token in arguments {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == ',' => parts.push(TokenStream::new()),
            token => parts.last_mut().expect("never empty").extend([token]),
        }
    }
    let condition = parts.remove(0).to_string();
    parse_condition(&condition)?;
    if !active.includes_without_tests(&[condition]) {
        return Ok(Vec::new());
    }
    parts.retain(|part| !part.is_empty());
    Ok(parts)
}

/// The names in a path, and where it starts in the text. The first name is empty for `::name`.
fn names_of<'a>(
    path: &impl ToTokens,
    has_colon: bool,
    names: impl Iterator<Item = &'a proc_macro2::Ident>,
) -> (Vec<String>, usize) {
    let start = path.to_token_stream().into_iter().next();
    let start = start.map_or(0, |token| token.span().byte_range().start);
    let colon = has_colon.then(String::new).into_iter();
    let names = names.map(|name| name.to_string());
    (colon.chain(names).collect(), start)
}

macro_rules! add_active_attributes {
    ($edition:ident, $syn:ident, $method:ident, $path:expr, $arguments:expr, $others:expr) => {
        pub(super) mod $edition {
            use $syn::{
                Attribute, Expr, ForeignItem, ImplItem, Item, Stmt, TraitItem, UseTree,
                parse::Parser,
            };

            use super::*;

            pub(in super::super) fn add_active_attributes(
                file: &mut $syn::File,
                active: &mut Active,
            ) -> Result<(), syn::Error> {
                let declared = declared(file.items.iter(), active);
                active.within(Inner::Text, declared, |active| {
                    add_to(&mut file.attrs, active)?;
                    add_to_items(&mut file.items, active)
                })
            }

            /// What the items declare that a path to `rustversion` can begin with.
            fn declared<'a>(
                items: impl Iterator<Item = &'a Item>,
                active: &Active,
            ) -> Vec<Declared> {
                let mut found = Vec::new();
                if active.cfg.versions().is_none() {
                    return found;
                }
                for item in items {
                    let name = match item {
                        Item::Enum(item) => &item.ident,
                        Item::ExternCrate(item) => {
                            let name = item.rename.as_ref().map_or(&item.ident, |(_, name)| name);
                            found.push(Declared::Use {
                                path: vec![String::new(), item.ident.to_string()],
                                name: Some(name.to_string()),
                            });
                            continue;
                        }
                        Item::Mod(item) => &item.ident,
                        Item::Struct(item) => &item.ident,
                        Item::Trait(item) => &item.ident,
                        Item::TraitAlias(item) => &item.ident,
                        Item::Type(item) => &item.ident,
                        Item::Union(item) => &item.ident,
                        Item::Use(item) => {
                            let start = item.leading_colon.map(|_| String::new());
                            add_uses(&item.tree, start.into_iter().collect(), &mut found);
                            continue;
                        }
                        _ => continue,
                    };
                    found.push(Declared::Item(name.to_string()));
                }
                found
            }

            fn add_uses(tree: &UseTree, mut path: Vec<String>, found: &mut Vec<Declared>) {
                let (last, name) = match tree {
                    UseTree::Path(tree) => {
                        path.push(tree.ident.to_string());
                        return add_uses(&tree.tree, path, found);
                    }
                    UseTree::Group(group) => {
                        for tree in &group.items {
                            add_uses(tree, path.clone(), found);
                        }
                        return;
                    }
                    UseTree::Glob(_) => return found.push(Declared::Use { path, name: None }),
                    UseTree::Name(tree) => (tree.ident.to_string(), None),
                    UseTree::Rename(tree) => (tree.ident.to_string(), Some(tree.rename.to_string())),
                };
                // `use name::{self}`
                if last != "self" || path.is_empty() {
                    path.push(last);
                }
                let name = name.or_else(|| path.last().cloned());
                found.push(Declared::Use { path, name });
            }

            fn add_to(list: &mut Vec<Attribute>, active: &mut Active) -> Result<(), syn::Error> {
                let mut next = 0;
                while let Some(attribute) = list.get(next) {
                    next += 1;
                    let arguments: Option<TokenStream> = $arguments(attribute);
                    let is_outer = matches!(attribute.style, $syn::AttrStyle::Outer);
                    let parse = |content: TokenStream| {
                        let parsed = if is_outer {
                            Attribute::parse_outer.parse2(quote::quote!(#[#content]))
                        } else {
                            Attribute::parse_inner.parse2(quote::quote!(#![#content]))
                        };
                        parsed.map_err(|error| error.to_string())
                    };
                    let contents = match arguments {
                        Some(arguments) => active_attributes(arguments, active.cfg),
                        None => Ok(active.added(|| $path(attribute), || $others(attribute))),
                    };
                    let added: Vec<_> = contents
                        .and_then(|contents| contents.into_iter().map(parse).collect())
                        .map_err(|reason| {
                            let reason = format!("unsupported `cfg_attr` ({reason})");
                            syn::Error::new_spanned(attribute, reason)
                        })?;
                    // What is added can be a `cfg_attr` too, so it is looked at next.
                    list.splice(next..next, added.into_iter().flatten());
                }
                Ok(())
            }

            /// An item that `syn` gives back as plain tokens. Some of them ploke can read.
            fn add_to_tokens(item: &mut TokenStream, active: &mut Active) -> Result<(), syn::Error> {
                let split = |input: $syn::parse::ParseStream| {
                    let attributes = input.call(Attribute::parse_outer)?;
                    Ok((attributes, input.parse::<TokenStream>()?))
                };
                let split = split.parse2(item.clone());
                let (mut attributes, code) =
                    split.map_err(|error| syn::Error::new_spanned(&*item, error.to_string()))?;
                let count = attributes.len();
                add_to(&mut attributes, active)?;
                if attributes.len() > count {
                    *item = quote::quote!(#(#attributes)* #code);
                }
                Ok(())
            }

            /// The items of a const or static whose value is a block.
            fn add_to_block(value: &mut Expr, active: &mut Active) -> Result<(), syn::Error> {
                let Expr::Block(block) = value else {
                    return Ok(());
                };
                let statements = &mut block.block.stmts;
                let items = statements.iter().filter_map(|statement| match statement {
                    Stmt::Item(item) => Some(item),
                    _ => None,
                });
                let declared = declared(items, active);
                active.within(Inner::Block, declared, |active| {
                    for statement in statements {
                        if let Stmt::Item(item) = statement {
                            add_to_items(std::slice::from_mut(item), active)?;
                        }
                    }
                    Ok(())
                })
            }

            fn add_to_items(items: &mut [Item], active: &mut Active) -> Result<(), syn::Error> {
                for item in items {
                    match item {
                        Item::Const(item) => {
                            add_to(&mut item.attrs, active)?;
                            add_to_block(&mut item.expr, active)?;
                        }
                        Item::Enum(item) => {
                            add_to(&mut item.attrs, active)?;
                            for variant in &mut item.variants {
                                add_to(&mut variant.attrs, active)?;
                                for field in &mut variant.fields {
                                    add_to(&mut field.attrs, active)?;
                                }
                            }
                        }
                        Item::ExternCrate(item) => add_to(&mut item.attrs, active)?,
                        Item::Fn(item) => add_to(&mut item.attrs, active)?,
                        Item::ForeignMod(item) => {
                            add_to(&mut item.attrs, active)?;
                            for item in &mut item.items {
                                match item {
                                    ForeignItem::Fn(item) => add_to(&mut item.attrs, active)?,
                                    ForeignItem::Static(item) => add_to(&mut item.attrs, active)?,
                                    ForeignItem::Type(item) => add_to(&mut item.attrs, active)?,
                                    ForeignItem::Macro(item) => add_to(&mut item.attrs, active)?,
                                    ForeignItem::Verbatim(item) => add_to_tokens(item, active)?,
                                    _ => {}
                                }
                            }
                        }
                        Item::Macro(item) => add_to(&mut item.attrs, active)?,
                        Item::Static(item) => {
                            add_to(&mut item.attrs, active)?;
                            add_to_block(&mut item.expr, active)?;
                        }
                        Item::Struct(item) => {
                            add_to(&mut item.attrs, active)?;
                            for field in &mut item.fields {
                                add_to(&mut field.attrs, active)?;
                            }
                        }
                        Item::TraitAlias(item) => add_to(&mut item.attrs, active)?,
                        Item::Type(item) => add_to(&mut item.attrs, active)?,
                        Item::Union(item) => {
                            add_to(&mut item.attrs, active)?;
                            for field in &mut item.fields.named {
                                add_to(&mut field.attrs, active)?;
                            }
                        }
                        Item::Use(item) => add_to(&mut item.attrs, active)?,
                        Item::Verbatim(item) => add_to_tokens(item, active)?,
                        Item::Mod(item) => {
                            add_to(&mut item.attrs, active)?;
                            if let Some((_, items)) = &mut item.content {
                                let declared = declared(items.iter(), active);
                                let inner = Inner::Module(item.ident.to_string());
                                active.within(inner, declared, |active| add_to_items(items, active))?;
                            }
                        }
                        Item::Impl(item) => {
                            add_to(&mut item.attrs, active)?;
                            for item in &mut item.items {
                                match item {
                                    ImplItem::Const(item) => add_to(&mut item.attrs, active)?,
                                    ImplItem::Type(item) => add_to(&mut item.attrs, active)?,
                                    ImplItem::Macro(item) => add_to(&mut item.attrs, active)?,
                                    ImplItem::Verbatim(item) => add_to_tokens(item, active)?,
                                    ImplItem::$method(item) => {
                                        add_to(&mut item.attrs, active)?
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Item::Trait(item) => {
                            add_to(&mut item.attrs, active)?;
                            for item in &mut item.items {
                                match item {
                                    TraitItem::Const(item) => add_to(&mut item.attrs, active)?,
                                    TraitItem::Type(item) => add_to(&mut item.attrs, active)?,
                                    TraitItem::Macro(item) => add_to(&mut item.attrs, active)?,
                                    TraitItem::Verbatim(item) => add_to_tokens(item, active)?,
                                    TraitItem::$method(item) => {
                                        add_to(&mut item.attrs, active)?
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
        }
    };
}

add_active_attributes!(
    syn2_file,
    syn,
    Fn,
    |attribute: &syn::Attribute| {
        let path = attribute.path();
        let names = path.segments.iter().map(|segment| &segment.ident);
        names_of(path, path.leading_colon.is_some(), names)
    },
    |attribute: &syn::Attribute| {
        let list = attribute.meta.require_list().ok()?;
        let is_condition = list.path.is_ident("cfg_attr");
        is_condition.then(|| list.tokens.clone())
    },
    |attribute: &syn::Attribute| {
        let list = attribute.meta.require_list();
        list.map(|list| list.tokens.clone()).unwrap_or_default()
    }
);

add_active_attributes!(
    syn1_file,
    syn1,
    Method,
    |attribute: &syn1::Attribute| {
        let path = &attribute.path;
        let names = path.segments.iter().map(|segment| &segment.ident);
        names_of(path, path.leading_colon.is_some(), names)
    },
    |attribute: &syn1::Attribute| {
        let is_condition = attribute.path.is_ident("cfg_attr");
        is_condition.then(|| arguments_syn1(attribute)).flatten()
    },
    |attribute: &syn1::Attribute| arguments_syn1(attribute).unwrap_or_default()
);

fn arguments_syn1(attribute: &syn1::Attribute) -> Option<TokenStream> {
    match attribute.tokens.clone().into_iter().next() {
        Some(TokenTree::Group(arguments)) => Some(arguments.stream()),
        _ => None,
    }
}
