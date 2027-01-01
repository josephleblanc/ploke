use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::SynParserError;
use crate::parser::bodies::CodeBlock;

use crate::parser::{
    bodies::BodyOwnerId,
    code::Code,

    // Updated node types
    nodes::{
        AnyNodeId, Attribute, ConstNode, FieldNode, ForeignType, FunctionNode, GraphNode as _,
        ImplNode, ImportNode, ItemSpan, MacroCall, MacroNode, ModuleKind, ModuleNode, StaticNode,
        TraitNode, TypeDefNode, UnreadItem,
    },
    relations::SyntacticRelation, // Use new relation enum
    types::TypeNode,
};

use super::GraphAccess;

// Main structure representing the entire code graph
// Derive Send and Sync automatically since all component types implement them
#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct CodeGraph {
    // Functions defined in the code
    pub functions: Vec<FunctionNode>,
    // Types (structs, enums) defined in the code
    pub defined_types: Vec<TypeDefNode>,
    // All observed types, including nested and generic types
    pub type_graph: Vec<TypeNode>,
    // Implementation blocks
    pub impls: Vec<ImplNode>,
    // Public traits defined in the code
    pub traits: Vec<TraitNode>,
    // Relations between nodes
    pub relations: Vec<SyntacticRelation>, // Updated type
    // Modules defined in the code
    pub modules: Vec<ModuleNode>,
    // Constants defined in the code
    pub consts: Vec<ConstNode>, // Added
    // Static variables defined in the code
    pub statics: Vec<StaticNode>, // Added
    // Macros defined in the code
    pub macros: Vec<MacroNode>,
    pub use_statements: Vec<ImportNode>,
    /// Macro calls in the place of items. What they expand to is not in the graph.
    pub macro_calls: Vec<MacroCall>,
    /// Types in `extern` blocks, which are not in the graph either.
    pub foreign_types: Vec<ForeignType>,
    /// What stands in the place of an item and is not in the graph for another reason.
    pub unread_items: Vec<UnreadItem>,
    /// The code of functions, consts and statics. Worked out from their text, so it is not written out.
    #[serde(skip)]
    pub codes: Vec<Arc<Code>>,
    /// Of each code that was taken out of `codes` (`resolve::impls::take_codes`), the first words of its paths: what
    /// `resolve::impls::named::first_words` needs of it, so that a graph without its code names the same packages as one with it.
    #[serde(skip)]
    pub code_words: Vec<CodeWords>,
    /// The blocks in the code whose items are nodes, each after the one around it.
    pub code_blocks: Vec<CodeBlock>,
}

/// The first words of the paths in the code of `owner`, see [`CodeGraph::code_words`].
#[derive(Debug, Clone)]
pub struct CodeWords {
    pub owner: BodyOwnerId,
    pub words: Box<[String]>,
}

impl CodeGraph {
    /// Visits where each item is. An import is in two lists, and the span of a module may be there twice. The
    /// types of an `extern` block and unread items have no ID.
    pub fn try_for_each_span<E>(
        &mut self,
        mut visit: impl FnMut(Option<AnyNodeId>, &mut ItemSpan) -> Result<(), E>,
    ) -> Result<(), E> {
        macro_rules! visit {
            ($($nodes:expr),+) => {
                $(for node in $nodes.iter_mut() {
                    visit(Some(node.id.into()), &mut node.span)?;
                })+
            };
        }
        visit!(self.functions, self.consts, self.statics, self.macros);
        visit!(self.use_statements, self.macro_calls);
        for node in &mut self.defined_types {
            let id = node.any_id();
            let span = match node {
                TypeDefNode::Struct(node) => &mut node.span,
                TypeDefNode::Enum(node) => &mut node.span,
                TypeDefNode::TypeAlias(node) => &mut node.span,
                TypeDefNode::Union(node) => &mut node.span,
            };
            visit(Some(id), span)?;
        }
        visit!(self.impls, self.traits, self.modules);
        for node in &mut self.impls {
            visit!(node.methods, node.assoc_consts, node.assoc_types);
        }
        for node in &mut self.traits {
            visit!(node.methods, node.assoc_consts, node.assoc_types);
        }
        for node in &mut self.modules {
            match &mut node.module_def {
                ModuleKind::Inline { span, .. } => visit(Some(node.id.into()), span)?,
                ModuleKind::Declaration {
                    declaration_span, ..
                } => visit(Some(node.id.into()), declaration_span)?,
                ModuleKind::FileBased { .. } => {}
            }
            visit!(node.imports);
        }
        for node in &mut self.foreign_types {
            visit(None, &mut node.span)?;
        }
        for item in &mut self.unread_items {
            visit(None, &mut item.span)?;
        }
        Ok(())
    }

