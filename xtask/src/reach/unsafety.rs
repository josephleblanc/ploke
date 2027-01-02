//! What the text refuses, read with `syn`: the words `unsafe` and `extern` on items, and the attributes that change what runs or
//! is linked. In code, the tree of each body says the same (`tree.rs`), also of what a macro made.
//!
//! Each attribute that rustc 1.101.0 knows is decided here, from `BUILTIN_ATTRIBUTES` in `compiler/rustc_feature/src/builtin_attrs.rs`
//! and the attribute macros of the prelude. [`read`] of a file finds those that are written; what a macro wrote on an item it made is in
//! the table `attribute`, and `stored.rs` decides it with [`decide`] too. An attribute that nobody decided is neither refused nor a
//! proof: it stays a gap, as it was. The test `every_attribute_of_rustc_1_101_is_decided` keeps the list whole.

use itertools::Itertools;
use std::collections::BTreeSet;

use quote::ToTokens;
use syn::ext::IdentExt;
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn_parser::parser::code::Front;
use syn_parser::parser::is_standard;

use super::facts::Unsafe;

/// What an attribute does for this check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decided {
    /// Nothing runs by it, and nothing is linked.
    Harmless,
    Refused(Unsafe),
}

/// The decision for an attribute, by its name as written (`a::b` for one of a tool). `None`: not one of rustc, so not decided here.
///
/// `cfg_attr` is not decided here: what it adds is, wherever it stands ([`attributes`]).
pub fn decide(path: &str) -> Option<Decided> {
    use Decided::{Harmless, Refused};
    use Unsafe::*;
    Some(match path {
        // Harmless: they say something to people, lints or the optimizer, or where a file is (`path`), or they are a limit.
        | "allow" | "automatically_derived" | "cfg" | "cold" | "collapse_debuginfo" | "crate_name" | "debugger_visualizer"
        | "deny" | "deprecated" | "doc" | "expect" | "forbid" | "ignore" | "inline" | "macro_escape" | "macro_export"
        | "macro_use" | "move_size_limit" | "must_not_suspend" | "must_use" | "no_core" | "no_implicit_prelude" | "no_std"
        | "non_exhaustive" | "optimize" | "path" | "pattern_complexity_limit" | "prelude_import" | "proc_macro"
        | "proc_macro_attribute" | "proc_macro_derive" | "recursion_limit" | "register_attribute_tool" | "register_lint_tool"
        | "register_tool" | "repr" | "should_panic" | "type_length_limit" | "warn" | "windows_subsystem"
        // Harmless: `track_caller` only changes which place `Location::caller()` names. Nothing runs or is linked by it.
        | "track_caller"
        // Harmless: the diagnostics of rustc itself, which print or change a message. All are of nightly Rust.
        | "rustc_abi" | "rustc_assert_variance" | "rustc_capture_analysis" | "rustc_clean" | "rustc_confusables"
        | "rustc_conversion_suggestion" | "rustc_delayed_bug_from_inside_query" | "rustc_diagnostic_item"
        | "rustc_diagnostic_opaque" | "rustc_doc_primitive" | "rustc_dummy" | "rustc_dump_clauses" | "rustc_dump_def_parents"
        | "rustc_dump_def_path" | "rustc_dump_generics" | "rustc_dump_hidden_type_of_opaques" | "rustc_dump_inferred_outlives"
        | "rustc_dump_item_bounds" | "rustc_dump_layout" | "rustc_dump_object_lifetime_defaults" | "rustc_dump_symbol_name"
        | "rustc_dump_user_args" | "rustc_dump_variances" | "rustc_dump_variances_of_opaques" | "rustc_dump_vtable"
        | "rustc_effective_visibility" | "rustc_evaluate_where_clauses" | "rustc_expected_cgu_reuse" | "rustc_if_this_changed"
        | "rustc_insignificant_dtor" | "rustc_lint_opt_deny_field_access" | "rustc_lint_opt_ty"
        | "rustc_lint_query_instability" | "rustc_lint_untracked_query_information" | "rustc_mir"
        | "rustc_no_implicit_bounds" | "rustc_on_unimplemented" | "rustc_partition_codegened" | "rustc_partition_reused"
        | "rustc_regions" | "rustc_show_spans" | "rustc_strict_coherence" | "rustc_test_marker"
        | "rustc_then_this_would_need" | "rustc_trivial_field_reads" => Harmless,
        // Refused, each with its own reason
        | "allow_internal_unsafe" => Refused(AllowInternalUnsafe),
        | "export_name" => Refused(ExportName),
        | "global_allocator" => Refused(GlobalAllocator),
        | "link" => Refused(Link),
        | "naked" => Refused(Naked),
        | "no_mangle" => Refused(NoMangle),
        | "panic_handler" => Refused(PanicHandler),
        | "link_section" => Refused(LinkSection),
        | "target_feature" | "instruction_set" | "force_target_feature" => Refused(TargetFeature),
        | "used" => Refused(Used),
        // Refused, by what they do
        | "alloc_error_handler" | "compiler_builtins" | "coverage" | "crate_type" | "default_lib_allocator"
        | "needs_allocator" | "needs_panic_runtime" | "no_builtins" | "panic_runtime" | "profiler_runtime"
        | "rustc_allocator" | "rustc_allocator_zeroed" | "rustc_allocator_zeroed_variant" | "rustc_deallocator"
        | "rustc_reallocator" | "sanitize" => Refused(Runtime),
        | "no_main" | "reexport_test_harness_main" | "rustc_main" | "test_runner" => Refused(Entry),
        | "custom_mir" | "instrument_fn" | "patchable_function_entry" | "rustc_align" | "rustc_align_static"
        | "rustc_autodiff" | "rustc_comptime" | "rustc_force_inline" | "rustc_no_mir_inline" | "rustc_offload_kernel"
        | "rustc_pass_indirectly_in_non_rustic_abis" | "rustc_preserve_ub_checks" | "rustc_scalable_vector"
        | "rustc_splat" | "rustc_unroll" => Refused(Codegen),
        | "cfi_encoding" | "export_stable" | "link_name" | "link_ordinal" | "linkage" | "no_link" | "rustc_canonical_symbol"
        | "rustc_macro_transparency" | "rustc_objc_class" | "rustc_objc_selector" | "rustc_proc_macro_decls"
        | "rustc_std_internal_symbol" | "thread_local" => Refused(Symbol),
        | "ffi_const" | "ffi_pure" | "fundamental" | "lang" | "may_dangle" | "marker" | "rustc_builtin_macro"
        | "rustc_coherence_is_core" | "rustc_deprecated_safe_2024" | "rustc_eii_foreign_item" | "rustc_intrinsic"
        | "rustc_nounwind" | "rustc_pub_transparent" => Refused(Promise),
        | "allow_internal_unstable" | "feature" | "rustc_allowed_through_unstable_modules"
        | "rustc_allow_const_fn_unstable" | "rustc_const_stable" | "rustc_const_stable_indirect" | "rustc_const_unstable"
        | "rustc_default_body_unstable" | "rustc_intrinsic_const_stable_indirect" | "stable" | "unstable"
        | "unstable_feature_bound" | "unstable_removed" => Refused(Unstable),
        | "const_continue" | "coroutine" | "loop_match" | "pin_v2" | "rustc_allow_incoherent_impl"
        | "rustc_allow_lifetime_dependent_specialization" | "rustc_always_gca" | "rustc_coinductive"
        | "rustc_deny_explicit_impl" | "rustc_do_not_const_check" | "rustc_dyn_incompatible_trait"
        | "rustc_has_incoherent_inherent_impls" | "rustc_inherit_overflow_checks" | "rustc_legacy_const_generics"
        | "rustc_must_implement_one_of" | "rustc_must_match_exhaustively" | "rustc_no_implicit_autorefs"
        | "rustc_no_writable" | "rustc_non_const_trait_method" | "rustc_nonnull_optimization_guaranteed"
        | "rustc_panics_when_zero" | "rustc_paren_sugar" | "rustc_pass_by_value" | "rustc_promotable"
        | "rustc_simd_monomorphize_lane_limit" | "rustc_skip_during_method_dispatch" | "rustc_specialization_trait"
        | "rustc_unchecked_type_alias" => Refused(Types),
        // Of a package, a tool, or a derive's helper: not rustc's.
        "test" | "test_case" | "bench" | "cfg_accessible" | "cfg_eval" => Harmless,
        _ => return None,
    })
}

