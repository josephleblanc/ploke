//! Derives of packages that ploke knows by their rules, since it never runs a procedural macro: those of `serde_derive`
//! and `thiserror-impl`, and three of ploke itself. Each gives the header of the impls that the macro makes, and the methods without their
//! bodies.
//!
//! An attribute that the rules do not know is an error: a newer version may have given it a meaning.
//!
//! `serde_derive` puts its impl into `const _: () = { .. }` with an alias of the package. Here it stands beside the
//! item and says `::serde`. The names that the packages only pass on (`_serde::__private::Default`) are those of `core`.

mod error;
mod own;
mod serde;

use std::ops::RangeInclusive;

use quote::ToTokens;
use syn::Token as T;
use syn::punctuated::Punctuated;

use crate::derive::read::{IsActive, error_at, syntax};
use crate::derive::{DeriveError, DeriveInput};
use crate::error::DeriveFault;

/// How a derive starts the paths that it writes itself, where the text of this crate has `::name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathsOfDerive {
    /// `$crate`, or a name for the crate that no module and no other `extern crate` can change.
    Crate,
    /// `::name` of an edition after 2015.
    Packages,
}

/// A derive whose rules are known, by the package that has the macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelledDerive {
    Serialize,
    Deserialize,
    /// `Error` of `thiserror-impl` 1.
    ErrorOne,
    /// `Error` of `thiserror-impl` 2.
    ErrorTwo,
    /// Of `derive_test_helpers`.
    ExpectedData,
    /// `GenerateNodeInfo` of `syn_parser_macros`.
    NodeInfo,
    /// Of `ploke-db-derive`.
    CozoRow,
}

/// A package of a workspace with a modelled derive. Its version says nothing of what it makes, so the rules count for one text
/// of it only.
#[derive(Debug)]
pub struct Source {
    /// With its version.
    pub package: &'static str,
    pub derive: ModelledDerive,
    /// The name in `#[proc_macro_derive(name)]`.
    pub name: &'static str,
    /// In hex. What is counted says `Packages::source_hash` in `syn_parser`.
    hash: &'static str,
}

impl Source {
    pub fn hash(&self) -> &'static str {
        self.hash
    }
}

/// Versions of a package that were seen to make the same impls as the rules, for all types in `tests/rustc`.
#[derive(Debug)]
pub struct Compared {
    pub package: &'static str,
    /// The version without its last number.
    pub start: &'static str,
    pub patches: RangeInclusive<u32>,
}

const fn compared(
    package: &'static str,
    start: &'static str,
    patches: RangeInclusive<u32>,
) -> Compared {
    Compared {
        package,
        start,
        patches,
    }
}

impl ModelledDerive {
    /// What another version makes is not known, so it has no rules. `tests/rustc/versions.txt` has the results.
    pub const COMPARED: &[Compared] = &[
        compared("serde_derive", "1.0", 177..=228),
        compared("serde_derive", "1.0", 230..=230),
        compared("thiserror-impl", "1.0", 49..=69),
        compared("thiserror-impl", "2.0", 1..=27),
    ];

    /// The own derives with the source that was compared. After a change there, all that the macro could make in a package is open.
    /// A new hash needs a look at the whole source, since the test takes only the ways that `tests/rustc/own.rs` takes: the
    /// rules have to follow it, it has to read nothing outside of its folder, and its package must have no features.
    pub const SOURCES: &[Source] = &[
        Source {
            package: "derive_test_helpers 0.1.0",
            derive: Self::ExpectedData,
            name: "ExpectedData",
            hash: "00ea019758e208a950b46446e62fca4593d09e1a6b34f3c52f1a87c998d32d9a",
        },
        Source {
            package: "syn_parser_macros 0.1.0",
            derive: Self::NodeInfo,
            name: "GenerateNodeInfo",
            hash: "b8e6d8913b763f1ff26484db2913929616dca62c230e693c87c9658105a14f4a",
        },
        Source {
            package: "ploke-db-derive 0.1.0",
            derive: Self::CozoRow,
            name: "CozoRow",
            hash: "d7e0425340414fec3b74680ed0b05482cff18f094ab510e3cd7992febd89084b",
        },
    ];

    /// The parameters that the impls and their methods have beside those of the item: of `serde_derive`, then
    /// one of `thiserror-impl` and one of `CozoRow`.
    pub(crate) const PARAMS: [&str; 5] = ["'de", "__D", "__S", "'_request", "'_row"];

