//! Every item of a fixture has a row in one of the tables. So one that no table describes is found, and one that the
//! parser makes up.

use std::collections::{BTreeSet, HashMap};

use crate::common::rows::parsed_fixture;
use crate::common::{AssocParanoidArgs, ParanoidArgs};
use ploke_core::ItemKind;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::{CodeGraph, GraphNode};
use syn_parser::parser::nodes::{AnyNodeId, TypeDefNode};

use super::assoc_nodes::{consts_and_types, methods};
use super::nodes::*;

fn items(graph: &CodeGraph) -> Vec<&dyn GraphNode> {
    // Without `..`, so that the compiler asks about a new list.
    let CodeGraph {
        functions,
        defined_types,
        impls,
        traits,
        modules,
        consts,
        statics,
        macros,
        use_statements,
        // `type_relations_v2` checks these.
        type_graph: _,
        relations: _,
        // Not nodes: what could not be read.
        macro_calls: _,
        foreign_types: _,
        unread_items: _,
        codes: _,
        code_words: _,
        code_blocks: _,
    } = graph;
    let mut items: Vec<&dyn GraphNode> = Vec::new();
    items.extend(functions.iter().map(|n| n as &dyn GraphNode));
    items.extend(defined_types.iter().map(|n| match n {
        TypeDefNode::Struct(n) => n as &dyn GraphNode,
        TypeDefNode::Enum(n) => n,
        TypeDefNode::TypeAlias(n) => n,
        TypeDefNode::Union(n) => n,
    }));
    for node in impls {
        items.push(node);
        items.extend(node.associated_items());
    }
    for node in traits {
        items.push(node);
        items.extend(node.associated_items());
    }
    items.extend(modules.iter().map(|n| n as &dyn GraphNode));
    items.extend(consts.iter().map(|n| n as &dyn GraphNode));
    items.extend(statics.iter().map(|n| n as &dyn GraphNode));
    items.extend(macros.iter().map(|n| n as &dyn GraphNode));
    items.extend(use_statements.iter().map(|n| n as &dyn GraphNode));
    items
}

/// The IDs that the rows for a fixture stand for.
fn in_tables(fixture: &str, graphs: &'static [ParsedCodeGraph]) -> BTreeSet<AnyNodeId> {
    let tables: [&'static HashMap<&'static str, ParanoidArgs<'static>>; 12] = [
        &consts::EXPECTED_CONSTS_ARGS,
        &enums::EXPECTED_ENUMS_ARGS,
        &functions::EXPECTED_FUNCTIONS_ARGS,
        &impls::EXPECTED_IMPL_ARGS,
        &imports::EXPECTED_IMPORTS_ARGS,
        &macro_defs::EXPECTED_MACRO_ARGS,
        &modules::EXPECTED_MODULES_ARGS,
        &statics::EXPECTED_STATICS_ARGS,
        &structs::EXPECTED_STRUCTS_ARGS,
        &traits::EXPECTED_TRAITS_ARGS,
        &type_alias::EXPECTED_TYPE_ALIASES_ARGS,
        &unions::EXPECTED_UNION_ARGS,
    ];
    let associated: [(
        &'static HashMap<&'static str, AssocParanoidArgs<'static>>,
        _,
    ); 3] = [
        (&methods::EXPECTED_METHOD_ARGS, ItemKind::Method),
        (&consts_and_types::EXPECTED_CONST_ARGS, ItemKind::AssocConst),
        (&consts_and_types::EXPECTED_TYPE_ARGS, ItemKind::AssocType),
    ];
    let mut ids = BTreeSet::new();
    for (key, args) in tables.into_iter().flatten() {
        if args.fixture == fixture {
            let made = args.generate_pid(graphs);
            let made = made.unwrap_or_else(|error| panic!("`{key}`: {error}"));
            ids.insert(made.test_pid().into());
        }
    }
    let lists = [
        fixture_items::TYPE_ALIASES,
        fixture_items::MODULES,
        fixture_items::STRUCTS,
        fixture_items::FUNCTIONS,
        fixture_items::TRAITS,
        fixture_items::ENUMS,
        fixture_items::USES,
        lamps::MODULES,
        lamps::USES,
        lamps::STRUCTS,
        lamps::ENUMS,
        lamps::UNIONS,
        lamps::TYPE_ALIASES,
        lamps::CONSTS,
        lamps::STATICS,
        lamps::MACROS,
        lamps::FUNCTIONS,
        lamps::TRAITS,
        lamps::IMPLS,
    ];
    for args in lists.into_iter().flatten() {
        if args.fixture == fixture {
            let made = args.generate_pid(graphs);
            let made = made.unwrap_or_else(|error| panic!("`{}`: {error}", args.ident));
            ids.insert(made.test_pid().into());
        }
    }
    let lists = [
        (lamps::ASSOC_CONSTS, ItemKind::AssocConst),
        (lamps::ASSOC_TYPES, ItemKind::AssocType),
        (lamps::METHODS, ItemKind::Method),
    ];
    for (list, kind) in lists {
        for args in list.iter().filter(|args| args.fixture == fixture) {
            let made = args.generate_pid(graphs, kind);
            let made = made.unwrap_or_else(|error| panic!("`{}`: {error}", args.ident));
            ids.insert(made.test_any_id());
        }
    }
    for (table, kind) in associated {
        for (key, args) in table {
            if args.fixture == fixture {
                let made = args.generate_pid(graphs, kind);
                let made = made.unwrap_or_else(|error| panic!("`{key}`: {error}"));
                ids.insert(made.test_any_id());
            }
        }
    }
    ids
}

