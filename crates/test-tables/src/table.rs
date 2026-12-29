//! A table has the expected values of nodes of one kind. A failure is one message with every difference, and needs no
//! log.

use std::fmt::{self, Debug};

use ploke_core::{ItemKind, NodeId};
use serde::{Serialize, de::DeserializeOwned};
use syn_parser::error::SynParserError;
use syn_parser::parser::expect::{Expect, Mismatch, Scope, all_mismatches, mismatches};
use syn_parser::parser::graph::{CodeGraph, GraphAccess, GraphNode};
use syn_parser::parser::nodes::*;
use syn_parser::parser::{ParsedCodeGraph, relations::SyntacticRelation};

use crate::assoc_args::AssocParanoidArgs;
use crate::corrupt::assert_each_is_reported;
use crate::fixtures::{FixtureFile, parsed_fixture};
use crate::{ParanoidArgs, init_log};

/// A node kind that has a table.
pub trait TableNode:
    Expect + GraphNode + PartialEq + Serialize + DeserializeOwned + 'static
{
    type Args: RowArgs;
    const KIND: ItemKind;
    fn cast(node: &dyn GraphNode) -> Option<&Self>;
    fn span(&self) -> (usize, usize);
}

macro_rules! table_nodes {
    ($args:ty: $($node:ident $kind:ident $cast:ident),+ $(,)?) => {$(
        impl TableNode for $node {
            type Args = $args;
            const KIND: ItemKind = ItemKind::$kind;

            fn cast(node: &dyn GraphNode) -> Option<&Self> {
                node.$cast()
            }

            fn span(&self) -> (usize, usize) {
                self.span
            }
        }
    )+};
}

table_nodes!(ParanoidArgs<'static>:
    FunctionNode Function as_function,
    StructNode Struct as_struct,
    EnumNode Enum as_enum,
    UnionNode Union as_union,
    TypeAliasNode TypeAlias as_type_alias,
    TraitNode Trait as_trait,
    ImplNode Impl as_impl,
    ModuleNode Module as_module,
    ConstNode Const as_const,
    StaticNode Static as_static,
    MacroNode Macro as_macro,
    ImportNode Import as_import,
);
table_nodes!(AssocParanoidArgs<'static>:
    MethodNode Method as_method,
    AssocConstNode AssocConst as_assoc_const,
    AssocTypeNode AssocType as_assoc_type,
);

/// Says which node a row is about.
pub trait RowArgs: Debug + Send + Sync {
    fn fixture(&self) -> &str;
    fn file(&self) -> FixtureFile;
    /// The ID of the node, made again from its parts.
    fn node_id(&self, kind: ItemKind) -> Result<AnyNodeId, SynParserError>;
    /// The module, impl or trait that the node belongs to.
    fn owner(&self, graph: &ParsedCodeGraph) -> Result<AnyNodeId, Mismatch>;
    /// What the IDs of the parts of `node` are made from.
    fn scope(&self, node: &dyn GraphNode) -> Scope;
}

fn scope(module: &[&str], node: &dyn GraphNode, cfgs: &[&str]) -> Scope {
    Scope {
        module: module.iter().map(ToString::to_string).collect(),
        // The parser only makes synthetic IDs.
        owner: NodeId::Synthetic(node.any_id().uuid()),
        cfgs: cfgs.iter().map(ToString::to_string).collect(),
    }
}

