use std::collections::{BTreeMap, HashMap};

use cozo::{DataValue, UuidWrapper};
use ploke_core::PROJECT_NAMESPACE_UUID;
use syn_parser::parser::{
    graph::CodeGraph,
    nodes::{
        AnyNodeId, AsAnyNodeId, AssocConstNodeId, AssocTypeNodeId, ConstNodeId, FieldNodeId,
        FunctionNodeId, GenericParamNodeId, GenericParamOwnerId, ImplNodeId, MethodNodeId,
        OrdinaryTypeSourceId, OrdinaryTypeTargetId, OrdinaryTypeUseId, StaticNodeId, ToCozoUuid,
        TraitNodeId, TypeAliasNodeId, TypeDefNode, TypeGenericParamNodeId,
    },
    relations::TypeRelation,
    type_nodes::{Bound, LifetimeName},
    type_slots::TraitTypeUseId,
    types::{GenericParamKind, GenericParamNode, LifetimeWherePredicate, WherePredicate},
};
use uuid::Uuid;

use crate::{
    error::TransformError,
    schema::{
        edges::{TypeUseRole, TypeUseSchema, int_list},
        secondary_nodes::{LifetimeBoundSchema, LifetimePredicateSchema},
    },
    transform::{PutRow, type_node::cozo_binder},
};

// Cross-pipeline coverage note:
// `ploke_test_utils::type_shape_matrix` names the corpus-backed TypeNode
// structures that must survive this transform into `type_use`, `type_contains`,
// and `type_relation` rows before DB/RAG/TUI tests consume them. Keep new
// containment kinds or root roles reflected there instead of adding ad hoc
// downstream-only expectations.

#[derive(Debug, Clone)]
struct TypeUseRecord {
    id: Uuid,
    owner_id: Uuid,
    root_type_id: Uuid,
    role: TypeUseRole,
    coordinate: TypeUseCoordinateRecord,
}

#[derive(Debug, Clone)]
enum TypeUseCoordinateRecord {
    None,
    ParamSlot {
        param_index: usize,
    },
    FieldSlot {
        field_index: usize,
    },
    TraitSuperSlot {
        supertrait_index: usize,
    },
    GenericBoundSlot {
        generic_param_index: usize,
        bound_index: usize,
    },
    GenericParamBoundSlot {
        containing_owner_id: Uuid,
        generic_param_index: usize,
        bound_index: usize,
    },
    WhereSubjectSlot {
        predicate_index: usize,
        binder: Vec<LifetimeName>,
    },
    WhereBoundSlot {
        predicate_index: usize,
        bound_index: usize,
    },
    WhereGenericParamBoundSlot {
        containing_owner_id: Uuid,
        predicate_index: usize,
        bound_index: usize,
    },
    AssociatedTypeBoundSlot {
        bound_index: usize,
    },
}

