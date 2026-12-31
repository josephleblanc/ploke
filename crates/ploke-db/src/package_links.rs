//! What an item uses of other packages, who uses it in all loaded packages, and what a package depends on.
//!
//! That is what types in signatures, fields, impls and bounds name, and `use` lines. Who uses an item is told for code too. For
//! what the code of an item names see `code_uses`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use cozo::{DataValue, UuidWrapper};
use ploke_core::Answer;
use ploke_transform::schema::edges::TypeUseRole;
use ploke_transform::schema::impls::{IMPLS_OF_TYPES, SAME_PACKAGE};
use ploke_transform::schema::packages::OPEN_CAUSES;
use uuid::Uuid;

#[cfg(feature = "body_uses")]
use crate::code_uses::{self, Asked, User, is_named_in_code, named_in_code};
use crate::database::{to_string, to_string_list, to_usize, to_uuid};
use crate::helpers::{Moment, spellings};
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE, outer_rules};
use crate::neighbors::{ItemAddress, addresses, item_rules};
use crate::{Database, DbError, NodeType};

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
    MaybeHidden,
    OtherKind,
    Ambiguous,
    Circle,
    /// In its own package there is nothing with this name.
    NotFound,
    /// The definition is there, and ploke did not link it.
    Missed,
}

impl LinkGap {
    pub(crate) fn read(cause: &str, detail: Option<&str>) -> Result<Self, DbError> {
        let package = || detail.unwrap_or_default().to_string();
        Ok(match cause {
            "NotStored" => Self::NotLoaded(package()),
            "NoLibrary" => Self::NoLibrary(package()),
            "NotExported" => Self::NotPublic,
            "MaybeFromGlob" => Self::MaybeFromGlob(package()),
            "MaybeFromFeature" => Self::MaybeFromFeature,
            "MaybeFromMacro" => Self::MaybeFromMacro,
            "MaybeHidden" => Self::MaybeHidden,
            "OtherKind" => Self::OtherKind,
            "Ambiguous" => Self::Ambiguous,
            "Circle" => Self::Circle,
            "NotFound" => Self::NotFound,
            "Missed" => Self::Missed,
            other => {
                return Err(DbError::Cozo(format!(
                    "a name without a link has the unknown cause `{other}`"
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
            Self::MaybeFromGlob(package) if package.is_empty() => {
                f.write_str("not found; a `use` of everything in another module may bring it")
            }
            Self::MaybeFromGlob(package) => write!(
                f,
                "it may come from a `pub use` of all of {package}, which is not loaded"
            ),
            Self::MaybeFromFeature => {
                f.write_str("not found; a feature of the package that is off may bring it")
            }
            Self::MaybeFromMacro => {
                f.write_str("not found; a macro call that is not expanded, or an item that is not read, may make it")
            }
            Self::MaybeHidden => {
                f.write_str("a name that is not public may hide what a `pub use` of everything brings")
            }
            Self::OtherKind => f.write_str("it leads to an item that is no type or trait"),
            Self::Ambiguous => f.write_str("several items fit"),
            Self::Circle => f.write_str("the `pub use` lines lead in a circle"),
            Self::NotFound => f.write_str("its own package has nothing with this name"),
            Self::Missed => {
                f.write_str("ploke did not find what it leads to, though that is there")
            }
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
    /// Two programs can both have a file at the same path, each as a module of its own.
    pub id: Uuid,
}

/// Those in one package that use an item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackageUsers {
    /// Those that name it in a type or impl.
    pub items: BTreeMap<Uuid, BTreeSet<UseKind>>,
    /// Those whose code names it, or for a type or trait one of its variants, methods and associated constants. An item can be
    /// here and in `items`.
    #[cfg(feature = "body_uses")]
    pub code: BTreeMap<Uuid, Vec<User>>,
    /// The modules with a `use` of it.
    pub imports: BTreeSet<ModulePlace>,
    /// The modules with a `use` of everything in a module that has it.
    pub globs: BTreeSet<ModulePlace>,
}

impl PackageUsers {
    /// Those in types, impls and code, each once.
    pub fn all_items(&self) -> BTreeSet<Uuid> {
        let items = self.items.keys().copied();
        #[cfg(feature = "body_uses")]
        let items = items.chain(self.code.keys().copied());
        items.collect()
    }
}

/// Who uses an item, by the package.
pub type Users = BTreeMap<Package, PackageUsers>;

/// Why an item can have users that were not found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserGap {
    /// For an item of this kind it is not stored where code names it.
    Bodies,
    #[cfg(feature = "body_uses")]
    Code(code_uses::UserGap),
    /// These name something that is called like the item, and it is not known what that is. One that is known to use the
    /// item in another place is not here.
    Names { cause: LinkGap, users: Users },
    /// So many other names are open too. An unknown `use .. as ..` can give the item such a name.
    OtherNames { cause: LinkGap, count: usize },
    /// Macro calls that are not expanded, in packages that can have the item. What they make can use it.
    Macros(BTreeMap<Package, usize>),
    /// Places in such packages with items that could not be read.
    Unread(BTreeMap<Package, usize>),
    /// Packages that can have the item and are not loaded.
    NotLoaded(BTreeSet<String>),
}

impl UserGap {
    const MACROS: &str = "macro_gap";
    const UNREAD: &str = "unread_item";
}

impl fmt::Display for UserGap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let in_packages = |packages: &BTreeMap<Package, usize>| {
            let packages = packages
                .iter()
                .map(|(package, count)| format!("{count} in {}", package.name));
            packages.collect::<Vec<_>>().join(", ")
        };
        match self {
            Self::Bodies => f.write_str(
                "for an item of this kind it is not known what the code of functions and constants names",
            ),
            #[cfg(feature = "body_uses")]
            Self::Code(gap) => write!(f, "{gap}"),
            Self::Names { cause, users } => {
                let count = |users: &PackageUsers| users.items.len() + users.imports.len();
                let count: usize = users.values().map(count).sum();
                write!(f, "{count} name something that is called like it: {cause}")
            }
            Self::OtherNames { cause, count } => write!(
                f,
                "{count} names of something else can be another name for it: {cause}"
            ),
            Self::Macros(packages) => write!(
                f,
                "macro calls that are not expanded can use it: {}",
                in_packages(packages)
            ),
            Self::Unread(packages) => write!(
                f,
                "items that could not be read can use it: places with them are {}",
                in_packages(packages)
            ),
            Self::NotLoaded(packages) => {
                let first: Vec<_> = packages.iter().take(5).map(String::as_str).collect();
                write!(
                    f,
                    "{} packages that can use it are not loaded: {}",
                    packages.len(),
                    first.join(", ")
                )?;
                match packages.len() > first.len() {
                    true => f.write_str(", .."),
                    false => Ok(()),
                }
            }
        }
    }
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

fn uuid_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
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
?[id, namespace, file_path, path, owner, module] := near[id, file], *file_mod{{ owner_id: file, namespace, file_path @ 'NOW' }},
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
                id: to_uuid(&row[5])?,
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
/// `first` is the package that the path starts with, or empty for a name that stays in its package. `counted[..]`: how many of
/// those in `open_total` are among them.
const POSSIBLE: &str = r#"
wanted_name[name] := name in $names
at[source, owner] := crate_id in $crates, wanted_name[name], *open_name_at{ crate_id, name, source_id: source @ 'NOW' },
    owner = crate_id
named[source, owner, cause, detail, kind, path, first] := at[source, owner],
    *outside_gap{ source_id: source, cause, detail @ 'NOW' }, is_in(cause, $causes),
    *outside_name{ source_id: source, kind, path @ 'NOW' }, first = first(path)
named[source, owner, cause, detail, kind, path, first] := at[source, owner],
    *open_name{ namespace: owner, source_id: source, kind, cause, path @ 'NOW' }, detail = null, first = ''
fit[source, cause, detail, first] := named[source, _, cause, detail, _, path, first], is_in(last(path), $names)
fit[source, cause, detail, first] := named[source, _, cause, detail, kind, path, first], kind == 'Import',
    length(path) > 2, is_in(get(path, length(path) - 2), $enum_names)
fits[source] := fit[source, _, _, _]
counted[owner, first, cause, detail, source] := fits[source], named[source, owner, cause, detail, _, _, first]
way[owner, first] <- $ways
?[id, how, cause, detail, first, count] := fit[source, cause, detail, first],
    *type_user{ target_id: source, role: how, owner_id: id @ 'NOW' }, count = 1
?[id, how, cause, detail, first, count] := fit[id, cause, detail, first], *import{ id @ 'NOW' }, how = 'import', count = 1
total[cause, detail, sum(count)] := way[owner, first],
    *open_total{ crate_id: owner, package: first, cause, detail, count @ 'NOW' }
?[id, how, cause, detail, first, count] := total[cause, detail, count], id = null, how = null, first = null
minus[cause, detail, count(source)] := way[owner, first], counted[owner, first, cause, detail, source]
?[id, how, cause, detail, first, count] := minus[cause, detail, less], id = null, how = null, first = null, count = -less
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

/// Who names an item, in all loaded packages: in a type, an impl, a `use` line or in code. The item and its own methods do
/// not count, those in all impls of a type. Who uses an alias of it, or an associated type that stands for it,
/// is a question about that alias or type. An error for a variant: its users are among those of the enum, each with the variant as its `target`.
pub fn users_of(db: &Database, item: Uuid) -> Result<Answer<Users, UserGap>, DbError> {
    let now = Moment::now(db);
    let kind = kind_of(now, item)?;
    let is_assoc = [NodeType::Method, NodeType::AssocConst]
        .iter()
        .any(|assoc| assoc.relation_str() == kind);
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
    let mut of_trait = BTreeSet::new();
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
                if role == TypeUseRole::ImplTrait && row[2] == DataValue::from(0) {
                    of_trait.insert(id);
                }
                owners.entry(id).or_default().insert(kind);
            }
        }
    }
    let lines = Lines::read(now, &loaded)?;
    let of = places(now, &loaded, &[item].into())?;
    let of = of.get(&item).ok_or(DbError::NotFound)?.package.id;
    let ways = Ways::to(of, &lines);
    // No type and no `use` line can name a method
    let (candidates, others) = match is_assoc {
        true => Default::default(),
        false => open_names(now, item, &found.imports, &ways)?,
    };
    let impls = &own | &of_trait;
    let code = InCode::read(now, (item, kind), impls, loaded.ids(), &ways)?;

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
    all.extend(code.items());
    all.insert(item);
    let places = places(now, &loaded, &all)?;
    let is_own = |id: &Uuid| {
        let owner = places.get(id).and_then(|place| place.owner);
        *id == item || owner.is_some_and(|owner| own.contains(&owner))
    };
    found.items.retain(|id, _| !is_own(id));

    let (code, mut gaps) = code.without(is_own);

    let mut possible = BTreeMap::<LinkGap, Found>::new();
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
        if is_known || is_own(&id) || !ways.has(user.id, &first) {
            continue;
        }
        let of_cause = possible.entry(cause).or_default();
        match kind {
            Some(kind) => _ = of_cause.items.entry(id).or_default().insert(kind),
            None => _ = of_cause.imports.insert(id),
        }
    }
    for (cause, found) in possible {
        let users = found.by_package(&places)?;
        gaps.push(UserGap::Names { cause, users });
    }
    let others = others.into_iter();
    gaps.extend(others.map(|(cause, count)| UserGap::OtherNames { cause, count }));
    gaps.extend(not_read(now, &loaded, &ways.packages)?);
    let mut not_loaded = left_out(now)?;
    not_loaded.extend(ways.not_loaded);
    if !not_loaded.is_empty() {
        gaps.push(UserGap::NotLoaded(not_loaded));
    }
    let mut users = found.by_package(&places)?;
    code.add_to(&mut users, &places)?;
    Ok(Answer::new(users, gaps))
}

