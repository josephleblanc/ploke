//! Links from code to the items of other packages: from the paths in `body` to `body_outside`.

use super::*;
use crate::schema::body_uses::{
    GapCause, Limit, METHOD_CALL, Meant, STANDARD_LIBRARY, TARGET_TABLES,
};
use std::collections::HashSet;
use syn_parser::parser::bodies::UseKind;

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
        "Call" | "Value" | "Operator" => Ok(&[Space::Value]),
        "Literal" | "Type" | "Impl" => Ok(&[Space::Type]),
        "Pattern" => Ok(&[Space::Type, Space::Value]),
        _ => Err(unreadable(&format!("the kind of use `{kind}`"))),
    }
}

/// The one item that a use of this kind can mean.
fn target_of(kind: &str, found: BTreeSet<Item>) -> Result<Uuid, Gap> {
    let fits = |item: &Item| {
        let known = TARGET_TABLES.iter().find(|(table, _)| *table == item.table);
        let (_, target_kind) = known?;
        let is_type = ["Enum", "Trait", "TypeAlias"].contains(target_kind);
        let is_free = match kind {
            // Such a name is a new variable
            "Pattern" => is_type || ["Function", "Method"].contains(target_kind),
            "Type" | "Impl" => false,
            _ => is_type,
        };
        (!is_free).then_some(item.id)
    };
    let fitting: Vec<_> = found.iter().filter_map(fits).collect();
    match (&fitting[..], found.first()) {
        ([one], _) => Ok(*one),
        ([], Some(other)) => Err(Gap::OtherKind(other.id)),
        _ => Err(Gap::Ambiguous),
    }
}

fn unreadable(what: &str) -> TransformError {
    TransformError::Database(format!("a row of `body` cannot be read: {what}"))
}

/// An entry of `links` or `outside` in `body`.
struct Use<'v> {
    kind: &'v str,
    is_one_of: bool,
    to: &'v DataValue,
    places: &'v [DataValue],
}

fn read_uses(list: &DataValue) -> Result<Vec<Use<'_>>, TransformError> {
    let uses = list.get_slice().ok_or_else(|| unreadable("no list"))?;
    let uses = uses.iter().map(|one| {
        let Some([kind, how, to, places]) = one.get_slice() else {
            return Err(unreadable("not four parts"));
        };
        let how = how.get_str().and_then(Meant::from_name);
        Ok(Use {
            kind: kind.get_str().ok_or_else(|| unreadable("the kind"))?,
            is_one_of: how.ok_or_else(|| unreadable("how it is meant"))? == Meant::OneOf,
            to,
            places: places.get_slice().ok_or_else(|| unreadable("the places"))?,
        })
    });
    uses.collect()
}

/// Whether nothing can have the name at this path. Then another meaning of the same use is the right one.
fn is_nowhere(gap: &Gap) -> bool {
    match gap {
        Gap::NotExported(_) | Gap::OfTrait(_) | Gap::OtherKind(_) => true,
        Gap::StandardLibrary(_)
        | Gap::NotStored(_)
        | Gap::NoLibrary(_)
        | Gap::MaybeFromGlob(_)
        | Gap::MaybeFromFeature(_)
        | Gap::MaybeFromMacro(_)
        | Gap::InsideItem(_)
        | Gap::Ambiguous
        | Gap::Circle(_) => false,
    }
}

/// The rows of `open_code_at` and `open_code_total` for one crate, without the crate.
#[derive(Default)]
struct OpenCode {
    names: BTreeSet<(String, Uuid)>,
    /// By the package, the cause and more about it.
    owners: BTreeMap<[String; 3], BTreeSet<Uuid>>,
}

