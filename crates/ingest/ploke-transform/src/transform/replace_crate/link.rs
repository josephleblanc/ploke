//! Links between packages.
//!
//! A stage of its own, after the rows of crates are written. What a crate names of others (`outside_name`) is looked up
//! in what those offer (`exported_name`), and either the item or the cause is stored. The links of a crate follow from the
//! rows of that crate and of those it depends on. So they are made again for the crates that were stored, and, if what one
//! of these offers has changed, for all that depend on it, also through others.
//! The hashes of the files that have the macros of other crates are brought up to date here too.

use std::collections::HashMap;
use std::path::Path;

use syn_parser::discovery::derive_crate_namespace;
use syn_parser::resolve::impls::OutsideLinks;

#[cfg(feature = "body_uses")]
mod before;
#[cfg(feature = "body_uses")]
mod code;
#[cfg(feature = "body_uses")]
mod listed;
#[cfg(feature = "body_uses")]
pub use before::Linked;
#[cfg(feature = "body_uses")]
pub use listed::{NamedItems, items_named};

use super::*;
#[cfg(feature = "body_uses")]
use crate::schema::body_uses::{
    BodyOutsideSchema, BodyOutsideUserSchema, BodySchema, ExportedMemberSchema, OpenCodeAtSchema,
    OpenCodeTotalSchema, SignaturesSchema, TypedWithSchema,
};
#[cfg(feature = "body_uses")]
use crate::transform::workspace;

use crate::schema::packages::{
    CrateFeatureSchema, DependencySchema, ExportedMoreSchema, ExportedNameSchema, OPEN_CAUSES,
    OpenNameAtSchema, OpenNameSchema, OpenTotalSchema, OutsideGapSchema, OutsideLinkSchema,
    OutsideNameSchema, OutsideUserSchema,
};

/// The tables that this stage writes. Storing a crate leaves them alone, but for sources that are gone.
pub(super) const LINK_TABLES: &[&str] = &[
    OutsideLinkSchema::SCHEMA.relation,
    OutsideUserSchema::SCHEMA.relation,
    OutsideGapSchema::SCHEMA.relation,
    OpenNameAtSchema::SCHEMA.relation,
    OpenTotalSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    BodyOutsideSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    BodyOutsideUserSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    OpenCodeAtSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    OpenCodeTotalSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    TypedWithSchema::SCHEMA.relation,
];

/// The tables with what a crate names of others.
const SOURCE_TABLES: &[&str] = &[
    OutsideNameSchema::SCHEMA.relation,
    OpenNameSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    BodySchema::SCHEMA.relation,
];

/// The tables that say what a crate offers.
const OFFER_TABLES: &[&str] = &[
    ExportedNameSchema::SCHEMA.relation,
    ExportedMoreSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    ExportedMemberSchema::SCHEMA.relation,
];

/// The tables that the links of other crates depend on. A `pub use` leads on through the dependencies.
const SEEN_BY_OTHERS: &[&str] = &[
    ExportedNameSchema::SCHEMA.relation,
    ExportedMoreSchema::SCHEMA.relation,
    DependencySchema::SCHEMA.relation,
    CrateFeatureSchema::SCHEMA.relation,
    #[cfg(feature = "body_uses")]
    ExportedMemberSchema::SCHEMA.relation,
];

/// Whether `writes` can change where the names of other crates lead.
pub(super) fn is_seen_by_others(writes: &BTreeMap<String, NamedRows>) -> bool {
    SEEN_BY_OTHERS
        .iter()
        .any(|table| writes.contains_key(*table))
}

/// Brings the links between packages up to date after `changes`. Returns how many rows were written. The changed packages were
/// read together, and with those `beside`, which are stored as they were read.
pub fn link_packages(
    db: &Db<MemStorage>,
    changes: &[CrateChange],
    beside: &BTreeSet<Uuid>,
) -> Result<usize, TransformError> {
    let mut to_link: BTreeSet<Uuid> = BTreeSet::new();
    let mut changed_offers: BTreeSet<Uuid> = BTreeSet::new();
    for change in changes {
        to_link.extend(&change.crates);
        if change.is_seen_by_others {
            changed_offers.extend(&change.crates);
        }
    }
    to_link.extend(users_of(db, &changed_offers)?);
    let packages = Packages::read(db, &to_link)?;
    let mut offers = HashMap::new();
    let mut rows = 0;
    #[cfg(feature = "body_uses")]
    let signatures = {
        let stored = changes.iter().flat_map(|change| &change.crates);
        signatures_of(db, &stored.chain(beside).copied().collect())?
    };
    #[cfg(not(feature = "body_uses"))]
    let _ = beside;
    for user in to_link.iter().filter(|id| packages.roots.contains_key(id)) {
        rows += link_crate(db, &packages, &mut offers, *user)?;
        #[cfg(feature = "body_uses")]
        if let Some(change) = changes.iter().find(|change| change.crates.contains(user))
            && let Some(with) = &change.typed_with
        {
            rows += put_typed_with(db, *user, with, &signatures)?;
        }
    }
    Ok(rows + update_macro_files(db, changes)?)
}

/// A macro can stay as it is in a file that changes. The crates that use it are not read again then, and this brings
/// their hash of the file up to date.
fn update_macro_files(
    db: &Db<MemStorage>,
    changes: &[CrateChange],
) -> Result<usize, TransformError> {
    let files: BTreeSet<_> = changes.iter().flat_map(|one| one.files.keys()).collect();
    if files.is_empty() {
        return Ok(0);
    }
    let files = files.into_iter().copied().collect();
    let columns = "namespace, macro_id, package_root, macro_hash, file_path, file_hash, call_ids";
    let script = format!(
        "changed[file] <- $ids
         ?[{columns}, at] := changed[file], *file_mod {{ owner_id: file, file_path, file_hash @ 'NOW' }},
            *used_macro {{ namespace, macro_id, package_root, macro_hash, file_path, file_hash: before, call_ids @ 'NOW' }},
            before != file_hash, *macro {{ id: macro_id, tracking_hash: macro_hash @ 'NOW' }}, at = 'ASSERT'"
    );
    let rows = query(db, &script, ids_param(&files))?;
    let count = rows.len();
    if count > 0 {
        let script = format!("?[{columns}, at] <- $rows :put used_macro");
        let rows = DataValue::List(rows.into_iter().map(DataValue::List).collect());
        let params = BTreeMap::from([("rows".to_string(), rows)]);
        db.run_script(&script, params, ScriptMutability::Mutable)?;
    }
    Ok(count)
}