/// The table of an item.
fn kind_of(now: Moment, item: Uuid) -> Result<&'static str, DbError> {
    let id = BTreeSet::from([item]);
    if let Some(address) = addresses(now, &id)?.remove(&item) {
        return Ok(address.kind);
    }
    let variant = "?[name] := *variant{ id, name @ 'NOW' }, id = $id";
    match now.rows(variant, one_id(item))?.first() {
        Some(row) => Err(DbError::QueryConstruction(format!(
            "`{}` is a variant: its users are among those of its enum",
            to_string(&row[0])?
        ))),
        None => Err(DbError::NotFound),
    }
}

/// Who names an item in code.
#[cfg(feature = "body_uses")]
struct InCode {
    users: Vec<User>,
    gaps: Vec<UserGap>,
}

#[cfg(feature = "body_uses")]
impl InCode {
    fn read(
        now: Moment,
        (item, kind): (Uuid, &str),
        impls: BTreeSet<Uuid>,
        loaded: DataValue,
        ways: &Ways,
    ) -> Result<Self, DbError> {
        if !is_named_in_code(kind) {
            return Ok(Self {
                users: Vec::new(),
                gaps: vec![UserGap::Bodies],
            });
        }
        let address = addresses(now, &[item].into())?.remove(&item);
        let asked = Asked {
            id: item,
            address: &address.ok_or(DbError::NotFound)?,
            impls,
            loaded,
            ways: &ways.names,
        };
        let (users, gaps) = named_in_code(now, asked)?;
        let gaps = gaps.into_iter().map(UserGap::Code).collect();
        Ok(Self { users, gaps })
    }

