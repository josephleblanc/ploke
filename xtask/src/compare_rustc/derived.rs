//! `--derived`: whether ploke has the impls of the built-in derives as rustc writes them, with their code. The measure is
//! `-Zunpretty=expanded` of the library. A package is copied and compiled for this.

use std::collections::{BTreeMap, HashMap, HashSet};

use quote::ToTokens;
use syn_parser::GraphAccess;
use syn_parser::parser::graph::ParsedCodeGraph;
use syn_parser::parser::nodes::{
    AsAnyNodeId, CallOutcome, DerivedBy, DerivedCode, GraphNode, TypeDefNode,
};

use super::{failed, workplace};
use crate::XtaskError;
use crate::std_record::known_packages;

/// The texts of impls by [`header`], sorted.
type Impls = BTreeMap<String, Vec<String>>;

/// How many impls. All but `wrong` and `equal` have a cause that the output names.
#[derive(Default)]
struct Counts {
    equal: usize,
    wrong: usize,
    /// Only rustc has them.
    explained: usize,
    /// They are not in the library as it was compiled: other targets, and conditions for other platforms.
    more: usize,
}

impl std::fmt::Display for Counts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            equal,
            wrong,
            explained,
            more,
        } = self;
        write!(
            f,
            "{equal} equal, {wrong} wrong, {explained} only rustc with a cause, {more} only ploke"
        )
    }
}

pub(super) fn compare(packages: &[String]) -> Result<(), XtaskError> {
    let mut all = Counts::default();
    let mut left_out = Vec::new();
    for package in packages {
        match compare_one(package) {
            Ok(counts) => {
                println!("{package}: {counts}");
                all.equal += counts.equal;
                all.wrong += counts.wrong;
                all.explained += counts.explained;
                all.more += counts.more;
            }
            Err(error) => {
                println!("{package}: NOT COMPARED: {error}");
                left_out.push(package.as_str());
            }
        }
    }
    println!("\nAll: {all}");
    println!("Not compared: {} {}", left_out.len(), left_out.join(" "));
    match all.wrong {
        0 => Ok(()),
        wrong => Err(XtaskError::new(format!(
            "{wrong} impls differ from those of rustc"
        ))),
    }
}

fn compare_one(package: &str) -> Result<Counts, XtaskError> {
    let place = workplace(package)?;
    // In the folder of the package, so that ploke finds the compiler and what a build script said.
    let mut rustc = place.rustc("-Zunpretty=expanded");
    rustc.env("CARGO_TARGET_DIR", place.copy.join("target"));
    let output = rustc.output().map_err(|error| failed("cargo", error))?;
    if !output.status.success() {
        return Err(failed(package, String::from_utf8_lossy(&output.stderr)));
    }
    let expanded = String::from_utf8(output.stdout).map_err(|error| failed(package, error))?;
    let expanded = syn::parse_file(&expanded).map_err(|error| failed(package, error))?;
    let mut rustc = Impls::new();
    add_impls(expanded.items, &mut rustc);

    let parsed = syn_parser::parse_crate_with_packages(&place.copy, known_packages()?);
    let mut parsed = parsed.map_err(|error| failed(package, error))?;
    let graph = parsed.extract_merged_graph();
    let graph = graph.ok_or_else(|| failed(package, "no graph"))?;
    let (ploke, unknown) = impls_of(&graph).map_err(|error| failed(package, error))?;
    let causes = Causes::of(&graph, unknown);

    let mut counts = Counts::default();
    for (header, texts) in &rustc {
        let mut others = ploke.get(header).cloned().unwrap_or_default();
        for text in texts {
            if let Some(at) = others.iter().position(|other| other == text) {
                others.remove(at);
                counts.equal += 1;
                continue;
            }
            println!("- {package} {text}");
            match causes.find(header) {
                Some(cause) => {
                    counts.explained += 1;
                    println!("  {cause}");
                }
                None => {
                    counts.wrong += 1;
                    println!("  WRONG. ploke has: {}", others.join("\n  or: "));
                }
            }
        }
    }
    let total = |impls: &Impls| impls.values().map(Vec::len).sum::<usize>();
    counts.more = total(&ploke) - counts.equal;
    Ok(counts)
}

/// Why ploke can lack an impl, or have another one.
struct Causes {
    /// By [`header`].
    gaps: HashMap<String, String>,
    types: HashSet<String>,
    /// They have a field or variant for tests only, which ploke has too.
    with_test_part: HashSet<String>,
}

