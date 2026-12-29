//! Nothing can be missing from the tables without a test that says so.
//!
//! The fixtures in [`complete_fixtures`] are listed whole: each of their items has a row, or a line in `MISSING` of its
//! table. Such a line is `{fixture}/{file} {path}`, with the conditions of the item and, where there are several of the
//! same name, a number. The other fixtures serve single cases, and their items need no row.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ploke_core::ItemKind;
use syn_parser::parser::graph::{CodeGraph, GraphAccess, GraphNode};
use syn_parser::parser::nodes::{AnyNodeId, ImplNode, ImportNode};
use syn_parser::parser::{ParsedCodeGraph, relations::SyntacticRelation};

use crate::fixtures::{FixtureFile, parsed_fixture};
use crate::table::{TableNode, all_nodes};
use crate::tables::table_of;
use crate::variants::ItemKinds;

/// The fixtures that the table of this kind covers whole.
pub fn complete_fixtures(kind: ItemKind) -> &'static [&'static str] {
    match kind {
        ItemKind::Module => &["file_dir_detection", "fixture_nodes", "fixture_types"],
        _ => &["fixture_nodes", "fixture_types"],
    }
}

/// An item of a fixture.
pub struct Item {
    pub kind: ItemKind,
    pub id: AnyNodeId,
    /// As in `MISSING`.
    pub name: String,
    /// The file from the root of the repository, and the line.
    pub place: String,
}

/// Every item of a fixture that a table can describe, file by file.
pub fn items(fixture: &str) -> Vec<Item> {
    let mut all = Vec::new();
    for graph in parsed_fixture(fixture) {
        let file = FixtureFile::of_graph(fixture, graph);
        let short = file.path.strip_prefix("tests/fixture_crates");
        let short = short.expect("a fixture").display();
        let mut nodes = all_nodes(graph);
        nodes.sort_by_key(|node| span(*node));
        let mut seen: BTreeMap<_, usize> = BTreeMap::new();
        for node in nodes {
            let kind = node.kind();
            let mut name = format!("{short} {}", path_of(node, &file));
            for condition in node.cfgs() {
                name += &format!(" #[cfg({condition})]");
            }
            let count = seen.entry((format!("{kind:?}"), name.clone())).or_default();
            *count += 1;
            if *count > 1 {
                name += &format!(" #{count}");
            }
            let line = file.source.line_at(span(node).0).0;
            all.push(Item {
                kind,
                id: node.any_id(),
                name,
                place: format!("{}:{line}", file.path.display()),
            });
        }
    }
    all
}

pub(crate) fn span(node: &dyn GraphNode) -> (usize, usize) {
    macro_rules! span_of {
        ($($cast:ident),+) => { None$(.or_else(|| node.$cast().map(TableNode::span)))+ };
    }
    let span = span_of!(
        as_function,
        as_method,
        as_assoc_const,
        as_assoc_type,
        as_struct,
        as_enum,
        as_union,
        as_type_alias,
        as_trait,
        as_impl,
        as_module,
        as_const,
        as_static,
        as_macro,
        as_import
    );
    span.unwrap_or_else(|| panic!("no span of {}", node.any_id()))
}

/// Where the item is and what it is called, such as `crate::impls::<impl SimpleTrait for i32>::trait_method`.
fn path_of(node: &dyn GraphNode, file: &FixtureFile) -> String {
    let own = match (node.as_impl(), node.as_import()) {
        (Some(node), _) => format!("<{}>", header(node, &file.source.text)),
        (_, Some(node)) => imported(node),
        _ => node.name().to_string(),
    };
    if let Some(module) = node.as_module() {
        return module.path.join("::");
    }
    let owner = file.graph.relations().iter().find(|relation| {
        use SyntacticRelation::*;
        let is_owner = matches!(
            relation,
            Contains { .. } | ImplAssociatedItem { .. } | TraitAssociatedItem { .. }
        );
        is_owner && relation.target() == node.any_id()
    });
    let owner = owner.unwrap_or_else(|| panic!("{own} in {} has no owner", file.path.display()));
    let owner = file.graph.find_node_unique(owner.source());
    format!("{}::{own}", path_of(owner.expect("the owner"), file))
}

/// What a row calls each node of a file: `fn five`, `mod inner`, `impl Trait for Type`, `use a::b as c`.
pub fn names(graph: &ParsedCodeGraph, text: &str) -> HashMap<AnyNodeId, String> {
    let nodes = all_nodes(graph).into_iter();
    nodes
        .map(|node| (node.any_id(), name_of(node, text)))
        .collect()
}

fn name_of(node: &dyn GraphNode, text: &str) -> String {
    let word = match node.kind() {
        ItemKind::Function | ItemKind::Method => "fn",
        ItemKind::Struct => "struct",
        ItemKind::Enum => "enum",
        ItemKind::Union => "union",
        ItemKind::TypeAlias | ItemKind::AssocType => "type",
        ItemKind::Trait => "trait",
        ItemKind::Module => "mod",
        ItemKind::Const | ItemKind::AssocConst => "const",
        ItemKind::Static => "static",
        ItemKind::Macro => "macro",
        ItemKind::Impl => return header(node.as_impl().expect("an impl"), text),
        ItemKind::Import | ItemKind::ExternCrate => {
            return imported(node.as_import().expect("an import"));
        }
        part @ (ItemKind::Field | ItemKind::Variant | ItemKind::GenericParam) => {
            unreachable!("a {part:?} is no node of `all_nodes`")
        }
    };
    format!("{word} {}", node.name())
}

