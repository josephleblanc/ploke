#[cfg(feature = "cfg_eval")]
use crate::parser::visitor::cfg_evaluator::ActiveCfg;
use crate::parser::visitor::rustversion::Decided;
use ploke_mbe::DerivePath;
use quote::ToTokens;
use std::slice;
use syn::parse::Parser;

use crate::parser::nodes::{Attribute, AttributeState};

// --- Functions for Item-Level (Outer) Attributes ---

/// Extracts the outer docstring (`///` or `/** ... */`) from item attributes.
pub(crate) fn extract_docstring(attrs: &[syn::Attribute]) -> Option<String> {
    let doc_lines: Vec<String> = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
        .filter_map(|attr| {
            if let Ok(syn::MetaNameValue {
                value:
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(lit_str),
                        ..
                    }),
                ..
            }) = attr.meta.require_name_value()
            {
                Some(lit_str.value().trim().to_string())
            } else {
                None
            }
        })
        .collect();

    if doc_lines.is_empty() {
        None
    } else {
        Some(doc_lines.join("\n"))
    }
}

/// Parses a single syn::Attribute into our custom Attribute struct.
/// Uses the `attr.meta` field for structured parsing of different attribute forms.
fn parse_attribute(attr: &syn::Attribute) -> Attribute {
    let state = state_of(&AttributePath::of(attr).names);
    match &attr.meta {
        // Case 1: Simple path attribute, e.g., #[test]
        syn::Meta::Path(path) => Attribute {
            // span, // Removed, might need to put this back?
            name: path.to_token_stream().to_string(),
            args: Vec::new(),
            value: None,
            state,
        },
        // Case 2: List attribute, e.g., #[derive(Debug, Clone)]
        syn::Meta::List(list) => {
            let name = list.path.to_token_stream().to_string();
            // Attempt to parse the tokens within the list as comma-separated meta items
            // This handles common cases like derive, cfg, allow, etc.
            let args =
                match syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                .parse2(list.tokens.clone()) // Clone tokens for parsing
            {
                Ok(nested_metas) => nested_metas
                    .iter()
                    .map(|meta| meta.to_token_stream().to_string()) // Convert each parsed meta back to string
                    .collect(),
                Err(_) => {
                    // Fallback if tokens inside list aren't standard Meta items
                    // (e.g., custom attribute syntax). Store the raw tokens as a single argument string.
                    let raw_args = list.tokens.to_string();
                    if raw_args.is_empty() { // Avoid storing empty strings if list is empty
                        Vec::new()
                    } else {
                        vec![raw_args]
                    }
                }
            };
            Attribute {
                // span,
                name,
                args,
                value: None,
                state,
            }
        }
        // Case 3: Name-value attribute, e.g., #[must_use = "reason"], #[path = "file.rs"]
        syn::Meta::NameValue(nv) => {
            let name = nv.path.to_token_stream().to_string();
            // Extract the value, prioritizing string literals
            let value = match &nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(lit_str),
                    ..
                }) => Some(lit_str.value()), // Extract the actual string content
                // Handle other literals by converting their token representation to string
                syn::Expr::Lit(syn::ExprLit { lit, .. }) => Some(lit.to_token_stream().to_string()),
                // Fallback for non-literal expressions (less common in standard attributes)
                expr => Some(expr.to_token_stream().to_string()),
            };
            Attribute {
                // span,
                name,
                args: Vec::new(), // NameValue attributes don't have list-style args
                value,
                state,
            }
        }
    }
}

/// Those that a node keeps. It has the others as `docstring` and `cfgs`.
fn kept(attrs: &[syn::Attribute]) -> impl Iterator<Item = &syn::Attribute> {
    let is_kept =
        |attr: &&syn::Attribute| !attr.path().is_ident("doc") && !attr.path().is_ident("cfg");
    attrs.iter().filter(is_kept)
}

pub(crate) fn extract_attributes(attrs: &[syn::Attribute]) -> Vec<Attribute> {
    kept(attrs).map(parse_attribute).collect()
}

