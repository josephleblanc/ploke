//! Compares a parsed node with its row in a test table.

use std::path::Path;

use syn_parser::error::SynParserError;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::{GraphAccess, GraphNode};
use syn_parser::parser::nodes::expected::{ExpectedGenericParam, HasExpected, Mismatch};
use syn_parser::parser::nodes::{AnyNodeId, MethodNode};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::types::VisibilityKind;

use super::*;

/// How [`GraphNode`] gives a node of type `N`, such as `GraphNode::as_struct`.
pub type Downcast<N> = fn(&dyn GraphNode) -> Option<&N>;

/// The parsed files of a fixture, made once for each test program.
pub fn parsed_fixture(name: &str) -> &'static [ParsedCodeGraph] {
    match name {
        "fixture_nodes" => &PARSED_FIXTURE_CRATE_NODES,
        "file_dir_detection" => &PARSED_FIXTURE_CRATE_DIR_DETECTION,
        "fixture_path_resolution" => &PARSED_FIXTURE_CRATE_PATH_RESOLUTION,
        "fixture_spp_edge_cases_no_cfg" => &PARSED_FIXTURE_CRATE_SPP_EDGE_CASES_NO_CFG,
        "fixture_spp_edge_cases" => &PARSED_FIXTURE_CRATE_SPP_EDGE_CASES,
        "fixture_types" => &PARSED_FIXTURE_CRATE_TYPES,
        _ => panic!("`{name}` is not in tests/common/parsed_fixtures.rs"),
    }
}

/// Finds the node by an ID that is made again from `args`, compares every field with `row`, and checks that its
/// module contains it.
pub fn check_row<N: HasExpected>(
    args: &'static ParanoidArgs<'static>,
    row: &N::Expected,
    downcast: Downcast<N>,
) -> Result<(&'static N, &'static ParsedCodeGraph), SynParserError> {
    let place = format!(
        "{}/{} {}::{}",
        args.fixture,
        args.relative_file_path,
        args.expected_path.join("::"),
        args.ident
    );
    let made = args.generate_pid(parsed_fixture(args.fixture))?;
    let (graph, id) = (made.target_data(), made.test_pid());
    args.check_graph(graph)?;
    let node = find(graph, id.into(), &place, downcast);
    assert_same(node, row, &place);

    let path: Vec<String> = args.expected_path.iter().map(|s| s.to_string()).collect();
    match graph.find_module_by_path_checked(&path) {
        Ok(parent) => {
            let contains = SyntacticRelation::Contains {
                source: parent.id,
                target: id,
            };
            assert!(
                graph.relations().contains(&contains),
                "{place}: its module has no `Contains` for it"
            );
        }
        // The module of a file is not declared in that file.
        Err(_) => {
            graph.find_module_by_file_path_checked(Path::new(args.relative_file_path))?;
        }
    }
    Ok((node, graph))
}

/// Like [`check_row`], for a method of an `impl` or a trait.
pub fn check_method_row(
    args: &'static AssocParanoidArgs<'static>,
    row: &<MethodNode as HasExpected>::Expected,
) -> Result<(), SynParserError> {
    let place = format!(
        "{}/{} {} {:?}::{}",
        args.fixture,
        args.relative_file_path,
        args.expected_path.join("::"),
        args.owner,
        args.ident
    );
    let made = args.generate_method_pid(parsed_fixture(args.fixture))?;
    let graph = made.target_data();
    args.check_graph(graph)?;
    let node = find(graph, made.test_any_id(), &place, |node| node.as_method());
    assert_same(node, row, &place);
    args.assert_associated_item_relation(graph, made.test_method_id())
}

fn find<'a, N>(
    graph: &'a ParsedCodeGraph,
    id: AnyNodeId,
    place: &str,
    downcast: Downcast<N>,
) -> &'a N {
    let node = graph.find_node_unique(id).unwrap_or_else(|error| {
        panic!("{place}: no node has the ID made from this path, kind and `cfg`: {error}")
    });
    let name = std::any::type_name::<N>();
    downcast(node).unwrap_or_else(|| panic!("{place}: the node with this ID is not a {name}"))
}

fn assert_same<N: HasExpected>(node: &N, row: &N::Expected, place: &str) {
    let mut found: Vec<Mismatch> = Vec::new();
    node.compare(row, "", &mut found);
    let lines: Vec<String> = found.iter().map(|m| format!("\n  {m}")).collect();
    assert!(found.is_empty(), "{place}{}", lines.concat());
}

// Short forms for the rows. A row with more than these say uses `..field("name", visibility)`.

pub fn field(name: &'static str, visibility: VisibilityKind) -> ExpectedFieldNode {
    ExpectedFieldNode {
        name: Some(name),
        ..tuple_field(visibility)
    }
}

pub fn tuple_field(visibility: VisibilityKind) -> ExpectedFieldNode {
    ExpectedFieldNode {
        name: None,
        visibility,
        attributes: vec![],
        cfgs: vec![],
    }
}

pub fn variant(name: &'static str, fields: Vec<ExpectedFieldNode>) -> ExpectedVariantNode {
    ExpectedVariantNode {
        name,
        fields,
        discriminant: None,
        attributes: vec![],
        cfgs: vec![],
    }
}

pub fn param(name: &'static str) -> ExpectedParamData {
    ExpectedParamData {
        name: Some(name),
        is_mutable: false,
        is_self: false,
    }
}

/// `self` or `&self`.
pub fn self_param() -> ExpectedParamData {
    ExpectedParamData {
        is_self: true,
        ..param("self")
    }
}

/// `bounds_count` leaves out the bounds of a `where` clause.
pub fn type_param(name: &'static str, bounds_count: usize) -> ExpectedGenericParam {
    ExpectedGenericParam::Type {
        name,
        bounds_count,
        has_default: false,
    }
}

pub fn lifetime_param(name: &'static str) -> ExpectedGenericParam {
    ExpectedGenericParam::Lifetime {
        name,
        bounds: vec![],
    }
}

pub fn const_param(name: &'static str) -> ExpectedGenericParam {
    ExpectedGenericParam::Const { name }
}
