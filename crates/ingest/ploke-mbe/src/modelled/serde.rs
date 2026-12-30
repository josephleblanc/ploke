//! `Serialize` and `Deserialize`, after `ser.rs`, `de.rs`, `bound.rs` and `internals/attr.rs` of `serde_derive`.

use std::collections::BTreeSet;

use quote::ToTokens;
use syn::meta::ParseNestedMeta;
use syn::punctuated::Punctuated;
use syn::{Attribute, Lifetime, Token as T, Type};

use super::{Generics, arguments, fields_of, in_option, text, unknown};
use crate::derive::DeriveError;
use crate::derive::read::syntax;

const CONTAINER: [&str; 18] = [
    "bound",
    "content",
    "crate",
    "default",
    "deny_unknown_fields",
    "expecting",
    "field_identifier",
    "from",
    "into",
    "remote",
    "rename",
    "rename_all",
    "rename_all_fields",
    "tag",
    "transparent",
    "try_from",
    "untagged",
    "variant_identifier",
];
const VARIANT: [&str; 13] = [
    "alias",
    "borrow",
    "bound",
    "deserialize_with",
    "other",
    "rename",
    "rename_all",
    "serialize_with",
    "skip",
    "skip_deserializing",
    "skip_serializing",
    "untagged",
    "with",
];
const FIELD: [&str; 14] = [
    "alias",
    "borrow",
    "bound",
    "default",
    "deserialize_with",
    "flatten",
    "getter",
    "rename",
    "serialize_with",
    "skip",
    "skip_deserializing",
    "skip_serializing",
    "skip_serializing_if",
    "with",
];

/// Predicates that take the place of those that would be made.
type Bound = Option<Vec<String>>;

#[derive(Default)]
enum Preset {
    #[default]
    None,
    /// `default`
    Trait,
    /// `default = "path"`
    Path,
}

/// What the `#[serde(..)]` on an item, a variant or a field say about the header of an impl.
#[derive(Default)]
struct Serde {
    bound: Direction<Bound>,
    /// The impl does not read or write this, or a function does it.
    is_left_out: Direction<bool>,
    skips_reading: bool,
    default: Preset,
    /// `borrow = "'a + 'b"`, or all lifetimes.
    borrow: Option<Option<BTreeSet<Lifetime>>>,
    remote: Option<String>,
    package: Option<String>,
}

#[derive(Default)]
struct Direction<T> {
    ser: T,
    de: T,
}

impl<T> Direction<T> {
    fn get(&self, is_ser: bool) -> &T {
        if is_ser { &self.ser } else { &self.de }
    }
}

/// The text of a value. It stands in a string, except in new versions.
fn value(meta: &ParseNestedMeta) -> syn::Result<String> {
    let value: syn::Expr = meta.value()?.parse()?;
    Ok(match &value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(value),
            ..
        }) => value.value(),
        value => text(value),
    })
}

fn predicates(value: &str) -> syn::Result<Vec<String>> {
    let clause: syn::WhereClause = syn::parse_str(&format!("where {value}"))?;
    Ok(clause.predicates.iter().map(text).collect())
}

fn lifetimes(value: &str) -> syn::Result<BTreeSet<Lifetime>> {
    use syn::parse::Parser as _;
    let list = Punctuated::<Lifetime, T![+]>::parse_terminated.parse_str(value)?;
    Ok(list.into_iter().collect())
}

impl Serde {
    fn read(attributes: &[Attribute], known: &[&str]) -> Result<Self, DeriveError> {
        let mut read = Self::default();
        for attribute in attributes.iter().filter(|it| it.path().is_ident("serde")) {
            let mut stranger = None;
            let parsed = attribute.parse_nested_meta(|meta| {
                let name = meta.path.to_token_stream().to_string();
                if !known.contains(&name.as_str()) {
                    stranger.get_or_insert_with(|| unknown(&meta.path));
                }
                read.take(&name, &meta)
            });
            if let Some(stranger) = stranger {
                return Err(stranger);
            }
            parsed.map_err(syntax)?;
        }
        Ok(read)
    }

