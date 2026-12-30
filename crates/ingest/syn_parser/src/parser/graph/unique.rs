//! The check that every ID and every relation is in a graph once.

use std::collections::hash_map::Entry;

use fxhash::{FxHashMap, FxHashSet};
use itertools::Itertools;
use uuid::Uuid;

use super::{GraphAccess, GraphNode};
use crate::error::SynParserError;
use crate::parser::nodes::{
    AnyNodeId, AsAnyNodeId, AssocConstNode, AssocTypeNode, ItemSpan, MethodNode, TypeDefNode,
};
use crate::parser::types::{GenericParamKind, GenericParamNode};

/// One of two items with the same ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClashingItem {
    /// The name of the item. A field, variant or parameter follows the name of its item: `Item::part`.
    pub name: String,
    /// Where the item is.
    pub span: ItemSpan,
}

/// Something with an ID: an item, or a part of one.
struct Part<'a> {
    id: AnyNodeId,
    item: &'a str,
    names: [Option<&'a str>; 2],
    span: ItemSpan,
}

impl From<&Part<'_>> for ClashingItem {
    fn from(part: &Part<'_>) -> Self {
        let names = part.names.iter().flatten();
        let name = std::iter::once(&part.item).chain(names).join("::");
        let span = part.span;
        ClashingItem { name, span }
    }
}

/// Returns the first ID that two items share, or a relation that is there twice, as an error.
///
/// Two items with one ID would be one row in the database, so that one of them is lost.
pub(super) fn check_unique(graph: &impl GraphAccess) -> Result<(), SynParserError> {
    let mut seen: FxHashMap<Uuid, Part<'_>> = FxHashMap::default();
    for part in parts(graph) {
        match seen.entry(part.id.uuid()) {
            Entry::Vacant(free) => {
                free.insert(part);
            }
            Entry::Occupied(taken) => {
                return Err(SynParserError::SharedId {
                    id: part.id,
                    module: module_path(graph, part.id),
                    first: taken.get().into(),
                    second: (&part).into(),
                });
            }
        }
    }
    let mut relations = FxHashSet::default();
    match graph.relations().iter().find(|r| !relations.insert(**r)) {
        Some(repeated) => Err(SynParserError::RepeatedRelation(*repeated)),
        None => Ok(()),
    }
}

/// Whether no ID and no relation is there twice in all `files` together.
pub(super) fn are_unique(files: &[impl GraphAccess]) -> bool {
    let mut seen = FxHashSet::default();
    let mut relations = FxHashSet::default();
    files.iter().all(|file| {
        let mut ids = parts(file).into_iter().map(|part| part.id.uuid());
        ids.all(|id| seen.insert(id)) && file.relations().iter().all(|r| relations.insert(*r))
    })
}

/// The path of the module around `id`, for the message.
fn module_path(graph: &impl GraphAccess, id: AnyNodeId) -> String {
    let mut inner = id;
    loop {
        let outer = graph.relations().iter().find(|r| r.target() == inner);
        let Some(outer) = outer.map(|relation| relation.source()) else {
            return String::new();
        };
        if let Some(module) = graph.modules().iter().find(|m| m.id.as_any() == outer) {
            return module.path.join("::");
        }
        inner = outer;
    }
}

