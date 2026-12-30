//! What the code of an item names, and whose code names an item, in all packages that are stored.
//!
//! An answer is [`Answer::All`] only if nothing is missing: no name without a link, no macro call that is not expanded,
//! and no code that was not read.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use cozo::{DataValue, UuidWrapper};
use ploke_core::Answer;
use ploke_transform::schema::body_uses::{
    CODE_ITSELF, GapCause, Meant, STANDARD_LIBRARY, TARGET_TABLES,
};
use syn_parser::parser::bodies::UseKind;
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_usize, to_uuid};
use crate::helpers::Moment;
use crate::item_text::two_numbers;
use crate::neighbors::{ItemAddress, addresses};
use crate::package_links::LinkGap;
use crate::{Database, DbError, NodeType};

/// Bytes from the start of the item whose code it is.
pub type Places = Vec<Range<usize>>;

/// What a name in code leads to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    Item(Uuid),
    /// A full path into the standard library, which is never stored.
    Std(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeUse {
    pub target: Target,
    pub kind: UseKind,
    pub how: Meant,
    pub places: Places,
}

/// Why code can lead to more than what is known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// Within the package, with more about it.
    Inside(GapCause, Option<String>),
    /// The path leads to another package, and is not found there.
    Outside(LinkGap),
    /// The type or trait of another package has no such item of its own. A trait can bring it.
    OfTrait,
    /// The path leads through an alias to a type of a third package.
    ThroughAlias,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeGap {
    /// `None` if it is about the code itself and not about a name in it.
    pub kind: Option<UseKind>,
    pub cause: Cause,
    /// As written, or in full if it leads to another package. Empty for what has no name.
    pub path: String,
    pub places: Places,
}

/// An item whose code names the item that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub kind: UseKind,
    pub how: Meant,
    pub places: Places,
}

/// Why there can be more users than those that are known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserGap {
    /// This item names something that is called like the one that was asked for.
    SameName { id: Uuid, gap: CodeGap },
    /// The code of so many items has something that can name anything.
    Anything { cause: Cause, items: usize },
    /// It is an item of an impl. This code names the item of the trait and can run that of any impl.
    ThroughTrait(User),
    /// It is an item of an impl of a trait that is not stored. Whoever has the type can run it, also without a name.
    TraitOutside,
}

/// The items that have code.
const OWNERS: [NodeType; 6] = [
    NodeType::Function,
    NodeType::Method,
    NodeType::Const,
    NodeType::AssocConst,
    NodeType::Static,
    NodeType::Macro,
];

const BODY: &str = "
?[owner, links, outside, gaps] := owner = $id, *body{ owner_id: owner, links, outside, gaps @ 'NOW' }
";
const FOUND_OUTSIDE: &str = "
?[owner, links, in_std, gaps, unmeant] := owner = $id, *body_outside{ owner_id: owner, links, in_std, gaps, unmeant @ 'NOW' }
";

/// The rows of those that name the item, by the tables that start with it.
const BODIES_OF_USERS: &str = "
crate[id] := *crate_context{ id @ 'NOW' }
user[owner] := *body_user{ target_id: $id, owner_id: owner @ 'NOW' }
user[owner] := crate[id], *body_outside_user{ crate_id: id, target_id: $id, owner_id: owner @ 'NOW' }
?[owner, links, outside, gaps] := user[owner], *body{ owner_id: owner, links, outside, gaps @ 'NOW' }
";
const FOUND_OF_USERS: &str = "
crate[id] := *crate_context{ id @ 'NOW' }
user[owner] := *body_user{ target_id: $id, owner_id: owner @ 'NOW' }
user[owner] := crate[id], *body_outside_user{ crate_id: id, target_id: $id, owner_id: owner @ 'NOW' }
?[owner, links, in_std, gaps, unmeant] := user[owner], *body_outside{ owner_id: owner, links, in_std, gaps, unmeant @ 'NOW' }
";

const ALL_BODIES: &str = "
?[owner, links, outside, gaps] := *body{ owner_id: owner, outside, gaps @ 'NOW' }, links = []
";
const ALL_WITH_LINKS: &str =
    "?[owner, links, outside, gaps] := *body{ owner_id: owner, links, outside, gaps @ 'NOW' }";