impl RowArgs for ParanoidArgs<'static> {
    fn fixture(&self) -> &str {
        self.fixture
    }

    fn file(&self) -> FixtureFile {
        FixtureFile::open(self.fixture, self.relative_file_path)
    }

    fn node_id(&self, _: ItemKind) -> Result<AnyNodeId, SynParserError> {
        let info = self.generate_pid(parsed_fixture(self.fixture))?;
        Ok(info.test_pid().into())
    }

    fn owner(&self, graph: &ParsedCodeGraph) -> Result<AnyNodeId, Mismatch> {
        let path: Vec<_> = self.expected_path.iter().map(ToString::to_string).collect();
        let module = graph.find_module_by_path_checked(&path);
        module
            .map(|module| module.id.into())
            .map_err(|error| Mismatch {
                path: "Contains".to_string(),
                expected: format!("the parent module `{}` in this file", path.join("::")),
                found: error.to_string(),
            })
    }

    fn scope(&self, node: &dyn GraphNode) -> Scope {
        let mut cfgs = self.expected_cfg.unwrap_or_default();
        if node.as_type_alias().is_some() {
            // Its own conditions come last. The parser does not use them for the IDs of its generic parameters.
            cfgs = &cfgs[..cfgs.len().saturating_sub(node.cfgs().len())];
        }
        scope(self.expected_path, node, cfgs)
    }
}

impl RowArgs for AssocParanoidArgs<'static> {
    fn fixture(&self) -> &str {
        self.fixture
    }

    fn file(&self) -> FixtureFile {
        FixtureFile::open(self.fixture, self.relative_file_path)
    }

    fn node_id(&self, kind: ItemKind) -> Result<AnyNodeId, SynParserError> {
        let id = self.generate_id(kind, parsed_fixture(self.fixture))?;
        Ok(id.into())
    }

    fn owner(&self, graph: &ParsedCodeGraph) -> Result<AnyNodeId, Mismatch> {
        self.find_owner(graph).map_err(|error| Mismatch {
            path: "owner".to_string(),
            expected: format!("{:?} in this file", self.owner),
            found: error.to_string(),
        })
    }

    fn scope(&self, node: &dyn GraphNode) -> Scope {
        // Its own conditions come last.
        let cfgs = self.expected_cfg.unwrap_or_default();
        let around = cfgs.len().saturating_sub(node.cfgs().len());
        scope(self.expected_path, node, &cfgs[..around])
    }
}

/// One expected node.
pub struct Row<N: TableNode> {
    /// The name of the row, for tests of a single one.
    pub key: &'static str,
    pub args: N::Args,
    pub want: N::Want,
    faults: Vec<KnownFault>,
}

/// A value that the parser gets wrong, while the row has the right one.
struct KnownFault {
    path: &'static str,
    /// The wrong value, as a report shows it.
    found: &'static str,
    reason: &'static str,
}

pub fn row<N: TableNode>(key: &'static str, args: N::Args, want: N::Want) -> Row<N> {
    Row {
        key,
        args,
        want,
        faults: Vec::new(),
    }
}

impl<N: TableNode> Row<N> {
    /// Accepts the wrong value `found` at `path`, and nothing else there. So the row fails when the parser is repaired,
    /// and then this line has to go.
    pub fn known_fault(
        mut self,
        path: &'static str,
        found: &'static str,
        reason: &'static str,
    ) -> Self {
        self.faults.push(KnownFault {
            path,
            found,
            reason,
        });
        self
    }

    /// Every difference of `node` from the row that is not a known fault, and every known fault that is not there.
    fn differences(&self, node: &N, file: &FixtureFile, scope: Scope) -> Vec<Mismatch> {
        let mut found = all_mismatches(&self.want, node, &file.source, scope);
        for fault in &self.faults {
            let is_fault = |one: &Mismatch| one.path == fault.path && one.found == fault.found;
            match found.iter().position(is_fault) {
                Some(index) => drop(found.remove(index)),
                // Another difference there, or around it.
                None if found.iter().any(|one| fault.path.starts_with(&one.path)) => {}
                None => found.push(Mismatch {
                    path: fault.path.to_string(),
                    expected: format!("the known fault {} ({})", fault.found, fault.reason),
                    found: "something else. If it is right now, remove `known_fault`".to_string(),
                }),
            }
        }
        found
    }

    fn title(&self) -> String {
        format!("{:?} {}", N::KIND, self.key)
    }