    fn take(&mut self, name: &str, meta: &ParseNestedMeta) -> syn::Result<()> {
        let has_value = meta.input.peek(T![=]);
        match name {
            "bound" if has_value => {
                let bound = predicates(&value(meta)?)?;
                self.bound.ser = Some(bound.clone());
                self.bound.de = Some(bound);
            }
            "bound" => meta.parse_nested_meta(|meta| {
                let bound = Some(predicates(&value(&meta)?)?);
                match meta.path.is_ident("serialize") {
                    true => self.bound.ser = bound,
                    false if meta.path.is_ident("deserialize") => self.bound.de = bound,
                    false => return Err(meta.error("no direction")),
                }
                Ok(())
            })?,
            "skip" => {
                self.is_left_out.ser = true;
                self.is_left_out.de = true;
                self.skips_reading = true;
            }
            "skip_serializing" => self.is_left_out.ser = true,
            "skip_deserializing" => {
                self.is_left_out.de = true;
                self.skips_reading = true;
            }
            "with" => {
                value(meta)?;
                self.is_left_out.ser = true;
                self.is_left_out.de = true;
            }
            "serialize_with" => {
                value(meta)?;
                self.is_left_out.ser = true;
            }
            "deserialize_with" => {
                value(meta)?;
                self.is_left_out.de = true;
            }
            "default" if has_value => {
                value(meta)?;
                self.default = Preset::Path;
            }
            "default" => self.default = Preset::Trait,
            "borrow" if has_value => self.borrow = Some(Some(lifetimes(&value(meta)?)?)),
            "borrow" => self.borrow = Some(None),
            "remote" => self.remote = Some(value(meta)?),
            "crate" => self.package = Some(value(meta)?),
            // Says something about the bodies only.
            _ if has_value => {
                value(meta)?;
            }
            _ if meta.input.peek(syn::token::Paren) => {
                let content;
                syn::parenthesized!(content in meta.input);
                content.parse::<proc_macro2::TokenStream>()?;
            }
            _ => {}
        }
        Ok(())
    }
}

/// Finds the type parameters in fields.
struct Search<'a> {
    params: &'a [syn::Ident],
    /// By their place in `params`.
    used: BTreeSet<usize>,
    /// Fields of a type such as `T::Out`.
    projections: Vec<String>,
}

impl<'a> Search<'a> {
    fn new(params: &'a [syn::Ident]) -> Self {
        Self {
            params,
            used: BTreeSet::new(),
            projections: Vec::new(),
        }
    }

    fn place_of(&self, name: &syn::Ident) -> Option<usize> {
        self.params.iter().position(|param| param == name)
    }

    fn field(&mut self, ty: &Type) {
        if let Type::Path(path) = ty
            && let Some(first) = path.path.segments.first()
            && path.path.segments.len() > 1
            && self.place_of(&first.ident).is_some()
        {
            self.projections.push(text(path));
        }
        self.ty(ty);
    }

    fn ty(&mut self, ty: &Type) {
        match ty {
            Type::Array(ty) => self.ty(&ty.elem),
            Type::Group(ty) => self.ty(&ty.elem),
            Type::Paren(ty) => self.ty(&ty.elem),
            Type::Ptr(ty) => self.ty(&ty.elem),
            Type::Reference(ty) => self.ty(&ty.elem),
            Type::Slice(ty) => self.ty(&ty.elem),
            Type::Tuple(ty) => ty.elems.iter().for_each(|ty| self.ty(ty)),
            Type::BareFn(ty) => {
                ty.inputs.iter().for_each(|input| self.ty(&input.ty));
                self.output(&ty.output);
            }
            Type::ImplTrait(ty) => self.bounds(&ty.bounds),
            Type::TraitObject(ty) => self.bounds(&ty.bounds),
            Type::Path(ty) => {
                if let Some(own) = &ty.qself {
                    self.ty(&own.ty);
                }
                self.path(&ty.path);
            }
            _ => {}
        }
    }