    /// `package`: name and version, such as `serde_derive 1.0.228`. `name`: the one in `#[proc_macro_derive(name)]`.
    ///
    /// The caller has to know that it is the source that was compared.
    pub fn find(package: &str, name: &str) -> Option<Self> {
        let mut own = Self::SOURCES.iter();
        if let Some(own) = own.find(|own| own.package == package && own.name == name) {
            return Some(own.derive);
        }
        let (package, version) = package.split_once(' ')?;
        // One that is not a number, such as in `1.0.230-rc.1`, was not compared.
        let (start, patch) = version.rsplit_once('.')?;
        let patch = patch.parse().ok()?;
        let mut compared = Self::COMPARED.iter();
        let is_known = compared.any(|known| {
            known.package == package && known.start == start && known.patches.contains(&patch)
        });
        let derive = match (package, start, name) {
            ("serde_derive", _, "Serialize") => Self::Serialize,
            ("serde_derive", _, "Deserialize") => Self::Deserialize,
            ("thiserror-impl", "1.0", "Error") => Self::ErrorOne,
            ("thiserror-impl", "2.0", "Error") => Self::ErrorTwo,
            _ => return None,
        };
        is_known.then_some(derive)
    }

    /// The trait that it implements.
    pub fn implements(self) -> &'static str {
        match self {
            Self::Serialize => "::serde::Serialize",
            Self::Deserialize => "::serde::Deserialize",
            Self::ErrorOne | Self::ErrorTwo => "::std::error::Error",
            Self::ExpectedData => "crate::parser::nodes::expected::HasExpected",
            // It makes an impl without a trait.
            Self::NodeInfo => "GenerateNodeInfo",
            Self::CozoRow => "::core::convert::TryFrom<::ploke_db::QueryResult>",
        }
    }

    /// What its own paths with `::` in front mean.
    pub fn paths(self) -> PathsOfDerive {
        match self {
            // `extern crate serde as _serde;`, and all others from there
            Self::Serialize | Self::Deserialize => PathsOfDerive::Crate,
            Self::ErrorOne
            | Self::ErrorTwo
            | Self::ExpectedData
            | Self::NodeInfo
            | Self::CozoRow => PathsOfDerive::Packages,
        }
    }

    /// The names in a `#[derive(..)]` that it writes. What they mean is asked at the item, and the rules take them to be those of
    /// the standard library.
    pub fn writes(self) -> &'static [&'static str] {
        match self {
            Self::Serialize | Self::Deserialize | Self::ErrorOne | Self::ErrorTwo => &[],
            Self::CozoRow => &[],
            Self::ExpectedData | Self::NodeInfo => &["Debug", "Clone", "PartialEq"],
        }
    }

    /// The same for an own derive with this name.
    pub fn writes_by(name: &str) -> &'static [&'static str] {
        let mut own = Self::SOURCES.iter();
        own.find(|own| own.name == name)
            .map_or(&[], |own| own.derive.writes())
    }

    /// Whether it makes nothing but impls of traits for the item that it is on.
    pub fn is_for_item(self) -> bool {
        match self {
            Self::Serialize | Self::Deserialize | Self::ErrorOne | Self::ErrorTwo => true,
            // Another type, an impl without a trait, and one for `Vec<Item>`
            Self::ExpectedData | Self::NodeInfo | Self::CozoRow => false,
        }
    }

    /// The impls for an item, from its text by [`Self::text_of`].
    pub fn expand(self, item: &str) -> Result<String, DeriveFault> {
        // The places are those in this text, which nobody else has.
        self.made(item).map_err(|error| error.fault)
    }

    fn made(self, item: &str) -> Result<String, DeriveError> {
        let item = syn::parse_str(item).map_err(syntax)?;
        match self {
            Self::Serialize => serde::serialize(&item),
            Self::Deserialize => serde::deserialize(&item),
            Self::ErrorOne => error::expand(&item, true),
            Self::ErrorTwo => error::expand(&item, false),
            Self::ExpectedData => own::expected_data(&item),
            Self::NodeInfo => own::node_info(&item),
            Self::CozoRow => own::cozo_row(&item),
        }
    }

    /// An item without its comments and without what a `cfg` excludes. `is_active`: see [`crate::DeriveItem::read`].
    pub fn text_of(input: DeriveInput, is_active: IsActive) -> String {
        let clean = |attributes: &mut Vec<syn::Attribute>| {
            attributes.retain(|it| !it.path().is_ident("doc"));
        };
        let clean_fields = |fields: &mut syn::Fields| {
            let (syn::Fields::Named(syn::FieldsNamed { named: list, .. })
            | syn::Fields::Unnamed(syn::FieldsUnnamed { unnamed: list, .. })) = fields
            else {
                return;
            };
            *list = std::mem::take(list)
                .into_iter()
                .filter(|field| is_active(&field.attrs))
                .collect();
            list.iter_mut().for_each(|field| clean(&mut field.attrs));
        };
        let clean_generics = |generics: &mut syn::Generics| {
            generics.params = std::mem::take(&mut generics.params)
                .into_iter()
                .filter(|param| match param {
                    syn::GenericParam::Lifetime(param) => is_active(&param.attrs),
                    syn::GenericParam::Type(param) => is_active(&param.attrs),
                    syn::GenericParam::Const(param) => is_active(&param.attrs),
                })
                .collect();
        };
        match input {
            DeriveInput::Struct(item) => {
                let mut item = item.clone();
                clean(&mut item.attrs);
                clean_generics(&mut item.generics);
                clean_fields(&mut item.fields);
                text(&item)
            }
            DeriveInput::Enum(item) => {
                let mut item = item.clone();
                clean(&mut item.attrs);
                clean_generics(&mut item.generics);
                item.variants = std::mem::take(&mut item.variants)
                    .into_iter()
                    .filter(|variant| is_active(&variant.attrs))
                    .collect();
                for variant in &mut item.variants {
                    clean(&mut variant.attrs);
                    clean_fields(&mut variant.fields);
                }
                text(&item)
            }
            // No modelled derive takes it.
            DeriveInput::Union(item) => text(item),
        }
    }
}