    fn user_of(gap: &UserGap) -> Option<Uuid> {
        match gap {
            UserGap::Code(code_uses::UserGap::SameName { id, .. }) => Some(*id),
            UserGap::Code(code_uses::UserGap::ThroughTrait(user)) => Some(user.id),
            _ => None,
        }
    }

    fn items(&self) -> impl Iterator<Item = Uuid> {
        let users = self.users.iter().map(|user| user.id);
        users.chain(self.gaps.iter().filter_map(Self::user_of))
    }

    fn without(mut self, is_own: impl Fn(&Uuid) -> bool) -> (Self, Vec<UserGap>) {
        self.users.retain(|user| !is_own(&user.id));
        let mut gaps = std::mem::take(&mut self.gaps);
        gaps.retain(|gap| Self::user_of(gap).is_none_or(|id| !is_own(&id)));
        (self, gaps)
    }

    fn add_to(self, users: &mut Users, places: &BTreeMap<Uuid, Place>) -> Result<(), DbError> {
        for user in self.users {
            let place = places.get(&user.id).ok_or(DbError::NotFound)?;
            let of_package = users.entry(place.package.clone()).or_default();
            of_package.code.entry(user.id).or_default().push(user);
        }
        Ok(())
    }
}

/// Without the feature, what code names is not stored.
#[cfg(not(feature = "body_uses"))]
struct InCode;

