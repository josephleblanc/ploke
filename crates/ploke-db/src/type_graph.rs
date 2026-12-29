use serde::{Deserialize, Serialize};
use uuid::Uuid;

use std::collections::{BTreeMap, BTreeSet};

use cozo::{DataValue, Num, ScriptMutability, UuidWrapper};

use crate::{
    Database, DbError,
    database::{to_string, to_uuid},
    multi_embedding::db_ext::READ_LINKS_ONCE,
};

pub(crate) mod fixed_rules;
mod reach;

use reach::{OwnerTarget, TargetUser, TypeReach};

pub use ploke_transform::schema::edges::TypeUseRole;
pub use syn_parser::parser::type_nodes::TypeContainmentKind;

fn role_of(value: &DataValue) -> Result<TypeUseRole, DbError> {
    let name = to_string(value)?;
    TypeUseRole::from_name(&name)
        .ok_or_else(|| DbError::Cozo(format!("unknown type-use role {name:?}")))
}

fn containment_of(value: &DataValue) -> Result<TypeContainmentKind, DbError> {
    let name = to_string(value)?;
    TypeContainmentKind::from_name(&name)
        .ok_or_else(|| DbError::Cozo(format!("unknown type-containment kind {name:?}")))
}

/// Source coordinate for a direct root type use.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TypeUseCoordinate {
    None,
    ParamSlot {
        param_index: u32,
    },
    FieldSlot {
        field_index: u32,
    },
    TraitSuperSlot {
        supertrait_index: u32,
    },
    GenericBoundSlot {
        generic_param_index: u32,
        bound_index: u32,
    },
    GenericParamBoundSlot {
        containing_owner_id: Uuid,
        generic_param_index: u32,
        bound_index: u32,
    },
    WhereSubjectSlot {
        predicate_index: u32,
    },
    WhereBoundSlot {
        predicate_index: u32,
        bound_index: u32,
    },
    WhereGenericParamBoundSlot {
        containing_owner_id: Uuid,
        predicate_index: u32,
        bound_index: u32,
    },
    AssociatedTypeBoundSlot {
        bound_index: u32,
    },
}

/// A direct edge from a code-graph owner to the root structural type used in a
/// syntactic source coordinate.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeUseRoot {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub root_type_id: Uuid,
    pub role: TypeUseRole,
    pub coordinate: TypeUseCoordinate,
}

/// A normalized containment edge for traversing complex structural types.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeContainmentEdge {
    pub parent_type_id: Uuid,
    pub child_type_id: Uuid,
    pub kind: TypeContainmentKind,
    /// The index in the list that the child is part of, and nothing if there is only one child of the kind.
    /// In the arguments of a path: the index of the segment, then that of the argument.
    pub place: Vec<u32>,
}

/// Semantic resolution family for a terminal structural type source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TypeRelationKind {
    Ordinary,
    Trait,
}

impl TypeRelationKind {
    fn from_str(value: &str) -> Result<Self, DbError> {
        match value {
            "Ordinary" => Ok(Self::Ordinary),
            "Trait" => Ok(Self::Trait),
            other => Err(DbError::Cozo(format!(
                "unknown type-relation kind {other:?}"
            ))),
        }
    }
}

/// Resolved type-definition target reachable from a code-graph owner's type
/// use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeTargetPath {
    pub type_use_id: Uuid,
    pub owner_id: Uuid,
    pub root_type_id: Uuid,
    pub terminal_type_id: Uuid,
    pub target_id: Uuid,
    pub relation_kind: TypeRelationKind,
    pub depth: u32,
}

/// Code-graph owner related to another owner through a shared resolved type
/// definition.
///
/// `origin_depth` and `related_depth` are measured from each owner's root type
/// use to the terminal type source that resolved to `shared_target_id`.
/// `distance` is the sum of those depths. This gives retrieval code a first
/// structural ranking signal: exact root matches are closer than matches found
/// only through nested generic arguments, tuple elements, references, or trait
/// object children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeRelatedOwner {
    pub origin_owner_id: Uuid,
    pub related_owner_id: Uuid,
    pub shared_target_id: Uuid,
    pub relation_kind: TypeRelationKind,
    pub origin_depth: u32,
    pub related_depth: u32,
    pub distance: u32,
}

