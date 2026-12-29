//! Edge schema definitions for the Cozo database
//!
//! This module contains schemas for edge relations in the graph, with a two-tiered approach:
//! 1. Syntactic relations - directly representing AST relationships
//! 2. Semantic relations - higher-level logical relationships derived from syntactic ones

use crate::define_schema;

use super::*;
use crate::transform::PutRow;
use cozo::{Db, MemStorage};
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use syn_parser::parser::nodes::{AnyTypeId, ToCozoUuid};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::type_nodes::{ChildTypeId, TypeContainmentKind};
use syn_parser::utils::LogStyle;

define_schema!(SyntacticRelationSchema {
    "syntax_edge" keyed_by [relation_kind],
    source_id: "Uuid",
    target_id: "Uuid",
    relation_kind: "String",
    source_kind: "String",
    target_kind: "String"
});

define_schema!(TypeRelationSchema {
    "type_relation",
    source_id: "Uuid",
    target_id: "Uuid",
    relation_kind: "String",
    source_kind: "String",
    target_kind: "String"
});

define_schema!(SyntaxEdgeByTargetSchema {
    "syntax_edge_by_target" keyed_by [relation_kind],
    target_id: "Uuid",
    source_id: "Uuid",
    relation_kind: "String",
});

define_schema!(ItemByNameSchema {
    "item_by_name" keyed_by [name, kind],
    name: "String",
    kind: "String",
    id: "Uuid",
});

// The same links, found by their target.
define_schema!(TypeRelationByTargetSchema {
    "type_relation_by_target",
    target_id: "Uuid",
    source_id: "Uuid",
    relation_kind: "String",
});

macro_rules! type_use_roles {
    ($($Role:ident),+ $(,)?) => {
        /// The place in an item where a type is written: the `role` of a `type_use` row.
        ///
        /// The transform writes it and `ploke-db` reads it, both by this one list.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum TypeUseRole {
            $($Role),+
        }

        impl TypeUseRole {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$Role => stringify!($Role)),+
                }
            }

            /// The role with this name, if there is one.
            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($Role) => Some(Self::$Role),)+
                    _ => None,
                }
            }
        }
    };
}

type_use_roles! {
    FunctionParam,
    FunctionReturn,
    MethodParam,
    MethodReturn,
    FieldType,
    TypeAliasTarget,
    ImplSelf,
    ImplTrait,
    TraitSuper,
    AssociatedTypeBound,
    ConstType,
    StaticType,
    GenericBound,
    GenericParamBound,
    GenericParamDefault,
    ConstParamType,
    WherePredicateSubject,
    WherePredicateBound,
    WhereGenericParamBound,
}

/// A row is found quickly only by the first columns of its key, and Cozo's own indexes fail on tables with time travel.
/// So `BY_ROOT` holds the same rows with another key: `RELATION` answers what an owner uses, `BY_ROOT` who uses a type.
/// `insert_relation` writes both, so that they cannot differ.
pub struct TypeUseSchema;

impl TypeUseSchema {
    pub const RELATION: &'static str = "type_use";
    pub const BY_ROOT: &'static str = "type_use_by_root";