fn parts<'a>(graph: &'a impl GraphAccess) -> Vec<Part<'a>> {
    let mut parts = Vec::new();
    for function in graph.functions() {
        let place = (function.name.as_str(), function.span);
        whole(&mut parts, function.id.as_any(), place);
        generics(&mut parts, place, None, &function.generic_params);
    }
    for defined in graph.defined_types() {
        let (span, generic_params) = match defined {
            TypeDefNode::Struct(node) => (node.span, &node.generic_params),
            TypeDefNode::Enum(node) => (node.span, &node.generic_params),
            TypeDefNode::Union(node) => (node.span, &node.generic_params),
            TypeDefNode::TypeAlias(node) => (node.span, &node.generic_params),
        };
        let place = (defined.name(), span);
        whole(&mut parts, defined.any_id(), place);
        generics(&mut parts, place, None, generic_params);
        let mut add = |id, names| parts.push(part(id, place, names));
        match defined {
            TypeDefNode::Struct(node) => {
                for field in &node.fields {
                    add(field.id.as_any(), [field.name.as_deref(), None]);
                }
            }
            TypeDefNode::Union(node) => {
                for field in &node.fields {
                    add(field.id.as_any(), [field.name.as_deref(), None]);
                }
            }
            TypeDefNode::Enum(node) => {
                for variant in &node.variants {
                    let name = Some(variant.name.as_str());
                    add(variant.id.as_any(), [name, None]);
                    for field in &variant.fields {
                        add(field.id.as_any(), [name, field.name.as_deref()]);
                    }
                }
            }
            TypeDefNode::TypeAlias(_) => {}
        }
    }
    for node in graph.traits() {
        let place = (node.name.as_str(), node.span);
        whole(&mut parts, node.id.as_any(), place);
        generics(&mut parts, place, None, &node.generic_params);
        methods(&mut parts, node.name.as_str(), &node.methods);
        assoc_consts(&mut parts, node.name.as_str(), &node.assoc_consts);
        assoc_types(&mut parts, node.name.as_str(), &node.assoc_types);
    }
    for node in graph.impls() {
        let place = (node.name(), node.span);
        whole(&mut parts, node.id.as_any(), place);
        generics(&mut parts, place, None, &node.generic_params);
        methods(&mut parts, node.name(), &node.methods);
        assoc_consts(&mut parts, node.name(), &node.assoc_consts);
        assoc_types(&mut parts, node.name(), &node.assoc_types);
    }
    let modules = graph
        .modules()
        .iter()
        .map(|n| (n.any_id(), n.name(), n.span));
    let consts = graph
        .consts()
        .iter()
        .map(|n| (n.any_id(), n.name(), n.span));
    let statics = graph
        .statics()
        .iter()
        .map(|n| (n.any_id(), n.name(), n.span));
    let macros = graph
        .macros()
        .iter()
        .map(|n| (n.any_id(), n.name(), n.span));
    let imports = graph.use_statements().iter();
    let imports = imports.map(|n| (n.any_id(), n.name(), n.span));
    let others = modules.chain(consts).chain(statics).chain(macros);
    for (id, name, span) in others.chain(imports) {
        whole(&mut parts, id, (name, span));
    }
    parts
}

type Place<'a> = (&'a str, ItemSpan);

fn part<'a>(id: AnyNodeId, (item, span): Place<'a>, names: [Option<&'a str>; 2]) -> Part<'a> {
    Part {
        id,
        item,
        names,
        span,
    }
}

fn whole<'a>(parts: &mut Vec<Part<'a>>, id: AnyNodeId, place: Place<'a>) {
    parts.push(part(id, place, [None, None]));
}

fn methods<'a>(parts: &mut Vec<Part<'a>>, owner: &'a str, methods: &'a [MethodNode]) {
    for method in methods {
        let place = (owner, method.span);
        let name = Some(method.name.as_str());
        parts.push(part(method.id.as_any(), place, [name, None]));
        generics(parts, place, name, &method.generic_params);
    }
}

fn assoc_consts<'a>(parts: &mut Vec<Part<'a>>, owner: &'a str, nodes: &'a [AssocConstNode]) {
    for node in nodes {
        let name = Some(node.name.as_str());
        parts.push(part(node.id.as_any(), (owner, node.span), [name, None]));
    }
}

fn assoc_types<'a>(parts: &mut Vec<Part<'a>>, owner: &'a str, nodes: &'a [AssocTypeNode]) {
    for node in nodes {
        let place = (owner, node.span);
        let name = Some(node.name.as_str());
        parts.push(part(node.id.as_any(), place, [name, None]));
        generics(parts, place, name, &node.generic_params);
    }
}

fn generics<'a>(
    parts: &mut Vec<Part<'a>>,
    place: Place<'a>,
    method: Option<&'a str>,
    params: &'a [GenericParamNode],
) {
    for param in params {
        let name = match &param.kind {
            GenericParamKind::Type { name, .. }
            | GenericParamKind::Lifetime { name, .. }
            | GenericParamKind::Const { name, .. } => Some(name.as_str()),
        };
        let names = if method.is_some() {
            [method, name]
        } else {
            [name, None]
        };
        parts.push(part(param.id.as_any(), place, names));
    }
}
