//! What the code of an item names, and whose code names an item, in all packages that are stored.
//!
//! Each answer has what is known and what is not. `x.glow()` needs the type of `x`, so it is listed by its name alone.
//! What stands inside a macro call that is not expanded is in neither list; [`uses_of`] names such calls.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use cozo::{DataValue, UuidWrapper};
use ploke_transform::schema::body_uses::{STANDARD_LIBRARY, TARGET_TABLES};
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
    /// A call of what a value holds: `run()` for a parameter `run`. The path is empty for `make()()`.
    OfValue,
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

/// Inside a package, and between two.
const USES: &str = "
?[other, kind, places] := owner = $id,
    *body_link{ owner_id: owner, target_id: other, kind, places @ 'NOW' }
?[other, kind, places] := owner = $id,
    *body_outside_link{ owner_id: owner, target_id: other, kind, places @ 'NOW' }
";

const USERS: &str = "
?[other, kind, places] := target = $id,
    *body_link{ owner_id: other, target_id: target, kind, places @ 'NOW' }
?[other, kind, places] := target = $id,
    *body_outside_link{ owner_id: other, target_id: target, kind, places @ 'NOW' }
";

/// The lists of the names without a link.
const UNLINKED: &str = "
own[owner, methods, macros, others] := owner = $id,
    *body_gap{ owner_id: owner, methods, macros, others @ 'NOW' }
?[owner, kind, names] := own[owner, names, _, _], kind = 'methods'
?[owner, kind, names] := own[owner, _, names, _], kind = 'macros'
?[owner, kind, names] := own[owner, _, _, names], kind = 'others'
?[owner, kind, names] := owner = $id, *body_outside_gap{ owner_id: owner, names @ 'NOW' }, kind = 'others'
";

const OUTSIDE: &str = "?[owner, names] := *body_outside{ owner_id: owner, names @ 'NOW' }";
const OUTSIDE_OF_ONE: &str =
    "?[owner, names] := owner = $id, *body_outside{ owner_id: owner, names @ 'NOW' }";

/// Reads both tables in full.
const CALLS_OF_METHODS: &str = "
?[owner, kind, names] := *body_gap{ owner_id: owner, methods @ 'NOW' }, is_in($name, methods),
    names = [$name], kind = 'methods'
";
const OTHER_NAMES: &str = "
?[owner, kind, names] := *body_gap{ owner_id: owner, others: names @ 'NOW' }, names != [], kind = 'others'
?[owner, kind, names] := *body_outside_gap{ owner_id: owner, names @ 'NOW' }, kind = 'others'
";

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
    let names = unlinked(now, UNLINKED, one("id", id_value(owner)), |_| true)?;
    let mut names: BTreeSet<_> = names.into_iter().map(|(_, name)| name).collect();
    for (_, name) in outside(now, OUTSIDE_OF_ONE, one("id", id_value(owner)))? {
        if let [path] = &name.paths[..]
            && STANDARD_LIBRARY.contains(&&path[0][..])
        {
            names.insert(UnlinkedName {
                path: path.join("::"),
                cause: Unlinked::NotStored,
            });
        }
    }
    Ok(Uses {
        known: read_uses(now, found)?,
        unlinked: names.into_iter().collect(),
    })
}

