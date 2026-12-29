//! What the macros of the node tables do. A failure is one message with every difference, and needs no log.

use std::path::{Path, PathBuf};

use ploke_common::fixtures_crates_dir;
use ploke_core::ItemKind;
use syn_parser::parser::expect::{Expect, Mismatch, SourceFile, mismatches};
use syn_parser::parser::graph::{GraphAccess, GraphNode};
use syn_parser::parser::nodes::{AssociatedItemNodeId, ModuleNodeId, PrimaryNodeId};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::{ParsedCodeGraph, nodes::MethodNode};

use super::parsed_fixtures::*;
use super::{AssocParanoidArgs, ParanoidArgs};

type Span = (usize, usize);
type Cast<N> = fn(&dyn GraphNode) -> Option<&N>;

/// A row, and how to get at the nodes that it can describe.
struct Row<'a, N: Expect> {
    want: &'a N::Want,
    cast: Cast<N>,
    span: fn(&N) -> Span,
}

/// The files of a fixture, parsed once.
pub fn parsed_fixture(name: &str) -> &'static [ParsedCodeGraph] {
    match name {
        "file_dir_detection" => &PARSED_FIXTURE_CRATE_DIR_DETECTION,
        "fixture_attributes" => &PARSED_FIXTURE_CRATE_ATTRIBUTES,
        "fixture_conflation" => &PARSED_FIXTURE_CRATE_CONFLATION,
        "fixture_generics" => &PARSED_FIXTURE_CRATE_GENERICS,
        "fixture_nodes" => &PARSED_FIXTURE_CRATE_NODES,
        "fixture_path_resolution" => &PARSED_FIXTURE_CRATE_PATH_RESOLUTION,
        "fixture_spp_edge_cases" => &PARSED_FIXTURE_CRATE_SPP_EDGE_CASES,
        "fixture_spp_edge_cases_no_cfg" => &PARSED_FIXTURE_CRATE_SPP_EDGE_CASES_NO_CFG,
        "fixture_type_resolution_v2" => &PARSED_FIXTURE_CRATE_TYPE_RESOLUTION,
        "fixture_types" => &PARSED_FIXTURE_CRATE_TYPES,
        _ => panic!("fixture `{name}` is not in tests/common/parsed_fixtures.rs"),
    }
}

/// A file of a fixture, with its text and what was parsed from it.
pub struct FixtureFile {
    /// From the root of the repository.
    path: PathBuf,
    pub graph: &'static ParsedCodeGraph,
    pub source: SourceFile,
}

impl FixtureFile {
    pub fn open(fixture: &str, file: &str) -> Self {
        let package = fixtures_crates_dir().join(fixture);
        let path = package.join(file);
        let graph = parsed_fixture(fixture)
            .iter()
            .find(|graph| graph.file_path == path)
            .unwrap_or_else(|| panic!("{} was not parsed", path.display()));
        let source = SourceFile::read(&package, &path, graph.crate_namespace);
        Self {
            path: Path::new("tests/fixture_crates").join(fixture).join(file),
            graph,
            source: source.unwrap_or_else(|error| panic!("{}: {error}", path.display())),
        }
    }

    /// The nodes of the kind of `N` with exactly the values in `want`, whatever their IDs.
    pub fn with_values<N: Expect + 'static>(
        &self,
        want: &N::Want,
        cast: Cast<N>,
    ) -> Vec<&'static N> {
        let nodes = all_nodes(self.graph).into_iter().filter_map(cast);
        nodes
            .filter(|node| mismatches(want, *node, &self.source).is_empty())
            .collect()
    }

    /// The message of a failed row.
    fn report(&self, title: &str, span: Span, found: &[Mismatch]) -> String {
        let (line, text) = self.source.line_at(span.0);
        let list: Vec<_> = found.iter().map(ToString::to_string).collect();
        let (path, list, count) = (self.path.display(), list.join("\n"), found.len());
        format!(
            "\n{path}:{line}  {title}\n{line:>4} | {text}\n{list}\nvalues that differ: {count}\n"
        )
    }

    /// The message for a row whose ID belongs to no node.
    fn no_node<N: Expect + GraphNode + 'static>(
        &self,
        title: &str,
        reason: &dyn std::fmt::Display,
        Row { want, cast, span }: Row<'_, N>,
    ) -> String {
        let same = self.with_values(want, cast).into_iter().map(|node| {
            let line = self.source.line_at(span(node).0).0;
            format!(
                "\n  same values, but another ID: line {line}, {}",
                node.any_id()
            )
        });
        let same: String = same.collect();
        let path = self.path.display();
        format!("\n{path}  {title}\n  no node has the ID made from this row: {reason}{same}\n")
    }
}

