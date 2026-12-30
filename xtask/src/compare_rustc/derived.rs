//! `--derived`: whether the impls of the built-in derives, with their code, are those that rustc writes, for whole
//! packages. A package is copied and compiled, so this takes a while.

use std::collections::BTreeMap;

use quote::ToTokens;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::DerivedBy;

use super::{failed, workplace};
use crate::XtaskError;

/// How often each text occurs.
type Impls = BTreeMap<String, usize>;

pub(super) fn compare(packages: &[&str]) -> Result<(), XtaskError> {
    let mut all = [0; 3];
    for package in packages {
        match compare_one(package) {
            Ok(counts) => {
                println!("{package}: {} equal, {} only rustc, {} only ploke", counts[0], counts[1], counts[2]);
                all.iter_mut().zip(counts).for_each(|(all, more)| *all += more);
            }
            Err(error) => println!("{package}: not compared: {}", error.to_string().lines().find(|l| l.contains("error")).unwrap_or("?")),
        }
    }
    println!("all: {} equal, {} only rustc, {} only ploke", all[0], all[1], all[2]);
    Ok(())
}

fn compare_one(package: &str) -> Result<[usize; 3], XtaskError> {
    let place = workplace(package)?;
    // ploke finds what a build script said in the folder of the last build.
    let mut rustc = place.rustc("-Zunpretty=expanded");
    let output = rustc.env("CARGO_TARGET_DIR", place.copy.join("target")).output();
    let output = output.map_err(|error| failed("cargo", error))?;
    if !output.status.success() {
        return Err(failed(package, String::from_utf8_lossy(&output.stderr)));
    }
    let expanded = String::from_utf8(output.stdout).map_err(|error| failed(package, error))?;
    let mut rustc = Impls::new();
    let file = syn::parse_file(&expanded).map_err(|error| failed(package, error))?;
    add_impls(file.items, &mut rustc);

    let parsed = syn_parser::try_run_phases_and_merge(&place.copy);
    let mut parsed = parsed.map_err(|error| failed(package, error))?;
    let graph = parsed.extract_merged_graph().ok_or_else(|| failed(package, "no graph"))?;
    let library = std::fs::canonicalize(&place.copy).map_err(|error| failed(package, error))?;
    let _ = library;
    let calls: BTreeMap<_, _> = graph.macro_calls().iter().map(|call| (call.id, call)).collect();
    for call in graph.macro_calls().iter().filter(|call| call.place.derives_on().is_some()) {
        let last = call.path.last().map_or("", String::as_str);
        if ["Clone", "Copy", "Debug", "Default", "Eq", "Hash", "Ord", "PartialEq", "PartialOrd"].contains(&last)
            && let syn_parser::parser::nodes::CallOutcome::Gap(gap) = &call.outcome
        {
            println!("? {package} {}: {gap}", call.path.join("::"));
        }
    }
    let mut ploke = Impls::new();
    for node in graph.impls().iter().filter(|node| node.derived_by == Some(DerivedBy::Compiler)) {
        let call = node.span.call().and_then(|call| calls.get(&call));
        let text = call.and_then(|call| call.made_text.as_deref());
        let text = text.ok_or_else(|| failed(package, "a derive without a text"))?;
        let item = syn::parse_str(text).map_err(|error| failed(package, error))?;
        add_impl(item, &mut ploke);
    }
    let mut counts = [0; 3];
    for (text, count) in &rustc {
        let other = ploke.get(text).copied().unwrap_or(0);
        counts[0] += other.min(*count);
        if other < *count {
            counts[1] += count - other;
            println!("- {package} {text}");
        }
    }
    for (text, count) in &ploke {
        let other = rustc.get(text).copied().unwrap_or(0);
        if other < *count {
            counts[2] += count - other;
            println!("+ {package} {text}");
        }
    }
    Ok(counts)
}

/// Those of modules, functions and blocks too.
fn add_impls(items: Vec<syn::Item>, impls: &mut Impls) {
    for item in items {
        match item {
            syn::Item::Impl(item) => {
                let is_derived = |it: &syn::Attribute| it.path().is_ident("automatically_derived");
                if item.attrs.iter().any(is_derived) && is_built_in(&item) {
                    add_impl(item, impls);
                }
            }
            syn::Item::Mod(item) => add_impls(item.content.map_or(Vec::new(), |it| it.1), impls),
            syn::Item::Const(item) => {
                if let syn::Expr::Block(block) = *item.expr {
                    let inner = block.block.stmts.into_iter().filter_map(|it| match it {
                        syn::Stmt::Item(item) => Some(item),
                        _ => None,
                    });
                    add_impls(inner.collect(), impls);
                }
            }
            _ => {}
        }
    }
}

/// `::core::clone::Clone`: other derives also say that they are derives.
fn is_built_in(item: &syn::ItemImpl) -> bool {
    let Some((_, path, _)) = &item.trait_ else {
        return false;
    };
    let names: Vec<_> = path.segments.iter().map(|name| name.ident.to_string()).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    path.leading_colon.is_some()
        && matches!(
            names[..],
            ["core", "clone", "Clone"]
                | ["core", "marker", "Copy"]
                | ["core", "fmt", "Debug"]
                | ["core", "default", "Default"]
                | ["core", "hash", "Hash"]
                | ["core", "cmp", "Eq" | "Ord" | "PartialEq" | "PartialOrd"]
        )
}

/// The same is left out as in the test of `ploke-mbe` that compares single types.
fn add_impl(mut item: syn::ItemImpl, impls: &mut Impls) {
    item.attrs.clear();
    item.items.retain_mut(|part| {
        let syn::ImplItem::Fn(method) = part else {
            return true;
        };
        method.attrs.clear();
        let is_check = |it: &syn::Stmt| matches!(it, syn::Stmt::Local(it) if it.init.is_none());
        method.block.stmts.retain(|it| !is_check(it));
        method.sig.ident != "assert_fields_are_eq"
    });
    let text = item.to_token_stream().to_string().replace("r#", "");
    *impls.entry(text.replace(" , }", " }")).or_default() += 1;
}
