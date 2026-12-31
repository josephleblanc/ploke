//! What the code of an item names, and whose code names an item, in all packages that are stored. Who uses an item in any way
//! is asked with `package_links::users_of`, which has the part of this module that is about code.
//!
//! An answer is [`Answer::All`] only if nothing is missing: no name without a link, no macro call that is not expanded,
//! and no code that was not read.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::ops::Range;

use cozo::{DataValue, UuidWrapper};
use ploke_core::Answer;
use ploke_transform::schema::body_uses::{
    CODE_ITSELF, GapCause, Limit, METHOD_CALL, Meant, TARGET_TABLES, is_of_std,
};
use syn_parser::parser::bodies::UseKind;
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_usize, to_uuid};
use crate::helpers::{Moment, spellings};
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
    /// It may come from the types that this package had when the code was read. Since then it was changed or removed.
    OldTypes(String),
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
    /// The item itself, or one of its variants, methods and associated constants.
    pub target: Target,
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
    /// It is a type or trait. The code of so many items calls a method that is called like one of its own, and the type of
    /// the value is not known.
    OwnMethods { items: usize },
    /// The code of so many items has something that can name anything.
    Anything { cause: Cause, items: usize },
    /// It is an item of an impl. This code names the item of the trait and can run that of any impl.
    ThroughTrait(User),
    /// It is an item of an impl of a trait that is not stored. Whoever has the type can run it, also without a name.
    TraitOutside,
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use GapCause::*;
        let (cause, detail) = match self {
            Self::Inside(cause, detail) => (*cause, detail.as_deref().unwrap_or_default()),
            Self::Outside(gap) => return write!(f, "{gap}"),
            Self::OfTrait => {
                return f.write_str(
                    "the type or trait has no such item of its own; a trait can bring it",
                );
            }
            Self::ThroughAlias => {
                return f.write_str("it goes through an alias of a type in a third package");
            }
            Self::OldTypes(package) => {
                return write!(
                    f,
                    "`{package}` was changed since the types in the code were worked out"
                );
            }
        };
        f.write_str(match cause {
            Doubt => detail,
            Name => return write!(f, "the name was not found: {detail}"),
            OfValue => "it is what a value holds",
            NeedsTypes => "the type of the value is not known",
            MacroCall => "a macro call is not expanded",
            MaybeMade => "a macro call in the same block can make an item of this name",
            InBody => "an item or generic parameter in the code itself is not understood",
            NoSuchItem => "the type or trait has no such item",
            Foreign => "it is not written in Rust",
            Derived if !detail.is_empty() => {
                return write!(f, "the code that a derive makes is not known: {detail}");
            }
            Derived => "the code that a derive makes is not known",
            PackageDerive => "the code that the derive of a package makes is not known",
            Unread => "the code cannot be read",
            UnreadPart => "a part of the code cannot be read",
            Attribute => "an attribute in it can change the code",
        })
    }
}

impl fmt::Display for UserGap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SameName { gap, .. } => {
                write!(
                    f,
                    "the code of one item names `{}`: {}",
                    gap.path, gap.cause
                )
            }
            Self::OwnMethods { items } => write!(
                f,
                "the code of {items} items calls a method that is called like one of its own, on a value of a type that is not known"
            ),
            Self::Anything { cause, items } => {
                write!(f, "the code of {items} items can use it: {cause}")
            }
            Self::ThroughTrait(_) => f.write_str(
                "the code of one item names the item of the trait, which can run this one",
            ),
            Self::TraitOutside => f.write_str(
                "it belongs to a trait that is not loaded, so it can run without being named",
            ),
        }
    }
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
?[owner, links, outside, in_members, gaps] := owner = $id, *body{ owner_id: owner, links, outside, in_members, gaps @ 'NOW' }
";
const FOUND_OUTSIDE: &str = "
?[owner, links, in_std, gaps, unmeant] := owner = $id, *body_outside{ owner_id: owner, links, in_std, gaps, unmeant @ 'NOW' }
";

