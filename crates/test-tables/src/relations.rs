//! The relations that a file has to have follow from its nodes, so nobody writes them down.
//!
//! Which fields, variants and associated items a node has is in its row, and so is where in the file it is. An item
//! belongs to the innermost module around it, and to the const or static around it if there is one in between.
//! So a relation is wrong if a row is wrong, or if [`miscounts`] says so.

use std::collections::BTreeMap;

use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{InitializerId, ModuleNodeId, PrimaryNodeId, TypeDefNode};
use syn_parser::parser::relations::SyntacticRelation::{self, *};

use crate::fixtures::FixtureFile;
use crate::ledger::span;
use crate::names::Names;
use crate::table::all_nodes;

/// A relation that is not there as often as it should be, which is once or never.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Miscount {
    pub relation: SyntacticRelation,
    pub expected: usize,
    pub found: usize,
}

/// Compares `relations` with those that the nodes of the file call for.
pub fn miscounts(file: &ParsedCodeGraph, relations: &[SyntacticRelation]) -> Vec<Miscount> {
    compare(expected(file), relations.iter().copied())
}

/// Every relation that is not in both the same number of times. `expected` has each relation once.
pub fn compare(
    expected: impl IntoIterator<Item = SyntacticRelation>,
    found: impl IntoIterator<Item = SyntacticRelation>,
) -> Vec<Miscount> {
    let mut counts: BTreeMap<_, (usize, usize)> = BTreeMap::new();
    for relation in expected {
        counts.entry(relation).or_default().0 += 1;
    }
    for relation in found {
        counts.entry(relation).or_default().1 += 1;
    }
    let wrong = counts.into_iter().filter(|(_, count)| *count != (1, 1));
    wrong
        .map(|(relation, (expected, found))| Miscount {
            relation,
            expected,
            found,
        })
        .collect()
}

/// The relations between modules are not among them: those come from merging the files, and so do those of an import with
/// what it brings in.
fn expected(file: &ParsedCodeGraph) -> Vec<SyntacticRelation> {
    let mut all = of_places(file);
    for node in file.defined_types() {
        match node {
            TypeDefNode::Struct(node) => {
                let (source, targets) = (node.id, node.fields.iter().map(|field| field.id));
                all.extend(targets.map(|target| StructField { source, target }));
            }
            TypeDefNode::Union(node) => {
                let (source, targets) = (node.id, node.fields.iter().map(|field| field.id));
                all.extend(targets.map(|target| UnionField { source, target }));
            }
            TypeDefNode::Enum(node) => {
                for variant in &node.variants {
                    let (source, target) = (node.id, variant.id);
                    all.push(EnumVariant { source, target });
                    let (source, targets) = (variant.id, variant.fields.iter().map(|f| f.id));
                    all.extend(targets.map(|target| VariantField { source, target }));
                }
            }
            TypeDefNode::TypeAlias(_) => {}
        }
    }
    macro_rules! associated_items {
        ($nodes:expr, $relation:ident) => {
            for node in $nodes {
                let methods = node.methods.iter().map(|item| item.id.into());
                let consts = node.assoc_consts.iter().map(|item| item.id.into());
                let types = node.assoc_types.iter().map(|item| item.id.into());
                let (source, targets) = (node.id, methods.chain(consts).chain(types));
                all.extend(targets.map(|target| $relation { source, target }));
            }
        };
    }
    associated_items!(file.impls(), ImplAssociatedItem);
    associated_items!(file.traits(), TraitAssociatedItem);
    all
}

/// The relations of each item with what is around it in the text.
fn of_places(file: &ParsedCodeGraph) -> Vec<SyntacticRelation> {
    let nodes = all_nodes(file).into_iter();
    let items = nodes.filter_map(|node| {
        let id = PrimaryNodeId::try_from(node.any_id()).ok()?;
        let is_file = node.as_module().is_some_and(|node| node.is_file_based());
        Some((id, span(node), is_file))
    });
    let items: Vec<_> = items.collect();
    let mut all = Vec::new();
    for (target, (start, end), is_file) in &items {
        if *is_file {
            continue;
        }
        let around = items.iter().filter(|(id, place, is_file)| {
            // An item can fill its file. Otherwise what has the same place is beside it, as the names of a `use`.
            let is_larger = *is_file || *place != (*start, *end);
            id != target && is_larger && place.0 <= *start && *end <= place.1
        });
        let mut around: Vec<_> = around.collect();
        around.sort_by_key(|(_, (start, end), is_file)| (*is_file, end - start));
        let mut around = around.into_iter().map(|(id, ..)| *id);
        if let Some(Ok(source)) = around.clone().next().map(InitializerId::try_from) {
            let target = *target;
            all.push(InitializerItem { source, target });
        }
        let source = around.find_map(|id| ModuleNodeId::try_from(id).ok());
        let source = source.expect("a file is a module");
        all.push(Contains {
            source,
            target: *target,
        });
        if let PrimaryNodeId::Import(target) = *target {
            all.push(ModuleImports { source, target });
        }
    }
    all
}

/// The message for a file. Empty if every relation is as expected.
pub fn problems(file: &FixtureFile) -> String {
    let wrong = miscounts(file.graph, file.graph.relations());
    message(&wrong, &Names::of_file(file))
}

pub fn message(wrong: &[Miscount], names: &Names) -> String {
    let times = |count| match count {
        0 => "not there".to_string(),
        1 => "once".to_string(),
        _ => format!("{count} times"),
    };
    let ends = |relation: &SyntacticRelation| {
        let (source, target) = (names.of(relation.source()), names.of(relation.target()));
        format!("from {source}\n    to {target}")
    };
    let lines = wrong.iter().map(|one| {
        let Miscount {
            relation,
            expected,
            found,
        } = one;
        let mut line = format!(
            "  {} {}\n    expected  {}\n    found     {}",
            relation.kind_str(),
            ends(relation),
            times(*expected),
            times(*found)
        );
        // If one end is wrong, the relation is there with another end.
        let others = wrong
            .iter()
            .map(|other| (other.relation, other))
            .filter(|(other, count)| {
                let is_same_kind = other.kind_str() == relation.kind_str();
                let shares_end = other.trg_eq_trg(*relation) || other.source() == relation.source();
                is_same_kind && shares_end && found < expected && count.found > count.expected
            });
        for (other, _) in others {
            line += &format!(", but there is one {}", ends(&other));
        }
        line + "\n"
    });
    lines.collect()
}