/// Starting point for type-context expansion.
///
/// `Owner` starts from a code-graph owner that has one or more root type-use
/// slots. `Target` starts from a resolved definition node such as a struct,
/// enum, trait, type alias, or type generic parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TypeContextSeed {
    Owner(Uuid),
    Target(Uuid),
}

/// Why a candidate was returned by [`Database::expand_type_context`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum TypeContextRelation {
    SameResolvedType,
    UsesTypeNested,
    TypeDefinitionImpact,
    ImplOfTrait,
    ImplSelfType,
    AliasExpansion,
    TraitBound,
    IteratorSurface,
    ConstGenericAlias,
}

/// Code or type context reachable from a type-context seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeContextCandidate {
    pub node_id: Uuid,
    pub relation: TypeContextRelation,
    pub distance: u32,
}

/// Controls for type-context expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeContextOptions {
    pub include_nested: bool,
    pub include_impls: bool,
    pub include_traits: bool,
    pub max_distance: u32,
}

impl Default for TypeContextOptions {
    fn default() -> Self {
        Self {
            include_nested: true,
            include_impls: true,
            include_traits: true,
            max_distance: 8,
        }
    }
}

impl Database {
    /// Returns all root structural type uses attached directly to `owner_id`.
    pub fn type_uses_for_owner(&self, owner_id: Uuid) -> Result<Vec<TypeUseRoot>, DbError> {
        let mut params = BTreeMap::new();
        params.insert(
            "owner_id".to_string(),
            DataValue::Uuid(UuidWrapper(owner_id)),
        );

        let rows = self.run_script(
            r#"?[type_use_id, owner_id, root_type_id, role] :=
                owner_id = $owner_id,
                *type_use { owner_id, id: type_use_id, root_type_id, role @ 'NOW' }"#,
            params,
            ScriptMutability::Immutable,
        )?;

        rows.rows
            .iter()
            .map(|row| {
                let id = to_uuid(&row[0])?;
                let role = role_of(&row[3])?;
                Ok(TypeUseRoot {
                    id,
                    owner_id: to_uuid(&row[1])?,
                    root_type_id: to_uuid(&row[2])?,
                    role,
                    coordinate: self.type_use_coordinate(id, role)?,
                })
            })
            .collect()
    }