/// Each constructor takes the kinds of owner and of type that its role has, so a wrong pair does not compile.
impl TypeUseRecord {
    fn function_param(
        owner_id: FunctionNodeId,
        root_type_id: OrdinaryTypeUseId,
        param_index: usize,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::FunctionParam,
            TypeUseCoordinateRecord::ParamSlot { param_index },
        )
    }

    fn function_return(owner_id: FunctionNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::FunctionReturn,
            TypeUseCoordinateRecord::None,
        )
    }

    fn method_param(
        owner_id: MethodNodeId,
        root_type_id: OrdinaryTypeUseId,
        param_index: usize,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::MethodParam,
            TypeUseCoordinateRecord::ParamSlot { param_index },
        )
    }

    fn method_return(owner_id: MethodNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::MethodReturn,
            TypeUseCoordinateRecord::None,
        )
    }

    fn field_type(
        owner_id: FieldNodeId,
        root_type_id: OrdinaryTypeUseId,
        field_index: usize,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::FieldType,
            TypeUseCoordinateRecord::FieldSlot { field_index },
        )
    }

    fn type_alias_target(owner_id: TypeAliasNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::TypeAliasTarget,
            TypeUseCoordinateRecord::None,
        )
    }

    /// `u8` in `type Item = u8;`, which has the role of a free alias.
    fn assoc_type_target(owner_id: AssocTypeNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::TypeAliasTarget,
            TypeUseCoordinateRecord::None,
        )
    }

    fn impl_self(owner_id: ImplNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::ImplSelf,
            TypeUseCoordinateRecord::None,
        )
    }

    fn impl_trait(owner_id: ImplNodeId, root_type_id: TraitTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::ImplTrait,
            TypeUseCoordinateRecord::None,
        )
    }

    fn trait_super(
        owner_id: TraitNodeId,
        root_type_id: TraitTypeUseId,
        supertrait_index: usize,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::TraitSuper,
            TypeUseCoordinateRecord::TraitSuperSlot { supertrait_index },
        )
    }

    fn associated_type_bound(
        owner_id: AssocTypeNodeId,
        root_type_id: TraitTypeUseId,
        bound_index: usize,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::AssociatedTypeBound,
            TypeUseCoordinateRecord::AssociatedTypeBoundSlot { bound_index },
        )
    }

    fn const_type(owner_id: ConstNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::ConstType,
            TypeUseCoordinateRecord::None,
        )
    }

    /// The type of an associated const, which has the role of a free const.
    fn assoc_const_type(owner_id: AssocConstNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::ConstType,
            TypeUseCoordinateRecord::None,
        )
    }

    fn static_type(owner_id: StaticNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::StaticType,
            TypeUseCoordinateRecord::None,
        )
    }

    fn generic_bound(
        owner_id: GenericParamOwnerId,
        root_type_id: TraitTypeUseId,
        generic_param_index: usize,
        bound_index: usize,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::GenericBound,
            TypeUseCoordinateRecord::GenericBoundSlot {
                generic_param_index,
                bound_index,
            },
        )
    }

    fn generic_param_bound(
        generic_param_id: GenericParamNodeId,
        containing_owner_id: GenericParamOwnerId,
        root_type_id: TraitTypeUseId,
        generic_param_index: usize,
        bound_index: usize,
    ) -> Self {
        let containing_owner_id = any_node_uuid(containing_owner_id.as_any());
        Self::new(
            generic_param_id,
            root_type_id,
            TypeUseRole::GenericParamBound,
            TypeUseCoordinateRecord::GenericParamBoundSlot {
                containing_owner_id,
                generic_param_index,
                bound_index,
            },
        )
    }

    /// `u8` in `struct S<T = u8>`. The parameter is the owner, and its row has the item and the index.
    fn generic_param_default(
        generic_param_id: GenericParamNodeId,
        root_type_id: OrdinaryTypeUseId,
    ) -> Self {
        Self::new(
            generic_param_id,
            root_type_id,
            TypeUseRole::GenericParamDefault,
            TypeUseCoordinateRecord::None,
        )
    }

    /// `usize` in `struct S<const N: usize>`. The parameter is the owner here too.
    fn const_param_type(
        generic_param_id: GenericParamNodeId,
        root_type_id: OrdinaryTypeUseId,
    ) -> Self {
        Self::new(
            generic_param_id,
            root_type_id,
            TypeUseRole::ConstParamType,
            TypeUseCoordinateRecord::None,
        )
    }

    fn where_predicate_subject(
        owner_id: GenericParamOwnerId,
        root_type_id: OrdinaryTypeUseId,
        predicate_index: usize,
        binder: Vec<LifetimeName>,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::WherePredicateSubject,
            TypeUseCoordinateRecord::WhereSubjectSlot {
                predicate_index,
                binder,
            },
        )
    }

    fn where_predicate_bound(
        owner_id: GenericParamOwnerId,
        root_type_id: TraitTypeUseId,
        predicate_index: usize,
        bound_index: usize,
    ) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::WherePredicateBound,
            TypeUseCoordinateRecord::WhereBoundSlot {
                predicate_index,
                bound_index,
            },
        )
    }

    fn where_generic_param_bound(
        generic_param_id: TypeGenericParamNodeId,
        containing_owner_id: GenericParamOwnerId,
        root_type_id: TraitTypeUseId,
        predicate_index: usize,
        bound_index: usize,
    ) -> Self {
        let containing_owner_id = any_node_uuid(containing_owner_id.as_any());
        Self::new(
            generic_param_id,
            root_type_id,
            TypeUseRole::WhereGenericParamBound,
            TypeUseCoordinateRecord::WhereGenericParamBoundSlot {
                containing_owner_id,
                predicate_index,
                bound_index,
            },
        )
    }

    fn new(
        owner_id: impl Into<AnyNodeId>,
        root_type_id: impl ToCozoUuid,
        role: TypeUseRole,
        coordinate: TypeUseCoordinateRecord,
    ) -> Self {
        let owner_id = any_node_uuid(owner_id.into());
        let root_type_id = cozo_uuid(root_type_id.to_cozo_uuid());
        let id = deterministic_type_use_id(owner_id, root_type_id, role, &coordinate);
        Self {
            id,
            owner_id,
            root_type_id,
            role,
            coordinate,
        }
    }
}

