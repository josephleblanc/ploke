//! `cargo xtask compare-rustc`: which items of a crate ploke has, compared with rustc.
//!
//! What rustc sees was saved once for each pinned crate, after macro expansion and `cfg`, with the
//! package's default features. `--record` makes the saved lists. Comparing compiles nothing, but a package with a
//! build script is checked once by Cargo, in `target/compare-rustc`: ploke reads what the script told Cargo.
//!
//! Imports are not compared. Neither are items inside function bodies, which ploke does not store. Those in the
//! block of a const or static are.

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
    AnyNodeId, AnyTypeId, AsAnyNodeId, FunctionNode, GraphNode, ModuleNode, ModuleNodeId,
    OrdinaryTypeUseId, TypeDefNode,
};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::types::TypeNode;
use syn_parser::resolve::module_tree::ModuleTree;

use crate::error::XtaskError;

const SAVED: &str = "tests/rustc_items";
/// Ends the line of an item that a built-in derive wrote. ploke does not expand derives.
const DERIVED: &str = " (derived)";

/// How often each item occurs. An item is its kind and path, such as `fn crate::a::b`.
type Items = BTreeMap<String, usize>;

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    match args.iter().map(String::as_str).collect_vec()[..] {
        [] => compare_all(),
        ["--record", ref packages @ ..] if !packages.is_empty() => {
            packages.iter().try_for_each(|package| record(package))
        }
        ["--list", package] => list_differences(package),
        _ => Err(XtaskError::new(
            "Usage: cargo xtask compare-rustc [--list <name-version> | --record <name-version>...]",
        )),
    }
}

/// The packages with a saved list.
pub fn pinned_packages() -> Result<Vec<String>, XtaskError> {
    let mut packages: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(SAVED).map_err(|e| failed(SAVED, e))? {
        let path = entry.map_err(|e| failed(SAVED, e))?.path();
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
            ploke_items(&built_package(&package)?)?,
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
    let (rustc, ploke) = (
        saved_items(package)?,
        ploke_items(&built_package(package)?)?,
    );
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
    let path = Path::new(SAVED).join(format!("{package}.txt"));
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

/// Asks rustc for the expanded source of a package and saves its items.
fn record(package: &str) -> Result<(), XtaskError> {
    let work = tempfile::tempdir().map_err(|e| failed("temporary folder", e))?;
    let copy = copy_package(package, work.path())?;

    // `-Zunpretty` needs a nightly compiler, or a variable that makes this one act as one. Build
    // scripts look for that and set other `cfg`s, so only the call that prints may have it.
    let wrapper = work.path().join("rustc");
    let script =
        "#!/bin/sh\ncase \"$*\" in *-Zunpretty*) export RUSTC_BOOTSTRAP=1;; esac\nexec \"$@\"\n";
    std::fs::write(&wrapper, script).map_err(|e| failed(wrapper.display(), e))?;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| failed(wrapper.display(), e))?;
    let output = Command::new("cargo")
        .args(["rustc", "--lib", "--", "-Zunpretty=expanded"])
        .current_dir(&copy)
        .env("RUSTC_WORKSPACE_WRAPPER", &wrapper)
        .env_remove("RUSTC_BOOTSTRAP")
        .env("CARGO_TARGET_DIR", work.path().join("target"))
        .output()
        .map_err(|e| failed("cargo", e))?;
    if !output.status.success() {
        return Err(failed(package, String::from_utf8_lossy(&output.stderr)));
    }
    let expanded = String::from_utf8(output.stdout).map_err(|e| failed(package, e))?;
    let file = syn::parse_file(&expanded).map_err(|e| failed(package, e))?;
    let mut items = Items::new();
    add_items(&file.items, "crate", &mut items)?;

    let version = Command::new("rustc").arg("--version").output();
    let version = version.map_err(|e| failed("rustc", e))?.stdout;
    let mut text = format!(
        "# Library of {package}, default features, expanded by {}",
        String::from_utf8_lossy(&version)
    );
    for (item, count) in &items {
        writeln!(text, "{count} {item}").expect("write to a string");
    }
    let path = Path::new(SAVED).join(format!("{package}.txt"));
    std::fs::write(&path, text).map_err(|e| failed(path.display(), e))?;
    println!(
        "{}: {} items",
        path.display(),
        items.values().sum::<usize>()
    );
    Ok(())
}

/// A copy of a package in this folder that Cargo can build by itself.
fn copy_package(package: &str, folder: &Path) -> Result<PathBuf, XtaskError> {
    let copy = folder.join(package);
    let source = package_dir(package)?;
    let copied = Command::new("cp").arg("-r").args([&source, &copy]).status();
    if !copied.map_err(|e| failed("cp", e))?.success() {
        return Err(failed(source.display(), "could not be copied"));
    }
    let manifest = copy.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).map_err(|e| failed(manifest.display(), e))?;
    let text = without_test_packages(&text).map_err(|e| failed(manifest.display(), e))?;
    std::fs::write(&manifest, text).map_err(|e| failed(manifest.display(), e))?;
    let _ = std::fs::remove_file(copy.join("Cargo.lock"));
    Ok(copy)
}

