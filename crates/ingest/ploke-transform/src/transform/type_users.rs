//! Who uses an item in its types: the rows of `type_user` and `outside_user`.
//!
//! They are made from the rows of `type_use`, `type_contains`, `type_relation` and `outside_name` of the same crate and
//! from nothing else, so the two directions cannot say different things.

use std::collections::{BTreeMap, HashMap, HashSet};

use cozo::DataValue;

use super::replace_crate::{ParsedRows, PutRow};
use crate::error::TransformError;
use crate::schema::edges::{
    MAX_TYPE_DEPTH, TypeContainmentKind, TypeContainsSchema, TypeRelationSchema, TypeUseSchema,
    TypeUserSchema,
};
use crate::schema::packages::{OutsideNameSchema, OutsideUserSchema};

/// How near a use of an item is.
#[derive(Debug, Clone, Copy)]
struct Reach {
    /// How many types are around the name of the item.
    depth: u32,
    /// Whether one of the uses has only a reference, a pointer or parentheses around the name.
    through: bool,
}

/// What a type directly contains, and whether it is only a wrapper of that.
type Inside = HashMap<DataValue, Vec<(DataValue, bool)>>;

fn read_inside(parsed: &ParsedRows) -> Result<Inside, TransformError> {
    let mut inside = Inside::new();
    let columns = ["parent_type_id", "child_type_id", "kind"];
    for [outer, inner, kind] in parsed.values(TypeContainsSchema::RELATION, columns)? {
        let name = kind.get_str().and_then(TypeContainmentKind::from_name);
        let kind = name.ok_or_else(|| {
            TransformError::Transformation(format!("no kind of containment is named {kind:?}"))
        })?;
        let children = inside.entry(outer).or_default();
        children.push((inner, kind.is_wrapper()));
    }
    Ok(inside)
}

/// The types of one crate, and what they name.
struct TypeLinks<'a> {
    inside: &'a Inside,
    named: HashMap<DataValue, Vec<DataValue>>,
}

impl TypeLinks<'_> {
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
        for depth in 0..=MAX_TYPE_DEPTH {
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

/// Adds the rows of `type_user` and `outside_user`. The rows about types and `outside_name` have to be there already.
pub(super) fn put_type_users(parsed: &ParsedRows) -> Result<(), TransformError> {
    let inside = &read_inside(parsed)?;
    let schema = TypeRelationSchema::SCHEMA;
    let mut named = HashMap::<_, Vec<_>>::new();
    let columns = [schema.source_id(), schema.target_id()];
    for [source, target] in parsed.values(schema.relation, columns)? {
        named.entry(source).or_default().push(target);
    }
    let links = TypeLinks { inside, named };
    put_users(parsed, links, TypeUserSchema::RELATION, "target_id")?;

    let schema = OutsideNameSchema::SCHEMA;
    let names = parsed.values(schema.relation, [schema.source_id()])?;
    // The imports among them are in no type, so nobody uses them.
    let named = names.into_iter().map(|[name]| (name.clone(), vec![name]));
    let named = named.collect();
    let links = TypeLinks { inside, named };
    let schema = OutsideUserSchema::SCHEMA;
    put_users(parsed, links, schema.relation, schema.source_id())
}

/// Adds the users of all that `links` name to `table`. Its column `used` has what they use.
fn put_users(
    parsed: &ParsedRows,
    links: TypeLinks<'_>,
    table: &str,
    used: &str,
) -> Result<(), TransformError> {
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
            (used, item),
            ("role", role),
            ("owner_id", owner),
            ("depth", i64::from(depth).into()),
            ("through", through.into()),
        ];
        let row = row.map(|(column, value)| (column.to_string(), value));
        parsed.put_row(table, BTreeMap::from(row))?;
    }
    Ok(())
}
