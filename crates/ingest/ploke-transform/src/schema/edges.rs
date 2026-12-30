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
use syn_parser::parser::nodes::ToCozoUuid;
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::type_nodes::{Bound, Polarity};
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

/// Which items use an item of the crate in their types, and how near: the way back from `type_use`, `type_contains` and
/// `type_relation`. Those are keyed from the user to what is used, and Cozo's own indexes fail on tables with time travel.
///
/// One row for each user and role, for the nearest use. `transform/type_users.rs` makes the rows from those of the three
/// tables. The impls of a type are its users in the role `ImplSelf` with depth 0. For an item of another package, `target_id`
/// is the ID of the type that names it: `outside_user` has the item.
pub struct TypeUserSchema;

impl TypeUserSchema {
    pub const RELATION: &'static str = "type_user";

    pub fn create_and_insert_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
        db.run_script(
            r#":create type_user {
                target_id: Uuid,
                role: String,
                owner_id: Uuid,
                at: Validity =>
                depth: Int,
                through: Bool
            }"#,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )?;
        Ok(())
    }
}

/// How far a type is followed into the types inside it.
pub const MAX_TYPE_DEPTH: u32 = 32;

/// An enum that is stored by the names of its variants. The transform writes them and `ploke-db` reads them, both by
/// this one list.
macro_rules! stored_names {
    ($(#[$meta:meta])* $Name:ident { $($Variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum $Name {
            $($Variant),+
        }

        impl $Name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$Variant => stringify!($Variant)),+
                }
            }

            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($Variant) => Some(Self::$Variant),)+
                    _ => None,
                }
            }
        }
    };
}

stored_names! {
    /// The place in an item where a type is written: the `role` of a `type_use` row.
    TypeUseRole {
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
}

stored_names! {
    /// The place of a type inside another: the `kind` of a `type_contains` row.
    TypeContainmentKind {
        Argument,
        Element,
        Referenced,
        Pointee,
        TraitBound,
        QualifiedSelf,
        QualifiedTrait,
        Inner,
        FunctionParam,
        FunctionReturn,
    }
}

impl TypeContainmentKind {
    /// Whether the outer type is only a way to the inner one: `&T`, `*const T`, `(T)`.
    pub fn is_wrapper(self) -> bool {
        matches!(self, Self::Referenced | Self::Pointee | Self::Inner)
    }
}

/// What is written in front of a trait or type: `~const`, `?`, and the names in `for<..>`. Only a bound has a polarity.
#[derive(Debug, Clone, Copy, Default)]
pub struct Modifiers<'a> {
    pub is_tilde_const: bool,
    pub polarity: Option<Polarity>,
    pub for_lifetimes: &'a [String],
}

impl<'a> From<&'a Bound> for Modifiers<'a> {
    fn from(bound: &'a Bound) -> Self {
        let Bound {
            is_tilde_const,
            polarity,
            for_lifetimes,
            trait_ref: _,
        } = bound;
        Self {
            is_tilde_const: *is_tilde_const,
            polarity: Some(*polarity),
            for_lifetimes,
        }
    }
}

fn insert_modifiers(params: &mut BTreeMap<String, cozo::DataValue>, modifiers: Modifiers<'_>) {
    let Modifiers {
        is_tilde_const,
        polarity,
        for_lifetimes,
    } = modifiers;
    params.insert("is_tilde_const".to_string(), is_tilde_const.into());
    let polarity = polarity.map_or(cozo::DataValue::Null, |of| of.as_str().into());
    let names = for_lifetimes.iter().map(|name| name.as_str().into());
    params.insert("polarity".to_string(), polarity);
    params.insert(
        "for_lifetimes".to_string(),
        cozo::DataValue::List(names.collect()),
    );
}

pub struct TypeUseSchema;

impl TypeUseSchema {
    pub const RELATION: &'static str = "type_use";

    pub fn create_and_insert_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
        db.run_script(
            r#":create type_use {
                owner_id: Uuid,
                id: Uuid,
                at: Validity =>
                root_type_id: Uuid,
                role: String,
                is_tilde_const: Bool,
                polarity: String?,
                for_lifetimes: [String]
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
        modifiers: Modifiers<'_>,
    ) -> Result<(), TransformError> {
        let mut params = BTreeMap::new();
        params.insert("id".to_string(), id);
        params.insert("owner_id".to_string(), owner_id);
        params.insert("root_type_id".to_string(), root_type_id);
        params.insert("role".to_string(), cozo::DataValue::from(role.as_str()));
        insert_modifiers(&mut params, modifiers);

        db.put_row(Self::RELATION, params)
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
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_where_subject_slot",
            &[
                ("type_use_id", type_use_id),
                ("predicate_index", int(predicate_index)),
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
        associated_type_index: usize,
        associated_type_name: &str,
        bound_index: usize,
    ) -> Result<(), TransformError> {
        insert_coordinate_relation(
            db,
            "type_use_associated_type_bound_slot",
            &[
                ("type_use_id", type_use_id),
                ("associated_type_index", int(associated_type_index)),
                (
                    "associated_type_name",
                    cozo::DataValue::from(associated_type_name),
                ),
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
        r#":create type_use_where_subject_slot {
            type_use_id: Uuid,
            at: Validity =>
            predicate_index: Int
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
            associated_type_index: Int,
            associated_type_name: String,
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
    let row = values
        .iter()
        .map(|(name, value)| (name.to_string(), value.clone()))
        .collect();
    db.put_row(relation, row)
}

fn int(value: usize) -> cozo::DataValue {
    cozo::DataValue::from(value as i64)
}

pub struct TypeContainsSchema;

impl TypeContainsSchema {
    pub const RELATION: &'static str = "type_contains";

    pub fn create_and_insert_schema(db: &Db<MemStorage>) -> Result<(), TransformError> {
        db.run_script(
            r#":create type_contains {
                parent_type_id: Uuid,
                child_type_id: Uuid,
                kind: String,
                position: Int,
                at: Validity =>
                is_tilde_const: Bool,
                polarity: String?,
                for_lifetimes: [String]
            }"#,
            BTreeMap::new(),
            cozo::ScriptMutability::Mutable,
        )?;
        Ok(())
    }

    pub fn insert_relation(
        db: &impl PutRow,
        parent_type_id: cozo::DataValue,
        child_type_id: cozo::DataValue,
        kind: TypeContainmentKind,
        position: Option<usize>,
        modifiers: Modifiers<'_>,
    ) -> Result<(), TransformError> {
        let mut params = BTreeMap::new();
        params.insert("parent_type_id".to_string(), parent_type_id);
        params.insert("child_type_id".to_string(), child_type_id);
        params.insert("kind".to_string(), cozo::DataValue::from(kind.as_str()));
        params.insert(
            "position".to_string(),
            cozo::DataValue::from(position.map_or(-1_i64, |idx| idx as i64)),
        );
        insert_modifiers(&mut params, modifiers);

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
            SyntacticRelation::VariantImportedBy { .. } => ("Variant", "Import"),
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
