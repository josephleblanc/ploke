//! The derives of ploke itself. Each follows the source whose hash is in [`super::ModelledDerive::SOURCES`]:
//! `derive_test_helpers`, `syn_parser_macros` and `ploke-db-derive`.
//!
//! They write no generics, so rustc refuses an item that has some. The functions are empty here, as those of other packages.

use syn::parse::ParseStream;
use syn::punctuated::Punctuated;
use syn::{Field, Ident, LitStr, Path, Token as T, Type};

use super::text;
use crate::derive::DeriveError;
use crate::derive::read::{error_at, syntax};
use crate::error::DeriveFault;

const BODY: &str = "{ /* by a derive of ploke */ }";

type Fields = Punctuated<Field, T![,]>;

fn fields_of<'a>(item: &'a syn::DeriveInput, derive: &str) -> Result<&'a Fields, DeriveError> {
    let syn::Generics {
        lt_token: _,
        params,
        gt_token: _,
        where_clause,
    } = &item.generics;
    match &item.data {
        syn::Data::Struct(syn::DataStruct {
            fields: syn::Fields::Named(fields),
            ..
        }) if params.is_empty() && where_clause.is_none() => Ok(&fields.named),
        syn::Data::Struct(_) | syn::Data::Enum(_) | syn::Data::Union(_) => {
            Err(refused(item, derive))
        }
    }
}

/// The macro stops, or rustc refuses what it makes.
fn refused(item: &syn::DeriveInput, derive: &str) -> DeriveError {
    let name = derive.to_string();
    error_at(&item.ident, DeriveFault::Refused { name })
}

fn name_of(field: &Field) -> &Ident {
    field.ident.as_ref().expect("the fields have names")
}

/// What `#[derive(Debug, Clone, PartialEq)]` on a struct without parameters makes.
fn built_in_impls(name: &str) -> String {
    format!(
        "impl ::core::fmt::Debug for {name} {{ \
             fn fmt(&self, f: &mut ::core::fmt::Formatter) -> ::core::fmt::Result {BODY} }} \
         impl ::core::clone::Clone for {name} {{ fn clone(&self) -> Self {BODY} }} \
         impl ::core::cmp::PartialEq for {name} {{ fn eq(&self, other: &Self) -> bool {BODY} }}"
    )
}

/// `#[expected(..)]` on a field.
enum Exception {
    Skip,
    Text,
    Hash,
    Derived { name: Ident, kind: Type },
}

impl Exception {
    fn of(field: &Field) -> Result<Option<Self>, DeriveError> {
        let mut found = (field.attrs.iter()).filter(|it| it.path().is_ident("expected"));
        let Some(first) = found.next() else {
            return Ok(None);
        };
        if let Some(second) = found.next() {
            return Err(super::unknown(second));
        }
        first.parse_args_with(Self::read).map(Some).map_err(syntax)
    }

    fn read(input: ParseStream) -> syn::Result<Self> {
        let name: Ident = input.parse()?;
        if name == "skip" {
            input.parse::<T![=]>()?;
            input.parse::<LitStr>()?;
            return Ok(Self::Skip);
        }
        if input.is_empty() && name == "text" {
            return Ok(Self::Text);
        }
        if input.is_empty() && name == "hash" {
            return Ok(Self::Hash);
        }
        input.parse::<T![:]>()?;
        let kind = input.parse()?;
        input.parse::<T![=]>()?;
        input.parse::<Path>()?;
        Ok(Self::Derived { name, kind })
    }
}