const ALL_OUTSIDE: &str = "

?[owner, links, in_std, gaps, unmeant] := *body_outside{ owner_id: owner, links, in_std, gaps, unmeant @ 'NOW' }
";

/// For an item of an impl of a trait: null, and the item of the trait if it is stored.
const TRAIT_ITEMS: &str = "
asked[impl, name] := *method{ id: $id, owner_id: impl, name @ 'NOW' }
asked[impl, name] := *assoc_const{ id: $id, owner_id: impl, name @ 'NOW' }
header[name, type] := asked[impl, name], *type_use{ owner_id: impl, root_type_id: type, role @ 'NOW' },
    role == 'ImplTrait'
trait[name, id] := header[name, type], *type_relation{ source_id: type, target_id: id @ 'NOW' }
trait[name, id] := header[name, type], *outside_link{ source_id: type, target_id: id @ 'NOW' }
item[name, id] := trait[name, trait], *syntax_edge{ source_id: trait, target_id: id, relation_kind @ 'NOW' },
    relation_kind == 'TraitAssociatedItem'
?[item] := header[_, _], item = null
?[item] := item[name, item], *method{ id: item, name @ 'NOW' }
?[item] := item[name, item], *assoc_const{ id: item, name @ 'NOW' }
";

/// What a gap in some code can lead to.
enum Limit {
    /// No item that is named there. What a value holds was named where the value was made, and code in another language
    /// names nothing.
    Nothing,
    /// Only something with this name.
    SameName,
    /// Something with this name, or anything by a `use .. as ..` that is not known.
    Renamed,
    Anything,
}

impl Cause {
    fn read(cause: &str, detail: Option<&str>) -> Result<Self, DbError> {
        Ok(match cause {
            "OfTrait" => Self::OfTrait,
            "InsideItem" => Self::ThroughAlias,
            _ => Self::Outside(LinkGap::read(cause, detail)?),
        })
    }

    fn limit(&self) -> Limit {
        use GapCause::*;
        match self {
            Self::Inside(OfValue | Foreign, _) => Limit::Nothing,
            Self::Inside(NeedsTypes | NoSuchItem | Doubt, _) | Self::OfTrait => Limit::SameName,
            Self::Inside(Name | InBody | MaybeMade, _) | Self::Outside(_) => Limit::Renamed,
            Self::ThroughAlias => Limit::SameName,
            Self::Inside(MacroCall | Derived | Unread | UnreadPart | Attribute, _) => {
                Limit::Anything
            }
        }
    }
}

/// What the code of `owner` names. An error for an item that has no code, such as a struct.
pub fn uses_of(db: &Database, owner: Uuid) -> Result<Answer<Vec<CodeUse>, CodeGap>, DbError> {
    let now = Moment::now(db);
    let mut found = Bodies::read(now, BODY, FOUND_OUTSIDE, id_param(owner))?;
    match found.0.pop() {
        Some(body) => Ok(Answer::new(body.uses, body.gaps)),
        None => {
            let address = address_of(db, owner)?;
            let has_code = OWNERS
                .iter()
                .any(|kind| kind.relation_str() == address.kind);
            Err(match has_code {
                true => DbError::Cozo(format!("the code of `{}` was not stored", address.name)),
                false => DbError::QueryConstruction(format!(
                    "`{}` is a {}, which has no code",
                    address.name, address.kind
                )),
            })
        }
    }
}

/// The same for all items that can have code. For ploke, with 43,000 of them, that takes a few seconds.
pub fn uses_of_all(db: &Database) -> Result<Vec<(Uuid, Answer<Vec<CodeUse>, CodeGap>)>, DbError> {
    let now = Moment::now(db);
    let all = Bodies::read(now, ALL_WITH_LINKS, ALL_OUTSIDE, BTreeMap::new())?;
    let all = all.0.into_iter();
    Ok(all
        .map(|body| (body.owner, Answer::new(body.uses, body.gaps)))
        .collect())
}

