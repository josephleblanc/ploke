//! Adds the attributes that `#[cfg_attr(condition, ..)]` stands for, as rustc does before it looks at
//! any other attribute.
//!
//! The `cfg_attr` stays where it is and the attributes follow it. So the text and the position of an
//! item are as they were written, and whatever reads `cfg` or `path` finds them.
//!
//! This covers files, the items in modules, impls, traits and the block of a const, as in
//! `const _: () = { impl .. };`, and fields and variants.

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens as _;

use super::cfg_evaluator::{ActiveCfg, parse_condition};
use super::rustversion::Condition;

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

/// `cfg(false)` for a condition of `rustversion` that does not hold. One that holds changes nothing, so the item stays as it
/// is written. If the compiler is not known, the attribute is a macro like any other that ploke does not expand.
fn for_version(content: TokenStream, active: &ActiveCfg) -> Result<Option<TokenStream>, String> {
    let Some(condition) = Condition::of_attribute(content) else {
        return Ok(None);
    };
    let condition = condition.map_err(|error| error.to_string())?;
    let fails = active.has_compiler(&condition) == Some(false);
    Ok(fails.then(|| quote::quote!(cfg(false))))
}

macro_rules! add_active_attributes {
    ($edition:ident, $syn:ident, $method:ident, $content:expr, $arguments:expr) => {
        pub(super) mod $edition {
            use $syn::{Attribute, Expr, ForeignItem, ImplItem, Item, Stmt, TraitItem, parse::Parser};

            use super::*;

            pub(in super::super) fn add_active_attributes(
                file: &mut $syn::File,
                active: &ActiveCfg,
            ) -> Result<(), syn::Error> {
                add_to(&mut file.attrs, active)?;
                add_to_items(&mut file.items, active)
            }

            fn add_to(list: &mut Vec<Attribute>, active: &ActiveCfg) -> Result<(), syn::Error> {
                let mut next = 0;
                while let Some(attribute) = list.get(next) {
                    next += 1;
                    let arguments: Option<TokenStream> = $arguments(attribute);
                    let content: TokenStream = $content(attribute);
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
                        Some(arguments) => active_attributes(arguments, active),
                        None => for_version(content, active).map(|added| added.into_iter().collect()),
                    };
                    let added: Vec<_> = contents
                        .and_then(|contents| contents.into_iter().map(parse).collect())
                        .map_err(|reason| {
                            let reason = format!("unsupported condition ({reason})");
                            syn::Error::new_spanned(attribute, reason)
                        })?;
                    // What is added can be a `cfg_attr` too, so it is looked at next.
                    list.splice(next..next, added.into_iter().flatten());
                }
                Ok(())
            }

            /// An item that `syn` gives back as plain tokens. Some of them ploke can read.
            fn add_to_tokens(item: &mut TokenStream, active: &ActiveCfg) -> Result<(), syn::Error> {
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
            fn add_to_block(value: &mut Expr, active: &ActiveCfg) -> Result<(), syn::Error> {
                if let Expr::Block(block) = value {
                    for statement in &mut block.block.stmts {
                        if let Stmt::Item(item) = statement {
                            add_to_items(std::slice::from_mut(item), active)?;
                        }
                    }
                }
                Ok(())
            }

            fn add_to_items(items: &mut [Item], active: &ActiveCfg) -> Result<(), syn::Error> {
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
                                add_to_items(items, active)?;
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
    |attribute: &syn::Attribute| { attribute.meta.to_token_stream() },
    |attribute: &syn::Attribute| {
        let list = attribute.meta.require_list().ok()?;
        let is_condition = list.path.is_ident("cfg_attr");
        is_condition.then(|| list.tokens.clone())
    }
);

add_active_attributes!(
    syn1_file,
    syn1,
    Method,
    |attribute: &syn1::Attribute| {
        let (path, tokens) = (&attribute.path, &attribute.tokens);
        quote::quote!(#path #tokens)
    },
    |attribute: &syn1::Attribute| {
        if !attribute.path.is_ident("cfg_attr") {
            return None;
        }
        match attribute.tokens.clone().into_iter().next() {
            Some(TokenTree::Group(arguments)) => Some(arguments.stream()),
            _ => None,
        }
    }
);
