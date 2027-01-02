use crate::parser::diagnostics::with_place;
use cargo_toml::Edition;
use colored::Colorize;
use itertools::Itertools as _;
use ploke_core::byte_hasher::ByteHasher;
use ploke_core::file_hash::FileHash;
use ploke_core::{ItemKind, PackagePath};
use quote::ToTokens;
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    hash::Hasher,
    sync::Arc,
};
use syn::visit::Visit;
use tracing::instrument;
mod assoc_items;
pub(crate) mod attribute_processing;
mod attribute_processing_syn1;
mod bodies;
#[cfg(feature = "cfg_eval")]
pub(crate) mod cfg_attr;
pub(in crate::parser) mod cfg_evaluator;
#[cfg(feature = "cfg_eval")]
pub(crate) use cfg_evaluator::AskedFeatures;
pub(crate) use cfg_evaluator::all_features;
pub use cfg_evaluator::{ActiveCfg, UnknownTriple};
mod code_visitor;
mod code_visitor_syn1;
mod new_words;
pub(crate) mod rustversion;
mod signatures;
mod state;
pub(in crate::parser) mod supported_syntax;
pub(crate) mod type_calls;
mod type_processing;
mod type_processing_syn1;
#[cfg(test)]
mod type_round_trip;
mod unnamed_params;
mod written;
pub(in crate::parser) use code_visitor::{inside, type_item};
pub(in crate::parser) use code_visitor_syn1::type_item as type_item_syn1;

pub(super) use attribute_processing::state_of_standard;
pub use code_visitor::CodeVisitor;
use new_words::NewWords;
use rustversion::{Active, Decided};
pub use state::VisitorState;
pub(super) use supported_syntax::check_type;
pub(super) use type_processing::get_or_create_type;

#[cfg(feature = "validate")]
use crate::parser::diagnostics::emit_json_diagnostic;
use crate::{
    discovery::{CrateContext, TargetKind},
    error::SynParserError,
    parser::{
        diagnostics::TRACE_TARGET_INVARIANTS,
        expand,
        graph::{GraphAccess as _, UnparsedFile},
        nodes::{
            AnyNodeId, AsAnyNodeId as _, AttributeState, CallGap, CallOutcome, CallPlace,
            MacroCallOwner, ModuleNodeId, ModuleNodeInfo, PrimaryNodeId,
        },
        relations::SyntacticRelation,
        std_source::{UsedStd, blank},
    },
    resolve::{
        module_files::declared_files,
        module_tree::PathNormalize,
        readings::{ReadModules, Readings, Wanted},
    },
    utils::{LOG_TARGET_RELS, LogStyle, LogStyleDebug},
};

use std::path::{Component, Path, PathBuf}; // Add Path and Component

/// The file with its byte order mark and `#!` line replaced by as many spaces, if it has either.
///
/// `syn::parse_file` and `syn1::parse_file` cut both off before parsing and return the `shebang`, so
/// their spans are too small by that length. Spans from parsing this text count every byte.
pub(in crate::parser) fn blank_cut_prefix(
    file_content: &str,
    shebang: Option<&str>,
) -> Option<String> {
    let mark = if file_content.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let cut = mark + shebang.map_or(0, str::len);
    (cut > 0).then(|| " ".repeat(cut) + &file_content[cut..])
}

/// The `#!` line of a file that is not parsed as a file. `#![` starts an attribute.
pub(in crate::parser) fn shebang_of(file_content: &str) -> Option<&str> {
    let text = file_content
        .strip_prefix('\u{feff}')
        .unwrap_or(file_content);
    let rest = text.strip_prefix("#!")?;
    (!rest.trim_start().starts_with('[')).then(|| text.lines().next())?
}

#[cfg(feature = "convert_keyword_2015")]
#[derive(Debug, Clone)]
struct LegacyKeywordRewrite {
    insertion_points: Vec<usize>,
}

#[cfg(feature = "convert_keyword_2015")]
fn try_parse_file_with_legacy_keyword_fallback(
    file_content: &str,
    crate_context: &crate::discovery::CrateContext,
    edition: Edition,
) -> Result<(syn::File, Option<LegacyKeywordRewrite>), syn::Error> {
    // Historical motivation and before/after behavior are covered in
    // `crates/ploke-eval/src/tests/replay.rs` via the feature-on/off ripgrep
    // setup replay variants.
    match syn::parse_file(file_content) {
        Ok(file) => Ok((file, None)),
        Err(original_err) => {
            if !should_attempt_legacy_keyword_fallback(edition, &original_err, file_content) {
                return Err(original_err);
            }

            tracing::warn!(
                target: TRACE_TARGET_INVARIANTS,
                file_path = %crate_context.root_path.display(),
                error = %original_err,
                "convert_keyword_2015: retrying parse with Rust 2015 keyword rewrite fallback"
            );

            let Some((rewritten, insertion_points)) =
                rewrite_edition_2015_keywords(file_content, &["async"])
            else {
                tracing::warn!(
                    target: TRACE_TARGET_INVARIANTS,
                    file_path = %crate_context.root_path.display(),
                    "convert_keyword_2015: fallback matched error shape but found no rewrite candidates"
                );
                return Err(original_err);
            };

            tracing::info!(
                target: TRACE_TARGET_INVARIANTS,
                file_path = %crate_context.root_path.display(),
                rewrite_count = insertion_points.len(),
                insertion_points = ?insertion_points,
                "convert_keyword_2015: generated rewritten source for retry"
            );

            match syn::parse_file(&rewritten) {
                Ok(file) => {
                    tracing::info!(
                        target: TRACE_TARGET_INVARIANTS,
                        file_path = %crate_context.root_path.display(),
                        "convert_keyword_2015: fallback parse succeeded"
                    );
                    Ok((file, Some(LegacyKeywordRewrite { insertion_points })))
                }
                Err(retry_err) => {
                    tracing::warn!(
                        target: TRACE_TARGET_INVARIANTS,
                        file_path = %crate_context.root_path.display(),
                        retry_error = %retry_err,
                        "convert_keyword_2015: fallback parse failed; returning original parse error"
                    );
                    Err(original_err)
                }
            }
        }
    }
}

#[cfg(not(feature = "convert_keyword_2015"))]
fn try_parse_file_with_legacy_keyword_fallback(
    file_content: &str,
    _crate_context: &crate::discovery::CrateContext,
    _edition: Edition,
) -> Result<(syn::File, Option<()>), syn::Error> {
    syn::parse_file(file_content).map(|file| (file, None))
}

#[cfg(feature = "convert_keyword_2015")]
fn should_attempt_legacy_keyword_fallback(
    edition: Edition,
    err: &syn::Error,
    file_content: &str,
) -> bool {
    err.to_string()
        .contains("expected identifier, found keyword")
        && file_content.contains("async")
        && edition == Edition::E2015
}

#[cfg(feature = "convert_keyword_2015")]
fn rewrite_edition_2015_keywords(source: &str, keywords: &[&str]) -> Option<(String, Vec<usize>)> {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut insertions = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if let Some(next) = consume_line_comment(source, i, &mut out) {
            i = next;
            continue;
        }
        if let Some(next) = consume_block_comment(source, i, &mut out) {
            i = next;
            continue;
        }
        if let Some(next) = consume_raw_string(source, i, &mut out) {
            i = next;
            continue;
        }
        if let Some(next) = consume_quoted_literal(source, i, &mut out) {
            i = next;
            continue;
        }
        if let Some(next) = consume_byte_quoted_literal(source, i, &mut out) {
            i = next;
            continue;
        }
        if let Some(next) = consume_lifetime(source, i, &mut out) {
            i = next;
            continue;
        }
        if let Some(next) = consume_raw_identifier(source, i, &mut out) {
            i = next;
            continue;
        }

        if is_ascii_ident_start(bytes[i]) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ascii_ident_continue(bytes[i]) {
                i += 1;
            }
            let ident = &source[start..i];
            if keywords.contains(&ident) {
                insertions.push(out.len());
                out.push_str("r#");
            }
            out.push_str(ident);
            continue;
        }

        out.push(bytes[i] as char);
        i += 1;
    }

    if insertions.is_empty() {
        None
    } else {
        Some((out, insertions))
    }
}

#[cfg(feature = "convert_keyword_2015")]
fn consume_line_comment(source: &str, i: usize, out: &mut String) -> Option<usize> {
    let bytes = source.as_bytes();
    if !bytes[i..].starts_with(b"//") {
        return None;
    }
    let mut end = i + 2;
    while end < bytes.len() && bytes[end] != b'\n' {
        end += 1;
    }
    out.push_str(&source[i..end]);
    Some(end)
}

#[cfg(feature = "convert_keyword_2015")]
fn consume_block_comment(source: &str, i: usize, out: &mut String) -> Option<usize> {
    let bytes = source.as_bytes();
    if !bytes[i..].starts_with(b"/*") {
        return None;
    }
    let mut depth = 1usize;
    let mut end = i + 2;
    while end < bytes.len() && depth > 0 {
        if bytes[end..].starts_with(b"/*") {
            depth += 1;
            end += 2;
        } else if bytes[end..].starts_with(b"*/") {
            depth -= 1;
            end += 2;
        } else {
            end += 1;
        }
    }
    out.push_str(&source[i..end.min(bytes.len())]);
    Some(end.min(bytes.len()))
}

#[cfg(feature = "convert_keyword_2015")]
fn consume_raw_string(source: &str, i: usize, out: &mut String) -> Option<usize> {
    let bytes = source.as_bytes();
    let prefix_len = if bytes[i..].starts_with(b"br") {
        2
    } else if bytes[i] == b'r' {
        1
    } else {
        return None;
    };

    let mut cursor = i + prefix_len;
    while cursor < bytes.len() && bytes[cursor] == b'#' {
        cursor += 1;
    }
    if cursor >= bytes.len() || bytes[cursor] != b'"' {
        return None;
    }

    let hash_count = cursor - (i + prefix_len);
    cursor += 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'"' {
            let mut matches = true;
            for idx in 0..hash_count {
                if cursor + 1 + idx >= bytes.len() || bytes[cursor + 1 + idx] != b'#' {
                    matches = false;
                    break;
                }
            }
            if matches {
                let end = (cursor + 1 + hash_count).min(bytes.len());
                out.push_str(&source[i..end]);
                return Some(end);
            }
        }
        cursor += 1;
    }

    out.push_str(&source[i..bytes.len()]);
    Some(bytes.len())
}