/// Every node that a table can describe.
fn all_nodes(graph: &ParsedCodeGraph) -> Vec<&dyn GraphNode> {
    fn nodes<N: GraphNode>(list: &[N]) -> impl Iterator<Item = &dyn GraphNode> {
        list.iter().map(|node| node as &dyn GraphNode)
    }
    let mut all: Vec<_> = nodes(graph.functions()).collect();
    all.extend(nodes(graph.defined_types()));
    all.extend(nodes(graph.traits()));
    all.extend(nodes(graph.impls()));
    all.extend(
        graph
            .traits()
            .iter()
            .flat_map(|node| node.associated_items()),
    );
    all.extend(
        graph
            .impls()
            .iter()
            .flat_map(|node| node.associated_items()),
    );
    all.extend(nodes(graph.modules()));
    all.extend(nodes(graph.consts()));
    all.extend(nodes(graph.statics()));
    all.extend(nodes(graph.macros()));
    all.extend(nodes(graph.use_statements()));
    all
}

/// Finds the node by the ID made from `args`, and compares it with its row and its place in the module tree.
pub fn check_item<N: Expect + GraphNode + 'static>(
    args: &ParanoidArgs<'static>,
    key: &str,
    want: &N::Want,
    cast: Cast<N>,
    span: fn(&N) -> Span,
) -> (&'static N, FixtureFile) {
    let file = FixtureFile::open(args.fixture, args.relative_file_path);
    let title = format!("{:?} {key}", args.item_kind);
    if let Err(error) = args.check_graph(file.graph) {
        panic!("{title}: {error}");
    }
    let row = Row { want, cast, span };
    let id = match args.generate_pid(parsed_fixture(args.fixture)) {
        Ok(info) => info.test_pid(),
        Err(error) => panic!("{}", file.no_node(&title, &error, row)),
    };
    let node = match file.graph.find_node_unique(id.into()) {
        Ok(node) => cast(node).unwrap_or_else(|| panic!("{title}: found a node of another kind")),
        Err(error) => {
            let parent = parent_module(args, file.graph).err();
            let parent = parent.map(|parent| format!("; {}: {}", parent.expected, parent.found));
            let reason = format!("{error}{}", parent.unwrap_or_default());
            panic!("{}", file.no_node(&title, &reason, row))
        }
    };
    let mut found = mismatches(want, node, &file.source);
    found.extend(wrong_container(args, file.graph, id, node));
    assert!(
        found.is_empty(),
        "{}",
        file.report(&title, span(node), &found)
    );
    (node, file)
}

fn parent_module(
    args: &ParanoidArgs<'_>,
    graph: &ParsedCodeGraph,
) -> Result<ModuleNodeId, Mismatch> {
    let path: Vec<_> = args.expected_path.iter().map(ToString::to_string).collect();
    let module = graph.find_module_by_path_checked(&path);
    module.map(|module| module.id).map_err(|error| Mismatch {
        path: "Contains".to_string(),
        expected: format!("the parent module `{}` in this file", path.join("::")),
        found: error.to_string(),
    })
}

/// Exactly one module contains an item, and it is the one that the row names. Only the module of a file has none: its
/// parent is in another file.
fn wrong_container(
    args: &ParanoidArgs<'_>,
    graph: &ParsedCodeGraph,
    id: PrimaryNodeId,
    node: &dyn GraphNode,
) -> Option<Mismatch> {
    let is_file = node
        .as_module()
        .is_some_and(|module| module.is_file_based());
    let expected = match (is_file, parent_module(args, graph)) {
        (true, _) => Vec::new(),
        (false, Ok(parent)) => vec![parent],
        (false, Err(missing)) => return Some(missing),
    };
    let relations = graph.relations().iter();
    let found = relations.filter_map(|relation| match relation {
        SyntacticRelation::Contains { source, target } if *target == id => Some(*source),
        _ => None,
    });
    let found: Vec<_> = found.collect();
    (found != expected).then(|| Mismatch {
        path: "Contains".to_string(),
        expected: format!("from exactly {expected:?}"),
        found: format!("from {found:?}"),
    })
}

/// The same for a method, whose owner is an impl or a trait.
pub fn check_method(
    args: &AssocParanoidArgs<'static>,
    key: &str,
    want: &<MethodNode as Expect>::Want,
    cast: Cast<MethodNode>,
) -> (&'static MethodNode, FixtureFile) {
    let file = FixtureFile::open(args.fixture, args.relative_file_path);
    let title = format!("{:?} {key}", ItemKind::Method);
    if let Err(error) = args.check_graph(file.graph) {
        panic!("{title}: {error}");
    }
    let row = Row {
        want,
        cast,
        span: |node| node.span,
    };
    let id = match args.generate_method_pid(parsed_fixture(args.fixture)) {
        Ok(info) => info.test_method_id(),
        Err(error) => panic!("{}", file.no_node(&title, &error, row)),
    };
    let node = match file.graph.find_node_unique(id.into()) {
        Ok(node) => cast(node).unwrap_or_else(|| panic!("{title}: found a node of another kind")),
        Err(error) => panic!("{}", file.no_node(&title, &error, row)),
    };
    let found = mismatches(want, node, &file.source);
    assert!(
        found.is_empty(),
        "{}",
        file.report(&title, node.span, &found)
    );

    if let Err(error) = args.assert_associated_item_relation(file.graph, id) {
        panic!("{title}: {error}");
    }
    let id = AssociatedItemNodeId::Method(id);
    let relations = file.graph.relations().iter();
    let owners = relations.filter(|relation| {
        matches!(relation,
            SyntacticRelation::ImplAssociatedItem { target, .. }
            | SyntacticRelation::TraitAssociatedItem { target, .. } if *target == id)
    });
    assert_eq!(
        owners.count(),
        1,
        "{title}: an impl or a trait owns a method once"
    );
    (node, file)
}

mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use syn_parser::parser::expect::{HashOf, Src};
    use syn_parser::parser::graph::GraphAccess;
    use syn_parser::parser::nodes::{ExpectedFieldNode, ExpectedStructNode, StructNode};
    use syn_parser::parser::types::VisibilityKind;

    use super::*;

    const ARGS: ParanoidArgs<'static> = ParanoidArgs {
        fixture: "fixture_nodes",
        relative_file_path: "src/structs.rs",
        ident: "TupleStruct",
        expected_path: &["crate", "structs"],
        expected_cfg: None,
        item_kind: ItemKind::Struct,
    };

    fn row() -> ExpectedStructNode {
        let field = ExpectedFieldNode {
            name: None,
            visibility: VisibilityKind::Public,
            attributes: vec![],
            cfgs: vec![],
        };
        ExpectedStructNode {
            name: "TupleStruct",
            span: Src::Whole("pub struct TupleStruct(pub i32, pub i32);"),
            visibility: VisibilityKind::Public,
            fields: vec![field.clone(), field],
            generic_params: vec![],
            where_predicates: vec![],
            attributes: vec![],
            docstring: None,
            tracking_hash: Some(HashOf::Source),
            cfgs: vec![],
        }
    }

    fn check(
        args: &ParanoidArgs<'static>,
        row: &ExpectedStructNode,
    ) -> (&'static StructNode, FixtureFile) {
        check_item(args, "row", row, |node| node.as_struct(), |node| node.span)
    }

    fn message(args: &ParanoidArgs<'static>, row: &ExpectedStructNode) -> String {
        let result = catch_unwind(AssertUnwindSafe(|| check(args, row).0));
        let message = result.expect_err("the check fails");
        *message.downcast::<String>().expect("a message")
    }

    #[test]
    fn a_failure_names_the_line_and_every_difference() {
        let mut row = row();
        row.docstring = Some("A pair.");
        row.fields[1].visibility = VisibilityKind::Inherited;
        row.fields.push(row.fields[0].clone());
        let expected = r#"
tests/fixture_crates/fixture_nodes/src/structs.rs:9  Struct row
   9 | pub struct TupleStruct(pub i32, pub i32);
  fields[1].visibility
    expected  Inherited
    found     Public
  fields[2]
    expected  ExpectedFieldNode { name: None, visibility: Public, attributes: [], cfgs: [] }
    found     nothing
  docstring
    expected  Some("A pair.")
    found     None
values that differ: 3
"#;
        assert_eq!(message(&ARGS, &row), expected);
    }

    #[test]
    fn a_missing_parent_module_is_a_failure() {
        let args = ParanoidArgs {
            expected_path: &["crate", "elsewhere"],
            ..ARGS
        };
        let message = message(&args, &row());
        assert!(message.contains("elsewhere"), "{message}");
        assert!(
            message.contains("same values, but another ID: line 9"),
            "{message}"
        );

        let missing = parent_module(
            &args,
            FixtureFile::open(ARGS.fixture, ARGS.relative_file_path).graph,
        );
        assert_eq!(missing.expect_err("not there").path, "Contains");
    }

    #[test]
    fn an_id_without_a_node_is_a_failure_that_lists_equal_nodes() {
        let args = ParanoidArgs {
            expected_cfg: Some(&["unix"]),
            ..ARGS
        };
        let message = message(&args, &row());
        assert!(
            message.contains("no node has the ID made from this row"),
            "{message}"
        );
        assert!(
            message.contains("same values, but another ID: line 9"),
            "{message}"
        );
    }

    #[test]
    fn exactly_one_module_contains_an_item() {
        let (node, file) = check(&ARGS, &row());
        let id = PrimaryNodeId::from(node.id);
        let found = |graph: &ParsedCodeGraph| wrong_container(&ARGS, graph, id, node);
        assert_eq!(found(file.graph), None);

        let is_container = |relation: &SyntacticRelation| matches!(relation, SyntacticRelation::Contains { target, .. } if *target == id);
        let relations = file.graph.relations();
        let container = *relations.iter().find(|one| is_container(one)).expect("one");
        let mut twice = file.graph.clone();
        twice.relations_mut().push(container);
        assert_eq!(found(&twice).expect("a difference").path, "Contains");
        let mut never = file.graph.clone();
        never.relations_mut().retain(|one| !is_container(one));
        assert_eq!(found(&never).expect("a difference").path, "Contains");
    }
}
