//! `include!`: the items of another file, in the place of the call.
//!
//! They are visited like those that a macro makes. The text of the file is not in the one with the call, so it
//! is kept with the call.

use std::path::{Path, PathBuf};

use ploke_core::file_hash::FileHash;
use proc_macro2::{TokenStream, TokenTree};
use syn::parse::Parser as _;

use crate::discovery::{BuildScript, CrateContext};
use crate::parser::nodes::{CallGap, IncludedFile};
use crate::parser::visitor::{blank_cut_prefix, shebang_of};
use crate::resolve::module_tree::PathNormalize as _;

/// The file that is included, and whether what it has is what the build has. `argument`: what stands in the brackets. `from`: the file that the path starts at.
pub(super) fn file(
    argument: &str,
    from: &Path,
    package: &CrateContext,
) -> Result<(PathBuf, bool), CallGap> {
    let argument: syn::Expr = with_comma
        .parse_str(argument)
        .map_err(|error| CallGap::Include(error.to_string()))?;
    let path = text_of(&argument, package)?;
    let path = from.parent().unwrap_or(from).join(path).normalize();
    // The path can be by a variable of the script, and the file by the script
    let script = package.build_script.as_ref();
    let run = script.and_then(BuildScript::run);
    let is_old = run.is_some_and(|run| {
        run.doubt.is_some() && (path.starts_with(&run.out_dir) || calls_env(&argument))
    });
    Ok((path, !is_old))
}

/// An included file as it is now, and its text.
pub(super) fn read(path: PathBuf) -> (IncludedFile, Result<String, CallGap>) {
    let gap = |error: String| CallGap::Include(format!("`{}`: {error}", path.display()));
    let bytes = std::fs::read(&path);
    let hash = bytes.as_ref().ok().map(|bytes| FileHash::from_bytes(bytes));
    let text = bytes
        .map_err(|error| gap(error.to_string()))
        .and_then(|bytes| String::from_utf8(bytes).map_err(|error| gap(error.to_string())));
    // As at the start of any other file.
    let text = text.map(|text| blank_cut_prefix(&text, shebang_of(&text)).unwrap_or(text));
    let lines = Vec::new();
    (IncludedFile { path, hash, lines }, text)
}

fn calls_env(value: &syn::Expr) -> bool {
    fn has_env(tokens: TokenStream) -> bool {
        tokens.into_iter().any(|token| match token {
            TokenTree::Ident(name) => name == "env",
            TokenTree::Group(group) => has_env(group.stream()),
            _ => false,
        })
    }
    has_env(quote::ToTokens::to_token_stream(value))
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
