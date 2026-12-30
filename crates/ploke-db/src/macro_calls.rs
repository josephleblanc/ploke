//! What macro calls made, where a macro is used, and what is missing because a call is not expanded.
//!
//! Only calls that stand where an item could are stored. A call in the body of a function is not.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use cozo::{DataValue, UuidWrapper};
use ploke_core::file_hash::FileHash;
use syn_parser::parser::nodes::CallGap;
use syn_parser::resolve::module_tree::PathNormalize as _;
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_usize, to_uuid};
use crate::helpers::{Moment, inside_rules, owner_label};
pub use crate::item_text::IncludedText;
use crate::item_text::{included_texts, two_numbers};
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE};
use crate::neighbors::{ItemAddress, addresses};
use crate::{Database, DbError};

/// A macro call that is written in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSite {
    pub id: Uuid,
    /// The macro as written: `name` or `a::name`.
    pub path: String,
    pub file_path: PathBuf,
    pub file_hash: FileHash,
    pub namespace: Uuid,
    pub bytes: Range<usize>,
    /// It is a name in `#[derive(..)]`, not a call with `!`.
    pub is_derive: bool,
    /// The call that is meant, if it is in a file that this one brings by `include!`.
    pub included: Option<IncludedText>,
}

/// Items that calls made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MadeItems {
    pub items: Vec<ItemAddress>,
    /// `use` lines, which have no address.
    pub imports: usize,
    /// How many more there are, `use` lines among them. One call can make hundreds of items, and an address is what
    /// costs time.
    pub unnamed: usize,
}

impl MadeItems {
    pub fn count(&self) -> usize {
        self.items.len() + self.unnamed
    }
}

/// How many items one answer names.
const NAMED: usize = 100;

/// Where an item comes from that came through a macro call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeBy {
    /// The call in the file. It can have made the call that made the item.
    pub site: CallSite,
    /// Where the item is, or the call that made it, if that is in a file that `site` brings by `include!`.
    pub included: Option<IncludedText>,
    /// The macro whose definition has the rest of the text of the item.
    pub from: UsedMacro,
    pub text: TextOrigin,
    /// What else the call in the file made.
    pub others: MadeItems,
    /// Calls that it made and that are not expanded.
    pub gaps: Vec<Gap>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextOrigin {
    /// The call has the item word for word, so it can be edited there.
    InCall,
    /// Only these bytes of the file are in the item. Everything else of it is in the definition of the macro.
    Pieces(Vec<Range<usize>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedMacro {
    /// As written in the call.
    pub path: String,
    pub is_derive: bool,
    /// Another package that has the definition: `bitflags 2.9.1`.
    pub package: Option<String>,
    /// `None` if that package is not loaded.
    pub definition: Option<ItemAddress>,
}

/// A call that is not expanded. What it makes is missing in the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub path: String,
    /// The call in the file. It is another one if that made this one.
    pub site: CallSite,
    pub cause: CallGap,
    /// The call itself, which `site` can have made.
    call: Uuid,
    pub module_path: Vec<String>,
    /// The modules around it, up to the crate, and the impl or trait that it is in.
    around: BTreeSet<Uuid>,
    /// The type with the `#[derive(..)]`, if it is one. That makes impls only.
    pub derives_on: Option<Uuid>,
}

/// One place in a file where a macro is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroUse {
    pub site: CallSite,
    pub made: MadeItems,
    pub gaps: Vec<Gap>,
}

/// How the items that macro calls make differ from an earlier time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MadeChanges {
    /// They are nowhere in the graph any more.
    pub gone: Vec<ItemAddress>,
    pub new: Vec<ItemAddress>,
    /// They have another text.
    pub changed: Vec<ItemAddress>,
    /// Calls that made items before and are not expanded now.
    pub broken: Vec<Gap>,
}