#[cfg(feature = "convert_keyword_2015")]
fn consume_quoted_literal(source: &str, i: usize, out: &mut String) -> Option<usize> {
    let bytes = source.as_bytes();
    let quote = bytes[i];
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    if quote == b'\'' && i + 1 < bytes.len() && is_ascii_ident_start(bytes[i + 1]) {
        return None;
    }

    let mut end = i + 1;
    let mut escaped = false;
    while end < bytes.len() {
        let byte = bytes[end];
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == quote {
            end += 1;
            out.push_str(&source[i..end]);
            return Some(end);
        }
        end += 1;
    }

    out.push_str(&source[i..bytes.len()]);
    Some(bytes.len())
}

#[cfg(feature = "convert_keyword_2015")]
fn consume_byte_quoted_literal(source: &str, i: usize, out: &mut String) -> Option<usize> {
    let bytes = source.as_bytes();
    if i + 1 >= bytes.len() || bytes[i] != b'b' || (bytes[i + 1] != b'"' && bytes[i + 1] != b'\'') {
        return None;
    }
    let mut cursor = i + 1;
    let quote = bytes[cursor];
    cursor += 1;
    let mut escaped = false;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == quote {
            cursor += 1;
            out.push_str(&source[i..cursor]);
            return Some(cursor);
        }
        cursor += 1;
    }
    out.push_str(&source[i..bytes.len()]);
    Some(bytes.len())
}

#[cfg(feature = "convert_keyword_2015")]
fn consume_lifetime(source: &str, i: usize, out: &mut String) -> Option<usize> {
    let bytes = source.as_bytes();
    if bytes[i] != b'\'' || i + 1 >= bytes.len() || !is_ascii_ident_start(bytes[i + 1]) {
        return None;
    }
    let mut end = i + 2;
    while end < bytes.len() && is_ascii_ident_continue(bytes[end]) {
        end += 1;
    }
    out.push_str(&source[i..end]);
    Some(end)
}

#[cfg(feature = "convert_keyword_2015")]
fn consume_raw_identifier(source: &str, i: usize, out: &mut String) -> Option<usize> {
    let bytes = source.as_bytes();
    if i + 2 >= bytes.len()
        || bytes[i] != b'r'
        || bytes[i + 1] != b'#'
        || !is_ascii_ident_start(bytes[i + 2])
    {
        return None;
    }
    let mut end = i + 3;
    while end < bytes.len() && is_ascii_ident_continue(bytes[end]) {
        end += 1;
    }
    out.push_str(&source[i..end]);
    Some(end)
}

#[cfg(feature = "convert_keyword_2015")]
const fn is_ascii_ident_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

#[cfg(feature = "convert_keyword_2015")]
const fn is_ascii_ident_continue(byte: u8) -> bool {
    is_ascii_ident_start(byte) || byte.is_ascii_digit()
}

#[cfg(feature = "convert_keyword_2015")]
fn remap_span_to_original(
    span: crate::parser::nodes::ItemSpan,
    insertion_points: &[usize],
) -> crate::parser::nodes::ItemSpan {
    let Some(range) = span.written() else {
        return span;
    };
    let original = |at| remap_offset_to_original(at, insertion_points);
    crate::parser::nodes::ItemSpan::in_file(original(range.start)..original(range.end))
}

#[cfg(feature = "convert_keyword_2015")]
fn remap_offset_to_original(offset: usize, insertion_points: &[usize]) -> usize {
    let inserted_before = insertion_points
        .iter()
        .take_while(|pos| **pos < offset)
        .count();
    offset.saturating_sub(inserted_before * 2)
}

#[cfg(feature = "convert_keyword_2015")]
fn normalize_assoc_items(
    consts: &mut [crate::parser::nodes::AssocConstNode],
    types: &mut [crate::parser::nodes::AssocTypeNode],
    insertion_points: &[usize],
) {
    for node in consts {
        node.span = remap_span_to_original(node.span, insertion_points);
        normalize_rewritten_name(&mut node.name);
    }
    for node in types {
        node.span = remap_span_to_original(node.span, insertion_points);
        normalize_rewritten_name(&mut node.name);
        normalize_generic_params(&mut node.generic_params);
    }
}

#[cfg(feature = "convert_keyword_2015")]
fn normalize_rewritten_graph(graph: &mut crate::parser::CodeGraph, insertion_points: &[usize]) {
    for function in &mut graph.functions {
        function.span = remap_span_to_original(function.span, insertion_points);
        normalize_rewritten_name(&mut function.name);
        normalize_generic_params(&mut function.generic_params);
    }

    for type_def in &mut graph.defined_types {
        match type_def {
            crate::parser::nodes::TypeDefNode::Struct(node) => {
                node.span = remap_span_to_original(node.span, insertion_points);
                normalize_rewritten_name(&mut node.name);
                normalize_generic_params(&mut node.generic_params);
                for field in &mut node.fields {
                    if let Some(name) = &mut field.name {
                        normalize_rewritten_name(name);
                    }
                }
            }
            crate::parser::nodes::TypeDefNode::Enum(node) => {
                node.span = remap_span_to_original(node.span, insertion_points);
                normalize_rewritten_name(&mut node.name);
                normalize_generic_params(&mut node.generic_params);
                for variant in &mut node.variants {
                    normalize_rewritten_name(&mut variant.name);
                    for field in &mut variant.fields {
                        if let Some(name) = &mut field.name {
                            normalize_rewritten_name(name);
                        }
                    }
                }
            }
            crate::parser::nodes::TypeDefNode::TypeAlias(node) => {
                node.span = remap_span_to_original(node.span, insertion_points);
                normalize_rewritten_name(&mut node.name);
                normalize_generic_params(&mut node.generic_params);
            }
            crate::parser::nodes::TypeDefNode::Union(node) => {
                node.span = remap_span_to_original(node.span, insertion_points);
                normalize_rewritten_name(&mut node.name);
                normalize_generic_params(&mut node.generic_params);
                for field in &mut node.fields {
                    if let Some(name) = &mut field.name {
                        normalize_rewritten_name(name);
                    }
                }
            }
        }
    }

    for impl_node in &mut graph.impls {
        impl_node.span = remap_span_to_original(impl_node.span, insertion_points);
        normalize_generic_params(&mut impl_node.generic_params);
        for method in &mut impl_node.methods {
            method.span = remap_span_to_original(method.span, insertion_points);
            normalize_rewritten_name(&mut method.name);
            normalize_generic_params(&mut method.generic_params);
        }
        normalize_assoc_items(
            &mut impl_node.assoc_consts,
            &mut impl_node.assoc_types,
            insertion_points,
        );
    }

    for trait_node in &mut graph.traits {
        trait_node.span = remap_span_to_original(trait_node.span, insertion_points);
        normalize_rewritten_name(&mut trait_node.name);
        normalize_generic_params(&mut trait_node.generic_params);
        for method in &mut trait_node.methods {
            method.span = remap_span_to_original(method.span, insertion_points);
            normalize_rewritten_name(&mut method.name);
            normalize_generic_params(&mut method.generic_params);
        }
        normalize_assoc_items(
            &mut trait_node.assoc_consts,
            &mut trait_node.assoc_types,
            insertion_points,
        );
    }

    for module in &mut graph.modules {
        module.span = remap_span_to_original(module.span, insertion_points);
        normalize_rewritten_name(&mut module.name);
        for segment in &mut module.path {
            normalize_rewritten_name(segment);
        }
        match &mut module.module_def {
            crate::parser::nodes::ModuleKind::Inline { span, .. } => {
                *span = remap_span_to_original(*span, insertion_points);
            }
            crate::parser::nodes::ModuleKind::Declaration {
                declaration_span, ..
            } => {
                *declaration_span = remap_span_to_original(*declaration_span, insertion_points);
            }
            crate::parser::nodes::ModuleKind::FileBased { .. } => {}
        }
        for import in &mut module.imports {
            normalize_import_node(import, insertion_points);
        }
    }

    for const_node in &mut graph.consts {
        const_node.span = remap_span_to_original(const_node.span, insertion_points);
        normalize_rewritten_name(&mut const_node.name);
    }

    for static_node in &mut graph.statics {
        static_node.span = remap_span_to_original(static_node.span, insertion_points);
        normalize_rewritten_name(&mut static_node.name);
    }

    for macro_node in &mut graph.macros {
        macro_node.span = remap_span_to_original(macro_node.span, insertion_points);
        normalize_rewritten_name(&mut macro_node.name);
    }

    for import in &mut graph.use_statements {
        normalize_import_node(import, insertion_points);
    }

    for call in &mut graph.macro_calls {
        call.span = remap_span_to_original(call.span, insertion_points);
    }

    for item in &mut graph.unread_items {
        item.span = remap_span_to_original(item.span, insertion_points);
    }

    // The places in them are those of the rewritten text
    for code in &mut graph.codes {
        *code = super::code::Code::unread(code.owner).into();
    }

    for node in &mut graph.foreign_types {
        node.span = remap_span_to_original(node.span, insertion_points);
        normalize_rewritten_name(&mut node.name);
    }
}

#[cfg(feature = "convert_keyword_2015")]
fn traced_normalize_rewritten_graph(
    graph: &mut crate::parser::CodeGraph,
    insertion_points: &[usize],
    file_path: &Path,
) {
    tracing::info!(
        target: TRACE_TARGET_INVARIANTS,
        file_path = %file_path.display(),
        rewrite_count = insertion_points.len(),
        "convert_keyword_2015: normalizing graph spans and names back to original source"
    );
    normalize_rewritten_graph(graph, insertion_points);
    tracing::debug!(
        target: TRACE_TARGET_INVARIANTS,
        file_path = %file_path.display(),
        functions = graph.functions.len(),
        impls = graph.impls.len(),
        modules = graph.modules.len(),
        "convert_keyword_2015: graph normalization complete"
    );
}

