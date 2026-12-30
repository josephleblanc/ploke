//! What an item uses of other packages, who uses it in all loaded packages, and what a package depends on.
//!
//! Types in signatures, fields, impls and bounds are recorded, and `use` lines. Paths and calls in bodies are not.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use cozo::{DataValue, UuidWrapper};
use ploke_transform::schema::edges::TypeUseRole;
use ploke_transform::schema::impls::{IMPLS_OF_TYPES, SAME_PACKAGE};
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_uuid};
use crate::helpers::{Moment, spellings};
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE, outer_rules};
use crate::neighbors::{ItemAddress, addresses, item_rules};
use crate::{Database, DbError};

/// A loaded package. In order of the name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub id: Uuid,
}

impl fmt::Display for Package {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.name, self.version)
    }
}

/// What an item names of other packages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Uses {
    pub items: BTreeMap<Package, Vec<ItemAddress>>,
    /// Those of the standard library are left out, since it is never loaded.
    pub gaps: BTreeMap<LinkGap, BTreeSet<String>>,
}

/// Why a path that leads to another package has no link.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkGap {
    /// With the version, if it is known.
    NotLoaded(String),
    NoLibrary(String),
    NotPublic,
    /// The package behind `pub use other::*` is not loaded.
    MaybeFromGlob(String),
    MaybeFromFeature,
    MaybeFromMacro,
    OtherKind,
    Ambiguous,
    Circle,
}

impl LinkGap {
    /// The causes in `outside_gap` with which a name can still lead to an item that is stored.
    const OPEN: [&str; 5] = [
        "NotStored",
        "MaybeFromGlob",
        "MaybeFromFeature",
        "MaybeFromMacro",
        "Ambiguous",
    ];

    fn read(cause: &str, detail: Option<&str>) -> Result<Self, DbError> {
        let package = || detail.unwrap_or_default().to_string();
        Ok(match cause {
            "NotStored" => Self::NotLoaded(package()),
            "NoLibrary" => Self::NoLibrary(package()),
            "NotExported" => Self::NotPublic,
            "MaybeFromGlob" => Self::MaybeFromGlob(package()),
            "MaybeFromFeature" => Self::MaybeFromFeature,
            "MaybeFromMacro" => Self::MaybeFromMacro,
            "OtherKind" => Self::OtherKind,
            "Ambiguous" => Self::Ambiguous,
            "Circle" => Self::Circle,
            other => {
                return Err(DbError::Cozo(format!(
                    "`outside_gap` has the unknown cause `{other}`"
                )));
            }
        })
    }
}

impl fmt::Display for LinkGap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLoaded(package) => write!(f, "the package {package} is not loaded"),
            Self::NoLibrary(package) => write!(f, "the package {package} has no library"),
            Self::NotPublic => f.write_str("the package has no public item at this path"),
            Self::MaybeFromGlob(package) => write!(
                f,
                "it may come from a `pub use` of all of {package}, which is not loaded"
            ),
            Self::MaybeFromFeature => {
                f.write_str("not found; a feature of the package that is off may bring it")
            }
            Self::MaybeFromMacro => {
                f.write_str("not found; a macro call that is not expanded may make it")
            }
            Self::OtherKind => f.write_str("it leads to an item that is no type or trait"),
            Self::Ambiguous => f.write_str("several items fit"),
            Self::Circle => f.write_str("the `pub use` lines lead in a circle"),
        }
    }
}

/// How an item uses another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UseKind {
    /// It is an `impl` of the trait or for the type, or for a type that has it inside.
    Impl,
    Field,
    /// Parameters, return types, bounds, and the types of constants and aliases.
    Signature,
}

impl From<TypeUseRole> for UseKind {
    fn from(role: TypeUseRole) -> Self {
        match role {
            TypeUseRole::ImplSelf | TypeUseRole::ImplTrait => Self::Impl,
            TypeUseRole::FieldType => Self::Field,
            _ => Self::Signature,
        }
    }
}

