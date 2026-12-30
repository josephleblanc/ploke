use cozo::{DataValue, UuidWrapper};
use ploke_core::{IdTrait, PROJECT_NAMESPACE_UUID};
use std::collections::{BTreeMap, HashMap};
use syn_parser::parser::{
    graph::CodeGraph,
    nodes::{
        AnyTypeId, AsAnyNodeId, AssocConstNodeId, AssocTypeNodeId, ConstNodeId, FieldNodeId,
        FunctionNodeId, GenericParamNodeId, GenericParamOwnerId, ImplNodeId, MethodNodeId,
        NamedTypeId, StaticNodeId, ToCozoUuid, TraitNodeId, TypeAliasNodeId, TypeDefNode,
        TypeUseOwnerId,
    },
    type_nodes::{
        AssocValue, Bound, GenericArg, GenericArgs, NamedTypeNode, Polarity, SegmentArgs, TypeNode,
    },
    type_slots::{OrdinaryTypeUseId, TraitTypeUseId},
    types::{GenericParamKind, GenericParamNode, TypeWherePredicate, WherePredicate},
};
use uuid::Uuid;

use crate::{
    error::TransformError,
    schema::{
        edges::{Modifiers, TypeContainsSchema, TypeUseSchema},
        secondary_nodes::LifetimeBoundSchema,
        types::TypeArgumentSchema,
    },
    transform::PutRow,
};

// Cross-pipeline coverage note:
// `ploke_test_utils::type_shape_matrix` names the corpus-backed TypeNode
// structures that must survive this transform into `type_use`, `type_contains`,
// and `type_relation` rows before DB/RAG/TUI tests consume them. Keep new
// containment kinds or root roles reflected there instead of adding ad hoc
// downstream-only expectations.

#[derive(Debug, Clone, Copy)]
enum TypeUseRole {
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
    WherePredicateSubject,
    WherePredicateBound,
    WhereGenericParamBound,
}

impl TypeUseRole {
    fn as_str(self) -> &'static str {
        match self {
            Self::FunctionParam => "FunctionParam",
            Self::FunctionReturn => "FunctionReturn",
            Self::MethodParam => "MethodParam",
            Self::MethodReturn => "MethodReturn",
            Self::FieldType => "FieldType",
            Self::TypeAliasTarget => "TypeAliasTarget",
            Self::ImplSelf => "ImplSelf",
            Self::ImplTrait => "ImplTrait",
            Self::TraitSuper => "TraitSuper",
            Self::AssociatedTypeBound => "AssociatedTypeBound",
            Self::ConstType => "ConstType",
            Self::StaticType => "StaticType",
            Self::GenericBound => "GenericBound",
            Self::GenericParamBound => "GenericParamBound",
            Self::WherePredicateSubject => "WherePredicateSubject",
            Self::WherePredicateBound => "WherePredicateBound",
            Self::WhereGenericParamBound => "WhereGenericParamBound",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum TypeContainmentKind {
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

impl TypeContainmentKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Argument => "Argument",
            Self::Element => "Element",
            Self::Referenced => "Referenced",
            Self::Pointee => "Pointee",
            Self::TraitBound => "TraitBound",
            Self::QualifiedSelf => "QualifiedSelf",
            Self::QualifiedTrait => "QualifiedTrait",
            Self::Inner => "Inner",
            Self::FunctionParam => "FunctionParam",
            Self::FunctionReturn => "FunctionReturn",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum ArgumentKind {
    Lifetime,
    Type,
    Const,
    AssocType,
    AssocConst,
    AssocBounds,
    FunctionParam,
    FunctionReturn,
}

impl ArgumentKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Lifetime => "Lifetime",
            Self::Type => "Type",
            Self::Const => "Const",
            Self::AssocType => "AssocType",
            Self::AssocConst => "AssocConst",
            Self::AssocBounds => "AssocBounds",
            Self::FunctionParam => "FunctionParam",
            Self::FunctionReturn => "FunctionReturn",
        }
    }
}