#[cfg(feature = "convert_keyword_2015")]
fn normalize_import_node(
    import: &mut crate::parser::nodes::ImportNode,
    insertion_points: &[usize],
) {
    import.span = remap_span_to_original(import.span, insertion_points);
    normalize_rewritten_name(&mut import.visible_name);
    if let Some(original_name) = &mut import.original_name {
        normalize_rewritten_name(original_name);
    }
    for segment in &mut import.source_path {
        normalize_rewritten_name(segment);
    }
}

#[cfg(feature = "convert_keyword_2015")]
fn normalize_generic_params(generic_params: &mut [crate::parser::types::GenericParamNode]) {
    for param in generic_params {
        match &mut param.kind {
            crate::parser::types::GenericParamKind::Type { name, .. }
            | crate::parser::types::GenericParamKind::Lifetime { name, .. }
            | crate::parser::types::GenericParamKind::Const { name, .. } => {
                normalize_rewritten_name(name);
            }
        }
    }
}

#[cfg(feature = "convert_keyword_2015")]
fn normalize_rewritten_name(name: &mut String) {
    if let Some(stripped) = name.strip_prefix("r#") {
        *name = stripped.to_string();
    }
}

/// Derives the logical module path for a source file the same way Phase 2 parallel parsing does.
///
/// Must stay in sync with [`analyze_files_parallel`]. External tools (e.g. `xtask parse debug
/// logical-paths`) use this to explain per-file path assignment before merge.
///
/// Examples (paths under the crate `src` directory):
///  `.../src/main.rs` / `lib.rs` -> `["crate"]`
///  `.../src/foo.rs` -> `["crate", "foo"]`
///  `.../src/foo/mod.rs` -> `["crate", "foo"]`
///
/// Does not apply `#[path = "..."]` on `mod` items; the module tree resolves those later.
///
/// Do not use for `NodeId::Resolved` / `TypeId::Resolved` construction.
pub fn logical_module_path_for_file(crate_src_dir: &Path, file_path: &Path) -> Vec<String> {
    let mut logical_path = vec!["crate".to_string()];

    // Get the path relative to the src directory
    if let Ok(relative_path) = file_path.strip_prefix(crate_src_dir) {
        let mut components: Vec<String> = relative_path
            .components()
            .filter_map(|comp| match comp {
                Component::Normal(name) => name.to_str().map(|s| s.to_string()),
                _ => None,
            })
            .collect();

        // Check if the last component is a filename like "mod.rs" or "lib.rs" or "main.rs"
        if let Some(last) = components.last() {
            if last == "mod.rs" || last == "lib.rs" || last == "main.rs" {
                components.pop(); // Remove "mod.rs", "lib.rs", or "main.rs"
            } else if let Some(stem) = Path::new(&last.clone())
                .file_stem()
                .and_then(|s| s.to_str())
            {
                // Replace the filename with its stem
                if let Some(last_mut) = components.last_mut() {
                    *last_mut = stem.to_string();
                }
            }
        }
        logical_path.extend(components);
    } else {
        // Fallback or error handling if strip_prefix fails
        // For now, just return ["crate"] as a basic fallback
        log::debug!(
            "Warning: Could not strip prefix '{}' from '{}'. Falling back to ['crate'].",
            crate_src_dir.display(),
            file_path.display()
        );
    }

    logical_path
}

use super::ParsedCodeGraph;

use {
    super::nodes::ModuleNode, // Moved ModuleNode import here
    crate::discovery::DiscoveryOutput,
    ploke_core::NodeId,
    rayon::prelude::*, // Import rayon traits
    std::sync::LazyLock,
    uuid::Uuid,
};

/// The names in `conditions` that the configuration cannot decide.
#[cfg(feature = "cfg_eval")]
fn undecided_names(
    active_cfg: &ActiveCfg,
    conditions: &[cfg_expr::Expression],
    decided: &Decided,
) -> BTreeSet<String> {
    let names = |condition| active_cfg.undecided(condition);
    let names = conditions.iter().flat_map(names);
    names.chain(decided.open.iter().cloned()).collect()
}

/// Also returns the words that `syn` 1 does not know, which are not in the file.
fn parse_file_syn1(content: &str) -> Result<(syn1::File, NewWords), syn::Error> {
    let parse = |content: &str| {
        syn1::parse_file(content)
            .map_err(|e| syn::Error::new(e.span(), format!("syn1 parse error: {}", e)))
    };
    let (known, new_words) = NewWords::blank(content, false);
    let file = match parse(&known) {
        Ok(file) => file,
        Err(error) => {
            let text = blank_cut_prefix(&known, shebang_of(&known));
            let tokens = text.as_deref().unwrap_or(&known).parse().ok();
            let named = tokens.and_then(unnamed_params::name_them);
            let file = named.and_then(|tokens| syn1::parse2(tokens).ok());
            return Ok((file.ok_or(error)?, new_words));
        }
    };
    let file = match blank_cut_prefix(&known, file.shebang.as_deref()) {
        Some(blanked) => parse(&blanked)?,
        None => file,
    };
    Ok((file, new_words))
}

/// Analyze a file using syn1 (for Rust 2015 edition)
fn open_file_syn1(
    (mut file, new_words): (syn1::File, NewWords),
    file_content: String,
    file_path: PathBuf,
    package_path: PackagePath,
    crate_namespace: Uuid,
    logical_module_path: Vec<String>,
    crate_context: &crate::discovery::CrateContext,
    line: Option<ModuleNodeId>,
    only_names: bool,
) -> Result<OpenFile, syn::Error> {
    use super::nodes::ModuleKind;

    if only_names {
        expand::keep_names_syn1(&mut file, &file_content);
    }
    let active_cfg = Arc::clone(&crate_context.cfg);
    let mut active = Active::new(&active_cfg, logical_module_path.clone(), None);
    cfg_attr::syn1_file::add_active_attributes(&mut file, &mut active)?;
    let decided = active.decided;
    if active_cfg.is_dependency()
        && !only_names
        && !attribute_processing_syn1::should_include_item(&file.attrs, &active_cfg)
    {
        file.items.clear();
    }
    let checked = supported_syntax::check_file_syn1(&file)?;
    let undecided_cfgs = undecided_names(&active_cfg, &checked.conditions, &decided);

    // Create VisitorState
    let mut state = state::VisitorState::new(
        crate_namespace,
        package_path,
        active_cfg,
        file_content.as_str().into(),
        true,
    );
    state.new_words = new_words;
    state.decided = decided;
    state.only_names = only_names;
    state.current_module_path = logical_module_path.clone();
    state.types.are_here = checked.has_type_calls;

    // Extract CFG strings using syn1
    let file_cfgs = attribute_processing_syn1::extract_cfg_strings(&file.attrs);
    state.current_scope_cfgs = file_cfgs.clone();
    let root_cfg_bytes = calculate_cfg_hash_bytes(&file_cfgs);

    // Generate root module ID
    let root_module_name = logical_module_path
        .last()
        .cloned()
        .unwrap_or_else(|| "crate".to_string());
    let root_module_parent_path: Vec<String> = logical_module_path
        .iter()
        .take(logical_module_path.len().saturating_sub(1))
        .cloned()
        .collect();

    let root_module_node_id = NodeId::generate_synthetic(
        crate_namespace,
        &state.current_file_path,
        &root_module_parent_path,
        &root_module_name,
        ItemKind::Module,
        line.map(|line| NodeId::Synthetic(line.as_any().uuid())),
        root_cfg_bytes.as_deref(),
    );

    // Determine visibility
    let root_visibility = if logical_module_path == ["crate"] {
        crate::parser::types::VisibilityKind::Public
    } else {
        crate::parser::types::VisibilityKind::Inherited
    };

    // Create root module info
    let root_module_info = ModuleNodeInfo {
        id: root_module_node_id,
        name: root_module_name,
        visibility: root_visibility,
        attributes: Vec::new(),
        docstring: None,
        imports: Vec::new(),
        exports: Vec::new(),
        path: logical_module_path.clone(),
        span: state.item_span(0..file_content.len()),
        tracking_hash: Some(state.generate_tracking_hash(&file.to_token_stream())),
        module_def: ModuleKind::FileBased {
            items: Vec::new(),
            file_path: file_path.clone(),
            file_hash: FileHash::from_bytes(file_content.as_bytes()),
            file_attrs: attribute_processing_syn1::extract_file_level_attributes(&file.attrs),
            file_docs: attribute_processing_syn1::extract_file_level_docstring(&file.attrs),
        },
        cfgs: file_cfgs,
    };

    state
        .code_graph
        .modules
        .push(ModuleNode::new(root_module_info));

    let root_module_pid: PrimaryNodeId = state.code_graph.modules[0].id.into();
    state
        .current_primary_defn_scope
        .push(root_module_pid.into());
    state.hide_names_of_file(&state.current_scope_cfgs.clone());

    // Create and run syn1 visitor
    let mut visitor = code_visitor_syn1::CodeVisitor::new(&mut state);
    syn1::visit::Visit::visit_file(&mut visitor, &file);

    drop(visitor);

    Ok(OpenFile {
        path: file_path,
        edition: Edition::E2015,
        state,
        undecided_cfgs,
        moved_code: Vec::new(),
    })
}

/// A parsed file whose macro calls may not be expanded yet.
pub(crate) struct OpenFile {
    path: PathBuf,
    /// Of the target that it belongs to.
    pub(in crate::parser) edition: Edition,
    pub(in crate::parser) state: VisitorState,
    /// See [`ParsedCodeGraph::undecided_cfgs`].
    undecided_cfgs: BTreeSet<String>,
    /// See [`expand::MovedCode`].
    moved_code: Vec<expand::MovedCode>,
}