/// A module, as the place of a `use` line.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModulePlace {
    pub file_path: PathBuf,
    pub module_path: Vec<String>,
}

/// Those in one package that use an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageUsers {
    pub items: BTreeMap<Uuid, BTreeSet<UseKind>>,
    /// The modules with a `use` of it.
    pub imports: BTreeSet<ModulePlace>,
    /// The modules with a `use` of everything in a module that has it.
    pub globs: BTreeSet<ModulePlace>,
}

/// Who uses an item. Code in bodies is not recorded, so nobody is here for that.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Users {
    pub known: BTreeMap<Package, PackageUsers>,
    /// Those that name something that is called like the item, where it is not known what that is. By the reason. An item
    /// that is in `known` is not here again. A name that only an unknown `use .. as ..` gives the item is not found.
    pub possible: BTreeMap<LinkGap, BTreeMap<Package, PackageUsers>>,
}

/// A line of a manifest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dependency {
    pub package: String,
    /// That of the loaded package, or in `Cargo.lock`, or else what the manifest asks for.
    pub version: Option<String>,
    /// Its name in the code.
    pub name: String,
    pub is_dev: bool,
    pub is_optional: bool,
    pub is_loaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageLinks {
    pub package: Package,
    pub depends_on: Vec<Dependency>,
    /// The loaded packages that depend on it directly, and whether each does so only for tests.
    pub used_by: BTreeMap<Package, bool>,
}

fn one_id(id: Uuid) -> BTreeMap<String, DataValue> {
    BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(id)))])
}

/// The loaded packages, each with its folder.
struct Loaded(BTreeMap<Uuid, (Package, String)>);

impl Loaded {
    fn read(now: Moment) -> Result<Self, DbError> {
        let script = "?[id, name, version, root] := *crate_context{ id, name, version, root_path: root @ 'NOW' }";
        let rows = now.rows(script, BTreeMap::new())?;
        let rows = rows.iter().map(|row| {
            let id = to_uuid(&row[0])?;
            let (name, version) = (to_string(&row[1])?, to_string(&row[2])?);
            Ok((id, (Package { name, version, id }, to_string(&row[3])?)))
        });
        Ok(Self(rows.collect::<Result<_, DbError>>()?))
    }

    /// As the rows of a rule.
    fn ids(&self) -> DataValue {
        let ids = self.0.keys().map(|id| DataValue::Uuid(UuidWrapper(*id)));
        DataValue::List(ids.map(|id| DataValue::List(vec![id])).collect())
    }

    /// The one that a line of a manifest means. Two versions of a package have one ID, so the folder decides, or the
    /// version if there is none.
    fn package(&self, id: &Uuid, folder: &DataValue, locked: &DataValue) -> Option<&Package> {
        let (package, root) = self.0.get(id)?;
        let is_same = match folder.get_str() {
            Some(folder) => folder == root,
            None => locked.get_str() == Some(&package.version),
        };
        is_same.then_some(package)
    }
}

/// Where an item or `use` line is.
struct Place {
    package: Package,
    module: ModulePlace,
    /// The impl or trait around it.
    owner: Option<Uuid>,
}

fn places(
    moment: Moment,
    loaded: &Loaded,
    ids: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, Place>, DbError> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let script = format!(
        r#"
wanted[id] <- $ids
{ABOVE_WANTED_RULES}
near[id, id] := wanted[id]
near[id, outer] := above[id, outer]
is_module[id] := climbed[id], *module{{ id @ 'NOW' }}
in_module[id, module, owner] := wanted[id], is_module[id], module = id, owner = null
in_module[id, module, owner] := wanted[id], not is_module[id], outer_of[id, module], is_module[module], owner = null
in_module[id, module, owner] := wanted[id], outer_of[id, owner], not is_module[owner], outer_of[owner, module]
?[id, namespace, file_path, path, owner] := near[id, file], *file_mod{{ owner_id: file, namespace, file_path @ 'NOW' }},
    in_module[id, module, owner], *module{{ id: module, path @ 'NOW' }}
{COMPUTE_ONCE}
"#
    );
    let rows = moment.rows(&script, Database::ids_param(ids))?;
    let rows = rows.iter().map(|row| {
        let (package, _) = loaded.0.get(&to_uuid(&row[1])?).ok_or(DbError::NotFound)?;
        let place = Place {
            package: package.clone(),
            module: ModulePlace {
                file_path: to_string(&row[2])?.into(),
                module_path: to_string_list(&row[3])?,
            },
            owner: match &row[4] {
                DataValue::Null => None,
                owner => Some(to_uuid(owner)?),
            },
        };
        Ok((to_uuid(&row[0])?, place))
    });
    rows.collect()
}

