//! Cozo Schema
//!
//! Contains the schema for all relations created by transforming parsed entities into the cozo
//! database. These are separated into categories:
//!     - primary nodes (primary_nodes): Nodes which may be direct children of a file-level or inline
//!     module.
//!     - secondary nodes (secondary_nodes): Nodes which may not be direct children of a file-level
//!     module, but must exist within a primary node's scope (e.g. field, function param)
//!     - associated nodes (assoc_nodes): Nodes which may be defined within an impl block (e.g.
//!     methods, associated constants, etc)
//!     - subnode_variants (subnode_variants): Different subnode fields that are treated as enum
//!     variants while parsed, but are split into separate relations during the transform into the
//!     database.
//!     - edges: Relations between nodes, with both syntactic (AST-based) and semantic (logical) layers
// TODO: add to docs:
// - types

// --- start conditional build items ---
// TODO: Clean up post-implementation of multi_embedding

pub mod primary_nodes_multi;
use primary_nodes_multi::*;

// Re-exporting with same module path for consumers, to keep changes in feature flag isolated from
// the changes.
pub mod primary_nodes {
    pub use super::primary_nodes_multi::*;
}

pub mod assoc_nodes_multi;

// Re-exporting with same module path for consumers, to keep changes in feature flag isolated from
// the changes.
pub mod assoc_nodes {
    pub use super::assoc_nodes_multi::*;
}

// --- end conditional build items ---

#[cfg(feature = "body_uses")]
pub mod body_uses;
pub mod compilation_unit;
pub mod crate_node;
pub mod data_format;
pub mod edges;
pub mod macro_calls;
pub mod meta;
pub mod packages;
pub mod secondary_nodes;
pub mod subnode_variants;
pub mod types;
pub mod unread_items;

use crate::error::TransformError;
use assoc_nodes::{AssocConstNodeSchema, AssocTypeNodeSchema, MethodNodeSchema};
use compilation_unit::{
    CompilationUnitEnabledEdgeSchema, CompilationUnitEnabledFileSchema,
    CompilationUnitEnabledNodeSchema, CompilationUnitMetaSchema, CompilationUnitSchema,
};
use cozo::{Db, MemStorage, ScriptMutability};
use crate_node::{BuildScriptSchema, CrateContextSchema, CrateIds, WorkspaceMetadataSchema};
use data_format::create_data_format;
use edges::SyntacticRelationSchema;
use edges::{TypeContainsSchema, TypeRelationSchema, TypeUseSchema, TypeUserSchema};
use itertools::Itertools;
use macro_calls::{
    IncludedFileSchema, ItemOfCallSchema, MacroCallSchema, MacroGapSchema, UsedMacroSchema,
};
use meta::Bm25MetaSchema;
use secondary_nodes::*;
use std::collections::BTreeMap;
use subnode_variants::{FileModuleNodeSchema, ModuleAtSchema};
use syn_parser::utils::LogStyle;
use types::create_and_insert_types;
use unread_items::UnreadItemSchema;

// TODO: use lazy_static and SmartString
// &str for now,
// find a better solution using lazy_static and maybe SmartString, since that is what cozo uses
// anyawys
pub struct CozoField {
    st: &'static str,
    dv: &'static str,
}
impl CozoField {
    fn schema_str(&self) -> impl Iterator<Item = char> {
        self.st.chars().chain(": ".chars()).chain(self.dv.chars())
    }
}

impl CozoField {
    pub fn st(&self) -> &'static str {
        self.st
    }

    pub fn dv(&self) -> &str {
        self.dv
    }
}

