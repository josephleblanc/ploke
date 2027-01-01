//! Adds the attributes that `#[cfg_attr(condition, ..)]` stands for, as rustc does before it looks at
//! any other attribute, and those that a condition of `rustversion` stands for.
//!
//! The `cfg_attr` stays where it is and the attributes follow it. So the text and the position of an
//! item are as they were written, and whatever reads `cfg` or `path` finds them.
//!
//! This covers files, the items in modules, impls, traits and the block of a const, as in
//! `const _: () = { impl .. };`, and fields and variants.

use proc_macro2::{Group, Span, TokenStream, TokenTree};
use quote::ToTokens;

use super::cfg_evaluator::ActiveCfg;
use super::rustversion::{Active, Declared, Inner};

/// Attributes of rustc and its tools that change no name, impl or body. Without `test`, `macro_use`, `path` and others that do.
/// `no_std` is here since code that compiles without the prelude of `std` means the same with it: a name that it has not is an
/// error, and its own names go first.
const WITHOUT_EFFECT: &[&str] = &[
    "allow",
    "automatically_derived",
    "clippy",
    "cold",
    "deny",
    "deprecated",
    "diagnostic",
    "doc",
    "expect",
    "feature",
    "forbid",
    "ignore",
    "inline",
    "link",
    "must_use",
    "no_main",
    "no_std",
    "optimize",
    "recursion_limit",
    "rustfmt",
    "should_panic",
    "target_feature",
    "track_caller",
    "type_length_limit",
    "warn",
    "windows_subsystem",
];

fn has_effect(attribute: &TokenStream) -> bool {
    match attribute.clone().into_iter().next() {
        Some(TokenTree::Ident(name)) => !WITHOUT_EFFECT.contains(&name.to_string().as_str()),
        _ => true,
    }
}

/// What stands between the commas. At least one.
fn parts_of(arguments: TokenStream) -> Vec<TokenStream> {
    let mut parts = vec![TokenStream::new()];
    for token in arguments {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == ',' => parts.push(TokenStream::new()),
            token => parts.last_mut().expect("never empty").extend([token]),
        }
    }
    parts
}