/// The crates that depend on one of `crates`, also through others.
fn users_of(
    db: &Db<MemStorage>,
    crates: &BTreeSet<Uuid>,
) -> Result<BTreeSet<Uuid>, TransformError> {
    if crates.is_empty() {
        return Ok(BTreeSet::new());
    }
    let schema = DependencySchema::SCHEMA;
    let depends = format!(
        "*{} {{ {}: user, {}: used @ 'NOW' }}",
        schema.relation,
        schema.owner_id(),
        schema.package_id()
    );
    let script = format!(
        "changed[used] <- $ids
         user[user] := changed[used], {depends}
         user[user] := user[used], {depends}
         ?[user] := user[user]"
    );
    let rows = query(db, &script, ids_param(crates))?;
    rows.iter().map(|row| first_id(row)).collect()
}

fn link_crate(
    db: &Db<MemStorage>,
    packages: &Packages,
    offers: &mut HashMap<Uuid, Offers>,
    user: Uuid,
) -> Result<usize, TransformError> {
    let stored = StoredCrates::read_tables(db, user, &[SOURCE_TABLES, LINK_TABLES].concat())?;
    let tables = LINK_TABLES.iter();
    // It says how the crate was read, which stays as it is here.
    #[cfg(feature = "body_uses")]
    let tables = tables.filter(|table| **table != TypedWithSchema::SCHEMA.relation);
    let mut new: BTreeMap<&str, Rows> = tables.map(|table| (*table, Rows::new())).collect();
    let mut add = |table: &'static str, row: Vec<DataValue>, keys: usize| {
        let (key, vals) = row.split_at(keys);
        let rows = new.get_mut(table).expect("a link table");
        rows.insert(key.to_vec(), vals.to_vec());
    };

    let mut sources: BTreeMap<Uuid, (String, Vec<Vec<String>>)> = BTreeMap::new();
    let names = table_named(OutsideNameSchema::SCHEMA.relation)?;
    for (key, vals) in stored.rows(db, names)? {
        let kind = names.text(&vals, OutsideNameSchema::SCHEMA.kind())?;
        let path = names.names(&vals, OutsideNameSchema::SCHEMA.path())?;
        let path = path.ok_or_else(|| {
            TransformError::Database("a row of `outside_name` without a path".to_string())
        })?;
        let known = sources.entry(first_id(&key)?).or_insert((kind, Vec::new()));
        known.1.push(path);
    }
    let mut open = OpenNames::default();
    let names = table_named(OpenNameSchema::SCHEMA.relation)?;
    for (key, vals) in stored.rows(db, names)? {
        let [_, source] = &key[..] else {
            unreachable!("`open_name` has two keys")
        };
        let schema = OpenNameSchema::SCHEMA;
        let kind = names.text(&vals, schema.kind())?;
        let path = names.names(&vals, schema.path())?;
        let path = path.ok_or_else(|| {
            TransformError::Database("a row of `open_name` without a path".to_string())
        })?;
        open.name(source, &kind, &path);
        let cause = names.text(&vals, schema.cause())?;
        open.count([""].into(), &cause, None);
    }
    for (source, (kind, paths)) in sources {
        let wanted = Wanted::of(&kind)?;
        let rival = match wanted {
            Wanted::Anything => Rival::Refused,
            Wanted::Type | Wanted::Trait => Rival::Open,
        };
        let way_back = |item| vec![uuid_value(user), uuid_value(item), uuid_value(source)];
        let mut lookup = Lookup {
            db,
            packages,
            offers,
            names: Names::of_items(),
            open: Vec::new(),
        };
        let is_built_in = |path: &Vec<String>| in_built_in(path).is_some();
        let found = match paths.iter().any(is_built_in) {
            true => lookup.in_place_of_built_in(user, &paths)?,
            false => lookup.first_of(user, &paths, rival)?,
        };
        match found.and_then(|found| wanted.keep(found)) {
            Ok(found) => {
                for item in found {
                    add(OutsideUserSchema::SCHEMA.relation, way_back(item.id), 3);
                    let row = vec![
                        uuid_value(source),
                        uuid_value(item.id),
                        kind.as_str().into(),
                        item.table.as_str().into(),
                    ];
                    add(OutsideLinkSchema::SCHEMA.relation, row, 2);
                }
            }
            Err(gap) => {
                let (cause, detail, reached) = gap.columns();
                if OPEN_CAUSES.contains(&cause) {
                    let source = uuid_value(source);
                    for path in &paths {
                        open.name(&source, &kind, path);
                    }
                    let packages = paths.iter().filter_map(|path| path.first());
                    let packages = packages.map(String::as_str).collect();
                    // The other causes have the path here, and that is another one for each name
                    let is_package = ["NotStored", "MaybeFromGlob"].contains(&cause);
                    open.count(packages, cause, detail.as_deref().filter(|_| is_package));
                }
                if let Some(item) = reached {
                    add(OutsideUserSchema::SCHEMA.relation, way_back(item), 3);
                }
                let row = vec![
                    uuid_value(source),
                    cause.into(),
                    detail.map_or(DataValue::Null, DataValue::from),
                    reached.map_or(DataValue::Null, uuid_value),
                ];
                add(OutsideGapSchema::SCHEMA.relation, row, 1);
            }
        }
    }
    for (name, source) in open.names {
        let row = vec![uuid_value(user), name.into(), source];
        add(OpenNameAtSchema::SCHEMA.relation, row, 3);
    }
    for ([package, cause, detail], count) in open.totals {
        let row = [package, cause, detail].map(DataValue::from);
        let row = [&[uuid_value(user)], &row[..], &[count.into()]].concat();
        add(OpenTotalSchema::SCHEMA.relation, row, 4);
    }
    #[cfg(feature = "body_uses")]
    code::link_code(db, packages, offers, user, &stored, &mut add)?;
    push_links(db, user, stored, new)
}

