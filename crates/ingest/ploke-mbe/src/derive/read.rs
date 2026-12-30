//! From an item to what a derive needs of it.

use quote::ToTokens;
use syn::ext::IdentExt;
use syn::parse::ParseStream;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Attribute, GenericParam, Generics, Meta, Token as T};

use super::search::Search;
use super::body::{Field, Shape, Variant};
use super::{BuiltinDerive, DeriveError, DeriveInput, DeriveItem, DerivePath, ItemKind, Param};
use crate::error::DeriveFault;

/// Whether an item with these attributes is there.
pub(crate) type IsActive<'a> = &'a dyn Fn(&[Attribute]) -> bool;

fn text(part: &impl ToTokens) -> String {
    part.to_token_stream().to_string()
}

fn texts<'p, P: ToTokens + 'p>(parts: impl IntoIterator<Item = &'p P>) -> Vec<String> {
    parts.into_iter().map(text).collect()
}

pub(crate) fn error_at(part: &impl ToTokens, fault: DeriveFault) -> DeriveError {
    let at = Some(part.span().byte_range().start);
    DeriveError { at, fault }
}

pub(crate) fn syntax(error: syn::Error) -> DeriveError {
    let message = error.to_string();
    DeriveError {
        at: Some(error.span().byte_range().start),
        fault: DeriveFault::Syntax { message },
    }
}

/// The attribute `name`, also behind the path of a prelude: `core::prelude::v1::derive`. Any other path is the
/// macro of a package.
fn is_named(attribute: &Attribute, name: &str) -> bool {
    let names: Vec<_> = attribute.path().segments.iter().collect();
    match &names[..] {
        [only] => only.ident == name,
        [root, prelude, _, last] => {
            (root.ident == "core" || root.ident == "std")
                && prelude.ident == "prelude"
                && last.ident == name
        }
        _ => false,
    }
}

impl DerivePath {
    /// Whether the item has a derive at all.
    pub fn has_some(attributes: &[Attribute]) -> bool {
        let is_derive = |it| is_named(it, "derive") || is_named(it, "derive_const");
        attributes.iter().any(is_derive)
    }

    /// The entries of all `#[derive(..)]` among these attributes, in order.
    pub fn all(attributes: &[Attribute]) -> Result<Vec<Self>, DeriveError> {
        let mut paths = Vec::new();
        for attribute in attributes {
            if is_named(attribute, "derive_const") {
                return Err(error_at(attribute, DeriveFault::Const));
            }
            if !is_named(attribute, "derive") {
                continue;
            }
            let Meta::List(list) = &attribute.meta else {
                return Err(error_at(attribute, DeriveFault::NoList));
            };
            let entries = |input: ParseStream| {
                Punctuated::<Entry, T![,]>::parse_terminated_with(input, |input| {
                    Ok(match input.peek(syn::Lit) {
                        true => Entry::Literal(input.parse()?),
                        false => Entry::Meta(Box::new(input.parse()?)),
                    })
                })
            };
            for entry in list.parse_args_with(entries).map_err(syntax)? {
                let path = match entry {
                    Entry::Literal(literal) => {
                        return Err(error_at(&literal, DeriveFault::NoPath));
                    }
                    Entry::Meta(meta) => match *meta {
                        Meta::Path(path) => path,
                        meta => return Err(error_at(&meta, DeriveFault::Arguments)),
                    },
                };
                let start = path.leading_colon.map(|_| String::new()).into_iter();
                let names = path.segments.iter().map(|name| name.ident.to_string());
                paths.push(Self {
                    names: start.chain(names).collect(),
                    bytes: path.span().byte_range(),
                });
            }
        }
        Ok(paths)
    }
}

enum Entry {
    Meta(Box<Meta>),
    Literal(syn::Lit),
}