/// The rows of those that name the item, by the tables that start with it.
const BODIES_OF_USERS: &str = "
target[id] <- $ids
crate[id] <- $loaded
user[owner] := target[id], *body_user{ target_id: id, owner_id: owner @ 'NOW' }
user[owner] := target[id], crate[crate_id], *body_outside_user{ crate_id, target_id: id, owner_id: owner @ 'NOW' }
?[owner, links, outside, in_members, gaps] := user[owner], *body{ owner_id: owner, links, outside, in_members, gaps @ 'NOW' }
";
const FOUND_OF_USERS: &str = "
target[id] <- $ids
crate[id] <- $loaded
user[owner] := target[id], *body_user{ target_id: id, owner_id: owner @ 'NOW' }
user[owner] := target[id], crate[crate_id], *body_outside_user{ crate_id, target_id: id, owner_id: owner @ 'NOW' }
?[owner, links, in_std, gaps, unmeant] := user[owner], *body_outside{ owner_id: owner, links, in_std, gaps, unmeant @ 'NOW' }
";

/// The rows of those in `$crates` with a gap that has one of `$names`.
const BODIES_WITH_NAME: &str = "
wanted[name] := name in $names
owner[owner] := crate_id in $crates, wanted[name], *open_code_at{ crate_id, name, owner_id: owner @ 'NOW' }
?[owner, links, outside, in_members, gaps] := owner[owner], *body{ owner_id: owner, outside, in_members, gaps @ 'NOW' }, links = []
";
const FOUND_WITH_NAME: &str = "
wanted[name] := name in $names
owner[owner] := crate_id in $crates, wanted[name], *open_code_at{ crate_id, name, owner_id: owner @ 'NOW' }
?[owner, links, in_std, gaps, unmeant] := owner[owner], *body_outside{ owner_id: owner, links, in_std, gaps, unmeant @ 'NOW' }
";
const OWNERS_WITH_NAME: &str = "
wanted[name] := name in $names
owner[owner] := crate_id in $crates, wanted[name], *open_code_at{ crate_id, name, owner_id: owner @ 'NOW' }
?[count(owner)] := owner[owner]
";
const CRATES_WITH_NAME: &str = "
wanted[name] := name in $names
?[owner, crate_id] := crate_id in $crates, wanted[name], *open_code_at{ crate_id, name, owner_id: owner @ 'NOW' }
";
const TOTALS: &str = "
way[crate_id, package] <- $ways
?[cause, detail, count, crate_id, package] := way[crate_id, package],
    *open_code_total{ crate_id, package, cause, detail, count @ 'NOW' }
";

/// The variants of an enum, and what is in a trait and in the impls of `$ids`, with the names of methods.
const PARTS: &str = "
around[id] <- $ids
part[id] := around[outer], *syntax_edge{ source_id: outer, target_id: id, relation_kind @ 'NOW' },
    relation_kind in ['EnumVariant', 'ImplAssociatedItem', 'TraitAssociatedItem']
method[id, name] := part[id], *method{ id, name @ 'NOW' }
?[id, name] := method[id, name]
?[id, name] := part[id], not method[id, _], name = null
";

const ALL_BODIES: &str = "
?[owner, links, outside, in_members, gaps] := *body{ owner_id: owner, outside, in_members, gaps @ 'NOW' }, links = []
";
const ALL_WITH_LINKS: &str = "?[owner, links, outside, in_members, gaps] := *body{ owner_id: owner, links, outside, in_members, gaps @ 'NOW' }";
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

impl Cause {
    fn read(cause: &str, detail: Option<&str>) -> Result<Self, DbError> {
        Ok(match cause {
            "OfTrait" => Self::OfTrait,
            "InsideItem" => Self::ThroughAlias,
            _ => Self::Outside(LinkGap::read(cause, detail)?),
        })
    }

    /// `cause` and `detail` as in `open_code_total`.
    fn of_total(cause: &str, detail: &str) -> Result<Self, DbError> {
        match GapCause::from_name(cause) {
            Some(known) => {
                let detail = (!detail.is_empty()).then(|| detail.to_string());
                Ok(Self::Inside(known, detail))
            }
            None => Self::read(cause, Some(detail)),
        }
    }

