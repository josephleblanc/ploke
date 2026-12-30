//! How many impls of a package apply to each of its types, by `PackageImpls`, and with `--rustdoc <file.json>` what
//! rustdoc says about the same package.
//!
//! `cargo run --release -p syn_parser --example impls_of_types -- <package dir> [--rustdoc <file.json>]`

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use syn_parser::GraphAccess;
use syn_parser::parser::nodes::{
    AnyTypeId, ImplNodeId, ItemSpan, OrdinaryTypeDefId, PrimaryNodeId, TypeDefNode,
};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::resolve::impls::{Applying, Doubt, PackageImpls};
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::resolve::unresolved::UnresolvedTypeSource;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dirs, judge) = match args.iter().position(|arg| arg == "--rustdoc") {
        Some(at) => (&args[..at], args.get(at + 1)),
        None => (&args[..], None),
    };
    println!(
        "{:<24} {:>6} {:>6} {:>8} {:>7} {:>7} {:>8} {:>8} {:>6} {:>9} {:>9}",
        "package",
        "types",
        "impls",
        "blanket",
        "pairs",
        "always",
        "narrowed",
        "if",
        "doubt",
        "index ms",
        "ask us"
    );
    for dir in dirs {
        measure(Path::new(dir), judge.map(Path::new));
    }
}

fn measure(dir: &Path, judge: Option<&Path>) {
    let name = dir.file_name().unwrap().to_string_lossy();
    let mut output = match syn_parser::try_run_phases_and_merge(dir) {
        Ok(output) => output,
        Err(error) => return println!("{name}: {error}"),
    };
    let graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    let reports = resolve_types_of_trees(&graph, &trees).expect("types resolve");
    // The library, or else the first program
    let library = graph.library_tree(&trees).map(|tree| tree.root());
    let at = trees.iter().position(|tree| Some(tree.root()) == library);
    let at = at.unwrap_or(0);
    let (homes, start) = (homes(&trees[at]), Instant::now());
    let impls = PackageImpls::new(&graph, &reports[at], |id| homes.contains_key(&id.into()));
    let impls = impls.expect("impls");
    let index_time = start.elapsed();

    let types = graph.defined_types().iter().filter_map(|node| {
        let (id, name, span) = match node {
            TypeDefNode::Struct(node) => (OrdinaryTypeDefId::from(node.id), &node.name, node.span),
            TypeDefNode::Enum(node) => (node.id.into(), &node.name, node.span),
            TypeDefNode::Union(node) => (node.id.into(), &node.name, node.span),
            TypeDefNode::TypeAlias(_) => return None,
        };
        let home = homes.get(&node_id(node))?;
        Some((id, name, span, home))
    });
    let types: Vec<_> = types.collect();
    let start = Instant::now();
    let answers = types.iter().map(|(id, ..)| {
        let asked = impls.type_of(*id).expect("the type");
        impls.applying_to(&asked)
    });
    let answers: Vec<Vec<Applying>> = answers.collect();
    let asking = start.elapsed();

    let all = || answers.iter().flatten();
    let blanket: HashSet<ImplNodeId> = all()
        .filter(|found| found.is_blanket)
        .map(|found| found.imple)
        .collect();
    let count = |is: &dyn Fn(&Applying) -> bool| all().filter(|found| is(found)).count();
    println!(
        "{name:<24} {:>6} {:>6} {:>8} {:>7} {:>7} {:>8} {:>8} {:>6} {:>9.2} {:>9.1}",
        types.len(),
        impls.len(),
        blanket.len(),
        all().count(),
        count(&|f| f.conditions.is_empty() && f.doubts.is_empty() && f.only_for.is_empty()),
        count(&|f| !f.only_for.is_empty()),
        count(&|f| !f.conditions.is_empty()),
        count(&|f| !f.doubts.is_empty()),
        index_time.as_secs_f64() * 1e3,
        asking.as_secs_f64() * 1e6 / types.len().max(1) as f64,
    );

    // The types in the source that leave open what an impl is about
    let mut open = BTreeMap::new();
    for doubt in all().flat_map(|found| &found.doubts) {
        let missed = reports[at].unresolved.iter();
        let mut missed = missed.filter(|missed| Doubt::Type(any_id(missed.source)) == *doubt);
        let what = match missed.next() {
            Some(missed) => format!("{} ({})", missed.path.join("::"), missed.cause.label()),
            None => format!("{doubt:?}"),
        };
        *open.entry(what).or_insert(0) += 1;
    }
    for (what, pairs) in open {
        println!("  doubt in {pairs} pairs: {what}");
    }

    let Some(judge) = judge else { return };
    let mut texts = HashMap::new();
    let mut line_of = |span: ItemSpan, home: &PathBuf| -> Option<(String, usize)> {
        let range = span.written()?;
        let text: &String = texts
            .entry(home.clone())
            .or_insert_with(|| std::fs::read_to_string(home).expect("source"));
        let line = text[..range.end].lines().count();
        let file = home.strip_prefix(dir).unwrap_or(home);
        Some((file.to_string_lossy().into_owned(), line))
    };
    let mut ours: BTreeMap<(String, usize), BTreeSet<(String, usize)>> = BTreeMap::new();
    let mut with_conditions = BTreeSet::new();
    let mut names = HashMap::new();
    let mut made = 0;
    for ((_, name, span, home), found) in types.iter().zip(&answers) {
        let Some(place) = line_of(*span, home) else {
            continue;
        };
        names.insert(place.clone(), name.to_string());
        let own = ours.entry(place.clone()).or_default();
        for applying in found {
            let node = graph.impls().iter().find(|node| node.id == applying.imple);
            let node = node.expect("the impl");
            match line_of(node.span, &homes[&node.id.into()]) {
                Some(line) => {
                    if !applying.conditions.is_empty() {
                        with_conditions.insert((place.clone(), line.clone()));
                    }
                    own.insert(line);
                }
                None => made += 1,
            }
        }
    }
    // Where macro calls end: rustdoc gives what they make that place.
    let calls = graph.macro_calls().iter().filter_map(|call| {
        let range = call.span.written()?;
        let homes = homes.values().collect::<HashSet<_>>().into_iter();
        Some(homes.filter_map(move |home| {
            let text = std::fs::read_to_string(home).ok()?;
            let head = text.get(..range.end)?;
            let file = home.strip_prefix(dir).unwrap_or(home);
            let is_call = text.get(range.clone())?.contains('!');
            is_call.then(|| (file.to_string_lossy().into_owned(), head.lines().count()))
        }))
    });
    let calls = calls.flatten().collect();
    compare(judge, &ours, &with_conditions, &names, &calls);
    println!("{made} pairs with an impl made by a macro are not compared");
}