/// Whether an item with these attributes exists in the active configuration.
#[cfg(feature = "cfg_eval")]
pub(crate) fn should_include_item(attrs: &[syn::Attribute], active_cfg: &ActiveCfg) -> bool {
    active_cfg.includes(&extract_cfg_strings(attrs))
}

/// The attributes that rustc 1.101 knows by itself (`BUILTIN_ATTRIBUTES`) and that leave an item where it is.
const BUILT_IN: [&str; 48] = [
    "allow",
    "automatically_derived",
    "cfg",
    "cfg_attr",
    "cold",
    "crate_name",
    "crate_type",
    "debugger_visualizer",
    "deny",
    "deprecated",
    "doc",
    "expect",
    "export_name",
    "feature",
    "forbid",
    "ignore",
    "inline",
    "instruction_set",
    "link",
    "link_name",
    "link_ordinal",
    "link_section",
    "macro_export",
    "macro_use",
    "must_use",
    "naked",
    "no_builtins",
    "no_implicit_prelude",
    "no_link",
    "no_main",
    "no_mangle",
    "no_std",
    "non_exhaustive",
    "panic_handler",
    "path",
    "proc_macro",
    "proc_macro_attribute",
    "proc_macro_derive",
    "recursion_limit",
    "repr",
    "should_panic",
    "target_feature",
    "track_caller",
    "type_length_limit",
    // `#[unsafe(no_mangle)]`
    "unsafe",
    "used",
    "warn",
    "windows_subsystem",
];

/// The others, without those that begin with `rustc_`. Nearly all of them are only in nightly Rust.
const UNSTABLE: [&str; 45] = [
    "allow_internal_unsafe",
    "allow_internal_unstable",
    "cfi_encoding",
    "collapse_debuginfo",
    "compiler_builtins",
    "const_continue",
    "coroutine",
    "coverage",
    "custom_mir",
    "default_lib_allocator",
    "export_stable",
    "ffi_const",
    "ffi_pure",
    "force_target_feature",
    "fundamental",
    "instrument_fn",
    "lang",
    "linkage",
    "loop_match",
    "macro_escape",
    "marker",
    "may_dangle",
    "move_size_limit",
    "must_not_suspend",
    "needs_allocator",
    "needs_panic_runtime",
    "no_core",
    "optimize",
    "panic_runtime",
    "patchable_function_entry",
    "pattern_complexity_limit",
    "pin_v2",
    "prelude_import",
    "profiler_runtime",
    "reexport_test_harness_main",
    "register_attribute_tool",
    "register_lint_tool",
    "register_tool",
    "sanitize",
    "stable",
    "test_runner",
    "thread_local",
    "unstable",
    "unstable_feature_bound",
    "unstable_removed",
];

/// Whether ploke does not know what this attribute of rustc does to an item: `cfg_accessible` can take it away.
pub(crate) fn is_unclear(path: &[String]) -> bool {
    let [name] = path else {
        return false;
    };
    is_unstable(name) || (is_standard_macro(path) && name != "global_allocator")
}

fn is_unstable(name: &str) -> bool {
    UNSTABLE.contains(&name) || name.starts_with("rustc_")
}

/// What the name of an attribute says. `Unknown` can still be a helper or a macro, and a macro can have the name of one in
/// the prelude: `Names` tells.
fn state_of(path: &[String]) -> AttributeState {
    match path {
        _ if is_unclear(path) => AttributeState::Unclear,
        [_, _, ..] if is_reserved(path) && !DerivePath::is_list(path) => AttributeState::Tool,
        _ if is_reserved(path) => AttributeState::Inert,
        _ if is_standard_macro(path) => state_of_standard(path),
        _ => AttributeState::Unknown,
    }
}

/// The attribute macros in the prelude. Another one of the same name hides them, as after `use tokio::test;`.
const STANDARD_MACROS: [&str; 7] = [
    "alloc_error_handler",
    "bench",
    "cfg_accessible",
    "cfg_eval",
    "global_allocator",
    "test",
    "test_case",
];