    pub fn create_and_insert_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
        db.run_script(
            r#":create type_use {
                owner_id: Uuid,
                id: Uuid,
                at: Validity =>
                root_type_id: Uuid,
                role: String
            }"#,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )?;
        db.run_script(
            r#":create type_use_by_root {
                root_type_id: Uuid,
                type_use_id: Uuid,
                at: Validity =>
                owner_id: Uuid,
                role: String
            }"#,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )?;
        create_type_use_coordinate_schema(db)?;
        Ok(())
    }

    pub fn insert_relation(
        db: &impl PutRow,
        id: cozo::DataValue,
        owner_id: cozo::DataValue,
        root_type_id: cozo::DataValue,
        role: TypeUseRole,
    ) -> Result<(), TransformError> {
        let role = cozo::DataValue::from(role.as_str());
        let of_root = [
            ("root_type_id", root_type_id.clone()),
            ("type_use_id", id.clone()),
            ("owner_id", owner_id.clone()),
            ("role", role.clone()),
        ];
        db.put_row(Self::BY_ROOT, row(&of_root))?;
        let of_owner = [
            ("owner_id", owner_id),
            ("id", id),
            ("root_type_id", root_type_id),
            ("role", role),
        ];
        db.put_row(Self::RELATION, row(&of_owner))
    }

    pub fn insert_param_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        param_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_param_slot",
            &[
                ("type_use_id", type_use_id),
                ("param_index", int(param_index)),
            ],
        )
    }

    pub fn insert_field_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        field_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_field_slot",
            &[
                ("type_use_id", type_use_id),
                ("field_index", int(field_index)),
            ],
        )
    }

    pub fn insert_trait_super_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        supertrait_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_trait_super_slot",
            &[
                ("type_use_id", type_use_id),
                ("supertrait_index", int(supertrait_index)),
            ],
        )
    }

    pub fn insert_generic_bound_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        generic_param_index: usize,
        bound_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_generic_bound_slot",
            &[
                ("type_use_id", type_use_id),
                ("generic_param_index", int(generic_param_index)),
                ("bound_index", int(bound_index)),
            ],
        )
    }

    pub fn insert_generic_param_bound_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        containing_owner_id: cozo::DataValue,
        generic_param_index: usize,
        bound_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_generic_param_bound_slot",
            &[
                ("type_use_id", type_use_id),
                ("containing_owner_id", containing_owner_id),
                ("generic_param_index", int(generic_param_index)),
                ("bound_index", int(bound_index)),
            ],
        )
    }

    pub fn insert_where_subject_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        predicate_index: usize,
        binder: cozo::DataValue,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_where_subject_slot",
            &[
                ("type_use_id", type_use_id),
                ("predicate_index", int(predicate_index)),
                ("binder", binder),
            ],
        )
    }

    pub fn insert_where_bound_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        predicate_index: usize,
        bound_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_where_bound_slot",
            &[
                ("type_use_id", type_use_id),
                ("predicate_index", int(predicate_index)),
                ("bound_index", int(bound_index)),
            ],
        )
    }

    pub fn insert_where_generic_param_bound_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        containing_owner_id: cozo::DataValue,
        predicate_index: usize,
        bound_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_where_generic_param_bound_slot",
            &[
                ("type_use_id", type_use_id),
                ("containing_owner_id", containing_owner_id),
                ("predicate_index", int(predicate_index)),
                ("bound_index", int(bound_index)),
            ],
        )
    }

    pub fn insert_associated_type_bound_slot(
        db: &impl PutRow,
        type_use_id: cozo::DataValue,
        bound_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_associated_type_bound_slot",
            &[
                ("type_use_id", type_use_id),
                ("bound_index", int(bound_index)),
            ],
        )
    }
}

fn create_type_use_coordinate_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
    for script in [
        r#":create type_use_param_slot {
            type_use_id: Uuid,
            at: Validity =>
            param_index: Int
        }"#,
        r#":create type_use_field_slot {
            type_use_id: Uuid,
            at: Validity =>
            field_index: Int
        }"#,
        r#":create type_use_trait_super_slot {
            type_use_id: Uuid,
            at: Validity =>
            supertrait_index: Int
        }"#,
        r#":create type_use_generic_bound_slot {
            type_use_id: Uuid,
            at: Validity =>
            generic_param_index: Int,
            bound_index: Int
        }"#,
        r#":create type_use_generic_param_bound_slot {
            type_use_id: Uuid,
            at: Validity =>
            containing_owner_id: Uuid,
            generic_param_index: Int,
            bound_index: Int
        }"#,
        // The binder has the names of `for<'a>` in front of the predicate.
        r#":create type_use_where_subject_slot {
            type_use_id: Uuid,
            at: Validity =>
            predicate_index: Int,
            binder: [String]
        }"#,
        r#":create type_use_where_bound_slot {
            type_use_id: Uuid,
            at: Validity =>
            predicate_index: Int,
            bound_index: Int
        }"#,
        r#":create type_use_where_generic_param_bound_slot {
            type_use_id: Uuid,
            at: Validity =>
            containing_owner_id: Uuid,
            predicate_index: Int,
            bound_index: Int
        }"#,
        r#":create type_use_associated_type_bound_slot {
            type_use_id: Uuid,
            at: Validity =>
            bound_index: Int
        }"#,
    ] {
        db.run_script(script, BTreeMap::new(), cozo::ScriptMutability::Mutable)?;
    }
    Ok(())
}