/// Whose code names `item`: something that has code, or a type or trait. An error for other items, such as modules, which
/// code names only on the way to one of these. For `Mode::Off`, that is `Off` and not `Mode`.
pub fn users_of(db: &Database, item: Uuid) -> Result<Answer<Vec<User>, UserGap>, DbError> {
    let now = Moment::now(db);
    let address = address_of(db, item)?;
    let mut targets = TARGET_TABLES.iter();
    if !targets.any(|(table, _)| *table == address.kind) {
        return Err(DbError::QueryConstruction(format!(
            "`{}` is a {}, for which no uses in code are stored",
            address.name, address.kind
        )));
    }
    let known = named_users(now, item)?;
    let mut gaps = Vec::new();
    let of_trait = now.rows(TRAIT_ITEMS, id_param(item))?;
    let is_of_trait = !of_trait.is_empty();
    let of_trait: Vec<_> = of_trait
        .iter()
        .filter(|row| row[0] != DataValue::Null)
        .collect();
    if is_of_trait && of_trait.is_empty() {
        gaps.push(UserGap::TraitOutside);
    }
    for row in of_trait {
        let users = named_users(now, to_uuid(&row[0])?)?;
        gaps.extend(users.into_iter().map(UserGap::ThroughTrait));
    }

    let is_method = address.kind == NodeType::Method.relation_str();
    let has_name = |gap: &CodeGap| {
        (gap.kind != Some(UseKind::MethodCall) || is_method)
            && gap.path.rsplit("::").next() == Some(&address.name[..])
    };
    let mut anything = Anything::default();
    for body in Bodies::gaps_of_all(now)?.0 {
        for gap in body.gaps {
            match gap.cause.limit() {
                Limit::SameName | Limit::Renamed if has_name(&gap) => {
                    gaps.push(UserGap::SameName {
                        id: body.owner,
                        gap,
                    });
                }
                Limit::Nothing | Limit::SameName => {}
                Limit::Renamed | Limit::Anything => anything.add(body.owner, gap.cause),
            }
        }
    }
    gaps.extend(anything.gaps());
    Ok(Answer::new(known, gaps))
}

/// Whose code names `path` in the standard library, or something below it: `["std", "process"]` finds
/// `std::process::Command::new`. Only the path counts that the code or its imports have, so an item that has two, such as
/// `core::mem::drop`, is not found by the other one.
pub fn users_of_path(db: &Database, path: &[&str]) -> Result<Answer<Vec<User>, UserGap>, DbError> {
    let now = Moment::now(db);
    let mut known = Vec::new();
    let mut anything = Anything::default();
    for body in Bodies::gaps_of_all(now)?.0 {
        let uses = body.uses.into_iter().filter(|one| match &one.target {
            Target::Std(own) => {
                own.len() >= path.len() && own.iter().zip(path).all(|(own, name)| own == name)
            }
            Target::Item(_) => false,
        });
        known.extend(uses.map(|one| one.of(body.owner)));
        for gap in body.gaps {
            match gap.cause.limit() {
                Limit::Nothing => {}
                // `x.spawn()` leads below the path too
                Limit::SameName | Limit::Renamed | Limit::Anything => {
                    anything.add(body.owner, gap.cause)
                }
            }
        }
    }
    Ok(Answer::new(known, anything.gaps().collect()))
}

/// The owners of gaps that have no name to compare.
#[derive(Default)]
struct Anything(BTreeMap<Cause, BTreeSet<Uuid>>);

impl Anything {
    fn add(&mut self, owner: Uuid, cause: Cause) {
        self.0.entry(cause).or_default().insert(owner);
    }

    fn gaps(self) -> impl Iterator<Item = UserGap> {
        self.0.into_iter().map(|(cause, owners)| {
            let items = owners.len();
            UserGap::Anything { cause, items }
        })
    }
}

/// The uses that lead to `item`.
fn named_users(now: Moment, item: Uuid) -> Result<Vec<User>, DbError> {
    let mut found = Vec::new();
    let bodies = Bodies::read(now, BODIES_OF_USERS, FOUND_OF_USERS, id_param(item))?;
    for body in bodies.0 {
        let uses = body.uses.into_iter();
        let uses = uses.filter(|one| one.target == Target::Item(item));
        found.extend(uses.map(|one| one.of(body.owner)));
    }
    Ok(found)
}

impl CodeUse {
    fn of(self, id: Uuid) -> User {
        let Self {
            kind, how, places, ..
        } = self;
        User {
            id,
            kind,
            how,
            places,
        }
    }
}