/// `source[id]`: the types that an item and its parts name, and the `use` lines of a module. The parts are fields,
/// variants, the items of a trait, and the headers of the impls of a type. The methods in impls are items of their own.
const SOURCE_RULES: &str = r#"
asked[id] := id = $id
asked[file] := *syntax_edge{ source_id: $id, target_id: file, relation_kind @ 'NOW' },
    relation_kind in ["ResolvesToDefinition", "CustomPath"]
part[id] := asked[id]
part[id] := part[outer], *syntax_edge{ source_id: outer, target_id: id, relation_kind @ 'NOW' },
    relation_kind in ["StructField", "UnionField", "EnumVariant", "VariantField", "TraitAssociatedItem"]
typed[id] := id = $id
part[id] := impl_of[_, id]
source[type] := part[owner], *type_use{ owner_id: owner, root_type_id: type @ 'NOW' }
source[type] := source[outer], *type_contains{ parent_type_id: outer, child_type_id: type @ 'NOW' }
contained[id] := asked[module], *syntax_edge{ source_id: module, target_id: id, relation_kind @ 'NOW' },
    relation_kind == "Contains"
source[id] := contained[id], *import{ id @ 'NOW' }
"#;

/// What an item names of other packages. For a module, that is what its `use` lines name.
pub fn uses_of(db: &Database, item: Uuid) -> Result<Uses, DbError> {
    let now = Moment::now(db);
    let script = format!(
        r#"{SOURCE_RULES}
{IMPLS_OF_TYPES}{SAME_PACKAGE}
?[target, path, cause, detail] := source[id], *outside_link{{ source_id: id, target_id: target @ 'NOW' }},
    path = null, cause = null, detail = null
?[target, path, cause, detail] := source[id],
    *outside_gap{{ source_id: id, cause, detail, reached_id: target @ 'NOW' }},
    *outside_name{{ source_id: id, position, path @ 'NOW' }}, position == 0
{COMPUTE_ONCE}"#
    );
    let mut uses = Uses::default();
    let mut targets = BTreeSet::new();
    for row in now.rows(&script, one_id(item))? {
        let [target, path, cause, detail] = &row[..] else {
            unreachable!("the query has four columns")
        };
        match cause.get_str() {
            // In `use other::Color::Red`, the enum is what is used
            None | Some("InsideItem") => {
                targets.insert(to_uuid(target)?);
            }
            Some("StandardLibrary") => {}
            Some(cause) => {
                let cause = LinkGap::read(cause, detail.get_str())?;
                let path = to_string_list(path)?.join("::");
                uses.gaps.entry(cause).or_default().insert(path);
            }
        }
    }
    let places = places(now, &Loaded::read(now)?, &targets)?;
    for (id, address) in addresses(now, &targets)? {
        let place = places.get(&id).ok_or(DbError::NotFound)?;
        let items = uses.items.entry(place.package.clone()).or_default();
        items.push(address);
    }
    uses.items.values_mut().for_each(|items| items.sort());
    Ok(uses)
}

/// Each rule starts from the item and what was found for it, so the cost follows the number of users.
const USERS: &str = r#"
asked[id] := id = $id
asked[line] := *file_mod{ owner_id: $id, declared_by @ 'NOW' }, line in declared_by
asked[file] := *syntax_edge{ source_id: $id, target_id: file, relation_kind @ 'NOW' },
    relation_kind in ["ResolvesToDefinition", "CustomPath"]