    fn output(&mut self, output: &syn::ReturnType) {
        if let syn::ReturnType::Type(_, ty) = output {
            self.ty(ty);
        }
    }

    fn bounds(&mut self, bounds: &Punctuated<syn::TypeParamBound, T![+]>) {
        for bound in bounds {
            if let syn::TypeParamBound::Trait(bound) = bound {
                self.path(&bound.path);
            }
        }
    }

    fn path(&mut self, path: &syn::Path) {
        // It has both traits, whatever its parameter has.
        if path
            .segments
            .last()
            .is_some_and(|last| last.ident == "PhantomData")
        {
            return;
        }
        if path.is_ident("Self") {
            self.used.extend(0..self.params.len());
        }
        if path.leading_colon.is_none() && path.segments.len() == 1 {
            self.used.extend(self.place_of(&path.segments[0].ident));
        }
        for segment in &path.segments {
            match &segment.arguments {
                syn::PathArguments::None => {}
                syn::PathArguments::AngleBracketed(arguments) => {
                    for argument in &arguments.args {
                        match argument {
                            syn::GenericArgument::Type(ty) => self.ty(ty),
                            syn::GenericArgument::AssocType(argument) => self.ty(&argument.ty),
                            _ => {}
                        }
                    }
                }
                syn::PathArguments::Parenthesized(arguments) => {
                    arguments.inputs.iter().for_each(|ty| self.ty(ty));
                    self.output(&arguments.output);
                }
            }
        }
    }

    fn predicates(self, bound: &str) -> Vec<String> {
        let params = self
            .used
            .iter()
            .map(|place| self.params[*place].to_string());
        let all = params.chain(self.projections);
        all.map(|ty| format!("{ty}: {bound}")).collect()
    }
}

fn is_borrowed(ty: &Type) -> bool {
    let Type::Reference(ty) = ty else {
        return false;
    };
    match &*ty.elem {
        Type::Path(ty) => ty.qself.is_none() && ty.path.is_ident("str"),
        Type::Slice(ty) => matches!(&*ty.elem, Type::Path(ty) if ty.path.is_ident("u8")),
        _ => false,
    }
}

fn lifetimes_in(ty: &Type, found: &mut BTreeSet<Lifetime>) {
    match ty {
        Type::Array(ty) => lifetimes_in(&ty.elem, found),
        Type::Group(ty) => lifetimes_in(&ty.elem, found),
        Type::Paren(ty) => lifetimes_in(&ty.elem, found),
        Type::Ptr(ty) => lifetimes_in(&ty.elem, found),
        Type::Slice(ty) => lifetimes_in(&ty.elem, found),
        Type::Reference(ty) => {
            found.extend(ty.lifetime.iter().cloned());
            lifetimes_in(&ty.elem, found);
        }
        Type::Tuple(ty) => ty.elems.iter().for_each(|ty| lifetimes_in(ty, found)),
        Type::Path(ty) => {
            if let Some(own) = &ty.qself {
                lifetimes_in(&own.ty, found);
            }
            for argument in ty.path.segments.iter().filter_map(arguments).flatten() {
                match argument {
                    syn::GenericArgument::Lifetime(lifetime) => {
                        found.insert(lifetime.clone());
                    }
                    syn::GenericArgument::Type(ty) => lifetimes_in(ty, found),
                    syn::GenericArgument::AssocType(argument) => lifetimes_in(&argument.ty, found),
                    _ => {}
                }
            }
        }
        Type::Macro(ty) => {
            let mut tokens = ty.mac.tokens.clone().into_iter().peekable();
            lifetimes_in_tokens(&mut tokens, found);
        }
        _ => {}
    }
}