/// That each row has an item is what the tests of the rows check. `others` are the items without a row.
fn assert_every_item_has_a_row(fixture: &str, others: &[&str]) {
    let graphs = parsed_fixture(fixture);
    let ids = in_tables(fixture, graphs);
    let mut without = Vec::new();
    for graph in graphs {
        let file = graph.file_path.file_name().unwrap().to_string_lossy();
        if file == "new_test_module.rs" {
            // No `mod` names this file, so linking drops it.
            continue;
        }
        for item in items(&graph.graph) {
            if !ids.contains(&item.any_id()) {
                without.push(format!("{file}: {:?} {}", item.kind(), item.name()));
            }
        }
    }
    without.sort();
    assert_eq!(without, others, "items of {fixture} without a row");
}

#[test]
fn every_item_of_fixture_nodes() {
    // The impls of derives, which `derives` checks, and items in the code of functions, which `items_in_code` checks.
    let others = [
        "enums.rs: Impl impl block",
        "enums.rs: Impl impl block",
        "enums.rs: Method clone",
        "enums.rs: Method fmt",
        "imports.rs: Impl impl block",
        "imports.rs: Impl impl block",
        "imports.rs: Method process",
        "imports.rs: Method required_method",
        "imports.rs: Struct DummyTraitUser",
        "imports.rs: Struct GenTraitImpl",
        "structs.rs: Impl impl block",
        "structs.rs: Method fmt",
    ];
    assert_every_item_has_a_row("fixture_nodes", &others);
}

#[test]
fn every_item_of_fixture_proc_macros() {
    assert_every_item_has_a_row("fixture_proc_macros", &[]);
}

#[test]
fn every_item_of_fixture_lamps() {
    // Its ID is made from that of the `const` it is in, and a row knows only modules. `initializer_items` checks such
    // items. The others are the impls of derives, which `derives` checks.
    let others = [
        "lib.rs: Function hidden",
        "lib.rs: Impl impl block",
        "lib.rs: Impl impl block",
        "lib.rs: Method eq",
        "lib.rs: Method fmt",
    ];
    assert_every_item_has_a_row("fixture_lamps", &others);
}