name[id] := asked[id]
crate[id] <- $crates
name[type] := asked[id], crate[crate_id], *outside_user{ crate_id, target_id: id, source_id: type @ 'NOW' }
owner[owner, role, depth] := name[id], *type_user{ target_id: id, role, owner_id: owner, depth @ 'NOW' }
typed[id] := id = $id
from_crate[id] := crate[id]
owner[owner, role, depth] := impl_of[_, owner], role = 'ImplSelf', depth = 0

import[id] := asked[item], *syntax_edge{ source_id: item, target_id: id, relation_kind @ 'NOW' },
    relation_kind == "ImportedBy"
# `use Mode::Off` uses the enum
import[id] := asked[item], *syntax_edge{ source_id: item, target_id: variant, relation_kind: inside @ 'NOW' },
    inside == "EnumVariant", *syntax_edge{ source_id: variant, target_id: id, relation_kind @ 'NOW' },
    relation_kind == "VariantImportedBy"
import[id] := name[id], *import{ id @ 'NOW' }
# In a package, a `use` of a whole module leads to each item in it
named[id] := import[id], *import{ id, is_glob @ 'NOW' }, is_glob == false
named[id] := import[id], asked[module], *module{ id: module @ 'NOW' }
glob[id] := import[id], *import{ id, is_glob @ 'NOW' }, is_glob == true

# The modules that have it: its own, and those with a public `use` of it or of all of such a module
has_it[module] := asked[id], outer_of[id, module]
has_it[module] := import[id], *import{ id, module_id: module, vis_kind @ 'NOW' }, vis_kind == "public"
has_it[module] := glob[id], *import{ id, module_id: module, vis_kind @ 'NOW' }, vis_kind == "public"
has_it[line] := has_it[file], *file_mod{ owner_id: file, declared_by @ 'NOW' }, line in declared_by
of_module[id] := has_it[module], *syntax_edge{ source_id: module, target_id: id, relation_kind @ 'NOW' },
    relation_kind == "ImportedBy"
of_module[id] := has_it[module], crate[crate_id], *outside_user{ crate_id, target_id: module, source_id: id @ 'NOW' }
glob[id] := of_module[id], *import{ id, is_glob @ 'NOW' }, is_glob == true

?[id, how, depth] := owner[id, how, depth]
?[id, how, depth] := named[id], how = 'import', depth = 0
?[id, how, depth] := glob[id], not named[id], how = 'glob', depth = 0
"#;

/// `fit[source, cause, detail, first]`: the types and `use` lines that name something called `$names`, without a link.
/// `first` is the package that the path starts with.
const POSSIBLE: &str = r#"
open[source, cause, detail] := *outside_gap{ source_id: source, cause, detail @ 'NOW' }, is_in(cause, $causes)
named[source, cause, detail, kind, path] := open[source, cause, detail], *outside_name{ source_id: source, kind, path @ 'NOW' }
fit[source, cause, detail, first] := named[source, cause, detail, _, path], is_in(last(path), $names), first = first(path)
fit[source, cause, detail, first] := named[source, cause, detail, kind, path], kind == 'Import', length(path) > 2,
    is_in(get(path, length(path) - 2), $enum_names), first = first(path)
?[id, how, cause, detail, first] := fit[source, cause, detail, first],
    *type_user{ target_id: source, role: how, owner_id: id @ 'NOW' }
?[id, how, cause, detail, first] := fit[id, cause, detail, first], *import{ id @ 'NOW' }, how = 'import'
"#;

/// Items and `use` lines, by how they use an item.
#[derive(Default)]
struct Found {
    items: BTreeMap<Uuid, BTreeSet<UseKind>>,
    imports: BTreeSet<Uuid>,
    globs: BTreeSet<Uuid>,
}