impl OpenFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// `#![name]` at the start of the file.
    fn attribute(&self, name: &str) -> Option<&super::nodes::Attribute> {
        use super::nodes::ModuleKind;
        let root = self.state.code_graph.modules.first()?;
        let ModuleKind::FileBased { file_attrs, .. } = &root.module_def else {
            return None;
        };
        file_attrs.iter().find(|attribute| attribute.name == name)
    }

    pub(in crate::parser) fn has_attribute(&self, name: &str) -> bool {
        self.attribute(name).is_some()
    }

    /// `#![recursion_limit = "1024"]` in the root of a target.
    pub(in crate::parser) fn recursion_limit(&self) -> Option<usize> {
        let limit = self.attribute("recursion_limit")?;
        limit.value.as_ref()?.parse().ok()
    }

    /// A text is only needed while it is visited. Calls and definitions in it keep it for themselves.
    pub(in crate::parser) fn release_text(&mut self) {
        self.state.source = expand::Source::File("".into());
        self.state.text_start = 0;
    }

    pub(in crate::parser) fn add_undecided(&mut self, names: impl IntoIterator<Item = String>) {
        self.undecided_cfgs.extend(names);
    }

    pub(in crate::parser) fn settle_places(&mut self) {
        let restated = std::mem::take(&mut self.state.restated);
        let moved = restated.settle(&mut self.state.code_graph);
        self.moved_code.extend(moved);
    }

    pub(in crate::parser) fn move_code(&mut self) {
        for code in std::mem::take(&mut self.moved_code) {
            code.apply(&mut self.state.code_graph);
        }
    }

    pub(in crate::parser) fn take_entries(&mut self) -> Vec<expand::Entry> {
        std::mem::take(&mut self.state.entries)
    }

    pub(in crate::parser) fn procedural_macros(&self) -> impl Iterator<Item = expand::Procedural> {
        use super::expand::{NameKind, Procedural};
        use super::nodes::{MacroKind, ProcMacroKind};
        self.state.code_graph.macros.iter().filter_map(|node| {
            let MacroKind::ProcedureMacro { kind } = &node.kind else {
                return None;
            };
            let mut helpers = Vec::new();
            let kind = match kind {
                ProcMacroKind::Function => NameKind::Bang,
                ProcMacroKind::Attribute => NameKind::Attribute,
                ProcMacroKind::Derive => {
                    helpers = node.derive_helpers();
                    NameKind::Derive
                }
            };
            Some(Procedural {
                name: node.name_for_users()?.to_string(),
                kind,
                helpers,
            })
        })
    }

    pub(in crate::parser) fn outcome(&self, call: usize) -> &CallOutcome {
        &self.state.code_graph.macro_calls[call].outcome
    }

    pub(in crate::parser) fn set_outcome(&mut self, call: usize, outcome: CallOutcome) {
        self.state.code_graph.macro_calls[call].outcome = outcome;
    }

    /// See [`MacroCall::is_compared`](crate::parser::nodes::MacroCall::is_compared).
    pub(in crate::parser) fn set_compared(&mut self, call: usize) {
        self.state.code_graph.macro_calls[call].is_compared = true;
    }

    /// All calls in the brackets, or in the item of a derive, are of macros of `std`.
    pub(in crate::parser) fn set_without_impl(&mut self, call: usize) {
        self.state.code_graph.macro_calls[call].has_impl = false;
    }

    /// See [`attribute_processing::is_standard_macro`].
    pub(in crate::parser) fn is_standard_attribute(&self, call: usize) -> bool {
        let call = &self.state.code_graph.macro_calls[call];
        call.place.attribute_on().is_some() && attribute_processing::is_standard_macro(&call.path)
    }

    /// Takes these out of the list, and marks each attribute that can be a macro with what it is.
    pub(in crate::parser) fn settle_attributes(&mut self, no_macros: &expand::NoMacros) {
        let graph = &mut self.state.code_graph;
        let mut states: HashMap<AnyNodeId, Vec<(usize, AttributeState)>> = HashMap::new();
        for (on, index) in std::mem::take(&mut self.state.inert) {
            let states = states.entry(on).or_default();
            states.push((index, AttributeState::Inert));
        }
        for (call, recorded) in graph.macro_calls.iter().enumerate() {
            if let CallPlace::Attribute {
                on: Some(on),
                index,
                ..
            } = recorded.place
            {
                let state = no_macros.get(&call).copied();
                let state = state.unwrap_or(AttributeState::Macro);
                states.entry(on.into()).or_default().push((index, state));
            }
        }
        if !states.is_empty() {
            graph.for_each_attributes(|on, _, attributes| {
                // Two items that share an ID can have fewer. `check_unique` refuses the target then, and names both.
                for (index, state) in states.get(&on).into_iter().flatten() {
                    if let Some(attribute) = attributes.get_mut(*index) {
                        attribute.state = *state;
                    }
                }
            });
        }
        let mut index = 0..;
        let calls = &mut graph.macro_calls;
        calls.retain(|_| {
            !index
                .next()
                .is_some_and(|index| no_macros.contains_key(&index))
        });
    }

    fn close(mut self) -> ParsedCodeGraph {
        let left = self.take_entries().into_iter().rev().collect();
        let no_macros = self.visit_rest(left, &CallGap::TurnedOff);
        self.settle_attributes(&no_macros);
        let graph = self.state.code_graph;
        let mut parsed = ParsedCodeGraph::new(self.path, self.state.crate_namespace, graph);
        parsed.undecided_cfgs = self.undecided_cfgs;
        parsed
    }
}

/// What stands around a macro call, so what the call has to make.
#[derive(Clone, Copy)]
pub(crate) struct MadePlace {
    pub(crate) owner: MacroCallOwner,
    pub(crate) in_extern_block: bool,
}

/// Reads what a macro call made. All checks take a file, so a list that is not one of items is put into an
/// empty item of the kind that is around the call.
fn made_file(text: &str, place: MadePlace) -> syn::Result<syn::File> {
    use syn::parse::Parser as _;
    fn all<T: syn::parse::Parse>(input: syn::parse::ParseStream) -> syn::Result<Vec<T>> {
        let mut parts = Vec::new();
        while !input.is_empty() {
            parts.push(input.parse()?);
        }
        Ok(parts)
    }
    let around = match place.owner {
        _ if place.in_extern_block => {
            let mut around: syn::ItemForeignMod = syn::parse_quote!(
                extern "C" {}
            );
            around.items = all.parse_str(text)?;
            syn::Item::ForeignMod(around)
        }
        MacroCallOwner::Module(_) => return syn::parse_file(text),
        MacroCallOwner::Impl(_) => {
            let mut around: syn::ItemImpl = syn::parse_quote!(impl Around {});
            around.items = all.parse_str(text)?;
            syn::Item::Impl(around)
        }
        MacroCallOwner::Trait(_) => {
            let mut around: syn::ItemTrait = syn::parse_quote!(
                trait Around {}
            );
            around.items = all.parse_str(text)?;
            syn::Item::Trait(around)
        }
        MacroCallOwner::Initializer(_) | MacroCallOwner::Code(_) => {
            let mut block: syn::ExprBlock = syn::parse_quote!({});
            block.block.stmts = syn::Block::parse_within.parse_str(text)?;
            let mut around: syn::ItemConst = syn::parse_quote!(
                const _: () = {};
            );
            *around.expr = syn::Expr::Block(block);
            syn::Item::Const(around)
        }
    };
    Ok(syn::File {
        shebang: None,
        attrs: Vec::new(),
        items: vec![around],
    })
}

/// As [`made_file`], for edition 2015.
fn made_file_syn1(text: &str, place: MadePlace) -> syn1::Result<syn1::File> {
    let tokens: proc_macro2::TokenStream = text.parse()?;
    around_made_syn1(tokens.clone(), place).or_else(|error| {
        let named = match place.owner {
            MacroCallOwner::Trait(_) => unnamed_params::name_in_trait(tokens),
            _ => unnamed_params::name_them(tokens),
        };
        let file = named.and_then(|tokens| around_made_syn1(tokens, place).ok());
        file.ok_or(error)
    })
}

fn around_made_syn1(
    tokens: proc_macro2::TokenStream,
    place: MadePlace,
) -> syn1::Result<syn1::File> {
    use syn1::parse::Parser as _;
    fn all<T: syn1::parse::Parse>(input: syn1::parse::ParseStream) -> syn1::Result<Vec<T>> {
        let mut parts = Vec::new();
        while !input.is_empty() {
            parts.push(input.parse()?);
        }
        Ok(parts)
    }
    let around = match place.owner {
        _ if place.in_extern_block => {
            let mut around: syn1::ItemForeignMod = syn1::parse_quote!(
                extern "C" {}
            );
            around.items = all.parse2(tokens)?;
            syn1::Item::ForeignMod(around)
        }
        MacroCallOwner::Module(_) => return syn1::parse2(tokens),
        MacroCallOwner::Impl(_) => {
            let mut around: syn1::ItemImpl = syn1::parse_quote!(impl Around {});
            around.items = all.parse2(tokens)?;
            syn1::Item::Impl(around)
        }
        MacroCallOwner::Trait(_) => {
            let mut around: syn1::ItemTrait = syn1::parse_quote!(
                trait Around {}
            );
            around.items = all.parse2(tokens)?;
            syn1::Item::Trait(around)
        }
        MacroCallOwner::Initializer(_) | MacroCallOwner::Code(_) => {
            let mut block: syn1::ExprBlock = syn1::parse_quote!({});
            block.block.stmts = syn1::Block::parse_within.parse2(tokens)?;
            let mut around: syn1::ItemConst = syn1::parse_quote!(
                const _: () = {};
            );
            *around.expr = syn1::Expr::Block(block);
            syn1::Item::Const(around)
        }
    };
    Ok(syn1::File {
        shebang: None,
        attrs: Vec::new(),
        items: vec![around],
    })
}