#[cfg(not(feature = "body_uses"))]
impl InCode {
    fn read(
        _: Moment,
        _: (Uuid, &str),
        _: BTreeSet<Uuid>,
        _: DataValue,
        _: &Ways,
    ) -> Result<Self, DbError> {
        Ok(Self)
    }

    fn items(&self) -> impl Iterator<Item = Uuid> {
        std::iter::empty()
    }

    fn without(self, _: impl Fn(&Uuid) -> bool) -> (Self, Vec<UserGap>) {
        (self, vec![UserGap::Bodies])
    }

    fn add_to(self, _: &mut Users, _: &BTreeMap<Uuid, Place>) -> Result<(), DbError> {
        Ok(())
    }
}

/// What is not in the graph of these packages: calls that are not expanded, and items that could not be read.
fn not_read(
    now: Moment,
    loaded: &Loaded,
    packages: &BTreeSet<Uuid>,
) -> Result<Vec<UserGap>, DbError> {
    let script = "id[id] <- $ids
        table[relation] <- $tables
        ?[id, relation, count] := id[id], table[relation], *crate_ids{ namespace: id, relation, ids }, count = length(ids)";
    let mut params = Database::ids_param(packages);
    let tables = [UserGap::MACROS, UserGap::UNREAD];
    let tables = tables.map(|table| DataValue::List(vec![table.into()]));
    params.insert("tables".to_string(), DataValue::List(tables.into()));
    let mut macros = BTreeMap::new();
    let mut unread = BTreeMap::new();
    for row in now.rows(script, params)? {
        let (package, _) = loaded.0.get(&to_uuid(&row[0])?).ok_or(DbError::NotFound)?;
        let of_table = match to_string(&row[1])?.as_str() {
            UserGap::MACROS => &mut macros,
            _ => &mut unread,
        };
        let count = to_usize(&row[2])?;
        if count > 0 {
            of_table.insert(package.clone(), count);
        }
    }
    let gaps = [
        (!macros.is_empty()).then_some(UserGap::Macros(macros)),
        (!unread.is_empty()).then_some(UserGap::Unread(unread)),
    ];
    Ok(gaps.into_iter().flatten().collect())
}

/// The folders of members of a workspace that were unloaded.
fn left_out(now: Moment) -> Result<BTreeSet<String>, DbError> {
    let script = "?[left_out] := *workspace_metadata{ id, left_out @ 'NOW' }";
    let mut folders = BTreeSet::new();
    for row in now.rows(script, BTreeMap::new())? {
        for folder in to_string_list(&row[0])? {
            let name = std::path::Path::new(&folder).file_name();
            folders.insert(name.map_or(folder.clone(), |name| name.to_string_lossy().into()));
        }
    }
    Ok(folders)
}

/// Someone that names an item without a link.
struct Candidate {
    id: Uuid,
    /// `None` for a `use` line.
    kind: Option<UseKind>,
    cause: LinkGap,
    /// The package that the path starts with, or empty if the name stays in its own package.
    first: String,
}