/// Whether a macro call of this name, as written, is assembly: `asm!`, `global_asm!` or `naked_asm!`.
pub fn is_asm(path: &str) -> bool {
    let last = path.rsplit("::").next().unwrap_or(path);
    matches!(last, "asm" | "global_asm" | "naked_asm")
}

/// Each word without which no text gives the linker a name ([`gives_symbol`], [`is_asm`]), to pass over files that have none.
pub const NAMING: [&str; 9] = [
    "no_mangle",
    "export_name",
    "linkage",
    "asm",
    "export_stable",
    "rustc_canonical_symbol",
    "rustc_objc",
    "rustc_proc_macro_decls",
    "rustc_std_internal_symbol",
];

/// Whether an attribute gives the linker a name for what it stands on: `symbol_name_from_attrs` in
/// `compiler/rustc_symbol_mangling/src/lib.rs` and `contains_extern_indicator` in
/// `compiler/rustc_middle/src/middle/codegen_fn_attrs.rs` of rustc 1.101.0. Not `#[global_allocator]`: the names that it gives are
/// those of the allocator alone, and it leads to a function that the check knows.
pub fn gives_symbol(path: &str) -> bool {
    use Unsafe::*;
    match decide(path) {
        Some(Decided::Refused(NoMangle | ExportName)) => true,
        // These only ask for a name, or are about something else than one.
        Some(Decided::Refused(Symbol)) => !matches!(
            path,
            "cfi_encoding"
                | "link_name"
                | "link_ordinal"
                | "no_link"
                | "rustc_macro_transparency"
                | "thread_local"
        ),
        Some(Decided::Refused(
            Block | Fn | Impl | Trait | UnsafeExtern | Extern | Attribute | Asm | LinkSection
            | GlobalAllocator | PanicHandler | Link | Used | Naked | TargetFeature
            | AllowInternalUnsafe | Runtime | Entry | Codegen | Promise | Unstable | Types,
        ))
        | Some(Decided::Harmless)
        | None => false,
    }
}

/// The names that mean a package that is not ours, as the code of the build can write them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outside {
    /// After a leading `::` of an edition after 2015: nothing of ours can stand in front of such a name, so a module or an import
    /// cannot have it.
    pub crates: BTreeSet<String>,
    /// Without `::` in front: a module of ours, or an import of ours under another name, can have the name too. Each of those
    /// names is taken out.
    pub names: BTreeSet<String>,
    pub bare: Bare,
    /// Whether a package of ours has edition 2015. There [`Self::names`] are those after `::` too. The name as it is written does
    /// not say of which package it is.
    pub has_2015: bool,
}

/// What a macro name without a path can be. rustc resolves it where the expansion stands, so a `panic!` that the body of
/// `tokio::select!` writes is ours when a `macro_rules! panic` of ours is in scope there (tried with 1.101: the error names the
/// rules of our macro). A name that is in neither set and is no macro of `std` is not known, and so not outside.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Bare {
    /// Brought by an import from another package: `use tokio::select;`. None of [`Self::ours`].
    pub led_out: BTreeSet<String>,
    /// Each macro of ours, also one that is written in a body, and what an import brings that is not known to lead outside.
    pub ours: BTreeSet<String>,
}

impl Bare {
    fn is_outside(&self, name: &str) -> bool {
        !self.ours.contains(name) && (is_standard(name) || self.led_out.contains(name))
    }
}