/// The source of a package. If it has a build script, a copy that Cargo has checked, so that the result of the
/// script is saved. It is made once.
fn built_package(package: &str) -> Result<PathBuf, XtaskError> {
    let source = package_dir(package)?;
    if !source.join("build.rs").is_file() {
        return Ok(source);
    }
    let folder = Path::new("target/compare-rustc");
    let folder = std::path::absolute(folder).map_err(|e| failed(folder.display(), e))?;
    let copy = folder.join(package);
    if copy.join("target").is_dir() {
        return Ok(copy);
    }
    std::fs::create_dir_all(&folder).map_err(|e| failed(folder.display(), e))?;
    let _ = std::fs::remove_dir_all(&copy);
    copy_package(package, &folder)?;
    let checked = Command::new("cargo")
        .args(["check", "--lib"])
        .current_dir(&copy)
        .env_remove("RUSTC_BOOTSTRAP")
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .map_err(|e| failed("cargo", e))?;
    if !checked.status.success() {
        return Err(failed(package, String::from_utf8_lossy(&checked.stderr)));
    }
    Ok(copy)
}

/// The manifest without the packages that only tests use, which would have to be downloaded.
fn without_test_packages(manifest: &str) -> Result<String, toml::de::Error> {
    let mut manifest: toml::Table = toml::from_str(manifest)?;
    let mut removed: Vec<toml::Value> = manifest.remove("dev-dependencies").into_iter().collect();
    let targets = manifest
        .get_mut("target")
        .and_then(|value| value.as_table_mut());
    for (_, target) in targets.into_iter().flatten() {
        let target = target.as_table_mut();
        removed.extend(target.and_then(|target| target.remove("dev-dependencies")));
    }
    // A feature may turn on a feature of such a package, as `package/feature`.
    let removed: Vec<_> = removed
        .iter()
        .filter_map(|value| value.as_table())
        .collect();
    let features = manifest
        .get_mut("features")
        .and_then(|value| value.as_table_mut());
    for (_, enabled) in features.into_iter().flatten() {
        if let Some(enabled) = enabled.as_array_mut() {
            enabled.retain(|feature| {
                let package = feature.as_str().and_then(|feature| feature.split_once('/'));
                !package.is_some_and(|(package, _)| {
                    removed.iter().any(|removed| removed.contains_key(package))
                })
            });
        }
    }
    // Otherwise Cargo looks for a workspace in the folders above.
    manifest.insert("workspace".to_string(), toml::Table::new().into());
    Ok(manifest.to_string())
}