pub(super) fn expected_data(item: &syn::DeriveInput) -> Result<String, DeriveError> {
    const RULES: &str = "crate::parser::nodes::expected";
    const IF: &str = "#[cfg(feature = \"test_tables\")]";
    let node = item.ident.to_string();
    let fields = fields_of(item, "ExpectedData")?;
    // `format_ident!("Expected{node}")` does not take `r#` away, unlike the one with `{}`.
    if node.starts_with("r#") {
        return Err(refused(item, "ExpectedData"));
    }
    let row = format!("Expected{node}");
    let (mut columns, mut is_in_file) = (Vec::new(), false);
    for field in fields {
        let (name, kind) = match Exception::of(field)? {
            Some(Exception::Skip | Exception::Hash) => continue,
            Some(Exception::Text) => {
                columns.push(format!("pub text: {RULES}::ItemText"));
                is_in_file = true;
                continue;
            }
            Some(Exception::Derived { name, kind }) => (name, kind),
            None => (name_of(field).clone(), field.ty.clone()),
        };
        let kind = text(&kind);
        columns.push(format!(
            "pub {name}: <{kind} as {RULES}::HasExpected>::Expected"
        ));
    }
    let in_file = match is_in_file {
        true => format!(
            "{IF} impl {RULES}::InFile for {node} {{ \
                 fn span(&self) -> crate::parser::nodes::ItemSpan {BODY} \
                 fn hash(&self) -> Option<&Option<ploke_core::TrackingHash>> {BODY} \
                 fn text(row: &{row}) -> {RULES}::ItemText {BODY} }}"
        ),
        false => String::new(),
    };
    let built_in = built_in_impls(&row).replace("impl ", &format!("{IF} impl "));
    Ok(format!(
        "{IF} pub struct {row} {{ {} }} {built_in} {in_file} \
         {IF} impl {RULES}::HasExpected for {node} {{ \
             type Expected = {row}; \
             fn compare(&self, expected: &{row}, at: &str, found: &mut Vec<{RULES}::Mismatch>) {BODY} }} \
         {IF} impl {row} {{ pub fn mismatches(&self, node: &{node}) -> Vec<{RULES}::Mismatch> {BODY} }}",
        columns.join(", ")
    ))
}

pub(super) fn node_info(item: &syn::DeriveInput) -> Result<String, DeriveError> {
    let node = item.ident.to_string();
    let info = format!("{}Info", node.trim_start_matches("r#"));
    let fields = fields_of(item, "GenerateNodeInfo")?;
    if !fields.iter().any(|field| name_of(field) == "id") {
        return Err(refused(item, "GenerateNodeInfo"));
    }
    let others = fields.iter().filter(|field| name_of(field) != "id");
    let others = others.map(|field| {
        let Field { vis, ty, .. } = field;
        format!("{} {}: {}", text(vis), name_of(field), text(ty))
    });
    let all: Vec<_> = (["pub id: ::ploke_core::NodeId".to_string()].into_iter())
        .chain(others)
        .collect();
    Ok(format!(
        "pub(crate) struct {info} {{ {} }} {} \
         impl {node} {{ pub(crate) fn new(info: {info}) -> Self {BODY} }}",
        all.join(", "),
        built_in_impls(&info)
    ))
}

pub(super) fn cozo_row(item: &syn::DeriveInput) -> Result<String, DeriveError> {
    for field in fields_of(item, "CozoRow")? {
        for attribute in field.attrs.iter().filter(|it| it.path().is_ident("cozo")) {
            let read = attribute.parse_nested_meta(|meta| {
                if meta.path.is_ident("col") {
                    meta.value()?.parse::<LitStr>()?;
                }
                Ok(())
            });
            read.map_err(syntax)?;
        }
    }
    let name = &item.ident;
    let of = |params: &str, from: &str, ty: &str| {
        format!(
            "impl{params} ::core::convert::TryFrom<{from}> for {ty} {{ \
                 type Error = ::ploke_db::DbError; \
                 fn try_from({}: {from}) -> Result<Self, Self::Error> {BODY} }} ",
            if params.is_empty() { "qr" } else { "row" }
        )
    };
    let result = "::ploke_db::QueryResult";
    Ok([
        // The macro calls it `'a`.
        of(
            "<'_row>",
            "::ploke_db::result::Row<'_row>",
            &name.to_string(),
        ),
        of("", result, &name.to_string()),
        of("", result, &format!("::std::vec::Vec<{name}>")),
    ]
    .concat())
}