/// The attributes in `condition, first, second` if the condition holds in a normal build.
///
/// If only the build script could decide that, nobody knows what the item is. That is the same as an item of which nobody knows
/// whether it is there, so it gets a `cfg` that says so, and holds whatever the script says. A `cfg` that it adds asks only if the
/// condition holds: `cfg_attr(a, cfg(b))` is `cfg(any(not(a), b))`.
fn active_attributes(
    arguments: TokenStream,
    active: &ActiveCfg,
) -> Result<Vec<TokenStream>, String> {
    let mut parts = parts_of(arguments);
    let tokens = parts.remove(0);
    let condition = [tokens.to_string()];
    active.read(&condition[0])?;
    parts.retain(|part| !part.is_empty());
    let is_open = active.is_by_script(&condition) && parts.iter().any(has_effect);
    if !active.includes_without_tests(&condition) {
        parts.clear();
    }
    if is_open {
        parts = parts.into_iter().map(|part| under(&tokens, part)).collect();
        parts.push(quote::quote!(cfg(any(#tokens, not(#tokens)))));
    }
    Ok(parts)
}

/// What `cfg_attr(condition, part)` says of the builds, if `part` is a `cfg` or `cfg_attr`.
fn under(condition: &TokenStream, part: TokenStream) -> TokenStream {
    let Ok(list) = syn::parse2::<syn::MetaList>(part.clone()) else {
        return part;
    };
    let inside = &list.tokens;
    if list.path.is_ident("cfg") {
        return quote::quote!(cfg(any(not(#condition), #inside)));
    }
    if list.path.is_ident("cfg_attr") {
        let mut parts = parts_of(inside.clone()).into_iter();
        let own = parts.next().expect("never empty");
        let added = parts.filter(|part| !part.is_empty());
        return quote::quote!(cfg_attr(all(#condition, #own), #(#added),*));
    }
    part
}

/// Whether nobody knows if the body of a function has what this `cfg_attr` adds, and it can change what the code means.
pub(in crate::parser) fn is_by_script(attribute: &syn::Attribute, active: &ActiveCfg) -> bool {
    let Some(list) =
        (attribute.meta.require_list().ok()).filter(|list| list.path.is_ident("cfg_attr"))
    else {
        return false;
    };
    let parts = parts_of(list.tokens.clone());
    let (condition, added) = parts.split_first().expect("never empty");
    active.is_by_script(&[condition.to_string()]) && added.iter().any(has_effect)
}

/// Whether something in the text of a file can mean something else if the build script says something else: a condition, also in the
/// rules of a macro, or an `include!` whose path comes from a variable. Not `cfg!(..)`, which is a value: both ways of an `if`
/// with it count.
pub(crate) fn asks_script(text: &str, active: &ActiveCfg) -> bool {
    fn asks(tokens: TokenStream, active: &ActiveCfg) -> bool {
        let tokens: Vec<_> = tokens.into_iter().collect();
        let mut next = tokens.iter().peekable();
        while let Some(token) = next.next() {
            let name = match token {
                TokenTree::Group(group) if asks(group.stream(), active) => return true,
                TokenTree::Ident(name) => name.to_string(),
                _ => continue,
            };
            let is_call = next
                .next_if(|sign| matches!(sign, TokenTree::Punct(sign) if sign.as_char() == '!'));
            let Some(TokenTree::Group(group)) = next.peek() else {
                continue;
            };
            let parts = parts_of(group.stream());
            let (condition, added) = parts.split_first().expect("never empty");
            let condition = condition.to_string();
            let is_open = || match active.read(&condition) {
                Ok(_) => active.is_by_script(&[&condition]),
                // `$name` in a macro
                Err(_) => active.has_open_settings(),
            };
            let asks = match (&name[..], is_call.is_some()) {
                ("cfg", false) => is_open(),
                ("cfg_attr", false) => added.iter().any(has_effect) && is_open(),
                // Its conditions are not read here, so any of them counts.
                ("cfg_select", true) => active.has_open_settings(),
                ("include", true) => has_env(group.stream()),
                _ => false,
            };
            if asks {
                return true;
            }
        }
        false
    }
    let code = text
        .strip_prefix("#!")
        .filter(|rest| !rest.trim_start().starts_with('['));
    let code = code.map_or(text, |rest| {
        rest.split_once('\n').map_or("", |(_, rest)| rest)
    });
    let tokens = code.trim_start_matches('\u{feff}').parse();
    tokens.map_or(true, |tokens| asks(tokens, active))
}

/// Whether `env!` or `option_env!` can stand there.
fn has_env(tokens: TokenStream) -> bool {
    tokens.into_iter().any(|token| match token {
        TokenTree::Ident(name) => name == "env" || name == "option_env",
        TokenTree::Group(group) => has_env(group.stream()),
        _ => false,
    })
}

/// `cfg(..)` for an item that has a part under these conditions, if only the build script could decide them: nobody knows what
/// the item is. It counts as part of its first token.
fn open_part(
    conditions: &[String],
    item: impl ToTokens,
    active: &ActiveCfg,
) -> Option<TokenStream> {
    if conditions.is_empty() || !active.is_by_script(conditions) {
        return None;
    }
    let first = item.to_token_stream().into_iter().next();
    let start = first.map_or_else(Span::call_site, |token| token.span());
    let all = format!("all({})", conditions.join(", "));
    let open = format!("#[cfg(any({all}, not({all})))]").parse();
    Some(at(open.expect("made of conditions that were read"), start))
}

fn at(tokens: TokenStream, place: Span) -> TokenStream {
    let tokens = tokens.into_iter().map(|token| match token {
        TokenTree::Group(group) => {
            let inside = at(group.stream(), place);
            let mut group = Group::new(group.delimiter(), inside);
            group.set_span(place);
            group.into()
        }
        mut token => {
            token.set_span(place);
            token
        }
    });
    tokens.collect()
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

/// An item in the code of a function with the attributes that its `cfg_attr`s stand for. What is around it does not say what
/// `rustversion` means there, so only `::rustversion::..` counts as it.
pub(in crate::parser) fn with_active(
    item: &syn::Item,
    active: &ActiveCfg,
) -> Result<syn::Item, syn::Error> {
    let mut item = item.clone();
    let mut active = Active::in_code(active);
    syn2_file::add_to_items(std::slice::from_mut(&mut item), &mut active)?;
    Ok(item)
}

macro_rules! add_active_attributes {
    ($edition:ident, $syn:ident, $method:ident, $path:expr, $arguments:expr, $others:expr, $conditions:path, $param:path) => {
        pub(super) mod $edition {
            use $syn::{
                Attribute, Expr, FnArg, ForeignItem, ImplItem, Item, Signature, Stmt, TraitItem, UseTree,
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

            /// Marks an item if nobody knows whether it has one of its parts, by the attributes of each. See [`open_part`].
            macro_rules! mark {
                ($item:expr, $parts:expr, $active:expr) => {
                    if !$active.cfg.is_settled() {
                        let parts = $parts.map(|part| $conditions(part));
                        let mut open =
                            parts.filter_map(|part: Vec<String>| open_part(&part, &*$item, $active.cfg));
                        if let Some(tokens) = open.next() {
                            drop(open);
                            let attribute = Attribute::parse_outer.parse2(tokens);
                            $item.attrs.extend(attribute.expect("one attribute"));
                        }
                    }
                };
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

            macro_rules! params {
                ($item:expr) => {
                    $item.generics.params.iter().map($param)
                };
            }

            fn parts_of_signature(signature: &Signature) -> impl Iterator<Item = &[Attribute]> {
                let inputs = signature.inputs.iter().map(|input| match input {
                    FnArg::Receiver(own) => &own.attrs[..],
                    FnArg::Typed(own) => &own.attrs[..],
                });
                inputs.chain(params!(signature))
            }

            pub(in super::super) fn add_to_items(
                items: &mut [Item],
                active: &mut Active,
            ) -> Result<(), syn::Error> {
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
                            let fields = item.variants.iter().flat_map(|own| &own.fields);
                            let fields = fields.map(|field| &field.attrs[..]);
                            let variants = item.variants.iter().map(|own| &own.attrs[..]);
                            mark!(item, variants.chain(fields).chain(params!(item)), active);
                        }
                        Item::ExternCrate(item) => add_to(&mut item.attrs, active)?,
                        Item::Fn(item) => {
                            add_to(&mut item.attrs, active)?;
                            mark!(item, parts_of_signature(&item.sig), active);
                        }
                        Item::ForeignMod(item) => {
                            add_to(&mut item.attrs, active)?;
                            for item in &mut item.items {
                                match item {
                                    ForeignItem::Fn(item) => {
                                        add_to(&mut item.attrs, active)?;
                                        mark!(item, parts_of_signature(&item.sig), active);
                                    }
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
                            let fields = item.fields.iter().map(|field| &field.attrs[..]);
                            mark!(item, fields.chain(params!(item)), active);
                        }
                        Item::TraitAlias(item) => add_to(&mut item.attrs, active)?,
                        Item::Type(item) => {
                            add_to(&mut item.attrs, active)?;
                            mark!(item, params!(item), active);
                        }
                        Item::Union(item) => {
                            add_to(&mut item.attrs, active)?;
                            for field in &mut item.fields.named {
                                add_to(&mut field.attrs, active)?;
                            }
                            let fields = item.fields.named.iter().map(|field| &field.attrs[..]);
                            mark!(item, fields.chain(params!(item)), active);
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
                                        add_to(&mut item.attrs, active)?;
                                        mark!(item, parts_of_signature(&item.sig), active);
                                    }
                                    _ => {}
                                }
                            }
                            mark!(item, params!(item), active);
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
                                        add_to(&mut item.attrs, active)?;
                                        mark!(item, parts_of_signature(&item.sig), active);
                                    }
                                    _ => {}
                                }
                            }
                            mark!(item, params!(item), active);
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
    },
    super::super::attribute_processing::extract_cfg_strings,
    super::super::attribute_processing::generic_param_attributes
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
    |attribute: &syn1::Attribute| arguments_syn1(attribute).unwrap_or_default(),
    super::super::attribute_processing_syn1::extract_cfg_strings,
    super::super::attribute_processing::generic_param_attributes_syn1
);

fn arguments_syn1(attribute: &syn1::Attribute) -> Option<TokenStream> {
    match attribute.tokens.clone().into_iter().next() {
        Some(TokenTree::Group(arguments)) => Some(arguments.stream()),
        _ => None,
    }
}