impl MadeChanges {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// `tree[root, call]`: each `wanted[root]` and the calls that it made.
const TREE_RULES: &str = r#"
tree[root, root] := wanted[root]
tree[root, inner] := tree[root, call], *macro_call{ id: call, inner_ids @ 'NOW' }, inner in inner_ids
"#;

/// Where an item came from. `None` if it did not come through a macro call.
pub fn made_by(db: &Database, item: Uuid) -> Result<Option<MadeBy>, DbError> {
    let now = Moment::now(db);
    let script = r#"
?[call, made_span, path, macro_id, package, written, derives_on] := id = $id,
    *item_of_call{ item_id: id, call_id: call, made_span @ 'NOW' },
    *macro_call{ id: call, path, macro_id, macro_package: package, written, derives_on @ 'NOW' }
"#;
    let params = BTreeMap::from([("id".to_string(), DataValue::Uuid(UuidWrapper(item)))]);
    let rows = now.rows(script, params)?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let call = to_uuid(&row[0])?;
    let text = match &row[1] {
        DataValue::Null => TextOrigin::InCall,
        span => {
            let (start, end) = two_numbers(span)?;
            TextOrigin::Pieces(pieces_in(&row[5], start..end)?)
        }
    };
    let package = row[4].get_str().map(str::to_string);
    let definition = match &row[3] {
        DataValue::Null => None,
        id => definition(now, to_uuid(id)?, package.as_deref())?,
    };
    let from = UsedMacro {
        path: to_string(&row[2])?,
        is_derive: row[6] != DataValue::Null,
        package,
        definition,
    };
    let mut site = sites(now, &[call].into())?.remove(&call);
    let included = match &row[1] {
        DataValue::Null => None,
        span => {
            let (start, end) = two_numbers(span)?;
            included_texts(db, [(item, (call, start..end))].into())?.remove(&item)
        }
    };
    let site = site.take().ok_or_else(|| no_site(call))?;
    let root = BTreeSet::from([site.id]);
    let made = made_items(now, &root)?.remove(&site.id).unwrap_or_default();
    let others = made.into_iter().filter(|other| *other != item).collect();
    let gaps = gaps_of(now, Some(&calls_in(now, &root)?))?;
    Ok(Some(MadeBy {
        site,
        included,
        from,
        text,
        others: show(&Named::find(now, &others)?, &others),
        gaps,
    }))
}

fn no_site(call: Uuid) -> DbError {
    DbError::QueryExecution(format!("no file has the macro call {call}"))
}

/// The bytes of the file that are in these bytes of the made text.
fn pieces_in(written: &DataValue, item: Range<usize>) -> Result<Vec<Range<usize>>, DbError> {
    let mut pieces = Vec::new();
    for piece in written.get_slice().unwrap_or_default() {
        let bytes = piece.get_slice().unwrap_or_default().iter().map(to_usize);
        let bytes = bytes.collect::<Result<Vec<_>, _>>()?;
        let [made_start, made_end, start, end] = bytes[..] else {
            return Err(DbError::Cozo(format!("no piece of a call: {piece:?}")));
        };
        if made_start < item.end && item.start < made_end {
            pieces.push(start..end);
        }
    }
    Ok(pieces)
}

/// The definition, if its package is loaded. The IDs of two versions of a package are the same.
fn definition(
    moment: Moment,
    id: Uuid,
    package: Option<&str>,
) -> Result<Option<ItemAddress>, DbError> {
    if let Some(package) = package {
        let mut crates = stored_crates(moment)?.into_iter();
        if !crates.any(|known| known.label == package) {
            return Ok(None);
        }
    }
    Ok(addresses(moment, &[id].into())?.remove(&id))
}

/// The call in the file that leads to each of these calls.
fn sites(moment: Moment, calls: &BTreeSet<Uuid>) -> Result<BTreeMap<Uuid, CallSite>, DbError> {
    if calls.is_empty() {
        return Ok(BTreeMap::new());
    }
    let script = format!(
        r#"
asked[id] <- $ids
from[id, id] := asked[id]
from[id, outer] := from[id, inner],
    *macro_call{{ id: inner, span, outer_id: outer @ 'NOW' }}, is_null(span), !is_null(outer)
site[id, root, path, span, owner, derives_on] := from[id, root],
    *macro_call{{ id: root, path, span, owner_id: owner, derives_on @ 'NOW' }}, !is_null(span)
wanted[owner] := site[id, root, path, span, owner, derives_on]
{ABOVE_WANTED_RULES}
file_of[owner, file] := wanted[owner], *file_mod{{ owner_id: owner @ 'NOW' }}, file = owner
file_of[owner, file] := above[owner, file], *file_mod{{ owner_id: file @ 'NOW' }}
?[id, root, path, span, file_path, file_hash, namespace, derives_on] := site[id, root, path, span, owner, derives_on],
    file_of[owner, file], *file_mod{{ owner_id: file, file_path, file_hash, namespace @ 'NOW' }}
{COMPUTE_ONCE}
"#
    );
    let mut included = included_calls(moment, calls)?;
    let rows = moment.rows(&script, Database::ids_param(calls))?;
    let rows = rows.iter().map(|row| {
        let (start, end) = two_numbers(&row[3])?;
        let hash = match &row[5] {
            DataValue::Bytes(bytes) => bytes.as_slice().try_into().ok(),
            _ => None,
        };
        let hash = hash.ok_or_else(|| DbError::Cozo(format!("no hash of a file: {:?}", row[5])))?;
        let site = CallSite {
            id: to_uuid(&row[1])?,
            path: to_string(&row[2])?,
            file_path: PathBuf::from(to_string(&row[4])?),
            file_hash: FileHash(hash),
            namespace: to_uuid(&row[6])?,
            bytes: start..end,
            is_derive: row[7] != DataValue::Null,
            included: included.remove(&to_uuid(&row[0])?),
        };
        Ok((to_uuid(&row[0])?, site))
    });
    rows.collect()
}

/// Those of the calls that are in a file that `include!` brings.
fn included_calls(
    moment: Moment,
    calls: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, IncludedText>, DbError> {
    let script = "asked[id] <- $ids\n\
        ?[id, outer_id, outer_span] := asked[id], *macro_call{ id, outer_id, outer_span @ 'NOW' }, !is_null(outer_span)";
    let rows = moment.rows(script, Database::ids_param(calls))?;
    let places = rows.iter().map(|row| {
        let (start, end) = two_numbers(&row[2])?;
        Ok((to_uuid(&row[0])?, (to_uuid(&row[1])?, start..end)))
    });
    included_texts(moment.db(), places.collect::<Result<_, DbError>>()?)
}

fn calls_in(moment: Moment, roots: &BTreeSet<Uuid>) -> Result<BTreeSet<Uuid>, DbError> {
    Ok(trees(moment, roots)?.into_values().flatten().collect())
}

/// Each of these calls with those that it made, and itself.
fn trees(
    moment: Moment,
    roots: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, BTreeSet<Uuid>>, DbError> {
    let script = format!("wanted[id] <- $ids\n{TREE_RULES}\n?[root, call] := tree[root, call]");
    let mut trees = BTreeMap::<_, BTreeSet<_>>::new();
    for row in moment.rows(&script, Database::ids_param(roots))? {
        let calls = trees.entry(to_uuid(&row[0])?).or_default();
        calls.insert(to_uuid(&row[1])?);
    }
    Ok(trees)
}

/// The items that each of these calls made, with those of the calls that it made.
fn made_items(
    moment: Moment,
    roots: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, BTreeSet<Uuid>>, DbError> {
    let script = format!(
        "wanted[id] <- $ids\n{TREE_RULES}\n\
         ?[root, item] := tree[root, call], *macro_call{{ id: call, item_ids @ 'NOW' }}, item in item_ids"
    );
    let mut made = BTreeMap::<_, BTreeSet<_>>::new();
    for row in moment.rows(&script, Database::ids_param(roots))? {
        let items = made.entry(to_uuid(&row[0])?).or_default();
        items.insert(to_uuid(&row[1])?);
    }
    Ok(made)
}

/// The addresses of the first [`NAMED`] of some items.
struct Named {
    asked: BTreeSet<Uuid>,
    known: BTreeMap<Uuid, ItemAddress>,
}

impl Named {
    fn find(moment: Moment, ids: &BTreeSet<Uuid>) -> Result<Self, DbError> {
        let asked: BTreeSet<_> = ids.iter().copied().take(NAMED).collect();
        let known = addresses(moment, &asked)?;
        Ok(Self { asked, known })
    }
}

fn show(named: &Named, ids: &BTreeSet<Uuid>) -> MadeItems {
    let items = ids.iter().filter_map(|id| named.known.get(id));
    let mut items: Vec<_> = items.cloned().collect();
    items.sort();
    let asked = ids.intersection(&named.asked).count();
    MadeItems {
        imports: asked - items.len(),
        unnamed: ids.len() - asked,
        items,
    }
}

/// Every call of the loaded packages that is not expanded.
pub fn gaps(db: &Database) -> Result<Vec<Gap>, DbError> {
    gaps_of(Moment::now(db), None)
}

/// The calls inside an item that are not expanded: for a module with the modules in it, for a type with its impls. A
/// module can be given as its `mod` line or as the file that this leads to.
pub fn gaps_in(db: &Database, item: Uuid) -> Result<Vec<Gap>, DbError> {
    let mut gaps = gaps(db)?;
    if gaps.is_empty() {
        return Ok(gaps);
    }
    let inside = with_impls(Moment::now(db), &[item].into())?;
    gaps.retain(|gap| !gap.around.is_disjoint(&inside) || gap.derives_on == Some(item));
    Ok(gaps)
}

/// These items, without the modules, and the impls of the types among them. They can be compared with
/// [`Gap::is_in`].
pub fn without_modules(db: &Database, items: &BTreeSet<Uuid>) -> Result<BTreeSet<Uuid>, DbError> {
    let now = Moment::now(db);
    let mut inside = with_impls(now, items)?;
    let script = "wanted[id] <- $ids\n?[id] := wanted[id], *module{ id @ 'NOW' }";
    for row in now.rows(script, Database::ids_param(items))? {
        inside.remove(&to_uuid(&row[0])?);
    }
    Ok(inside)
}

fn with_impls(moment: Moment, items: &BTreeSet<Uuid>) -> Result<BTreeSet<Uuid>, DbError> {
    let script = "wanted[item] <- $ids\n\
        ?[id] := wanted[item], *type_user{ target_id: item, role: 'ImplSelf', owner_id: id, depth: 0 @ 'NOW' }";
    let mut inside = items.clone();
    for row in moment.rows(script, Database::ids_param(items))? {
        inside.insert(to_uuid(&row[0])?);
    }
    Ok(inside)
}

impl Gap {
    /// Whether it is in one of these items, at any depth.
    pub fn is_in(&self, items: &BTreeSet<Uuid>) -> bool {
        !self.around.is_disjoint(items)
    }
}

/// A module, trait or impl that came through a macro call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeContainer {
    pub site: CallSite,
    /// Its bytes in the file of the call, if that has it word for word.
    pub bytes: Option<Range<usize>>,
}

/// What names a [`MadeContainer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerName<'a> {
    /// By its own path.
    Module,
    Trait(&'a str),
    /// An impl without a trait, by the name of its type.
    Impl(&'a str),
}

/// The containers that came through macro calls in a file. `path`: the module that has them, or for a module its own.
pub fn made_containers(
    db: &Database,
    file: &Path,
    path: &[String],
    name: ContainerName,
) -> Result<Vec<MadeContainer>, DbError> {
    let now = Moment::now(db);
    let (item, own_name) = match name {
        ContainerName::Module => {
            let path = serde_json::json!(path);
            let item = format!("*module{{ id, path, span @ 'NOW' }}, path == {path}");
            (item, None)
        }
        ContainerName::Trait(name) => {
            let name = serde_json::json!(name);
            let item = format!("*trait{{ id, name, span @ 'NOW' }}, name == {name}");
            (item, None)
        }
        ContainerName::Impl(name) => {
            let item = "*impl{ id, trait_type, span @ 'NOW' }, is_null(trait_type)".to_string();
            (item, Some(name))
        }
    };
    let script = format!(
        "{}\n?[id, span, call] := inside[id, _], {item}, *item_of_call{{ item_id: id, call_id: call @ 'NOW' }}\n{COMPUTE_ONCE}",
        inside_rules(Some(file), path)
    );
    let mut found = Vec::new();
    for row in now.rows(&script, BTreeMap::new())? {
        if let Some(name) = own_name
            && owner_label(now, to_uuid(&row[0])?)? != name
        {
            continue;
        }
        let call = to_uuid(&row[2])?;
        let site = sites(now, &[call].into())?.remove(&call);
        let bytes = match &row[1] {
            DataValue::Null => None,
            span => {
                let (start, end) = two_numbers(span)?;
                Some(start..end)
            }
        };
        found.push(MadeContainer {
            site: site.ok_or_else(|| no_site(call))?,
            bytes,
        });
    }
    Ok(found)
}

/// The calls that are not expanded and could make what is asked for at this path, in the package that has `file`.
/// These are the calls right in the module, or if there is no such module, in the last one on the path that there is.
pub fn gaps_at(db: &Database, file: &Path, path: &[String]) -> Result<Vec<Gap>, DbError> {
    let now = Moment::now(db);
    let crates = stored_crates(now)?;
    let owner = crates.iter().filter(|known| file.starts_with(&known.root));
    let Some(owner) = owner.max_by_key(|known| known.root.components().count()) else {
        return Ok(Vec::new());
    };
    let mut gaps = gaps(db)?;
    gaps.retain(|gap| gap.site.namespace == owner.namespace && path.starts_with(&gap.module_path));
    if gaps.is_empty() {
        return Ok(gaps);
    }
    let script = "?[id] := namespace = $namespace, *module_at{ namespace, path: $path, module_id: id @ 'NOW' }";
    let mut last = path.len();
    while last > 1 {
        let names = path[..last].iter().map(|name| name.as_str().into());
        let params = BTreeMap::from([
            ("path".to_string(), DataValue::List(names.collect())),
            ("namespace".to_string(), uuid_value(owner.namespace)),
        ]);
        if !now.rows(script, params)?.is_empty() {
            break;
        }
        last -= 1;
    }
    // A derive makes no item of a module, and it can make a method of a type, which is on the path like a module
    let is_in_type = path.len() > last;
    gaps.retain(|gap| gap.module_path.len() == last && (is_in_type || gap.derives_on.is_none()));
    Ok(gaps)
}

fn uuid_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

/// All gaps, or those of `calls`. It starts from the gaps, which are few, and goes up to the modules around.
fn gaps_of(moment: Moment, calls: Option<&BTreeSet<Uuid>>) -> Result<Vec<Gap>, DbError> {
    let (asked, params) = match calls {
        Some(calls) => (
            "asked[id] <- $ids\ngap[id] := asked[id], *macro_gap{ call_id: id @ 'NOW' }",
            Database::ids_param(calls),
        ),
        None => (
            "gap[id] := *macro_gap{ call_id: id @ 'NOW' }",
            BTreeMap::new(),
        ),
    };
    let script = format!(
        r#"
{asked}
owner_of[id, owner] := gap[id], *macro_call{{ id, owner_id: owner @ 'NOW' }}
wanted[owner] := owner_of[id, owner]
{ABOVE_WANTED_RULES}
# From a file to the `mod` lines that lead to it, and on
climbed[line] := climbed[file], *file_mod{{ owner_id: file, declared_by @ 'NOW' }}, line in declared_by
around[id, owner] := owner_of[id, owner]
around[id, outer] := around[id, inner], outer_of[inner, outer]
around[id, line] := around[id, file], *file_mod{{ owner_id: file, declared_by @ 'NOW' }}, line in declared_by
is_module[id] := climbed[id], *module{{ id @ 'NOW' }}
module_of[id, module] := owner_of[id, module], is_module[module]
module_of[id, module] := owner_of[id, owner], not is_module[owner], outer_of[owner, module]
all_around[id, collect(outer)] := around[id, outer]
?[id, name, cause, package, detail, path, outer, derives_on] := gap[id], *macro_call{{ id, path: name, derives_on @ 'NOW' }},
    *macro_gap{{ call_id: id, cause, package, detail @ 'NOW' }},
    module_of[id, module], *module{{ id: module, path @ 'NOW' }}, all_around[id, outer]
{COMPUTE_ONCE}
"#
    );
    let rows = moment.rows(&script, params)?;
    let ids = rows.iter().map(|row| to_uuid(&row[0]));
    let sites = sites(moment, &ids.collect::<Result<_, _>>()?)?;
    let mut gaps = Vec::new();
    for row in &rows {
        let id = to_uuid(&row[0])?;
        let cause = to_string(&row[2])?;
        let cause = CallGap::from_parts(&cause, row[3].get_str(), row[4].get_str());
        let around = row[6].get_slice().unwrap_or_default().iter().map(to_uuid);
        gaps.push(Gap {
            call: id,
            path: to_string(&row[1])?,
            site: sites.get(&id).cloned().ok_or_else(|| no_site(id))?,
            cause: cause.ok_or_else(|| DbError::Cozo(format!("no gap: {row:?}")))?,
            module_path: to_string_list(&row[5])?,
            around: around.collect::<Result<_, _>>()?,
            derives_on: match &row[7] {
                DataValue::Null => None,
                id => Some(to_uuid(id)?),
            },
        });
    }
    gaps.sort_by(|a, b| place_of(&a.site).cmp(&place_of(&b.site)));
    Ok(gaps)
}

fn place_of(site: &CallSite) -> (&Path, usize) {
    (&site.file_path, site.bytes.start)
}

struct StoredCrate {
    namespace: Uuid,
    /// `lamps 0.1.0`, as in `macro_gap`
    label: String,
    root: PathBuf,
}

fn stored_crates(moment: Moment) -> Result<Vec<StoredCrate>, DbError> {
    let script = "?[namespace, root_path, name, version] := *crate_context{ namespace, root_path, name, version @ 'NOW' }";
    let rows = moment.rows(script, BTreeMap::new())?;
    let rows = rows.iter().map(|row| {
        Ok(StoredCrate {
            namespace: to_uuid(&row[0])?,
            label: format!("{} {}", to_string(&row[2])?, to_string(&row[3])?),
            root: Path::new(&to_string(&row[1])?).normalize(),
        })
    });
    rows.collect()
}

/// A row of `used_macro`.
struct UseRow {
    user: Uuid,
    macro_id: Uuid,
    hash: Uuid,
    /// The stored crate that has the macro.
    owner: Uuid,
}

/// Where the macro is used, in all loaded packages.
pub fn uses_of(db: &Database, macro_id: Uuid) -> Result<Vec<MacroUse>, DbError> {
    let now = Moment::now(db);
    let script = r#"
?[root, calls] := *crate_context{ namespace @ 'NOW' },
    *used_macro{ namespace, macro_id: $id, package_root: root, call_ids: calls @ 'NOW' }
"#;
    let params = BTreeMap::from([("id".to_string(), uuid_value(macro_id))]);
    let rows = now.rows(script, params)?;
    // Another version of the package has the same IDs, and is in another folder
    let roots = stored_crates(now)?;
    let is_stored = |root: &str| {
        let root = Path::new(root).normalize();
        roots.iter().any(|known| known.root == root)
    };
    let mut calls = BTreeSet::new();
    for row in &rows {
        if is_stored(&to_string(&row[0])?) {
            for id in row[1].get_slice().unwrap_or_default() {
                calls.insert(to_uuid(id)?);
            }
        }
    }
    let sites = sites(now, &calls)?;
    let made = made_items(now, &calls)?;
    let known = Named::find(now, &made.values().flatten().copied().collect())?;
    let mut uses = BTreeMap::<Uuid, (CallSite, BTreeSet<Uuid>, BTreeSet<Uuid>)>::new();
    for call in calls {
        let site = sites.get(&call).cloned().ok_or_else(|| no_site(call))?;
        let entry = uses.entry(site.id);
        let (_, items, calls) = entry.or_insert_with(|| (site, BTreeSet::new(), BTreeSet::new()));
        items.extend(made.get(&call).into_iter().flatten());
        calls.insert(call);
    }
    // Of all calls at once: a macro can have a hundred of them
    let inside = trees(
        now,
        &uses
            .values()
            .flat_map(|(_, _, calls)| calls)
            .copied()
            .collect(),
    )?;
    let gaps = gaps_of(now, Some(&inside.values().flatten().copied().collect()))?;
    let mut shown = Vec::new();
    for (site, items, calls) in uses.into_values() {
        let inside: BTreeSet<_> = calls
            .iter()
            .filter_map(|call| inside.get(call))
            .flatten()
            .collect();
        shown.push(MacroUse {
            site,
            made: show(&known, &items),
            gaps: gaps
                .iter()
                .filter(|gap| inside.contains(&gap.call))
                .cloned()
                .collect(),
        });
    }
    shown.sort_by(|a, b| place_of(&a.site).cmp(&place_of(&b.site)));
    Ok(shown)
}

/// What the loaded packages know of each other's macros.
struct SharedMacros {
    crates: Vec<StoredCrate>,
    /// Only uses from another package.
    used: Vec<UseRow>,
    /// The hash of each used macro as it is stored now.
    current: BTreeMap<Uuid, Uuid>,
}

impl SharedMacros {
    fn read(now: Moment) -> Result<Self, DbError> {
        let crates = stored_crates(now)?;
        let owner_at = |root: &str| {
            let root = Path::new(root).normalize();
            let owner = crates.iter().find(|known| known.root == root);
            owner.map(|known| known.namespace)
        };
        let script = r#"
?[user, macro_id, root, hash] := *crate_context{ namespace: user @ 'NOW' },
    *used_macro{ namespace: user, macro_id, package_root: root, macro_hash: hash @ 'NOW' }
"#;
        let mut used = Vec::new();
        for row in now.rows(script, BTreeMap::new())? {
            let user = to_uuid(&row[0])?;
            let owner = owner_at(&to_string(&row[2])?);
            if let Some(owner) = owner.filter(|owner| *owner != user) {
                used.push(UseRow {
                    user,
                    macro_id: to_uuid(&row[1])?,
                    hash: to_uuid(&row[3])?,
                    owner,
                });
            }
        }
        let script = r#"
wanted[id] <- $ids
?[id, hash] := wanted[id], *macro{ id, tracking_hash: hash @ 'NOW' }
"#;
        let ids = used.iter().map(|row| row.macro_id).collect();
        let mut current = BTreeMap::new();
        for row in now.rows(script, Database::ids_param(&ids))? {
            current.insert(to_uuid(&row[0])?, to_uuid(&row[1])?);
        }
        Ok(Self {
            crates,
            used,
            current,
        })
    }

    fn roots(self, users: &BTreeSet<Uuid>) -> Vec<PathBuf> {
        let crates = self.crates.into_iter();
        let found = crates.filter(|known| users.contains(&known.namespace));
        found.map(|known| known.root).collect()
    }
}

/// The folders of the loaded packages that used a macro of another loaded one which is different now. Their own files
/// can be unchanged, and still what their calls make is not.
///
/// A macro that is not stored does not count: with other features the package can have it. See [`users_to_read_again`].
pub fn outdated_users(db: &Database) -> Result<Vec<PathBuf>, DbError> {
    let shared = SharedMacros::read(Moment::now(db))?;
    let is_other = |row: &&UseRow| {
        let hash = shared.current.get(&row.macro_id);
        hash.is_some_and(|hash| *hash != row.hash)
    };
    let users = shared.used.iter().filter(is_other).map(|row| row.user);
    let users = users.collect();
    Ok(shared.roots(&users))
}

/// Whether a file with a macro that this crate used is different now, for packages that are not loaded. Reads the files.
pub(crate) fn uses_changed_file(db: &Database, namespace: Uuid) -> Result<bool, DbError> {
    let now = Moment::now(db);
    let script = r#"
?[file, hash, root] := *used_macro{ namespace: $id, package_root: root, file_path: file, file_hash: hash @ 'NOW' }
"#;
    let params = BTreeMap::from([("id".to_string(), uuid_value(namespace))]);
    let crates = stored_crates(now)?;
    for row in now.rows(script, params)? {
        let root = Path::new(&to_string(&row[2])?).normalize();
        if crates.iter().any(|known| known.root == root) {
            continue;
        }
        let bytes = std::fs::read(to_string(&row[0])?).ok();
        let hash = bytes.map(|bytes| DataValue::Bytes(FileHash::from_bytes(&bytes).0.to_vec()));
        if hash.as_ref() != Some(&row[1]) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// After a change of the packages in the folders `changed`: those of [`outdated_users`], and the ones whose calls used
/// a macro that is gone from there, or missed one that is there now.
///
/// Reading a package again need not take it off this list, so do that once for each change.
pub fn users_to_read_again(db: &Database, changed: &[PathBuf]) -> Result<Vec<PathBuf>, DbError> {
    let now = Moment::now(db);
    let shared = SharedMacros::read(now)?;
    let changed: BTreeSet<_> = changed.iter().map(|root| root.normalize()).collect();
    let owners = shared.crates.iter();
    let owners: Vec<_> = owners
        .filter(|known| changed.contains(&known.root))
        .collect();
    let is_owner = |id: Uuid| owners.iter().any(|known| known.namespace == id);
    let mut users = BTreeSet::new();
    for row in &shared.used {
        let is_affected = match shared.current.get(&row.macro_id) {
            Some(hash) => *hash != row.hash,
            None => is_owner(row.owner),
        };
        if is_affected {
            users.insert(row.user);
        }
    }
    let gaps = match owners.is_empty() {
        true => Vec::new(),
        false => gaps_of(now, None)?,
    };
    for gap in gaps {
        let (CallGap::NotInPackage(package) | CallGap::Unreadable { package, .. }) = &gap.cause
        else {
            continue;
        };
        let user = gap.site.namespace;
        let owner = owners.iter().find(|known| {
            // Without the version if not even the manifest could be read
            known.label == *package || known.label.split(' ').next() == Some(package)
        });
        let Some(owner) = owner.filter(|owner| owner.namespace != user) else {
            continue;
        };
        let name = gap.path.rsplit("::").next().unwrap_or(&gap.path);
        let script = r#"
?[id] := *crate_ids{ namespace: $namespace, relation: 'macro', ids }, id in ids,
    *macro{ id, name, vis_kind @ 'NOW' }, name == $name, vis_kind == 'public'
"#;
        let params = BTreeMap::from([
            ("namespace".to_string(), uuid_value(owner.namespace)),
            ("name".to_string(), name.trim_start_matches("r#").into()),
        ]);
        if !now.rows(script, params)?.is_empty() {
            users.insert(user);
        }
    }
    Ok(shared.roots(&users))
}

/// What macro calls make now and did not at `time`, in microseconds since 1970, and the other way round.
pub fn made_changes(db: &Database, time: i64) -> Result<MadeChanges, DbError> {
    let (now, then) = (Moment::now(db), Moment::at(db, time));
    let calls = calls_written_after(now, time)?;
    if calls.is_empty() {
        return Ok(MadeChanges::default());
    }
    let mut items = BTreeSet::new();
    for moment in [then, now] {
        let script = "wanted[id] <- $ids\n?[item] := wanted[id], *macro_call{ id, item_ids @ 'NOW' }, item in item_ids";
        for row in moment.rows(script, Database::ids_param(&calls))? {
            items.insert(to_uuid(&row[0])?);
        }
    }
    let (before, after) = (hashes(then, &items)?, hashes(now, &items)?);
    let only_in = |here: &BTreeMap<Uuid, DataValue>, there: &BTreeMap<Uuid, DataValue>| {
        let ids = here.keys().filter(|id| !there.contains_key(id));
        ids.copied().collect::<BTreeSet<_>>()
    };
    let changed = after.iter().filter(|(id, hash)| {
        let old = before.get(id);
        old.is_some_and(|old| old != *hash)
    });
    let changed = changed.map(|(id, _)| *id).collect();
    let sorted = |moment, ids: &BTreeSet<Uuid>| {
        let mut items: Vec<_> = addresses(moment, ids)?.into_values().collect();
        items.sort();
        Ok::<_, DbError>(items)
    };
    let script = "wanted[id] <- $ids\n?[id] := wanted[id], *macro_call{ id, outcome @ 'NOW' }, outcome != 'Gap'";
    let expanded = then.rows(script, Database::ids_param(&calls))?;
    let expanded = expanded.iter().map(|row| to_uuid(&row[0]));
    Ok(MadeChanges {
        gone: sorted(then, &only_in(&before, &after))?,
        new: sorted(now, &only_in(&after, &before))?,
        changed: sorted(now, &changed)?,
        broken: gaps_of(now, Some(&expanded.collect::<Result<_, _>>()?))?,
    })
}

/// The calls whose row was written or removed after `time`.
/// Without derives: what they make changes with each edit of their type.
fn calls_written_after(moment: Moment, time: i64) -> Result<BTreeSet<Uuid>, DbError> {
    let mut calls = BTreeSet::new();
    for row in moment.rows(
        "?[id, at] := *macro_call{ id, at, derives_on }, is_null(derives_on)",
        BTreeMap::new(),
    )? {
        let DataValue::Validity(at) = &row[1] else {
            return Err(DbError::Cozo(format!("no time: {:?}", row[1])));
        };
        if at.timestamp.0.0 > time {
            calls.insert(to_uuid(&row[0])?);
        }
    }
    Ok(calls)
}

/// The `tracking_hash` of each of these items that was there. An impl has none; its items have.
fn hashes(moment: Moment, items: &BTreeSet<Uuid>) -> Result<BTreeMap<Uuid, DataValue>, DbError> {
    let mut script =
        "wanted[id] <- $ids\n?[id, hash] := wanted[id], *impl{ id @ 'NOW' }, hash = null\n"
            .to_string();
    for kind in crate::NodeType::primary_and_assoc_nodes() {
        let table = kind.relation_str();
        script +=
            &format!("?[id, hash] := wanted[id], *{table}{{ id, tracking_hash: hash @ 'NOW' }}\n");
    }
    let rows = moment.rows(&script, Database::ids_param(items))?;
    rows.iter()
        .map(|row| Ok((to_uuid(&row[0])?, row[1].clone())))
        .collect()
}