fn insert_coordinate_relation(
    db: &impl PutRow,
    relation: &str,
    values: &[(&str, cozo::DataValue)],
) -> Result<(), TransformError> {
    db.put_row(relation, row(values))
}

fn row(values: &[(&str, cozo::DataValue)]) -> BTreeMap<String, cozo::DataValue> {
    let columns = values
        .iter()
        .map(|(name, value)| (name.to_string(), value.clone()));
    columns.collect()
}

fn int(value: usize) -> cozo::DataValue {
    cozo::DataValue::from(value as i64)
}

pub(crate) fn int_list(values: &[usize]) -> cozo::DataValue {
    cozo::DataValue::List(values.iter().copied().map(int).collect())
}

/// The place is that of `TypeNode::visit_parts`, as in `type_part`, which has the parts that are not types.
///
/// `BY_CHILD` finds the types around a type, as `TypeUseSchema::BY_ROOT` finds its uses. It leaves the place out.
pub struct TypeContainsSchema;

impl TypeContainsSchema {
    pub const RELATION: &'static str = "type_contains";
    pub const BY_CHILD: &'static str = "type_contains_by_child";

    pub fn create_and_insert_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
        db.run_script(
            r#":create type_contains {
                parent_type_id: Uuid,
                child_type_id: Uuid,
                kind: String,
                place: [Int],
                at: Validity
            }"#,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )?;
        db.run_script(
            r#":create type_contains_by_child {
                child_type_id: Uuid,
                parent_type_id: Uuid,
                kind: String,
                at: Validity
            }"#,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )?;
        Ok(())
    }

    pub fn insert_relation(
        db: &impl PutRow,
        parent: AnyTypeId,
        child: ChildTypeId,
        kind: TypeContainmentKind,
        place: &[usize],
    ) -> Result<(), TransformError> {
        let parent_type_id = parent.to_cozo_uuid();
        let child_type_id = AnyTypeId::from(child).to_cozo_uuid();
        let link = [
            ("child_type_id", child_type_id.clone()),
            ("parent_type_id", parent_type_id.clone()),
            ("kind", cozo::DataValue::from(kind.as_str())),
        ];
        db.put_row(Self::BY_CHILD, row(&link))?;
        let mut params = BTreeMap::new();
        params.insert("parent_type_id".to_string(), parent_type_id);
        params.insert("child_type_id".to_string(), child_type_id);
        params.insert("kind".to_string(), cozo::DataValue::from(kind.as_str()));
        params.insert("place".to_string(), int_list(place));

        db.put_row(Self::RELATION, params)
    }
}