    /// Visits the attributes of each item and part of an item, without those of files. The second ID is that of the item,
    /// which can have derives. An import is in two lists.
    pub fn for_each_attributes(
        &mut self,
        mut visit: impl FnMut(AnyNodeId, AnyNodeId, &mut [Attribute]),
    ) {
        macro_rules! visit {
            ($($nodes:expr),+) => {
                $(for node in $nodes.iter_mut() {
                    visit(node.id.into(), node.id.into(), &mut node.attributes);
                })+
            };
        }
        visit!(self.functions, self.consts, self.statics, self.macros);
        visit!(self.use_statements, self.impls, self.traits, self.modules);
        for node in &mut self.defined_types {
            let item = node.any_id();
            let mut fields = |fields: &mut [FieldNode]| {
                for field in fields {
                    visit(field.id.into(), item, &mut field.attributes);
                }
            };
            let attributes = match node {
                TypeDefNode::Struct(node) => {
                    fields(&mut node.fields);
                    &mut node.attributes
                }
                TypeDefNode::Union(node) => {
                    fields(&mut node.fields);
                    &mut node.attributes
                }
                TypeDefNode::Enum(node) => {
                    for variant in &mut node.variants {
                        fields(&mut variant.fields);
                    }
                    for variant in &mut node.variants {
                        visit(variant.id.into(), item, &mut variant.attributes);
                    }
                    &mut node.attributes
                }
                TypeDefNode::TypeAlias(node) => &mut node.attributes,
            };
            visit(item, item, attributes);
        }
        for node in &mut self.impls {
            visit!(node.methods, node.assoc_consts, node.assoc_types);
        }
        for node in &mut self.traits {
            visit!(node.methods, node.assoc_consts, node.assoc_types);
        }
        for node in &mut self.modules {
            visit!(node.imports);
        }
    }
}

impl GraphAccess for CodeGraph {
    fn functions(&self) -> &[FunctionNode] {
        &self.functions
    }

    fn defined_types(&self) -> &[TypeDefNode] {
        &self.defined_types
    }

    fn type_graph(&self) -> &[TypeNode] {
        &self.type_graph
    }

    fn impls(&self) -> &[ImplNode] {
        &self.impls
    }

    fn traits(&self) -> &[TraitNode] {
        &self.traits
    }

    fn relations(&self) -> &[SyntacticRelation] {
        // Updated type
        &self.relations
    }

    fn modules(&self) -> &[ModuleNode] {
        &self.modules
    }

    // Removed values()
    fn consts(&self) -> &[ConstNode] {
        // Added
        &self.consts
    }

    fn statics(&self) -> &[StaticNode] {
        // Added
        &self.statics
    }

    fn macros(&self) -> &[MacroNode] {
        &self.macros
    }

    fn use_statements(&self) -> &[ImportNode] {
        &self.use_statements
    }

    // --- Mutable Accessors ---

    fn functions_mut(&mut self) -> &mut Vec<FunctionNode> {
        &mut self.functions
    }

    fn defined_types_mut(&mut self) -> &mut Vec<TypeDefNode> {
        &mut self.defined_types
    }

    fn type_graph_mut(&mut self) -> &mut Vec<TypeNode> {
        &mut self.type_graph
    }

    fn impls_mut(&mut self) -> &mut Vec<ImplNode> {
        &mut self.impls
    }

    fn traits_mut(&mut self) -> &mut Vec<TraitNode> {
        &mut self.traits
    }

    fn relations_mut(&mut self) -> &mut Vec<SyntacticRelation> {
        // Updated type
        &mut self.relations
    }

    fn modules_mut(&mut self) -> &mut Vec<ModuleNode> {
        &mut self.modules
    }

    // Removed values_mut()
    fn consts_mut(&mut self) -> &mut Vec<ConstNode> {
        // Added
        &mut self.consts
    }

    fn statics_mut(&mut self) -> &mut Vec<StaticNode> {
        // Added
        &mut self.statics
    }

    fn macros_mut(&mut self) -> &mut Vec<MacroNode> {
        &mut self.macros
    }

    fn use_statements_mut(&mut self) -> &mut Vec<ImportNode> {
        &mut self.use_statements
    }

    fn macro_calls(&self) -> &[MacroCall] {
        &self.macro_calls
    }

    fn foreign_types(&self) -> &[ForeignType] {
        &self.foreign_types
    }

    fn unread_items(&self) -> &[UnreadItem] {
        &self.unread_items
    }
}

impl CodeGraph {
    pub fn merge_new(mut graphs: Vec<Self>) -> Result<Self, Box<SynParserError>> {
        let mut new_graph = graphs.pop().ok_or(SynParserError::MergeRequiresInput)?;
        for graph in graphs {
            new_graph.append_all(graph);
        }

        Ok(new_graph)
    }

    // ANCHOR: code_graph_append_all
    pub(super) fn append_all(&mut self, other: Self) {
        // Without `..`, so that a new field cannot be forgotten here.
        let Self {
            functions,
            defined_types,
            type_graph,
            impls,
            traits,
            relations,
            modules,
            consts,
            statics,
            macros,
            use_statements,
            macro_calls,
            foreign_types,
            unread_items,
            codes,
            code_words,
            code_blocks,
        } = other;
        self.functions.extend(functions);
        self.defined_types.extend(defined_types);
        self.type_graph.extend(type_graph);
        self.impls.extend(impls);
        self.traits.extend(traits);
        self.relations.extend(relations);
        self.modules.extend(modules);
        self.consts.extend(consts);
        self.statics.extend(statics);
        self.macros.extend(macros);
        self.use_statements.extend(use_statements);
        self.macro_calls.extend(macro_calls);
        self.foreign_types.extend(foreign_types);
        self.unread_items.extend(unread_items);
        self.codes.extend(codes);
        self.code_words.extend(code_words);
        self.code_blocks.extend(code_blocks);
    }
    // ANCHOR_END: code_graph_append_all
}
