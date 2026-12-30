//! Links from code to the items of other packages: from `body_outside` to `body_outside_link` or `body_outside_gap`.

use super::*;
use crate::schema::body_uses::TARGET_TABLES;

impl Offers {
    /// `Lamp::name`, where `of` is `Lamp`.
    pub(super) fn member(&self, of: &Item, name: &str) -> Found {
        let members = self.members.get(&of.id);
        match members
            .and_then(|members| members.get(name))
            .map(Vec::as_slice)
        {
            Some([one]) => Ok(BTreeSet::from([one.clone()])),
            Some([_, ..]) => Err(Gap::Ambiguous),
            // It may lead to a type of another package
            _ if of.table == "type_alias" => Err(Gap::InsideItem(of.id)),
            _ => Err(Gap::OfTrait(of.id)),
        }
    }
}

pub(super) fn read_members(
    db: &Db<MemStorage>,
    stored: &StoredCrates,
    offers: &mut Offers,
) -> Result<(), TransformError> {
    let schema = ExportedMemberSchema::SCHEMA;
    let table = table_named(schema.relation)?;
    let name_at = table.place_of(schema.name())?;
    for (key, vals) in stored.rows(db, table)? {
        let name = key[name_at].get_str();
        let name = name.ok_or_else(|| no_table(schema.relation))?;
        let id = &vals[table.val_index(schema.item_id())?];
        let item = Item {
            id: first_id(std::slice::from_ref(id))?,
            table: table.text(&vals, schema.item_table())?,
        };
        let members = offers.members.entry(first_id(&key)?).or_default();
        members.entry(name.to_string()).or_default().push(item);
    }
    Ok(())
}

/// In which namespaces the name of a use can be. A pattern says no more: `Lamp { .. }` is a type, `TOP` a value.
fn spaces_of(kind: &str) -> Result<&'static [Space], TransformError> {
    match kind {
        "Call" | "Value" => Ok(&[Space::Value]),
        "Literal" => Ok(&[Space::Type]),
        "Pattern" => Ok(&[Space::Type, Space::Value]),
        _ => Err(TransformError::Database(format!(
            "`body_outside` has the unknown kind `{kind}`"
        ))),
    }
}

/// The one item that a use of this kind can mean.
fn target_of(kind: &str, found: BTreeSet<Item>) -> Result<(Uuid, &'static str), Gap> {
    let fits = |item: &Item| {
        let known = TARGET_TABLES.iter().find(|(table, _)| *table == item.table);
        let (_, target_kind) = known?;
        // In a pattern, such a name is a new variable
        let is_free = kind == "Pattern" && ["Function", "Method"].contains(target_kind);
        (!is_free).then_some((item.id, *target_kind))
    };
    let fitting: Vec<_> = found.iter().filter_map(fits).collect();
    match (&fitting[..], found.first()) {
        ([one], _) => Ok(*one),
        ([], Some(other)) => Err(Gap::OtherKind(other.id)),
        _ => Err(Gap::Ambiguous),
    }
}

fn paths_of(value: &DataValue) -> Option<Vec<Vec<String>>> {
    let paths = value.get_slice()?.iter();
    let paths = paths.map(|path| {
        let names = path.get_slice()?.iter();
        names
            .map(|name| Some(name.get_str()?.to_string()))
            .collect()
    });
    paths.collect()
}

/// Looks up what the code of `user` names of other packages. `add` takes a table, a row, and how many columns are keys.
pub(super) fn link_code(
    db: &Db<MemStorage>,
    packages: &Packages,
    offers: &mut HashMap<Uuid, Offers>,
    user: Uuid,
    stored: &StoredCrates,
    add: &mut impl FnMut(&'static str, Vec<DataValue>, usize),
) -> Result<(), TransformError> {
    let schema = BodyOutsideSchema::SCHEMA;
    let table = table_named(schema.relation)?;
    let (kind_at, paths_at) = (
        table.val_index(schema.kind())?,
        table.val_index(schema.paths())?,
    );
    // Code names the same item again and again
    let mut known = HashMap::new();
    for (key, vals) in stored.rows(db, table)? {
        let asked = (vals[kind_at].clone(), vals[paths_at].clone());
        let found = match known.entry(asked) {
            std::collections::hash_map::Entry::Occupied(found) => found.into_mut(),
            std::collections::hash_map::Entry::Vacant(free) => {
                let kind = table.text(&vals, schema.kind())?;
                let paths = paths_of(&vals[paths_at]).ok_or_else(|| {
                    TransformError::Database("a row of `body_outside` without paths".to_string())
                })?;
                let mut lookup = Lookup {
                    db,
                    packages,
                    offers,
                    names: Names {
                        spaces: spaces_of(&kind)?,
                        with_members: true,
                    },
                    open: Vec::new(),
                };
                let found = lookup.first_of(user, &paths)?;
                free.insert(found.and_then(|found| target_of(&kind, found)))
            }
        };
        match found.clone() {
            Ok((target, target_kind)) => {
                let [owner, position] = &key[..] else {
                    return Err(no_table(schema.relation));
                };
                let row = vec![
                    owner.clone(),
                    uuid_value(target),
                    position.clone(),
                    target_kind.into(),
                ];
                add(BodyOutsideLinkSchema::SCHEMA.relation, row, 3);
            }
            Err(gap) => {
                let (cause, detail, reached) = gap.columns();
                let mut row = key;
                row.extend([
                    cause.into(),
                    detail.map_or(DataValue::Null, DataValue::from),
                    reached.map_or(DataValue::Null, uuid_value),
                ]);
                add(BodyOutsideGapSchema::SCHEMA.relation, row, 2);
            }
        }
    }
    Ok(())
}