impl SyntacticRelationSchema {
    /// Transforms a SyntacticRelation into parameters for database insertion
    pub fn relation_to_params(
        &self,
        relation: &SyntacticRelation,
    ) -> BTreeMap<String, cozo::DataValue> {
        let source_id = relation.source().to_cozo_uuid();
        let target_id = relation.target().to_cozo_uuid();
        let relation_kind = relation.kind_str();
        let schema = &SyntacticRelationSchema::SCHEMA;

        // ANCHOR: impl_trait_associated_edges
        // TODO(import-backlinks): Keep import-bearing relation kinds explicit here. `ModuleImports`,
        // `ReExports`, and `ImportedBy` now participate in the real graph contract, so if relation
        // kind folding or endpoint typing changes, verify the `syntax_edge` surface still preserves
        // import semantics cleanly for downstream queries/importers.
        // Extract the node type names from the relation variant
        let (source_kind, target_kind) = match relation {
            SyntacticRelation::Contains { .. } => ("Module", "Primary"),
            // NOTE: ResolvesToDefinition needs work, this ModuleNode->ModuleNode is ambiguous.
            SyntacticRelation::ResolvesToDefinition { .. } => ("Module", "Module"),
            SyntacticRelation::CustomPath { .. } => ("Module", "Module"),
            SyntacticRelation::Sibling { .. } => ("Module", "Module"),
            SyntacticRelation::ModuleImports { .. } => ("Module", "Import"),
            SyntacticRelation::ReExports { .. } => ("Import", "Primary"),
            SyntacticRelation::StructField { .. } => ("Struct", "Field"),
            SyntacticRelation::UnionField { .. } => ("Union", "Field"),
            SyntacticRelation::VariantField { .. } => ("Variant", "Field"),
            SyntacticRelation::EnumVariant { .. } => ("Enum", "Variant"),
            SyntacticRelation::InitializerItem { .. } => ("Initializer", "Primary"),
            SyntacticRelation::ImplAssociatedItem { .. } => ("Impl", "AssociatedItem"),
            SyntacticRelation::TraitAssociatedItem { .. } => ("Trait", "AssociatedItem"),
            SyntacticRelation::ImportedBy { .. } => ("Primary", "Import"),
        };
        // ANCHOR_END: impl_trait_associated_edges

        BTreeMap::from([
            (schema.source_id().to_string(), source_id),
            (schema.target_id().to_string(), target_id),
            (
                schema.relation_kind().to_string(),
                cozo::DataValue::from(relation_kind),
            ),
            (
                schema.source_kind().to_string(),
                cozo::DataValue::from(source_kind),
            ),
            (
                schema.target_kind().to_string(),
                cozo::DataValue::from(target_kind),
            ),
        ])
    }

    /// Inserts a syntactic relation into the database
    pub fn insert_relation(
        &self,
        db: &impl PutRow,
        relation: &SyntacticRelation,
    ) -> Result<(), TransformError> {
        let params = self.relation_to_params(relation);
        if std::env::var_os("NO_BY_TARGET").is_none() {
            let columns = SyntaxEdgeByTargetSchema::SCHEMA_FIELDS.iter();
            let row = columns.map(|column| (column.to_string(), params[*column].clone()));
            db.put_row(SyntaxEdgeByTargetSchema::SCHEMA.relation, row.collect())?;
        }
        db.put_row(self.relation, params)
    }
}

impl TypeRelationSchema {
    pub fn insert_relation(
        &self,
        db: &impl PutRow,
        relation: &TypeRelation,
    ) -> Result<(), TransformError> {
        let schema = &TypeRelationSchema::SCHEMA;
        let params = match relation {
            TypeRelation::Ordinary { source, target } => BTreeMap::from([
                (schema.source_id().to_string(), source.to_cozo_uuid()),
                (
                    schema.target_id().to_string(),
                    syn_parser::parser::nodes::AnyNodeId::from(*target).to_cozo_uuid(),
                ),
                (
                    schema.relation_kind().to_string(),
                    cozo::DataValue::from(relation.kind_str()),
                ),
                (
                    schema.source_kind().to_string(),
                    cozo::DataValue::from(source.kind_name()),
                ),
                (
                    schema.target_kind().to_string(),
                    cozo::DataValue::from(format!("{:?}", target.kind())),
                ),
            ]),
            TypeRelation::Trait { source, target } => BTreeMap::from([
                (schema.source_id().to_string(), source.to_cozo_uuid()),
                (
                    schema.target_id().to_string(),
                    syn_parser::parser::nodes::AnyNodeId::from(*target).to_cozo_uuid(),
                ),
                (
                    schema.relation_kind().to_string(),
                    cozo::DataValue::from(relation.kind_str()),
                ),
                (
                    schema.source_kind().to_string(),
                    cozo::DataValue::from(source.kind_name()),
                ),
                (
                    schema.target_kind().to_string(),
                    cozo::DataValue::from(format!("{:?}", target.kind())),
                ),
            ]),
        };

        let by_target = &TypeRelationByTargetSchema::SCHEMA;
        let columns = TypeRelationByTargetSchema::SCHEMA_FIELDS.iter();
        let row = columns.map(|column| (column.to_string(), params[*column].clone()));
        db.put_row(by_target.relation, row.collect())?;
        db.put_row(schema.relation, params)
    }
}

