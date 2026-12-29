//! What must stay the same when only type IDs change: the node IDs of a package, and which names lead to which items.
//! Prints a hash of each set, or with `DUMP=1` the links. To run: as `pkg_counts.rs`.
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use ploke_core::IdTrait;
use syn_parser::GraphAccess;
use syn_parser::parser::nodes::{AnyTypeId, AsAnyNodeId};
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::types::TypeNode;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

fn hash(set: &BTreeSet<String>) -> u64 {
    let mut hasher = DefaultHasher::new();
    set.hash(&mut hasher);
    hasher.finish()
}

fn main() {
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let mut output = match syn_parser::try_run_phases_and_merge(path) {
            Ok(output) => output,
            Err(error) => {
                let error = error.to_string().replace('\n', " ");
                println!("{name} error {}", error.chars().take(150).collect::<String>());
                continue;
            }
        };
        let graph = output.extract_merged_graph().unwrap();
        let trees = output.extract_module_trees();
        let mut nodes = BTreeSet::new();
        let shared = graph.relations().iter().copied();
        for link in shared.chain(trees.iter().flat_map(|tree| tree.tree_relations()).map(|link| *link.rel())) {
            nodes.insert(link.source().uuid().to_string());
            nodes.insert(link.target().uuid().to_string());
        }
        let types: std::collections::HashMap<AnyTypeId, &TypeNode> =
            graph.type_graph().iter().map(|node| (node.id(), node)).collect();
        let named = |id: AnyTypeId| match types[&id] {
            TypeNode::Named(node) => node.path.last().cloned().unwrap_or_default(),
            TypeNode::TraitRef(node) => node.path.last().cloned().unwrap_or_default(),
            other => panic!("a link that starts at {other:?}"),
        };
        let mut links = BTreeSet::new();
        let mut gaps = 0;
        for (tree, report) in resolve_types_of_trees(&graph, &trees).unwrap().iter().enumerate() {
            gaps += report.unresolved.len();
            for link in &report.relations {
                let (kind, source, target) = match link {
                    TypeRelation::Ordinary { source, target } => ("type", named((*source).into()), target.as_any()),
                    TypeRelation::Trait { source, target } => ("trait", named((*source).into()), target.as_any()),
                };
                links.insert(format!("{tree} {kind} {source} {target:?}"));
            }
        }
        if std::env::var("DUMP").is_ok() {
            links.iter().for_each(|link| println!("{link}"));
        }
        println!(
            "{name} ok nodes={}:{:x} links={}:{:x} gaps={gaps} types={}",
            nodes.len(), hash(&nodes), links.len(), hash(&links), types.len()
        );
    }
}
