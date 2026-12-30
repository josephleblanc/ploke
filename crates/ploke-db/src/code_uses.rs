//! What the code of an item names, and whose code names an item, in all packages that are stored.
//!
//! Each answer has what is known and what is not. `x.glow()` needs the type of `x`, so it is listed by its name alone.
//! What stands inside a macro call that is not expanded is in neither list; [`uses_of`] names such calls.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use cozo::{DataValue, UuidWrapper};
use syn_parser::parser::bodies::UseKind;
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_uuid};
use crate::helpers::Moment;
use crate::item_text::two_numbers;
use crate::neighbors::{ItemAddress, addresses};
use crate::{Database, DbError, NodeType};

/// One item that names another in its code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeUse {
    /// The item at the other end of the question: what is named, or whose code it is.
    pub id: Uuid,
    pub address: ItemAddress,
    pub kind: UseKind,
    /// The names, in bytes from the start of the item whose code it is.
    pub places: Vec<Range<usize>>,
}

/// Why a name in code has no link.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unlinked {
    /// `x.glow()`
    MethodCall,
    MacroCall,
    /// The standard library, or a package that is not stored.
    NotStored,
    /// The code cannot be read, so nothing is known about its names.
    Unread,
    /// As `body_gap` and `body_outside_gap` have it.
    Other(String),
}

/// A name in code without a link.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnlinkedName {
    /// As written, or in full if it leads to a dependency. Empty for code that cannot be read.
    pub path: String,
    pub cause: Unlinked,
}

/// What the code of an item names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uses {
    pub known: Vec<CodeUse>,
    pub unlinked: Vec<UnlinkedName>,
}

/// Someone who may name the item: the name fits, and what it leads to is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PossibleUser {
    pub id: Uuid,
    pub address: ItemAddress,
    pub name: UnlinkedName,
}

/// Whose code names an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Users {
    pub known: Vec<CodeUse>,
    pub possible: Vec<PossibleUser>,
}

/// The kinds of items that have code.
const OWNERS: [NodeType; 6] = [
    NodeType::Function,
    NodeType::Method,
    NodeType::Const,
    NodeType::AssocConst,
    NodeType::Static,
    NodeType::Macro,
];

const USES: &str = r#"
?[other, kind, places] := owner = $id,
    *body_link{ owner_id: owner, target_id: other, kind, places @ 'NOW' }
?[other, kind, places] := owner = $id,
    *body_outside_link{ owner_id: owner, position, target_id: other @ 'NOW' },
    *body_outside{ owner_id: owner, position, kind, places @ 'NOW' }
"#;

const USERS: &str = r#"
?[other, kind, places] := target = $id,
    *body_link{ owner_id: other, target_id: target, kind, places @ 'NOW' }
?[other, kind, places] := target = $id,
    *body_outside_link{ owner_id: other, position, target_id: target @ 'NOW' },
    *body_outside{ owner_id: other, position, kind, places @ 'NOW' }
"#;

/// Names inside the package, and names that lead out of it.
const UNLINKED: [&str; 2] = [
    "?[owner, methods, macros, outside, others] := owner = $id,
        *body_gap{ owner_id: owner, methods, macros, outside, others @ 'NOW' }",
    "?[owner, cause, paths] := owner = $id, *body_outside_gap{ owner_id: owner, position, cause @ 'NOW' },
        *body_outside{ owner_id: owner, position, paths @ 'NOW' }",
];

/// Reads both tables, and leaves out early what cannot fit.
const POSSIBLE: [&str; 2] = [
    "?[owner, methods, macros, outside, others] :=
        *body_gap{ owner_id: owner, methods, others @ 'NOW' },
        is_in($name, methods) || str_includes(to_string(others), $name), macros = [], outside = []",
    "missing[owner, position, cause] := *body_outside_gap{ owner_id: owner, position, cause @ 'NOW' },
        !is_in(cause, ['NotStored', 'StandardLibrary'])
     ?[owner, cause, paths] := missing[owner, position, cause],
        *body_outside{ owner_id: owner, position, paths @ 'NOW' }",
];

