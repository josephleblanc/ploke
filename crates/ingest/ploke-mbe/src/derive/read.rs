//! From the tokens of an item to what a derive needs of it.

use std::ops::Range;

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;
use syn::ext::IdentExt;
use syn::parse::ParseStream;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Attribute, GenericParam, Meta, Token as T, TypeParamBound, WherePredicate};

use super::search::{Found, Search};
use super::{DeriveItem, DerivePath, ItemKind};
use crate::bridge::{BridgeError, parse_tokens, span_range, token_range, with_both_ends};
use crate::error::{DeriveError, DeriveFault};
use crate::token::{Token, text};

/// The token where the fault is, or `None` if it is the derive itself or the end of the item.
pub(super) type Fault = (Option<Token>, DeriveFault);

/// A generic parameter, without its attributes and its default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Param {
    Lifetime {
        name: Vec<Token>,
        bounds: Vec<Vec<Token>>,
    },
    Type {
        name: Vec<Token>,
        bounds: Vec<Vec<Token>>,
    },
    Const {
        name: Vec<Token>,
        ty: Vec<Token>,
    },
}

impl Param {
    pub fn name(&self) -> &[Token] {
        match self {
            Self::Lifetime { name, .. } | Self::Type { name, .. } | Self::Const { name, .. } => {
                name
            }
        }
    }
}

/// A type such as `T::Item` in a field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Projection {
    /// Those of each `for<..>` around it, needed or not.
    pub lifetimes: Vec<Vec<Token>>,
    pub ty: Vec<Token>,
}

pub(super) fn read(
    tokens: &[Token],
    condition: &(dyn Fn(&str) -> Result<bool, String> + Sync),
) -> Result<Option<DeriveItem>, DeriveError> {
    let reader = Reader { tokens, condition };
    let read = parse_tokens(tokens, |input| {
        let item = input.parse()?;
        Ok(reader.item(&item))
    });
    let read = read.unwrap_or_else(|error| {
        Err(match error {
            BridgeError::Unbalanced { token } => {
                (tokens.get(token).cloned(), DeriveFault::Unbalanced)
            }
            BridgeError::Syntax { token, message } => (
                token.and_then(|token| tokens.get(token).cloned()),
                DeriveFault::Syntax { message },
            ),
        })
    });
    read.map_err(|(at, fault)| DeriveError { at, fault })
}

struct Reader<'t> {
    tokens: &'t [Token],
    condition: &'t (dyn Fn(&str) -> Result<bool, String> + Sync),
}

/// The attributes that apply, with those of each `cfg_attr` that holds.
type Metas = Vec<Meta>;

