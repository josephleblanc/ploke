//! What the signatures and headers in the text say, read with `syn`, and what the reader of a tree gives.

use std::collections::HashSet;
use std::ops::Range;

use super::facts::{Reason, Unsafe};

pub const NUMBERS: [&str; 17] = [
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "bool", "char", "str",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// A path that is no local name: `a::b(..)`, or `a::b` as a value.
    Path {
        name: String,
        is_call: bool,
    },
    Gap(Reason, String),
    /// `unsafe` as the tree has it, or an attribute that is refused. It is no gap: outside of protected code the piece is `forbidden`.
    Refused(Unsafe, String),
    /// `f()` for a closure of the same owner, by its number.
    Closure {
        name: String,
        number: usize,
    },
    /// `use other::*` in a block.
    GlobImport(String),
    /// `a + b`: if it is that of the language, it can panic, without a call that is written.
    Panic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub seen: Seen,
    /// Bytes from the start of the text.
    pub bytes: Range<usize>,
    /// The closure that it stands in, by its number.
    pub closure: Option<usize>,
    /// Whether the compiler runs it, as the value of a const. Then nothing outside can be reached.
    pub is_const: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closure {
    pub bytes: Range<usize>,
    pub around: Option<usize>,
}

#[derive(Debug, Default, Clone)]
pub struct Written {
    pub found: Vec<Found>,
    pub closures: Vec<Closure>,
    /// The signs of the expressions that only the compiler runs. A macro can write one there and also where it runs.
    pub consts: HashSet<Range<usize>>,
}

/// The syntax of a piece.
pub enum Code {
    Function(Box<syn::ItemFn>),
    Method(Box<syn::ImplItemFn>),
    /// A method of a trait. Without a default it has no code.
    TraitMethod(Box<syn::TraitItemFn>),
    Value,
}

impl Code {
    pub fn function(text: &str) -> syn::Result<Self> {
        syn::parse_str(text).map(|item| Self::Function(Box::new(item)))
    }

    pub fn method(text: &str) -> syn::Result<Self> {
        let method = syn::parse_str(text).map(|item| Self::Method(Box::new(item)));
        method.or_else(|_| syn::parse_str(text).map(|item| Self::TraitMethod(Box::new(item))))
    }

    /// A const or static, free or in an impl or trait.
    pub fn value(text: &str) -> syn::Result<Self> {
        let is_free = syn::parse_str::<syn::ItemConst>(text).is_ok()
            || syn::parse_str::<syn::ItemStatic>(text).is_ok()
            || syn::parse_str::<syn::ImplItemConst>(text).is_ok();
        if !is_free {
            syn::parse_str::<syn::TraitItemConst>(text)?;
        }
        Ok(Self::Value)
    }

    pub fn signature(&self) -> Option<&syn::Signature> {
        match self {
            Self::Function(item) => Some(&item.sig),
            Self::Method(item) => Some(&item.sig),
            Self::TraitMethod(item) => Some(&item.sig),
            Self::Value => None,
        }
    }
}

/// Whether `main` returns something that the start of the program looks at: `Termination`, and `Debug` of an error.
pub fn has_result(signature: &syn::Signature) -> bool {
    !matches!(&signature.output, syn::ReturnType::Default)
}

/// What stands before the `{` of an impl.
#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    pub ty: String,
    pub of_trait: Option<String>,
    /// Whether it is for all types that the name stands for: `impl<X> L<X>`, not `impl L<u8>`.
    pub is_general: bool,
}

pub fn header(text: &str) -> Option<Header> {
    header_of(&syn::parse_str(text).ok()?)
}

fn header_of(item: &syn::ItemImpl) -> Option<Header> {
    let mut free: HashSet<_> = item
        .generics
        .type_params()
        .map(|param| param.ident.clone())
        .collect();
    let has_bounds = item.generics.where_clause.is_some()
        || item
            .generics
            .type_params()
            .any(|param| !param.bounds.is_empty())
        || item.generics.const_params().next().is_some();
    let syn::Type::Path(ty) = &*item.self_ty else {
        return Some(Header {
            ty: written(&item.self_ty),
            of_trait: trait_of(item),
            is_general: false,
        });
    };
    let last = ty.path.segments.last()?;
    let are_free = match &last.arguments {
        syn::PathArguments::None => true,
        syn::PathArguments::AngleBracketed(all) => all.args.iter().all(|one| match one {
            syn::GenericArgument::Lifetime(name) => name.ident != "static",
            // Each parameter once: `impl<X> L<X, X>` is not for all.
            syn::GenericArgument::Type(syn::Type::Path(ty)) => {
                ty.path.get_ident().is_some_and(|name| free.remove(name))
            }
            _ => false,
        }),
        syn::PathArguments::Parenthesized(_) => false,
    };
    Some(Header {
        ty: last.ident.to_string(),
        of_trait: trait_of(item),
        is_general: are_free && !has_bounds,
    })
}

fn trait_of(item: &syn::ItemImpl) -> Option<String> {
    let (_, path, _) = item.trait_.as_ref()?;
    let last = path.segments.last()?;
    Some(match &last.arguments {
        syn::PathArguments::None => last.ident.to_string(),
        _ => written(last),
    })
}

fn written(syntax: &impl quote::ToTokens) -> String {
    syntax.to_token_stream().to_string().replace(' ', "")
}