/// Puts `new` in the place of the rows that `user` has in the same tables. `stored` has the lists of those.
fn push_links(
    db: &Db<MemStorage>,
    user: Uuid,
    stored: StoredCrates,
    new: BTreeMap<&str, Rows>,
) -> Result<usize, TransformError> {
    let mut writes = BTreeMap::new();
    let mut lists = stored.lists.clone();
    let mut count = 0;
    for (name, new) in new {
        let table = table_named(name)?;
        let key = vec![uuid_value(user), name.into()];
        let ids: BTreeSet<_> = new.keys().map(|key| first_id(key)).try_collect()?;
        if ids.is_empty() {
            lists.remove(&key);
        } else {
            let ids = ids.into_iter().map(uuid_value).collect();
            lists.insert(key, vec![DataValue::List(ids)]);
        }
        count += table.push_changes(stored.rows(db, table)?, new, &mut writes);
    }
    count += stored.push_changes(lists, &mut writes);
    db.import_relations(writes)?;
    Ok(count)
}

/// The packages whose code was read with other packages than it needs now, or with other signatures of them: which ones these
/// are, by the package that needs them.
#[cfg(feature = "body_uses")]
pub fn outdated_types(
    db: &Db<MemStorage>,
) -> Result<BTreeMap<Uuid, BTreeSet<Uuid>>, TransformError> {
    let crates: BTreeSet<_> = workspace::stored_crates(db)?.into_keys().collect();
    let packages = Packages::read(db, &crates)?;
    let signatures = signatures_of(db, &crates)?;
    let table = table_named(TypedWithSchema::SCHEMA.relation)?;
    let at = table.val_index(TypedWithSchema::SCHEMA.signatures_hash())?;
    let mut read_with: BTreeMap<Uuid, BTreeMap<Uuid, DataValue>> = BTreeMap::new();
    for (key, mut vals) in table.rows_starting_with(db, &crates)? {
        let of_user = read_with.entry(first_id(&key)?).or_default();
        of_user.insert(first_id(&key[1..])?, vals.swap_remove(at));
    }
    let mut outdated = BTreeMap::new();
    for user in crates {
        let mut before = read_with.remove(&user).unwrap_or_default();
        let used = packages.used_by(user).into_iter();
        let mut other: BTreeSet<_> = used
            .filter(|id| before.remove(id).as_ref() != signatures.get(id))
            .collect();
        other.extend(before.into_keys());
        if !other.is_empty() {
            outdated.insert(user, other);
        }
    }
    Ok(outdated)
}

/// What is stored in `signatures` for `crates`.
#[cfg(feature = "body_uses")]
fn signatures_of(
    db: &Db<MemStorage>,
    crates: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, DataValue>, TransformError> {
    let table = table_named(SignaturesSchema::SCHEMA.relation)?;
    let rows = table.rows_starting_with(db, crates)?;
    let at = table.val_index(SignaturesSchema::SCHEMA.signatures_hash())?;
    let found = rows.into_iter();
    let found = found.map(|(key, mut vals)| Ok((first_id(&key)?, vals.swap_remove(at))));
    found.collect()
}

/// Which packages `user` was read together with. One of them that was not stored after all is no reason to believe a type.
#[cfg(feature = "body_uses")]
fn put_typed_with(
    db: &Db<MemStorage>,
    user: Uuid,
    with: &BTreeSet<Uuid>,
    signatures: &BTreeMap<Uuid, DataValue>,
) -> Result<usize, TransformError> {
    let table = TypedWithSchema::SCHEMA.relation;
    let stored = StoredCrates::read_tables(db, user, &[table])?;
    let rows = with.iter().map(|id| {
        let signatures = signatures.get(id).cloned();
        let signatures = signatures.unwrap_or(uuid_value(Uuid::nil()));
        (vec![uuid_value(user), uuid_value(*id)], vec![signatures])
    });
    push_links(db, user, stored, BTreeMap::from([(table, rows.collect())]))
}

/// The rows of `open_name_at` and `open_total` for one crate, without the crate.
#[derive(Default)]
struct OpenNames {
    names: BTreeSet<(String, DataValue)>,
    totals: BTreeMap<[String; 3], i64>,
}

impl OpenNames {
    fn name(&mut self, source: &DataValue, kind: &str, path: &[String]) {
        let count = if kind == "Import" { 2 } else { 1 };
        for name in path.iter().rev().take(count) {
            self.names.insert((name.clone(), source.clone()));
        }
    }

    fn count(&mut self, packages: BTreeSet<&str>, cause: &str, detail: Option<&str>) {
        for package in packages {
            let total = [package, cause, detail.unwrap_or_default()].map(str::to_string);
            *self.totals.entry(total).or_default() += 1;
        }
    }
}

/// Where the names of a stored crate lead, for questions about its impls and those of the members that it uses.
pub fn outside_links(db: &Db<MemStorage>, user: Uuid) -> Result<OutsideLinks, TransformError> {
    let (links, gaps) = (
        OutsideLinkSchema::SCHEMA.relation,
        OutsideGapSchema::SCHEMA.relation,
    );
    let stored = StoredCrates::read_tables(db, user, &[links, gaps])?;
    let mut found = OutsideLinks::default();
    for key in stored.rows(db, table_named(links)?)?.into_keys() {
        let items = found.items.entry(first_id(&key)?).or_default();
        items.push(first_id(&key[1..])?);
    }
    let gaps = table_named(gaps)?;
    for (key, vals) in stored.rows(db, gaps)? {
        let cause = gaps.text(&vals, OutsideGapSchema::SCHEMA.cause())?;
        if cause == Gap::StandardLibrary(BTreeSet::new()).columns().0 {
            found.of_std.insert(first_id(&key)?);
        }
    }
    Ok(found)
}

fn table_named(name: &str) -> Result<&'static Table, TransformError> {
    let mut tables = crate_tables()?.iter();
    tables
        .find(|table| table.name == name)
        .ok_or_else(|| no_table(name))
}