    fn type_use_coordinate(
        &self,
        type_use_id: Uuid,
        role: TypeUseRole,
    ) -> Result<TypeUseCoordinate, DbError> {
        match role {
            TypeUseRole::FunctionParam | TypeUseRole::MethodParam => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_param_slot",
                    "param_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::ParamSlot {
                    param_index: required_index(&row[0])?,
                })
            }
            TypeUseRole::FieldType => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_field_slot",
                    "field_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::FieldSlot {
                    field_index: required_index(&row[0])?,
                })
            }
            TypeUseRole::TraitSuper => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_trait_super_slot",
                    "supertrait_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::TraitSuperSlot {
                    supertrait_index: required_index(&row[0])?,
                })
            }
            TypeUseRole::GenericBound => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_generic_bound_slot",
                    "generic_param_index, bound_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::GenericBoundSlot {
                    generic_param_index: required_index(&row[0])?,
                    bound_index: required_index(&row[1])?,
                })
            }
            TypeUseRole::GenericParamBound => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_generic_param_bound_slot",
                    "containing_owner_id, generic_param_index, bound_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::GenericParamBoundSlot {
                    containing_owner_id: to_uuid(&row[0])?,
                    generic_param_index: required_index(&row[1])?,
                    bound_index: required_index(&row[2])?,
                })
            }
            TypeUseRole::WherePredicateSubject => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_where_subject_slot",
                    "predicate_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::WhereSubjectSlot {
                    predicate_index: required_index(&row[0])?,
                })
            }
            TypeUseRole::WherePredicateBound => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_where_bound_slot",
                    "predicate_index, bound_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::WhereBoundSlot {
                    predicate_index: required_index(&row[0])?,
                    bound_index: required_index(&row[1])?,
                })
            }
            TypeUseRole::WhereGenericParamBound => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_where_generic_param_bound_slot",
                    "containing_owner_id, predicate_index, bound_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::WhereGenericParamBoundSlot {
                    containing_owner_id: to_uuid(&row[0])?,
                    predicate_index: required_index(&row[1])?,
                    bound_index: required_index(&row[2])?,
                })
            }
            TypeUseRole::AssociatedTypeBound => {
                let row = self.one_coordinate_row(
                    type_use_id,
                    "type_use_associated_type_bound_slot",
                    "bound_index",
                    role,
                )?;
                Ok(TypeUseCoordinate::AssociatedTypeBoundSlot {
                    bound_index: required_index(&row[0])?,
                })
            }
            TypeUseRole::FunctionReturn
            | TypeUseRole::MethodReturn
            | TypeUseRole::TypeAliasTarget
            | TypeUseRole::ImplSelf
            | TypeUseRole::ImplTrait
            | TypeUseRole::ConstType
            | TypeUseRole::StaticType
            | TypeUseRole::GenericParamDefault
            | TypeUseRole::ConstParamType => Ok(TypeUseCoordinate::None),
        }
    }

    fn one_coordinate_row(
        &self,
        type_use_id: Uuid,
        relation: &str,
        fields: &str,
        role: TypeUseRole,
    ) -> Result<Vec<DataValue>, DbError> {
        let mut params = BTreeMap::new();
        params.insert(
            "type_use_id".to_string(),
            DataValue::Uuid(UuidWrapper(type_use_id)),
        );

        let script = format!(
            r#"?[{fields}] :=
                type_use_id = $type_use_id,
                *{relation} {{ type_use_id, {fields} @ 'NOW' }}"#
        );
        let rows = self.run_script(&script, params, ScriptMutability::Immutable)?;
        if rows.rows.len() != 1 {
            return Err(DbError::Cozo(format!(
                "expected exactly one coordinate row in {relation} for type_use {type_use_id} role {role:?}, found {}",
                rows.rows.len()
            )));
        }
        Ok(rows.rows[0].clone())
    }

    /// Returns direct structural containment edges for `root_type_id`.
    pub fn direct_type_contains(
        &self,
        root_type_id: Uuid,
    ) -> Result<Vec<TypeContainmentEdge>, DbError> {
        let mut params = BTreeMap::new();
        params.insert(
            "parent_type_id".to_string(),
            DataValue::Uuid(UuidWrapper(root_type_id)),
        );

        let rows = self.run_script(
            r#"?[parent_type_id, child_type_id, kind, place] :=
                parent_type_id = $parent_type_id,
                *type_contains { parent_type_id, child_type_id, kind, place @ 'NOW' }
            :sort place"#,
            params,
            ScriptMutability::Immutable,
        )?;

        rows.rows
            .iter()
            .map(|row| {
                Ok(TypeContainmentEdge {
                    parent_type_id: to_uuid(&row[0])?,
                    child_type_id: to_uuid(&row[1])?,
                    kind: containment_of(&row[2])?,
                    place: index_list(&row[3])?,
                })
            })
            .collect()
    }

    /// Returns resolved definition targets reachable through an owner's root
    /// type uses, structural containment closure, and terminal type relations.
    pub fn type_targets_reachable_from_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<TypeTargetPath>, DbError> {
        self.type_targets_reachable_from_owners(&[owner_id])
    }

    /// [`Self::type_targets_reachable_from_owner`] for several owners, with one query.
    pub fn type_targets_reachable_from_owners(
        &self,
        owners: &[Uuid],
    ) -> Result<Vec<TypeTargetPath>, DbError> {
        let mut reach = TypeReach::new(self);
        reach.load_targets(owners.iter().copied())?;
        let mut paths = Vec::new();
        for owner in owners {
            paths.extend(reach.targets(*owner)?.iter().map(|target| target.path));
        }
        Ok(paths)
    }

    /// Returns code-graph owners whose type uses reach `target_id`.
    ///
    /// This is the target-centered form of [`Self::type_targets_reachable_from_owner`].
    /// It is the natural query when graphRAG starts from an edited type or
    /// trait definition and needs to find nearby functions, fields, aliases,
    /// impls, and other owners that mention it directly or through nested type
    /// structure.
    pub fn type_owners_for_target(&self, target_id: Uuid) -> Result<Vec<TypeTargetPath>, DbError> {
        let users = TypeReach::new(self).users(target_id)?;
        let mut paths: Vec<_> = users.iter().map(|user| user.path).collect();
        paths.sort_by_key(|path| {
            (
                path.depth,
                path.owner_id,
                path.root_type_id,
                path.terminal_type_id,
            )
        });
        Ok(paths)
    }

    /// Returns other code-graph owners that are type-related to `owner_id`
    /// because both owners reach the same resolved type-definition target.
    ///
    /// This query is the DB-facing graphRAG primitive layered on top of
    /// `type_use`, `type_contains`, and `type_relation`: it moves from one code
    /// owner to other code owners through semantic type identity while retaining
    /// enough depth information to rank exact/root matches ahead of nested
    /// terminal matches.
    pub fn type_related_owners(&self, owner_id: Uuid) -> Result<Vec<TypeRelatedOwner>, DbError> {
        related_owners(&mut TypeReach::new(self), owner_id)
    }

    /// Expands a type or code-owner seed into ranked graphRAG context.
    ///
    /// This is the application-facing layer over the lower-level `type_use`,
    /// `type_contains`, and `type_relation` primitives. It keeps the traversal
    /// reasons explicit so consumers can rank and explain why a code item or
    /// definition was pulled into context.
    pub fn expand_type_context(
        &self,
        seed: TypeContextSeed,
        options: TypeContextOptions,
    ) -> Result<Vec<TypeContextCandidate>, DbError> {
        let mut found = self.expand_type_contexts(&[seed], options)?;
        Ok(found.remove(0))
    }

    /// Expands several seeds, in their order. The database is asked once for all of them, not once for each.
    pub fn expand_type_contexts(
        &self,
        seeds: &[TypeContextSeed],
        options: TypeContextOptions,
    ) -> Result<Vec<Vec<TypeContextCandidate>>, DbError> {
        let mut reach = TypeReach::new(self);
        let parts = self.load_seeds(&mut reach, seeds)?;
        seeds
            .iter()
            .map(|seed| self.expand_seed(*seed, &parts, options, &mut reach))
            .collect()
    }

    /// Loads all that the seeds need, and returns the parts of each target.
    fn load_seeds(
        &self,
        reach: &mut TypeReach,
        seeds: &[TypeContextSeed],
    ) -> Result<BTreeMap<Uuid, Vec<Uuid>>, DbError> {
        let (mut owners, mut targets) = (Vec::new(), Vec::new());
        for seed in seeds {
            match seed {
                TypeContextSeed::Owner(id) => owners.push(*id),
                TypeContextSeed::Target(id) => targets.push(*id),
            }
        }
        reach.load_targets(owners.iter().copied())?;
        let mut used = targets.clone();
        for owner in owners {
            let targets = reach.targets(owner)?;
            used.extend(targets.iter().map(|target| target.path.target_id));
        }
        reach.load_users(used)?;

        let parts = self.parts_of(&targets)?;
        let mut owners: Vec<_> = parts.values().flatten().copied().collect();
        for target in targets {
            let users = reach.users(target)?;
            let impls = users
                .iter()
                .filter(|user| user.role == TypeUseRole::ImplTrait);
            owners.extend(impls.map(|user| user.path.owner_id));
        }
        reach.load_targets(owners)?;
        Ok(parts)
    }

    fn expand_seed(
        &self,
        seed: TypeContextSeed,
        parts: &BTreeMap<Uuid, Vec<Uuid>>,
        options: TypeContextOptions,
        reach: &mut TypeReach,
    ) -> Result<Vec<TypeContextCandidate>, DbError> {
        let mut candidates = BTreeMap::new();

        match seed {
            TypeContextSeed::Owner(owner_id) => {
                self.expand_owner_type_context(owner_id, options, &mut candidates, reach)?;
            }
            TypeContextSeed::Target(target_id) => {
                let parts = parts.get(&target_id).map_or(&[][..], Vec::as_slice);
                self.expand_target_type_context(target_id, parts, options, &mut candidates, reach)?;
            }
        }

        let mut candidates = candidates
            .into_iter()
            .map(|((node_id, relation), distance)| TypeContextCandidate {
                node_id,
                relation,
                distance,
            })
            .collect::<Vec<_>>();
        candidates.sort_by_key(|candidate| {
            (
                candidate.distance,
                candidate.relation,
                candidate.node_id.as_u128(),
            )
        });
        Ok(candidates)
    }

    fn expand_owner_type_context(
        &self,
        owner_id: Uuid,
        options: TypeContextOptions,
        candidates: &mut BTreeMap<(Uuid, TypeContextRelation), u32>,
        reach: &mut TypeReach,
    ) -> Result<(), DbError> {
        let owner_is_field = self.is_field(owner_id)?;
        for related in related_owners(reach, owner_id)? {
            let relation = if related.origin_depth == 0 && related.related_depth == 0 {
                TypeContextRelation::SameResolvedType
            } else {
                TypeContextRelation::UsesTypeNested
            };
            self.insert_type_context_candidate(
                candidates,
                related.related_owner_id,
                relation,
                related.distance,
                options,
            );
        }

        for OwnerTarget { path: target, role } in reach.targets(owner_id)? {
            // What an alias stands for, and not its bounds.
            let relation = if role == TypeUseRole::TypeAliasTarget {
                if self.is_const_generic_alias(owner_id)? {
                    TypeContextRelation::ConstGenericAlias
                } else {
                    TypeContextRelation::AliasExpansion
                }
            } else if target.depth == 0 && !owner_is_field {
                TypeContextRelation::TypeDefinitionImpact
            } else {
                TypeContextRelation::UsesTypeNested
            };
            self.insert_type_context_candidate(
                candidates,
                target.target_id,
                relation,
                target.depth + 1,
                options,
            );
        }

        Ok(())
    }

    fn expand_target_type_context(
        &self,
        target_id: Uuid,
        parts: &[Uuid],
        options: TypeContextOptions,
        candidates: &mut BTreeMap<(Uuid, TypeContextRelation), u32>,
        reach: &mut TypeReach,
    ) -> Result<(), DbError> {
        let users = reach.users(target_id)?;
        for user in &users {
            let owner = user.path;
            let relation = match (owner.relation_kind, owner.depth) {
                (TypeRelationKind::Trait, depth) if depth > 0 => TypeContextRelation::TraitBound,
                (_, 0) => TypeContextRelation::TypeDefinitionImpact,
                _ => TypeContextRelation::UsesTypeNested,
            };
            self.insert_type_context_candidate(
                candidates,
                owner.owner_id,
                relation,
                owner.depth,
                options,
            );
        }

        // A reference to a type is as near as the type itself.
        for user in users.iter().filter(|user| user.through) {
            if user.path.relation_kind == TypeRelationKind::Ordinary {
                self.insert_type_context_candidate(
                    candidates,
                    user.path.owner_id,
                    TypeContextRelation::TypeDefinitionImpact,
                    0,
                    options,
                );
            }
        }
        self.expand_target_parts(parts, options, candidates, reach)?;

        if options.include_impls {
            self.expand_trait_impl_context(&users, options, candidates, reach)?;
            self.expand_self_impl_context(&users, options, candidates);
        }

        Ok(())
    }

    /// The fields of structs, unions and variants, and the associated types of traits, by their owner. Found over the
    /// links from the owner, as the tables of the parts are not in that order.
    fn parts_of(&self, owners: &[Uuid]) -> Result<BTreeMap<Uuid, Vec<Uuid>>, DbError> {
        let ids = owners.iter().map(|id| DataValue::Uuid(UuidWrapper(*id)));
        let ids = ids.map(|id| DataValue::List(vec![id])).collect();
        let script = r#"wanted[id] <- $ids
            linked[owner_id, id, kind] := wanted[owner_id],
                *syntax_edge { source_id: owner_id, target_id: id, relation_kind: kind @ 'NOW' }
            ?[owner_id, id] := linked[owner_id, id, _], *field { id, owner_id @ 'NOW' }
            ?[owner_id, id] := linked[owner_id, id, "TraitAssociatedItem"], *assoc_type { id @ 'NOW' }
            "#;
        let rows = self.run_script(
            &format!("{script}{READ_LINKS_ONCE}"),
            BTreeMap::from([("ids".to_string(), DataValue::List(ids))]),
            ScriptMutability::Immutable,
        )?;
        let mut parts: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for row in &rows.rows {
            let owner = to_uuid(&row[0])?;
            parts.entry(owner).or_default().push(to_uuid(&row[1])?);
        }
        Ok(parts)
    }

    /// The parts of an item, with their types and bounds.
    fn expand_target_parts(
        &self,
        parts: &[Uuid],
        options: TypeContextOptions,
        candidates: &mut BTreeMap<(Uuid, TypeContextRelation), u32>,
        reach: &mut TypeReach,
    ) -> Result<(), DbError> {
        for &part_id in parts {
            self.insert_type_context_candidate(
                candidates,
                part_id,
                TypeContextRelation::UsesTypeNested,
                1,
                options,
            );

            for OwnerTarget { path: target, .. } in reach.targets(part_id)? {
                self.insert_type_context_candidate(
                    candidates,
                    target.target_id,
                    TypeContextRelation::UsesTypeNested,
                    target.depth + 1,
                    options,
                );
            }
        }

        Ok(())
    }

    fn expand_trait_impl_context(
        &self,
        users: &[TargetUser],
        options: TypeContextOptions,
        candidates: &mut BTreeMap<(Uuid, TypeContextRelation), u32>,
        reach: &mut TypeReach,
    ) -> Result<(), DbError> {
        if !options.include_traits {
            return Ok(());
        }

        let of_trait = |user: &&TargetUser| {
            user.role == TypeUseRole::ImplTrait
                && user.path.relation_kind == TypeRelationKind::Trait
        };
        for user in users.iter().filter(of_trait) {
            self.insert_type_context_candidate(
                candidates,
                user.path.owner_id,
                TypeContextRelation::ImplOfTrait,
                user.path.depth + 1,
                options,
            );

            for OwnerTarget { path: target, .. } in reach.targets(user.path.owner_id)? {
                if target.relation_kind == TypeRelationKind::Ordinary {
                    self.insert_type_context_candidate(
                        candidates,
                        target.target_id,
                        TypeContextRelation::ImplSelfType,
                        user.path.depth + target.depth + 2,
                        options,
                    );
                }
            }
        }

        Ok(())
    }

    fn expand_self_impl_context(
        &self,
        users: &[TargetUser],
        options: TypeContextOptions,
        candidates: &mut BTreeMap<(Uuid, TypeContextRelation), u32>,
    ) {
        let of_self = |user: &&TargetUser| {
            user.role == TypeUseRole::ImplSelf
                && user.path.relation_kind == TypeRelationKind::Ordinary
        };
        for user in users.iter().filter(of_self) {
            self.insert_type_context_candidate(
                candidates,
                user.path.owner_id,
                TypeContextRelation::IteratorSurface,
                user.path.depth + 1,
                options,
            );
        }
    }

    fn insert_type_context_candidate(
        &self,
        candidates: &mut BTreeMap<(Uuid, TypeContextRelation), u32>,
        node_id: Uuid,
        relation: TypeContextRelation,
        distance: u32,
        options: TypeContextOptions,
    ) {
        if distance > options.max_distance {
            return;
        }
        if !options.include_nested
            && matches!(
                relation,
                TypeContextRelation::UsesTypeNested | TypeContextRelation::TraitBound
            )
        {
            return;
        }
        if !options.include_impls
            && matches!(
                relation,
                TypeContextRelation::ImplOfTrait
                    | TypeContextRelation::ImplSelfType
                    | TypeContextRelation::IteratorSurface
            )
        {
            return;
        }
        if !options.include_traits
            && matches!(
                relation,
                TypeContextRelation::TraitBound | TypeContextRelation::ImplOfTrait
            )
        {
            return;
        }

        candidates
            .entry((node_id, relation))
            .and_modify(|current| *current = (*current).min(distance))
            .or_insert(distance);
    }

    fn is_field(&self, node_id: Uuid) -> Result<bool, DbError> {
        let mut params = BTreeMap::new();
        params.insert("id".to_string(), DataValue::Uuid(UuidWrapper(node_id)));

        let rows = self.run_script(
            r#"?[id] :=
                id = $id,
                *field { id @ 'NOW' }"#,
            params,
            ScriptMutability::Immutable,
        )?;
        Ok(!rows.rows.is_empty())
    }

    fn is_const_generic_alias(&self, node_id: Uuid) -> Result<bool, DbError> {
        let mut params = BTreeMap::new();
        params.insert("id".to_string(), DataValue::Uuid(UuidWrapper(node_id)));

        let rows = self.run_script(
            // TODO(type-graph-const-generics): ask `generic_const` for a row owned
            // by the alias in place of the name. A crate stored now has it; the
            // backup fixture was made before and has to be made again first.
            r#"?[id] :=
                id = $id,
                *type_alias { id, name @ 'NOW' },
                starts_with(name, "ConstGeneric")"#,
            params,
            ScriptMutability::Immutable,
        )?;
        Ok(!rows.rows.is_empty())
    }
}

