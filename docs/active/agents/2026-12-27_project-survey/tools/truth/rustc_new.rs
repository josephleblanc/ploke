//! `cargo xtask compare-rustc` of 796c51eca as a program of its own, so that every version is measured alike: which items of a crate ploke has, compared with rustc.
//!
//! What rustc sees was saved once for each pinned crate, after macro expansion and `cfg`, with the
//! package's default features. So comparing compiles nothing. `--record` makes the saved lists.
//!
//! Imports are not compared. Neither are items inside function bodies, which ploke does not store.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use itertools::Itertools;
use ploke_core::ItemKind;
use quote::ToTokens;
use syn_parser::discovery::TargetKind;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{
    AnyNodeId, AsAnyNodeId, FunctionNode, GraphNode, ModuleNode, ModuleNodeId, TypeDefNode,
};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::resolve::module_tree::ModuleTree;

use std::fmt;
#[derive(Debug)] pub struct XtaskError(String); impl XtaskError { fn new(s: impl Into<String>) -> Self { Self(s.into()) } } impl fmt::Display for XtaskError { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) } }
fn main() { run(std::env::args().skip(1).collect()).unwrap() }

/// The folder with the lists of rustc: always those of 796c51eca, for every version.
fn saved() -> PathBuf { std::env::var_os("TRUTH_LISTS").expect("TRUTH_LISTS").into() }
/// Ends the line of an item that a built-in derive wrote. ploke does not expand derives.
const DERIVED: &str = " (derived)";

/// How often each item occurs. An item is its kind and path, such as `fn crate::a::b`.
type Items = BTreeMap<String, usize>;

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    match args.iter().map(String::as_str).collect_vec()[..] {
        [] => compare_all(),
                ["--list", package] => list_differences(package),
        _ => Err(XtaskError::new(
            "Usage: truth_rustc [--list <name-version>]",
        )),
    }
}

/// The packages with a saved list.
pub fn pinned_packages() -> Result<Vec<String>, XtaskError> {
    let mut packages: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(saved()).map_err(|e| failed("lists", e))? {
        let path = entry.map_err(|e| failed("lists", e))?.path();
        packages.extend(
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned()),
        );
    }
    packages.sort();
    Ok(packages)
}

fn compare_all() -> Result<(), XtaskError> {
    println!(
        "{:<20} {:>6} {:>6} {:>8} {:>8} {:>6}",
        "crate", "rustc", "ploke", "derived", "missing", "extra"
    );
    for package in pinned_packages()? {
        let (rustc, ploke) = (
            saved_items(&package)?,
            ploke_items(&package_dir(&package)?)?,
        );
        let (derived, missing): (Vec<_>, Vec<_>) = minus(&rustc, &ploke)
            .into_iter()
            .partition(|(item, _)| item.ends_with(DERIVED));
        let count = |items: &mut dyn Iterator<Item = &usize>| items.sum::<usize>();
        println!(
            "{package:<20} {:>6} {:>6} {:>8} {:>8} {:>6}",
            count(&mut rustc.values()),
            count(&mut ploke.values()),
            count(&mut derived.iter().map(|(_, n)| n)),
            count(&mut missing.iter().map(|(_, n)| n)),
            count(&mut minus(&ploke, &rustc).values()),
        );
    }
    Ok(())
}

fn list_differences(package: &str) -> Result<(), XtaskError> {
    let (rustc, ploke) = (saved_items(package)?, ploke_items(&package_dir(package)?)?);
    for (sign, items) in [
        ("missing", minus(&rustc, &ploke)),
        ("extra", minus(&ploke, &rustc)),
    ] {
        for (item, count) in items {
            println!("{sign} {count} {item}");
        }
    }
    Ok(())
}

fn minus(left: &Items, right: &Items) -> Items {
    left.iter()
        .map(|(item, count)| {
            (
                item.clone(),
                count.saturating_sub(*right.get(item).unwrap_or(&0)),
            )
        })
        .filter(|(_, count)| *count > 0)
        .collect()
}

pub fn failed(what: impl std::fmt::Display, error: impl std::fmt::Display) -> XtaskError {
    XtaskError::new(format!("{what}: {error}"))
}