impl DeriveItem {
    /// `is_active`: whether what has these attributes is there. rustc removes what a `cfg` excludes before a derive
    /// sees the item. The attributes in a `cfg_attr` have to stand in the item by now.
    pub fn read(input: DeriveInput, is_active: IsActive) -> Result<Self, DeriveError> {
        let (kind, attributes, name, generics) = match input {
            DeriveInput::Struct(it) => (ItemKind::Struct, &it.attrs, &it.ident, &it.generics),
            DeriveInput::Enum(it) => (ItemKind::Enum, &it.attrs, &it.ident, &it.generics),
            DeriveInput::Union(it) => (ItemKind::Union, &it.attrs, &it.ident, &it.generics),
        };
        let mut misplaced = default_in(attributes);
        let (params, types) = params_of(generics, is_active, &mut misplaced);
        let mut variants = Vec::new();
        let mut fields: Vec<&syn::Field> = Vec::new();
        match input {
            DeriveInput::Struct(it) => fields.extend(&it.fields),
            DeriveInput::Union(it) => fields.extend(&it.fields.named),
            DeriveInput::Enum(it) => {
                variants.extend(it.variants.iter().filter(|it| is_active(&it.attrs)));
                fields.extend(variants.iter().flat_map(|it| &it.fields));
            }
        }
        let mut search = Search::new(&types);
        for field in fields.into_iter().filter(|field| is_active(&field.attrs)) {
            misplaced = misplaced.or(default_in(&field.attrs));
            if !types.is_empty() {
                search.visit_type(&field.ty);
            }
        }
        let default = match misplaced {
            Some(mark) => Err(error_at(mark, DeriveFault::DefaultPlace)),
            None if kind == ItemKind::Enum => default_variant(&variants).map(|()| true),
            None => Ok(false),
        };
        let of = |name: &syn::Ident, all: &syn::Fields, is_default: bool| Variant {
            name: name.to_string(),
            shape: match all {
                syn::Fields::Named(_) => Shape::Braces,
                syn::Fields::Unnamed(_) => Shape::Tuple,
                syn::Fields::Unit => Shape::Unit,
            },
            fields: (all.iter().filter(|field| is_active(&field.attrs)))
                .map(|field| Field {
                    name: field.ident.as_ref().map(|name| name.to_string()),
                    ty: text(&field.ty),
                    is_number: super::body::is_number(&field.ty),
                })
                .collect(),
            is_default,
        };
        let made = match input {
            DeriveInput::Struct(it) => vec![of(&it.ident, &it.fields, false)],
            DeriveInput::Union(_) => Vec::new(),
            DeriveInput::Enum(_) => {
                let all = variants.iter();
                all.map(|it| of(&it.ident, &it.fields, default_in(&it.attrs).is_some()))
                    .collect()
            }
        };
        // rustc knows those of the same attribute and of earlier ones.
        let place = |derive| {
            attributes.iter().position(|it| {
                let paths = DerivePath::all(std::slice::from_ref(it)).unwrap_or_default();
                let mut names = paths.iter().filter_map(|it| it.names.last());
                names.any(|name| BuiltinDerive::from_name(name) == Some(derive))
            })
        };
        let knows = |derive, other| {
            place(other).is_some_and(|other| place(derive).is_some_and(|own| other <= own))
        };
        let predicates = generics.where_clause.iter().flat_map(|it| &it.predicates);
        Ok(Self {
            kind,
            name: name.to_string(),
            params,
            predicates: texts(predicates),
            projections: search.fault.map_or(Ok(search.found), Err),
            packed: packed(attributes)?,
            default,
            variants: made,
            has_copy: knows(BuiltinDerive::Clone, BuiltinDerive::Copy),
            has_ord: knows(BuiltinDerive::PartialOrd, BuiltinDerive::Ord),
        })
    }
}

/// The parameters, and the names of those that are types.
fn params_of<'a>(
    generics: &'a Generics,
    is_active: IsActive,
    misplaced: &mut Option<&'a Attribute>,
) -> (Vec<Param>, Vec<String>) {
    let (mut params, mut types) = (Vec::new(), Vec::new());
    for param in &generics.params {
        let attributes = match param {
            GenericParam::Lifetime(param) => &param.attrs,
            GenericParam::Type(param) => &param.attrs,
            GenericParam::Const(param) => &param.attrs,
        };
        if !is_active(attributes) {
            continue;
        }
        *misplaced = misplaced.or(default_in(attributes));
        params.push(match param {
            GenericParam::Lifetime(param) => Param::Lifetime {
                name: text(&param.lifetime),
                bounds: texts(&param.bounds),
            },
            GenericParam::Type(param) => {
                types.push(param.ident.unraw().to_string());
                Param::Type {
                    name: text(&param.ident),
                    bounds: texts(&param.bounds),
                }
            }
            GenericParam::Const(param) => Param::Const {
                name: text(&param.ident),
                ty: text(&param.ty),
            },
        });
    }
    (params, types)
}

/// A `#[default]` in attributes that are not those of a variant.
fn default_in(attributes: &[Attribute]) -> Option<&Attribute> {
    attributes.iter().find(|it| it.path().is_ident("default"))
}

/// Checks that one variant is the default, in the order in which rustc does.
fn default_variant(variants: &[&syn::Variant]) -> Result<(), DeriveError> {
    let mut marked = variants.iter().filter(|it| default_in(&it.attrs).is_some());
    let refuse = |fault| Err(DeriveError { at: None, fault });
    let Some(variant) = marked.next() else {
        return refuse(DeriveFault::NoDefault);
    };
    if marked.next().is_some() {
        return refuse(DeriveFault::TwoDefaults);
    }
    let fault = |fault| Err(error_at(&variant.ident, fault));
    if !matches!(variant.fields, syn::Fields::Unit) {
        return fault(DeriveFault::DefaultFields);
    }
    let mut attributes = variant.attrs.iter();
    if attributes.any(|it| it.path().is_ident("non_exhaustive")) {
        return fault(DeriveFault::DefaultOpen);
    }
    let marks = variant.attrs.iter();
    let marks: Vec<_> = marks.filter(|it| it.path().is_ident("default")).collect();
    match &marks[..] {
        [mark] if matches!(mark.meta, Meta::Path(_)) => Ok(()),
        [mark] => Err(error_at(mark, DeriveFault::DefaultArguments)),
        _ => fault(DeriveFault::DefaultRepeated),
    }
}

fn packed(attributes: &[Attribute]) -> Result<Option<usize>, DeriveError> {
    for attribute in attributes.iter().filter(|it| it.path().is_ident("repr")) {
        let parts = attribute.parse_args_with(Punctuated::<Meta, T![,]>::parse_terminated);
        let mut parts = parts.map_err(syntax)?.into_iter();
        if parts.any(|part| part.path().is_ident("packed")) {
            return Ok(Some(attribute.path().span().byte_range().start));
        }
    }
    Ok(None)
}
