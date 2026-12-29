//! `cargo xtask compare-rustc`: which items of a crate ploke has, compared with rustc, and why
//! the others are missing.
//!
//! What rustc sees was saved once for each pinned crate, after macro expansion and `cfg`, with the
//! package's default features. So comparing compiles nothing. `--record` makes the saved lists.
//!
//! Imports are not compared. Neither are items inside function bodies, which ploke does not store.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use itertools::Itertools;
use ploke_core::ItemKind;
use syn_parser::discovery::TargetKind;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{
    AnyNodeId, AsAnyNodeId, FunctionNode, GraphNode, ModuleNode, ModuleNodeId, TypeDefNode,
};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::visitor::ActiveCfg;
use syn_parser::resolve::module_tree::ModuleTree;

use crate::error::XtaskError;

mod cause;
#[cfg(test)]
mod cause_tests;
mod labels;
mod origin;
mod record;

use cause::{Kind, Missing, Unexplained};
use labels::Types;
use record::{Recorded, Recorder};

const SAVED: &str = "tests/rustc_items";

/// How often each item occurs. An item is its kind and path, such as `fn crate::a::b`.
type Items = BTreeMap<String, usize>;

/// What ploke finds in a package.
struct Ploke {
    items: Items,
    cfg: ActiveCfg,
}

pub fn run(args: Vec<String>) -> Result<(), XtaskError> {
    match args.iter().map(String::as_str).collect_vec()[..] {
        [] => compare_all(),
        ["--record", ref packages @ ..] if !packages.is_empty() => {
            let recorder = Recorder::build()?;
            packages.iter().try_for_each(|name| recorder.save(name))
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

/// Both sides of a comparison.
struct Comparison {
    rustc: Recorded,
    ploke: Ploke,
    missing: Vec<Missing>,
    unexplained: Vec<Unexplained>,
}

impl Comparison {
    fn of(package: &str) -> Result<Self, XtaskError> {
        let ploke = ploke_items(&package_dir(package)?)?;
        Ok(Self::new(Recorded::read(package)?, ploke))
    }

    fn new(rustc: Recorded, ploke: Ploke) -> Self {
        let (missing, unexplained) = cause::missing(&rustc, &ploke);
        Self {
            rustc,
            ploke,
            missing,
            unexplained,
        }
    }

    /// The items that ploke has and rustc does not.
    fn extra(&self) -> Items {
        let mut extra = self.ploke.items.clone();
        for (item, origins) in self.rustc.iter() {
            if let Some(count) = extra.get_mut(item) {
                *count = count.saturating_sub(origins.values().sum());
            }
        }
        extra.retain(|_, count| *count > 0);
        extra
    }

    /// How many items are missing for each cause, by its kind and name.
    fn by_cause(&self) -> BTreeMap<Kind, BTreeMap<String, usize>> {
        let mut kinds: BTreeMap<Kind, BTreeMap<String, usize>> = BTreeMap::new();
        for Missing { cause, count, .. } in &self.missing {
            let names = kinds.entry(cause.kind()).or_default();
            *names.entry(cause.name()).or_default() += count;
        }
        kinds
    }
}

fn compare_all() -> Result<(), XtaskError> {
    let mut compared = Vec::new();
    for package in pinned_packages()? {
        let comparison = Comparison::of(&package)?;
        compared.push((package, comparison));
    }
    let heads = ["rustc", "ploke", "extra", "missing"].into_iter();
    let heads = heads.chain(Kind::ALL.map(Kind::short));
    let heads = heads.map(|head| format!("{head:>8}")).join(" ");
    println!("{:<18} {heads}", "crate");
    for (package, comparison) in &compared {
        let kinds = comparison.by_cause();
        let of_kind = |kind| kinds.get(&kind).map_or(0, |names| names.values().sum());
        let counts = [
            comparison.rustc.total(),
            comparison.ploke.items.values().sum(),
            comparison.extra().values().sum(),
            comparison.missing.iter().map(|m| m.count).sum(),
        ];
        let counts = counts.into_iter().chain(Kind::ALL.map(of_kind));
        let counts = counts.map(|count| format!("{count:>8}")).join(" ");
        println!("{package:<18} {counts}");
    }
    println!("\nMissing, by cause:");
    for (package, comparison) in &compared {
        println!("\n{package}");
        for (kind, names) in comparison.by_cause() {
            let names = names
                .into_iter()
                .sorted_by_key(|(_, count)| usize::MAX - count);
            let names = names
                .map(|(name, count)| format!("{count} {name}"))
                .join(", ");
            println!("  {}: {names}", kind.meaning());
        }
    }
    let unexplained = compared.iter().flat_map(|(package, comparison)| {
        let items = comparison.unexplained.iter();
        items.map(move |item| format!("{package}: {item}"))
    });
    all_explained(unexplained.collect())
}

fn list_differences(package: &str) -> Result<(), XtaskError> {
    let comparison = Comparison::of(package)?;
    for Missing { item, count, cause } in &comparison.missing {
        println!("missing {count} {item} ({cause})");
    }
    for (item, count) in comparison.extra() {
        println!("extra {count} {item}");
    }
    let unexplained = comparison.unexplained.iter();
    all_explained(unexplained.map(Unexplained::to_string).collect())
}

/// A missing item without a cause is a fault to look into, so it ends the command with an error.
fn all_explained(unexplained: Vec<String>) -> Result<(), XtaskError> {
    if unexplained.is_empty() {
        return Ok(());
    }
    let problem = format!("missing without a cause:\n{}", unexplained.join("\n"));
    Err(XtaskError::validation(problem)
        .with_recovery("Fix ploke, or make the list again with `--record` if it is out of date"))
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

// ---- ploke -------------------------------------------------------------------------------------

/// The items ploke has, without those that exist only in a test build.
fn ploke_items(dir: &Path) -> Result<Ploke, XtaskError> {
    let package = dir.display();
    let mut output = syn_parser::try_run_phases_and_merge(dir).map_err(|e| failed(&package, e))?;
    let graph = output
        .extract_merged_graph()
        .ok_or_else(|| failed(&package, "no graph"))?;
    let context = graph
        .crate_context
        .as_ref()
        .ok_or_else(|| failed(&package, "no crate context"))?;
    let cfg = ActiveCfg::from_crate_context(context).map_err(|e| failed(&package, e))?;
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
    let types = Types::of(&graph);
    let mut sources: HashMap<&PathBuf, String> = HashMap::new();
    for node in graph.impls() {
        let Some((path, file)) = place(node.id.as_any(), &node.cfgs) else {
            continue;
        };
        // The graph drops the `!` of `impl !Trait for Type`, so that is read from the file.
        let mut negative = false;
        if node.trait_type.is_some() {
            let file = file.ok_or_else(|| failed(&path, "an impl in no file"))?;
            if !sources.contains_key(file) {
                let text = std::fs::read_to_string(file).map_err(|e| failed(file.display(), e))?;
                sources.insert(file, text);
            }
            let text = sources[file].get(node.span.0..node.span.1);
            let text = text.ok_or_else(|| failed(file.display(), "an impl outside the file"))?;
            let parsed: syn::ItemImpl =
                syn::parse_str(text).map_err(|e| failed(file.display(), e))?;
            negative = matches!(parsed.trait_, Some((Some(_), ..)));
        }
        let label = types.impl_label(node, negative)?;
        add(format!("impl {path}::{label}"));
        for item in node.associated_items() {
            if !only_in_tests(item.cfgs()) {
                let kind = kind_of(item);
                add(format!("{kind} {path}::{label}::{}", item.name()));
            }
        }
    }
    Ok(Ploke { items, cfg })
}