pub(super) fn transform_type_graph_edges(
    db: &impl PutRow,
    graph: &CodeGraph,
    relations: &[TypeRelation],
) -> Result<(), TransformError> {
    transform_type_uses(db, graph, &param_links(relations))
}

/// The type parameter that a named type was linked to.
type ParamLinks = HashMap<OrdinaryTypeSourceId, TypeGenericParamNodeId>;

fn param_links(relations: &[TypeRelation]) -> ParamLinks {
    let links = relations.iter().filter_map(|relation| match *relation {
        TypeRelation::Ordinary {
            source,
            target: OrdinaryTypeTargetId::GenericParam(param),
        } => Some((source, param)),
        _ => None,
    });
    links.collect()
}

fn transform_type_uses(
    db: &impl PutRow,
    graph: &CodeGraph,
    links: &ParamLinks,
) -> Result<(), TransformError> {
    for function in &graph.functions {
        transform_generic_bound_type_uses(db, function.id.into(), &function.generic_params)?;
        transform_where_predicate_type_uses(
            db,
            function.id.into(),
            &function.where_predicates,
            links,
        )?;
        for (idx, param) in function.parameters.iter().enumerate() {
            insert_type_use(
                db,
                TypeUseRecord::function_param(function.id, param.type_id, idx),
            )?;
        }
        if let Some(return_type) = function.return_type {
            insert_type_use(db, TypeUseRecord::function_return(function.id, return_type))?;
        }
    }

    for defined_type in &graph.defined_types {
        match defined_type {
            TypeDefNode::Struct(node) => {
                transform_generic_bound_type_uses(db, node.id.into(), &node.generic_params)?;
                transform_where_predicate_type_uses(
                    db,
                    node.id.into(),
                    &node.where_predicates,
                    links,
                )?;
                for (idx, field) in node.fields.iter().enumerate() {
                    insert_type_use(db, TypeUseRecord::field_type(field.id, field.type_id, idx))?;
                }
            }
            TypeDefNode::Enum(node) => {
                transform_generic_bound_type_uses(db, node.id.into(), &node.generic_params)?;
                transform_where_predicate_type_uses(
                    db,
                    node.id.into(),
                    &node.where_predicates,
                    links,
                )?;
                for variant in &node.variants {
                    for (idx, field) in variant.fields.iter().enumerate() {
                        insert_type_use(
                            db,
                            TypeUseRecord::field_type(field.id, field.type_id, idx),
                        )?;
                    }
                }
            }
            TypeDefNode::TypeAlias(node) => {
                transform_generic_bound_type_uses(db, node.id.into(), &node.generic_params)?;
                transform_where_predicate_type_uses(
                    db,
                    node.id.into(),
                    &node.where_predicates,
                    links,
                )?;
                insert_type_use(db, TypeUseRecord::type_alias_target(node.id, node.type_id))?;
            }
            TypeDefNode::Union(node) => {
                transform_generic_bound_type_uses(db, node.id.into(), &node.generic_params)?;
                transform_where_predicate_type_uses(
                    db,
                    node.id.into(),
                    &node.where_predicates,
                    links,
                )?;
                for (idx, field) in node.fields.iter().enumerate() {
                    insert_type_use(db, TypeUseRecord::field_type(field.id, field.type_id, idx))?;
                }
            }
        }
    }

    for trait_node in &graph.traits {
        transform_generic_bound_type_uses(db, trait_node.id.into(), &trait_node.generic_params)?;
        transform_where_predicate_type_uses(
            db,
            trait_node.id.into(),
            &trait_node.where_predicates,
            links,
        )?;
        put_lifetime_bounds(db, trait_node.id.as_any(), &[], &trait_node.super_traits)?;
        for (idx, super_trait) in traits(&trait_node.super_traits) {
            insert_type_use(
                db,
                TypeUseRecord::trait_super(trait_node.id, super_trait, idx),
            )?;
        }
        for method in &trait_node.methods {
            transform_method_type_uses(db, method, links)?;
        }
        transform_assoc_const_type_uses(db, &trait_node.assoc_consts)?;
        transform_assoc_type_type_uses(db, &trait_node.assoc_types, links)?;
    }

    for impl_node in &graph.impls {
        transform_generic_bound_type_uses(db, impl_node.id.into(), &impl_node.generic_params)?;
        transform_where_predicate_type_uses(
            db,
            impl_node.id.into(),
            &impl_node.where_predicates,
            links,
        )?;
        insert_type_use(
            db,
            TypeUseRecord::impl_self(impl_node.id, impl_node.self_type),
        )?;
        if let Some(trait_type) = impl_node.trait_type {
            insert_type_use(db, TypeUseRecord::impl_trait(impl_node.id, trait_type))?;
        }
        for method in &impl_node.methods {
            transform_method_type_uses(db, method, links)?;
        }
        transform_assoc_const_type_uses(db, &impl_node.assoc_consts)?;
        transform_assoc_type_type_uses(db, &impl_node.assoc_types, links)?;
    }

    for const_node in &graph.consts {
        insert_type_use(
            db,
            TypeUseRecord::const_type(const_node.id, const_node.type_id),
        )?;
    }

    for static_node in &graph.statics {
        insert_type_use(
            db,
            TypeUseRecord::static_type(static_node.id, static_node.type_id),
        )?;
    }

    Ok(())
}