/// What the code of `owner` names. An error for an item that has no code, such as a struct.
pub fn uses_of(db: &Database, owner: Uuid) -> Result<Uses, DbError> {
    let now = Moment::now(db);
    let address = address_of(now, owner)?;
    if !OWNERS
        .iter()
        .any(|kind| kind.relation_str() == address.kind)
    {
        return Err(DbError::QueryConstruction(format!(
            "`{}` is a {}, which has no code",
            address.name, address.kind
        )));
    }
    let found = now.rows(USES, one("id", id_value(owner)))?;
    let names = unlinked(now, UNLINKED, one("id", id_value(owner)))?;
    Ok(Uses {
        known: read_uses(now, found)?,
        unlinked: names.into_iter().map(|(_, name)| name).collect(),
    })
}

/// Whose code names `item`: a function, method, constant, static, struct, union or variant. An error for other items,
/// which code names only on the way to one of these.
pub fn users_of(db: &Database, item: Uuid) -> Result<Users, DbError> {
    let now = Moment::now(db);
    let address = address_of(now, item)?;
    let tables = &ploke_transform::schema::body_uses::TARGET_TABLES;
    if !tables.iter().any(|(table, _)| *table == address.kind) {
        return Err(DbError::QueryConstruction(format!(
            "`{}` is a {}, for which no uses in code are stored",
            address.name, address.kind
        )));
    }
    let found = now.rows(USERS, one("id", id_value(item)))?;
    let known = read_uses(now, found)?;

    let is_method = address.kind == NodeType::Method.relation_str();
    let may_mean = |name: &UnlinkedName| {
        let last = name.path.rsplit("::").next();
        last == Some(&address.name[..])
            && match name.cause {
                Unlinked::MethodCall => is_method,
                Unlinked::Other(_) => true,
                Unlinked::MacroCall | Unlinked::NotStored | Unlinked::Unread => false,
            }
    };
    let name = DataValue::from(address.name.as_str());
    let mut names = unlinked(now, POSSIBLE, one("name", name))?;
    names.retain(|(_, name)| may_mean(name));
    let ids = names.iter().map(|(owner, _)| *owner).collect();
    let places = addresses_of(now, &ids)?;
    let possible = names.into_iter().map(|(id, name)| PossibleUser {
        id,
        address: places[&id].clone(),
        name,
    });
    let mut possible: Vec<_> = possible.collect();
    possible.sort_by(|a, b| (&a.address, &a.name).cmp(&(&b.address, &b.name)));
    Ok(Users { known, possible })
}

fn one(name: &str, value: DataValue) -> BTreeMap<String, DataValue> {
    BTreeMap::from([(name.to_string(), value)])
}

fn id_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

fn read_uses(now: Moment, rows: Vec<Vec<DataValue>>) -> Result<Vec<CodeUse>, DbError> {
    // An item of another package can have several paths, each with a row
    let mut found: BTreeMap<(Uuid, String), Vec<(usize, usize)>> = BTreeMap::new();
    for row in &rows {
        let places = row[2].get_slice().unwrap_or_default().iter();
        let places = places.map(two_numbers).collect::<Result<Vec<_>, _>>()?;
        let key = (to_uuid(&row[0])?, to_string(&row[1])?);
        found.entry(key).or_default().extend(places);
    }
    let ids = found.keys().map(|(id, _)| *id).collect();
    let addresses = addresses_of(now, &ids)?;
    let uses = found.into_iter().map(|((id, kind), mut places)| {
        places.sort_unstable();
        Ok(CodeUse {
            id,
            address: addresses[&id].clone(),
            kind: read_kind(&kind)?,
            places: places.into_iter().map(|(start, end)| start..end).collect(),
        })
    });
    let mut uses = uses.collect::<Result<Vec<_>, DbError>>()?;
    uses.sort_by(|a, b| (&a.address, a.kind.as_str()).cmp(&(&b.address, b.kind.as_str())));
    Ok(uses)
}