fn id_param(id: Uuid) -> BTreeMap<String, DataValue> {
    BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(id)))])
}

/// What is stored of the code of one item.
struct Body {
    owner: Uuid,
    uses: Vec<CodeUse>,
    gaps: Vec<CodeGap>,
}

/// In the order of the owners.
struct Bodies(Vec<Body>);

impl Bodies {
    /// `own` gives rows of `body`, and `found` those of `body_outside` for the same owners, if they have one.
    fn read(
        now: Moment,
        own: &str,
        found: &str,
        params: BTreeMap<String, DataValue>,
    ) -> Result<Self, DbError> {
        let rows = now.rows(found, params.clone())?;
        let outside = rows.iter().map(|row| Ok((to_uuid(&row[0])?, &row[1..])));
        let outside = outside.collect::<Result<HashMap<_, _>, DbError>>()?;
        let rows = now.rows(own, params)?;
        let bodies = rows.iter().map(|row| {
            let owner = to_uuid(&row[0])?;
            Body::read(owner, &row[1..], outside.get(&owner).copied())
        });
        Ok(Self(bodies.collect::<Result<_, _>>()?))
    }

    /// Of all items, without the links to items of the same package.
    fn gaps_of_all(now: Moment) -> Result<Self, DbError> {
        Self::read(now, ALL_BODIES, ALL_OUTSIDE, BTreeMap::new())
    }
}

impl Body {
    fn read(owner: Uuid, own: &[DataValue], found: Option<&[DataValue]>) -> Result<Self, DbError> {
        let [links, outside, gaps] = own else {
            return Err(unreadable("its columns"));
        };
        let mut uses = BTreeMap::new();
        let mut add = |target: Target, kind: UseKind, how: Meant, places: Places| {
            let known: &mut Places = uses.entry((target, kind, how)).or_default();
            known.extend(places);
        };
        for link in entries(links)? {
            let [kind, how, id, places] = link else {
                return Err(unreadable("a link"));
            };
            let target = Target::Item(to_uuid(id)?);
            add(
                target,
                read_kind(kind)?,
                read_how(how)?,
                read_places(places)?,
            );
        }

        let mut ends = Ends::read(found)?;
        let mut all_gaps = Vec::new();
        for (position, name) in entries(outside)?.into_iter().enumerate() {
            let [kind, how, path, places] = name else {
                return Err(unreadable("a name of another package"));
            };
            let (kind, how) = (read_kind(kind)?, read_how(how)?);
            let (path, places) = (to_string_list(path)?, read_places(places)?);
            let end = ends.0.remove(&position);
            if STANDARD_LIBRARY.contains(&&path[0][..]) {
                if !matches!(end, Some(End::Unmeant)) {
                    add(Target::Std(path), kind, how, places);
                }
                continue;
            }
            match end {
                Some(End::Targets(targets)) => {
                    let how = match targets.len() {
                        1 => how,
                        _ => Meant::OneOf,
                    };
                    for target in targets {
                        add(target, kind, how, places.clone());
                    }
                }
                Some(End::Gap(cause)) => all_gaps.push(CodeGap {
                    kind: Some(kind),
                    cause,
                    path: path.join("::"),
                    places,
                }),
                Some(End::Unmeant) => {}
                None => {
                    return Err(DbError::Cozo(format!(
                        "`{}` in the code of {owner} was never looked up in other packages",
                        path.join("::")
                    )));
                }
            }
        }

        for gap in entries(gaps)? {
            let [kind, cause, detail, path, places] = gap else {
                return Err(unreadable("a gap"));
            };
            let cause = to_string(cause)?;
            let known = GapCause::from_name(&cause).ok_or_else(|| unreadable(&cause))?;
            all_gaps.push(CodeGap {
                kind: match kind.get_str() {
                    Some(CODE_ITSELF) => None,
                    _ => Some(read_kind(kind)?),
                },
                cause: Cause::Inside(known, detail.get_str().map(str::to_string)),
                path: to_string(path)?,
                places: read_places(places)?,
            });
        }
        // One of several is meant for sure if the others turned out to be nowhere.
        let mut others: HashMap<_, usize> = HashMap::new();
        let all_uses = uses.iter().map(|((_, kind, _), places)| (*kind, places));
        let open = all_gaps
            .iter()
            .filter_map(|gap| Some((gap.kind?, &gap.places)));
        for (kind, places) in all_uses.chain(open) {
            for place in places {
                *others.entry((kind, place.clone())).or_default() += 1;
            }
        }
        let uses = uses
            .into_iter()
            .map(|((target, kind, mut how), mut places)| {
                let is_alone = |place: &Range<usize>| others[&(kind, place.clone())] == 1;
                if how == Meant::OneOf && places.iter().all(is_alone) {
                    how = Meant::One;
                }
                places.sort_unstable_by_key(|place| (place.start, place.end));
                CodeUse {
                    target,
                    kind,
                    how,
                    places,
                }
            });
        Ok(Self {
            owner,
            uses: uses.collect(),
            gaps: all_gaps,
        })
    }
}