    fn limit(&self) -> Limit {
        match self {
            Self::Inside(cause, _) => cause.limit(),
            Self::OfTrait | Self::ThroughAlias => Limit::SameName,
            Self::Outside(_) => Limit::Renamed,
            Self::OldTypes(_) => Limit::Anything,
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

/// Whether code names items of this kind, so that `named_in_code` has an answer.
pub(crate) fn is_named_in_code(kind: &str) -> bool {
    TARGET_TABLES.iter().any(|(table, _)| *table == kind)
}

/// An item whose users are wanted.
pub(crate) struct Asked<'a> {
    pub id: Uuid,
    pub address: &'a ItemAddress,
    /// The impls of a type, and those of a trait.
    pub impls: BTreeSet<Uuid>,
    /// All packages, as the rows of a rule.
    pub loaded: DataValue,
    /// The packages that can name it, each with an empty name and with the names of its dependencies that lead there.
    pub ways: &'a BTreeSet<(Uuid, String)>,
}

/// Whose code names the item, or for a type or trait one of its variants, methods and associated constants. It must be of a
/// kind that code names. The item can be among its own users.
pub(crate) fn named_in_code(
    now: Moment,
    asked: Asked,
) -> Result<(Vec<User>, Vec<UserGap>), DbError> {
    let Asked {
        id: item,
        address,
        mut impls,
        loaded,
        ways,
    } = asked;
    let named_users = |items: BTreeSet<Uuid>| {
        let mut params = Database::ids_param(&items);
        params.insert("loaded".to_string(), loaded.clone());
        named_users(now, &items, params)
    };
    let mut targets = BTreeSet::from([item]);
    impls.insert(item);
    let mut methods = Vec::new();
    for row in now.rows(PARTS, Database::ids_param(&impls))? {
        targets.insert(to_uuid(&row[0])?);
        if row[1] != DataValue::Null {
            methods.push(to_string(&row[1])?);
        }
    }
    let known = named_users(targets)?;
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
        let users = named_users(BTreeSet::from([to_uuid(&row[0])?]))?;
        gaps.extend(users.into_iter().map(UserGap::ThroughTrait));
    }

    let id_value = |id: &Uuid| DataValue::Uuid(UuidWrapper(*id));
    let crates = ways.iter().filter(|(_, package)| package.is_empty());
    let crates = crates.map(|(id, _)| id_value(id)).collect();
    let crates = ("crates".to_string(), DataValue::List(crates));
    let with_names = |names: Vec<DataValue>| {
        let names = ("names".to_string(), DataValue::List(names));
        BTreeMap::from([crates.clone(), names])
    };
    let mut anything = BTreeMap::new();
    let rows = ways.iter();
    let rows = rows.map(|(id, package)| DataValue::List(vec![id_value(id), package[..].into()]));
    let rows = BTreeMap::from([("ways".to_string(), DataValue::List(rows.collect()))]);
    for row in now.rows(TOTALS, rows)? {
        let cause = Cause::of_total(&to_string(&row[0])?, &to_string(&row[1])?)?;
        *anything.entry(cause).or_insert(0) += to_usize(&row[2])?;
    }

    let called = |name: &str| {
        let names = spellings(name).into_iter();
        names.map(|name| format!("{METHOD_CALL}{}", name.get_str().expect("a name")).into())
    };
    let is_method = address.kind == NodeType::Method.relation_str();
    // `Mode::Off` uses `Mode` too. For other items, the names before the last one are only the way
    let has_parts = [
        NodeType::Struct,
        NodeType::Enum,
        NodeType::Union,
        NodeType::Trait,
        NodeType::TypeAlias,
    ];
    let has_parts = has_parts
        .iter()
        .any(|kind| kind.relation_str() == address.kind);
    let own = spellings(&address.name);
    let has_name = |gap: &CodeGap| {
        let is_own = |name: &str| own.iter().any(|own| own.get_str() == Some(name));
        let mut names = gap.path.rsplit("::");
        if gap.kind == Some(UseKind::MethodCall) && !is_method {
            return false;
        }
        names.next().is_some_and(is_own) || (has_parts && names.any(is_own))
    };
    let mut names = own.clone();
    if is_method {
        names.extend(called(&address.name));
    }
    let names = with_names(names);
    let rows = now.rows(CRATES_WITH_NAME, names.clone())?;
    let crate_of = rows
        .iter()
        .map(|row| Ok((to_uuid(&row[0])?, to_uuid(&row[1])?)));
    let crate_of = crate_of.collect::<Result<HashMap<_, _>, DbError>>()?;
    let bodies = Bodies::read(now, BODIES_WITH_NAME, FOUND_WITH_NAME, names)?;
    for body in bodies.0 {
        let (mut counted, mut others) = (BTreeSet::new(), BTreeSet::new());
        for gap in body.gaps {
            let package = match gap.cause {
                Cause::Inside(..) => "",
                // Counted below, whatever the name is
                Cause::OldTypes(_) => continue,
                _ => gap.path.split("::").next().unwrap_or_default(),
            };
            let way = (crate_of[&body.owner], package.to_string());
            if !ways.contains(&way) {
                continue;
            }
            let limit = gap.cause.limit();
            let why = (way.1, gap.cause.clone());
            if limit.has_any_name() {
                counted.insert(why.clone());
            }
            if matches!(limit, Limit::SameName | Limit::Renamed) && has_name(&gap) {
                let id = body.owner;
                gaps.push(UserGap::SameName { id, gap });
            } else if limit.has_any_name() {
                others.insert(why);
            }
        }
        for (_, cause) in counted.difference(&others) {
            let count = anything.get_mut(cause).filter(|count| **count > 0);
            *count.ok_or_else(|| unreadable("`open_code_total` has too few"))? -= 1;
        }
    }
    if has_parts && !methods.is_empty() {
        let names = methods.iter().flat_map(|name| called(name)).collect();
        let rows = now.rows(OWNERS_WITH_NAME, with_names(names))?;
        let items = rows.first().map_or(Ok(0), |row| to_usize(&row[0]))?;
        if items > 0 {
            gaps.push(UserGap::OwnMethods { items });
        }
    }
    let anything = anything.into_iter().filter(|(_, items)| *items > 0);
    gaps.extend(anything.map(|(cause, items)| UserGap::Anything { cause, items }));
    let old = OldTypes::read(now)?;
    let crates = ways.iter().filter(|(_, package)| package.is_empty());
    let owners = old.owners_in(crates.map(|(id, _)| *id));
    if !owners.is_empty() {
        let mut anything = Anything::default();
        let owners = Database::ids_param(&owners);
        for body in Bodies::read(now, BODIES_OF, FOUND_OF, owners)?.0 {
            for gap in body.gaps {
                if let Cause::OldTypes(_) = gap.cause {
                    anything.add(body.owner, gap.cause);
                }
            }
        }
        gaps.extend(anything.gaps());
    }
    Ok((known, gaps))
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

/// The uses that lead to one of `items`. `params` has them too, and all packages.
fn named_users(
    now: Moment,
    items: &BTreeSet<Uuid>,
    params: BTreeMap<String, DataValue>,
) -> Result<Vec<User>, DbError> {
    let mut found = Vec::new();
    let bodies = Bodies::read(now, BODIES_OF_USERS, FOUND_OF_USERS, params)?;
    for body in bodies.0 {
        let uses = body.uses.into_iter();
        let uses = uses.filter(|one| matches!(&one.target, Target::Item(id) if items.contains(id)));
        found.extend(uses.map(|one| one.of(body.owner)));
    }
    Ok(found)
}

impl CodeUse {
    fn of(self, id: Uuid) -> User {
        let Self {
            target,
            kind,
            how,
            places,
        } = self;
        User {
            target,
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
        let old = OldTypes::read(now)?;
        let bodies = rows.iter().map(|row| {
            let owner = to_uuid(&row[0])?;
            let mut body = Body::read(owner, &row[1..], outside.get(&owner).copied())?;
            old.hide_in(&mut body);
            Ok(body)
        });
        Ok(Self(bodies.collect::<Result<_, DbError>>()?))
    }

    /// Of all items. The links to items of the same package are left out if they are certain.
    fn gaps_of_all(now: Moment) -> Result<Self, DbError> {
        let own = match OldTypes::read(now)?.owners.is_empty() {
            true => ALL_BODIES,
            false => ALL_WITH_LINKS,
        };
        Self::read(now, own, ALL_OUTSIDE, BTreeMap::new())
    }
}

/// The packages that `typed_with` has with other signatures than they have now, by whoever was read with them.
const OLD_TYPES: &str = "
is[package, signatures] := *signatures{ namespace: package, signatures_hash: signatures @ 'NOW' }
old[user, package] := *typed_with{ namespace: user, package_id: package, signatures_hash: signatures @ 'NOW' }, not is[package, signatures]
named[package, name] := *dependency{ package: name, package_id: package @ 'NOW' }
?[user, name] := old[user, package], named[package, name]
?[user, name] := old[user, package], not named[package, _], name = 'a package'
";
/// The items of `$users` that have code. This table has no history.
const OLD_OWNERS: &str = "
wanted[user] <- $ids
?[owner, user] := wanted[user], *crate_ids{ namespace: user, relation: 'body', ids }, owner in ids
";
const PARTS_OF_TYPES: &str = "
?[id] := relation in ['method', 'assoc_const'], *crate_ids{ relation, ids }, id in ids
";
const BODIES_OF: &str = "
wanted[owner] <- $ids
?[owner, links, outside, in_members, gaps] := wanted[owner], *body{ owner_id: owner, links, outside, in_members, gaps @ 'NOW' }
";
const FOUND_OF: &str = "
wanted[owner] <- $ids
?[owner, links, in_std, gaps, unmeant] := wanted[owner], *body_outside{ owner_id: owner, links, in_std, gaps, unmeant @ 'NOW' }
";

/// The code whose types came from another package that has changed since. What it leads to because of a type is not known: if
/// `make()` returns another type, `make().glow()` is another method. [`Bodies::read`] puts that in for all who ask.
struct OldTypes {
    /// With the package that has changed, or one of them.
    crates: BTreeMap<Uuid, String>,
    /// Each with its crate.
    owners: HashMap<Uuid, Uuid>,
    /// All methods and associated constants. A path to one may have gone through a type.
    parts: BTreeSet<Uuid>,
}

impl OldTypes {
    fn read(now: Moment) -> Result<Self, DbError> {
        let mut found = Self {
            crates: BTreeMap::new(),
            owners: HashMap::new(),
            parts: BTreeSet::new(),
        };
        for row in now.rows(OLD_TYPES, BTreeMap::new())? {
            found.crates.insert(to_uuid(&row[0])?, to_string(&row[1])?);
        }
        if found.crates.is_empty() {
            return Ok(found);
        }
        let crates = Database::ids_param(&found.crates.keys().copied().collect());
        for row in now.rows(OLD_OWNERS, crates)? {
            found.owners.insert(to_uuid(&row[0])?, to_uuid(&row[1])?);
        }
        for row in now.rows(PARTS_OF_TYPES, BTreeMap::new())? {
            found.parts.insert(to_uuid(&row[0])?);
        }
        Ok(found)
    }

    fn owners_in(&self, crates: impl Iterator<Item = Uuid>) -> BTreeSet<Uuid> {
        let crates: BTreeSet<_> = crates.collect();
        let owners = self.owners.iter();
        let owners = owners.filter(|(_, of)| crates.contains(of));
        owners.map(|(owner, _)| *owner).collect()
    }

    fn hide_in(&self, body: &mut Body) {
        let Some(of) = self.owners.get(&body.owner) else {
            return;
        };
        let cause = Cause::OldTypes(self.crates[of].clone());
        let (hidden, uses) = std::mem::take(&mut body.uses)
            .into_iter()
            .partition(|one| self.is_by_type(one));
        body.uses = uses;
        let hidden: Vec<CodeUse> = hidden;
        body.gaps.extend(hidden.into_iter().map(|one| CodeGap {
            kind: Some(one.kind),
            cause: cause.clone(),
            path: String::new(),
            places: one.places,
        }));
    }

    /// Whether a type may have led there. The rows do not say it for `Vec::new`, which can stand for `Alias::new`.
    fn is_by_type(&self, one: &CodeUse) -> bool {
        match (one.kind, &one.target) {
            (UseKind::MethodCall | UseKind::Operator, _) | (_, Target::Std(_)) => true,
            (_, Target::Item(id)) => self.parts.contains(id),
        }
    }
}

impl Body {
    fn read(owner: Uuid, own: &[DataValue], found: Option<&[DataValue]>) -> Result<Self, DbError> {
        let [links, outside, in_members, gaps] = own else {
            return Err(unreadable("its columns"));
        };
        let mut uses = BTreeMap::new();
        let mut add = |target: Target, kind: UseKind, how: Meant, places: Places| {
            let known: &mut Places = uses.entry((target, kind, how)).or_default();
            known.extend(places);
        };
        for link in entries(links)?.into_iter().chain(entries(in_members)?) {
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
            if is_of_std(&path) {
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