/// A function that stands in a file, outside of bodies.
pub struct InFile {
    pub name: String,
    pub start: usize,
    /// It, or something around it, has a `cfg`.
    pub has_cfg: bool,
}

pub fn functions(text: &str) -> syn::Result<Vec<InFile>> {
    fn add(
        found: &mut Vec<InFile>,
        item: &impl syn::spanned::Spanned,
        name: &syn::Ident,
        has_cfg: bool,
    ) {
        found.push(InFile {
            name: name.to_string(),
            start: item.span().byte_range().start,
            has_cfg,
        });
    }
    fn has(attributes: &[syn::Attribute]) -> bool {
        attributes
            .iter()
            .any(|one| one.path().is_ident("cfg") || one.path().is_ident("cfg_attr"))
    }
    fn walk(items: &[syn::Item], is_off: bool, found: &mut Vec<InFile>) {
        for item in items {
            match item {
                syn::Item::Fn(item) => {
                    add(found, item, &item.sig.ident, is_off || has(&item.attrs))
                }
                syn::Item::Mod(item) => {
                    if let Some((_, items)) = &item.content {
                        walk(items, is_off || has(&item.attrs), found);
                    }
                }
                syn::Item::Impl(item) => {
                    let is_off = is_off || has(&item.attrs);
                    for one in &item.items {
                        if let syn::ImplItem::Fn(one) = one {
                            add(found, one, &one.sig.ident, is_off || has(&one.attrs));
                        }
                    }
                }
                syn::Item::Trait(item) => {
                    let is_off = is_off || has(&item.attrs);
                    for one in &item.items {
                        if let syn::TraitItem::Fn(one) = one
                            && one.default.is_some()
                        {
                            add(found, one, &one.sig.ident, is_off || has(&one.attrs));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let file = syn::parse_file(text)?;
    let mut found = Vec::new();
    walk(&file.items, has(&file.attrs), &mut found);
    Ok(found)
}

/// A function that stands in an item which is not in the graph.
#[derive(Debug, PartialEq, Eq)]
pub struct InItem {
    pub name: String,
    /// The modules of the item, or its trait, around the function.
    pub inner: Vec<String>,
    pub of_impl: Option<Header>,
}

/// The functions with code of one item. None for what is no item.
pub fn functions_of_item(text: &str) -> Vec<InItem> {
    fn walk(item: &syn::Item, inner: &[String], found: &mut Vec<InItem>) {
        let mut add = |name: &syn::Ident, inner: &[String], of_impl: Option<Header>| {
            found.push(InItem {
                name: name.to_string(),
                inner: inner.to_vec(),
                of_impl,
            });
        };
        match item {
            syn::Item::Fn(item) => add(&item.sig.ident, inner, None),
            syn::Item::Impl(item) => {
                for one in &item.items {
                    if let syn::ImplItem::Fn(one) = one {
                        add(&one.sig.ident, inner, header_of(item));
                    }
                }
            }
            syn::Item::Trait(item) => {
                let inner = [inner, &[item.ident.to_string()]].concat();
                for one in &item.items {
                    if let syn::TraitItem::Fn(one) = one
                        && one.default.is_some()
                    {
                        add(&one.sig.ident, &inner, None);
                    }
                }
            }
            syn::Item::Mod(item) => {
                let inner = [inner, &[item.ident.to_string()]].concat();
                let items = item.content.iter().flat_map(|(_, items)| items);
                items.for_each(|item| walk(item, &inner, found));
            }
            // No function has a name there: a constant, a type, an import, or a macro call.
            _ => {}
        }
    }
    let mut found = Vec::new();
    if let Ok(item) = syn::parse_str(text) {
        walk(&item, &[], &mut found);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_functions_of_an_item_that_is_not_in_the_graph() {
        let code = "#[cfg(loud)] mod low { \
                        fn go() {} \
                        mod deep { impl<T> Fill for Cup<T> { const A: u8 = 1; fn fill(&self) {} } } \
                        impl Cup { fn new() -> Cup { Cup } } \
                        trait Fill { fn fill(&self) {} fn empty(&self); } \
                        struct Cup; \
                    }";
        let found = functions_of_item(code).into_iter().map(|one| {
            let of = one.of_impl.map(|of| (of.ty, of.of_trait));
            (one.inner.join("::"), of, one.name)
        });
        let of = |ty: &str, of: Option<&str>| Some((ty.to_string(), of.map(str::to_string)));
        let wanted = [
            ("low", None, "go"),
            ("low::deep", of("Cup", Some("Fill")), "fill"),
            ("low", of("Cup", None), "new"),
            ("low::Fill", None, "fill"),
        ];
        let wanted = wanted.map(|(inner, of, name)| (inner.to_string(), of, name.to_string()));
        assert_eq!(found.collect::<Vec<_>>(), wanted);

        // As it stands in an impl or trait
        let method = functions_of_item("#[cfg(loud)] pub fn fill(&self) { door() }");
        let fill = InItem {
            name: "fill".into(),
            inner: Vec::new(),
            of_impl: None,
        };
        assert_eq!(method, [fill]);
        for text in ["struct Cup;", "make!(fill);", "use a::b;", "fn"] {
            assert_eq!(functions_of_item(text), [], "{text}");
        }
    }
}
