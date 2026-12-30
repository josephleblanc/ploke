//! `include!`: the items of another file, in the place of the call.
//!
//! They are visited like those that a macro makes. The text of the file is not in the one with the call, so it
//! is kept with the call.

use std::path::{Path, PathBuf};

use syn::parse::Parser as _;

use super::names::Question;
use crate::discovery::CrateContext;
use crate::parser::nodes::CallGap;

/// Whether a call of a macro of the standard library is an `include!`.
pub(super) fn is_include(question: &Question) -> bool {
    question.path.last().is_some_and(|name| name == "include")
}

/// The file that is included, and its text. `argument`: what stands in the brackets. `from`: the file that the
/// path starts at.
pub(super) fn read(
    argument: &str,
    from: &Path,
    package: &CrateContext,
) -> Result<(PathBuf, String), CallGap> {
    let argument: syn::Expr = with_comma
        .parse_str(argument)
        .map_err(|error| CallGap::Include(error.to_string()))?;
    let path = text_of(&argument, package)?;
    let path = from.parent().unwrap_or(from).join(path);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| CallGap::Include(format!("`{}`: {error}", path.display())))?;
    if let Ok(file) = syn::parse_file(&text)
        && let Some(module) = module_file(&file.items)
    {
        // Rust looks for it beside the included file, and ploke would look beside the one with the call.
        let reason = format!(
            "`{}` has `mod {module};`, which is not followed there",
            path.display()
        );
        return Err(CallGap::Include(reason));
    }
    Ok((path, text))
}

/// The first module whose text is in a file of its own.
fn module_file(items: &[syn::Item]) -> Option<&syn::Ident> {
    items.iter().find_map(|item| match item {
        syn::Item::Mod(module) => match &module.content {
            Some((_, items)) => module_file(items),
            None => Some(&module.ident),
        },
        _ => None,
    })
}

fn with_comma(input: syn::parse::ParseStream) -> syn::Result<syn::Expr> {
    let argument = input.parse()?;
    input.parse::<Option<syn::Token![,]>>()?;
    Ok(argument)
}

/// The value of a text that is known without compiling: a literal, `concat!` and `env!`.
fn text_of(value: &syn::Expr, package: &CrateContext) -> Result<String, CallGap> {
    let not_known = || {
        use quote::ToTokens as _;
        CallGap::Include(format!(
            "ploke cannot work out `{}`",
            value.to_token_stream()
        ))
    };
    let call = match value {
        syn::Expr::Lit(literal) => {
            return match &literal.lit {
                syn::Lit::Str(text) => Ok(text.value()),
                syn::Lit::Int(number) => Ok(number.base10_digits().to_string()),
                _ => Err(not_known()),
            };
        }
        syn::Expr::Macro(call) => &call.mac,
        _ => return Err(not_known()),
    };
    let name = call.path.segments.last().map(|part| part.ident.to_string());
    let parts = call
        .parse_body_with(syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated)
        .map_err(|error| CallGap::Include(error.to_string()))?;
    match name.as_deref() {
        Some("concat") => parts.iter().map(|part| text_of(part, package)).collect(),
        Some("env") => {
            let name = parts.first().ok_or_else(not_known)?;
            let name = text_of(name, package)?;
            let value = package.variable(&name);
            let value = value.map_err(|gap| CallGap::BuildScript(gap.to_string()))?;
            value.ok_or_else(not_known)
        }
        _ => Err(not_known()),
    }
}