impl Found {
    fn by_package(
        self,
        places: &BTreeMap<Uuid, Place>,
    ) -> Result<BTreeMap<Package, PackageUsers>, DbError> {
        let mut users = BTreeMap::<Package, PackageUsers>::new();
        let place = |id: &Uuid| places.get(id).ok_or(DbError::NotFound);
        for (id, kinds) in self.items {
            let of_package = users.entry(place(&id)?.package.clone()).or_default();
            of_package.items.insert(id, kinds);
        }
        for id in self.imports {
            let Place {
                package, module, ..
            } = place(&id)?;
            let of_package = users.entry(package.clone()).or_default();
            of_package.imports.insert(module.clone());
        }
        for id in self.globs {
            let Place {
                package, module, ..
            } = place(&id)?;
            let of_package = users.entry(package.clone()).or_default();
            of_package.globs.insert(module.clone());
        }
        Ok(users)
    }
}

fn use_kind(role: &str) -> Result<(TypeUseRole, UseKind), DbError> {
    let role = TypeUseRole::from_name(role)
        .ok_or_else(|| DbError::Cozo(format!("unknown type-use role {role:?}")))?;
    Ok((role, role.into()))
}

/// Who uses an item, in all loaded packages. The item and its own methods do not count, those in all impls of a type.
pub fn users_of(db: &Database, item: Uuid) -> Result<Users, DbError> {
    let now = Moment::now(db);
    let script = [
        outer_rules!("outer_of", "asked"),
        IMPLS_OF_TYPES,
        USERS,
        COMPUTE_ONCE,
    ]
    .concat();
    let mut owners = BTreeMap::<_, BTreeSet<UseKind>>::new();
    let mut found = Found::default();
    let mut own = BTreeSet::from([item]);
    let loaded = Loaded::read(now)?;
    let mut params = one_id(item);
    params.insert("crates".to_string(), loaded.ids());
    for row in now.rows(&script, params)? {
        let id = to_uuid(&row[0])?;
        match to_string(&row[1])?.as_str() {
            "import" => _ = found.imports.insert(id),
            "glob" => _ = found.globs.insert(id),
            role => {
                let (role, kind) = use_kind(role)?;
                if role == TypeUseRole::ImplSelf && row[2] == DataValue::from(0) {
                    own.insert(id);
                }
                owners.entry(id).or_default().insert(kind);
            }
        }
    }
    let lines = Lines::read(now, &loaded)?;
    let candidates = candidates(now, item, &found.imports, lines.can_miss_users())?;

    let named = candidates.iter().map(|candidate| candidate.id);
    let parts = named.chain(owners.keys().copied()).collect::<BTreeSet<_>>();
    let parts = match parts.is_empty() {
        true => BTreeMap::new(),
        false => db.items_of_parts(&parts)?,
    };
    let item_of = |id: Uuid| parts.get(&id).copied().unwrap_or(id);
    for (owner, kinds) in owners {
        found.items.entry(item_of(owner)).or_default().extend(kinds);
    }
    let all = found.items.keys().chain(&found.imports).chain(&found.globs);
    let mut all: BTreeSet<_> = all.copied().collect();
    all.extend(candidates.iter().map(|candidate| item_of(candidate.id)));
    all.insert(item);
    let places = places(now, &loaded, &all)?;
    let is_own = |id: &Uuid| {
        let owner = places.get(id).and_then(|place| place.owner);
        *id == item || owner.is_some_and(|owner| own.contains(&owner))
    };
    found.items.retain(|id, _| !is_own(id));

    let mut possible = BTreeMap::<LinkGap, Found>::new();
    if !candidates.is_empty() {
        let of = &places.get(&item).ok_or(DbError::NotFound)?.package;
        let ways = lines.ways_to(of.id);
        for Candidate {
            id,
            kind,
            cause,
            first,
        } in candidates
        {
            let id = item_of(id);
            let user = &places.get(&id).ok_or(DbError::NotFound)?.package;
            let is_known = found.items.contains_key(&id) || found.imports.contains(&id);
            if is_known || is_own(&id) || !ways.contains(&(user.id, &first)) {
                continue;
            }
            let of_cause = possible.entry(cause).or_default();
            match kind {
                Some(kind) => _ = of_cause.items.entry(id).or_default().insert(kind),
                None => _ = of_cause.imports.insert(id),
            }
        }
    }
    let possible = possible
        .into_iter()
        .map(|(cause, found)| Ok((cause, found.by_package(&places)?)));
    Ok(Users {
        possible: possible.collect::<Result<_, DbError>>()?,
        known: found.by_package(&places)?,
    })
}