/// Visits what a macro call made, or a piece of a text that has waited. The state of `file` has to stand at the call.
#[cfg(feature = "cfg_eval")]
pub(crate) fn visit_made_items(
    file: &mut OpenFile,
    text: &str,
    place: MadePlace,
) -> Result<(), syn::Error> {
    let state = &mut file.state;
    let active_cfg = Arc::clone(&state.active_cfg);
    let made_syn1 = match file.edition {
        Edition::E2015 => {
            new_words::refuse_c_strings(text)?;
            let (known, new_words) = NewWords::blank(text, place.in_extern_block);
            match made_file_syn1(&known, place) {
                Ok(made) => Some((made, new_words)),
                // As in `open_file`.
                Err(_) if made_file(text, place).is_ok() => None,
                Err(error) => {
                    return Err(syn::Error::new(proc_macro2::Span::call_site(), error));
                }
            }
        }
        _ => None,
    };
    let mut active = Active::new(
        &active_cfg,
        state.current_module_path.clone(),
        Some(&state.decided),
    );
    let checked = if let Some((mut made, new_words)) = made_syn1 {
        cfg_attr::syn1_file::add_active_attributes(&mut made, &mut active)?;
        state.decided.replace(active.decided);
        let checked = supported_syntax::check_file_syn1(&made)?;
        state.types.are_here = checked.has_type_calls;
        state.new_words = new_words;
        let mut visitor = code_visitor_syn1::CodeVisitor::new(state);
        visitor.visit_made(&made, place);
        checked
    } else {
        let blanked = active_cfg.is_std().then(|| blank(text).0);
        let mut made = made_file(blanked.as_deref().unwrap_or(text), place)?;
        cfg_attr::syn2_file::add_active_attributes(&mut made, &mut active)?;
        state.decided.replace(active.decided);
        let checked = supported_syntax::check_file_for(&active_cfg, &made)?;
        state.types.are_here = checked.has_type_calls;
        code_visitor::CodeVisitor::new(state).visit_made(&made, place);
        checked
    };
    let undecided = undecided_names(&active_cfg, &checked.conditions, &file.state.decided);
    file.undecided_cfgs.extend(undecided);
    Ok(())
}