/// Create schema for all nodes and enter them into the database.
/// This step must only be run once to avoid errors from the database.
pub fn create_schema_all(db: &Db<MemStorage>) -> Result<(), crate::error::TransformError> {
    // -- secondary nodes --
    ParamNodeSchema::create_and_insert_schema(db)?;
    AttributeNodeSchema::create_and_insert_schema(db)?;
    VariantNodeSchema::create_and_insert_schema(db)?;
    FieldNodeSchema::create_and_insert_schema(db)?;
    create_and_insert_generic_schema(db)?;
    // ---- primary nodes ----
    ConstNodeSchema::create_and_insert_schema(db)?;
    EnumNodeSchema::create_and_insert_schema(db)?;
    FunctionNodeSchema::create_and_insert_schema(db)?;
    ImplNodeSchema::create_and_insert_schema(db)?;
    ImportNodeSchema::create_and_insert_schema(db)?;
    MacroNodeSchema::create_and_insert_schema(db)?;
    MacroCallSchema::create_and_insert_schema(db)?;
    MacroGapSchema::create_and_insert_schema(db)?;
    ItemOfCallSchema::create_and_insert_schema(db)?;
    UsedMacroSchema::create_and_insert_schema(db)?;
    IncludedFileSchema::create_and_insert_schema(db)?;
    UnreadItemSchema::create_and_insert_schema(db)?;
    ModuleNodeSchema::create_and_insert_schema(db)?;
    StaticNodeSchema::create_and_insert_schema(db)?;
    StructNodeSchema::create_and_insert_schema(db)?;
    TraitNodeSchema::create_and_insert_schema(db)?;
    TypeAliasNodeSchema::create_and_insert_schema(db)?;
    UnionNodeSchema::create_and_insert_schema(db)?;
    // -- special handling --
    FileModuleNodeSchema::create_and_insert_schema(db)?;
    ModuleAtSchema::create_and_insert_schema(db)?;

    // -- associated nodes --
    MethodNodeSchema::create_and_insert_schema(db)?;
    AssocConstNodeSchema::create_and_insert_schema(db)?;
    AssocTypeNodeSchema::create_and_insert_schema(db)?;

    // -- type_nodes --
    create_and_insert_types(db)?;

    // -- edges --
    SyntacticRelationSchema::create_and_insert_schema(db)?;
    TypeRelationSchema::create_and_insert_schema(db)?;
    TypeUseSchema::create_and_insert_schema(db)?;
    TypeUserSchema::create_and_insert_schema(db)?;
    TypeContainsSchema::create_and_insert_schema(db)?;

    #[cfg(feature = "body_uses")]
    {
        body_uses::BodyLinkSchema::create_and_insert_schema(db)?;
        body_uses::BodyGapSchema::create_and_insert_schema(db)?;
    }

    // -- between packages --
    packages::create_package_tables(db)?;

    // -- crate_context --
    CrateContextSchema::create_and_insert_schema(db)?;
    BuildScriptSchema::create_and_insert_schema(db)?;
    CrateIds::create(db)?;
    WorkspaceMetadataSchema::create_and_insert_schema(db)?;

    // -- compilation_unit (structural masks; cfg follow-up) --
    CompilationUnitSchema::create_and_insert_schema(db)?;
    CompilationUnitEnabledNodeSchema::create_and_insert_schema(db)?;
    CompilationUnitEnabledEdgeSchema::create_and_insert_schema(db)?;
    CompilationUnitEnabledFileSchema::create_and_insert_schema(db)?;
    CompilationUnitMetaSchema::create_and_insert_schema(db)?;

    // -- bm25_doc_meta --
    Bm25MetaSchema::create_and_insert_schema(db)?;

    create_data_format(db)?;
    Ok(())
}

pub(crate) fn list_stored_relations(db: &Db<MemStorage>) -> Result<Vec<String>, TransformError> {
    let output = db.run_script("::relations", BTreeMap::new(), ScriptMutability::Immutable)?;
    Ok(Vec::from_iter(output.rows.into_iter().filter_map(|r| {
        r.first()
            .into_iter()
            .filter_map(|c| c.get_str().iter().map(|s| s.to_string()).next())
            .next()
    })))
}

/// Create `compilation_unit*` relations if missing (e.g. after loading a backup that predates them).
pub fn ensure_compilation_unit_relations(db: &Db<MemStorage>) -> Result<(), TransformError> {
    let rels = list_stored_relations(db)?;
    let has = |name: &str| rels.iter().any(|r| r == name);
    if !has(CompilationUnitSchema::SCHEMA.relation) {
        CompilationUnitSchema::create_and_insert_schema(db)?;
    }
    if !has(CompilationUnitEnabledNodeSchema::SCHEMA.relation) {
        CompilationUnitEnabledNodeSchema::create_and_insert_schema(db)?;
    }
    if !has(CompilationUnitEnabledEdgeSchema::SCHEMA.relation) {
        CompilationUnitEnabledEdgeSchema::create_and_insert_schema(db)?;
    }
    if !has(CompilationUnitEnabledFileSchema::SCHEMA.relation) {
        CompilationUnitEnabledFileSchema::create_and_insert_schema(db)?;
    }
    if !has(CompilationUnitMetaSchema::SCHEMA.relation) {
        CompilationUnitMetaSchema::create_and_insert_schema(db)?;
    }
    Ok(())
}

pub const ID_KEYWORDS: [&str; 8] = [
    "id",
    "function_id",
    "owner_id",
    "source_id",
    "target_id",
    "type_id",
    "cu_id",
    "node_id",
];