/// `impl Trait for Type`, as it is written in the file with this text.
fn header(node: &ImplNode, text: &str) -> String {
    let text = &text[node.span.0..node.span.1];
    let is_start =
        |line: &&str| line.contains("impl") && !line.trim_start().starts_with(['#', '/']);
    let first = text.lines().find(is_start).expect("an impl says so");
    let start = first.as_ptr() as usize - text.as_ptr() as usize;
    let header = text[start..].split('{').next().expect("a first part");
    header.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `use a::b as c`, as it is written.
fn imported(node: &ImportNode) -> String {
    let word = match node.is_extern_crate() {
        true => "extern crate",
        false => "use",
    };
    let path = node.source_path.join("::");
    match &node.original_name {
        _ if node.is_glob => format!("{word} {path}::*"),
        Some(_) => format!("{word} {path} as {}", node.visible_name),
        None => format!("{word} {path}"),
    }
}

/// Every item of the fixture without a row, and everything that a table or `MISSING` says about it that is not so.
pub fn problems(fixture: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let items = items(fixture);
    for kind in ItemKinds::VALUES {
        let is_complete = complete_fixtures(*kind).contains(&fixture);
        let (Ok(table), true) = (table_of(*kind), is_complete) else {
            continue;
        };
        let own = items.iter().filter(|item| match item.kind {
            // They have one table.
            ItemKind::ExternCrate => *kind == ItemKind::Import,
            other => other == *kind,
        });
        let items: Vec<_> = own.collect();
        if *kind == ItemKind::ExternCrate {
            continue;
        }

        let mut with_row = BTreeSet::new();
        for row in table.entries() {
            if row.fixture != fixture {
                continue;
            }
            let title = row.title;
            match row.id {
                Err(error) => problems.push(format!("row without an item: {title}: {error}")),
                Ok(id) if !items.iter().any(|item| item.id == id) => {
                    problems.push(format!(
                        "row without an item: {title}: no item has the ID {id}"
                    ));
                }
                Ok(id) if !with_row.insert(id) => {
                    problems.push(format!("two rows for one item: {title}"));
                }
                Ok(_) => {}
            }
        }

        let mut missing = BTreeSet::new();
        for name in table.missing() {
            if name.split('/').next() != Some(fixture) {
                continue;
            }
            if !missing.insert(*name) {
                problems.push(format!("twice in MISSING: {kind:?} {name}"));
            }
            match items.iter().find(|item| item.name == *name) {
                None => problems.push(format!(
                    "in MISSING, but there is no such item: {kind:?} {name}"
                )),
                Some(item) if with_row.contains(&item.id) => {
                    problems.push(format!("in MISSING, but it has a row: {kind:?} {name}"));
                }
                Some(_) => {}
            }
        }

        let mut ids = BTreeSet::new();
        for Item {
            kind,
            id,
            name,
            place,
        } in items
        {
            if !ids.insert(id) {
                problems.push(format!("two items with one ID: {kind:?} {name}, {place}"));
            }
            if !with_row.contains(id) && !missing.contains(name.as_str()) {
                problems.push(format!("no row: {kind:?} {name}, {place}"));
            }
        }
    }
    problems.extend(without_table(fixture));
    problems
}

/// A macro call, a foreign type and an unread item are no nodes, so no table can hold them. A complete fixture has none.
fn without_table(fixture: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for ParsedCodeGraph {
        graph, file_path, ..
    } in parsed_fixture(fixture)
    {
        let CodeGraph {
            macro_calls,
            foreign_types,
            unread_items,
            ..
        } = graph;
        let calls = macro_calls
            .iter()
            .map(|call| ("macro call", call.path.join("::")));
        let types = foreign_types
            .iter()
            .map(|ty| ("foreign type", ty.name.clone()));
        let unread = unread_items
            .iter()
            .map(|item| ("unread item", item.text.clone()));
        problems.extend(
            calls.chain(types).chain(unread).map(|(what, name)| {
                format!("no table for a {what}: {name}, {}", file_path.display())
            }),
        );
    }
    problems
}

/// The lines of `MISSING` that name no complete fixture, so that [`problems`] never looks at them.
pub fn stray_lines() -> Vec<String> {
    let mut stray = Vec::new();
    for kind in ItemKinds::VALUES {
        let Ok(table) = table_of(*kind) else { continue };
        let lines = table.missing().iter().filter(|line| {
            let fixture = line.split('/').next().unwrap_or_default();
            !complete_fixtures(*kind).contains(&fixture)
        });
        stray.extend(lines.map(|line| format!("{kind:?} {line}")));
    }
    stray
}