/// Someone that names an item without a link.
struct Candidate {
    id: Uuid,
    /// `None` for a `use` line.
    kind: Option<UseKind>,
    cause: LinkGap,
    /// The package that the path starts with.
    first: String,
}

/// Those that name something called like `item`. `imports`: the `use` lines that lead to it, which can give it other names.
/// Most names without a link lead to packages that are not loaded, so these are only read if they can matter.
fn candidates(
    now: Moment,
    item: Uuid,
    imports: &BTreeSet<Uuid>,
    with_not_loaded: bool,
) -> Result<Vec<Candidate>, DbError> {
    let script = [
        "wanted[id] := id = $item\n",
        &item_rules(),
        "imported[id] <- $ids
        ?[name, kind] := item[_, kind, name]
        ?[name, kind] := imported[id], *import{ id, visible_name: name, vis_kind, is_glob @ 'NOW' }, vis_kind == 'public',
            is_glob == false, item[_, kind, _]\n",
        COMPUTE_ONCE,
    ];
    let mut params = Database::ids_param(imports);
    params.insert("item".to_string(), DataValue::Uuid(UuidWrapper(item)));
    let rows = now.rows(&script.concat(), params)?;
    let mut names = Vec::new();
    let mut is_enum = false;
    for row in &rows {
        names.extend(spellings(&to_string(&row[0])?));
        is_enum |= row[1].get_str() == Some(crate::NodeType::Enum.relation_str());
    }
    let enum_names = if is_enum { names.clone() } else { Vec::new() };
    let causes = LinkGap::OPEN.iter();
    let causes = causes.filter(|cause| with_not_loaded || **cause != "NotStored");
    let causes = causes.map(|cause| DataValue::from(*cause)).collect();
    let params = [
        ("names", names),
        ("enum_names", enum_names),
        ("causes", causes),
    ];
    let params = params.map(|(name, list)| (name.to_string(), DataValue::List(list)));
    let script = [POSSIBLE, COMPUTE_ONCE].concat();
    let rows = now.rows(&script, params.into())?;
    let rows = rows.iter().map(|row| {
        let kind = match to_string(&row[1])?.as_str() {
            "import" => None,
            role => Some(use_kind(role)?.1),
        };
        Ok(Candidate {
            id: to_uuid(&row[0])?,
            kind,
            cause: LinkGap::read(&to_string(&row[2])?, row[3].get_str())?,
            first: to_string(&row[4])?,
        })
    });
    rows.collect()
}

/// The lines of the manifests of all loaded packages.
struct Lines(Vec<Line>);

struct Line {
    owner: Uuid,
    name: String,
    is_dev: bool,
    loaded: Option<Uuid>,
    is_registry: bool,
}

impl Lines {
    /// The table is small, so reading all of it is cheap.
    fn read(now: Moment, loaded: &Loaded) -> Result<Self, DbError> {
        let script = "?[owner_id, name, kind, package_id, folder, locked, source] :=
            *dependency{ owner_id, name, kind, package_id, folder, locked, source @ 'NOW' }";
        let rows = now.rows(script, BTreeMap::new())?;
        let lines = rows.iter().map(|row| {
            let found = loaded.package(&to_uuid(&row[3])?, &row[4], &row[5]);
            Ok(Line {
                owner: to_uuid(&row[0])?,
                name: to_string(&row[1])?,
                is_dev: row[2].get_str() == Some("Dev"),
                loaded: found.map(|package| package.id),
                is_registry: row[6].get_str() == Some("Registry"),
            })
        });
        Ok(Self(lines.collect::<Result<_, DbError>>()?))
    }

