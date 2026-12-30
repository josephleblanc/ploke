//! What an item uses of other packages, who uses it in all loaded packages, and what a package depends on.
//!
//! Types in signatures, fields, impls and bounds are recorded, and `use` lines. Paths and calls in bodies are not.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use cozo::{DataValue, UuidWrapper};
use ploke_transform::schema::edges::TypeUseRole;
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_uuid};
use crate::helpers::Moment;
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE, outer_rules};
use crate::neighbors::{ItemAddress, addresses};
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

pub type Users = BTreeMap<Package, PackageUsers>;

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

fn packages(moment: Moment, ids: &BTreeSet<Uuid>) -> Result<BTreeMap<Uuid, Package>, DbError> {
    let script = "wanted[id] <- $ids
        ?[id, name, version] := wanted[id], *crate_context{ id, name, version @ 'NOW' }";
    let rows = moment.rows(script, Database::ids_param(ids))?;
    let rows = rows.iter().map(|row| {
        let id = to_uuid(&row[0])?;
        let (name, version) = (to_string(&row[1])?, to_string(&row[2])?);
        Ok((id, Package { name, version, id }))
    });
    rows.collect()
}

/// Where an item or `use` line is.
struct Place {
    package: Package,
    module: ModulePlace,
    /// The impl or trait around it.
    owner: Option<Uuid>,
}

fn places(moment: Moment, ids: &BTreeSet<Uuid>) -> Result<BTreeMap<Uuid, Place>, DbError> {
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
    let namespaces = rows.iter().map(|row| to_uuid(&row[1]));
    let packages = packages(moment, &namespaces.collect::<Result<_, _>>()?)?;
    let rows = rows.iter().map(|row| {
        let package = packages.get(&to_uuid(&row[1])?).ok_or(DbError::NotFound)?;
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
part[id] := *type_user{ target_id: $id, role: 'ImplSelf', owner_id: id, depth @ 'NOW' }, depth == 0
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
    let places = places(now, &targets)?;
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
crate[id] := *crate_context{ id @ 'NOW' }
name[type] := asked[id], crate[crate_id], *outside_user{ crate_id, target_id: id, source_id: type @ 'NOW' }
owner[owner, role, depth] := name[id], *type_user{ target_id: id, role, owner_id: owner, depth @ 'NOW' }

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

/// Who uses an item, in all loaded packages. The item and its own methods do not count, those in all impls of a type.
pub fn users_of(db: &Database, item: Uuid) -> Result<Users, DbError> {
    let now = Moment::now(db);
    let script = [outer_rules!("outer_of", "asked"), USERS, COMPUTE_ONCE].concat();
    let mut owners = BTreeMap::<_, BTreeSet<UseKind>>::new();
    let (mut imports, mut globs) = (BTreeSet::new(), BTreeSet::new());
    let mut own = BTreeSet::from([item]);
    for row in now.rows(&script, one_id(item))? {
        let id = to_uuid(&row[0])?;
        match to_string(&row[1])?.as_str() {
            "import" => _ = imports.insert(id),
            "glob" => _ = globs.insert(id),
            role => {
                let role = TypeUseRole::from_name(role)
                    .ok_or_else(|| DbError::Cozo(format!("unknown type-use role {role:?}")))?;
                if role == TypeUseRole::ImplSelf && row[2] == DataValue::from(0) {
                    own.insert(id);
                }
                owners.entry(id).or_default().insert(role.into());
            }
        }
    }
    let parts = match owners.is_empty() {
        true => BTreeMap::new(),
        false => db.items_of_parts(&owners.keys().copied().collect())?,
    };
    let mut items = BTreeMap::<_, BTreeSet<UseKind>>::new();
    for (owner, kinds) in owners {
        let user = parts.get(&owner).copied().unwrap_or(owner);
        if user != item {
            items.entry(user).or_default().extend(kinds);
        }
    }
    let all = items.keys().chain(&imports).chain(&globs);
    let places = places(now, &all.copied().collect())?;
    let place = |id: &Uuid| places.get(id).ok_or(DbError::NotFound);
    let mut users = Users::new();
    for (id, kinds) in items {
        let Place { package, owner, .. } = place(&id)?;
        if owner.is_some_and(|owner| own.contains(&owner)) {
            continue;
        }
        users
            .entry(package.clone())
            .or_default()
            .items
            .insert(id, kinds);
    }
    for id in imports {
        let Place {
            package, module, ..
        } = place(&id)?;
        let of_package = users.entry(package.clone()).or_default();
        of_package.imports.insert(module.clone());
    }
    for id in globs {
        let Place {
            package, module, ..
        } = place(&id)?;
        let of_package = users.entry(package.clone()).or_default();
        of_package.globs.insert(module.clone());
    }
    Ok(users)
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
    let script = "?[id, name, version, root] := *crate_context{ id, name, version, root_path: root @ 'NOW' }";
    let mut loaded = BTreeMap::new();
    for row in now.rows(script, BTreeMap::new())? {
        let id = to_uuid(&row[0])?;
        let (name, version) = (to_string(&row[1])?, to_string(&row[2])?);
        loaded.insert(id, (Package { name, version, id }, to_string(&row[3])?));
    }
    let Some((this, _)) = loaded.get(&package) else {
        return Ok(None);
    };
    // Two versions of a package have one ID, so the folder decides, or the version if there is none
    let loaded_as = |id: &Uuid, folder: &DataValue, locked: &DataValue| {
        let (package, root) = loaded.get(id)?;
        let is_same = match folder.get_str() {
            Some(folder) => folder == root,
            None => locked.get_str() == Some(&package.version),
        };
        is_same.then_some(package)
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
        let found = loaded_as(&to_uuid(&row[3])?, &row[6], &row[5]);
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
        let user = loaded.get(&to_uuid(&row[0])?);
        if let Some((user, _)) = user
            && loaded_as(&package, &row[3], &row[2]).is_some()
        {
            let is_dev = row[1].get_str() == Some("Dev");
            let only_dev = links.used_by.entry(user.clone()).or_insert(is_dev);
            *only_dev &= is_dev;
        }
    }
    Ok(Some(links))
}