/// Analyze a single file for Phase 2 (UUID Path) - The Worker Function
/// Receives context from analyze_files_parallel.
#[cfg(feature = "cfg_eval")]
#[instrument(target = TRACE_TARGET_INVARIANTS, skip(crate_context), fields(root_module_name), name = "index/parse/file")]
fn open_file(
    file_path: PathBuf,
    package_path: PackagePath,
    crate_namespace: Uuid,            // Context passed from caller
    logical_module_path: Vec<String>, // NEW: The derived logical path for this file
    crate_context: &crate::discovery::CrateContext,
    edition: Edition,
    line: Option<ModuleNodeId>, // See `resolve::readings`
    only_names: bool,           // Of a dependency, see `expand::keep_names`
) -> Result<OpenFile, syn::Error> {
    // Consider a more specific Phase2Error later

    use super::nodes::ModuleKind;
    use attribute_processing::{
        extract_cfg_strings, // NEW: Import raw string extractor
        extract_file_level_attributes,
        extract_file_level_docstring,
        // Removed parse_and_combine_cfgs_from_attrs import
    };

    let reading = tracing::info_span!("index/parse/file/read").entered();
    let file_content = std::fs::read_to_string(&file_path).map_err(|e| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("Failed to read file {}: {}", file_path.display(), e),
        )
    })?;

    let file_hash = FileHash::from_bytes(file_content.as_bytes());
    let file_content = match crate_context.cfg.is_std() {
        true => blank(&file_content).0,
        false => file_content,
    };
    drop(reading);
    let parsing = tracing::info_span!("index/parse/file/syn").entered();

    // Check edition for dual-syn dispatch
    if edition == Edition::E2015 {
        new_words::refuse_c_strings(&file_content)?;
        match parse_file_syn1(&file_content) {
            // `syn` 1 does not know syntax that came to all editions later, such as `impl Tr + use<T>`.
            Err(_) if syn::parse_file(&file_content).is_ok() => {}
            // Use syn1 for Rust 2015 edition (handles bare trait objects)
            parsed => {
                return open_file_syn1(
                    parsed?,
                    file_content,
                    file_path,
                    package_path,
                    crate_namespace,
                    logical_module_path,
                    crate_context,
                    line,
                    only_names,
                );
            }
        }
    }

    // Use syn2 for Rust 2018+ editions, and for what only it can read
    let (mut file, mut legacy_rewrite) =
        try_parse_file_with_legacy_keyword_fallback(&file_content, crate_context, edition)?;
    if let Some(blanked) = blank_cut_prefix(&file_content, file.shebang.as_deref()) {
        (file, legacy_rewrite) =
            try_parse_file_with_legacy_keyword_fallback(&blanked, crate_context, edition)?;
    }
    drop(parsing);
    let conditions = tracing::info_span!("index/parse/file/cfg").entered();
    if only_names {
        expand::keep_names(&mut file, &file_content);
    }
    #[cfg(not(feature = "convert_keyword_2015"))]
    let _ = &legacy_rewrite;
    let active_cfg = Arc::clone(&crate_context.cfg);
    let mut active = Active::new(&active_cfg, logical_module_path.clone(), None);
    cfg_attr::syn2_file::add_active_attributes(&mut file, &mut active)?;
    let decided = active.decided;
    // `#![cfg(..)]` at the start of the file. In a package of the user the items stay, with the condition on the module.
    if (active_cfg.is_std() || active_cfg.is_dependency() && !only_names)
        && !attribute_processing::should_include_item(&file.attrs, &active_cfg)
    {
        file.items.clear();
    }
    let checked = supported_syntax::check_file_for(&active_cfg, &file)?;
    let undecided_cfgs = undecided_names(&active_cfg, &checked.conditions, &decided);
    drop(conditions);

    // 1. Create VisitorState with the provided context
    let mut state = state::VisitorState::new(
        crate_namespace,
        package_path,
        active_cfg,
        file_content.as_str().into(),
        edition == Edition::E2015,
    );
    state.decided = decided;
    state.only_names = only_names;
    // Set the correct initial module path for the visitor
    state.current_module_path = logical_module_path.clone();
    // Not in a text that was rewritten: the places of the calls are not those in the file.
    state.types.are_here = checked.has_type_calls && legacy_rewrite.is_none();

    // Extract raw file-level CFG strings (#![cfg(...)])
    let file_cfgs = extract_cfg_strings(&file.attrs);
    // Set the initial scope CFGs for the visitor state
    state.current_scope_cfgs = file_cfgs.clone();
    // Hash the file-level CFG strings for the root module ID
    let root_cfg_bytes = calculate_cfg_hash_bytes(&file_cfgs);

    // 2. Generate root module ID using the derived logical path context AND CFG context
    let root_module_name = logical_module_path
        .last()
        .cloned()
        .unwrap_or_else(|| "crate".to_string()); // Use last segment as name, fallback to "crate"
    let root_module_parent_path: Vec<String> = logical_module_path
        .iter()
        .take(logical_module_path.len().saturating_sub(1)) // Get parent path segments
        .cloned()
        .collect();

    let root_module_node_id = NodeId::generate_synthetic(
        crate_namespace,
        &state.current_file_path,
        &root_module_parent_path, // Use parent path for ID generation context
        &root_module_name,
        ItemKind::Module, // Pass correct ItemKind
        line.map(|line| NodeId::Synthetic(line.as_any().uuid())), // The first reading has no parent
        root_cfg_bytes.as_deref(), // Pass hashed file-level CFG bytes
    );
    // #[cfg(test)]
    debug_file_module_id_gen(
        crate_namespace,
        state.current_file_path.as_path(),
        &root_module_parent_path,
        &root_module_name,
        ItemKind::Module,
        None,
        root_cfg_bytes.as_deref(),
    );

    // 3. Create the root module node using the derived path and name
    // Determine visibility: Public only for crate root (main.rs/lib.rs), Inherited otherwise
    let root_visibility = if logical_module_path == ["crate"] {
        crate::parser::types::VisibilityKind::Public
    } else {
        crate::parser::types::VisibilityKind::Inherited
    };

    let root_module_info = ModuleNodeInfo {
        id: root_module_node_id,
        name: root_module_name,      // Use derived name
        visibility: root_visibility, // Use determined visibility
        attributes: Vec::new(),
        docstring: None,
        imports: Vec::new(),
        exports: Vec::new(),
        path: logical_module_path.clone(), // Use derived path
        span: state.item_span(0..file_content.len()),
        tracking_hash: Some(state.generate_tracking_hash(&file.to_token_stream())),
        module_def: ModuleKind::FileBased {
            items: Vec::new(),
            file_path: file_path.clone(),
            file_hash,
            file_attrs: extract_file_level_attributes(&file.attrs), // Non-CFG attributes
            file_docs: extract_file_level_docstring(&file.attrs),
            // cfgs removed from here, belongs on ModuleNode
        },
        cfgs: file_cfgs, // Store raw file-level CFGs on the ModuleNode
    };

    state
        .code_graph
        .modules
        .push(ModuleNode::new(root_module_info));

    let root_module_pid: PrimaryNodeId = state.code_graph.modules[0].id.into();

    // Default parent scope for top-level items visited next.
    state
        .current_primary_defn_scope
        .push(root_module_pid.into());
    state.hide_names_of_file(&state.current_scope_cfgs.clone());

    // 4. Create and run the visitor
    let mut visitor = code_visitor::CodeVisitor::new(&mut state);
    visitor.visit_file(&file);

    #[cfg(feature = "temp_target")]
    debug_relationships(&visitor);

    #[cfg(not(feature = "validate"))]
    log::trace!(target: "parse_target", "parsing target: {}
validate_unique_rels = {}", file_path.display(), &visitor.validate_unique_rels());
    #[cfg(feature = "validate")]
    log::trace!(target: "parse_target", "parsing target: {}
validate_unique_rels = <deferred>", file_path.display());
    // Release the mutable borrow on `state` held by `visitor` before any validation-time
    // graph normalization.
    drop(visitor);
    #[cfg(feature = "convert_keyword_2015")]
    if let Some(rewrite) = legacy_rewrite {
        // The positions of the calls are those of the rewritten text.
        state
            .entries
            .retain(|entry| !matches!(entry, expand::Entry::Call(_)));
        traced_normalize_rewritten_graph(
            &mut state.code_graph,
            &rewrite.insertion_points,
            &file_path,
        );
    }
    #[cfg(feature = "validate")]
    {
        if !state.code_graph.validate_unique_rels() {
            let _ = emit_json_diagnostic(
                "analyze_file_phase2_validate_unique_rels_failed",
                &serde_json::json!({
                    "function": "analyze_file_phase2",
                    "file_path": file_path.display().to_string(),
                    "relation_count": state.code_graph.relations.len(),
                    "module_count": state.code_graph.modules.len(),
                }),
            );
        }
        assert!(state.code_graph.validate_unique_rels());
    }

    // let module_ids: Vec<NodeId> = state.code_graph.modules.iter().map(|m| m.id).collect();
    // for module_id in module_ids {
    //     if module_id != root_module_id {
    //         state.code_graph.relations.push(Relation {
    //             source: root_module_id,
    //             target: module_id,
    //             kind: crate::parser::relations::RelationKind::Contains,
    //         });
    //     }
    // }

    Ok(OpenFile {
        path: file_path,
        edition,
        state,
        undecided_cfgs,
        moved_code: Vec::new(),
    })
}

/// Parses one file by itself. What its macro calls make is not in the graph.
#[cfg(feature = "cfg_eval")]
pub fn analyze_file_phase2(
    file_path: PathBuf,
    package_path: PackagePath,
    crate_namespace: Uuid,
    logical_module_path: Vec<String>,
    crate_context: &crate::discovery::CrateContext,
) -> Result<ParsedCodeGraph, syn::Error> {
    let edition = crate_context.edition_of(&file_path);
    let file = open_file(
        file_path,
        package_path,
        crate_namespace,
        logical_module_path,
        crate_context,
        edition,
        None,
        false,
    );
    file.map(|file| file.close())
}

/// Analyze a single file for Phase 2 (UUID Path) - The Worker Function
/// Receives context from analyze_files_parallel.
#[cfg(not(feature = "cfg_eval"))]
pub fn analyze_file_phase2(
    file_path: PathBuf,
    package_path: PackagePath,
    crate_namespace: Uuid,            // Context passed from caller
    logical_module_path: Vec<String>, // NEW: The derived logical path for this file
) -> Result<ParsedCodeGraph, syn::Error> {
    // Consider a more specific Phase2Error later

    use super::nodes::ModuleKind;
    use attribute_processing::{
        extract_cfg_strings, // NEW: Import raw string extractor
        extract_file_level_attributes,
        extract_file_level_docstring,
        // Removed parse_and_combine_cfgs_from_attrs import
    };

    let file_content = std::fs::read_to_string(&file_path).map_err(|e| {
        syn::Error::new(
            proc_macro2::Span::call_site(),
            format!("Failed to read file {}: {}", file_path.display(), e),
        )
    })?;
    let mut file = syn::parse_file(&file_content)?;
    if let Some(blanked) = blank_cut_prefix(&file_content, file.shebang.as_deref()) {
        file = syn::parse_file(&blanked)?;
    }
    supported_syntax::check_file(&file)?;

    // 1. Create VisitorState with the provided context
    let mut state = state::VisitorState::new(crate_namespace, package_path);
    // Set the correct initial module path for the visitor
    state.current_module_path = logical_module_path.clone();

    // Extract raw file-level CFG strings (#![cfg(...)])
    let file_cfgs = extract_cfg_strings(&file.attrs);
    // Set the initial scope CFGs for the visitor state
    state.current_scope_cfgs = file_cfgs.clone();
    // Hash the file-level CFG strings for the root module ID
    let root_cfg_bytes = calculate_cfg_hash_bytes(&file_cfgs);

    // 2. Generate root module ID using the derived logical path context AND CFG context
    let root_module_name = logical_module_path
        .last()
        .cloned()
        .unwrap_or_else(|| "crate".to_string()); // Use last segment as name, fallback to "crate"
    let root_module_parent_path: Vec<String> = logical_module_path
        .iter()
        .take(logical_module_path.len().saturating_sub(1)) // Get parent path segments
        .cloned()
        .collect();

    let root_module_node_id = NodeId::generate_synthetic(
        crate_namespace,
        &state.current_file_path,
        &root_module_parent_path, // Use parent path for ID generation context
        &root_module_name,
        ItemKind::Module,          // Pass correct ItemKind
        None,                      // Root module has no parent scope ID within the file context
        root_cfg_bytes.as_deref(), // Pass hashed file-level CFG bytes
    );
    // #[cfg(test)]
    debug_file_module_id_gen(
        crate_namespace,
        state.current_file_path.as_path(),
        &root_module_parent_path,
        &root_module_name,
        ItemKind::Module,
        None,
        root_cfg_bytes.as_deref(),
    );

    // 3. Create the root module node using the derived path and name
    // Determine visibility: Public only for crate root (main.rs/lib.rs), Inherited otherwise
    let root_visibility = if logical_module_path == ["crate"] {
        crate::parser::types::VisibilityKind::Public
    } else {
        crate::parser::types::VisibilityKind::Inherited
    };

    let root_module_info = ModuleNodeInfo {
        id: root_module_node_id,
        name: root_module_name,      // Use derived name
        visibility: root_visibility, // Use determined visibility
        attributes: Vec::new(),
        docstring: None,
        imports: Vec::new(),
        exports: Vec::new(),
        path: logical_module_path.clone(), // Use derived path
        span: state.item_span(0..file_content.len()),
        tracking_hash: Some(state.generate_tracking_hash(&file.to_token_stream())),
        module_def: ModuleKind::FileBased {
            items: Vec::new(),
            file_path: file_path.clone(),
            file_hash: FileHash::from_bytes(file_content.as_bytes()),
            file_attrs: extract_file_level_attributes(&file.attrs), // Non-CFG attributes
            file_docs: extract_file_level_docstring(&file.attrs),
            // cfgs removed from here, belongs on ModuleNode
        },
        cfgs: file_cfgs, // Store raw file-level CFGs on the ModuleNode
    };

    state
        .code_graph
        .modules
        .push(ModuleNode::new(root_module_info));

    let root_module_pid: PrimaryNodeId = state.code_graph.modules[0].id.into();

    // Default parent scope for top-level items visited next.
    state
        .current_primary_defn_scope
        .push(root_module_pid.into());
    state.hide_names_of_file(&state.current_scope_cfgs.clone());

    // 4. Create and run the visitor
    let mut visitor = code_visitor::CodeVisitor::new(&mut state);
    visitor.visit_file(&file);

    #[cfg(feature = "temp_target")]
    debug_relationships(&visitor);

    #[cfg(feature = "validate")]
    {
        if !visitor.validate_unique_rels() {
            let _ = emit_json_diagnostic(
                "analyze_file_phase2_validate_unique_rels_failed",
                &serde_json::json!({
                    "function": "analyze_file_phase2",
                    "file_path": file_path.display().to_string(),
                    "relation_count": state.code_graph.relations.len(),
                    "module_count": state.code_graph.modules.len(),
                }),
            );
        }
        assert!(&visitor.validate_unique_rels());
    }

    // let module_ids: Vec<NodeId> = state.code_graph.modules.iter().map(|m| m.id).collect();
    // for module_id in module_ids {
    //     if module_id != root_module_id {
    //         state.code_graph.relations.push(Relation {
    //             source: root_module_id,
    //             target: module_id,
    //             kind: crate::parser::relations::RelationKind::Contains,
    //         });
    //     }
    // }

    Ok(ParsedCodeGraph::new(
        file_path,
        crate_namespace,
        state.code_graph,
    ))
}

// TODO: Figure out how to get the test cfg working correctly
// #[cfg(test)]
fn debug_file_module_id_gen(
    crate_namespace: uuid::Uuid,
    file_path: &std::path::Path,
    relative_path: &[String],
    item_name: &str,
    item_kind: ItemKind, // Use ItemKind from this crate
    parent_scope_id: Option<NodeId>,
    cfg_bytes: Option<&[u8]>,
) {
    use log::debug;

    use crate::utils::logging::LOG_TEST_ID_REGEN;

    if let Ok(debug_target_item) = std::env::var("ID_REGEN_TARGET") {
        if log::log_enabled!(target: LOG_TEST_ID_REGEN, log::Level::Debug)
            && debug_target_item == item_name
        // allow for filtering by command env variable
        {
            // Check if specific log is enabled
            debug!(target: LOG_TEST_ID_REGEN, "{:=^60}", " FileBased Id Generation ".log_header());
            debug!(target: LOG_TEST_ID_REGEN,
                "  Inputs for '{}' ({}):\n    crate_namespace: {}\n    file_path: {}\n    relative_path: {}\n    item_name: {}\n    item_kind: {}\n    parent_scope_id: {}\n    cfg_bytes: {}\n",
                item_name.log_name(), // item name being processed by visitor
                item_kind.log_comment_debug(),
                crate_namespace,
                file_path.as_os_str().log_comment_debug(),
                relative_path.log_path_debug(), // This is the 'relative_path' for the item's ID context
                item_name.log_name(),
                item_kind.log_comment_debug(),
                parent_scope_id.log_id_debug(), // The actual parent_scope_id used by visitor
                cfg_bytes.log_comment_debug() // The actual cfg_bytes used by visitor
            );
        }
    }
}

#[allow(dead_code, reason = "Useful for debugging")]
fn debug_relationships(visitor: &CodeVisitor<'_>) {
    let unique_rels = visitor.relations().iter().fold(Vec::new(), |mut acc, r| {
        if !acc.contains(r) {
            acc.push(*r)
        }
        acc
    });
    let has_duplicate = unique_rels.len() == visitor.relations().len();
    log::debug!(target: "temp",
        "{} {} {}: {} | {}: {} | {}: {}",
        "Relations are unique?".log_header(),
        if has_duplicate {
            "Yes!".log_spring_green().bold()
        } else {
            "NOOOO".log_error()
        },
        "Unique".log_step(),
        unique_rels.len().to_string().log_magenta_debug(),
        "Total".log_step(),
        visitor.relations().len().to_string().log_magenta_debug(),
        "Difference".log_step(),
        (visitor.relations().len() - unique_rels.len() ).to_string().log_magenta_debug(),
    );
    // Update HashMap key type to SyntacticRelation
    let rel_map: HashMap<SyntacticRelation, usize> =
        visitor
            .relations()
            .iter()
            .copied()
            .fold(HashMap::new(), |mut hmap, r| {
                match hmap.entry(r) {
                    std::collections::hash_map::Entry::Occupied(mut occupied_entry) => {
                        let existing_count = occupied_entry.get();
                        occupied_entry.insert(existing_count + 1);
                    }
                    std::collections::hash_map::Entry::Vacant(vacant_entry) => {
                        vacant_entry.insert(1);
                    }
                };
                hmap
            });
    for (rel, count) in rel_map {
        if count > 1 {
            // Use the helper methods to get base NodeIds for logging
            log::debug!(target: LOG_TARGET_RELS,
                "{} | {}: {} | {}", // Log the full relation variant for kind info
                "Duplicate!".log_header(),
                "Count".log_step(),
                count.to_string().log_error(),
                rel, // Log the whole enum variant
            );
        }
    }
}

/// The threads that parse and look up names in code. Both call themselves for each level of nesting, and a debug build
/// takes about 50 KB for one, so the usual 2 MB overflow on the types of `typenum`. This is enough for more than
/// 1,000 levels. Memory that a thread does not use is only reserved.
static PARSE_THREADS: LazyLock<Result<rayon::ThreadPool, rayon::ThreadPoolBuildError>> =
    LazyLock::new(|| {
        let threads = rayon::ThreadPoolBuilder::new().stack_size(64 * 1024 * 1024);
        threads.build()
    });

/// See [`PARSE_THREADS`].
pub(crate) fn parse_threads() -> Result<&'static rayon::ThreadPool, SynParserError> {
    PARSE_THREADS.as_ref().map_err(|error| {
        let reason = format!("cannot start the threads that parse: {error}");
        SynParserError::InternalState(reason)
    })
}