    /// Whether a package that is not loaded can have items of loaded ones. A registry takes no package that depends on a
    /// folder, so one that comes from there can only have items of others that do.
    fn can_miss_users(&self) -> bool {
        self.0.iter().any(|line| match line.loaded {
            Some(_) => line.is_registry,
            None => !line.is_registry,
        })
    }

    /// The dependencies through which the items of `target` can be reached, each with the package that has the line.
    fn ways_to(&self, target: Uuid) -> BTreeSet<(Uuid, &str)> {
        let mut own = self.0.iter().filter(|line| line.loaded == Some(target));
        let from_registry = own.any(|line| line.is_registry);
        let leads = |line: &Line, with_it: &BTreeSet<Uuid>| match line.loaded {
            Some(id) => with_it.contains(&id),
            None => from_registry || !line.is_registry,
        };
        let mut with_it = BTreeSet::from([target]);
        loop {
            // A dependency for tests only cannot be passed on
            let passed_on = self.0.iter().filter(|line| !line.is_dev);
            let more = passed_on.filter(|line| leads(line, &with_it));
            let more: BTreeSet<_> = more.map(|line| line.owner).collect();
            let before = with_it.len();
            with_it.extend(more);
            if with_it.len() == before {
                break;
            }
        }
        let ways = self.0.iter().filter(|line| leads(line, &with_it));
        ways.map(|line| (line.owner, line.name.as_str())).collect()
    }
}

/// The names of some users, in order.
pub fn addresses_of(db: &Database, ids: &BTreeSet<Uuid>) -> Result<Vec<ItemAddress>, DbError> {
    let mut found: Vec<_> = addresses(Moment::now(db), ids)?.into_values().collect();
    found.sort();
    Ok(found)
}

/// What a package depends on directly, and which loaded packages depend on it. `None` if it is not loaded.
pub fn package_links(db: &Database, package: Uuid) -> Result<Option<PackageLinks>, DbError> {
    let now = Moment::now(db);
    let loaded = Loaded::read(now)?;
    let Some((this, _)) = loaded.0.get(&package) else {
        return Ok(None);
    };
    let mut links = PackageLinks {
        package: this.clone(),
        depends_on: Vec::new(),
        used_by: BTreeMap::new(),
    };
    let script = "?[name, kind, package, package_id, requirement, locked, folder, is_optional] :=
        *dependency{ owner_id: $id, name, kind, package, package_id, requirement, locked, folder, is_optional @ 'NOW' }";
    for row in now.rows(script, one_id(package))? {
        let text = |value: &DataValue| value.get_str().map(str::to_string);
        let found = loaded.package(&to_uuid(&row[3])?, &row[6], &row[5]);
        let version = found.map(|package| package.version.clone());
        links.depends_on.push(Dependency {
            name: to_string(&row[0])?,
            is_dev: row[1].get_str() == Some("Dev"),
            package: to_string(&row[2])?,
            is_loaded: found.is_some(),
            version: version.or_else(|| text(&row[5])).or_else(|| text(&row[4])),
            is_optional: row[7] == DataValue::from(true),
        });
    }
    links.depends_on.sort();
    // The table has only the lines of the manifests, so reading all of it is cheap
    let script = "?[owner_id, kind, locked, folder] :=
        *dependency{ owner_id, name, kind, package_id, locked, folder @ 'NOW' }, package_id == $id";
    for row in now.rows(script, one_id(package))? {
        let user = loaded.0.get(&to_uuid(&row[0])?);
        if let Some((user, _)) = user
            && loaded.package(&package, &row[3], &row[2]).is_some()
        {
            let is_dev = row[1].get_str() == Some("Dev");
            let only_dev = links.used_by.entry(user.clone()).or_insert(is_dev);
            *only_dev &= is_dev;
        }
    }
    Ok(Some(links))
}