/// Whether the name alone says that an attribute is none of a package: rustc or a tool reads it. A `#[derive(..)]` is
/// a call for each of its entries.
fn is_reserved(path: &[String]) -> bool {
    match path {
        _ if DerivePath::is_list(path) => true,
        [name] => BUILT_IN.contains(&name.as_str()) || is_unstable(name),
        [tool, ..] => matches!(
            tool.as_str(),
            "clippy" | "diagnostic" | "miri" | "rust_analyzer" | "rustfmt"
        ),
        [] => false,
    }
}

/// What an attribute macro of `core` or `std` does, by the last name of its path.
pub(crate) fn state_of_standard(path: &[String]) -> AttributeState {
    match path.last().map(String::as_str) {
        Some("global_allocator") => AttributeState::Inert,
        _ => AttributeState::Unclear,
    }
}

/// Whether this is an attribute macro of the prelude, if no other one of the name is in scope.
pub(crate) fn is_standard_macro(path: &[String]) -> bool {
    matches!(path, [name] if STANDARD_MACROS.contains(&name.as_str()))
}

/// Whether `core` has an attribute macro of this name that makes no impl but for what it stands on. `derive` is another one:
/// `use core::prelude::v1::derive as other;`.
pub(crate) fn is_harmless_in_core(name: &str) -> bool {
    STANDARD_MACROS.contains(&name)
}

/// The path of an attribute.
#[derive(Debug, Clone)]
pub(crate) struct AttributePath {
    /// Its names. The first one is empty for `::name`.
    pub(crate) names: Vec<String>,
    /// Its place among those that a node keeps.
    pub(crate) index: usize,
    /// What is in the brackets, by its place in the text.
    pub(crate) bytes: std::ops::Range<usize>,
}

impl AttributePath {
    pub(crate) fn names_of(path: &syn::Path) -> Vec<String> {
        let start = path.leading_colon.map(|_| String::new()).into_iter();
        let names = path.segments.iter().map(|name| name.ident.to_string());
        start.chain(names).collect()
    }

    fn of(attribute: &syn::Attribute) -> Self {
        use syn::spanned::Spanned;
        let path = attribute.path();
        Self {
            names: Self::names_of(path),
            index: 0,
            bytes: attribute.meta.span().byte_range(),
        }
    }
}

/// Whether an attribute in code can change or add code. That a `cfg` leaves something out is known. The tree has the names in a
/// `derive`.
pub(crate) fn can_change_code(attribute: &syn::Attribute) -> bool {
    can_change(&attribute.meta)
}

fn can_change(attribute: &syn::Meta) -> bool {
    if attribute.path().leading_colon.is_some() {
        // Of a package, whatever its name is
        return true;
    }
    let names = attribute.path().segments.iter();
    let names: Vec<_> = names.map(|name| name.ident.to_string()).collect();
    if names != ["cfg_attr"] {
        return names == ["derive_const"] || !is_reserved(&names) || is_unclear(&names);
    }
    // In the code of a function it is not applied.
    let syn::Meta::List(list) = attribute else {
        return true;
    };
    let adds = |one: &syn::Meta| {
        let is_known = one.path().is_ident("cfg") || one.path().is_ident("derive");
        is_known || can_change(one)
    };
    let parser = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
    let all = list.parse_args_with(parser);
    all.map_or(true, |all| all.iter().skip(1).any(adds))
}

/// Whether an attribute can call a macro, as far as its name says: also each derive, and what a `cfg_attr` adds.
pub(crate) fn can_be_macro(attribute: &syn::Meta) -> bool {
    let names = AttributePath::names_of(attribute.path());
    if names != ["cfg_attr"] {
        return DerivePath::is_list(&names) || !is_reserved(&names);
    }
    let syn::Meta::List(list) = attribute else {
        return true;
    };
    let parser = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
    let all = list.parse_args_with(parser);
    all.map_or(true, |all| all.iter().skip(1).any(can_be_macro))
}