fn transform_method_type_uses(
    db: &impl PutRow,
    method: &syn_parser::parser::nodes::MethodNode,
    links: &ParamLinks,
) -> Result<(), TransformError> {
    transform_generic_bound_type_uses(db, method.id.into(), &method.generic_params)?;
    transform_where_predicate_type_uses(db, method.id.into(), &method.where_predicates, links)?;
    for (idx, param) in method.parameters.iter().enumerate() {
        insert_type_use(
            db,
            TypeUseRecord::method_param(method.id, param.type_id, idx),
        )?;
    }
    if let Some(return_type) = method.return_type {
        insert_type_use(db, TypeUseRecord::method_return(method.id, return_type))?;
    }
    Ok(())
}

fn transform_assoc_const_type_uses(
    db: &impl PutRow,
    consts: &[syn_parser::parser::nodes::AssocConstNode],
) -> Result<(), TransformError> {
    for node in consts {
        insert_type_use(db, TypeUseRecord::assoc_const_type(node.id, node.type_id))?;
    }
    Ok(())
}

fn transform_assoc_type_type_uses(
    db: &impl PutRow,
    types: &[syn_parser::parser::nodes::AssocTypeNode],
    links: &ParamLinks,
) -> Result<(), TransformError> {
    for node in types {
        let owner = GenericParamOwnerId::from(node.id);
        put_lifetime_bounds(db, owner.as_any(), &[], &node.bounds)?;
        for (bound_index, bound) in traits(&node.bounds) {
            insert_type_use(
                db,
                TypeUseRecord::associated_type_bound(node.id, bound, bound_index),
            )?;
        }
        transform_generic_bound_type_uses(db, owner, &node.generic_params)?;
        transform_where_predicate_type_uses(db, owner, &node.where_predicates, links)?;
        if let Some(type_id) = node.type_id {
            insert_type_use(db, TypeUseRecord::assoc_type_target(node.id, type_id))?;
        }
    }
    Ok(())
}

/// The types in the declarations of generic parameters: bounds, defaults, and the types of constants.
fn transform_generic_bound_type_uses(
    db: &impl PutRow,
    owner_id: GenericParamOwnerId,
    generic_params: &[GenericParamNode],
) -> Result<(), TransformError> {
    for (generic_param_index, generic_param) in generic_params.iter().enumerate() {
        let bounds = match &generic_param.kind {
            GenericParamKind::Type {
                bounds, default, ..
            } => {
                if let Some(default) = *default {
                    insert_type_use(
                        db,
                        TypeUseRecord::generic_param_default(generic_param.id, default),
                    )?;
                }
                bounds
            }
            GenericParamKind::Const { type_id, .. } => {
                insert_type_use(
                    db,
                    TypeUseRecord::const_param_type(generic_param.id, *type_id),
                )?;
                continue;
            }
            GenericParamKind::Lifetime { .. } => continue,
        };

        put_lifetime_bounds(db, generic_param.id.as_any(), &[], bounds)?;
        for (bound_idx, bound) in traits(bounds) {
            insert_type_use(
                db,
                TypeUseRecord::generic_bound(owner_id, bound, generic_param_index, bound_idx),
            )?;
            insert_type_use(
                db,
                TypeUseRecord::generic_param_bound(
                    generic_param.id,
                    owner_id,
                    bound,
                    generic_param_index,
                    bound_idx,
                ),
            )?;
        }
    }
    Ok(())
}

