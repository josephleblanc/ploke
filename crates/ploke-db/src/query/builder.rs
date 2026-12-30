//! Query builder implementation
#![allow(dead_code)]

use itertools::Itertools;
use ploke_error::Error;
use ploke_transform::schema::edges::SyntacticRelationSchema;

use ploke_transform::schema::assoc_nodes::{
    AssocConstNodeSchema, AssocTypeNodeSchema, MethodNodeSchema,
};
use ploke_transform::schema::primary_nodes::{
    ConstNodeSchema, EnumNodeSchema, FunctionNodeSchema, ImplNodeSchema, ImportNodeSchema,
    MacroNodeSchema, ModuleNodeSchema, StaticNodeSchema, StructNodeSchema, TraitNodeSchema,
    TypeAliasNodeSchema, UnionNodeSchema,
};
use ploke_transform::schema::secondary_nodes::{
    AttributeNodeSchema, FieldNodeSchema, GenericConstNodeSchema, GenericLifetimeNodeSchema,
    GenericTypeNodeSchema, ParamNodeSchema, VariantNodeSchema,
};
use ploke_transform::schema::types::{
    ArrayTypeSchema, FunctionTypeSchema, ImplTraitTypeSchema, InferredTypeSchema, MacroTypeSchema,
    NamedTypeSchema, NeverTypeSchema, ParenTypeSchema, RawPointerTypeSchema, ReferenceTypeSchema,
    SliceTypeSchema, TraitObjectTypeSchema, TupleTypeSchema,
};
use serde::{Deserialize, Serialize};
use tracing;
use uuid::Uuid;

use crate::{DbError, QueryResult};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const LOG_TARGET_QUERY_BUILDER: &str = "query_builder";

fn compilation_unit_membership_clause(node_type: Option<NodeType>, cu_id: Uuid) -> String {
    match node_type {
        Some(NodeType::SyntaxEdge) => {
            // Join to `*syntax_edge { source_id, target_id, relation_kind, ... }` by matching
            // the edge identity tuple. Do not use `@ 'NOW'` on join fields.
            format!(
                "*compilation_unit_enabled_edge {{ cu_id: '{}', source_id, target_id, relation_kind }}",
                cu_id
            )
        }
        _ => {
            // Join to `*struct { id, ... }` / other primary relations via `node_id: id` (same
            // logic variable as the row's `id`). Do not use `@ 'NOW'` on `node_id`.
            format!(
                "*compilation_unit_enabled_node {{ cu_id: '{}', node_id: id }}",
                cu_id
            )
        }
    }
}