/// The attributes that a node keeps, each with its place among them.
fn paths_of_kept(attributes: &[syn::Attribute]) -> impl Iterator<Item = AttributePath> + '_ {
    let paths = kept(attributes).enumerate();
    paths.map(|(index, attribute)| AttributePath {
        index,
        ..AttributePath::of(attribute)
    })
}

/// The places of those that `rustversion` has decided, and that leave the item as it is written.
pub(crate) fn decided_attributes(attributes: &[syn::Attribute], decided: &Decided) -> Vec<usize> {
    let paths = paths_of_kept(attributes).filter(|path| decided.is_done(path.bytes.start));
    paths.map(|path| path.index).collect()
}

/// The attributes that can be macros, or that a macro reads, such as `#[serde(..)]`.
pub(crate) fn possible_macros<'a>(
    attributes: &'a [syn::Attribute],
    decided: &'a Decided,
) -> impl Iterator<Item = AttributePath> + 'a {
    let paths = paths_of_kept(attributes);
    paths.filter(|path| !is_reserved(&path.names) && !decided.is_done(path.bytes.start))
}

/// The first attribute that is a macro. It gets the item, and what it makes is not known.
fn attribute_macro(attributes: &[syn::Attribute], decided: &Decided) -> Option<AttributePath> {
    possible_macros(attributes, decided).find(|path| !is_standard_macro(&path.names))
}

/// The attribute that leaves open whether something without a node is there as it is written: a macro, or an attribute
/// of rustc that [`is_unclear`].
pub(crate) fn unclear_attribute(
    attributes: &[syn::Attribute],
    decided: &Decided,
) -> Option<AttributePath> {
    let mut paths = attributes.iter().map(AttributePath::of);
    attribute_macro(attributes, decided).or_else(|| paths.find(|path| is_unclear(&path.names)))
}

/// The first `#[derive(..)]`, by its place, on something that is not a type. rustc refuses it, unless a macro stands
/// before it: that one gets the derive with the item, and can take it away.
pub(crate) fn refused_derive(attributes: &[syn::Attribute], decided: &Decided) -> Option<usize> {
    let is_derive = |attribute: &syn::Attribute| DerivePath::has_some(slice::from_ref(attribute));
    let place = attributes.iter().position(is_derive)?;
    attribute_macro(&attributes[..place], decided)
        .is_none()
        .then_some(place)
}

pub(crate) fn fn_arg_attributes(argument: &syn::FnArg) -> &[syn::Attribute] {
    match argument {
        syn::FnArg::Receiver(argument) => &argument.attrs,
        syn::FnArg::Typed(argument) => &argument.attrs,
    }
}

pub(crate) fn fn_arg_attributes_syn1(argument: &syn1::FnArg) -> &[syn1::Attribute] {
    match argument {
        syn1::FnArg::Receiver(argument) => &argument.attrs,
        syn1::FnArg::Typed(argument) => &argument.attrs,
    }
}

pub(crate) fn generic_param_attributes(param: &syn::GenericParam) -> &[syn::Attribute] {
    match param {
        syn::GenericParam::Const(param) => &param.attrs,
        syn::GenericParam::Lifetime(param) => &param.attrs,
        syn::GenericParam::Type(param) => &param.attrs,
    }
}

pub(crate) fn generic_param_attributes_syn1(param: &syn1::GenericParam) -> &[syn1::Attribute] {
    match param {
        syn1::GenericParam::Const(param) => &param.attrs,
        syn1::GenericParam::Lifetime(param) => &param.attrs,
        syn1::GenericParam::Type(param) => &param.attrs,
    }
}

pub(crate) fn item_attributes(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(item) => &item.attrs,
        syn::Item::Enum(item) => &item.attrs,
        syn::Item::ExternCrate(item) => &item.attrs,
        syn::Item::Fn(item) => &item.attrs,
        syn::Item::ForeignMod(item) => &item.attrs,
        syn::Item::Impl(item) => &item.attrs,
        syn::Item::Macro(item) => &item.attrs,
        syn::Item::Mod(item) => &item.attrs,
        syn::Item::Static(item) => &item.attrs,
        syn::Item::Struct(item) => &item.attrs,
        syn::Item::Trait(item) => &item.attrs,
        syn::Item::TraitAlias(item) => &item.attrs,
        syn::Item::Type(item) => &item.attrs,
        syn::Item::Union(item) => &item.attrs,
        syn::Item::Use(item) => &item.attrs,
        // Plain tokens
        _ => &[],
    }
}