/// Where a path into another package leads.
enum End {
    /// Several of the standard library are alternatives.
    Targets(Vec<Target>),
    Gap(Cause),
    /// Another meaning of the same names is the right one.
    Unmeant,
}

/// By the position of the path in `body.outside`.
struct Ends(HashMap<usize, End>);

impl Ends {
    fn read(row: Option<&[DataValue]>) -> Result<Self, DbError> {
        let mut ends = HashMap::new();
        let Some(row) = row else {
            return Ok(Self(ends));
        };
        let [links, in_std, gaps, unmeant] = row else {
            return Err(unreadable("the columns of `body_outside`"));
        };
        for link in entries(links)? {
            let [position, id] = link else {
                return Err(unreadable("a link to another package"));
            };
            let target = Target::Item(to_uuid(id)?);
            ends.insert(to_usize(position)?, End::Targets(vec![target]));
        }
        for path in entries(in_std)? {
            let [position, path] = path else {
                return Err(unreadable("a path into the standard library"));
            };
            let target = Target::Std(to_string_list(path)?);
            let end = ends
                .entry(to_usize(position)?)
                .or_insert(End::Targets(Vec::new()));
            match end {
                End::Targets(targets) => targets.push(target),
                End::Gap(_) | End::Unmeant => return Err(unreadable("two ends of one path")),
            }
        }
        for gap in entries(gaps)? {
            let [position, cause, detail] = gap else {
                return Err(unreadable("a gap of another package"));
            };
            let cause = Cause::read(&to_string(cause)?, detail.get_str())?;
            ends.insert(to_usize(position)?, End::Gap(cause));
        }
        for position in list(unmeant)? {
            ends.insert(to_usize(position)?, End::Unmeant);
        }
        Ok(Self(ends))
    }
}

fn unreadable(what: &str) -> DbError {
    DbError::Cozo(format!("the row of some code cannot be read: {what}"))
}

fn list(value: &DataValue) -> Result<&[DataValue], DbError> {
    value.get_slice().ok_or_else(|| unreadable("no list"))
}

/// The parts of each entry of a list.
fn entries(value: &DataValue) -> Result<Vec<&[DataValue]>, DbError> {
    list(value)?.iter().map(list).collect()
}

fn read_places(places: &DataValue) -> Result<Places, DbError> {
    let places = list(places)?.iter().map(two_numbers);
    places
        .map(|place| place.map(|(start, end)| start..end))
        .collect()
}

fn read_how(how: &DataValue) -> Result<Meant, DbError> {
    let how = to_string(how)?;
    Meant::from_name(&how).ok_or_else(|| unreadable(&how))
}

fn read_kind(kind: &DataValue) -> Result<UseKind, DbError> {
    let kind = to_string(kind)?;
    let mut kinds = UseKind::ALL.into_iter();
    let known = kinds.find(|known| known.as_str() == kind);
    known.ok_or_else(|| unreadable(&kind))
}

fn address_of(db: &Database, id: Uuid) -> Result<ItemAddress, DbError> {
    let mut found = addresses_of(db, &BTreeSet::from([id]))?;
    Ok(found.remove(&id).expect("each has one"))
}

/// The address of each of `ids`. For a variant, its enum follows the path of the module.
pub fn addresses_of(
    db: &Database,
    ids: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, ItemAddress>, DbError> {
    let now = Moment::now(db);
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
