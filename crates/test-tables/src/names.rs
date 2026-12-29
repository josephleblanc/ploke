//! What a failure calls an ID: the item or part, with its file and line.

use std::collections::HashMap;

use ploke_core::IdTrait;
use syn_parser::parser::graph::{GraphAccess, GraphNode};
use syn_parser::parser::nodes::{AnyNodeId, AsAnyNodeId, FieldNode, TypeDefNode};
use uuid::Uuid;

use crate::fixtures::FixtureFile;
use crate::ledger::span;
use crate::table::all_nodes;

/// The items of one or more files, their fields and variants, and the types in them.
#[derive(Default)]
pub struct Names(HashMap<Uuid, String>);

impl Names {
    pub fn of_file(file: &FixtureFile) -> Self {
        let mut names = Self::default();
        names.add_file(file);
        names
    }

    pub fn add_file(&mut self, file: &FixtureFile) {
        let path = file.path.display();
        for node in all_nodes(file.graph) {
            let name = &file.source.names[&node.any_id()];
            let line = file.source.line_at(span(node).0).0;
            let name = format!("{name} ({path}:{line})");
            self.0.insert(node.any_id().uuid(), name);
        }
        for node in file.graph.defined_types() {
            let item = self.of(node.any_id());
            match node {
                TypeDefNode::Struct(node) => self.add_fields(&node.fields, &item),
                TypeDefNode::Union(node) => self.add_fields(&node.fields, &item),
                TypeDefNode::Enum(node) => {
                    for variant in &node.variants {
                        let name = format!("variant {} of {item}", variant.name);
                        self.add_fields(&variant.fields, &name);
                        self.0.insert(variant.id.as_any().uuid(), name);
                    }
                }
                TypeDefNode::TypeAlias(_) => {}
            }
        }
        for node in file.graph.type_graph() {
            let name = format!("a type ({path})");
            self.0.insert(node.id().uuid(), name);
        }
    }

    fn add_fields(&mut self, fields: &[FieldNode], owner: &str) {
        for (index, field) in fields.iter().enumerate() {
            let name = field.name.clone().unwrap_or_else(|| index.to_string());
            let name = format!("field {name} of {owner}");
            self.0.insert(field.id.as_any().uuid(), name);
        }
    }

    pub fn of(&self, id: AnyNodeId) -> String {
        let name = self.get(id.uuid());
        name.map_or_else(|| format!("{id}, which is in no file"), str::to_string)
    }

    pub fn get(&self, id: Uuid) -> Option<&str> {
        self.0.get(&id).map(String::as_str)
    }
}