/// What `of` gives for each of `all`, in the same order. The calls run at the same time on the threads that parse, which are as
/// many as the computer has. They begin in the order of `all`, each when a thread has nothing begun, so little is held at once.
pub fn in_parallel<T: Send, R: Send>(
    all: Vec<T>,
    of: impl Fn(T) -> R + Send + Sync,
) -> Result<Vec<R>, SynParserError> {
    let all = all.into_iter().enumerate().par_bridge();
    let mut given: Vec<_> =
        parse_threads()?.install(|| all.map(|(at, one)| (at, of(one))).collect());
    given.sort_unstable_by_key(|(at, _)| *at);
    Ok(given.into_iter().map(|(_, given)| given).collect())
}

/// Runs something that reads Rust text. `proc_macro2` keeps each text until the thread ends, and these threads
/// do not end, so the texts are dropped after it. No span may be used after that: nodes and errors hold
/// positions as numbers.
///
/// While a thread waits for others, such as those that help to hash a large file, it can begin to read another
/// text. So only the end of the outermost call drops them.
pub(crate) fn with_texts<T>(read: impl FnOnce() -> T) -> T {
    thread_local! {
        static DEPTH: Cell<usize> = const { Cell::new(0) };
    }
    struct Reading;
    impl Drop for Reading {
        fn drop(&mut self) {
            DEPTH.set(DEPTH.get() - 1);
            if DEPTH.get() == 0 {
                proc_macro2::extra::invalidate_current_thread_spans();
            }
        }
    }
    DEPTH.set(DEPTH.get() + 1);
    let _reading = Reading;
    read()
}

/// Process multiple files in parallel using rayon
///
/// Takes DiscoveryOutput and distributes work to analyze_file_phase2.
#[instrument(skip_all, fields(crate_count = discovery_output.crate_contexts.len()), name = "index/parse/files")]
pub fn analyze_files_parallel(
    discovery_output: &DiscoveryOutput, // Takes output from Phase 1
    _num_workers: usize, // May not be directly used if relying on rayon's default pool size
) -> Vec<Result<ParsedCodeGraph, SynParserError>> {
    let known = expand::KnownPackages::default();
    let scan = known.scan();
    analyze_files(discovery_output, &scan)
}

/// [`analyze_files_parallel`] as a part of a scan that can know packages already.
pub(crate) fn analyze_files(
    discovery_output: &DiscoveryOutput,
    scan: &expand::Scan,
) -> Vec<Result<ParsedCodeGraph, SynParserError>> {
    // Adjust error type if needed

    log::debug!(target: "crate_context",
        // Temporary debug print
        "Starting Phase 2 Parallel Parse for {} crates...",
        discovery_output.crate_contexts.len()
    );

    let threads = match parse_threads() {
        Ok(threads) => threads,
        Err(error) => return vec![Err(error)],
    };
    let contexts = &discovery_output.crate_contexts;
    let parsed_results: Vec<Result<ParsedCodeGraph, SynParserError>> = threads.install(|| {
        let contexts = contexts.values().par_bridge();
        let parse = |context| {
            parse_package(
                context,
                &scan.packages_of(context),
                scan.std_record(context),
            )
        };
        contexts.flat_map(parse).collect()
    });

    let crate_count = parsed_results
        .iter()
        .filter_map(|pr| pr.as_ref().ok())
        .filter_map(|pr| pr.crate_context.as_ref())
        .inspect(|pr| {
            log::trace!(target: "crate_context", "root graph contains files: {:#?}", pr);
        })
        .count();
    if crate_count != 1 {
        log::trace!(target: "crate_context", "total crate count of graphs with crate_context: {}", crate_count);
    }
    // NOTE:2025-12-26
    // Commenting out the below so this function will not panic on finding a crate_context, as in
    // the case of an error in the syntax of the `lib.rs` for the target crate.
    // .find(|pr| pr.crate_context.is_some());
    // .expect("At least one crate must carry the context");
    // log::trace!(target: "crate_context", "root graph contains files: {:#?}", root_graph.crate_context);

    parsed_results
}

/// Reads one package by itself, with macros from `packages`. For a record of it, which is made on top of that of the
/// standard library, so the package gets none of its own.
pub(crate) fn read_package(
    context: &CrateContext,
    packages: &expand::Packages,
) -> Result<crate::ParserOutput, SynParserError> {
    let parsed = parse_threads()?.install(|| parse_package(context, packages, Ok(None)));
    let files = crate::ParsedFiles::collect(parsed)?.all_parsed()?;
    crate::merge_parsed_files(files)
}

/// Parses the files of a package.
fn parse_package(
    crate_context: &CrateContext,
    packages: &expand::Packages,
    std: Result<Option<UsedStd>, expand::UnreadFile>,
) -> Vec<Result<ParsedCodeGraph, SynParserError>> {
    let inputs = build_parse_inputs(crate_context);
    let mut expansion = cfg!(feature = "expand_macros")
        .then(|| expand::Expansion::new(crate_context, packages, None));
    let OpenPackage {
        mut files,
        found,
        read_modules,
        errors,
    } = open_package(crate_context, inputs, expansion.as_mut());
    if let Some(expansion) = expansion {
        let _expanding = tracing::info_span!("index/parse/expand").entered();
        expansion.finish(&mut files);
    }

    let mut context = crate_context.clone();
    let downloaded = packages.library_names(crate_context);
    context.library_names.extend(downloaded);
    context.packages = Some(packages.dependencies_of(&context));
    context.unread_files = packages.unread_files();
    let std = std.unwrap_or_else(|unread| {
        context.unread_files.push(unread);
        None
    });
    context.features_in_build = Some(packages.features_in_build(&context));
    context.read_also(found);
    context.read_with(std);
    let mut parsed: Vec<_> = errors.into_iter().map(Err).collect();
    parsed.extend(files.into_iter().zip(read_modules).map(|(file, modules)| {
        let mut file = file.close();
        file.read_modules = modules;
        Ok(file)
    }));
    let roots: HashSet<&Path> = context.targets.iter().map(|target| &*target.root).collect();
    for file in parsed.iter_mut().flatten() {
        let module = file.modules().first();
        let is_copy = module.is_some_and(|module| file.read_modules.is_copy(module.id));
        if !is_copy && roots.contains(file.file_path.as_path()) {
            file.crate_context = Some(context.clone());
        }
    }
    parsed
}

/// The macros of a package that another one depends on. Only the files that its library leads to are read, and
/// their nodes are not kept.
pub(crate) fn read_macros(
    package: &CrateContext,
    packages: &expand::Packages,
    as_dependency: expand::AsDependency,
) -> expand::Names {
    let roots = package.targets.iter().map(|target| ParseInput {
        logical_path: guessed_module_path(&package.root_path, &target.root),
        file_path: target.root.clone(),
        edition: target.edition,
        is_optional: true,
        wanted: None,
    });
    let mut expansion = expand::Expansion::new(package, packages, Some(as_dependency));
    let mut opened = open_package(package, roots.collect(), Some(&mut expansion));
    let mut names = expansion.finish(&mut opened.files);
    if let Some(error) = opened.errors.first() {
        names.note_error(error.to_string());
    }
    names
}

struct OpenPackage {
    files: Vec<OpenFile>,
    /// Those that `mod` lines name and that were not in the inputs.
    found: Vec<PathBuf>,
    /// By file. Empty for a dependency, whose files are read once each.
    read_modules: Vec<ReadModules>,
    errors: Vec<SynParserError>,
}