/// Main query builder struct
#[derive(Debug, Clone)]
pub struct QueryBuilder {
    pub selected_node: Option<NodeType>,
    pub lhs: HashSet<&'static str>,
    pub custom_lhs: Vec<String>,
    pub rhs_rels: HashMap<RhsRelation, Vec<FieldValue>>,
    filters: Vec<String>,
    limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FieldValue {
    pub field: &'static str,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RhsRelation {
    pub node_type: NodeType,
    pub node_type_index: i8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeType {
    Function,
    Struct,
    Enum,
    Trait,
    Module,
    Const,
    Impl,
    Import,
    Macro,
    Static,
    TypeAlias,
    Union,
    Method,
    AssocConst,
    AssocType,
    Param,
    Variant,
    Field,
    Attribute,
    GenericType,
    GenericLifetime,
    GenericConst,
    NamedType,
    ReferenceType,
    SliceType,
    ArrayType,
    TupleType,
    FunctionType,
    NeverType,
    InferredType,
    RawPointerType,
    TraitObjectType,
    ImplTraitType,
    ParenType,
    MacroType,
    SyntaxEdge,
}

impl NodeType {
    pub fn all_variants() -> [Self; 36] {
        use NodeType::*;
        [
            Function,
            Struct,
            Enum,
            Trait,
            Module,
            Const,
            Impl,
            Import,
            Macro,
            Static,
            TypeAlias,
            Union,
            Method,
            AssocConst,
            AssocType,
            Param,
            Variant,
            Field,
            Attribute,
            GenericType,
            GenericLifetime,
            GenericConst,
            NamedType,
            ReferenceType,
            SliceType,
            ArrayType,
            TupleType,
            FunctionType,
            NeverType,
            InferredType,
            RawPointerType,
            TraitObjectType,
            ImplTraitType,
            ParenType,
            MacroType,
            SyntaxEdge,
        ]
    }

    pub fn primary_nodes() -> [Self; 10] {
        use NodeType::*;
        [
            Function, Const, Enum,
            // NOTE: leaving import and impl out, we don't generate a tracking hash for these for some
            // reason?
            // Import,
            // Impl,
            Macro, Module, Static, Struct, Trait, TypeAlias, Union,
        ]
    }
    pub fn is_primary(type_name: &str) -> bool {
        Self::primary_nodes()
            .iter()
            .any(|pn| pn.relation_str() == type_name)
    }

    pub fn primary_and_assoc_nodes() -> [Self; 13] {
        use NodeType::*;
        [
            Function, Const, Enum,
            // NOTE: leaving import and impl out, we don't generate a tracking hash for these for some
            // reason?
            // Import,
            // Impl,
            Macro, Module, Static, Struct, Trait, TypeAlias, Union, Method, AssocConst, AssocType,
        ]
    }

    /// Whether the item is in an impl or a trait, which is then its `owner_id`.
    pub fn is_assoc(self) -> bool {
        matches!(self, Self::Method | Self::AssocConst | Self::AssocType)
    }

    /// The column with the ID of what is right around the item: its impl or trait, or its module.
    pub(crate) fn outer_column(self) -> &'static str {
        if self.is_assoc() {
            "owner_id"
        } else {
            "module_id"
        }
    }

    pub fn is_primary_or_assoc(type_name: &str) -> bool {
        Self::primary_and_assoc_nodes()
            .iter()
            .any(|pn| pn.relation_str() == type_name)
    }

    pub fn embeddable_nodes() -> String {
        let star: &'static str = " *";
        let left: &'static str = " {";
        let right: &'static str = " }";
        let rhs = NodeType::primary_and_assoc_nodes()
            .iter()
            .map(|n| {
                [star]
                    .iter()
                    .chain(&[n.relation_str()])
                    .chain(&[left])
                    .chain(n.fields())
                    .chain(&[right])
                    .join("")
            })
            .join(" or ");
        rhs
    }

    pub const LEGACY_EMBEDDABLE_NODE_FIELDS: [&'static str; 5] =
        ["id", "name", "tracking_hash", "span", "embedding"];

    pub const EMBEDDABLE_NODE_FIELDS: [&'static str; 4] = ["id", "name", "tracking_hash", "span"];

    pub fn embeddable_nodes_now() -> String {
        NodeType::primary_and_assoc_nodes()
            .iter()
            .map(|kind| kind.embeddable_rows("id, name, tracking_hash, span"))
            .join(" or ")
    }

    /// The current rows that can be found by their text: with a vector, and in the keyword index.
    ///
    /// The method of a built-in derive cannot: its text is the same for every type, and the item has the
    /// `#[derive(..)]`. It is a method without a body that no trait declares.
    pub(crate) fn embeddable_rows(self, columns: &str) -> String {
        let table = self.relation_str();
        match self {
            NodeType::Method => format!(
                "((*{table} {{ {columns}, body @ 'NOW' }}, body != null) or \
                 (*{table} {{ {columns}, body, owner_id @ 'NOW' }}, body == null, \
                 *trait {{ id: owner_id @ 'NOW' }}))"
            ),
            _ => format!("*{table} {{ {columns} @ 'NOW' }}"),
        }
    }

    /// Like [`Self::embeddable_rows`] without the modules of files, and `module` is the one that the item is in.
    pub(crate) fn embeddable_in_module(self, columns: &str) -> String {
        let table = self.relation_str();
        let owner = |table: &str| format!("*{table} {{ id: owner_id, module_id: module @ 'NOW' }}");
        let (in_impl, in_trait) = (owner("impl"), owner("trait"));
        match self {
            NodeType::Method => format!(
                "*{table} {{ {columns}, owner_id, body @ 'NOW' }}, \
                 ((body != null, {in_impl}) or {in_trait})"
            ),
            _ if self.is_assoc() => {
                format!("*{table} {{ {columns}, owner_id @ 'NOW' }}, ({in_impl} or {in_trait})")
            }
            _ => format!("*{table} {{ {columns}, module_id: module @ 'NOW' }}, module != null"),
        }
    }
}

lazy_static::lazy_static! {
    pub static ref EMBEDDABLE_NODES: String = {
        NodeType::embeddable_nodes()
    };
    pub static ref EMBEDDABLE_NODES_NOW: String = {
        NodeType::embeddable_nodes_now()
    };
}

impl QueryBuilder {
    /// Create a new query builder
    pub fn new() -> Self {
        Self {
            selected_node: None,
            lhs: HashSet::new(),
            rhs_rels: HashMap::new(),
            filters: Vec::new(),
            limit: None,
            custom_lhs: Vec::new(),
        }
    }

    /// Select functions to query
    pub fn functions(mut self) -> Self {
        self.selected_node = Some(NodeType::Function);
        self
    }

    /// Select structs to query
    pub fn structs(mut self) -> Self {
        self.selected_node = Some(NodeType::Struct);
        self
    }

    /// Select syntax edges to query
    pub fn syntax_edges(mut self) -> Self {
        self.selected_node = Some(NodeType::SyntaxEdge);
        self
    }

    /// Filter by name (exact match)
    pub fn with_name(mut self, name: &str) -> Self {
        self.filters.push(format!("name = '{}'", name));
        self
    }

    /// Restrict results to nodes enabled for this compilation unit (joins `compilation_unit_enabled_node`).
    ///
    /// Intended for datalog queries where the selected node’s `id` matches `node_id` in the
    /// membership row (same logic variable name `id`).
    pub fn filter_by_compilation_unit(mut self, cu_id: Uuid) -> Self {
        self.filters.push(compilation_unit_membership_clause(
            self.selected_node,
            cu_id,
        ));
        self
    }

    /// Restrict results to nodes enabled for **any** of the given compilation units (OR of
    /// `compilation_unit_enabled_node` rows; same `id` / `node_id` binding as
    /// [`Self::filter_by_compilation_unit`]).
    ///
    /// When `cu_ids` is empty, no filter is added.
    pub fn filter_by_compilation_units(mut self, cu_ids: &[Uuid]) -> Self {
        match cu_ids.len() {
            0 => {}
            1 => {
                self.filters.push(compilation_unit_membership_clause(
                    self.selected_node,
                    cu_ids[0],
                ));
            }
            _ => {
                let inner = cu_ids
                    .iter()
                    .map(|id| compilation_unit_membership_clause(self.selected_node, *id))
                    .collect::<Vec<_>>()
                    .join(" or ");
                self.filters.push(format!("({inner})"));
            }
        }
        self
    }

    /// Datalog filter fragments appended by [`Self::with_name`], CU filters, etc.
    pub fn filters(&self) -> &[String] {
        &self.filters
    }

    /// Set maximum number of results
    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Add a field value to the lhs (left hand side) of a cozo query for a node, depending on the
    /// currently selected node type in `self.selected_node`.
    /// ```rust
    /// use ploke_db::QueryBuilder;
    /// use ploke_transform::schema::primary_nodes::FunctionNodeSchema;
    /// use cozo::{Db, MemStorage};
    ///
    /// let db = Db::new(MemStorage::default()).expect("Failed to create database");
    /// db.initialize().expect("Failed to initialize database");
    ///
    /// let schema = &FunctionNodeSchema::SCHEMA;
    /// let name_field = schema.name();
    ///
    /// let builder = QueryBuilder::new()
    ///     .structs()
    ///     .add_lhs(name_field);
    ///
    /// assert!(builder.has_field(name_field));
    /// assert!(!builder.has_field("random_name"));
    /// ```
    pub fn add_lhs(mut self, field: &'static str) -> Self {
        if let Some(node_ty) = self.selected_node {
            if node_ty.fields().contains(&field) {
                self.lhs.insert(field);
            } else {
                tracing::warn!(target: LOG_TARGET_QUERY_BUILDER,
                    "Cannot add field {} to {:?}", field, node_ty
                );
            }
        } else {
            tracing::warn!(target: LOG_TARGET_QUERY_BUILDER,
                "Calling add_lhs on None: {}", field
            );
        }
        self
    }

    pub fn insert_lhs_field(&mut self, field: &'static str) {
        if let Some(node_ty) = self.selected_node {
            if node_ty.fields().contains(&field) {
                self.lhs.insert(field);
            } else {
                tracing::warn!(target: LOG_TARGET_QUERY_BUILDER,
                    "Cannot add field {} to {:?}", field, node_ty
                );
            }
        } else {
            tracing::warn!(target: LOG_TARGET_QUERY_BUILDER,
                "Calling add_lhs on None: {}", field
            );
        }
    }

    /// Represents a custom binding in the datalog query, e.g.
    /// ```datalog
    /// ?[
    ///     id,
    ///     name,
    ///     custom_binding
    /// ] := *function {
    ///     id,
    ///     name,
    ///     body: custom_binding
    /// }
    /// ```
    pub fn insert_lhs_custom(&mut self, custom_field: String) {
        if self.selected_node.is_none() {
            self.custom_lhs.push(custom_field);
        } else {
            tracing::warn!(target: LOG_TARGET_QUERY_BUILDER,
                "Calling insert_lhs_custom on Some, when it should only ever be called when the builder's selected_node is None: {}", custom_field
            );
        }
    }

    pub fn lhs_to_query_string(&self) -> String {
        format!("?[\n\t{}\n]", self.lhs.iter().join(",\n\t"))
    }

    pub fn rhs_to_query_string(&self) -> String {
        let mut rhs_string = String::new();
        for (rhs_rel, field_vals) in self.rhs_rels.iter() {
            // push start of relation, e.g. `*function {`
            rhs_string.push('*');
            rhs_string.push_str(rhs_rel.node_type.relation_str());
            rhs_string.push_str(" {\n");

            // process fields, e.g. `name: "func_name", id: first_id, body`
            for field_val in field_vals {
                rhs_string.push('\t');
                rhs_string.push_str(field_val.field);
                if !field_val.value.is_empty() {
                    rhs_string.push(':');
                    rhs_string.push(' ');
                    rhs_string.push_str(&field_val.value);
                }
                rhs_string.push(',');
                rhs_string.push('\n');
            }

            // end the fields section of the rhs
            rhs_string.push('}');
            rhs_string.push(',');
            rhs_string.push('\n');
        }

        rhs_string
    }

    pub fn has_field(&self, field: &'static str) -> bool {
        self.lhs.contains(field)
    }

    /// Infallible insertion of new rhs to `rhs_rels`.
    ///
    /// Checks if the node type is already reprsented in the rhs, and if so will find the highest
    /// node_type_index and increment the count to give an accurate index of the newly added rhs.
    ///
    /// For example, if there is already a `*struct { .. }` in the query's rhs, that first
    /// occurrance of the `struct` relation will be stored in the `rhs_rel` field with the key,
    /// `(NodeType::Struct, 0)`, where `0` is the number of `NodeType::Struct` in the rhs_rels
    /// `HashMap`. When we want to add a second `*struct { .. }` to the rhs, it will be stored with
    /// the key `(NodeType::Struct, 1)`, and each entry will have their own distinct set of
    /// included fields for the rhs.
    ///
    /// Keeping the set of fields tracked for each rhs item separately allows us to have queries
    /// like:
    /// ```datalog
    /// ?[name] :=
    ///     *module { id: first_id, name },
    ///     *module { id: second_id },
    ///     *syntax_edge {
    ///         source_id: first_id,
    ///         target_id: second_id,
    ///         relation_kind: "Contains"
    ///     }
    /// ```
    pub fn insert_rhs_rel(&mut self, node_type: NodeType) {
        let node_type_index = self
            .rhs_rels
            .keys()
            .max_by_key(|rhs| rhs.node_type_index)
            .map(|rhs| rhs.node_type_index + 1)
            .unwrap_or(0);
        let new_rhs = RhsRelation {
            node_type,
            node_type_index,
        };

        self.rhs_rels.insert(new_rhs, Vec::new());
    }

    // /// Execute the constructed query
    // pub fn execute(self) -> Result<QueryResult, Error> {
    //     let relation = match self.selected_node {
    //         Some(NodeType::Function) => FunctionNodeSchema::SCHEMA.relation,
    //         Some(NodeType::Struct) => StructNodeSchema::SCHEMA.relation,
    //         None => {
    //             return Err(Error::from(DbError::QueryConstruction(
    //                 "No node type selected".into(),
    //             )))
    //         }
    //         _ => {
    //             return Err(Error::from(DbError::QueryConstruction(
    //                 "Warning! Node type not yet supported".into(),
    //             )))
    //         }
    //     };
    //
    //     let mut query = match relation {
    //         "functions" => format!(
    //             "?[id, name, visibility, return_type_id, docstring, body] := *{}[id, name, visibility, return_type_id, docstring, body]",
    //             relation
    //         ),
    //         "structs" => format!(
    //             "?[id, name, visibility, docstring] := *{}[id, name, visibility, docstring]",
    //             relation
    //         ),
    //         _ => return Err(Error::from(DbError::QueryConstruction(format!("Unsupported relation: {}", relation)))),
    //     };
    //
    //     if !self.filters.is_empty() {
    //         query.push_str(", ");
    //         query.push_str(&self.filters.join(", "));
    //     }
    //
    //     if let Some(limit) = self.limit {
    //         query.push_str(&format!(" :limit {}", limit));
    //     }
    //
    //     self.db
    //         .run_script(&query, BTreeMap::new(), cozo::ScriptMutability::Immutable)
    //         .map(QueryResult::from)
    //         .map_err(|e| DbError::Cozo(e.to_string()))
    //         .map_err(Error::from)
    // }
}

impl Default for QueryBuilder {
    fn default() -> Self {
        Self::new()
    }
}

macro_rules! define_static_fields {
    (
        $(($name:ident, $schema:ty, $node_type:ident)),+
    ) => {
        lazy_static::lazy_static! {
            $(
                static ref $name: String = format!("*{} {{ {} }}", <$schema>::SCHEMA.relation, <$schema>::SCHEMA_FIELDS.join(",\n\t "));
            )+
        }
        impl NodeType {
            pub fn to_base_query(self) -> &'static str{
                match self {
                    $(
                        NodeType::$node_type => &$name
                    ),+
                }
            }
            pub fn fields(self) -> &'static [&'static str] {
                match self {
                    $(
                        NodeType::$node_type => <$schema>::SCHEMA_FIELDS
                    ),+
                }
            }
            pub fn relation_str(self) -> &'static str {
                match self {
                    $(
                        NodeType::$node_type => <$schema>::SCHEMA.relation
                    ),+
                }
            }
            pub fn keys(self) -> impl Iterator<Item = &'static str > {
                let keys: Vec<_> = match self {
                    $(
                        NodeType::$node_type => <$schema>::SCHEMA.keys().copied().collect()
                    ),+
                };
                keys.into_iter()
            }
            pub fn vals(self) -> impl Iterator<Item = &'static str > {
                let vals: Vec<_> = match self {
                    $(
                        NodeType::$node_type => <$schema>::SCHEMA.vals().copied().collect()
                    ),+
                };
                vals.into_iter()
            }
            // NOTE: Seems like there should be a way to make this a &'static str, look into it.
            pub fn identity(self) -> String {
                match self {
                    $(
                        NodeType::$node_type => <$schema>::SCHEMA.script_identity()
                    ),+
                }
            }
        }
    };
}