/// A row of `type_argument`, and the type for `type_contains`.
struct ArgumentRow<'a> {
    kind: ArgumentKind,
    name: Option<&'a str>,
    own_args: Option<&'a str>,
    value: Option<&'a str>,
    child: Option<OrdinaryTypeUseId>,
}

impl<'a> ArgumentRow<'a> {
    fn new(kind: ArgumentKind) -> Self {
        Self {
            kind,
            name: None,
            own_args: None,
            value: None,
            child: None,
        }
    }

    fn of(arg: &'a GenericArg) -> Self {
        let mut row = match arg {
            GenericArg::Lifetime(name) => Self {
                name: Some(name),
                ..Self::new(ArgumentKind::Lifetime)
            },
            GenericArg::Type(_) => Self::new(ArgumentKind::Type),
            GenericArg::Const(value) => Self {
                value: Some(value),
                ..Self::new(ArgumentKind::Const)
            },
            GenericArg::Assoc {
                name,
                own_args,
                value,
            } => {
                let (kind, value) = match value {
                    AssocValue::Type(_) => (ArgumentKind::AssocType, None),
                    AssocValue::Const(value) => (ArgumentKind::AssocConst, Some(value.as_str())),
                    AssocValue::Bounds(_) => (ArgumentKind::AssocBounds, None),
                };
                Self {
                    name: Some(name),
                    own_args: own_args.as_deref(),
                    value,
                    ..Self::new(kind)
                }
            }
        };
        row.child = arg.type_id();
        row
    }
}