/// Example
/// define_schema!(FunctionNodeSchema {
///     id: "Uuid",
///     name: "String",
///     docstring: "String?",
///     tracking_hash: "Uuid"
/// });
///
/// Columns named in `ID_KEYWORDS` form the key. A table whose rows are not unique by those columns
/// lists the others it needs, otherwise later rows replace earlier ones:
/// define_schema!(ParamNodeSchema {
///     "param" keyed_by [param_index],
///     ...
/// });
#[macro_export]
macro_rules! define_schema {
    ($schema_name:ident {
        $relation:literal $(keyed_by [$($key_field:ident),+])?,
        $($field_name:ident: $dv:literal),+
        $(,)?
    }) => {
        pub struct $schema_name {
            pub relation: &'static str,
            $($field_name: CozoField),+
        }

        impl $schema_name {
            pub const SCHEMA: Self = Self {
                relation: $relation,
                $($field_name: CozoField { st: stringify!($field_name), dv: $dv }),+
            };

            $(pub fn $field_name(&self) -> &'static str {
                self.$field_name.st()
            })*

            pub const SCHEMA_FIELDS: &'static [&'static str] = &[
                $( stringify!($field_name) ),+
            ];

            /// Key columns besides those in `ID_KEYWORDS`.
            const EXTRA_KEYS: &'static [&'static str] = &[$($(Self::SCHEMA.$key_field.st),+)?];

            fn is_key(field: &str) -> bool {
                ID_KEYWORDS.contains(&field) || Self::EXTRA_KEYS.contains(&field)
            }
        }

        impl $schema_name {
            /// An iterator over the keys for a given schema (the fields for the scheme on the left
            /// of the => symbol in cozo)
            /// e.g. `id`, `owner_id`, etc, not including `at`
            pub fn keys(&self) -> impl Iterator<Item = &&'static str> {
                Self::SCHEMA_FIELDS.iter().filter(|f| Self::is_key(f))
            }

            /// An iterator over the values for a given schema (the fields for the scheme on the right
            /// of the => symbol in cozo)
            /// e.g. `name`, `items`, etc
            pub fn vals(&self) -> impl Iterator<Item = &&'static str> {
                Self::SCHEMA_FIELDS.iter().filter(|f| !Self::is_key(f))
            }

            pub fn script_identity(&self) -> String {
                let fields = vec![
                    $(
                            format!("{}", self.$field_name.st())
                    ),+
                ];
                let keys = fields.iter().filter(|f| Self::is_key(f)).join(", ");
                let vals = fields.iter().filter(|f| !Self::is_key(f)).join(", ");
                    format!("{} {{ {keys}, at => {vals} }}", $relation)
            }

            pub fn script_create(&self) -> String {
                let fields = [$((self.$field_name.st(), self.$field_name.dv())),+];
                let column = |(name, ty): &(&str, &str)| format!("{name}: {ty}");
                let keys = fields.iter().filter(|(name, _)| Self::is_key(name)).map(column).join(", ");
                let vals = fields.iter().filter(|(name, _)| !Self::is_key(name)).map(column).join(", ");
                format!(":create {} {{ {}, at: Validity => {} }}", $relation, keys, vals)
            }

            pub fn script_put(&self, params: &BTreeMap<String, cozo::DataValue>) -> String {
                let lhs_keys = params.keys()
                        .filter(|k| Self::is_key(k))
                        .join(", ");
                let lhs_entries = params.keys()
                        .filter(|k| !Self::is_key(k))
                        .join(", ");
                let rhs_keys = params.keys()
                        .filter(|k| Self::is_key(k))
                        .map(|k| format!("${}", k))
                        .join(", ");
                let rhs_entries = params.keys()
                        .filter(|k| !Self::is_key(k))
                        .map(|k| format!("${}", k))
                        .join(", ");
                let script = format!(
                    "?[{}, at, {}] <- [[{}, 'ASSERT', {}]] :put {}",
                    lhs_keys, lhs_entries, rhs_keys, rhs_entries,
                    self.script_identity()
                );
                script
            }

            pub fn log_create_script(&self) {
                tracing::trace!(target: "db",
                    "{} {}: {:?}",
                    "Printing schema".log_header(),
                    $relation.log_name(),
                    self.script_create()
                );
            }

            pub(crate) fn create_and_insert(
                &self,
                db: &Db<MemStorage>,
            ) -> Result<(), TransformError> {
                let const_schema = Self::SCHEMA;
                let db_result = db.run_script(
                    &const_schema.script_create(),
                    BTreeMap::new(),
                    cozo::ScriptMutability::Mutable,
                )?;
                self.log_create_script();
                log_db_result(db_result);
                Ok(())
            }

            pub(crate) fn create_and_insert_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
                let schema = &Self::SCHEMA;
                let script_create = &schema.script_create();
                schema.log_create_script();
                let db_result = db.run_script(
                    script_create,
                    BTreeMap::new(),
                    cozo::ScriptMutability::Mutable,
                )?;
                log_db_result(db_result);
                Ok(())
            }
        }
    };
}

/// Helper function to create and insert the three types of generics at once.
pub(crate) fn create_and_insert_generic_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
    GenericTypeNodeSchema::create_and_insert_schema(db)?;
    GenericConstNodeSchema::create_and_insert_schema(db)?;
    LifetimeBoundSchema::create_and_insert_schema(db)?;
    GenericLifetimeNodeSchema::create_and_insert_schema(db)?;
    Ok(())
}

pub(crate) fn log_db_result(db_result: cozo::NamedRows) {
    tracing::trace!(target: "db",
        "{} {:?}",
        "  Db return: ".log_step(),
        db_result,
    );
}