define_static_fields!(
    (FUNCTION_FIELDS, FunctionNodeSchema, Function),
    (STRUCT_FIELDS, StructNodeSchema, Struct),
    (ENUM_FIELDS, EnumNodeSchema, Enum),
    (TRAIT_FIELDS, TraitNodeSchema, Trait),
    (MODULE_FIELDS, ModuleNodeSchema, Module),
    (CONST_FIELDS, ConstNodeSchema, Const),
    (IMPL_FIELDS, ImplNodeSchema, Impl),
    (IMPORT_FIELDS, ImportNodeSchema, Import),
    (MACRO_FIELDS, MacroNodeSchema, Macro),
    (STATIC_FIELDS, StaticNodeSchema, Static),
    (TYPE_ALIAS_FIELDS, TypeAliasNodeSchema, TypeAlias),
    (UNION_FIELDS, UnionNodeSchema, Union),
    (METHOD_FIELDS, MethodNodeSchema, Method),
    (ASSOC_CONST_FIELDS, AssocConstNodeSchema, AssocConst),
    (ASSOC_TYPE_FIELDS, AssocTypeNodeSchema, AssocType),
    (PARAM_FIELDS, ParamNodeSchema, Param),
    (VARIANT_FIELDS, VariantNodeSchema, Variant),
    (FIELD_FIELDS, FieldNodeSchema, Field),
    (ATTRIBUTE_FIELDS, AttributeNodeSchema, Attribute),
    (GENERIC_TYPE_FIELDS, GenericTypeNodeSchema, GenericType),
    (
        GENERIC_LIFETIME_FIELDS,
        GenericLifetimeNodeSchema,
        GenericLifetime
    ),
    (GENERIC_CONST_FIELDS, GenericConstNodeSchema, GenericConst),
    (NAMED_TYPE_FIELDS, NamedTypeSchema, NamedType),
    (REFERENCE_TYPE_FIELDS, ReferenceTypeSchema, ReferenceType),
    (SLICE_TYPE_FIELDS, SliceTypeSchema, SliceType),
    (ARRAY_TYPE_FIELDS, ArrayTypeSchema, ArrayType),
    (TUPLE_TYPE_FIELDS, TupleTypeSchema, TupleType),
    (FUNCTION_TYPE_FIELDS, FunctionTypeSchema, FunctionType),
    (NEVER_TYPE_FIELDS, NeverTypeSchema, NeverType),
    (INFERRED_TYPE_FIELDS, InferredTypeSchema, InferredType),
    (
        RAW_POINTER_TYPE_FIELDS,
        RawPointerTypeSchema,
        RawPointerType
    ),
    (
        TRAIT_OBJECT_TYPE_FIELDS,
        TraitObjectTypeSchema,
        TraitObjectType
    ),
    (IMPL_TRAIT_TYPE_FIELDS, ImplTraitTypeSchema, ImplTraitType),
    (PAREN_TYPE_FIELDS, ParenTypeSchema, ParenType),
    (MACRO_TYPE_FIELDS, MacroTypeSchema, MacroType),
    (SYNTAX_EDGE_FIELDS, SyntacticRelationSchema, SyntaxEdge)
);

// impl NodeType {
//     pub fn to_base_query(self) -> String {
//         match self {
//             NodeType::Function => ,
//             NodeType::Struct => todo!(),
//             NodeType::Enum => todo!(),
//             NodeType::Trait => todo!(),
//             NodeType::Module => todo!(),
//         }
// }
// }
#[cfg(test)]
mod test {
    use ploke_transform::schema::primary_nodes::StructNodeSchema;

    #[test]
    fn add_lhs() {
        use crate::QueryBuilder;
        use cozo::{Db, MemStorage};

        let db = Db::new(MemStorage::default()).expect("Failed to create database");
        db.initialize().expect("Failed to initialize database");

        let schema = &StructNodeSchema::SCHEMA;
        let name_field = schema.name();

        let builder = QueryBuilder::new()
            .with_name(name_field)
            .structs()
            .add_lhs(name_field);

        eprintln!("{:#?}", builder);
        assert!(builder.has_field(name_field));
        assert!(!builder.has_field("random_field_name"));
    }
}