/// Whose code names `item`: a function, method, constant, static, struct, union or variant. An error for other items,
/// which code names only on the way to one of these.
pub fn users_of(db: &Database, item: Uuid) -> Result<Users, DbError> {
    let now = Moment::now(db);
    let address = address_of(now, item)?;
    if !TARGET_TABLES
        .iter()
        .any(|(table, _)| *table == address.kind)
    {
        return Err(DbError::QueryConstruction(format!(
            "`{}` is a {}, for which no uses in code are stored",
            address.name, address.kind
        )));
    }
    let found = now.rows(USERS, one("id", id_value(item)))?;
    let known = read_uses(now, found)?;

    let may_mean = |path: &str| path.rsplit("::").next() == Some(&address.name[..]);
    let mut names = unlinked(now, OTHER_NAMES, BTreeMap::new(), may_mean)?;
    names.retain(|(_, name)| matches!(name.cause, Unlinked::Other(_)));
    if address.kind == NodeType::Method.relation_str() {
        let name = one("name", address.name.as_str().into());
        names.extend(unlinked(now, CALLS_OF_METHODS, name, |_| true)?);
    }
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

/// Whose code names `path`, or something below it, in a package that need not be stored: `["std", "process"]` finds
/// `std::process::Command::new`. Only the path counts that the code or its imports have, so an item that has two is not
/// found by the other one. A name that can also come from another glob import is among them.
pub fn users_of_path(db: &Database, path: &[&str]) -> Result<Vec<CodeUse>, DbError> {
    let now = Moment::now(db);
    let mut found = Found::new();
    for (owner, name) in outside(now, OUTSIDE, BTreeMap::new())? {
        let is_below = |own: &Vec<String>| {
            own.len() >= path.len() && own.iter().zip(path).all(|(own, name)| own == name)
        };
        if name.paths.iter().any(is_below) {
            let places = found.entry((owner, name.kind)).or_default();
            places.extend(name.places);
        }
    }
    with_addresses(now, found)
}

fn one(name: &str, value: DataValue) -> BTreeMap<String, DataValue> {
    BTreeMap::from([(name.to_string(), value)])
}

fn id_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

/// The places by owner and kind, or by target and kind.
type Found = BTreeMap<(Uuid, String), Vec<(usize, usize)>>;

/// A name in `body_outside`.
struct OutsideName {
    kind: String,
    paths: Vec<Vec<String>>,
    places: Vec<(usize, usize)>,
}

fn outside(
    now: Moment,
    script: &str,
    params: BTreeMap<String, DataValue>,
) -> Result<Vec<(Uuid, OutsideName)>, DbError> {
    let mut found = Vec::new();
    for row in now.rows(script, params)? {
        let owner = to_uuid(&row[0])?;
        for name in row[1].get_slice().unwrap_or_default() {
            let Some([kind, paths, places]) = name.get_slice() else {
                return Err(DbError::Cozo(format!("cannot read the name {name:?}")));
            };
            let paths = paths.get_slice().unwrap_or_default().iter();
            let name = OutsideName {
                kind: to_string(kind)?,
                paths: paths.map(to_string_list).collect::<Result<_, _>>()?,
                places: read_places(places)?,
            };
            found.push((owner, name));
        }
    }
    Ok(found)
}

fn read_uses(now: Moment, rows: Vec<Vec<DataValue>>) -> Result<Vec<CodeUse>, DbError> {
    let mut found = Found::new();
    for row in &rows {
        let places = read_places(&row[2])?;
        let key = (to_uuid(&row[0])?, to_string(&row[1])?);
        found.entry(key).or_default().extend(places);
    }
    with_addresses(now, found)
}

fn read_places(places: &DataValue) -> Result<Vec<(usize, usize)>, DbError> {
    let places = places.get_slice().unwrap_or_default().iter();
    places.map(two_numbers).collect()
}

fn with_addresses(now: Moment, found: Found) -> Result<Vec<CodeUse>, DbError> {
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

/// The names without a link that `fits` takes, each with its owner.
fn unlinked(
    now: Moment,
    script: &str,
    params: BTreeMap<String, DataValue>,
    fits: impl Fn(&str) -> bool,
) -> Result<BTreeSet<(Uuid, UnlinkedName)>, DbError> {
    let mut found = BTreeSet::new();
    for row in now.rows(script, params)? {
        let owner = to_uuid(&row[0])?;
        let kind = to_string(&row[1])?;
        for name in row[2].get_slice().unwrap_or_default() {
            let (cause, path) = match (&kind[..], name.get_slice()) {
                ("others", Some([cause, path])) => (to_string(cause)?, path),
                _ => (kind.clone(), name),
            };
            let path = to_string(path)?;
            if !fits(&path) {
                continue;
            }
            let cause = match &cause[..] {
                "methods" => Unlinked::MethodCall,
                "macros" => Unlinked::MacroCall,
                "NotStored" | "StandardLibrary" => Unlinked::NotStored,
                "unread code" => Unlinked::Unread,
                "a value" => Unlinked::OfValue,
                _ => Unlinked::Other(cause),
            };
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
        Some(id) => Err(DbError::Cozo(format!("the item {id} has no address"))),
        None => Ok(found),
    }
}