    /// Finds the node by the ID made from `args`, and compares it with the row and its place in the graph.
    pub fn check(&self) -> Result<(&'static N, FixtureFile), String> {
        let title = self.title();
        let file = self.args.file();
        let roots = file.graph.modules().iter().filter(|m| m.is_file_based());
        if roots.count() != 1 {
            return Err(format!("{title}: a file is one module"));
        }
        let id = match self.args.node_id(N::KIND) {
            Ok(id) => id,
            Err(error) => return Err(self.no_node(&file, &error)),
        };
        let node = match file.graph.find_node_unique(id) {
            Ok(node) => node,
            Err(error) => {
                let owner = self.args.owner(file.graph).err();
                let owner = owner.map(|owner| format!("; {}: {}", owner.expected, owner.found));
                let reason = format!("{error}{}", owner.unwrap_or_default());
                return Err(self.no_node(&file, &reason));
            }
        };
        let node = N::cast(node).ok_or_else(|| format!("{title}: found a node of another kind"))?;
        let mut found = self.differences(node, &file, self.args.scope(node));
        found.extend(wrong_owner(&self.args, file.graph, node));
        match found.as_slice() {
            [] => Ok((node, file)),
            found => Err(file.report(&title, node.span(), found)),
        }
    }

    /// The message for a row whose ID belongs to no node.
    fn no_node(&self, file: &FixtureFile, reason: &dyn fmt::Display) -> String {
        let same = file.with_values::<N>(&self.want).into_iter().map(|node| {
            let line = file.source.line_at(node.span().0).0;
            format!(
                "\n  same values, but another ID: line {line}, {}",
                node.any_id()
            )
        });
        let same: String = same.collect();
        let (path, title) = (file.path.display(), self.title());
        format!("\n{path}  {title}\n  no node has the ID made from this row: {reason}{same}\n")
    }
}

/// An item belongs to exactly one module, impl or trait, and it is the one that the row names. Only the module of a
/// file has none: its parent is in another file.
pub fn wrong_owner(
    args: &dyn RowArgs,
    graph: &ParsedCodeGraph,
    node: &dyn GraphNode,
) -> Option<Mismatch> {
    let is_file = node
        .as_module()
        .is_some_and(|module| module.is_file_based());
    let expected = match (is_file, args.owner(graph)) {
        (true, _) => Vec::new(),
        (false, Ok(owner)) => vec![owner],
        (false, Err(missing)) => return Some(missing),
    };
    let id = node.any_id();
    let owners = graph.relations().iter().filter(|relation| {
        use SyntacticRelation::*;
        let is_owner = matches!(
            relation,
            Contains { .. } | ImplAssociatedItem { .. } | TraitAssociatedItem { .. }
        );
        is_owner && relation.target() == id
    });
    let found: Vec<_> = owners.map(SyntacticRelation::source).collect();
    (found != expected).then(|| Mismatch {
        path: "Contains".to_string(),
        expected: format!("from exactly {expected:?}"),
        found: format!("from {found:?}"),
    })
}

impl FixtureFile {
    /// The nodes of the kind of `N` with exactly the values in `want`, whatever their IDs.
    pub fn with_values<N: TableNode>(&self, want: &N::Want) -> Vec<&'static N> {
        let nodes = all_nodes(self.graph).into_iter().filter_map(N::cast);
        nodes
            .filter(|node| mismatches(want, *node, &self.source).is_empty())
            .collect()
    }

    /// The message of a failed row.
    fn report(&self, title: &str, span: (usize, usize), found: &[Mismatch]) -> String {
        let (line, text) = self.source.line_at(span.0);
        let list: Vec<_> = found.iter().map(ToString::to_string).collect();
        let (path, list, count) = (self.path.display(), list.join("\n"), found.len());
        format!(
            "\n{path}:{line}  {title}\n{line:>4} | {text}\n{list}\nvalues that differ: {count}\n"
        )
    }
}