#[derive(Debug, Clone)]
struct TypeUseRecord {
    id: Uuid,
    owner_id: Uuid,
    root_type_id: Uuid,
    role: TypeUseRole,
    coordinate: TypeUseCoordinateRecord,
    is_tilde_const: bool,
    polarity: Option<Polarity>,
    for_lifetimes: Vec<String>,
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
        associated_type_index: usize,
        associated_type_name: String,
        bound_index: usize,
    },
}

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

    fn trait_super(owner_id: TraitNodeId, bound: &Bound, supertrait_index: usize) -> Self {
        Self::of_bound(
            owner_id,
            bound,
            TypeUseRole::TraitSuper,
            TypeUseCoordinateRecord::TraitSuperSlot { supertrait_index },
        )
    }

    fn associated_type_bound(
        owner_id: TraitNodeId,
        bound: &Bound,
        associated_type_index: usize,
        associated_type_name: impl Into<String>,
        bound_index: usize,
    ) -> Self {
        Self::of_bound(
            owner_id,
            bound,
            TypeUseRole::AssociatedTypeBound,
            TypeUseCoordinateRecord::AssociatedTypeBoundSlot {
                associated_type_index,
                associated_type_name: associated_type_name.into(),
                bound_index,
            },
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

    fn assoc_const_type(owner_id: AssocConstNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::ConstType,
            TypeUseCoordinateRecord::None,
        )
    }

    fn assoc_type_value(owner_id: AssocTypeNodeId, root_type_id: OrdinaryTypeUseId) -> Self {
        Self::new(
            owner_id,
            root_type_id,
            TypeUseRole::TypeAliasTarget,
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
        bound: &Bound,
        generic_param_index: usize,
        bound_index: usize,
    ) -> Self {
        Self::of_bound(
            owner_id,
            bound,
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
        bound: &Bound,
        generic_param_index: usize,
        bound_index: usize,
    ) -> Self {
        let containing_owner_id = containing_owner_id.as_any().uuid();
        Self::of_bound(
            generic_param_id,
            bound,
            TypeUseRole::GenericParamBound,
            TypeUseCoordinateRecord::GenericParamBoundSlot {
                containing_owner_id,
                generic_param_index,
                bound_index,
            },
        )
    }

    fn where_predicate_subject(
        owner_id: GenericParamOwnerId,
        predicate: &TypeWherePredicate,
        predicate_index: usize,
    ) -> Self {
        let record = Self::new(
            owner_id,
            predicate.subject,
            TypeUseRole::WherePredicateSubject,
            TypeUseCoordinateRecord::WhereSubjectSlot { predicate_index },
        );
        Self {
            for_lifetimes: predicate.for_lifetimes.clone(),
            ..record
        }
    }

    fn where_predicate_bound(
        owner_id: GenericParamOwnerId,
        bound: &Bound,
        predicate_index: usize,
        bound_index: usize,
    ) -> Self {
        Self::of_bound(
            owner_id,
            bound,
            TypeUseRole::WherePredicateBound,
            TypeUseCoordinateRecord::WhereBoundSlot {
                predicate_index,
                bound_index,
            },
        )
    }

    fn where_generic_param_bound(
        generic_param_id: GenericParamNodeId,
        containing_owner_id: GenericParamOwnerId,
        bound: &Bound,
        predicate_index: usize,
        bound_index: usize,
    ) -> Self {
        let containing_owner_id = containing_owner_id.as_any().uuid();
        Self::of_bound(
            generic_param_id,
            bound,
            TypeUseRole::WhereGenericParamBound,
            TypeUseCoordinateRecord::WhereGenericParamBoundSlot {
                containing_owner_id,
                predicate_index,
                bound_index,
            },
        )
    }

    fn new(
        owner_id: impl Into<TypeUseOwnerId>,
        root_type_id: impl Into<AnyTypeId>,
        role: TypeUseRole,
        coordinate: TypeUseCoordinateRecord,
    ) -> Self {
        let owner_id = owner_id.into().as_any().uuid();
        let root_type_id = root_type_id.into().uuid();
        let id = deterministic_type_use_id(owner_id, root_type_id, role, &coordinate);
        Self {
            id,
            owner_id,
            root_type_id,
            role,
            coordinate,
            is_tilde_const: false,
            polarity: None,
            for_lifetimes: Vec::new(),
        }
    }

    fn of_bound(
        owner_id: impl Into<TypeUseOwnerId>,
        bound: &Bound,
        role: TypeUseRole,
        coordinate: TypeUseCoordinateRecord,
    ) -> Self {
        let Bound {
            is_tilde_const,
            polarity,
            for_lifetimes,
            trait_ref,
        } = bound;
        Self {
            is_tilde_const: *is_tilde_const,
            polarity: Some(*polarity),
            for_lifetimes: for_lifetimes.clone(),
            ..Self::new(owner_id, *trait_ref, role, coordinate)
        }
    }
}

pub(super) fn transform_type_graph_edges(
    db: &impl PutRow,
    graph: &CodeGraph,
) -> Result<(), TransformError> {
    transform_type_uses(db, graph)?;
    transform_type_contains(db, &graph.type_graph)?;
    Ok(())
}

type NamedTypes<'a> = HashMap<NamedTypeId, &'a NamedTypeNode>;

fn transform_type_uses(db: &impl PutRow, graph: &CodeGraph) -> Result<(), TransformError> {
    let named = graph.type_graph.iter().filter_map(|node| match node {
        TypeNode::Named(node) => Some((node.id(), node)),
        _ => None,
    });
    let named: NamedTypes<'_> = named.collect();
    for function in &graph.functions {
        transform_generic_bound_type_uses(db, function.id.into(), &function.generic_params)?;
        transform_where_predicate_type_uses(
            db,
            function.id.into(),
            &function.generic_params,
            &function.where_predicates,
            &named,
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
                    &node.generic_params,
                    &node.where_predicates,
                    &named,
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
                    &node.generic_params,
                    &node.where_predicates,
                    &named,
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
                    &node.generic_params,
                    &node.where_predicates,
                    &named,
                )?;
                insert_type_use(db, TypeUseRecord::type_alias_target(node.id, node.type_id))?;
            }
            TypeDefNode::Union(node) => {
                transform_generic_bound_type_uses(db, node.id.into(), &node.generic_params)?;
                transform_where_predicate_type_uses(
                    db,
                    node.id.into(),
                    &node.generic_params,
                    &node.where_predicates,
                    &named,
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
            &trait_node.generic_params,
            &trait_node.where_predicates,
            &named,
        )?;
        let place = (LifetimeBoundKind::TraitSuper, 0);
        let lifetimes = &trait_node.super_lifetimes;
        insert_lifetime_bounds(db, trait_node.id.into(), place, None, lifetimes)?;
        for (idx, super_trait) in trait_node.super_traits.iter().enumerate() {
            insert_type_use(
                db,
                TypeUseRecord::trait_super(trait_node.id, super_trait, idx),
            )?;
        }
        for bound in &trait_node.associated_type_bounds {
            insert_type_use(
                db,
                TypeUseRecord::associated_type_bound(
                    trait_node.id,
                    &bound.bound,
                    bound.associated_type_index,
                    &bound.associated_type_name,
                    bound.bound_index,
                ),
            )?;
        }
        for method in &trait_node.methods {
            transform_method_type_uses(db, method, &named)?;
        }
        transform_assoc_const_type_uses(db, &trait_node.assoc_consts)?;
        transform_assoc_type_type_uses(db, &trait_node.assoc_types, &named)?;
    }

    for impl_node in &graph.impls {
        transform_generic_bound_type_uses(db, impl_node.id.into(), &impl_node.generic_params)?;
        transform_where_predicate_type_uses(
            db,
            impl_node.id.into(),
            &impl_node.generic_params,
            &impl_node.where_predicates,
            &named,
        )?;
        insert_type_use(
            db,
            TypeUseRecord::impl_self(impl_node.id, impl_node.self_type),
        )?;
        if let Some(trait_type) = impl_node.trait_type {
            insert_type_use(db, TypeUseRecord::impl_trait(impl_node.id, trait_type))?;
        }
        for method in &impl_node.methods {
            transform_method_type_uses(db, method, &named)?;
        }
        transform_assoc_const_type_uses(db, &impl_node.assoc_consts)?;
        transform_assoc_type_type_uses(db, &impl_node.assoc_types, &named)?;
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
    named: &NamedTypes<'_>,
) -> Result<(), TransformError> {
    transform_generic_bound_type_uses(db, method.id.into(), &method.generic_params)?;
    transform_where_predicate_type_uses(
        db,
        method.id.into(),
        &method.generic_params,
        &method.where_predicates,
        named,
    )?;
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
    named: &NamedTypes<'_>,
) -> Result<(), TransformError> {
    for node in types {
        let owner = GenericParamOwnerId::from(node.id);
        let place = (LifetimeBoundKind::AssocType, 0);
        insert_lifetime_bounds(db, owner, place, None, &node.lifetimes)?;
        transform_generic_bound_type_uses(db, owner, &node.generic_params)?;
        transform_where_predicate_type_uses(
            db,
            owner,
            &node.generic_params,
            &node.where_predicates,
            named,
        )?;
        if let Some(type_id) = node.type_id {
            insert_type_use(db, TypeUseRecord::assoc_type_value(node.id, type_id))?;
        }
    }
    Ok(())
}

fn transform_generic_bound_type_uses(
    db: &impl PutRow,
    owner_id: GenericParamOwnerId,
    generic_params: &[GenericParamNode],
) -> Result<(), TransformError> {
    for (generic_param_index, generic_param) in generic_params.iter().enumerate() {
        let GenericParamKind::Type {
            bounds, lifetimes, ..
        } = &generic_param.kind
        else {
            continue;
        };
        let place = (LifetimeBoundKind::GenericParam, generic_param_index);
        insert_lifetime_bounds(db, owner_id, place, None, lifetimes)?;

        for (bound_idx, bound) in bounds.iter().enumerate() {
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
    generic_params: &[GenericParamNode],
    where_predicates: &[WherePredicate],
    named: &NamedTypes<'_>,
) -> Result<(), TransformError> {
    for (predicate_idx, predicate) in where_predicates.iter().enumerate() {
        let predicate = match predicate {
            WherePredicate::Type(predicate) => predicate,
            WherePredicate::Lifetime { lifetime, bounds } => {
                let place = (LifetimeBoundKind::WhereLifetime, predicate_idx);
                insert_lifetime_bounds(db, owner_id, place, Some(lifetime), bounds)?;
                continue;
            }
        };
        let place = (LifetimeBoundKind::WhereType, predicate_idx);
        insert_lifetime_bounds(db, owner_id, place, None, &predicate.lifetimes)?;
        insert_type_use(
            db,
            TypeUseRecord::where_predicate_subject(owner_id, predicate, predicate_idx),
        )?;

        let direct_type_param_owner =
            direct_type_param_subject(predicate.subject, generic_params, named);

        for (bound_idx, bound) in predicate.bounds.iter().enumerate() {
            insert_type_use(
                db,
                TypeUseRecord::where_predicate_bound(owner_id, bound, predicate_idx, bound_idx),
            )?;
            if let Some(generic_param) = direct_type_param_owner {
                insert_type_use(
                    db,
                    TypeUseRecord::where_generic_param_bound(
                        generic_param.id,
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

/// Where a lifetime bound is written.
#[derive(Debug, Clone, Copy)]
enum LifetimeBoundKind {
    /// `<T: 'a>`, with the index of the parameter.
    GenericParam,
    /// `where T: 'a`, with the index of the predicate. `T` is the `WherePredicateSubject` at the same index.
    WhereType,
    /// `where 'a: 'b`, with the index of the predicate and `a` as the subject.
    WhereLifetime,
    /// `trait X: 'a`.
    TraitSuper,
    /// `type X: 'a`.
    AssocType,
}

impl LifetimeBoundKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::GenericParam => "GenericParam",
            Self::WhereType => "WhereType",
            Self::WhereLifetime => "WhereLifetime",
            Self::TraitSuper => "TraitSuper",
            Self::AssocType => "AssocType",
        }
    }
}

fn insert_lifetime_bounds(
    db: &impl PutRow,
    owner_id: GenericParamOwnerId,
    (kind, index): (LifetimeBoundKind, usize),
    subject: Option<&str>,
    lifetimes: &[String],
) -> Result<(), TransformError> {
    let schema = LifetimeBoundSchema::SCHEMA;
    let subject = subject.map_or(DataValue::Null, DataValue::from);
    for (position, lifetime) in lifetimes.iter().enumerate() {
        let row = BTreeMap::from([
            (
                schema.owner_id().to_string(),
                owner_id.as_any().to_cozo_uuid(),
            ),
            (schema.kind().to_string(), kind.as_str().into()),
            (schema.index().to_string(), (index as i64).into()),
            (schema.position().to_string(), (position as i64).into()),
            (schema.lifetime().to_string(), lifetime.as_str().into()),
            (schema.subject().to_string(), subject.clone()),
        ]);
        db.put_row(schema.relation, row)?;
    }
    Ok(())
}

fn direct_type_param_subject<'a>(
    subject: syn_parser::parser::type_slots::OrdinaryTypeUseId,
    generic_params: &'a [GenericParamNode],
    named: &NamedTypes<'_>,
) -> Option<&'a GenericParamNode> {
    let syn_parser::parser::type_slots::OrdinaryTypeUseId::Named(subject_id) = subject else {
        return None;
    };

    let subject_node = named.get(&subject_id)?;

    if subject_node.qualifier.is_some()
        || !subject_node.args.is_empty()
        || subject_node.path.len() != 1
    {
        return None;
    }

    generic_params.iter().find(|param| {
        matches!(
            &param.kind,
            GenericParamKind::Type { name, .. } if name == &subject_node.path[0]
        )
    })
}

fn insert_type_use(db: &impl PutRow, record: TypeUseRecord) -> Result<(), TransformError> {
    TypeUseSchema::insert_relation(
        db,
        DataValue::Uuid(UuidWrapper(record.id)),
        DataValue::Uuid(UuidWrapper(record.owner_id)),
        DataValue::Uuid(UuidWrapper(record.root_type_id)),
        record.role.as_str(),
        Modifiers {
            is_tilde_const: record.is_tilde_const,
            polarity: record.polarity,
            for_lifetimes: &record.for_lifetimes,
        },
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
        TypeUseCoordinateRecord::WhereSubjectSlot { predicate_index } => {
            TypeUseSchema::insert_where_subject_slot(db, type_use_id, predicate_index)?;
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
        TypeUseCoordinateRecord::AssociatedTypeBoundSlot {
            associated_type_index,
            associated_type_name,
            bound_index,
        } => {
            TypeUseSchema::insert_associated_type_bound_slot(
                db,
                type_use_id,
                associated_type_index,
                &associated_type_name,
                bound_index,
            )?;
        }
    }

    Ok(())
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
            Self::WhereSubjectSlot { predicate_index } => {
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
            Self::AssociatedTypeBoundSlot {
                associated_type_index,
                associated_type_name,
                bound_index,
            } => format!(
                "associated-type-bound:{associated_type_index}:{associated_type_name}:{bound_index}"
            ),
        }
    }
}

fn transform_type_contains(
    db: &impl PutRow,
    type_nodes: &[TypeNode],
) -> Result<(), TransformError> {
    for type_node in type_nodes {
        match type_node {
            TypeNode::Named(node) => {
                if let Some(qualifier) = &node.qualifier {
                    insert_type_contains(
                        db,
                        node.id(),
                        qualifier.self_type,
                        TypeContainmentKind::QualifiedSelf,
                        None,
                    )?;
                    if let Some(of_trait) = qualifier.of_trait {
                        insert_type_contains(
                            db,
                            node.id(),
                            of_trait,
                            TypeContainmentKind::QualifiedTrait,
                            None,
                        )?;
                    }
                }
                insert_arguments(db, node.id().into(), &node.args)?;
            }
            TypeNode::Reference(node) => {
                insert_type_contains(
                    db,
                    node.id(),
                    node.referenced,
                    TypeContainmentKind::Referenced,
                    None,
                )?;
            }
            TypeNode::Slice(node) => {
                insert_type_contains(
                    db,
                    node.id(),
                    node.element,
                    TypeContainmentKind::Element,
                    None,
                )?;
            }
            TypeNode::Array(node) => {
                insert_type_contains(
                    db,
                    node.id(),
                    node.element,
                    TypeContainmentKind::Element,
                    None,
                )?;
            }
            TypeNode::Tuple(node) => {
                for (idx, child) in node.elements.iter().copied().enumerate() {
                    insert_type_contains(
                        db,
                        node.id(),
                        child,
                        TypeContainmentKind::Element,
                        Some(idx),
                    )?;
                }
            }
            TypeNode::Function(node) => {
                for (idx, child) in node.parameters.iter().copied().enumerate() {
                    insert_type_contains(
                        db,
                        node.id(),
                        child,
                        TypeContainmentKind::FunctionParam,
                        Some(idx),
                    )?;
                }
                if let Some(return_type) = node.return_type {
                    insert_type_contains(
                        db,
                        node.id(),
                        return_type,
                        TypeContainmentKind::FunctionReturn,
                        None,
                    )?;
                }
            }
            TypeNode::Never(_) | TypeNode::Inferred(_) | TypeNode::Macro(_) => {}
            TypeNode::RawPointer(node) => {
                insert_type_contains(
                    db,
                    node.id(),
                    node.pointee,
                    TypeContainmentKind::Pointee,
                    None,
                )?;
            }
            TypeNode::TraitObject(node) => {
                insert_bounds(db, node.id().into(), &node.bounds)?;
            }
            TypeNode::ImplTrait(node) => {
                insert_bounds(db, node.id().into(), &node.bounds)?;
            }
            TypeNode::TraitRef(node) => {
                insert_arguments(db, node.id().into(), &node.args)?;
            }
            TypeNode::Paren(node) => {
                insert_type_contains(db, node.id(), node.inner, TypeContainmentKind::Inner, None)?;
            }
        }
    }
    Ok(())
}

fn insert_arguments(
    db: &impl PutRow,
    type_id: AnyTypeId,
    args: &[SegmentArgs],
) -> Result<(), TransformError> {
    let mut position = 0;
    let mut insert = |segment: usize, row: ArgumentRow<'_>| {
        if let Some(child) = row.child {
            let kind = match row.kind {
                ArgumentKind::FunctionParam => TypeContainmentKind::FunctionParam,
                ArgumentKind::FunctionReturn => TypeContainmentKind::FunctionReturn,
                ArgumentKind::Type
                | ArgumentKind::AssocType
                | ArgumentKind::AssocBounds
                // These two have no type inside
                | ArgumentKind::Lifetime
                | ArgumentKind::Const
                | ArgumentKind::AssocConst => TypeContainmentKind::Argument,
            };
            insert_type_contains(db, type_id, child, kind, Some(position))?;
        }
        let schema = TypeArgumentSchema::SCHEMA;
        let text = |text: Option<&str>| text.map_or(DataValue::Null, DataValue::from);
        let row = [
            (schema.type_id(), type_id.to_cozo_uuid()),
            (schema.position(), DataValue::from(position as i64)),
            (schema.segment(), DataValue::from(segment as i64)),
            (schema.kind(), DataValue::from(row.kind.as_str())),
            (schema.name(), text(row.name)),
            (schema.own_args(), text(row.own_args)),
            (schema.value(), text(row.value)),
        ];
        position += 1;
        let row = row.map(|(column, value)| (column.to_string(), value));
        db.put_row(schema.relation, BTreeMap::from(row))
    };
    for SegmentArgs { segment, args } in args {
        match args {
            GenericArgs::Angle(args) => {
                for arg in args {
                    insert(*segment, ArgumentRow::of(arg))?;
                }
            }
            GenericArgs::Fn { inputs, output } => {
                let inputs = inputs.iter().map(|id| (ArgumentKind::FunctionParam, id));
                let output = output.iter().map(|id| (ArgumentKind::FunctionReturn, id));
                for (kind, id) in inputs.chain(output) {
                    let child = Some(*id);
                    insert(
                        *segment,
                        ArgumentRow {
                            child,
                            ..ArgumentRow::new(kind)
                        },
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn insert_type_contains(
    db: &impl PutRow,
    parent_type_id: impl Into<AnyTypeId>,
    child_type_id: impl Into<AnyTypeId>,
    kind: TypeContainmentKind,
    position: Option<usize>,
) -> Result<(), TransformError> {
    TypeContainsSchema::insert_relation(
        db,
        parent_type_id.into().to_cozo_uuid(),
        child_type_id.into().to_cozo_uuid(),
        kind.as_str(),
        position,
        Modifiers::default(),
    )
}

fn insert_bounds(
    db: &impl PutRow,
    type_id: AnyTypeId,
    bounds: &[Bound],
) -> Result<(), TransformError> {
    for (position, bound) in bounds.iter().enumerate() {
        TypeContainsSchema::insert_relation(
            db,
            type_id.to_cozo_uuid(),
            bound.trait_ref.to_cozo_uuid(),
            TypeContainmentKind::TraitBound.as_str(),
            Some(position),
            bound.into(),
        )?;
    }
    Ok(())
}