/// Those that name something called like `item`. `imports`: the `use` lines that lead to it, which can give it other names.
/// With them come the numbers of all other open names that can lead to its package, by the cause.
fn open_names(
    now: Moment,
    item: Uuid,
    imports: &BTreeSet<Uuid>,
    ways: &Ways,
) -> Result<(Vec<Candidate>, BTreeMap<LinkGap, usize>), DbError> {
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
        is_enum |= row[1].get_str() == Some(NodeType::Enum.relation_str());
    }
    let enum_names = if is_enum { names.clone() } else { Vec::new() };
    let causes = OPEN_CAUSES.map(DataValue::from).to_vec();
    let crates = ways.packages.iter().map(|id| uuid_value(*id)).collect();
    let pairs = ways.names.iter();
    let pairs =
        pairs.map(|(id, name)| DataValue::List(vec![uuid_value(*id), name.as_str().into()]));
    let params = [
        ("names", names),
        ("enum_names", enum_names),
        ("causes", causes),
        ("crates", crates),
        ("ways", pairs.collect()),
    ];
    let params = params.map(|(name, list)| (name.to_string(), DataValue::List(list)));
    let script = [POSSIBLE, COMPUTE_ONCE].concat();
    let mut found = Vec::new();
    let mut counts = BTreeMap::<LinkGap, i64>::new();
    for row in now.rows(&script, params.into())? {
        let [id, how, cause, detail, first, count] = &row[..] else {
            unreachable!("the query has six columns")
        };
        let cause = LinkGap::read(&to_string(cause)?, detail.get_str())?;
        if *id == DataValue::Null {
            let count = count.get_int();
            let count = count.ok_or_else(|| DbError::Cozo(format!("no count: {row:?}")))?;
            *counts.entry(cause).or_default() += count;
            continue;
        }
        found.push(Candidate {
            id: to_uuid(id)?,
            kind: match to_string(how)?.as_str() {
                "import" => None,
                role => Some(use_kind(role)?.1),
            },
            cause,
            first: to_string(first)?,
        });
    }
    let counts = counts.into_iter().filter(|(_, count)| *count != 0);
    let counts = counts.map(|(cause, count)| {
        let count = usize::try_from(count);
        let count = count.map_err(|_| DbError::Cozo("`open_total` has too few names".to_string()));
        Ok((cause, count?))
    });
    Ok((found, counts.collect::<Result<_, DbError>>()?))
}

/// The lines of the manifests of all loaded packages.
struct Lines(Vec<Line>);

struct Line {
    owner: Uuid,
    package: String,
    name: String,
    is_dev: bool,
    loaded: Option<Uuid>,
    is_registry: bool,
}

impl Lines {
    /// The table is small, so reading all of it is cheap.
    fn read(now: Moment, loaded: &Loaded) -> Result<Self, DbError> {
        let script = "?[owner_id, name, kind, package_id, folder, locked, source, package] :=
            *dependency{ owner_id, name, kind, package_id, folder, locked, source, package @ 'NOW' }";
        let rows = now.rows(script, BTreeMap::new())?;
        let lines = rows.iter().map(|row| {
            let found = loaded.package(&to_uuid(&row[3])?, &row[4], &row[5]);
            Ok(Line {
                owner: to_uuid(&row[0])?,
                package: to_string(&row[7])?,
                name: to_string(&row[1])?,
                is_dev: row[2].get_str() == Some("Dev"),
                loaded: found.map(|package| package.id),
                is_registry: row[6].get_str() == Some("Registry"),
            })
        });
        Ok(Self(lines.collect::<Result<_, DbError>>()?))
    }

    /// The dependencies through which the items of `target` can be reached. A registry takes no package that depends on a
    /// folder, so one that is not loaded and comes from there can only have items of others that do.
    fn ways_to(&self, target: Uuid) -> Vec<&Line> {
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
        ways.collect()
    }
}

/// How the items of one package can be reached.
struct Ways {
    /// The packages that can name them, with their own.
    packages: BTreeSet<Uuid>,
    /// The dependencies that can lead there: the package that has one, and its name there. A path that starts with an empty
    /// name stays in its package.
    names: BTreeSet<(Uuid, String)>,
    not_loaded: BTreeSet<String>,
}

impl Ways {
    fn to(target: Uuid, lines: &Lines) -> Self {
        let ways = lines.ways_to(target);
        let packages = ways.iter().map(|line| line.owner).chain([target]);
        let packages: BTreeSet<_> = packages.collect();
        let names = ways.iter().map(|line| (line.owner, line.name.clone()));
        let own = packages.iter().map(|id| (*id, String::new()));
        let not_loaded = ways.iter().filter(|line| line.loaded.is_none());
        Self {
            names: names.chain(own).collect(),
            not_loaded: not_loaded.map(|line| line.package.clone()).collect(),
            packages,
        }
    }

    fn has(&self, user: Uuid, first: &str) -> bool {
        self.names.contains(&(user, first.to_string()))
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