/// Some of the stored crates, with all that they depend on.
#[derive(Default)]
struct Packages {
    /// Folder and version by namespace.
    roots: BTreeMap<Uuid, (PathBuf, String)>,
    dependencies: BTreeMap<Uuid, Vec<Dependency>>,
    /// Those with a feature that the build can have and with which they were not read.
    with_less: BTreeSet<Uuid>,
}

struct Dependency {
    id: Uuid,
    name: String,
    package: String,
    locked: Option<String>,
    folder: Option<PathBuf>,
}

impl Packages {
    /// Reads nothing of other crates, so that storing a crate does not cost more beside many.
    fn read(db: &Db<MemStorage>, crates: &BTreeSet<Uuid>) -> Result<Self, TransformError> {
        let mut packages = Self::default();
        let mut seen = crates.clone();
        let mut next = crates.clone();
        while !next.is_empty() {
            let used = packages.add(db, &next)?;
            next = used.into_iter().filter(|id| seen.insert(*id)).collect();
        }
        Ok(packages)
    }

    /// Returns what `crates` depend on.
    fn add(
        &mut self,
        db: &Db<MemStorage>,
        crates: &BTreeSet<Uuid>,
    ) -> Result<BTreeSet<Uuid>, TransformError> {
        let table = table_named(CrateContextSchema::SCHEMA.relation)?;
        for (key, vals) in table.rows_starting_with(db, crates)? {
            let root = table.text(&vals, CrateContextSchema::SCHEMA.root_path())?;
            let version = table.text(&vals, CrateContextSchema::SCHEMA.version())?;
            self.roots.insert(first_id(&key)?, (root.into(), version));
        }
        let mut used = BTreeSet::new();
        let schema = DependencySchema::SCHEMA;
        let table = table_named(schema.relation)?;
        for (key, vals) in table.rows_starting_with(db, crates)? {
            let optional = |column: &str| match &vals[table.val_index(column)?] {
                DataValue::Null => Ok::<_, TransformError>(None),
                _ => table.text(&vals, column).map(Some),
            };
            let name = table.keys.iter().position(|column| column == schema.name());
            let name = name.and_then(|at| key[at].get_str());
            let name = name.ok_or_else(|| no_table(schema.relation))?;
            let id = &vals[table.val_index(schema.package_id())?];
            let id = first_id(std::slice::from_ref(id))?;
            used.insert(id);
            let of_user = self.dependencies.entry(first_id(&key)?).or_default();
            of_user.push(Dependency {
                id,
                name: name.to_string(),
                package: table.text(&vals, schema.package())?,
                locked: optional(schema.locked())?,
                folder: optional(schema.folder())?.map(PathBuf::from),
            });
        }
        let table = table_named(CrateFeatureSchema::SCHEMA.relation)?;
        let schema = CrateFeatureSchema::SCHEMA;
        let read_with = [schema.is_on(), schema.in_tests()].map(|one| table.val_index(one));
        let [Ok(is_on), Ok(in_tests)] = read_with else {
            return Err(no_table(schema.relation));
        };
        let in_build = table.val_index(schema.in_build())?;
        for (key, vals) in table.rows_starting_with(db, crates)? {
            let [is_on, in_tests, in_build] =
                [is_on, in_tests, in_build].map(|at| vals[at].get_bool());
            if is_on != Some(true) && in_tests != Some(true) && in_build != Some(false) {
                self.with_less.insert(first_id(&key)?);
            }
        }
        Ok(used)
    }

    /// The packages that `user` depends on, also through others.
    #[cfg(feature = "body_uses")]
    fn used_by(&self, user: Uuid) -> BTreeSet<Uuid> {
        let mut found = BTreeSet::from([user]);
        let mut next = vec![user];
        while let Some(at) = next.pop() {
            for dependency in self.dependencies.get(&at).into_iter().flatten() {
                if let Ok(id) = self.named(at, &dependency.name)
                    && found.insert(id)
                {
                    next.push(id);
                }
            }
        }
        // With a dev-dependency it can lead back.
        found.remove(&user);
        found
    }

    /// The crate that `name` means in `user`. The namespace of a crate comes from its name alone, so the folder or, if
    /// the source is not on this machine, the version has to be the same too.
    fn named(&self, user: Uuid, name: &str) -> Result<Uuid, Gap> {
        let mut dependencies = self.dependencies.get(&user).into_iter().flatten();
        let mut missing = name.to_string();
        let mut is_named = false;
        let stored = dependencies.find(|dependency| {
            if dependency.name != name {
                return false;
            }
            is_named = true;
            missing = dependency.package.clone();
            if let Some(version) = &dependency.locked {
                missing = format!("{missing} {version}");
            }
            let stored = self.roots.get(&dependency.id);
            stored.is_some_and(|stored| {
                is_meant(dependency.folder.as_deref(), &dependency.locked, stored)
            })
        });
        stored
            .map(|dependency| dependency.id)
            .ok_or(match is_named {
                false if ["std", "core", "alloc"].contains(&name) => {
                    Gap::StandardLibrary(BTreeSet::new())
                }

                _ => Gap::NotStored(missing),
            })
    }
}

/// Whether a stored package, with its folder and version, is the one of a dependency.
fn is_meant(folder: Option<&Path>, locked: &Option<String>, stored: &(PathBuf, String)) -> bool {
    let (root, version) = stored;
    match folder {
        Some(folder) => folder == root,
        None => locked.as_ref() == Some(version),
    }
}