impl Reader<'_> {
    fn item(&self, item: &syn::Item) -> Result<Option<DeriveItem>, Fault> {
        let (kind, attributes, name, generics) = match item {
            syn::Item::Struct(it) => (ItemKind::Struct, &it.attrs, &it.ident, &it.generics),
            syn::Item::Enum(it) => (ItemKind::Enum, &it.attrs, &it.ident, &it.generics),
            syn::Item::Union(it) => (ItemKind::Union, &it.attrs, &it.ident, &it.generics),
            _ => return Err((self.tokens.first().cloned(), DeriveFault::NotAType)),
        };
        let Some(attributes) = self.active(attributes)? else {
            return Ok(None);
        };
        let mut misplaced = self.default_in(&attributes);
        let mut params = Vec::new();
        let mut type_names = Vec::new();
        for param in &generics.params {
            let Some(attributes) = self.active(param_attributes(param))? else {
                continue;
            };
            misplaced = misplaced.or(self.default_in(&attributes));
            if let GenericParam::Type(param) = param {
                type_names.push(param.ident.unraw().to_string());
            }
            params.push(self.param(param)?);
        }
        let mut variants = Vec::new();
        let mut fields = Vec::new();
        match item {
            syn::Item::Struct(it) => fields.extend(&it.fields),
            syn::Item::Union(it) => fields.extend(&it.fields.named),
            syn::Item::Enum(it) => {
                for variant in &it.variants {
                    if let Some(attributes) = self.active(&variant.attrs)? {
                        variants.push((variant, attributes));
                        fields.extend(&variant.fields);
                    }
                }
            }
            _ => unreachable!("it is one of the three"),
        }
        let mut search = Search::new(&type_names);
        let mut has_fields = false;
        for field in fields {
            let Some(attributes) = self.active(&field.attrs)? else {
                continue;
            };
            has_fields = true;
            misplaced = misplaced.or(self.default_in(&attributes));
            if !type_names.is_empty() {
                search.visit_type(&field.ty);
            }
        }
        let default = match misplaced {
            Some(at) => Err((Some(at), DeriveFault::DefaultPlace)),
            None if kind == ItemKind::Enum => self.default_variant(&variants).map(|()| true),
            None => Ok(false),
        };
        let predicates = generics.where_clause.iter().flat_map(|it| &it.predicates);
        let predicates = predicates.map(|predicate: &WherePredicate| self.copy(predicate));
        Ok(Some(DeriveItem {
            kind,
            name: self.copy(name)?,
            params,
            predicates: predicates.collect::<Result<_, _>>()?,
            projections: self.projections(search)?,
            has_fields,
            packed: self.packed(&attributes)?,
            default,
            lints: self.lints(&attributes)?,
            derives: self.derives(&attributes)?,
        }))
    }

    fn param(&self, param: &GenericParam) -> Result<Param, Fault> {
        Ok(match param {
            GenericParam::Lifetime(param) => Param::Lifetime {
                name: self.copy(&param.lifetime)?,
                bounds: self.copy_all(&param.bounds)?,
            },
            GenericParam::Type(param) => Param::Type {
                name: self.copy(&param.ident)?,
                bounds: self.copy_all::<TypeParamBound>(&param.bounds)?,
            },
            GenericParam::Const(param) => Param::Const {
                name: self.copy(&param.ident)?,
                ty: self.copy(&param.ty)?,
            },
        })
    }

    /// The outer error is one of this crate, and the inner one is for the derives.
    fn projections(&self, search: Search) -> Result<Result<Vec<Projection>, Fault>, Fault> {
        if let Some((range, fault)) = search.fault {
            return Ok(Err((self.first(range), fault)));
        }
        let projection = |Found { lifetimes, ty }| {
            let lifetimes = lifetimes.into_iter().map(|range| self.copy_range(range));
            Ok(Projection {
                lifetimes: lifetimes.collect::<Result<_, _>>()?,
                ty: self.copy_range(ty)?,
            })
        };
        let found: Result<_, Fault> = search.found.into_iter().map(projection).collect();
        found.map(Ok)
    }

    /// Checks that one variant is the default, in the order in which rustc does.
    fn default_variant(&self, variants: &[(&syn::Variant, Metas)]) -> Result<(), Fault> {
        let marks = |metas: &Metas| {
            let marks = metas.iter().filter(|meta| meta.path().is_ident("default"));
            marks.cloned().collect::<Vec<_>>()
        };
        let mut marked = variants
            .iter()
            .filter(|(_, metas)| !marks(metas).is_empty());
        let Some((variant, metas)) = marked.next() else {
            return Err((None, DeriveFault::NoDefault));
        };
        if marked.next().is_some() {
            return Err((None, DeriveFault::TwoDefaults));
        }
        let fault = |fault| Err((self.first_of(&variant.ident), fault));
        if !matches!(variant.fields, syn::Fields::Unit) {
            return fault(DeriveFault::DefaultFields);
        }
        if metas.iter().any(|it| it.path().is_ident("non_exhaustive")) {
            return fault(DeriveFault::DefaultOpen);
        }
        match &marks(metas)[..] {
            [Meta::Path(_)] => Ok(()),
            [meta] => Err((self.first_of(meta), DeriveFault::DefaultArguments)),
            _ => fault(DeriveFault::DefaultRepeated),
        }
    }

    /// Where a `#[default]` is, in attributes that are not those of a variant.
    fn default_in(&self, attributes: &Metas) -> Option<Token> {
        let mark = attributes.iter().find(|it| it.path().is_ident("default"))?;
        self.first_of(mark)
    }

    /// The first `repr` with `packed`.
    fn packed(&self, attributes: &Metas) -> Result<Option<Token>, Fault> {
        for meta in attributes.iter().filter(|it| it.path().is_ident("repr")) {
            let list = meta.require_list().map_err(|it| self.syntax(&it))?;
            let parts = list.parse_args_with(Punctuated::<Meta, T![,]>::parse_terminated);
            let parts = parts.map_err(|it| self.syntax(&it))?;
            if parts.iter().any(|part| part.path().is_ident("packed")) {
                return Ok(self.first_of(meta));
            }
        }
        Ok(None)
    }

    fn lints(&self, attributes: &Metas) -> Result<Vec<Vec<Token>>, Fault> {
        const COPIED: [&str; 6] = ["allow", "warn", "deny", "forbid", "stable", "unstable"];
        let is_copied = |meta: &&Meta| COPIED.iter().any(|name| meta.path().is_ident(name));
        let copied = attributes.iter().filter(is_copied);
        copied.map(|meta| self.copy(meta)).collect()
    }

    fn derives(&self, attributes: &Metas) -> Result<Vec<DerivePath>, Fault> {
        let mut derives = Vec::new();
        let lists = attributes
            .iter()
            .filter_map(|meta| Some((meta, is_const_derive(meta.path())?)));
        for (list, (meta, is_const)) in lists.enumerate() {
            let Meta::List(content) = meta else {
                return Err((self.first_of(meta), DeriveFault::NoList));
            };
            let entries = |input: ParseStream| {
                Punctuated::<Entry, T![,]>::parse_terminated_with(input, |input| {
                    Ok(match input.peek(syn::Lit) {
                        true => Entry::Literal(input.parse()?),
                        false => Entry::Meta(Box::new(input.parse()?)),
                    })
                })
            };
            let entries = content.parse_args_with(entries);
            for entry in entries.map_err(|it| self.syntax(&it))? {
                let path = match entry {
                    Entry::Meta(meta) => match *meta {
                        Meta::Path(path) => path,
                        meta => return Err((self.first_of(&meta), DeriveFault::Arguments)),
                    },
                    Entry::Literal(literal) => {
                        return Err((self.first_of(&literal), DeriveFault::NoPath));
                    }
                };
                derives.push(DerivePath {
                    tokens: self.copy(&path)?,
                    list,
                    is_const,
                });
            }
        }
        Ok(derives)
    }

    /// `None` if a `cfg` among them is false.
    fn active(&self, attributes: &[Attribute]) -> Result<Option<Metas>, Fault> {
        let mut active = Vec::new();
        for attribute in attributes {
            if !self.add_active(attribute.meta.clone(), &mut active)? {
                return Ok(None);
            }
        }
        Ok(Some(active))
    }

    /// Adds an attribute, or what a `cfg_attr` stands for. Returns whether the part that has it stays.
    fn add_active(&self, meta: Meta, active: &mut Metas) -> Result<bool, Fault> {
        if meta.path().is_ident("cfg") {
            let list = meta.require_list().map_err(|it| self.syntax(&it))?;
            return self.holds(&list.tokens, list);
        }
        if !meta.path().is_ident("cfg_attr") {
            active.push(meta);
            return Ok(true);
        }
        let list = meta.require_list().map_err(|it| self.syntax(&it))?;
        let parts = list.parse_args_with(|input: ParseStream| {
            let mut condition = Vec::new();
            while !input.is_empty() && !input.peek(T![,]) {
                condition.push(input.parse::<TokenTree>()?);
            }
            if !input.is_empty() {
                input.parse::<T![,]>()?;
            }
            let metas = Punctuated::<Meta, T![,]>::parse_terminated(input)?;
            Ok((condition.into_iter().collect::<TokenStream>(), metas))
        });
        let (condition, metas) = parts.map_err(|it| self.syntax(&it))?;
        if self.holds(&condition, list)? {
            for meta in metas {
                if !self.add_active(meta, active)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    fn holds(&self, condition: &TokenStream, list: &syn::MetaList) -> Result<bool, Fault> {
        let place = || self.first_of(list);
        let range = token_range(condition).ok_or_else(|| {
            let message = "it is empty".to_owned();
            (place(), DeriveFault::Condition { message })
        })?;
        let holds = (self.condition)(&text(&self.tokens[range]));
        holds.map_err(|message| (place(), DeriveFault::Condition { message }))
    }

    fn syntax(&self, error: &syn::Error) -> Fault {
        let message = error.to_string();
        let at = self.first(span_range(error.span()));
        (at, DeriveFault::Syntax { message })
    }

    fn first(&self, range: Option<Range<usize>>) -> Option<Token> {
        self.tokens.get(range?.start).cloned()
    }

    fn first_of(&self, part: &impl ToTokens) -> Option<Token> {
        self.first(token_range(part))
    }

    fn copy(&self, part: &impl ToTokens) -> Result<Vec<Token>, Fault> {
        self.copy_range(token_range(part))
    }

    fn copy_all<'p, P: ToTokens + 'p>(
        &self,
        parts: impl IntoIterator<Item = &'p P>,
    ) -> Result<Vec<Vec<Token>>, Fault> {
        parts.into_iter().map(|part| self.copy(part)).collect()
    }

    fn copy_range(&self, range: Option<Range<usize>>) -> Result<Vec<Token>, Fault> {
        let copied = range.and_then(|range| with_both_ends(range, self.tokens));
        Ok(copied.ok_or((None, DeriveFault::NoPlace))?.to_vec())
    }
}

enum Entry {
    Meta(Box<Meta>),
    Literal(syn::Lit),
}

fn param_attributes(param: &GenericParam) -> &[Attribute] {
    match param {
        GenericParam::Lifetime(param) => &param.attrs,
        GenericParam::Type(param) => &param.attrs,
        GenericParam::Const(param) => &param.attrs,
    }
}

/// Whether an attribute is a `derive_const` and not a `derive`. `None` if it is neither.
///
/// Both can also be named by their path in a prelude. Any other path is the macro of a package.
fn is_const_derive(path: &syn::Path) -> Option<bool> {
    let names: Vec<_> = path
        .segments
        .iter()
        .map(|it| it.ident.to_string())
        .collect();
    let name = match &names[..] {
        [name] => name,
        [root, prelude, _, name] if ["core", "std"].contains(&&**root) && prelude == "prelude" => {
            name
        }
        _ => return None,
    };
    match name.as_str() {
        "derive" => Some(false),
        "derive_const" => Some(true),
        _ => None,
    }
}