/// Every node that a table can describe.
pub fn all_nodes(graph: &ParsedCodeGraph) -> Vec<&dyn GraphNode> {
    fn nodes<N: GraphNode>(list: &[N]) -> impl Iterator<Item = &dyn GraphNode> {
        list.iter().map(|node| node as &dyn GraphNode)
    }
    // Without `..`, so that a new list of nodes cannot be forgotten here. What is `_` has no ID, and so no table.
    let CodeGraph {
        functions,
        defined_types,
        type_graph: _,
        impls,
        traits,
        relations: _,
        modules,
        consts,
        statics,
        macros,
        use_statements,
        macro_calls: _,
        foreign_types: _,
        unread_items: _,
    } = &graph.graph;
    let mut all: Vec<_> = nodes(functions).collect();
    all.extend(nodes(defined_types));
    all.extend(nodes(traits));
    all.extend(nodes(impls));
    all.extend(traits.iter().flat_map(|node| node.associated_items()));
    all.extend(impls.iter().flat_map(|node| node.associated_items()));
    all.extend(nodes(modules));
    all.extend(nodes(consts));
    all.extend(nodes(statics));
    all.extend(nodes(macros));
    all.extend(nodes(use_statements));
    all
}

pub struct Table<N: TableNode> {
    pub rows: Vec<Row<N>>,
    /// See [`crate::ledger`].
    missing: &'static [&'static str],
}

impl<N: TableNode> Table<N> {
    pub fn new(missing: &'static [&'static str], rows: Vec<Row<N>>) -> Self {
        for (index, row) in rows.iter().enumerate() {
            let is_new = rows[..index].iter().all(|other| other.key != row.key);
            assert!(is_new, "two rows have the key {}", row.key);
        }
        Self { rows, missing }
    }

    pub fn row(&self, key: &str) -> &Row<N> {
        let row = self.rows.iter().find(|row| row.key == key);
        row.unwrap_or_else(|| panic!("no row has the key {key}"))
    }

    /// The test of one row. Returns the node and its file, for tests that look further.
    pub fn check(&self, key: &str) -> (&'static N, FixtureFile) {
        init_log();
        self.row(key)
            .check()
            .unwrap_or_else(|error| panic!("{error}"))
    }

    /// Changes every value of every node with a row in turn. The row has to report exactly that one. For a table whose
    /// nodes have no `#[expected(todo = ..)]`.
    pub fn assert_changes_are_reported(&self) {
        let rows = self.rows.iter();
        let rows = rows.map(|row| (row, self.check(row.key)));
        let rows: Vec<_> = rows.map(|(row, (node, file))| (row, node, file)).collect();
        assert!(!rows.is_empty(), "the table is empty");
        let examples: Vec<_> = rows.iter().map(|(_, node, _)| *node).collect();
        for (row, node, file) in &rows {
            let scope = row.args.scope(*node);
            let check = |changed: &N| row.differences(changed, file, scope.clone());
            let count = assert_each_is_reported(*node, check, &examples);
            println!("{}: {count} changes", row.key);
        }
    }
}

/// A row, without the type of its node.
pub struct Entry {
    pub title: String,
    pub fixture: String,
    /// The error says why no ID could be made.
    pub id: Result<AnyNodeId, String>,
}

/// A table, whatever the type of its nodes.
pub trait AnyTable: Sync {
    fn entries(&self) -> Vec<Entry>;
    fn missing(&self) -> &'static [&'static str];
    /// The message of each row that is not as expected.
    fn failures(&self) -> Vec<String>;
}

impl<N: TableNode> AnyTable for Table<N>
where
    Self: Sync,
{
    fn entries(&self) -> Vec<Entry> {
        let entries = self.rows.iter().map(|row| Entry {
            title: row.title(),
            fixture: row.args.fixture().to_string(),
            id: row.args.node_id(N::KIND).map_err(|error| error.to_string()),
        });
        entries.collect()
    }

    fn missing(&self) -> &'static [&'static str] {
        self.missing
    }

    fn failures(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|row| row.check().err())
            .collect()
    }
}
