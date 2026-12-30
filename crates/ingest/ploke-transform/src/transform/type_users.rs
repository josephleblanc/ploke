//! Who uses an item in its types: the rows of `type_user`.
//!
//! They are made from the rows of `type_use`, `type_contains`, `type_relation`, `outside_name` and `open_name` of the same
//! crate and from nothing else, so the two directions cannot say different things.
//!
//! A type that leads to another package has its users under its own ID, since its item is only known after all crates are
//! stored. `outside_user` leads from the item to the type. So has a type in `open_name`, whose item is not known.

use std::collections::{BTreeMap, HashMap, HashSet};

use cozo::DataValue;

use super::replace_crate::{ParsedRows, PutRow};
use crate::error::TransformError;
use crate::schema::edges::{
    TypeContainmentKind, TypeContainsSchema, TypeRelationSchema, TypeUseSchema, TypeUserSchema,
};
use crate::schema::packages::{OpenNameSchema, OutsideNameSchema};

/// How near a use of an item is.
#[derive(Debug, Clone, Copy)]
struct Reach {
    /// How many types are around the name of the item.
    depth: u32,
    /// Whether one of the uses has only a reference, a pointer or parentheses around the name.
    through: bool,
}

/// The types of one crate, and the items that they name. For an item of another package it is the type itself.
struct TypeLinks {
    /// What a type directly contains, and whether it is only a wrapper of that.
    inside: HashMap<DataValue, Vec<(DataValue, bool)>>,
    named: HashMap<DataValue, Vec<DataValue>>,
}

impl TypeLinks {
    fn read(parsed: &ParsedRows) -> Result<Self, TransformError> {
        let mut inside = HashMap::<_, Vec<_>>::new();
        let columns = ["parent_type_id", "child_type_id", "kind"];
        for [outer, inner, kind] in parsed.values(TypeContainsSchema::RELATION, columns)? {
            let name = kind.get_str().and_then(TypeContainmentKind::from_name);
            let kind = name.ok_or_else(|| {
                TransformError::Transformation(format!("no kind of containment is named {kind:?}"))
            })?;
            let children = inside.entry(outer).or_default();
            children.push((inner, kind.is_wrapper()));
        }
        let schema = TypeRelationSchema::SCHEMA;
        let mut named = HashMap::<_, Vec<_>>::new();
        let columns = [schema.source_id(), schema.target_id()];
        for [source, target] in parsed.values(schema.relation, columns)? {
            named.entry(source).or_default().push(target);
        }
        // Imports have no owner, so that they are in this list changes nothing
        let schema = OutsideNameSchema::SCHEMA;
        for [source] in parsed.values(schema.relation, [schema.source_id()])? {
            named.insert(source.clone(), vec![source]);
        }
        let schema = OpenNameSchema::SCHEMA;
        for [source] in parsed.values(schema.relation, [schema.source_id()])? {
            named.entry(source.clone()).or_default().push(source);
        }
        Ok(Self { inside, named })
    }

    fn children(&self, ty: &DataValue) -> impl Iterator<Item = &(DataValue, bool)> {
        self.inside.get(ty).into_iter().flatten()
    }

    fn items(&self, ty: &DataValue) -> impl Iterator<Item = &DataValue> {
        self.named.get(ty).into_iter().flatten()
    }

    /// The items that are named in a type, at any depth.
    fn reach(&self, root: &DataValue) -> BTreeMap<DataValue, Reach> {
        let mut found = BTreeMap::new();
        let mut seen = HashSet::from([root]);
        let mut level = vec![root];
        let mut depth = 0;
        while !level.is_empty() {
            for item in level.iter().flat_map(|ty| self.items(ty)) {
                let through = false;
                found
                    .entry(item.clone())
                    .or_insert(Reach { depth, through });
            }
            let inner = level.iter().flat_map(|ty| self.children(ty));
            level = inner
                .map(|(ty, _)| ty)
                .filter(|ty| seen.insert(*ty))
                .collect();
            depth += 1;
        }
        let wrapped = self.children(root).filter(|(_, is_wrapper)| *is_wrapper);
        for item in wrapped.flat_map(|(ty, _)| self.items(ty)) {
            if let Some(reach) = found.get_mut(item) {
                reach.through = true;
            }
        }
        found
    }
}

/// Adds the rows of `type_user`. The rows about types have to be there already.
pub(super) fn put_type_users(parsed: &ParsedRows) -> Result<(), TransformError> {
    let links = TypeLinks::read(parsed)?;
    let mut of_type = HashMap::new();
    let mut users = BTreeMap::<_, Reach>::new();
    let columns = ["owner_id", "root_type_id", "role"];
    for [owner, root, role] in parsed.values(TypeUseSchema::RELATION, columns)? {
        let found = of_type
            .entry(root)
            .or_insert_with_key(|root| links.reach(root));
        for (item, reach) in found.iter() {
            let user = (item.clone(), role.clone(), owner.clone());
            let nearest = users.entry(user).or_insert(*reach);
            nearest.depth = nearest.depth.min(reach.depth);
            nearest.through |= reach.through;
        }
    }
    for ((item, role, owner), Reach { depth, through }) in users {
        let row = [
            ("target_id", item),
            ("role", role),
            ("owner_id", owner),
            ("depth", i64::from(depth).into()),
            ("through", through.into()),
        ];
        let row = row.map(|(column, value)| (column.to_string(), value));
        parsed.put_row(TypeUserSchema::RELATION, BTreeMap::from(row))?;
    }
    Ok(())
}
