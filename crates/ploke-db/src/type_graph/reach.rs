//! Which items the types of an owner lead to, and which owners use an item in their types.
//!
//! Both queries start from the IDs they are given and find every next row by the first columns of a key. So
//! their time depends on what they find, not on the size of the database.

use std::collections::{BTreeMap, BTreeSet};

use cozo::{DataValue, ScriptMutability, UuidWrapper};
use uuid::Uuid;

use super::{TypeRelationKind, TypeTargetPath, TypeUseRole, required_index, role_of};
use crate::{
    Database, DbError,
    database::{to_string, to_uuid},
    multi_embedding::db_ext::COMPUTE_ONCE,
};

/// From the types that the wanted owners name down to the types inside them. `valid` are the links whose ends are of the
/// kinds that a link can have. The depth is limited as in `type_user`, by [`MAX_TYPE_DEPTH`].
///
/// [`MAX_TYPE_DEPTH`]: ploke_transform::schema::edges::MAX_TYPE_DEPTH
const TARGETS: &str = r#"
wanted[id] <- $ids
root[owner, use, ty, role] := wanted[owner],
    *type_use{owner_id: owner, id: use, root_type_id: ty, role @ 'NOW'}
inside[top, ty, min(depth)] := root[_, _, top, _], ty = top, depth = 0
inside[top, ty, min(depth)] := inside[top, outer, above], above < $max_depth,
    *type_contains{parent_type_id: outer, child_type_id: ty @ 'NOW'}, depth = above + 1
linked[source, target, kind, outside] := inside[_, source, _],
    *type_relation{source_id: source, target_id: target, relation_kind: kind @ 'NOW'}, outside = false
linked[source, target, kind, outside] := inside[_, source, _],
    *outside_link{source_id: source, target_id: target, source_kind: kind @ 'NOW'}, outside = true
ordinary[target] := linked[_, target, _, _], *struct{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _, _], *enum{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _, _], *union{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _, _], *type_alias{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _, _], *generic_type{id: target @ 'NOW'}
valid[source, target, kind, outside] := linked[source, target, kind, outside], kind = "Ordinary",
    *named_type{type_id: source @ 'NOW'}, ordinary[target]
valid[source, target, kind, outside] := linked[source, target, kind, outside], kind = "Trait",
    *trait_ref_type{type_id: source @ 'NOW'}, *trait{id: target @ 'NOW'}
valid[source, target, kind, outside] := linked[source, target, kind, outside], kind = "Trait",
    *named_type{type_id: source @ 'NOW'}, *trait{id: target @ 'NOW'}
?[use, owner, top, source, target, kind, depth, role, outside] := root[owner, use, top, role], inside[top, source, depth],
    valid[source, target, kind, outside]
"#;

/// Only a trait can be used as a trait, so the kind of a link is that of its target. An item of another package is found
/// through the types that lead to it, for which each crate is asked.
const USERS: &str = r#"
wanted[id] <- $ids
is_trait[id] := wanted[id], *trait{id @ 'NOW'}
kind_of[id, kind] := is_trait[id], kind = "Trait"
kind_of[id, kind] := wanted[id], not is_trait[id], kind = "Ordinary"
?[target, kind, owner, role, min(depth), or(through), outside] := kind_of[target, kind],
    *type_user{target_id: target, role, owner_id: owner, depth, through @ 'NOW'}, outside = false
elsewhere[target, source] := wanted[target], *crate_context{id: crate @ 'NOW'},
    *outside_user{crate_id: crate, target_id: target, source_id: source @ 'NOW'}
?[target, kind, owner, role, min(depth), or(through), outside] := kind_of[target, kind], elsewhere[target, source],
    *type_user{target_id: source, role, owner_id: owner, depth, through @ 'NOW'}, outside = true
"#;

/// What an owner leads to, and in which role.
#[derive(Debug, Clone, Copy)]
pub(super) struct OwnerTarget {
    pub path: TypeTargetPath,
    pub role: TypeUseRole,
    /// The target is in another package.
    pub is_outside: bool,
}

/// The nearest use of an item by an owner in one role.
#[derive(Debug, Clone, Copy)]
pub(super) struct TypeUser {
    pub owner_id: Uuid,
    pub kind: TypeRelationKind,
    pub role: TypeUseRole,
    pub depth: u32,
    /// The owner uses a reference to the item, a pointer to it, or has it in parentheses.
    pub through: bool,
    /// The owner is in another package.
    pub is_outside: bool,
}