/// The source of a published package, where Cargo unpacked it.
pub fn package_dir(package: &str) -> Result<PathBuf, XtaskError> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")));
    let sources = home.unwrap_or_default().join("registry/src");
    let registries = std::fs::read_dir(&sources).map_err(|e| failed(sources.display(), e))?;
    registries
        .filter_map(|registry| Some(registry.ok()?.path().join(package)))
        .find(|dir| dir.is_dir())
        .ok_or_else(|| {
            failed(
                package,
                "no source found. `cargo fetch` in this repository downloads it",
            )
        })
}

// ---- rustc -------------------------------------------------------------------------------------

fn saved_items(package: &str) -> Result<Items, XtaskError> {
    let path = saved().join(format!("{package}.txt"));
    let text = std::fs::read_to_string(&path).map_err(|e| failed(path.display(), e))?;
    let mut items = Items::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (count, item) = line
            .split_once(' ')
            .and_then(|(count, item)| Some((count.parse().ok()?, item)))
            .ok_or_else(|| failed(path.display(), format!("cannot read line `{line}`")))?;
        items.insert(item.to_string(), count);
    }
    Ok(items)
}

fn add_items(items: &[syn::Item], module: &str, out: &mut Items) -> Result<(), XtaskError> {
    let mut add = |kind: &str, name: &dyn std::fmt::Display| {
        *out.entry(format!("{kind} {module}::{name}")).or_default() += 1;
    };
    let mut modules = Vec::new();
    for item in items {
        match item {
            syn::Item::Const(item) => add("const", &item.ident),
            syn::Item::Enum(item) => add("enum", &item.ident),
            syn::Item::Fn(item) => add("fn", &item.sig.ident),
            syn::Item::Static(item) => add("static", &item.ident),
            syn::Item::Struct(item) => add("struct", &item.ident),
            syn::Item::Type(item) => add("type", &item.ident),
            syn::Item::Union(item) => add("union", &item.ident),
            syn::Item::Macro(item) => match &item.ident {
                Some(name) => add("macro", name),
                None => {
                    let text = item.to_token_stream().to_string();
                    return Err(failed(
                        module,
                        format!("macro call left after expansion: {text}"),
                    ));
                }
            },
            syn::Item::Mod(item) => {
                add("mod", &item.ident);
                let (_, items) = item.content.as_ref().ok_or_else(|| {
                    failed(
                        module,
                        format!("`mod {}` has no body after expansion", item.ident),
                    )
                })?;
                modules.push((format!("{module}::{}", item.ident), items));
            }
            syn::Item::Trait(item) => {
                add("trait", &item.ident);
                for part in &item.items {
                    let (kind, name) = match part {
                        syn::TraitItem::Const(part) => ("assoc const", &part.ident),
                        syn::TraitItem::Fn(part) => ("method", &part.sig.ident),
                        syn::TraitItem::Type(part) => ("assoc type", &part.ident),
                        other => return Err(not_known(module, other)),
                    };
                    add(kind, &format!("{}::{name}", item.ident));
                }
            }
            syn::Item::Impl(item) => {
                let derived = item
                    .attrs
                    .iter()
                    .any(|a| a.path().is_ident("automatically_derived"));
                let derived = if derived { DERIVED } else { "" };
                let label = impl_label(item);
                add("impl", &format!("{label}{derived}"));
                for part in &item.items {
                    let (kind, name) = match part {
                        syn::ImplItem::Const(part) => ("assoc const", &part.ident),
                        syn::ImplItem::Fn(part) => ("method", &part.sig.ident),
                        syn::ImplItem::Type(part) => ("assoc type", &part.ident),
                        other => return Err(not_known(module, other)),
                    };
                    add(kind, &format!("{label}::{name}{derived}"));
                }
            }
            syn::Item::ForeignMod(item) => {
                for part in &item.items {
                    match part {
                        syn::ForeignItem::Fn(part) => add("fn", &part.sig.ident),
                        syn::ForeignItem::Static(part) => add("static", &part.ident),
                        syn::ForeignItem::Type(part) => add("extern type", &part.ident),
                        other => return Err(not_known(module, other)),
                    }
                }
            }
            syn::Item::Use(_) | syn::Item::ExternCrate(_) => {}
            other => return Err(not_known(module, other)),
        }
    }
    for (path, items) in modules {
        add_items(items, &path, out)?;
    }
    Ok(())
}