/// The attributes of an item in an impl.
pub(crate) fn impl_item_attributes(item: &syn::ImplItem) -> &[syn::Attribute] {
    match item {
        syn::ImplItem::Const(item) => &item.attrs,
        syn::ImplItem::Fn(item) => &item.attrs,
        syn::ImplItem::Type(item) => &item.attrs,
        syn::ImplItem::Macro(item) => &item.attrs,
        _ => &[],
    }
}

/// The attributes of an item in a trait.
pub(crate) fn trait_item_attributes(item: &syn::TraitItem) -> &[syn::Attribute] {
    match item {
        syn::TraitItem::Const(item) => &item.attrs,
        syn::TraitItem::Fn(item) => &item.attrs,
        syn::TraitItem::Type(item) => &item.attrs,
        syn::TraitItem::Macro(item) => &item.attrs,
        _ => &[],
    }
}

/// Extracts the raw string content from `#[cfg(...)]` attributes.
///
/// # Arguments
/// * `attrs` - A slice of `syn::Attribute` to parse.
///
/// # Returns
/// A `Vec<String>` containing the trimmed string representation of the tokens
/// inside each valid `#[cfg(...)]` attribute. Returns an empty Vec if none are found.
pub(crate) fn extract_cfg_strings(attrs: &[syn::Attribute]) -> Vec<String> {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg"))
        .filter_map(|attr| {
            // Extract the tokens inside the cfg(...)
            match &attr.meta {
                syn::Meta::List(list) => {
                    let mut cfg_content = list.tokens.to_string();
                    // Normalize whitespace: replace multiple spaces with one, trim ends
                    cfg_content = cfg_content
                        .split_whitespace()
                        .collect::<Vec<&str>>()
                        .join(" ");
                    // eprintln!("cfg_content: {}", cfg_content);
                    if cfg_content.is_empty() {
                        None // Ignore empty #[cfg()]
                    } else {
                        Some(cfg_content)
                    }
                }
                _ => {
                    // Log a warning for malformed #[cfg] attributes if needed
                    eprintln!(
                        "Warning: Found #[cfg] attribute without list-like tokens: {:?}",
                        attr.path().to_token_stream()
                    );
                    None
                }
            }
        })
        .collect()
}

// Removed parse_and_combine_cfgs_from_attrs function
/// Extracts the inner docstring (`//!`) from file attributes.
/// Expects `file.attrs` as input.
// NOTE: Purposefully duplicating logic here
// The motivation is to keep the logic and possibly extensions to the functionality of extracting
// file-level doc-strings isolated from in-file doc-string extraction
pub(crate) fn extract_file_level_docstring(attrs: &[syn::Attribute]) -> Option<String> {
    // Implementation is identical to extract_docstring for now
    let doc_lines: Vec<String> = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("doc"))
        .filter_map(|attr| {
            if let Ok(syn::MetaNameValue {
                value:
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(lit_str),
                        ..
                    }),
                ..
            }) = attr.meta.require_name_value()
            {
                Some(lit_str.value().trim().to_string())
            } else {
                None
            }
        })
        .collect();

    if doc_lines.is_empty() {
        None
    } else {
        Some(doc_lines.join("\n"))
    }
}

/// Extracts non-doc inner attributes (`#![...]`) from file attributes.
/// Expects `file.attrs` as input.
pub(crate) fn extract_file_level_attributes(attrs: &[syn::Attribute]) -> Vec<Attribute> {
    // Implementation is identical to extract_attributes for now
    attrs
        .iter()
        .filter(|attr| !attr.path().is_ident("doc") && !attr.path().is_ident("cfg")) // Skip doc AND cfg comments
        .map(parse_attribute) // Uses the same helper
        .collect()
}