#[cfg(feature = "level_up_relations")]
impl SemanticRelationSchema {
    /// Derives a semantic "contains" relation from syntactic relations
    pub fn derive_contains_relation<T, S>(
        &self,
        db: &Db<MemStorage>,
        source_id: T,
        target_id: S,
        // TODO: Consider seriously whether each edge should have its own hashed ID. This seems
        // wasteful since we will likely have an index for the edges generated by `cozo` as well,
        // but we would still like a way to refer to the edges more directly outside of cozo.
        // syntactic_ids: Vec<SyntacticRelationId>,
        //
        // This could work... as long as we had a strict rule that only one kind of relation
        // could exist between source->target. Not sure whether that is a good idea, or even
        // feasable.
        // syntactic_ids: Vec<(AnyNodeId, AnyNodeId)>,

        // This seems like it both makes the most sense but still needs to have some analog in
        // `cozo` that makes sense.
        // Need to think this over.
        syntactic_ids: Vec<SyntacticRelation>,
    ) -> Result<(), TransformError>
    where
        T: AsAnyNodeId + TypedId,
        S: AsAnyNodeId + TypedId,
    {
        let params = BTreeMap::from([
            (
                "source_id".to_string(),
                cozo::DataValue::Uuid(cozo::UuidWrapper(source_id)),
            ),
            (
                "target_id".to_string(),
                cozo::DataValue::Uuid(cozo::UuidWrapper(target_id)),
            ),
            (
                "relation_kind".to_string(),
                cozo::DataValue::from("Contains"),
            ),
            (
                "derived_from".to_string(),
                cozo::DataValue::List(
                    syntactic_ids
                        .into_iter()
                        .map(|id| cozo::DataValue::Uuid(cozo::UuidWrapper(id)))
                        .collect(),
                ),
            ),
        ]);

        db.run_script(
            &self.script_put(&params),
            params,
            cozo::ScriptMutability::Mutable,
        )?;
        Ok(())
    }

    /// Derives a semantic "defines" relation from syntactic relations
    pub fn derive_defines_relation(
        &self,
        db: &Db<MemStorage>,
        source_id: uuid::Uuid,
        target_id: uuid::Uuid,
        syntactic_ids: Vec<uuid::Uuid>,
    ) -> Result<(), TransformError> {
        let params = BTreeMap::from([
            (
                "source_id".to_string(),
                cozo::DataValue::Uuid(cozo::UuidWrapper(source_id)),
            ),
            (
                "target_id".to_string(),
                cozo::DataValue::Uuid(cozo::UuidWrapper(target_id)),
            ),
            (
                "relation_kind".to_string(),
                cozo::DataValue::from("Defines"),
            ),
            (
                "derived_from".to_string(),
                cozo::DataValue::List(
                    syntactic_ids
                        .into_iter()
                        .map(|id| cozo::DataValue::Uuid(cozo::UuidWrapper(id)))
                        .collect(),
                ),
            ),
        ]);

        db.run_script(
            &self.script_put(&params),
            params,
            cozo::ScriptMutability::Mutable,
        )?;
        Ok(())
    }

    /// Derives a semantic "uses" relation from syntactic relations
    pub fn derive_uses_relation(
        &self,
        db: &Db<MemStorage>,
        source_id: uuid::Uuid,
        target_id: uuid::Uuid,
        syntactic_ids: Vec<uuid::Uuid>,
    ) -> Result<(), TransformError> {
        let params = BTreeMap::from([
            (
                "source_id".to_string(),
                cozo::DataValue::Uuid(cozo::UuidWrapper(source_id)),
            ),
            (
                "target_id".to_string(),
                cozo::DataValue::Uuid(cozo::UuidWrapper(target_id)),
            ),
            ("relation_kind".to_string(), cozo::DataValue::from("Uses")),
            (
                "derived_from".to_string(),
                cozo::DataValue::List(
                    syntactic_ids
                        .into_iter()
                        .map(|id| cozo::DataValue::Uuid(cozo::UuidWrapper(id)))
                        .collect(),
                ),
            ),
        ]);

        db.run_script(
            &self.script_put(&params),
            params,
            cozo::ScriptMutability::Mutable,
        )?;
        Ok(())
    }
}