/// Whether a name that the code writes, or that a macro wrote in it, leads into another package. The lint `unsafe_code` of rustc
/// reports what stands in the file that it compiles, in the arguments of a macro too, and what the body of a macro of the same
/// crate made, at its definition. What the body of a macro of another crate made, it does not report: tried with 1.101 on
/// `std::pin::pin!`, whose `unsafe` is in `library/core/src/pin.rs` and has no `#[allow_internal_unsafe]`, and on a `macro_rules!`
/// of a library that was compiled first. So a block whose place is that of a call is outside code only when the call leads into
/// another package: a path with the name of such a package in front, or a bare name that is known to be one of such a package ([`Bare`]). `pin!` after
/// `use std::pin::pin;` is outside code, as rustc takes it; `crate::m!`, `mod core { .. }` with `core::wrap!`, `use crate::mine as
/// std;` with `std::wrap!`, a dependency of ours under another name and a bare `wrap!` of ours are not, so their block is refused.
/// The resolver of the check is not asked: this goes by the name as it is written and by what of ours can have that name
/// ([`Outside`]). `taken` says whether an import inside the code of the piece brings a name: `use crate::mine as std;` in a body
/// makes `std::wrap!` a macro of ours there. After a leading `::` or `$crate::` an import of a body changes nothing. In edition
/// 2015 a module in the root of ours comes first after `::`: `mod old { .. }` with `::old::m!`.
pub fn is_outside(written: &str, outside: &Outside, taken: impl Fn(&str) -> bool) -> bool {
    let (word, rest) = written.split_once("::").unwrap_or((written, ""));
    let is_in =
        |names: &BTreeSet<String>| first_of(rest).is_some_and(|first| names.contains(first));
    match Front::of_word(word) {
        // What the root module of ours has comes before the packages.
        Front::Root => is_in(&outside.names),
        Front::Colons if outside.has_2015 => is_in(&outside.names),
        Front::Colons | Front::Packages | Front::Crate => is_in(&outside.crates),
        // No path of a call has the word of `Front::Scope`.
        Front::Nothing | Front::Scope => match first_of(written) {
            Some(first) => outside.names.contains(first) && !taken(first),
            None => !written.contains("::") && outside.bare.is_outside(written) && !taken(written),
        },
    }
}

/// The first word of a path of at least two words, or `None`: a bare name says nothing of whose it is by itself.
fn first_of(written: &str) -> Option<&str> {
    let (first, rest) = written.split_once("::")?;
    (!first.is_empty() && !rest.is_empty()).then_some(first)
}

/// Whether every macro whose call stands at a place is of another package, and at least one is. Several calls can share a place
/// when one macro's body calls another by name, as a callback into ours: what that made has the same place, so one call of ours
/// among them is enough to refuse the block.
pub fn all_outside<I>(written: I, outside: &Outside, taken: impl Fn(&str) -> bool) -> bool
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let mut written = written.into_iter();
    let is = |one: I::Item| is_outside(one.as_ref(), outside, &taken);
    written.next().is_some_and(is) && written.all(is)
}

/// What one attribute refuses, from its text: `#[unsafe(..)]` and what is in it, what a `cfg_attr` adds, and the attributes that
/// [`decide`] refuses. Empty if the text is not one attribute that can be read.
pub fn attribute(text: &str) -> Vec<(Unsafe, String)> {
    let attribute: syn::Attribute = match syn::Attribute::parse_outer.parse_str(text.trim()) {
        Ok(mut all) => match all.pop() {
            Some(attribute) if all.is_empty() => attribute,
            _ => return Vec::new(),
        },
        Err(_) => return Vec::new(),
    };
    let mut walk = Walk {
        found: Vec::new(),
        modules: Vec::new(),
        code: false,
    };
    walk.meta(&attribute.meta, 0, None);
    walk.found
        .into_iter()
        .map(|one| (one.kind, one.name))
        .collect()
}

/// What one attribute refuses, from a row of the table `attribute`: its name as written, and what stands in it, each as text. The
/// same as [`attribute`] for what a macro wrote on an item it made, which is in no file.
pub fn from_row(name: &str, args: &[String]) -> Vec<(Unsafe, String)> {
    let metas = |all: &[&String]| {
        all.iter()
            .flat_map(|text| syn::parse_str::<syn::Meta>(text.trim()))
            .collect_vec()
    };
    let mut walk = Walk {
        found: Vec::new(),
        modules: Vec::new(),
        code: false,
    };
    if name == "cfg_attr" {
        for meta in metas(&args.iter().skip(1).collect_vec()) {
            walk.meta(&meta, 0, None);
        }
    } else if name == "unsafe" {
        walk.push(
            Unsafe::Attribute,
            format!("#[unsafe({})]", args.join(", ")),
            0,
            None,
        );
        for meta in metas(&args.iter().collect_vec()) {
            walk.meta(&meta, 0, None);
        }
    } else if let Some(Decided::Refused(kind)) = decide(name) {
        walk.push(kind, format!("#[{name}]"), 0, None);
    }
    walk.found
        .into_iter()
        .map(|one| (one.kind, one.name))
        .collect()
}

/// Something refused in the text of a file, and where it starts.
#[derive(Debug, PartialEq, Eq)]
pub struct InText {
    pub kind: Unsafe,
    /// As written.
    pub name: String,
    /// Bytes from the start of the file.
    pub at: usize,
    /// The item it is on or in, from the module of the file: its modules, then its name. For an attribute on a file, the module alone.
    pub path: Vec<String>,
}

/// What the text of a file refuses outside of code: the words on items, and the attributes. Not `unsafe` blocks in code: the tree of each
/// body says those ([`super::tree`]), also those that a macro made. What is in code is found too, and belongs to the piece around it.
pub fn read(text: &str) -> syn::Result<Vec<InText>> {
    read_with(text, false)
}

/// The same with what the code refuses: `unsafe` blocks and `asm!`. For a file whose code is in no tree, as `build.rs`.
pub fn read_code(text: &str) -> syn::Result<Vec<InText>> {
    read_with(text, true)
}

fn read_with(text: &str, code: bool) -> syn::Result<Vec<InText>> {
    let file = syn::parse_file(text)?;
    let mut walk = Walk {
        found: Vec::new(),
        modules: Vec::new(),
        code,
    };
    walk.attributes(&file.attrs);
    visit::visit_file(&mut walk, &file);
    Ok(walk.found)
}

struct Walk {
    found: Vec<InText>,
    modules: Vec<String>,
    /// Whether what code refuses is found too.
    code: bool,
}

impl Walk {
    fn push(&mut self, kind: Unsafe, name: impl Into<String>, at: usize, item: Option<String>) {
        let mut path = self.modules.clone();
        path.extend(item);
        self.found.push(InText {
            kind,
            name: name.into(),
            at,
            path,
        });
    }