impl OpenCode {
    fn add<'n>(
        &mut self,
        owner: Uuid,
        limit: Limit,
        why: [&str; 3],
        kind: &str,
        path: impl IntoIterator<Item = &'n str>,
    ) {
        let is_named = matches!(limit, Limit::SameName | Limit::Renamed);
        for name in path.into_iter().filter(|name| is_named && !name.is_empty()) {
            let name = match kind == UseKind::MethodCall.as_str() {
                true => format!("{METHOD_CALL}{name}"),
                false => name.to_string(),
            };
            self.names.insert((name, owner));
        }
        if limit.has_any_name() {
            let why = why.map(str::to_string);
            self.owners.entry(why).or_default().insert(owner);
        }
    }

    /// `gaps` as in `body`.
    fn add_inside(&mut self, owner: Uuid, gaps: &DataValue) -> Result<(), TransformError> {
        for gap in gaps.get_slice().ok_or_else(|| unreadable("no gaps"))? {
            let Some([kind, cause, detail, path, _]) = gap.get_slice() else {
                return Err(unreadable("a gap has not five parts"));
            };
            let texts = [kind, cause, path].map(DataValue::get_str);
            let [Some(kind), Some(cause), Some(path)] = texts else {
                return Err(unreadable("a gap"));
            };
            let limit = GapCause::from_name(cause)
                .ok_or_else(|| unreadable(cause))?
                .limit();
            let detail = detail.get_str().unwrap_or_default();
            self.add(owner, limit, ["", cause, detail], kind, path.split("::"));
        }
        Ok(())
    }

    /// `gaps` as in `body_outside`, about `uses`.
    fn add_outside(
        &mut self,
        owner: Uuid,
        gaps: &[DataValue],
        uses: &[Use<'_>],
    ) -> Result<(), TransformError> {
        for gap in gaps {
            let Some([position, cause, detail]) = gap.get_slice() else {
                return Err(unreadable("a gap has not three parts"));
            };
            let position = position.get_int().and_then(|at| usize::try_from(at).ok());
            let one = position.and_then(|at| uses.get(at));
            let (Some(one), Some(cause)) = (one, cause.get_str()) else {
                return Err(unreadable("a gap to another package"));
            };
            // The other causes have the path here, and that is another one for each name
            let is_package = ["NotStored", "NoLibrary", "MaybeFromGlob"].contains(&cause);
            let detail = detail.get_str().filter(|_| is_package).unwrap_or_default();
            let path = one.to.get_slice().ok_or_else(|| unreadable("a path"))?;
            let path = path.iter().filter_map(DataValue::get_str);
            let package = path.clone().next().unwrap_or_default();
            let why = [package, cause, detail];
            self.add(owner, Limit::outside(cause), why, one.kind, path);
        }
        Ok(())
    }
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
    let schema = BodySchema::SCHEMA;
    let table = table_named(schema.relation)?;
    let column = |name: &str| table.val_index(name);
    let (links_at, outside_at) = (column(schema.links())?, column(schema.outside())?);
    let (gaps_at, kind_at) = (column(schema.gaps())?, column(schema.owner_kind())?);
    let mut open = OpenCode::default();
    // Code names the same item again and again
    let mut known: HashMap<(String, Vec<String>), Result<Uuid, Gap>> = HashMap::new();
    for (key, vals) in stored.rows(db, table)? {
        let owner = first_id(&key)?;
        open.add_inside(owner, &vals[gaps_at])?;
        let outside = read_uses(&vals[outside_at])?;
        let (mut links, mut in_std, mut gaps) = (Vec::new(), Vec::new(), Vec::new());

        let mut targets = BTreeSet::new();
        // The uses with a list of meanings, of which one is there
        let own = read_uses(&vals[links_at])?;
        let own = own.iter().filter(|one| one.is_one_of);
        let mut found: HashSet<_> = own
            .flat_map(|one| one.places.iter().map(|place| (one.kind, place)))
            .collect();
        let mut nowhere = Vec::new();
        for (at, one) in outside.iter().enumerate() {
            let path = one.to.get_slice().ok_or_else(|| unreadable("a path"))?;
            let path = path.iter().map(|name| name.get_str().map(str::to_string));
            let path: Option<Vec<_>> = path.collect();
            let path = path.ok_or_else(|| unreadable("a path"))?;
            let position = DataValue::from(at as i64);
            let has_it = one.places.iter().map(|place| (one.kind, place));
            if STANDARD_LIBRARY.contains(&&path[0][..]) {
                found.extend(has_it);
                continue;
            }
            let asked = (one.kind.to_string(), path);
            if !known.contains_key(&asked) {
                let mut lookup = Lookup {
                    db,
                    packages,
                    offers,
                    names: Names {
                        spaces: spaces_of(one.kind)?,
                        with_members: true,
                    },
                    open: Vec::new(),
                };
                let found = lookup.first_of(user, std::slice::from_ref(&asked.1))?;
                let found = found.and_then(|found| target_of(one.kind, found));
                known.insert(asked.clone(), found);
            }
            match &known[&asked] {
                Ok(target) => {
                    targets.insert(*target);
                    links.push(DataValue::List(vec![position, uuid_value(*target)]));
                    found.extend(has_it);
                }
                Err(Gap::StandardLibrary(paths)) => {
                    in_std.extend(paths.iter().map(|path| {
                        let path = path.iter().map(|name| name.as_str().into());
                        DataValue::List(vec![position.clone(), DataValue::List(path.collect())])
                    }));
                    found.extend(has_it);
                }
                Err(gap) => {
                    let is_nowhere = one.is_one_of && is_nowhere(gap);
                    let (cause, detail, _) = gap.clone().columns();
                    let detail = detail.map_or(DataValue::Null, DataValue::from);
                    let gap = DataValue::List(vec![position.clone(), cause.into(), detail]);

                    match is_nowhere {
                        true => nowhere.push((one, position, gap)),

                        false => {
                            gaps.push(gap);
                            found.extend(has_it);
                        }
                    }
                }
            }
        }
        let mut unmeant = Vec::new();
        for (one, position, gap) in nowhere {
            let mut places = one.places.iter();
            match places.all(|place| found.contains(&(one.kind, place))) {
                true => unmeant.push(position),
                false => gaps.push(gap),
            }
        }
        open.add_outside(owner, &gaps, &outside)?;
        let lists = [links, in_std, gaps, unmeant];
        if lists.iter().all(Vec::is_empty) {
            continue;
        }

        let owner = uuid_value(owner);
        for target in targets {
            let row = vec![
                uuid_value(user),
                uuid_value(target),
                owner.clone(),
                vals[kind_at].clone(),
            ];
            add(BodyOutsideUserSchema::SCHEMA.relation, row, 3);
        }
        let row = [vec![owner], lists.map(DataValue::List).to_vec()].concat();

        add(BodyOutsideSchema::SCHEMA.relation, row, 1);
    }
    for (name, owner) in open.names {
        let row = vec![uuid_value(user), name.into(), uuid_value(owner)];
        add(OpenCodeAtSchema::SCHEMA.relation, row, 3);
    }
    for ([package, cause, detail], owners) in open.owners {
        let row = [package, cause, detail].map(DataValue::from);
        let count = [DataValue::from(owners.len() as i64)];
        let row = [&[uuid_value(user)], &row[..], &count].concat();
        add(OpenCodeTotalSchema::SCHEMA.relation, row, 4);
    }
    Ok(())
}