fn add_items<'a>(
    items: impl IntoIterator<Item = &'a syn::Item>,
    module: &str,
    out: &mut Items,
) -> Result<(), XtaskError> {
    let mut add = |kind: &str, name: &dyn std::fmt::Display| {
        *out.entry(format!("{kind} {module}::{name}")).or_default() += 1;
    };
    let (mut modules, mut blocks) = (Vec::new(), Vec::new());
    for item in items {
        match item {
            syn::Item::Const(item) => {
                add("const", &item.ident);
                blocks.push(&*item.expr);
            }
            syn::Item::Enum(item) => add("enum", &item.ident),
            syn::Item::Fn(item) => add("fn", &item.sig.ident),
            syn::Item::Static(item) => {
                add("static", &item.ident);
                blocks.push(&*item.expr);
            }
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
    // `const _: () = { impl .. }`, as derives and macros write it. ploke counts these to the module too.
    for block in blocks {
        if let syn::Expr::Block(block) = block {
            let items = block
                .block
                .stmts
                .iter()
                .filter_map(|statement| match statement {
                    syn::Stmt::Item(item) => Some(item),
                    _ => None,
                });
            add_items(items.collect::<Vec<_>>(), module, out)?;
        }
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

/// As [`type_label`], from the types that ploke has. An item that a macro made has no text in a file.
fn stored_label(id: AnyTypeId, types: &HashMap<AnyTypeId, &TypeNode>) -> String {
    let label = |id: OrdinaryTypeUseId| stored_label(id.into(), types);
    let last = |path: &[String]| path.last().cloned().unwrap_or_default();
    match types[&id] {
        TypeNode::Named(node) => last(&node.path),
        TypeNode::TraitRef(node) => last(&node.path),
        TypeNode::Reference(node) => format!("&{}", label(node.referenced)),
        TypeNode::RawPointer(node) => format!("*{}", label(node.pointee)),
        TypeNode::Slice(node) => format!("[{}]", label(node.element)),
        TypeNode::Array(node) => format!("[{}; _]", label(node.element)),
        TypeNode::Paren(node) => label(node.inner),
        TypeNode::Tuple(node) => {
            format!("({})", node.elements.iter().copied().map(label).join(", "))
        }
        TypeNode::TraitObject(node) => {
            let bounds = node
                .bounds
                .iter()
                .map(|bound| stored_label(bound.trait_ref.into(), types));
            let bounds = bounds
                .chain(node.lifetimes.iter().map(|name| format!("'{name}")))
                .join(" + ");
            format!("dyn {bounds}")
        }
        TypeNode::Never(_) => "!".to_string(),
        TypeNode::Macro(node) => format!("{}!", node.name),
        // None of the saved lists has an impl for one of these. It would be listed as extra.
        TypeNode::Function(_) => "fn".to_string(),
        TypeNode::ImplTrait(_) => "impl".to_string(),
        TypeNode::Inferred(_) => "_".to_string(),
    }
}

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

    // Whether a module exists outside tests.
    let is_active = |id: ModuleNodeId| {
        let mut active = true;
        let mut next = modules.get(&id).copied();
        while let Some(module) = next {
            active &= !only_in_tests(&module.cfgs);
            next = match declarations.get(&module.id) {
                Some(declaration) => modules.get(declaration).copied(),
                None => module_of(module.id.as_any()),
            };
        }
        active
    };
    let place = |id: AnyNodeId, cfgs: &[String]| {
        let module = module_of(id)?;
        (is_active(module.id) && !only_in_tests(cfgs)).then(|| module.path.join("::"))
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
        place(node.id.as_any(), &node.cfgs).map(|path| add(format!("fn {path}::{}", node.name)));
    }
    for node in graph.consts() {
        place(node.id.as_any(), &node.cfgs).map(|path| add(format!("const {path}::{}", node.name)));
    }
    for node in graph.statics() {
        place(node.id.as_any(), &node.cfgs)
            .map(|path| add(format!("static {path}::{}", node.name)));
    }
    for node in graph.macros() {
        place(node.id.as_any(), &node.cfgs).map(|path| add(format!("macro {path}::{}", node.name)));
    }
    for node in graph.defined_types() {
        let (kind, cfgs) = match node {
            TypeDefNode::Struct(node) => ("struct", &node.cfgs),
            TypeDefNode::Enum(node) => ("enum", &node.cfgs),
            TypeDefNode::TypeAlias(node) => ("type", &node.cfgs),
            TypeDefNode::Union(node) => ("union", &node.cfgs),
        };
        place(node.any_id(), cfgs).map(|path| add(format!("{kind} {path}::{}", node.name())));
    }
    for node in graph.modules().iter().filter(|module| !module.is_decl()) {
        if node.path.len() > 1 && modules.contains_key(&node.id) && is_active(node.id) {
            add(format!("mod {}", node.path.join("::")));
        }
    }
    for node in graph.traits() {
        let Some(path) = place(node.id.as_any(), &node.cfgs) else {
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
    let types = graph.type_graph().iter();
    let types: HashMap<AnyTypeId, &TypeNode> = types.map(|node| (node.id(), node)).collect();
    for node in graph.impls() {
        let Some(path) = place(node.id.as_any(), &node.cfgs) else {
            continue;
        };
        let trait_name = node.trait_type.map(|id| {
            let sign = if node.is_negative { "!" } else { "" };
            format!("{sign}{} for ", stored_label(id.into(), &types))
        });
        let trait_name = trait_name.unwrap_or_default();
        let label = format!(
            "<{trait_name}{}>",
            stored_label(node.self_type.into(), &types)
        );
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Source without macros or `cfg`, where both sides must agree.
    const PLAIN: &str = r#"
        pub struct Lamp<T>(T);
        pub union Bits { a: u8 }
        enum Colour { Red }
        type Short = Lamp<u8>;
        const _: () = { struct Hidden; const DEEP: u8 = { impl Hidden { fn glow(&self) {} } 1 }; };
        static COUNT: u8 = 0;
        macro_rules! local { () => {}; }
        trait Shape { const SIDES: u8; type Unit = u8; fn area(&self); }
        impl<T> Lamp<T> { const WATTS: u8 = 1; fn glow(&self) {} }
        impl<T> Shape for Lamp<Vec<T>> { const SIDES: u8 = 1; type Unit = u8; fn area(&self) {} }
        impl Shape for &'static [(u8, Colour)] { const SIDES: u8 = 2; fn area(&self) {} }
        mod inner { pub fn deep() {} pub mod more { impl super::super::Colour { fn red() {} } } }
    "#;

    fn package(source: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir(dir.path().join("src")).expect("src");
        let manifest = "[package]\nname = \"lamp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
        std::fs::write(dir.path().join("src/lib.rs"), source).expect("source");
        dir
    }

    fn expected(source: &str) -> Items {
        let mut items = Items::new();
        let file = syn::parse_file(source).expect("source parses");
        add_items(&file.items, "crate", &mut items).expect("items");
        items
    }

    #[test]
    fn plain_source_has_no_differences() {
        let expected = expected(PLAIN);
        assert_eq!(expected["assoc type crate::<Shape for Lamp>::Unit"], 1);
        assert_eq!(
            expected["method crate::<Shape for &[(u8, Colour)]>::area"],
            1
        );
        assert_eq!(expected["method crate::inner::more::<Colour>::red"], 1);
        assert_eq!(ploke_items(package(PLAIN).path()).expect("items"), expected);
    }

    #[test]
    fn items_of_test_builds_are_left_out() {
        let dir = package(&format!(
            "{PLAIN}\n#[cfg(test)] mod tests;\n#[cfg(all(test, unix))] fn helper() {{}}\n#[test] fn alone() {{}}\n\
             impl Colour {{ #[cfg(test)] fn only_tests() {{}} #[cfg(test)] const TESTS: u8 = 1; #[cfg(windows)] fn nowhere() {{}} }}\n"
        ));
        let tests = "mod nested { fn a() {} }\n#[test] fn b() {}\n";
        std::fs::write(dir.path().join("src/tests.rs"), tests).expect("tests");
        let program = "fn main() {}\nmod part { pub struct Program; }\n";
        std::fs::write(dir.path().join("src/main.rs"), program).expect("program");
        let mut expected = expected(PLAIN);
        expected.insert("impl crate::<Colour>".to_string(), 1);
        assert_eq!(ploke_items(dir.path()).expect("items"), expected);
    }

    #[test]
    fn a_missing_item_is_reported() {
        let mut fewer = expected(PLAIN);
        fewer.remove("fn crate::inner::deep");
        let missing = minus(&expected(PLAIN), &fewer);
        assert_eq!(
            missing,
            Items::from([("fn crate::inner::deep".to_string(), 1)])
        );
        assert!(minus(&fewer, &expected(PLAIN)).is_empty());
    }

    #[test]
    fn test_packages_are_removed_from_the_manifest() {
        let manifest = "[features]\ntest = [\"suite/all\", \"real/all\"]\n[dependencies]\nreal = \"1\"\n\
                        [dev-dependencies]\nsuite = \"1\"\n[target.'cfg(unix)'.dev-dependencies]\nother = \"1\"\n";
        let left: toml::Table = without_test_packages(manifest).unwrap().parse().unwrap();
        assert_eq!(left["features"]["test"].as_array().unwrap().len(), 1);
        assert!(!left.contains_key("dev-dependencies"));
        assert!(left["target"]["cfg(unix)"].as_table().unwrap().is_empty());
    }
}