    /// Each attribute of rustc that is refused, also what a `cfg_attr` adds, whatever its condition says: another build can have it on.
    fn attributes(&mut self, attributes: &[syn::Attribute]) {
        for attribute in attributes {
            let at = attribute.span().byte_range().start;
            self.meta(&attribute.meta, at, None);
        }
    }

    fn meta(&mut self, meta: &syn::Meta, at: usize, item: Option<String>) {
        let path = written(meta.path());
        if let Some((list, inner)) = attributes_in(meta) {
            if path == "unsafe" {
                // The word is refused, and what is in it is decided as written without the word.
                let name = format!("#[unsafe({})]", list.tokens);
                self.push(Unsafe::Attribute, name, at, item.clone());
            }
            // What cannot be read rustc refuses.
            for one in inner.into_iter().flatten() {
                self.meta(&one, at, item.clone());
            }
            return;
        }
        if let Some(Decided::Refused(kind)) = decide(&path) {
            self.push(kind, format!("#[{path}]"), at, item);
        }
    }
}

/// The attributes that `#[cfg_attr(..)]` adds or that stand in `#[unsafe(no_mangle)]`, with the whole list. `None` for all others.
pub fn attributes_in(meta: &syn::Meta) -> Option<(&syn::MetaList, syn::Result<Vec<syn::Meta>>)> {
    let syn::Meta::List(list) = meta else {
        return None;
    };
    // The first one in a `cfg_attr` is its condition.
    let conditions = match written(&list.path).as_str() {
        "cfg_attr" => 1,
        "unsafe" => 0,
        _ => return None,
    };
    let parser = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
    let inner = list.parse_args_with(parser);
    let inner = inner.map(|all| all.into_iter().skip(conditions).collect());
    Some((list, inner))
}

/// As rustc compares it: `#[r#no_mangle]` is `#[no_mangle]`.
pub fn written(path: &syn::Path) -> String {
    let names = path
        .segments
        .iter()
        .map(|segment| segment.ident.unraw().to_string());
    names.collect_vec().join("::")
}

impl<'a> Visit<'a> for Walk {
    fn visit_expr(&mut self, expr: &'a syn::Expr) {
        if self.code {
            let at = expr.span().byte_range().start;
            let block = matches!(expr, syn::Expr::Unsafe(_));
            if block {
                self.push(Unsafe::Block, "unsafe block", at, None);
            }
            if let syn::Expr::Macro(one) = expr
                && is_asm(&written(&one.mac.path))
            {
                self.push(
                    Unsafe::Asm,
                    format!("{}!", written(&one.mac.path)),
                    at,
                    None,
                );
            }
        }
        visit::visit_expr(self, expr);
    }

    fn visit_item(&mut self, item: &'a syn::Item) {
        let at = item.span().byte_range().start;
        let attrs = match item {
            syn::Item::Const(one) => &one.attrs,
            syn::Item::Enum(one) => &one.attrs,
            syn::Item::ExternCrate(one) => &one.attrs,
            syn::Item::Fn(one) => &one.attrs,
            syn::Item::ForeignMod(one) => &one.attrs,
            syn::Item::Impl(one) => &one.attrs,
            syn::Item::Macro(one) => &one.attrs,
            syn::Item::Mod(one) => &one.attrs,
            syn::Item::Static(one) => &one.attrs,
            syn::Item::Struct(one) => &one.attrs,
            syn::Item::Trait(one) => &one.attrs,
            syn::Item::TraitAlias(one) => &one.attrs,
            syn::Item::Type(one) => &one.attrs,
            syn::Item::Union(one) => &one.attrs,
            syn::Item::Use(one) => &one.attrs,
            _ => &[][..],
        };
        // How the check names the item: its name, or `<Type as Trait>` for an impl, or `extern` for a block.
        let named = |ident: &syn::Ident| Some(ident.to_string());
        let name = match item {
            syn::Item::Const(one) => named(&one.ident),
            syn::Item::Enum(one) => named(&one.ident),
            syn::Item::ExternCrate(one) => named(&one.ident),
            syn::Item::Fn(one) => named(&one.sig.ident),
            syn::Item::ForeignMod(_) => Some("extern".to_string()),
            syn::Item::Impl(one) => impl_of(one),
            // A definition has its name; an invocation is named by the macro.
            syn::Item::Macro(one) => Some(match &one.ident {
                Some(ident) => ident.to_string(),
                None => written(&one.mac.path),
            }),
            syn::Item::Mod(one) => named(&one.ident),
            syn::Item::Static(one) => named(&one.ident),
            syn::Item::Struct(one) => named(&one.ident),
            syn::Item::Trait(one) => named(&one.ident),
            syn::Item::TraitAlias(one) => named(&one.ident),
            syn::Item::Type(one) => named(&one.ident),
            syn::Item::Union(one) => named(&one.ident),
            syn::Item::Use(_) => None,
            _ => None,
        };
        self.attributes_with(attrs, name.clone());
        match item {
            syn::Item::Fn(one) if one.sig.unsafety.is_some() => {
                self.push(Unsafe::Fn, "unsafe fn", at, name);
            }
            syn::Item::Impl(one) if one.unsafety.is_some() => {
                self.push(Unsafe::Impl, "unsafe impl", at, name);
            }
            syn::Item::Trait(one) => {
                if one.unsafety.is_some() {
                    self.push(Unsafe::Trait, "unsafe trait", at, name);
                }
                // As the check names an item of a trait: below the trait.
                self.modules.push(one.ident.to_string());
                visit::visit_item(self, item);
                self.modules.pop();
                return;
            }
            // Editions before 2024 take an `extern` block without the word; 2024 refuses it.
            syn::Item::ForeignMod(one) => {
                let (kind, word) = match one.unsafety {
                    Some(_) => (Unsafe::UnsafeExtern, "unsafe extern"),
                    None => (Unsafe::Extern, "extern"),
                };
                self.push(kind, word, at, name);
            }
            syn::Item::Macro(one) if is_asm(&written(&one.mac.path)) => {
                self.push(
                    Unsafe::Asm,
                    format!("{}!", written(&one.mac.path)),
                    at,
                    name,
                );
            }
            syn::Item::Mod(one) => {
                self.modules.push(one.ident.to_string());
                visit::visit_item(self, item);
                self.modules.pop();
                return;
            }
            _ => {}
        }
        visit::visit_item(self, item);
    }