fn lifetimes_in_tokens(
    tokens: &mut dyn Iterator<Item = proc_macro2::TokenTree>,
    found: &mut BTreeSet<Lifetime>,
) {
    use proc_macro2::TokenTree;
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Punct(mark) if mark.as_char() == '\'' => {
                if let Some(TokenTree::Ident(name)) = tokens.next() {
                    found.insert(Lifetime::new(&format!("'{name}"), name.span()));
                }
            }
            TokenTree::Group(group) => {
                lifetimes_in_tokens(&mut group.stream().into_iter(), found);
            }
            _ => {}
        }
    }
}

/// An item with all that its attributes say.
struct Container<'a> {
    item: &'a syn::DeriveInput,
    serde: Serde,
    fields: Vec<Field<'a>>,
    variants: Vec<Serde>,
    generics: Generics,
}

struct Field<'a> {
    ty: &'a Type,
    serde: Serde,
    /// Its place in `variants`.
    variant: Option<usize>,
}

impl<'a> Container<'a> {
    fn read(item: &'a syn::DeriveInput) -> Result<Self, DeriveError> {
        let (mut fields, mut variants) = (Vec::new(), Vec::new());
        for (variant, parts) in fields_of(&item.data)? {
            if let Some(variant) = variant {
                variants.push(Serde::read(&variant.attrs, &VARIANT)?);
            }
            for field in parts {
                fields.push(Field {
                    ty: &field.ty,
                    serde: Serde::read(&field.attrs, &FIELD)?,
                    variant: variants.len().checked_sub(1),
                });
            }
        }
        Ok(Self {
            serde: Serde::read(&item.attrs, &CONTAINER)?,
            generics: Generics::new(&item.generics),
            item,
            fields,
            variants,
        })
    }

    /// The path of the package in this file.
    fn package(&self) -> &str {
        self.serde.package.as_deref().unwrap_or("::serde")
    }

    fn bounded(&self, bound: &str, is_wanted: impl Fn(&Field) -> bool) -> Vec<String> {
        let mut search = Search::new(&self.generics.types);
        for field in self.fields.iter().filter(|field| is_wanted(field)) {
            search.field(field.ty);
        }
        search.predicates(bound)
    }

    /// The predicates of the impl. `made`: the trait, and what else follows from the fields.
    fn predicates(
        &self,
        is_ser: bool,
        made: &str,
        before: Vec<String>,
        after: Vec<String>,
    ) -> Vec<String> {
        let mut all = self.generics.predicates.clone();
        let parts = self.fields.iter().map(|field| &field.serde);
        for part in parts.chain(&self.variants) {
            all.extend(part.bound.get(is_ser).iter().flatten().cloned());
        }
        if let Some(own) = self.serde.bound.get(is_ser) {
            all.extend(own.iter().cloned());
            return all;
        }
        let is_done =
            |serde: &Serde| *serde.is_left_out.get(is_ser) || serde.bound.get(is_ser).is_some();
        all.extend(before);
        all.extend(self.bounded(made, |field| {
            let variant = field.variant.map(|place| &self.variants[place]);
            !is_done(&field.serde) && !variant.is_some_and(is_done)
        }));
        all.extend(after);
        all
    }

    /// The type that the impl of a `remote` stands for.
    fn remote(&self) -> Option<String> {
        let remote = self.serde.remote.as_deref()?;
        let remote = match remote.trim() {
            "Self" => self.item.ident.to_string(),
            path => path.to_string(),
        };
        Some(format!("{remote}{}", self.generics.names))
    }