/// The owners that lead to the same targets as `owner_id`.
fn related_owners(reach: &mut TypeReach, owner_id: Uuid) -> Result<Vec<TypeRelatedOwner>, DbError> {
    let targets = reach.targets(owner_id)?;
    let mut related = BTreeSet::new();
    for OwnerTarget { path: target, .. } in &targets {
        for user in reach.users(target.target_id)? {
            let other = user.path;
            if other.owner_id != owner_id && other.relation_kind == target.relation_kind {
                related.insert((
                    target.depth + other.depth,
                    other.depth,
                    other.owner_id,
                    target.target_id,
                    target.relation_kind,
                ));
            }
        }
    }
    let related = related.into_iter().map(
        |(distance, related_depth, related_owner_id, shared_target_id, relation_kind)| {
            TypeRelatedOwner {
                origin_owner_id: owner_id,
                related_owner_id,
                shared_target_id,
                relation_kind,
                origin_depth: distance - related_depth,
                related_depth,
                distance,
            }
        },
    );
    Ok(related.collect())
}

fn index_list(value: &DataValue) -> Result<Vec<u32>, DbError> {
    match value {
        DataValue::List(values) => values.iter().map(required_index).collect(),
        other => Err(DbError::Cozo(format!(
            "expected a list of indices, found {other:?}"
        ))),
    }
}

fn required_index(value: &DataValue) -> Result<u32, DbError> {
    let index = raw_index(value)?;
    u32::try_from(index).map_err(|err| DbError::Cozo(format!("invalid index {index}: {err}")))
}

fn raw_index(value: &DataValue) -> Result<i64, DbError> {
    match value {
        DataValue::Num(Num::Int(index)) => Ok(*index),
        other => Err(DbError::Cozo(format!(
            "expected Int index, found {other:?}"
        ))),
    }
}