/// Whether a stored package depends on the one of `context`, or that one on a stored one.
pub fn has_neighbours(db: &Db<MemStorage>, context: &CrateContext) -> Result<bool, TransformError> {
    let mut near = users_of(db, &BTreeSet::from([context.namespace]))?;
    near.remove(&context.namespace);
    Ok(!near.is_empty() || !stored_dependencies(db, context)?.is_empty())
}

/// The folders of the stored packages that the one of `context` depends on.
pub fn stored_dependencies(
    db: &Db<MemStorage>,
    context: &CrateContext,
) -> Result<BTreeSet<PathBuf>, TransformError> {
    let packages = context.packages.iter().flatten();
    let packages = packages.map(|one| (derive_crate_namespace(&one.package, ""), one));
    let packages = packages.collect_vec();
    let ids: BTreeSet<_> = packages.iter().map(|(id, _)| *id).collect();
    let mut stored = Packages::default();
    stored.add(db, &ids)?;
    let found = packages.into_iter().filter_map(|(id, one)| {
        let stored = stored.roots.get(&id)?;
        is_meant(one.folder.as_deref(), &one.locked, stored).then(|| stored.0.clone())
    });
    Ok(found.collect())
}

/// What a crate offers, by module and name.
#[derive(Default)]
struct Offers {
    root: Option<Uuid>,
    /// The name by which others know it.
    library: Option<String>,
    names: HashMap<Uuid, HashMap<String, Vec<Offer>>>,
    /// The paths of `pub use other::*`, and `None` for a macro call that is not expanded.
    more: HashMap<Uuid, Vec<Option<Vec<String>>>>,
    /// The items of types and traits.
    #[cfg(feature = "body_uses")]
    members: HashMap<Uuid, HashMap<String, Vec<Item>>>,
}

/// The namespaces of Rust.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Space {
    Type,
    Value,
    Macro,
}

#[derive(Clone)]
enum Offer {
    Item {
        item: Item,
        space: Space,
    },
    Outside(Vec<String>),
    /// Others get nothing by this name, also not from a glob import.
    Hidden(Hidden),
}

#[derive(Clone)]
enum Hidden {
    In(Space),
    /// In each namespace in which this path is something.
    Outside(Vec<String>),
    /// Perhaps, or from only some of the glob imports.
    Unsure,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Item {
    id: Uuid,
    table: String,
}

impl Offers {
    fn read(db: &Db<MemStorage>, namespace: Uuid) -> Result<Self, TransformError> {
        let stored = StoredCrates::read_tables(db, namespace, OFFER_TABLES)?;
        let mut offers = Self::default();
        let schema = ExportedNameSchema::SCHEMA;
        let table = table_named(schema.relation)?;
        let name_at = table.keys.iter().position(|column| column == schema.name());
        for (key, vals) in stored.rows(db, table)? {
            let owner = first_id(&key)?;
            let name = name_at.and_then(|at| key[at].get_str());
            let name = name.ok_or_else(|| no_table(schema.relation))?;
            let space = table.text(&vals, schema.space())?;
            let in_space = match &space[..] {
                "Type" => Some(Space::Type),
                "Value" => Some(Space::Value),
                "Macro" => Some(Space::Macro),
                _ => None,
            };
            let id = &vals[table.val_index(schema.item_id())?];
            let outside = table.names(&vals, schema.outside())?;
            let offer = match (&space[..], in_space, outside) {
                ("Any", _, Some(path)) => Offer::Outside(path),
                ("Hidden", _, Some(path)) => Offer::Hidden(Hidden::Outside(path)),
                ("Hidden", _, None) => Offer::Hidden(Hidden::Unsure),
                (_, Some(space), None) if *id == DataValue::Null => {
                    Offer::Hidden(Hidden::In(space))
                }
                (_, Some(space), None) => Offer::Item {
                    item: Item {
                        id: first_id(std::slice::from_ref(id))?,
                        table: table.text(&vals, schema.item_table())?,
                    },
                    space,
                },
                (other, _, outside) => {
                    return Err(TransformError::Database(format!(
                        "`exported_name` has the space `{other}` with the path {outside:?}"
                    )));
                }
            };
            if owner == namespace {
                if let Offer::Item { item, .. } = offer {
                    offers.root = Some(item.id);
                    offers.library = Some(name.to_string());
                }
                continue;
            }
            let names = offers.names.entry(owner).or_default();
            names.entry(name.to_string()).or_default().push(offer);
        }
        let schema = ExportedMoreSchema::SCHEMA;
        let table = table_named(schema.relation)?;
        for (key, vals) in stored.rows(db, table)? {
            let more = offers.more.entry(first_id(&key)?).or_default();
            more.push(table.names(&vals, schema.outside())?);
        }
        #[cfg(feature = "body_uses")]
        code::read_members(db, &stored, &mut offers)?;
        Ok(offers)
    }
}

/// What a source can lead to.
#[derive(Clone, Copy)]
enum Wanted {
    Anything,
    Type,
    Trait,
}

impl Wanted {
    fn of(kind: &str) -> Result<Self, TransformError> {
        match kind {
            "Import" => Ok(Self::Anything),
            "Ordinary" => Ok(Self::Type),
            "Trait" => Ok(Self::Trait),
            _ => Err(TransformError::Database(format!(
                "`outside_name` has the unknown kind `{kind}`"
            ))),
        }
    }