    /// An item of a trait or of an impl. A method without a body that is `unsafe fn` is refused, as the lint does (`DeclUnsafeMethod`).
    fn visit_trait_item(&mut self, item: &'a syn::TraitItem) {
        let (attrs, name) = match item {
            syn::TraitItem::Fn(one) => (&one.attrs[..], Some(one.sig.ident.to_string())),
            syn::TraitItem::Const(one) => (&one.attrs[..], Some(one.ident.to_string())),
            syn::TraitItem::Type(one) => (&one.attrs[..], Some(one.ident.to_string())),
            syn::TraitItem::Macro(one) => (&one.attrs[..], None),
            _ => (&[][..], None),
        };
        self.attributes_with(attrs, name.clone());
        if let syn::TraitItem::Fn(one) = item
            && one.sig.unsafety.is_some()
        {
            self.push(
                Unsafe::Fn,
                "unsafe fn",
                item.span().byte_range().start,
                name,
            );
        }
        visit::visit_trait_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'a syn::ImplItem) {
        let (attrs, name) = match item {
            syn::ImplItem::Const(one) => (&one.attrs[..], Some(one.ident.to_string())),
            syn::ImplItem::Fn(one) => (&one.attrs[..], Some(one.sig.ident.to_string())),
            syn::ImplItem::Type(one) => (&one.attrs[..], Some(one.ident.to_string())),
            syn::ImplItem::Macro(one) => (&one.attrs[..], None),
            _ => (&[][..], None),
        };
        self.attributes_with(attrs, name);
        visit::visit_impl_item(self, item);
    }

    fn visit_foreign_item(&mut self, item: &'a syn::ForeignItem) {
        // As the check names a foreign item: its name, without the block.
        let (attrs, name) = match item {
            syn::ForeignItem::Fn(one) => (&one.attrs[..], Some(one.sig.ident.to_string())),
            syn::ForeignItem::Static(one) => (&one.attrs[..], Some(one.ident.to_string())),
            syn::ForeignItem::Type(one) => (&one.attrs[..], Some(one.ident.to_string())),
            syn::ForeignItem::Macro(one) => (&one.attrs[..], None),
            _ => (&[][..], None),
        };
        self.attributes_with(attrs, name);
        visit::visit_foreign_item(self, item);
    }
}

impl Walk {
    fn attributes_with(&mut self, attributes: &[syn::Attribute], item: Option<String>) {
        for attribute in attributes {
            let at = attribute.span().byte_range().start;
            self.meta(&attribute.meta, at, item.clone());
        }
    }
}

/// `<Type as Trait>`, as the check names an impl, or `Type` for one without a trait.
fn impl_of(item: &syn::ItemImpl) -> Option<String> {
    let ty = item.self_ty.to_token_stream().to_string().replace(' ', "");
    let of = item.trait_.as_ref().map(|(_, path, _)| {
        let last = path.segments.last();
        last.map(|last| match &last.arguments {
            syn::PathArguments::None => last.ident.to_string(),
            _ => last.to_token_stream().to_string().replace(' ', ""),
        })
        .unwrap_or_default()
    });
    Some(match of {
        Some(of) => format!("<{ty} as {of}>"),
        None => ty,
    })
}

#[cfg(test)]
mod tests {
    use itertools::Itertools;

    use super::*;