fn transform_where_predicate_type_uses(
    db: &impl PutRow,
    owner_id: GenericParamOwnerId,
    where_predicates: &[WherePredicate],
    links: &ParamLinks,
) -> Result<(), TransformError> {
    for (predicate_idx, predicate) in where_predicates.iter().enumerate() {
        let predicate = match predicate {
            WherePredicate::Type(predicate) => predicate,
            WherePredicate::Lifetime(predicate) => {
                put_lifetime_predicate(db, owner_id.as_any(), predicate_idx, predicate)?;
                continue;
            }
        };
        insert_type_use(
            db,
            TypeUseRecord::where_predicate_subject(
                owner_id,
                predicate.subject,
                predicate_idx,
                predicate.binder.clone(),
            ),
        )?;

        // The parameter can belong to the impl or trait around a method.
        let source = OrdinaryTypeSourceId::try_from(predicate.subject).ok();
        let bounded_param = source.and_then(|source| links.get(&source).copied());

        put_lifetime_bounds(db, owner_id.as_any(), &[predicate_idx], &predicate.bounds)?;
        for (bound_idx, bound) in traits(&predicate.bounds) {
            insert_type_use(
                db,
                TypeUseRecord::where_predicate_bound(owner_id, bound, predicate_idx, bound_idx),
            )?;
            if let Some(generic_param) = bounded_param {
                insert_type_use(
                    db,
                    TypeUseRecord::where_generic_param_bound(
                        generic_param,
                        owner_id,
                        bound,
                        predicate_idx,
                        bound_idx,
                    ),
                )?;
            }
        }
    }
    Ok(())
}

fn put_lifetime_predicate(
    db: &impl PutRow,
    owner_id: AnyNodeId,
    predicate_index: usize,
    LifetimeWherePredicate { lifetime, bounds }: &LifetimeWherePredicate,
) -> Result<(), TransformError> {
    let schema = LifetimePredicateSchema::SCHEMA;
    let row = BTreeMap::from([
        (schema.owner_id().to_string(), owner_id.to_cozo_uuid()),
        (
            schema.predicate_index().to_string(),
            DataValue::from(predicate_index as i64),
        ),
        (schema.lifetime().to_string(), lifetime.0.as_str().into()),
        (schema.bounds().to_string(), cozo_binder(bounds)),
    ]);
    db.put_row(schema.relation, row)
}

/// The traits in `bounds`, each with its place among all of them.
fn traits(bounds: &[Bound]) -> impl Iterator<Item = (usize, TraitTypeUseId)> {
    let bounds = bounds.iter().enumerate();
    bounds.filter_map(|(index, bound)| Some((index, bound.trait_id()?)))
}