/// Opens files of a package, then those that their `mod` lines name and that are not in `inputs`: discovery does
/// not look outside `src`, `tests`, `examples` and `benches`. Files outside the package are not read. Without
/// an `expansion`, macro calls stay as they are.
fn open_package(
    crate_context: &CrateContext,
    inputs: Vec<ParseInput>,
    mut expansion: Option<&mut expand::Expansion>,
) -> OpenPackage {
    let needed = inputs.iter().filter(|input| !input.is_optional);
    let needed: HashSet<PathBuf> = needed.map(|input| input.file_path.normalize()).collect();
    let mut known: HashSet<PathBuf> = HashSet::new();
    let mut groups = by_edition(crate_context, inputs).into_iter();
    let mut next_group = |known: &mut HashSet<PathBuf>| {
        let groups = groups.by_ref().map(|mut group| {
            group.retain(|input| known.insert(input.file_path.normalize()));
            group
        });
        { groups }
            .find(|group| !group.is_empty())
            .unwrap_or_default()
    };
    let mut inputs = next_group(&mut known);
    let package = match crate_context.cfg.std() {
        Some(std) => std.folder().normalize(),
        None => crate_context.root_path.normalize(),
    };
    let only_names = expansion
        .as_ref()
        .is_some_and(|expansion| expansion.is_of_dependency());
    let mut found = Vec::new();
    let mut errors = Vec::new();
    let mut open: Vec<OpenFile> = Vec::new();
    // Only the names of macros count in a dependency. They are looked up from each `mod` line all the same.
    let mut readings = (!only_names).then(|| Readings::new(roots_in_order(crate_context)));
    while !inputs.is_empty() {
        let round: Vec<_> = inputs
            .into_par_iter()
            .map(|input| {
                let (file, wanted) = (input.file_path.clone(), input.wanted.clone());
                let opened = with_place(&file, || {
                    with_texts(|| parse_input(crate_context, input, only_names))
                });
                (wanted, opened)
            })
            .collect();
        let first = open.len();
        for (wanted, file) in round {
            match (file, wanted, &mut readings) {
                (Ok(mut file), wanted, readings) => {
                    file.release_text();
                    if expansion.is_none() {
                        let left = file.take_entries().into_iter().rev().collect();
                        file.visit_rest(left, &CallGap::TurnedOff);
                    }
                    if let Some(readings) = readings {
                        let line = wanted.map(|wanted| wanted.line);
                        readings.add(file.path(), &file.state.code_graph, line);
                    }
                    open.push(file)
                }
                (Err(error), Some(wanted), Some(readings)) => readings.add_unparsed(wanted, error),
                (Err(error), ..) => errors.push(error),
            }
        }
        let named_by = |files: &[OpenFile],
                        wanted: Option<BTreeSet<PathBuf>>,
                        known: &HashSet<PathBuf>,
                        errors: &mut Vec<SynParserError>| {
            let mut named = BTreeMap::new();
            for file in files {
                match declared_files(&file.state.code_graph) {
                    Ok(files) => {
                        for path in files {
                            named.entry(path).or_insert(file.edition);
                        }
                    }
                    Err(error) => errors.push(error.into()),
                }
            }
            named.retain(|file, _| {
                let is_wanted = wanted.as_ref().is_none_or(|wanted| wanted.contains(file));
                is_wanted && file.starts_with(&package) && !known.contains(file) && file.is_file()
            });
            named
        };
        // What a call makes can have a `mod` line too, so all is done again after each time that calls are expanded.
        let mut has_expanded = false;
        inputs = loop {
            let named = match &expansion {
                Some(expansion) if has_expanded => {
                    let wanted = expansion.wanted_files();
                    named_by(&open, wanted, &known, &mut errors)
                }
                // Its expansion says which files it wants.
                Some(expansion) if expansion.is_of_dependency() => BTreeMap::new(),
                _ => named_by(&open[first..], None, &known, &mut errors),
            };
            if !named.is_empty() {
                found.extend(named.keys().cloned());
                known.extend(named.keys().cloned());
                let named = named.into_iter().map(|(file_path, edition)| ParseInput {
                    logical_path: guessed_module_path(&crate_context.root_path, &file_path),
                    is_optional: !needed.contains(&file_path),
                    wanted: None,
                    file_path,
                    edition,
                });
                break named.collect();
            }
            let followed = readings
                .as_mut()
                .map(|readings| readings.follow(|number| &open[number].state.code_graph));
            let (wanted, has_new) = match followed.transpose() {
                Ok(followed) => followed.unwrap_or_default(),
                Err(error) => {
                    errors.push(error.into());
                    break Vec::new();
                }
            };
            if !wanted.is_empty() {
                let again = wanted.into_iter().map(|wanted| {
                    let first = &open[wanted.first];
                    ParseInput {
                        logical_path: first.state.code_graph.modules[0].path.clone(),
                        file_path: first.path().to_path_buf(),
                        edition: open[wanted.from].edition,
                        is_optional: true,
                        wanted: Some(wanted),
                    }
                });
                break again.collect();
            }
            let Some(expansion) = expansion.as_mut() else {
                break Vec::new();
            };
            let goes_on = match has_expanded && !has_new {
                true => expansion.give_up_waiting(&mut open, readings.as_ref()),
                false => Ok(true),
            };
            let advanced = match goes_on {
                Ok(true) => tracing::info_span!("index/parse/expand")
                    .in_scope(|| expansion.advance(&mut open, readings.as_ref())),
                Ok(false) => break Vec::new(),
                Err(error) => Err(error),
            };
            if let Err(error) = advanced {
                errors.push(error.into());
                break Vec::new();
            }
            has_expanded = true;
        };
        if inputs.is_empty() {
            inputs = next_group(&mut known);
        }
    }
    OpenPackage {
        read_modules: readings.map_or_else(Vec::new, |readings| readings.of_files()),
        files: open,
        found,
        errors,
    }
}

/// The library, then programs, then the rest by path.
fn roots_in_order(package: &CrateContext) -> impl Iterator<Item = PathBuf> {
    let mut targets: Vec<_> = package.targets.iter().collect();
    targets.sort_by_key(|target| {
        let is_library = target.kind == TargetKind::Lib;
        (!is_library, !target.kind.is_product(), &target.root)
    });
    targets.into_iter().map(|target| target.root.clone())
}

fn parse_input(
    crate_context: &CrateContext,
    input: ParseInput,
    only_names: bool,
) -> Result<OpenFile, SynParserError> {
    #[cfg(test)]
    assert!(!input.file_path.ends_with("planted_panic.rs"), "planted");

    let package_path = PackagePath::new(&crate_context.root_path, &input.file_path)?;
    open_file(
        input.file_path.clone(),
        package_path,
        crate_context.namespace,
        input.logical_path,
        #[cfg(feature = "cfg_eval")]
        crate_context,
        input.edition,
        input.wanted.as_ref().map(|wanted| wanted.line),
        only_names,
    )
    .map_err(|error| {
        let error = SynParserError::syn_parse_in_file(input.file_path.clone(), error);
        if !input.is_optional {
            return error;
        }
        let path = input.file_path;
        SynParserError::OptionalFile(Box::new(UnparsedFile { path, error }))
    })
}

#[derive(Debug, Clone)]
struct ParseInput {
    file_path: PathBuf,
    edition: Edition,
    logical_path: Vec<String>,
    /// Whether an error in this file concerns only the targets that use it. Folders such as `tests/ui` hold
    /// files that are wrong on purpose and that no target uses, and `include!` can read one in `src` as a value.
    is_optional: bool,
    /// If the file is open already.
    wanted: Option<Wanted>,
}

/// All in one, unless the targets have different editions. Then a file has that of the first target that leads to it, so
/// each target is read to its end before the next, and at last what no target uses.
fn by_edition(crate_context: &CrateContext, inputs: Vec<ParseInput>) -> Vec<Vec<ParseInput>> {
    let targets = &crate_context.targets;
    if targets.iter().map(|target| target.edition).all_equal() {
        return vec![inputs];
    }
    let is_root = |input: &ParseInput| targets.iter().any(|target| target.root == input.file_path);
    let (roots, others): (Vec<_>, Vec<_>) = inputs.into_iter().partition(is_root);
    let roots = roots.into_iter().map(|root| vec![root]);
    roots.chain([others]).collect()
}

/// The files to parse: the root of each target, then every other file in the folders of the targets.
fn build_parse_inputs(crate_context: &crate::discovery::CrateContext) -> Vec<ParseInput> {
    let root_path = &crate_context.root_path;
    let src_dir = root_path.join("src");
    let targets = &crate_context.targets;
    let products: std::collections::HashSet<&Path> = crate_context.product_roots().collect();
    let has_product = !products.is_empty();
    let has_other = targets.iter().any(|target| !target.kind.is_product());

    // Of the files that no target leads to, or of all if the targets have the same one.
    let edition = targets
        .iter()
        .map(|target| target.edition)
        .all_equal_value();
    let edition = edition.unwrap_or(crate_context.edition);

    let mut seen_files = std::collections::HashSet::<&Path>::new();
    let mut parse_inputs = Vec::new();
    for target in targets {
        if seen_files.insert(&target.root) {
            parse_inputs.push(ParseInput {
                file_path: target.root.clone(),
                edition: target.edition,
                logical_path: logical_module_path_for_file(&src_dir, &target.root),
                is_optional: !products.contains(target.root.as_path()),
                wanted: None,
            });
        }
    }
    for file_path in &crate_context.files {
        let in_src = file_path.starts_with(&src_dir);
        let is_read = if in_src { has_product } else { has_other };
        if !is_read || !seen_files.insert(file_path) {
            continue;
        }
        parse_inputs.push(ParseInput {
            file_path: file_path.clone(),
            edition,
            logical_path: guessed_module_path(root_path, file_path),
            is_optional: true,
            wanted: None,
        });
    }
    parse_inputs
}

/// The module path that the place of a file suggests, counted from `src`, `tests`, `examples`, `benches` or
/// another folder of the package. The declarations give the real one later.
fn guessed_module_path(package: &Path, file: &Path) -> Vec<String> {
    let inside = file.strip_prefix(package).ok();
    let folder = inside.and_then(|path| path.parent()?.components().next());
    let folder = match (folder, file.parent()) {
        (Some(folder), _) => package.join(folder),
        (None, Some(parent)) => parent.to_path_buf(),
        (None, None) => package.to_path_buf(),
    };
    logical_module_path_for_file(&folder, file)
}

/// Calculates a hash for a list of raw CFG strings.
/// Sorts the strings before joining and hashing to ensure deterministic output.
/// Returns None if the input slice is empty.
pub fn calculate_cfg_hash_bytes(cfgs: &[String]) -> Option<Vec<u8>> {
    if cfgs.is_empty() {
        return None;
    }

    // Clone and sort for determinism
    let mut sorted_cfgs = cfgs.to_vec();
    sorted_cfgs.sort_unstable();

    // Join with a separator (important if a cfg string could contain the separator)
    let joined_cfgs = sorted_cfgs.join("::CFG::");

    // Hash the joined string
    let mut hasher = ByteHasher::default();
    hasher.write(joined_cfgs.as_bytes());
    Some(hasher.finish_bytes())
}

#[cfg(test)]
mod tests {
    use syn::spanned::Spanned as _;

    use super::with_texts;

    #[test]
    fn a_text_stays_while_another_one_is_read_in_between() {
        let read = |text: &str| syn::parse_str::<syn::ItemFn>(text).expect("a function");
        with_texts(|| {
            let outer = read("fn outer() {}");
            with_texts(|| assert_eq!(read("fn in_between() {}").span().byte_range(), 0..18));
            assert_eq!(outer.span().byte_range(), 0..13);
        });
    }
}