fn text(part: &impl ToTokens) -> String {
    part.to_token_stream().to_string()
}

fn unknown(attribute: &impl ToTokens) -> DeriveError {
    let name = text(attribute);
    error_at(attribute, DeriveFault::Attribute { name })
}

/// The generics of an item, as an impl for it has them.
struct Generics {
    /// Without defaults: `'a`, `T: Send`.
    params: Vec<String>,
    /// `<'a, T>`, or nothing.
    names: String,
    predicates: Vec<String>,
    types: Vec<syn::Ident>,
}

impl Generics {
    fn new(generics: &syn::Generics) -> Self {
        let mut generics = generics.clone();
        for param in &mut generics.params {
            match param {
                syn::GenericParam::Lifetime(param) => param.attrs.clear(),
                syn::GenericParam::Type(param) => {
                    param.attrs.clear();
                    param.eq_token = None;
                    param.default = None;
                }
                syn::GenericParam::Const(param) => {
                    param.attrs.clear();
                    param.eq_token = None;
                    param.default = None;
                }
            }
        }
        let predicates = generics.where_clause.iter().flat_map(|it| &it.predicates);
        Self {
            predicates: predicates.map(text).collect(),
            params: generics.params.iter().map(text).collect(),
            names: text(&generics.split_for_impl().1),
            types: generics.type_params().map(|it| it.ident.clone()).collect(),
        }
    }

    /// `trait_name`: with ` for `, if there is one.
    fn header(&self, trait_name: &str, item: &syn::Ident, predicates: &[String]) -> String {
        let params = match self.params.is_empty() {
            true => String::new(),
            false => format!("<{}>", self.params.join(", ")),
        };
        let predicates = match predicates.is_empty() {
            true => String::new(),
            false => format!(" where {}", predicates.join(", ")),
        };
        format!("impl{params} {trait_name}{item}{}{predicates}", self.names)
    }
}

/// The fields of a struct, or those of each variant.
fn fields_of(data: &syn::Data) -> Result<Vec<(Option<&syn::Variant>, &syn::Fields)>, DeriveError> {
    match data {
        syn::Data::Struct(data) => Ok(vec![(None, &data.fields)]),
        syn::Data::Enum(data) => {
            let variants = data.variants.iter();
            Ok(variants
                .map(|variant| (Some(variant), &variant.fields))
                .collect())
        }
        syn::Data::Union(_) => Err(DeriveError {
            at: None,
            fault: DeriveFault::Union,
        }),
    }
}

/// The arguments in `<..>` of a segment.
fn arguments(segment: &syn::PathSegment) -> Option<&Punctuated<syn::GenericArgument, T![,]>> {
    match &segment.arguments {
        syn::PathArguments::AngleBracketed(arguments) => Some(&arguments.args),
        _ => None,
    }
}

/// `T` of `Option<T>`, by the name alone, as both packages do it.
fn in_option(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(ty) = ty else {
        return None;
    };
    let last = ty.path.segments.last()?;
    let arguments = arguments(last).filter(|_| last.ident == "Option")?;
    match arguments.first()? {
        syn::GenericArgument::Type(ty) if arguments.len() == 1 => Some(ty),
        _ => None,
    }
}