/// The file of each item of a target, by the module that has it.
fn homes(tree: &ModuleTree) -> HashMap<PrimaryNodeId, PathBuf> {
    let files: HashMap<String, PathBuf> = tree
        .modules()
        .values()
        .filter_map(|module| Some((module.path.join("::"), module.file_path()?.clone())))
        .collect();
    let mut homes = HashMap::new();
    for relation in tree.tree_relations() {
        if let SyntacticRelation::Contains { source, target } = relation.rel()
            && let Some(module) = tree.modules().get(source)
        {
            let mut path = module.path.clone();
            while !path.is_empty() && !files.contains_key(&path.join("::")) {
                path.pop();
            }
            if let Some(file) = files.get(&path.join("::")) {
                homes.insert(*target, file.clone());
            }
        }
    }
    homes
}

fn any_id(source: UnresolvedTypeSource) -> AnyTypeId {
    match source {
        UnresolvedTypeSource::Ordinary(id) => id.into(),
        UnresolvedTypeSource::Trait(id) => id.into(),
        UnresolvedTypeSource::Macro(id) => id.into(),
    }
}

fn node_id(node: &TypeDefNode) -> PrimaryNodeId {
    match node {
        TypeDefNode::Struct(node) => node.id.into(),
        TypeDefNode::Enum(node) => node.id.into(),
        TypeDefNode::Union(node) => node.id.into(),
        TypeDefNode::TypeAlias(node) => node.id.into(),
    }
}

type Place = (String, usize);

fn compare(
    judge: &Path,
    ours: &BTreeMap<Place, BTreeSet<Place>>,
    with_conditions: &BTreeSet<(Place, Place)>,
    names: &HashMap<Place, String>,
    calls: &BTreeSet<Place>,
) {
    let text = std::fs::read_to_string(judge).expect("the output of rustdoc");
    let json: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let index = json["index"].as_object().expect("an index");
    let place = |item: &serde_json::Value| -> Option<Place> {
        let span = item["span"].as_object()?;
        let line = span["end"][0].as_u64()? as usize;
        Some((span["filename"].as_str()?.to_string(), line))
    };
    // Every place where rustdoc has an impl: one from a macro has the place of the call, and is not compared.
    let (mut both, mut foreign, mut elsewhere, mut derived, mut made) = (0, 0, 0, 0, 0);
    let (mut missing, mut extra, mut refused) = (Vec::new(), Vec::new(), 0);
    for (id, item) in index {
        let Some(impls) = ["struct", "enum", "union"]
            .iter()
            .find_map(|kind| item["inner"][*kind]["impls"].as_array())
        else {
            continue;
        };
        let Some(own) = place(item).and_then(|place| Some((ours.get(&place)?, place))) else {
            elsewhere += 1;
            continue;
        };
        let (own, own_place) = own;
        let mut theirs = BTreeSet::new();
        for found in impls {
            let node = &index[&found.to_string()];
            let of_type = &node["inner"]["impl"];
            let is_blanket = !of_type["blanket_impl"].is_null();
            let is_own = of_type["for"]["resolved_path"]["id"].to_string() == *id;
            match place(node) {
                // An impl for `&Lamp` is listed with `Lamp`
                Some((file, _)) if file.starts_with('/') => foreign += 1,
                Some(_) if !(is_own || is_blanket) => {}
                Some(_) if node["attrs"].to_string().contains("automatically_derived") => {
                    derived += 1;
                }
                Some(place) if calls.contains(&place) => made += 1,
                Some(place) => drop(theirs.insert(place)),
                None => foreign += 1,
            }
        }
        let name = &names[&own_place];
        for found in &theirs {
            match own.contains(found) {
                true => both += 1,
                false => missing.push(format!("{name}: {}:{}", found.0, found.1)),
            }
        }
        for found in own.difference(&theirs) {
            match with_conditions.contains(&(own_place.clone(), found.clone())) {
                true => refused += 1,
                false => extra.push(format!("{name}: {}:{}", found.0, found.1)),
            }
        }
    }
    println!(
        "both {both}, only rustdoc {}, only here with conditions {refused}, only here without {}, \
         derived {derived}, from macros {made}, of other packages {foreign}, types not compared {elsewhere}",
        missing.len(),
        extra.len()
    );
    for line in missing.iter().take(12) {
        println!("only rustdoc: {line}");
    }
    for line in extra.iter().take(12) {
        println!("only here: {line}");
    }
}