fn not_known(module: &str, item: &impl ToTokens) -> XtaskError {
    failed(
        module,
        format!("`syn` cannot read this item: {}", item.to_token_stream()),
    )
}

/// `<Trait for Type>` or `<Type>`, by the last names only: rustc may print a path in another way
/// than the source has it. Impls with equal labels are counted together.
fn impl_label(item: &syn::ItemImpl) -> String {
    let last = |path: &syn::Path| path.segments.last().map(|s| s.ident.to_string());
    let trait_name = item.trait_.as_ref().map(|(not, path, _)| {
        format!(
            "{}{} for ",
            if not.is_some() { "!" } else { "" },
            last(path).unwrap_or_default()
        )
    });
    format!(
        "<{}{}>",
        trait_name.unwrap_or_default(),
        type_label(&item.self_ty)
    )
}

fn type_label(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default(),
        syn::Type::Reference(inner) => format!("&{}", type_label(&inner.elem)),
        syn::Type::Ptr(inner) => format!("*{}", type_label(&inner.elem)),
        syn::Type::Slice(inner) => format!("[{}]", type_label(&inner.elem)),
        syn::Type::Array(inner) => format!("[{}; _]", type_label(&inner.elem)),
        syn::Type::Paren(inner) => type_label(&inner.elem),
        syn::Type::Group(inner) => type_label(&inner.elem),
        syn::Type::Tuple(inner) => format!("({})", inner.elems.iter().map(type_label).join(", ")),
        other => other.to_token_stream().to_string(),
    }
}

// ---- ploke -------------------------------------------------------------------------------------