    fn keep(self, found: BTreeSet<Item>) -> Result<BTreeSet<Item>, Gap> {
        let fits = |item: &&Item| match self {
            Self::Anything => true,
            Self::Type => ["struct", "enum", "union", "type_alias"].contains(&&*item.table),
            Self::Trait => item.table == "trait",
        };
        let fitting: BTreeSet<_> = found.iter().filter(fits).cloned().collect();
        match (self, fitting.len(), found.first()) {
            (Self::Anything, 1.., _) | (_, 1, _) => Ok(fitting),
            (_, 0, Some(other)) => Err(Gap::OtherKind(other.id)),
            _ => Err(Gap::Ambiguous),
        }
    }
}

/// Why a path leads to no item of another package.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Gap {
    /// `std`, `core` or `alloc`, which are not read, with the full paths that can be meant.
    StandardLibrary(BTreeSet<Vec<String>>),
    /// The package is not in the database, or in another version.
    NotStored(String),
    NoLibrary(String),
    /// No name that others can see.
    NotExported(String),
    /// The module has no such name. It has a glob import from this package, which is not stored.
    MaybeFromGlob(String),
    /// There is no such name. The package has features that were off when it was read, and one may bring it.
    MaybeFromFeature(String),
    /// The module has no such name. It has a macro call that is not expanded.
    MaybeFromMacro(String),
    /// The module has the name for itself, and perhaps so that a glob import does not bring it.
    MaybeHidden(String),
    /// The path goes on inside an item that is not a module, such as `Enum::Variant`.
    InsideItem(Uuid),
    /// The type has no such item of its own that others can see, so it is one of a trait.
    #[cfg(feature = "body_uses")]
    OfTrait(Item),
    OtherKind(Uuid),
    /// Several items fit.
    Ambiguous,
    /// `pub use` lines that lead back to each other.
    Circle(String),
}

impl Gap {
    fn columns(self) -> (&'static str, Option<String>, Option<Uuid>) {
        match self {
            Self::StandardLibrary(_) => ("StandardLibrary", None, None),

            Self::NotStored(package) => ("NotStored", Some(package), None),
            Self::NoLibrary(package) => ("NoLibrary", Some(package), None),
            Self::NotExported(path) => ("NotExported", Some(path), None),
            Self::MaybeFromGlob(package) => ("MaybeFromGlob", Some(package), None),
            Self::MaybeFromFeature(path) => ("MaybeFromFeature", Some(path), None),
            Self::MaybeFromMacro(path) => ("MaybeFromMacro", Some(path), None),
            Self::MaybeHidden(path) => ("MaybeHidden", Some(path), None),
            Self::InsideItem(id) => ("InsideItem", None, Some(id)),
            #[cfg(feature = "body_uses")]
            Self::OfTrait(item) => ("OfTrait", None, Some(item.id)),
            Self::OtherKind(id) => ("OtherKind", None, Some(id)),
            Self::Ambiguous => ("Ambiguous", None, None),
            Self::Circle(path) => ("Circle", Some(path), None),
        }
    }
}

type Found = Result<BTreeSet<Item>, Gap>;

/// Whether nothing can have the name at this path. Then another meaning of the same name is the right one. Only this says so:
/// whoever goes on to another path asks it.
fn is_nowhere(gap: &Gap) -> bool {
    match gap {
        Gap::NotExported(_) | Gap::OtherKind(_) => true,
        // A type gets the name from a trait. A trait has it or not.
        #[cfg(feature = "body_uses")]
        Gap::OfTrait(item) => item.table == "trait",
        Gap::StandardLibrary(_)
        | Gap::NotStored(_)
        | Gap::NoLibrary(_)
        | Gap::MaybeFromGlob(_)
        | Gap::MaybeFromFeature(_)
        | Gap::MaybeFromMacro(_)
        | Gap::MaybeHidden(_)
        | Gap::InsideItem(_)
        | Gap::Ambiguous
        | Gap::Circle(_) => false,
    }
}

/// Whether a path of a name that leads to no item makes the items of another path doubtful.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rival {
    /// It can have the name too. What a glob import of the module brings comes before a package, the prelude and a built-in
    /// type (`Scope::ModuleGlobs` before `Scope::ExternPreludeItems`, `Scope::StdLibPrelude` and `Scope::BuiltinTypes`,
    /// `rustc_resolve/src/ident.rs`), so the items are not certain to be meant.
    Open,
    /// rustc refuses the program if it has the name: the first word of an import, which a glob import and an outer scope both
    /// have, or two glob imports (E0659, `maybe_push_ambiguity` in the same file, `record_use` in `rustc_resolve/src/lib.rs`).
    /// So the items are right, or the program does not compile. Only an import is asked about so strictly.
    Refused,
}

/// `["str", "len"]` in `std::primitive::str::len`, which is meant if no glob import brings in a `str` that has a `len`.
fn in_built_in(path: &[String]) -> Option<&[String]> {
    match path {
        [std, primitive, names @ ..] if std == "std" && primitive == "primitive" => Some(names),
        _ => None,
    }
}

/// The gap that counts when no path leads to an item: the one that names what can still have the name.
fn among(mut gaps: Vec<Gap>) -> Gap {
    // Where it is surely not, it needs no reason, if it can be elsewhere.
    if !gaps.iter().all(is_nowhere) {
        gaps.retain(|gap| !is_nowhere(gap));
    }
    if let [gap] = &gaps[..] {
        return gap.clone();
    }
    // Several glob imports: a package that is not stored may have the name.
    let missing = gaps.iter().find_map(|gap| match gap {
        Gap::NotStored(package) | Gap::MaybeFromGlob(package) => Some(package.clone()),
        _ => None,
    });
    if let Some(missing) = missing {
        return Gap::MaybeFromGlob(missing);
    }
    // rustc does not call a name missing either while a macro there is open. It is of `std` or not there only if no
    // other place can have it.
    let rank = |gap: &Gap| match gap {
        Gap::MaybeFromMacro(_) => 0,
        Gap::MaybeFromFeature(_) => 1,
        Gap::StandardLibrary(_) => 2,
        _ => 3,
    };
    let of_std = gaps.iter().filter_map(|gap| match gap {
        Gap::StandardLibrary(paths) => Some(paths),
        _ => None,
    });
    let of_std: BTreeSet<_> = of_std.flatten().cloned().collect();
    let first = gaps.into_iter().min_by_key(rank);
    match first {
        Some(Gap::StandardLibrary(_)) => Gap::StandardLibrary(of_std),
        first => first.unwrap_or(Gap::Ambiguous),
    }
}

/// Which names a path can end with.
struct Names {
    spaces: Vec<Space>,
    /// Also those inside a type or trait, such as `Lamp::new`.
    #[cfg(feature = "body_uses")]
    with_members: bool,
    /// While glob imports are followed for traits: the names that mean something else further out, and whether that is sure.
    #[cfg(feature = "body_uses")]
    hidden: HashMap<String, bool>,
}