/// What was found so far for one search. The functions `load_*` ask for many IDs at once; asking for an ID that was
/// not loaded loads it alone, so loading ahead changes only the time.
pub(super) struct TypeReach<'db> {
    db: &'db Database,
    targets: BTreeMap<Uuid, Vec<OwnerTarget>>,
    users: BTreeMap<Uuid, Vec<TypeUser>>,
}

impl<'db> TypeReach<'db> {
    pub fn new(db: &'db Database) -> Self {
        Self {
            db,
            targets: BTreeMap::new(),
            users: BTreeMap::new(),
        }
    }

    /// What the types of an owner lead to, in all packages.
    pub fn targets(&mut self, owner: Uuid) -> Result<Vec<OwnerTarget>, DbError> {
        self.load_targets([owner])?;
        Ok(self.targets[&owner].clone())
    }

    /// Whose types lead to an item.
    pub fn users(&mut self, target: Uuid) -> Result<Vec<TypeUser>, DbError> {
        self.load_users([target])?;
        Ok(self.users[&target].clone())
    }

    pub fn load_targets(&mut self, owners: impl IntoIterator<Item = Uuid>) -> Result<(), DbError> {
        let ids = missing(&self.targets, owners);
        let depth = i64::from(ploke_transform::schema::edges::MAX_TYPE_DEPTH);
        let depth = BTreeMap::from([("max_depth".to_string(), DataValue::from(depth))]);
        let rows = self.rows(TARGETS, &ids, depth)?;
        self.targets.extend(ids.iter().map(|id| (*id, Vec::new())));
        for row in rows {
            let path = TypeTargetPath {
                type_use_id: to_uuid(&row[0])?,
                owner_id: to_uuid(&row[1])?,
                root_type_id: to_uuid(&row[2])?,
                terminal_type_id: to_uuid(&row[3])?,
                target_id: to_uuid(&row[4])?,
                relation_kind: TypeRelationKind::from_str(&to_string(&row[5])?)?,
                depth: required_index(&row[6])?,
            };
            let role = role_of(&row[7])?;
            let of_owner = self.targets.entry(path.owner_id).or_default();
            of_owner.push(OwnerTarget {
                path,
                role,
                is_outside: row[8] == DataValue::from(true),
            });
        }
        Ok(())
    }

    pub fn load_users(&mut self, targets: impl IntoIterator<Item = Uuid>) -> Result<(), DbError> {
        let ids = missing(&self.users, targets);
        let rows = self.rows(USERS, &ids, BTreeMap::new())?;
        self.users.extend(ids.iter().map(|id| (*id, Vec::new())));
        for row in rows {
            let user = TypeUser {
                kind: TypeRelationKind::from_str(&to_string(&row[1])?)?,
                owner_id: to_uuid(&row[2])?,
                role: role_of(&row[3])?,
                depth: required_index(&row[4])?,
                through: row[5] == DataValue::from(true),
                is_outside: row[6] == DataValue::from(true),
            };
            let of_target = self.users.entry(to_uuid(&row[0])?).or_default();
            of_target.push(user);
        }
        Ok(())
    }

    fn rows(
        &self,
        query: &str,
        ids: &[Uuid],
        mut params: BTreeMap<String, DataValue>,
    ) -> Result<Vec<Vec<DataValue>>, DbError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids = ids.iter().map(|id| DataValue::Uuid(UuidWrapper(*id)));
        let ids = ids.map(|id| DataValue::List(vec![id])).collect();
        params.insert("ids".to_string(), DataValue::List(ids));
        let script = [query, COMPUTE_ONCE].concat();
        let found = self
            .db
            .run_script(&script, params, ScriptMutability::Immutable)?;
        Ok(found.rows)
    }
}

/// The IDs that were not asked for yet.
fn missing<T>(known: &BTreeMap<Uuid, Vec<T>>, ids: impl IntoIterator<Item = Uuid>) -> Vec<Uuid> {
    let ids: BTreeSet<_> = ids.into_iter().collect();
    ids.into_iter()
        .filter(|id| !known.contains_key(id))
        .collect()
}