    /// Every attribute of `BUILTIN_ATTRIBUTES` in `compiler/rustc_feature/src/builtin_attrs.rs` of rustc 1.101.0, and the attribute
    /// macros of its prelude. Before the pin moves, go through the list of the new release and add each name here: this fails until
    /// somebody decided it in [`decide`].
    const RUSTC_1_101: [&str; 206] = [
        "alloc_error_handler",
        "allow",
        "allow_internal_unsafe",
        "allow_internal_unstable",
        "automatically_derived",
        "bench",
        "cfg",
        "cfg_accessible",
        "cfg_attr",
        "cfg_eval",
        "cfi_encoding",
        "cold",
        "collapse_debuginfo",
        "compiler_builtins",
        "const_continue",
        "coroutine",
        "coverage",
        "crate_name",
        "crate_type",
        "custom_mir",
        "debugger_visualizer",
        "default_lib_allocator",
        "deny",
        "deprecated",
        "doc",
        "expect",
        "export_name",
        "export_stable",
        "feature",
        "ffi_const",
        "ffi_pure",
        "forbid",
        "force_target_feature",
        "fundamental",
        "global_allocator",
        "ignore",
        "inline",
        "instruction_set",
        "instrument_fn",
        "lang",
        "link",
        "link_name",
        "link_ordinal",
        "link_section",
        "linkage",
        "loop_match",
        "macro_escape",
        "macro_export",
        "macro_use",
        "marker",
        "may_dangle",
        "move_size_limit",
        "must_not_suspend",
        "must_use",
        "naked",
        "needs_allocator",
        "needs_panic_runtime",
        "no_builtins",
        "no_core",
        "no_implicit_prelude",
        "no_link",
        "no_main",
        "no_mangle",
        "no_std",
        "non_exhaustive",
        "optimize",
        "panic_handler",
        "panic_runtime",
        "patchable_function_entry",
        "path",
        "pattern_complexity_limit",
        "pin_v2",
        "prelude_import",
        "proc_macro",
        "proc_macro_attribute",
        "proc_macro_derive",
        "profiler_runtime",
        "recursion_limit",
        "reexport_test_harness_main",
        "register_attribute_tool",
        "register_lint_tool",
        "register_tool",
        "repr",
        "rustc_abi",
        "rustc_align",
        "rustc_align_static",
        "rustc_allocator",
        "rustc_allocator_zeroed",
        "rustc_allocator_zeroed_variant",
        "rustc_allow_const_fn_unstable",
        "rustc_allow_incoherent_impl",
        "rustc_allow_lifetime_dependent_specialization",
        "rustc_allowed_through_unstable_modules",
        "rustc_always_gca",
        "rustc_assert_variance",
        "rustc_autodiff",
        "rustc_builtin_macro",
        "rustc_canonical_symbol",
        "rustc_capture_analysis",
        "rustc_clean",
        "rustc_coherence_is_core",
        "rustc_coinductive",
        "rustc_comptime",
        "rustc_confusables",
        "rustc_const_stable",
        "rustc_const_stable_indirect",
        "rustc_const_unstable",
        "rustc_conversion_suggestion",
        "rustc_deallocator",
        "rustc_default_body_unstable",
        "rustc_delayed_bug_from_inside_query",
        "rustc_deny_explicit_impl",
        "rustc_deprecated_safe_2024",
        "rustc_diagnostic_item",
        "rustc_diagnostic_opaque",
        "rustc_do_not_const_check",
        "rustc_doc_primitive",
        "rustc_dummy",
        "rustc_dump_clauses",
        "rustc_dump_def_parents",
        "rustc_dump_def_path",
        "rustc_dump_generics",
        "rustc_dump_hidden_type_of_opaques",
        "rustc_dump_inferred_outlives",
        "rustc_dump_item_bounds",
        "rustc_dump_layout",
        "rustc_dump_object_lifetime_defaults",
        "rustc_dump_symbol_name",
        "rustc_dump_user_args",
        "rustc_dump_variances",
        "rustc_dump_variances_of_opaques",
        "rustc_dump_vtable",
        "rustc_dyn_incompatible_trait",
        "rustc_effective_visibility",
        "rustc_eii_foreign_item",
        "rustc_evaluate_where_clauses",
        "rustc_expected_cgu_reuse",
        "rustc_force_inline",
        "rustc_has_incoherent_inherent_impls",
        "rustc_if_this_changed",
        "rustc_inherit_overflow_checks",
        "rustc_insignificant_dtor",
        "rustc_intrinsic",
        "rustc_intrinsic_const_stable_indirect",
        "rustc_legacy_const_generics",
        "rustc_lint_opt_deny_field_access",
        "rustc_lint_opt_ty",
        "rustc_lint_query_instability",
        "rustc_lint_untracked_query_information",
        "rustc_macro_transparency",
        "rustc_main",
        "rustc_mir",
        "rustc_must_implement_one_of",
        "rustc_must_match_exhaustively",
        "rustc_no_implicit_autorefs",
        "rustc_no_implicit_bounds",
        "rustc_no_mir_inline",
        "rustc_no_writable",
        "rustc_non_const_trait_method",
        "rustc_nonnull_optimization_guaranteed",
        "rustc_nounwind",
        "rustc_objc_class",
        "rustc_objc_selector",
        "rustc_offload_kernel",
        "rustc_on_unimplemented",
        "rustc_panics_when_zero",
        "rustc_paren_sugar",
        "rustc_partition_codegened",
        "rustc_partition_reused",
        "rustc_pass_by_value",
        "rustc_pass_indirectly_in_non_rustic_abis",
        "rustc_preserve_ub_checks",
        "rustc_proc_macro_decls",
        "rustc_promotable",
        "rustc_pub_transparent",
        "rustc_reallocator",
        "rustc_regions",
        "rustc_scalable_vector",
        "rustc_show_spans",
        "rustc_simd_monomorphize_lane_limit",
        "rustc_skip_during_method_dispatch",
        "rustc_specialization_trait",
        "rustc_splat",
        "rustc_std_internal_symbol",
        "rustc_strict_coherence",
        "rustc_test_marker",
        "rustc_then_this_would_need",
        "rustc_trivial_field_reads",
        "rustc_unchecked_type_alias",
        "rustc_unroll",
        "sanitize",
        "should_panic",
        "stable",
        "target_feature",
        "test",
        "test_case",
        "test_runner",
        "thread_local",
        "track_caller",
        "type_length_limit",
        "unstable",
        "unstable_feature_bound",
        "unstable_removed",
        "used",
        "warn",
        "windows_subsystem",
    ];

    #[test]
    fn every_attribute_of_rustc_1_101_is_decided() {
        let mut names = RUSTC_1_101.to_vec();
        names.sort_unstable();
        let is_sorted = names.windows(2).all(|two| two[0] < two[1]);
        assert!(is_sorted, "the list has a name twice or is not sorted");
        for name in RUSTC_1_101 {
            let decided = name == "cfg_attr" || decide(name).is_some();
            assert!(decided, "`{name}` is not decided");
        }
        // Each reason that stands for attributes names one of them, so that the report says what was written. The others are words.
        let words = [
            Unsafe::Block,
            Unsafe::Fn,
            Unsafe::Impl,
            Unsafe::Trait,
            Unsafe::UnsafeExtern,
            Unsafe::Extern,
            Unsafe::Asm,
            Unsafe::Attribute,
        ];
        for kind in Unsafe::ALL.iter().filter(|kind| !words.contains(kind)) {
            let some = RUSTC_1_101
                .iter()
                .filter(|name| decide(name) == Some(Decided::Refused(*kind)))
                .collect_vec();
            assert!(!some.is_empty(), "{:?} names no attribute", kind);
        }
    }

    /// A file is passed over by these words alone.
    #[test]
    fn each_attribute_that_gives_a_name_has_a_word_to_look_for() {
        let giving = RUSTC_1_101.into_iter().filter(|name| gives_symbol(name));
        let giving: Vec<_> = giving.collect();
        for name in &giving {
            let is_found = NAMING.iter().any(|word| name.contains(word));
            assert!(is_found, "`{name}` is not looked for");
        }
        assert_eq!(
            giving,
            [
                "export_name",
                "export_stable",
                "linkage",
                "no_mangle",
                "rustc_canonical_symbol",
                "rustc_objc_class",
                "rustc_objc_selector",
                "rustc_proc_macro_decls",
                "rustc_std_internal_symbol",
            ]
        );
    }

