//! Which items the types of an owner lead to, and which owners lead to an item.
//!
//! Both queries start from the IDs they are given and find every next row by the first columns of a key. So
//! their time depends on what they find, not on the size of the database. The tables `*_by_*` exist for this.

use std::collections::{BTreeMap, BTreeSet};

use cozo::{DataValue, ScriptMutability, UuidWrapper};
use uuid::Uuid;

use super::{TypeRelationKind, TypeTargetPath, TypeUseRole, required_index, role_of};
use crate::{
    Database, DbError,
    database::{to_string, to_uuid},
    multi_embedding::db_ext::READ_LINKS_ONCE,
};

/// `valid[source, target, kind]`: the links in `linked` whose ends are of the kinds that a link can have.
const VALID_LINKS: &str = r#"
named[source] := linked[source, _, _], *named_type{type_id: source @ 'NOW'}
trait_source[source] := named[source]
trait_source[source] := linked[source, _, _], *trait_bound_type{type_id: source @ 'NOW'}
ordinary[target] := linked[_, target, _], *struct{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _], *enum{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _], *union{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _], *type_alias{id: target @ 'NOW'}
ordinary[target] := linked[_, target, _], *generic_type{id: target @ 'NOW'}
is_trait[target] := linked[_, target, _], *trait{id: target @ 'NOW'}
valid[source, target, kind] := linked[source, target, kind], kind = "Ordinary", named[source], ordinary[target]
valid[source, target, kind] := linked[source, target, kind], kind = "Trait", trait_source[source], is_trait[target]
"#;

/// From the roots of the wanted owners down to the types inside them.
const TARGETS: &str = r#"
wanted[id] <- $ids
root[owner, use, ty, role] := wanted[owner],
    *type_use{owner_id: owner, id: use, root_type_id: ty, role @ 'NOW'}
inside[top, ty, min(depth)] := root[_, _, top, _], ty = top, depth = 0
inside[top, ty, min(depth)] := inside[top, outer, above], above < 32,
    *type_contains{parent_type_id: outer, child_type_id: ty @ 'NOW'}, depth = above + 1
linked[source, target, kind] := inside[_, source, _],
    *type_relation{source_id: source, target_id: target, relation_kind: kind @ 'NOW'}
?[use, owner, top, source, target, kind, depth, role] := root[owner, use, top, role], inside[top, source, depth],
    valid[source, target, kind]
"#;

/// From the links to the wanted targets up to the types around them, and to where those are used.
const USERS: &str = r#"
wanted[id] <- $ids
linked[source, target, kind] := wanted[target],
    *type_relation_by_target{target_id: target, source_id: source, relation_kind: kind @ 'NOW'}
around[source, ty, min(depth)] := valid[source, _, _], ty = source, depth = 0
around[source, ty, min(depth)] := around[source, inner, below], below < 32,
    *type_contains_by_child{child_type_id: inner, parent_type_id: ty @ 'NOW'}, depth = below + 1
wraps[source, ty] := around[source, ty, 1],
    *type_contains_by_child{child_type_id: source, parent_type_id: ty, kind @ 'NOW'},
    kind in ["Referenced", "Pointee", "Inner"]
top_of[source, top, depth, through] := around[source, top, depth], wraps[source, top], through = true
top_of[source, top, depth, through] := around[source, top, depth], not wraps[source, top], through = false
?[use, owner, top, source, target, kind, depth, role, through] := valid[source, target, kind],
    top_of[source, top, depth, through],
    *type_use_by_root{root_type_id: top, type_use_id: use, owner_id: owner, role @ 'NOW'}
"#;

/// What an owner leads to, and in which role.
#[derive(Debug, Clone, Copy)]
pub(super) struct OwnerTarget {
    pub path: TypeTargetPath,
    pub role: TypeUseRole,
}

/// The use of a target, seen from the target.
#[derive(Debug, Clone, Copy)]
pub(super) struct TargetUser {
    pub path: TypeTargetPath,
    pub role: TypeUseRole,
    /// The root is a reference to, a pointer to, or parentheses around the type that names the target.
    pub through: bool,
}

/// What was found so far for one search. The functions `load_*` ask for many IDs at once; asking for an ID that was
/// not loaded loads it alone, so loading ahead changes only the time.
pub(super) struct TypeReach<'db> {
    db: &'db Database,
    targets: BTreeMap<Uuid, Vec<OwnerTarget>>,
    users: BTreeMap<Uuid, Vec<TargetUser>>,
}

impl<'db> TypeReach<'db> {
    pub fn new(db: &'db Database) -> Self {
        Self {
            db,
            targets: BTreeMap::new(),
            users: BTreeMap::new(),
        }
    }

    /// What the types of an owner lead to.
    pub fn targets(&mut self, owner: Uuid) -> Result<Vec<OwnerTarget>, DbError> {
        self.load_targets([owner])?;
        Ok(self.targets[&owner].clone())
    }

    /// Whose types lead to an item.
    pub fn users(&mut self, target: Uuid) -> Result<Vec<TargetUser>, DbError> {
        self.load_users([target])?;
        Ok(self.users[&target].clone())
    }

    pub fn load_targets(&mut self, owners: impl IntoIterator<Item = Uuid>) -> Result<(), DbError> {
        let ids = missing(&self.targets, owners);
        let rows = self.rows(TARGETS, &ids)?;
        self.targets.extend(ids.iter().map(|id| (*id, Vec::new())));
        for row in rows {
            let target = OwnerTarget {
                path: path(&row)?,
                role: role_of(&row[7])?,
            };
            let owner = target.path.owner_id;
            self.targets.entry(owner).or_default().push(target);
        }
        Ok(())
    }

    pub fn load_users(&mut self, targets: impl IntoIterator<Item = Uuid>) -> Result<(), DbError> {
        let ids = missing(&self.users, targets);
        let rows = self.rows(USERS, &ids)?;
        self.users.extend(ids.iter().map(|id| (*id, Vec::new())));
        for row in rows {
            let user = TargetUser {
                path: path(&row)?,
                role: role_of(&row[7])?,
                through: row[8] == DataValue::from(true),
            };
            self.users
                .entry(user.path.target_id)
                .or_default()
                .push(user);
        }
        Ok(())
    }

    fn rows(&self, query: &str, ids: &[Uuid]) -> Result<Vec<Vec<DataValue>>, DbError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids = ids.iter().map(|id| DataValue::Uuid(UuidWrapper(*id)));
        let ids = ids.map(|id| DataValue::List(vec![id])).collect();
        let script = [query, VALID_LINKS, READ_LINKS_ONCE].concat();
        let params = BTreeMap::from([("ids".to_string(), DataValue::List(ids))]);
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

fn path(row: &[DataValue]) -> Result<TypeTargetPath, DbError> {
    Ok(TypeTargetPath {
        type_use_id: to_uuid(&row[0])?,
        owner_id: to_uuid(&row[1])?,
        root_type_id: to_uuid(&row[2])?,
        terminal_type_id: to_uuid(&row[3])?,
        target_id: to_uuid(&row[4])?,
        relation_kind: TypeRelationKind::from_str(&to_string(&row[5])?)?,
        depth: required_index(&row[6])?,
    })
}