    /// `None`: a field borrows from what lives forever.
    fn borrowed(&self) -> Option<BTreeSet<Lifetime>> {
        let mut all = BTreeSet::new();
        for field in self.fields.iter().filter(|it| !it.serde.skips_reading) {
            let variant = field
                .variant
                .and_then(|place| self.variants[place].borrow.as_ref());
            match field.serde.borrow.as_ref().or(variant) {
                Some(Some(named)) => all.extend(named.iter().cloned()),
                Some(None) => lifetimes_in(field.ty, &mut all),
                None if is_borrowed(field.ty) || in_option(field.ty).is_some_and(is_borrowed) => {
                    lifetimes_in(field.ty, &mut all);
                }
                None => {}
            }
        }
        let has_static = all.iter().any(|lifetime| lifetime.ident == "static");
        (!has_static).then_some(all)
    }
}

const MARK: &str = "#[automatically_derived]";
const BODY: &str = "{ /* by serde_derive */ }";

/// `is_marked`: also the impl for `#[serde(remote)]`.
pub(super) fn serialize(item: &syn::DeriveInput, is_marked: bool) -> Result<String, DeriveError> {
    let container = Container::read(item)?;
    let (package, generics) = (container.package(), &container.generics);
    let made = format!("{package}::Serialize");
    let predicates = container.predicates(true, &made, Vec::new(), Vec::new());
    let rest = format!(
        "-> ::core::result::Result<__S::Ok, __S::Error> where __S: {package}::Serializer {BODY}"
    );
    Ok(match container.remote() {
        Some(remote) => {
            let mark = if is_marked { MARK } else { "" };
            let (header, vis) = (
                generics.header("", &item.ident, &predicates),
                text(&item.vis),
            );
            format!(
                "{mark} {header} {{ {vis} fn serialize<__S>(__self: &{remote}, __serializer: __S) {rest} }}"
            )
        }
        None => {
            let header = generics.header(&format!("{made} for "), &item.ident, &predicates);
            format!("{MARK} {header} {{ fn serialize<__S>(&self, __serializer: __S) {rest} }}")
        }
    })
}

pub(super) fn deserialize(item: &syn::DeriveInput, is_marked: bool) -> Result<String, DeriveError> {
    let mut container = Container::read(item)?;
    let borrowed = container.borrowed();
    let lifetime = if borrowed.is_some() { "'de" } else { "'static" };
    let package = container.package().to_string();
    let made = format!("{package}::Deserialize<{lifetime}>");
    let preset = "::core::default::Default";
    let before = match container.serde.default {
        Preset::Trait => vec![format!(
            "{}{}: {preset}",
            item.ident, container.generics.names
        )],
        Preset::None | Preset::Path => Vec::new(),
    };
    let has_preset = !matches!(container.serde.default, Preset::None);
    let after = container.bounded(preset, |field| match field.serde.default {
        Preset::Trait => true,
        Preset::Path => false,
        Preset::None => field.serde.skips_reading && !has_preset,
    });
    let predicates = container.predicates(false, &made, before, after);
    if let Some(borrowed) = borrowed {
        let outlived: Vec<_> = borrowed.iter().map(text).collect();
        let param = match outlived.is_empty() {
            true => "'de".to_string(),
            false => format!("'de: {}", outlived.join(" + ")),
        };
        container.generics.params.insert(0, param);
    }
    let generics = &container.generics;
    let rest = format!("where __D: {package}::Deserializer<{lifetime}> {BODY}");
    let method = |vis: &str, made: &str| {
        format!(
            "{vis} fn deserialize<__D>(__deserializer: __D) -> ::core::result::Result<{made}, __D::Error> {rest}"
        )
    };
    Ok(match container.remote() {
        Some(remote) => {
            let mark = if is_marked { MARK } else { "" };
            let header = generics.header("", &item.ident, &predicates);
            format!(
                "{mark} {header} {{ {} }}",
                method(&text(&item.vis), &remote)
            )
        }
        None => {
            let header = generics.header(&format!("{made} for "), &item.ident, &predicates);
            format!("{MARK} {header} {{ {} }}", method("", "Self"))
        }
    })
}