/// See [`LifetimeBoundSchema`]. `place` is that of the list.
fn put_lifetime_bounds(
    db: &impl PutRow,
    owner_id: AnyNodeId,
    place: &[usize],
    bounds: &[Bound],
) -> Result<(), TransformError> {
    let schema = LifetimeBoundSchema::SCHEMA;
    for (index, bound) in bounds.iter().enumerate() {
        let LifetimeName(name) = match bound {
            Bound::Lifetime(name) => name,
            Bound::Trait(_) => continue,
            // The parser refuses it.
            Bound::Captures(_) => {
                let message = format!("`use<..>` in the bounds of {owner_id}");
                return Err(TransformError::Transformation(message));
            }
        };
        let row = BTreeMap::from([
            (schema.owner_id().to_string(), owner_id.to_cozo_uuid()),
            (
                schema.place().to_string(),
                int_list(&[place, &[index]].concat()),
            ),
            (schema.name().to_string(), DataValue::from(name.as_str())),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

fn insert_type_use(db: &impl PutRow, record: TypeUseRecord) -> Result<(), TransformError> {
    TypeUseSchema::insert_relation(
        db,
        DataValue::Uuid(UuidWrapper(record.id)),
        DataValue::Uuid(UuidWrapper(record.owner_id)),
        DataValue::Uuid(UuidWrapper(record.root_type_id)),
        record.role,
    )?;

    let type_use_id = DataValue::Uuid(UuidWrapper(record.id));
    match record.coordinate {
        TypeUseCoordinateRecord::None => {}
        TypeUseCoordinateRecord::ParamSlot { param_index } => {
            TypeUseSchema::insert_param_slot(db, type_use_id, param_index)?;
        }
        TypeUseCoordinateRecord::FieldSlot { field_index } => {
            TypeUseSchema::insert_field_slot(db, type_use_id, field_index)?;
        }
        TypeUseCoordinateRecord::TraitSuperSlot { supertrait_index } => {
            TypeUseSchema::insert_trait_super_slot(db, type_use_id, supertrait_index)?;
        }
        TypeUseCoordinateRecord::GenericBoundSlot {
            generic_param_index,
            bound_index,
        } => {
            TypeUseSchema::insert_generic_bound_slot(
                db,
                type_use_id,
                generic_param_index,
                bound_index,
            )?;
        }
        TypeUseCoordinateRecord::GenericParamBoundSlot {
            containing_owner_id,
            generic_param_index,
            bound_index,
        } => {
            TypeUseSchema::insert_generic_param_bound_slot(
                db,
                type_use_id,
                DataValue::Uuid(UuidWrapper(containing_owner_id)),
                generic_param_index,
                bound_index,
            )?;
        }
        TypeUseCoordinateRecord::WhereSubjectSlot {
            predicate_index,
            binder,
        } => {
            let binder = cozo_binder(&binder);
            TypeUseSchema::insert_where_subject_slot(db, type_use_id, predicate_index, binder)?;
        }
        TypeUseCoordinateRecord::WhereBoundSlot {
            predicate_index,
            bound_index,
        } => {
            TypeUseSchema::insert_where_bound_slot(db, type_use_id, predicate_index, bound_index)?;
        }
        TypeUseCoordinateRecord::WhereGenericParamBoundSlot {
            containing_owner_id,
            predicate_index,
            bound_index,
        } => {
            TypeUseSchema::insert_where_generic_param_bound_slot(
                db,
                type_use_id,
                DataValue::Uuid(UuidWrapper(containing_owner_id)),
                predicate_index,
                bound_index,
            )?;
        }
        TypeUseCoordinateRecord::AssociatedTypeBoundSlot { bound_index } => {
            TypeUseSchema::insert_associated_type_bound_slot(db, type_use_id, bound_index)?;
        }
    }

    Ok(())
}

fn any_node_uuid(id: AnyNodeId) -> Uuid {
    cozo_uuid(id.to_cozo_uuid())
}

fn cozo_uuid(value: DataValue) -> Uuid {
    let DataValue::Uuid(UuidWrapper(uuid)) = value else {
        panic!("type-use IDs must lower to Cozo UUIDs, got {value:?}");
    };
    uuid
}

fn deterministic_type_use_id(
    owner_id: Uuid,
    root_type_id: Uuid,
    role: TypeUseRole,
    coordinate: &TypeUseCoordinateRecord,
) -> Uuid {
    let payload = format!(
        "type_use:v1:{owner_id}:{root_type_id}:{}:{}",
        role.as_str(),
        coordinate.identity_fragment()
    );
    Uuid::new_v5(&PROJECT_NAMESPACE_UUID, payload.as_bytes())
}

impl TypeUseCoordinateRecord {
    fn identity_fragment(&self) -> String {
        match self {
            Self::None => "none".to_string(),
            Self::ParamSlot { param_index } => format!("param:{param_index}"),
            Self::FieldSlot { field_index } => format!("field:{field_index}"),
            Self::TraitSuperSlot { supertrait_index } => {
                format!("trait-super:{supertrait_index}")
            }
            Self::GenericBoundSlot {
                generic_param_index,
                bound_index,
            } => format!("generic-bound:{generic_param_index}:{bound_index}"),
            Self::GenericParamBoundSlot {
                containing_owner_id,
                generic_param_index,
                bound_index,
            } => {
                format!(
                    "generic-param-bound:{containing_owner_id}:{generic_param_index}:{bound_index}"
                )
            }
            // One item cannot have two predicates with the same number.
            Self::WhereSubjectSlot {
                predicate_index, ..
            } => {
                format!("where-subject:{predicate_index}")
            }
            Self::WhereBoundSlot {
                predicate_index,
                bound_index,
            } => format!("where-bound:{predicate_index}:{bound_index}"),
            Self::WhereGenericParamBoundSlot {
                containing_owner_id,
                predicate_index,
                bound_index,
            } => format!(
                "where-generic-param-bound:{containing_owner_id}:{predicate_index}:{bound_index}"
            ),
            Self::AssociatedTypeBoundSlot { bound_index } => {
                format!("associated-type-bound:{bound_index}")
            }
        }
    }
}