impl Names {
    fn of_items() -> Self {
        Self {
            spaces: vec![Space::Type, Space::Value, Space::Macro],
            #[cfg(feature = "body_uses")]
            with_members: false,
            #[cfg(feature = "body_uses")]
            hidden: HashMap::new(),
        }
    }
}

struct Lookup<'a> {
    db: &'a Db<MemStorage>,
    packages: &'a Packages,
    offers: &'a mut HashMap<Uuid, Offers>,
    names: Names,
    /// The paths that are being followed, each with the crate that has it.
    open: Vec<(Uuid, Vec<String>)>,
}

impl Lookup<'_> {
    /// The type that takes the place of a built-in one: `u16` below `use other::*`. `paths` has both. The built-in type is
    /// meant, which is one of the standard library, if it is certain that no other package has a type there. A module
    /// with the name is none, as in rustc.
    fn in_place_of_built_in(
        &mut self,
        user: Uuid,
        paths: &[Vec<String>],
    ) -> Result<Found, TransformError> {
        let spaces = std::mem::replace(&mut self.names.spaces, vec![Space::Type]);
        let mut possible = Vec::new();
        for path in paths.iter().filter(|path| in_built_in(path).is_none()) {
            let is_there = match self.follow(user, path)? {
                Ok(items) => items.iter().any(|item| item.table != "module"),
                // `std` has only modules with these names.
                Err(Gap::StandardLibrary(_)) => false,
                Err(gap) => !is_nowhere(&gap),
            };
            if is_there {
                possible.push(path.clone());
            }
        }
        let found = match possible.is_empty() {
            true => Err(Gap::StandardLibrary(BTreeSet::new())),
            // rustc refuses two glob imports of one module with a type of that name (E0659). One in a block comes before one of
            // the module, and the paths do not say where each is written.
            false => self.first_of(user, &possible, Rival::Open)?,
        };
        self.names.spaces = spaces;
        Ok(found)
    }

    /// What the first of `paths` that leads somewhere gives. If several do, they have to agree. A path that leads to no item
    /// makes the items doubtful, unless nothing can be there ([`is_nowhere`]) or rustc refuses the program if something can
    /// ([`Rival::Refused`]).
    fn first_of(
        &mut self,
        user: Uuid,
        paths: &[Vec<String>],
        rival: Rival,
    ) -> Result<Found, TransformError> {
        let mut found: Option<BTreeSet<Item>> = None;
        let mut gaps = Vec::new();
        for path in paths {
            match self.follow(user, path)? {
                Ok(items) if found.as_ref().is_some_and(|known| *known != items) => {
                    return Ok(Err(Gap::Ambiguous));
                }
                Ok(items) => found = Some(items),
                Err(gap) => gaps.push(gap),
            }
        }
        if let Some(items) = found {
            // A gap counts also beside the items, unless nothing can be there. Only an import keeps them: rustc refuses it if
            // the other path has the name too.
            gaps.retain(|gap| !is_nowhere(gap));
            if rival == Rival::Refused || gaps.is_empty() {
                return Ok(Ok(items));
            }
            // `StandardLibrary` would make the items certain to be of `std`, which the gap denies.
            return Ok(Err(match among(gaps) {
                Gap::StandardLibrary(_) => Gap::Ambiguous,
                gap => gap,
            }));
        }
        Ok(Err(among(gaps)))
    }

    /// The items at `path`, which is written in the crate `user`.
    fn follow(&mut self, user: Uuid, path: &[String]) -> Result<Found, TransformError> {
        let step = (user, path.to_vec());
        if self.open.contains(&step) {
            return Ok(Err(Gap::Circle(path.join("::"))));
        }
        self.open.push(step);
        let found = self.follow_open(user, path);
        self.open.pop();
        found
    }

    fn follow_open(&mut self, user: Uuid, path: &[String]) -> Result<Found, TransformError> {
        let [name, ..] = path else {
            return Ok(Err(Gap::NotExported(String::new())));
        };
        let package = match self.packages.named(user, name) {
            Ok(package) => package,
            #[cfg(feature = "body_uses")]
            Err(Gap::StandardLibrary(_)) => return Ok(Err(code::in_std(path))),
            #[cfg(not(feature = "body_uses"))]
            Err(Gap::StandardLibrary(_)) => {
                let path = BTreeSet::from([path.to_vec()]);
                return Ok(Err(Gap::StandardLibrary(path)));
            }
            // Its tests and programs name the library of the package like another one.
            Err(gap) => match self.offers_of(user)?.library.as_ref() == Some(name) {
                true => user,
                false => return Ok(Err(gap)),
            },
        };
        self.within(package, path)
    }

    fn offers_of(&mut self, package: Uuid) -> Result<&Offers, TransformError> {
        Ok(match self.offers.entry(package) {
            std::collections::hash_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::hash_map::Entry::Vacant(free) => {
                free.insert(Offers::read(self.db, package)?)
            }
        })
    }

    /// The items at `path`, which starts with a name of `package`.
    fn within(&mut self, package: Uuid, path: &[String]) -> Result<Found, TransformError> {
        let [name, names @ ..] = path else {
            return Ok(Err(Gap::NotExported(String::new())));
        };
        let Some(mut module) = self.offers_of(package)?.root else {
            return Ok(Err(Gap::NoLibrary(name.clone())));
        };
        for (at, name) in names.iter().enumerate() {
            let rest = &names[at + 1..];
            #[cfg(feature = "body_uses")]
            if let ("*", [item]) = (&name[..], rest) {
                return self.in_traits((package, module), item);
            }
            let offers = &self.offers[&package];
            let offered = offers.names.get(&module).and_then(|all| all.get(name));
            let (mut items, mut outside) = (BTreeSet::new(), Vec::new());
            let mut hidden = Vec::new();
            for offer in offered.into_iter().flatten() {
                match offer {
                    Offer::Item { item, space } if self.fits(*space, rest) => {
                        items.insert(item.clone());
                    }
                    Offer::Item { .. } => {}
                    Offer::Outside(path) => outside.push(path.clone()),
                    Offer::Hidden(hides) => hidden.push(hides.clone()),
                }
            }
            if !rest.is_empty()
                && let Some(item) = items.first()
            {
                if item.table != "module" {
                    // `use other::Mode::*` brings in no traits.
                    #[cfg(feature = "body_uses")]
                    if rest[0] == "*" {
                        return Ok(Err(Gap::NotExported(path.join("::"))));
                    }
                    #[cfg(feature = "body_uses")]
                    if let (true, [name]) = (self.names.with_members, rest) {
                        return Ok(self.offers[&package].member(item, name));
                    }
                    return Ok(Err(Gap::InsideItem(item.id)));
                }
                module = item.id;
                continue;
            }
            // `pub use other::name` beside an item of the same name: each has its own namespace. One that is nothing in the
            // namespace that is asked hides the glob imports only in those in which it is something.
            let (mut gaps, mut nowhere) = (Vec::new(), None);
            for outside in outside {
                match self.follow(package, &[&outside[..], rest].concat())? {
                    Ok(found) => items.extend(found),
                    Err(gap) if is_nowhere(&gap) => {
                        nowhere = Some(gap);
                        hidden.push(Hidden::Outside(outside));
                    }
                    Err(gap) => gaps.push(gap),
                }
            }
            if !items.is_empty() {
                return Ok(Ok(items));
            }
            if !gaps.is_empty() {
                return Ok(Err(among(gaps)));
            }
            let found = self.beside_hidden(package, module, &hidden, (name, rest), path)?;
            return Ok(match (found, nowhere) {
                // The path that `pub use` has says more.
                (Err(Gap::NotExported(_)), Some(gap)) => Err(gap),
                (found, _) => found,
            });
        }
        // Only the name of the package was asked, and that is one of a module.
        if !self.fits(Space::Type, &[]) {
            return Ok(Err(Gap::NotExported(name.clone())));
        }
        Ok(Ok(BTreeSet::from([Item {
            id: module,
            table: "module".to_string(),
        }])))
    }

    /// A name that `module` has for others only in the namespaces that `hidden` leaves to its glob imports.
    fn beside_hidden(
        &mut self,
        package: Uuid,
        module: Uuid,
        hidden: &[Hidden],
        (name, rest): (&String, &[String]),
        path: &[String],
    ) -> Result<Found, TransformError> {
        let Some(spaces) = self.not_hidden(package, hidden, rest)? else {
            return Ok(Err(Gap::MaybeHidden(path.join("::"))));
        };
        if spaces.is_empty() {
            return Ok(Err(Gap::NotExported(path.join("::"))));
        }
        if !rest.is_empty() {
            return self.through_globs(package, module, name, rest, path);
        }
        let all = std::mem::replace(&mut self.names.spaces, spaces);
        let found = self.through_globs(package, module, name, rest, path);
        self.names.spaces = all;
        found
    }

    /// The namespaces in which a glob import can bring the name before `rest`. Nothing if that is not known.
    fn not_hidden(
        &mut self,
        package: Uuid,
        hidden: &[Hidden],
        rest: &[String],
    ) -> Result<Option<Vec<Space>>, TransformError> {
        let mut spaces = vec![Space::Type, Space::Value, Space::Macro];
        spaces.retain(|space| self.fits(*space, rest));
        for hides in hidden {
            match hides {
                Hidden::In(hides) => spaces.retain(|space| space != hides),
                Hidden::Outside(path) => {
                    for space in spaces.clone() {
                        let all = std::mem::replace(&mut self.names.spaces, vec![space]);
                        let found = self.follow(package, path);
                        self.names.spaces = all;
                        match found? {
                            Ok(_) => spaces.retain(|other| *other != space),
                            Err(gap) if is_nowhere(&gap) => {}
                            Err(_) => return Ok(None),
                        }
                    }
                }
                Hidden::Unsure => return Ok(None),
            }
        }
        Ok(Some(spaces))
    }

    /// Whether a name in `space` can stand before `rest`.
    fn fits(&self, space: Space, rest: &[String]) -> bool {
        match rest.is_empty() {
            true => self.names.spaces.contains(&space),
            false => space == Space::Type,
        }
    }

    /// A name that `module` of `package` does not list.
    fn through_globs(
        &mut self,
        package: Uuid,
        module: Uuid,
        name: &String,
        rest: &[String],
        path: &[String],
    ) -> Result<Found, TransformError> {
        let more = self.offers[&package].more.get(&module);
        let more = more.cloned().unwrap_or_default();
        let has_macros = more.contains(&None);
        let globs = more.into_iter().flatten();
        let globs = globs.map(|glob| [&glob, std::slice::from_ref(name), rest].concat());
        let globs = globs.collect_vec();
        let (mut of_std, mut nowhere) = (None, None);
        if !globs.is_empty() {
            match self.first_of(package, &globs, Rival::Open)? {
                Err(Gap::NotStored(missing) | Gap::MaybeFromGlob(missing)) => {
                    return Ok(Err(Gap::MaybeFromGlob(missing)));
                }
                Err(Gap::StandardLibrary(paths)) => of_std = Some(paths),
                Err(Gap::NotExported(_)) => {}
                Err(gap) if is_nowhere(&gap) => nowhere = Some(gap),
                // What a macro call made is a name of the module itself, and comes before its glob imports.
                Ok(_) if has_macros => {}
                found => return Ok(found),
            }
        }
        let path = path.join("::");
        Ok(Err(if has_macros {
            Gap::MaybeFromMacro(path)
        } else if self.packages.with_less.contains(&package) {
            Gap::MaybeFromFeature(path)
        } else if let Some(paths) = of_std {
            Gap::StandardLibrary(paths)
        } else {
            nowhere.unwrap_or(Gap::NotExported(path))
        }))
    }
}
