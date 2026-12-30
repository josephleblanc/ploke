//! Compares a parsed node with its row in a test table.

use std::path::Path;

use ploke_core::TrackingHash;
use proc_macro2::TokenStream;
use quote::ToTokens;
use syn_parser::error::SynParserError;
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::graph::{GraphAccess, GraphNode};
use syn_parser::parser::nodes::expected::{ExpectedGenericParam, InFile, ItemText, Mismatch};
use syn_parser::parser::nodes::{
    Abi, AnyNodeId, AssocConstNode, AssocTypeNode, ExpectedFnHeader, MethodNode,
};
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
        "fixture_lamps" => &PARSED_FIXTURE_CRATE_LAMPS,
        "fixture_proc_macros" => &PARSED_FIXTURE_CRATE_PROC_MACROS,
        "fixture_spp_edge_cases_no_cfg" => &PARSED_FIXTURE_CRATE_SPP_EDGE_CASES_NO_CFG,
        "fixture_spp_edge_cases" => &PARSED_FIXTURE_CRATE_SPP_EDGE_CASES,
        "fixture_types" => &PARSED_FIXTURE_CRATE_TYPES,
        _ => panic!("`{name}` is not in syn_parser_fixtures/src/parsed_fixtures.rs"),
    }
}

/// Finds the node by an ID that is made again from `args`, compares every field with `row`, and checks that its
/// module contains it.
pub fn check_row<N: InFile>(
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
    assert_same(args.fixture, graph, node, row, &place);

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

/// A method, const or type of an `impl` or a trait.
pub trait Associated: InFile {
    const KIND: ItemKind;
}

impl Associated for MethodNode {
    const KIND: ItemKind = ItemKind::Method;
}

impl Associated for AssocConstNode {
    const KIND: ItemKind = ItemKind::AssocConst;
}

impl Associated for AssocTypeNode {
    const KIND: ItemKind = ItemKind::AssocType;
}

/// Like [`check_row`], for an associated item.
pub fn check_assoc_row<N: Associated>(
    args: &'static AssocParanoidArgs<'static>,
    row: &N::Expected,
    downcast: Downcast<N>,
) -> Result<(), SynParserError> {
    let place = format!(
        "{}/{} {} {:?}::{}",
        args.fixture,
        args.relative_file_path,
        args.expected_path.join("::"),
        args.owner,
        args.ident
    );
    let made = args.generate_pid(parsed_fixture(args.fixture), N::KIND)?;
    let graph = made.target_data();
    args.check_graph(graph)?;
    let node = find(graph, made.test_any_id(), &place, downcast);
    assert_same(args.fixture, graph, node, row, &place);
    args.assert_associated_item_relation(graph, made.test_id())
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

/// Compares the fields, the span with where the text of the row is in the file, and the hash with that of the text.
fn assert_same<N: InFile>(
    fixture: &str,
    graph: &ParsedCodeGraph,
    node: &N,
    row: &N::Expected,
    place: &str,
) {
    let mut found: Vec<Mismatch> = Vec::new();
    node.compare(row, "", &mut found);

    let file = std::fs::read_to_string(&graph.file_path).expect("file of a fixture");
    let mut differs = |at: &str, expected: String, actual: String| {
        if expected != actual {
            let at = at.to_string();
            found.push(Mismatch {
                at,
                expected,
                found: actual,
            });
        }
    };
    let show = |(start, end)| format!("{start}..{end} {:?}", file.get(start..end));
    let span = N::text(row)
        .find(&file)
        .unwrap_or_else(|error| panic!("{place}: text: {error}"));
    differs(
        "span",
        show(span),
        node.span()
            .written()
            .map_or("made by a macro".to_string(), |range| {
                show((range.start, range.end))
            }),
    );
    if let Some(hash) = node.hash() {
        let tokens = parsed(&file[span.0..span.1]);
        let root = fixtures_crates_dir().join(fixture);
        let path = PackagePath::new(&root, &graph.file_path).expect("a path in the fixture");
        let made = TrackingHash::generate(graph.crate_namespace, &path, &tokens);
        differs(
            "tracking_hash",
            format!("{:?}", Some(made)),
            format!("{hash:?}"),
        );
    }
    let lines: Vec<String> = found.iter().map(|m| format!("\n  {m}")).collect();
    assert!(found.is_empty(), "{place}{}", lines.concat());
}

/// The tokens as `syn` prints them after parsing, which is what the parser hashes: `> ;` where the text has `>;`.
fn parsed(text: &str) -> TokenStream {
    // A method without a body and a type without a value are not items outside of a trait.
    let method = syn::parse_str::<syn::TraitItemFn>(text).map(|item| item.to_token_stream());
    let unset = || {
        let item = syn::parse_str::<syn::TraitItemType>(text).ok();
        item.filter(|item| item.default.is_none())
            .map(|item| item.to_token_stream())
    };
    let item = || syn::parse_str::<syn::File>(text).map(|file| file.to_token_stream());
    method
        .or_else(|_| unset().map_or_else(item, Ok))
        .expect("text of an item")
}

// Short forms for the rows. A row with more than these say uses `..field("name", visibility)`.

/// From `first` to the end of the next `last`.
pub fn text(first: &'static str, last: &'static str) -> ItemText {
    ItemText {
        after: "",
        first,
        last,
    }
}

/// An item that is given in full.
pub fn whole(first: &'static str) -> ItemText {
    text(first, "")
}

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
        docstring: None,
        attributes: vec![],
        cfgs: vec![],
    }
}

pub fn variant(name: &'static str, fields: Vec<ExpectedFieldNode>) -> ExpectedVariantNode {
    ExpectedVariantNode {
        name,
        fields,
        discriminant: None,
        docstring: None,
        attributes: vec![],
        cfgs: vec![],
    }
}

/// No word stands in front of `fn`.
pub fn plain_header() -> ExpectedFnHeader {
    ExpectedFnHeader {
        is_const: false,
        is_async: false,
        is_unsafe: false,
        abi: Abi::Rust,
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
        lifetimes: vec![],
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
    ExpectedGenericParam::Const {
        name,
        default: None,
    }
}

/// `#[name(args)]`, one of rustc that leaves the item as it is
pub fn attribute(name: &str, args: &[&str]) -> Attribute {
    Attribute {
        name: name.to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        value: None,
        state: AttributeState::Inert,
    }
}