fn read_kind(kind: &str) -> Result<UseKind, DbError> {
    let kinds = [
        UseKind::Call,
        UseKind::Value,
        UseKind::Literal,
        UseKind::Pattern,
    ];
    let known = kinds.into_iter().find(|known| known.as_str() == kind);
    known.ok_or_else(|| DbError::Cozo(format!("unknown kind of use `{kind}`")))
}

/// The names without a link, each with its owner. `scripts` are for `body_gap` and for `body_outside_gap`.
fn unlinked(
    now: Moment,
    [inside, outside]: [&str; 2],
    params: BTreeMap<String, DataValue>,
) -> Result<BTreeSet<(Uuid, UnlinkedName)>, DbError> {
    let mut found = BTreeSet::new();
    for row in now.rows(inside, params.clone())? {
        let owner = to_uuid(&row[0])?;
        let mut add = |path, cause| found.insert((owner, UnlinkedName { path, cause }));
        for path in to_string_list(&row[1])? {
            add(path, Unlinked::MethodCall);
        }
        for path in to_string_list(&row[2])? {
            add(path, Unlinked::MacroCall);
        }
        for path in to_string_list(&row[3])? {
            add(path, Unlinked::NotStored);
        }
        for other in row[4].get_slice().unwrap_or_default() {
            let [cause, path] = to_string_list(other)?.try_into().map_err(|other| {
                DbError::Cozo(format!("expected a cause and a path, found {other:?}"))
            })?;
            let cause = match &cause[..] {
                "unread code" => Unlinked::Unread,
                _ => Unlinked::Other(cause),
            };
            add(path, cause);
        }
    }
    for row in now.rows(outside, params)? {
        let owner = to_uuid(&row[0])?;
        let cause = match &to_string(&row[1])?[..] {
            "NotStored" | "StandardLibrary" => Unlinked::NotStored,
            other => Unlinked::Other(other.to_string()),
        };
        for path in row[2].get_slice().unwrap_or_default() {
            let path = to_string_list(path)?.join("::");
            let cause = cause.clone();
            found.insert((owner, UnlinkedName { path, cause }));
        }
    }
    Ok(found)
}

fn address_of(now: Moment, id: Uuid) -> Result<ItemAddress, DbError> {
    let mut found = addresses_of(now, &BTreeSet::from([id]))?;
    Ok(found.remove(&id).expect("each has one"))
}

/// The address of each of `ids`. For a variant, its enum follows the path of the module.
fn addresses_of(now: Moment, ids: &BTreeSet<Uuid>) -> Result<BTreeMap<Uuid, ItemAddress>, DbError> {
    let script = "wanted[id] <- $ids
        ?[id, name, owner_id] := wanted[id], *variant{ id, name, owner_id @ 'NOW' }";
    let rows = now.rows(script, Database::ids_param(ids))?;
    let variants = rows.iter().map(|row| {
        let of = to_uuid(&row[2])?;
        Ok((to_uuid(&row[0])?, (to_string(&row[1])?, of)))
    });
    let variants = variants.collect::<Result<BTreeMap<_, _>, DbError>>()?;
    let mut others = ids.clone();
    others.retain(|id| !variants.contains_key(id));
    others.extend(variants.values().map(|(_, of)| *of));
    let mut found = addresses(now, &others)?;
    for (id, (name, of)) in variants {
        if let Some(around) = found.get(&of).cloned() {
            let mut module_path = around.module_path;
            module_path.push(around.name);
            let address = ItemAddress {
                module_path,
                name,
                kind: NodeType::Variant.relation_str(),
                file_path: around.file_path,
            };
            found.insert(id, address);
        }
    }
    match ids.iter().find(|id| !found.contains_key(id)) {
        Some(_) => Err(DbError::NotFound),
        None => Ok(found),
    }
}