/// The items ploke has, without those that exist only in a test build.
fn ploke_items(dir: &Path) -> Result<Items, XtaskError> {
    let package = dir.display();
    let mut output = syn_parser::try_run_phases_and_merge(dir).map_err(|e| failed(&package, e))?;
    let graph = output
        .extract_merged_graph()
        .ok_or_else(|| failed(&package, "no graph"))?;
    let context = graph
        .crate_context
        .as_ref()
        .ok_or_else(|| failed(&package, "no crate context"))?;
    let cfg = &context.cfg;
    // An item that no build has is kept here, so that it is counted as extra.
    let only_in_tests = |cfgs: &[String]| cfg.includes(cfgs) && !cfg.includes_without_tests(cfgs);

    let mut parents: HashMap<AnyNodeId, ModuleNodeId> = HashMap::new();
    let mut declarations: HashMap<ModuleNodeId, ModuleNodeId> = HashMap::new();
    // rustc's list is of the library. Programs of the same package are trees of their own.
    let library = context.targets.iter().find(|t| t.kind == TargetKind::Lib);
    let library = library.ok_or_else(|| failed(&package, "no library"))?;
    let trees = output.extract_module_trees();
    let is_library = |tree: &&ModuleTree| {
        let root = tree.modules().get(&tree.root());
        root.and_then(|module| module.file_path()) == Some(&library.root)
    };
    let tree = trees.iter().find(is_library);
    let tree = tree.ok_or_else(|| failed(&package, "no tree for the library"))?;
    let links = tree.tree_relations().iter().map(|link| link.rel());
    for relation in graph.relations().iter().chain(links) {
        match relation {
            SyntacticRelation::Contains { source, target } => {
                parents.insert(target.as_any(), *source);
            }
            // A file's module is contained by whatever contains its `mod` line.
            SyntacticRelation::ResolvesToDefinition { source, target }
            | SyntacticRelation::CustomPath { source, target } => {
                declarations.insert(*target, *source);
            }
            _ => {}
        }
    }
    let modules: HashMap<ModuleNodeId, &ModuleNode> = graph
        .modules()
        .iter()
        .filter(|module| tree.modules().contains_key(&module.id))
        .map(|module| (module.id, module))
        .collect();
    let module_of = |id: AnyNodeId| parents.get(&id).and_then(|id| modules.get(id)).copied();

    // Whether a module exists outside tests, and the file it is in.
    let place_of = |id: ModuleNodeId| {
        let (mut active, mut file) = (true, None);
        let mut next = modules.get(&id).copied();
        while let Some(module) = next {
            active &= !only_in_tests(&module.cfgs);
            file = file.or(module.file_path());
            next = match declarations.get(&module.id) {
                Some(declaration) => modules.get(declaration).copied(),
                None => module_of(module.id.as_any()),
            };
        }
        (active, file)
    };
    let place = |id: AnyNodeId, cfgs: &[String]| {
        let module = module_of(id)?;
        let (active, file) = place_of(module.id);
        (active && !only_in_tests(cfgs)).then(|| (module.path.join("::"), file))
    };
    let kind_of = |item: &dyn GraphNode| match item.kind() {
        ItemKind::Method => "method",
        ItemKind::AssocConst => "assoc const",
        ItemKind::AssocType => "assoc type",
        other => unreachable!("a {other:?} in an impl or a trait"),
    };
    let mut items = Items::new();
    let mut add = |item: String| *items.entry(item).or_default() += 1;

    // `#[test]` functions exist only in a test build.
    let is_test = |node: &&FunctionNode| node.attributes.iter().any(|a| a.name == "test");
    for node in graph.functions().iter().filter(|node| !is_test(node)) {
        place(node.id.as_any(), &node.cfgs)
            .map(|(path, _)| add(format!("fn {path}::{}", node.name)));
    }
    for node in graph.consts() {
        place(node.id.as_any(), &node.cfgs)
            .map(|(path, _)| add(format!("const {path}::{}", node.name)));
    }
    for node in graph.statics() {
        place(node.id.as_any(), &node.cfgs)
            .map(|(path, _)| add(format!("static {path}::{}", node.name)));
    }
    for node in graph.macros() {
        place(node.id.as_any(), &node.cfgs)
            .map(|(path, _)| add(format!("macro {path}::{}", node.name)));
    }
    for node in graph.defined_types() {
        let (kind, cfgs) = match node {
            TypeDefNode::Struct(node) => ("struct", &node.cfgs),
            TypeDefNode::Enum(node) => ("enum", &node.cfgs),
            TypeDefNode::TypeAlias(node) => ("type", &node.cfgs),
            TypeDefNode::Union(node) => ("union", &node.cfgs),
        };
        place(node.any_id(), cfgs).map(|(path, _)| add(format!("{kind} {path}::{}", node.name())));
    }
    for node in graph.modules().iter().filter(|module| !module.is_decl()) {
        if node.path.len() > 1 && modules.contains_key(&node.id) && place_of(node.id).0 {
            add(format!("mod {}", node.path.join("::")));
        }
    }
    for node in graph.traits() {
        let Some((path, _)) = place(node.id.as_any(), &node.cfgs) else {
            continue;
        };
        add(format!("trait {path}::{}", node.name));
        for item in node.associated_items() {
            if !only_in_tests(item.cfgs()) {
                let kind = kind_of(item);
                add(format!("{kind} {path}::{}::{}", node.name, item.name()));
            }
        }
    }
    let mut sources: HashMap<&PathBuf, String> = HashMap::new();
    for node in graph.impls() {
        let Some((path, file)) = place(node.id.as_any(), &node.cfgs) else {
            continue;
        };
        let file = file.ok_or_else(|| failed(&path, "an impl in no file"))?;
        if !sources.contains_key(file) {
            let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
            sources.insert(file, text);
        }
        let made = |r: std::ops::Range<usize>, call| graph.macro_calls().iter().find(|c| c.id == call)?.made_text.as_deref()?.get(r);
        let text = match node.span { syn_parser::parser::nodes::ItemSpan::Made { call, start, end } => made(start as usize..end as usize, call), _ => node.span.written().and_then(|r| sources[file].get(r)) };
        let text = text.ok_or_else(|| failed(file.display(), "an impl outside the file"))?;
        let parsed: syn::ItemImpl = syn::parse_str(text).map_err(|e| failed(file.display(), e))?;
        let label = impl_label(&parsed);
        add(format!("impl {path}::{label}"));
        for item in node.associated_items() {
            if !only_in_tests(item.cfgs()) {
                let kind = kind_of(item);
                add(format!("{kind} {path}::{label}::{}", item.name()));
            }
        }
    }
    Ok(items)
}