impl Causes {
    /// `gaps` are those of impls that are in the graph without their code.
    fn of(graph: &ParsedCodeGraph, mut gaps: HashMap<String, String>) -> Self {
        let types = graph.defined_types().iter();
        let names: HashMap<_, _> = types
            .map(|node| (node.any_id(), node.name().to_string()))
            .collect();
        let derives = graph.macro_calls().iter().filter_map(|call| {
            let on = names.get(&call.place.derives_on()?.as_any())?;
            let CallOutcome::Gap(gap) = &call.outcome else {
                return None;
            };
            let derive = call.path.last()?;
            Some((format!("{derive} for {on}"), format!("gap: {gap}")))
        });
        let is_for_tests = |cfgs: &[String]| cfgs.iter().any(|cfg| cfg == "test");
        let has_test_part = |node: &&TypeDefNode| match node {
            TypeDefNode::Struct(node) => node.fields.iter().any(|it| is_for_tests(&it.cfgs)),
            TypeDefNode::Union(node) => node.fields.iter().any(|it| is_for_tests(&it.cfgs)),
            TypeDefNode::Enum(node) => node.variants.iter().any(|variant| {
                let mut fields = variant.fields.iter();
                is_for_tests(&variant.cfgs) || fields.any(|it| is_for_tests(&it.cfgs))
            }),
            TypeDefNode::TypeAlias(_) => false,
        };
        let with_test_part = graph.defined_types().iter().filter(has_test_part);
        gaps.extend(derives);
        Self {
            gaps,
            with_test_part: with_test_part.map(|node| node.name().to_string()).collect(),
            types: names.into_values().collect(),
        }
    }

    fn find(&self, header: &str) -> Option<&str> {
        let (_, on) = header.split_once(" for ").expect("a header");
        match self.gaps.get(header) {
            Some(gap) => Some(gap),
            None if !self.types.contains(on) => Some("the type is not in the graph"),
            None if self.with_test_part.contains(on) => Some("it has a part under `cfg(test)`"),
            None => None,
        }
    }
}

/// Those whose code is in the graph, and why it is missing for others. For `Debug` that is a gap, but the text is there.
fn impls_of(graph: &ParsedCodeGraph) -> Result<(Impls, HashMap<String, String>), String> {
    let calls = graph.macro_calls().iter();
    let calls: HashMap<_, _> = calls.map(|call| (call.id, call)).collect();
    let mut impls = Impls::new();
    let mut unknown = HashMap::new();
    for node in graph.impls() {
        let Some(DerivedBy::Compiler(code)) = node.derived_by else {
            continue;
        };
        let call = node.span.call().and_then(|call| calls.get(&call));
        let text = call.and_then(|call| call.made_text.as_deref());
        let text = text.ok_or("a derive has no text")?;
        let item = syn::parse_str(text).map_err(|error| error.to_string())?;
        match code {
            DerivedCode::Known | DerivedCode::HandsOver => add_impl(item, &mut impls),
            DerivedCode::OtherDerive => {
                let why = code.why_unknown().expect("it is not known");
                unknown.insert(header(&item), format!("gap: {why}"));
            }
            DerivedCode::OtherCompiler => {
                return Err("ploke does not know what this rustc writes".to_string());
            }
        }
    }
    Ok((impls, unknown))
}

/// Those that rustc has made, also of items in the block of a const.
fn add_impls(items: Vec<syn::Item>, impls: &mut Impls) {
    for item in items {
        match item {
            syn::Item::Impl(item) => {
                let is_derived = |it: &syn::Attribute| it.path().is_ident("automatically_derived");
                if item.attrs.iter().any(is_derived) && is_built_in(&item) {
                    add_impl(item, impls);
                }
            }
            syn::Item::Mod(item) => {
                add_impls(item.content.map_or(Vec::new(), |(_, items)| items), impls)
            }
            syn::Item::Const(item) => {
                if let syn::Expr::Block(code) = *item.expr {
                    let items = code.block.stmts.into_iter().filter_map(|it| match it {
                        syn::Stmt::Item(item) => Some(item),
                        _ => None,
                    });
                    add_impls(items.collect(), impls);
                }
            }
            _ => {}
        }
    }
}

/// `::core::clone::Clone`. The derives of packages also say that rustc made their impls. Two traits are for the compiler
/// only, and ploke leaves them out.
pub(super) fn is_built_in(item: &syn::ItemImpl) -> bool {
    let Some((_, path, _)) = &item.trait_ else {
        return false;
    };
    let names = path.segments.iter().map(|name| name.ident.to_string());
    let names: Vec<_> = names.collect();
    path.leading_colon.is_some()
        && matches!(
            names.iter().map(String::as_str).collect::<Vec<_>>()[..],
            ["core", "clone", "Clone"]
                | ["core", "marker", "Copy"]
                | ["core", "fmt", "Debug"]
                | ["core", "default", "Default"]
                | ["core", "hash", "Hash"]
                | ["core", "cmp", "Eq" | "Ord" | "PartialEq" | "PartialOrd"]
        )
}

/// `Clone for Lamp`
fn header(item: &syn::ItemImpl) -> String {
    let last = |path: &syn::Path| {
        let last = path.segments.last().expect("a path has a name");
        last.ident.to_string().trim_start_matches("r#").to_string()
    };
    let of = item.trait_.as_ref().map(|(_, path, _)| last(path));
    let syn::Type::Path(on) = &*item.self_ty else {
        panic!("a derive is on a named type");
    };
    format!(
        "{} for {}",
        of.expect("a derive has a trait"),
        last(&on.path)
    )
}

/// What only the compiler uses does not count, as in `ploke-mbe/tests/all/derives.rs`: attributes, the hidden method of `Eq`,
/// and in `clone` the declarations that check types.
fn add_impl(mut item: syn::ItemImpl, impls: &mut Impls) {
    let header = header(&item);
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
    let texts = impls.entry(header).or_default();
    texts.push(text.replace(" , }", " }"));
}