    /// An attribute of a package or of a tool is not rustc's: nothing is decided here, and it stays a gap where it was one.
    #[test]
    fn what_is_not_of_rustc_is_not_decided() {
        for path in [
            "serde",
            "tokio::test",
            "clippy::all",
            "rustfmt::skip",
            "derive",
            "diagnostic::on_unimplemented",
        ] {
            assert_eq!(decide(path), None, "{path}");
        }
        assert_eq!(decide("cfg_attr"), None);
        assert_eq!(decide("unsafe"), None);
        assert_eq!(decide("track_caller"), Some(Decided::Harmless));
        assert_eq!(
            decide("no_mangle"),
            Some(Decided::Refused(Unsafe::NoMangle))
        );
        assert!(is_asm("core::arch::global_asm") && is_asm("asm") && !is_asm("assert"));
    }

    /// Each form that rustc's lint `unsafe_code` names, and each attribute refused, as the text of a file has it. The place is where it
    /// starts, and the path names the item, in the modules of the file. `cfg_attr` counts what it adds, whatever its condition says.
    #[test]
    fn the_text_of_a_file_says_what_it_refuses() {
        let text = "\
#![no_main]
#![cfg_attr(feature = \"loud\", used)]
#[cfg_attr(feature = \"loud\", no_mangle)]
#[unsafe(export_name = \"run\")]
unsafe extern \"C\" {
    #[link_name = \"x\"]
    fn foreign();
}
unsafe trait Seal {}
unsafe impl Seal for u8 {}
unsafe fn raw() {}
trait Shape {
    unsafe fn area(&self);
    #[link_name = \"s\"]
    fn side(&self);
}
extern \"C\" {
    static KIND: u8;
}
mod inner {
    #[used]
    static KEPT: u8 = 0;
    #[global_allocator]
    static A: std::alloc::System = std::alloc::System;
    #[naked]
    fn body() {}
    #[target_feature(enable = \"avx2\")]
    fn features() {}
    #[track_caller]
    fn place() {}
    #[allow(unsafe_code)]
    fn lint() {}
    #[link(name = \"c\")]
    unsafe extern \"C\" {}
    fn in_code() {
        #[cfg_attr(all(), naked)]
        unsafe fn nested() {}
        unsafe impl Seal for u16 {}
    }
}
global_asm!(\"nop\");
core::arch::asm!(\"nop\");
";
        let found = read(text).expect("the file is read");
        let expected = |all: &[(&str, &str)]| {
            all.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect_vec()
        };
        let one = |kind: Unsafe| {
            found
                .iter()
                .filter(|one| one.kind == kind)
                .map(|one| (one.name.clone(), one.path.join("::")))
                .collect_vec()
        };
        assert_eq!(one(Unsafe::Entry), expected(&[("#[no_main]", "")]));
        assert_eq!(
            one(Unsafe::NoMangle),
            expected(&[("#[no_mangle]", "extern")])
        );
        assert_eq!(
            one(Unsafe::Attribute),
            expected(&[("#[unsafe(export_name = \"run\")]", "extern")])
        );
        assert_eq!(
            one(Unsafe::ExportName),
            expected(&[("#[export_name]", "extern")])
        );
        assert_eq!(
            one(Unsafe::UnsafeExtern),
            expected(&[
                ("unsafe extern", "extern"),
                ("unsafe extern", "inner::extern")
            ])
        );
        assert_eq!(one(Unsafe::Extern), expected(&[("extern", "extern")]));
        assert_eq!(
            one(Unsafe::Symbol),
            expected(&[("#[link_name]", "foreign"), ("#[link_name]", "Shape::side")])
        );
        assert_eq!(one(Unsafe::Trait), expected(&[("unsafe trait", "Seal")]));
        assert_eq!(
            one(Unsafe::Impl),
            expected(&[
                ("unsafe impl", "<u8 as Seal>"),
                ("unsafe impl", "inner::<u16 as Seal>")
            ])
        );
        assert_eq!(
            one(Unsafe::Fn),
            expected(&[
                ("unsafe fn", "raw"),
                ("unsafe fn", "Shape::area"),
                ("unsafe fn", "inner::nested")
            ])
        );
        assert_eq!(
            one(Unsafe::Used),
            expected(&[("#[used]", ""), ("#[used]", "inner::KEPT")])
        );
        assert_eq!(
            one(Unsafe::GlobalAllocator),
            expected(&[("#[global_allocator]", "inner::A")])
        );
        assert_eq!(
            one(Unsafe::Naked),
            expected(&[("#[naked]", "inner::body"), ("#[naked]", "inner::nested")])
        );
        assert_eq!(
            one(Unsafe::TargetFeature),
            expected(&[("#[target_feature]", "inner::features")])
        );
        assert_eq!(one(Unsafe::Link), expected(&[("#[link]", "inner::extern")]));
        assert_eq!(
            one(Unsafe::Asm),
            expected(&[
                ("global_asm!", "global_asm"),
                ("core::arch::asm!", "core::arch::asm")
            ])
        );
        for kind in [
            Unsafe::Block,
            Unsafe::AllowInternalUnsafe,
            Unsafe::PanicHandler,
            Unsafe::Runtime,
            Unsafe::Codegen,
            Unsafe::Promise,
            Unsafe::Unstable,
            Unsafe::Types,
        ] {
            assert_eq!(one(kind), Vec::<(String, String)>::new(), "{kind:?}");
        }
        // Where each starts in the file.
        let raw = found
            .iter()
            .find(|one| one.name == "unsafe fn" && one.path == ["raw"])
            .expect("raw");
        assert_eq!(raw.at, text.find("unsafe fn raw").expect("in the text"));
        assert!(text[raw.at..].starts_with("unsafe fn raw"));
    }

    /// A file that is not read gives no refusal, and whoever reads it has a gap for that.
    #[test]
    fn a_file_that_is_not_read_says_nothing() {
        assert!(read("fn {").is_err());
        assert_eq!(read("").expect("empty"), []);
    }

    /// What one attribute refuses, from its text: the word `unsafe(..)`, what a `cfg_attr` adds, and a name of the table.
    #[test]
    fn an_attribute_refuses_by_its_text() {
        let refused = |text: &str| attribute(text);
        assert_eq!(
            refused("#[cfg_attr(feature = \"loud\", unsafe(no_mangle))]"),
            [
                (Unsafe::Attribute, "#[unsafe(no_mangle)]".to_string()),
                (Unsafe::NoMangle, "#[no_mangle]".to_string())
            ]
        );
        assert_eq!(refused("#[used]"), [(Unsafe::Used, "#[used]".to_string())]);
        assert_eq!(refused("#[allow(unsafe_code)]"), []);
        assert_eq!(refused("#[track_caller]"), []);
        assert_eq!(refused("#[serde(rename = \"x\")]"), []);
        assert_eq!(refused("not an attribute"), []);
        // The same from a row of the table.
        let args = |all: &[&str]| all.iter().map(|one| one.to_string()).collect_vec();
        assert_eq!(
            from_row("cfg_attr", &args(&["feature = \"loud\"", "no_mangle"])),
            [(Unsafe::NoMangle, "#[no_mangle]".to_string())]
        );
        assert_eq!(
            from_row("unsafe", &args(&["export_name = \"x\""])),
            [
                (
                    Unsafe::Attribute,
                    "#[unsafe(export_name = \"x\")]".to_string()
                ),
                (Unsafe::ExportName, "#[export_name]".to_string())
            ]
        );
        assert_eq!(
            from_row("used", &args(&[])),
            [(Unsafe::Used, "#[used]".to_string())]
        );
        assert_eq!(from_row("derive", &args(&["Debug"])), []);
        assert_eq!(from_row("serde", &args(&["rename = \"x\""])), []);
    }

    fn outside() -> Outside {
        let crates: BTreeSet<String> = ["std", "core", "alloc", "tokio"].map(String::from).into();
        // `core` is a module of ours, `tokio` an import of ours under another name; `wrap` is a macro of ours, and `select` comes from `tokio`.
        let names: BTreeSet<String> = ["std", "alloc"].map(String::from).into();
        let bare = Bare {
            led_out: ["select"].map(String::from).into(),
            ours: ["wrap"].map(String::from).into(),
        };
        Outside {
            crates,
            names,
            bare,
            has_2015: false,
        }
    }

    /// A call is outside code only with the name of another package in front, and after a leading `::` nothing of ours can have
    /// that name; without it, a module or a renamed import of ours can. A bare name is outside code when it is known to be.
    #[test]
    fn a_block_that_a_macro_of_another_package_made_is_outside_code() {
        let outside = outside();
        let none = |_: &str| false;
        for path in [
            "std::pin::pin",
            "::core::format_args",
            "::tokio::pin",
            "alloc::vec",
            "pin",
            "thread_local",
        ] {
            assert!(is_outside(path, &outside, none), "{path}");
        }
        for path in [
            "wrap",
            "app::wrap",
            "ploke_db::macros::quiet",
            "crate::m::wrap",
            "self::wrap",
            "",
            "std::",
            "macros::wrap",
            "core::wrap",
            "tokio::pin",
            "::",
        ] {
            assert!(!is_outside(path, &outside, none), "{path}");
        }
        // An import in the body itself: `use crate::mine as std;`. With `::` it changes nothing.
        let taken = |name: &str| name == "std";
        assert!(!is_outside("std::pin::pin", &outside, taken));
        assert!(is_outside("::std::pin::pin", &outside, taken));
        assert!(is_outside("alloc::vec", &outside, taken));
    }

    /// Edition 2015 looks after `::` in the root module first, and `core` is a module of ours.
    #[test]
    fn a_name_after_colons_can_be_ours_in_edition_2015() {
        let none = |_: &str| false;
        let mut outside = outside();
        for (written, before, after) in [
            ("::core::wrap", true, false),
            ("::std::pin::pin", true, true),
            ("$root::core::wrap", false, false),
            ("$root::std::pin::pin", true, true),
            ("$packages::core::wrap", true, true),
            ("$crate::core::wrap", true, true),
        ] {
            outside.has_2015 = false;
            assert_eq!(is_outside(written, &outside, none), before, "{written}");
            outside.has_2015 = true;
            assert_eq!(is_outside(written, &outside, none), after, "{written}");
        }
    }

    /// `panic!` in the body of `tokio::select!` is a macro of `std`, and `select!` comes from `use tokio::select;`. A
    /// `macro_rules!` of ours with such a name catches what the body of a macro of another package writes, and a name of which
    /// nothing is known can be ours.
    #[test]
    fn a_bare_name_is_outside_code_only_when_it_is_known_to_be() {
        let outside = self::outside();
        let none = |_: &str| false;
        assert!(is_outside("panic", &outside, none));
        assert!(is_outside("unreachable", &outside, none));
        assert!(is_outside("select", &outside, none));
        assert!(!is_outside("wrap", &outside, none));
        assert!(!is_outside("unheard_of", &outside, none));
        let bare = Bare {
            ours: ["panic"].map(String::from).into(),
            ..Bare::default()
        };
        let shadowed = Outside {
            bare,
            ..self::outside()
        };
        assert!(!is_outside("panic", &shadowed, none));
        assert!(!is_outside("panic", &outside, |name: &str| name == "panic"));
    }

    /// Of several calls at a place, every one has to be of another package, and at least one: a callback into a macro of ours
    /// makes the block ours, and so does a bare name that ours can be.
    #[test]
    fn of_several_calls_at_a_place_all_have_to_be_outside() {
        let outside = outside();
        let none = |_: &str| false;
        assert!(all_outside(["std::pin::pin"], &outside, none));
        assert!(
            !all_outside(["tokio::pin", "std::pin::pin"], &outside, none),
            "`tokio` is a name of ours here"
        );
        assert!(all_outside(
            ["::tokio::pin", "std::pin::pin"],
            &outside,
            none
        ));
        assert!(!all_outside(["std::each", "app::ours"], &outside, none));
        assert!(!all_outside(std::iter::empty::<&str>(), &outside, none));
        assert!(!all_outside(
            ["std::pin::pin", "tokio::pin"],
            &outside,
            |name: &str| name == "tokio"
        ));
        // What `tokio::select!` writes in the code: its own macros by path, and `panic!` bare.
        let tokio = [
            "::tokio::select",
            "::tokio::count",
            "::core::panic",
            "panic",
            "unreachable",
        ];
        assert!(all_outside(tokio, &outside, none));
        assert!(!all_outside(tokio, &outside, |name: &str| name == "panic"));
        // A `macro_rules! wrap` of ours catches a bare `wrap` there.
        assert!(!all_outside(["::tokio::select", "wrap"], &outside, none));
    }
}
