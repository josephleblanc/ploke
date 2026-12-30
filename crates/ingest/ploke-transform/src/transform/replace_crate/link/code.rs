//! Links from code to the items of other packages: from `body_outside` to `body_outside_link` or `body_outside_gap`.

use super::*;
use crate::schema::body_uses::{STANDARD_LIBRARY, TARGET_TABLES};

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

/// A name in `body_outside`.
struct OutsideUse {
    kind: String,
    paths: Vec<Vec<String>>,
    places: Vec<DataValue>,
}

fn read_use(value: &DataValue) -> Option<OutsideUse> {
    let [kind, paths, places] = value.get_slice()? else {
        return None;
    };
    let paths = paths.get_slice()?.iter().map(|path| {
        let names = path.get_slice()?.iter();
        names
            .map(|name| Some(name.get_str()?.to_string()))
            .collect()
    });
    Some(OutsideUse {
        kind: kind.get_str()?.to_string(),
        paths: paths.collect::<Option<_>>()?,
        places: places.get_slice()?.to_vec(),
    })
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
    // Code names the same item again and again
    let mut known: HashMap<(String, Vec<Vec<String>>), Result<_, Gap>> = HashMap::new();
    for (key, vals) in stored.rows(db, table)? {
        let owner = uuid_value(first_id(&key)?);
        let owner_kind = &vals[table.val_index(schema.owner_kind())?];
        let names = vals[table.val_index(schema.names())?].get_slice();
        let names = names.and_then(|names| names.iter().map(read_use).collect::<Option<Vec<_>>>());
        let names = names.ok_or_else(|| {
            TransformError::Database("a row of `body_outside` that cannot be read".to_string())
        })?;
        // One item can have several paths
        let mut links: BTreeMap<_, Vec<DataValue>> = BTreeMap::new();
        let mut gaps = BTreeSet::new();
        for OutsideUse {
            kind,
            paths,
            places,
        } in names
        {
            if let [path] = &paths[..]
                && STANDARD_LIBRARY.contains(&&path[0][..])
            {
                continue;
            }
            let asked = (kind, paths);
            if !known.contains_key(&asked) {
                let mut lookup = Lookup {
                    db,
                    packages,
                    offers,
                    names: Names {
                        spaces: spaces_of(&asked.0)?,
                        with_members: true,
                    },
                    open: Vec::new(),
                };
                let found = lookup.first_of(user, &asked.1)?;
                let found = found.and_then(|found| target_of(&asked.0, found));
                known.insert(asked.clone(), found);
            }
            let (kind, paths) = asked.clone();
            match &known[&asked] {
                Ok(target) => links.entry((*target, kind)).or_default().extend(places),
                Err(gap) => {
                    let (cause, ..) = gap.clone().columns();
                    gaps.extend(paths.iter().map(|path| (cause, path.join("::"))));
                }
            }
        }
        for (((target, target_kind), kind), mut places) in links {
            places.sort_unstable();
            let row = vec![
                owner.clone(),
                uuid_value(target),
                kind.into(),
                owner_kind.clone(),
                target_kind.into(),
                DataValue::List(places),
            ];
            add(BodyOutsideLinkSchema::SCHEMA.relation, row, 3);
        }
        if !gaps.is_empty() {
            let gaps = gaps.into_iter();
            let gaps = gaps.map(|(cause, path)| DataValue::List(vec![cause.into(), path.into()]));
            let row = vec![owner, owner_kind.clone(), DataValue::List(gaps.collect())];
            add(BodyOutsideGapSchema::SCHEMA.relation, row, 1);
        }
    }
    Ok(())
}
