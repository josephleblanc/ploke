//! What macro calls made, where a macro is used, and what is missing because a call is not expanded.
//!
//! Only calls that stand where an item could are stored. A call in the body of a function is not.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use cozo::{DataValue, UuidWrapper};
use ploke_core::{file_hash::FileHash, shown_call};
use ploke_transform::schema::impls::{IMPLS_OF_TYPES, SAME_PACKAGE};
use syn_parser::parser::nodes::{AttributeState, CallGap};
use syn_parser::resolve::module_tree::PathNormalize as _;
use uuid::Uuid;

use crate::database::{to_string, to_string_list, to_usize, to_uuid};
use crate::helpers::{Moment, inside_rules, module_rules, owner_label, spellings};
pub use crate::item_text::IncludedText;
use crate::item_text::{bytes_of, included_texts, list_of, two_numbers};
use crate::multi_embedding::db_ext::{ABOVE_WANTED_RULES, COMPUTE_ONCE, outer_rules};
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
    pub place: Place,
    /// The call that is meant, if it is in a file that this one brings by `include!`.
    pub included: Option<IncludedText>,
}

/// What a call stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// `name!` where items stand.
    Items,
    /// `name!` for a type. No item is missing because of it: the type of one is not known.
    Type,
    /// A name in `#[derive(..)]`. It makes impls only.
    Derive,
    /// `#[name]`. The item that has it is in the graph as it is written.
    Attribute,
}

impl Place {
    pub(crate) fn read(value: &DataValue) -> Result<Self, DbError> {
        match value.get_str() {
            Some("Items") => Ok(Self::Items),
            Some("Type") => Ok(Self::Type),
            Some("Derive") => Ok(Self::Derive),
            Some("Attribute") => Ok(Self::Attribute),
            _ => Err(DbError::Cozo(format!("no place of a call: {value:?}"))),
        }
    }

    /// The call as a reader knows it: `lamps!`, `#[derive(Clone)]` or `#[tokio::main]`.
    pub fn shown(self, path: &str) -> String {
        match self {
            Self::Attribute => format!("#[{path}]"),
            Self::Items | Self::Type | Self::Derive => shown_call(path, self == Self::Derive),
        }
    }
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
const NAMED: usize = 40;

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
    /// The same for what is at the items it made, and hides none of them: count it with [`ItemGaps::of`].
    pub on_items: Vec<Gap>,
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
    /// It is a name in `#[derive(..)]`.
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
    pub call: Uuid,
    pub place: Place,
    /// The item that has the derive or attribute, if it is one and the item is in the graph. All of it that is
    /// written is there. What is missing are impls, methods and what else belongs to it.
    pub on: Option<Uuid>,
}

impl Gap {
    /// Whether an item with a name, other than a method of a type, is likely to be missing because of it. An attribute
    /// can make one, but too many do not, such as `#[tokio::test]`.
    pub fn hides_items(&self) -> bool {
        match self.place {
            Place::Items => true,
            // The item itself is not in the graph, such as an `extern` block
            Place::Attribute => self.on.is_none(),
            Place::Type | Place::Derive => false,
        }
    }
}

/// One place in a file where a macro is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroUse {
    pub site: CallSite,
    pub made: MadeItems,
    pub gaps: Vec<Gap>,
    /// As in [`MadeBy`].
    pub on_items: Vec<Gap>,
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
?[call, made_span, path, macro_id, package, written, place] := id = $id,
    *item_of_call{ item_id: id, call_id: call, made_span @ 'NOW' },
    *macro_call{ id: call, path, macro_id, macro_package: package, written, place @ 'NOW' }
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
        is_derive: Place::read(&row[6])? == Place::Derive,
        package,
        definition,
    };
    let site = sites(now, &[call].into())?.remove(&call);
    let included = match bytes_of(&row[1])? {
        None => None,
        bytes => included_texts(db, [(item, (call, bytes))].into())?.remove(&item),
    };
    let site = site.ok_or_else(|| no_site(call))?;
    let root = BTreeSet::from([site.id]);
    let made = made_items(now, &root)?.remove(&site.id).unwrap_or_default();
    let others = made.into_iter().filter(|other| *other != item).collect();
    let gaps = gaps_of(now, &calls_in(now, &root)?)?;
    let (gaps, on_items) = gaps.into_iter().partition(Gap::hides_items);
    Ok(Some(MadeBy {
        site,
        included,
        from,
        text,
        others: show(&Named::find(now, &others)?, &others),
        gaps,
        on_items,
    }))
}

fn no_site(call: Uuid) -> DbError {
    DbError::QueryExecution(format!("no file has the macro call {call}"))
}

/// The bytes of the file that are in these bytes of the made text.
fn pieces_in(written: &DataValue, item: Range<usize>) -> Result<Vec<Range<usize>>, DbError> {
    let mut pieces = Vec::new();
    for piece in list_of(written)? {
        let bytes = list_of(piece)?.iter().map(to_usize);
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
site[id, root, path, span, owner, place] := from[id, root],
    *macro_call{{ id: root, path, span, owner_id: owner, place @ 'NOW' }}, !is_null(span)
wanted[owner] := site[id, root, path, span, owner, place]
{ABOVE_WANTED_RULES}
file_of[owner, file] := wanted[owner], *file_mod{{ owner_id: owner @ 'NOW' }}, file = owner
file_of[owner, file] := above[owner, file], *file_mod{{ owner_id: file @ 'NOW' }}
?[id, root, path, span, file_path, file_hash, namespace, place] := site[id, root, path, span, owner, place],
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
            place: Place::read(&row[7])?,
            included: included.remove(&to_uuid(&row[0])?),
        };
        Ok((to_uuid(&row[0])?, site))
    });
    rows.collect()
}

/// Those of the calls that are in a file that `include!` brings. A call that stands in the file of a module is not.
fn included_calls(
    moment: Moment,
    calls: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, IncludedText>, DbError> {
    let script = "asked[id] <- $ids\n\
        ?[id, outer_id, outer_span] := asked[id], *macro_call{ id, outer_id, outer_span @ 'NOW' }, !is_null(outer_id)";
    let rows = moment.rows(script, Database::ids_param(calls))?;
    let places = rows
        .iter()
        .map(|row| Ok((to_uuid(&row[0])?, (to_uuid(&row[1])?, bytes_of(&row[2])?))));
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

/// The addresses of [`NAMED`] of some items. Structs, functions and the like come first: what an impl has follows from its
/// type.
struct Named {
    asked: BTreeSet<Uuid>,
    known: BTreeMap<Uuid, ItemAddress>,
}

/// Impls, what is in an impl or trait, and `use` lines.
const OF_IMPLS: &str = r#"
wanted[id] <- $ids
?[id] := wanted[id], *impl{ id @ 'NOW' }
?[id] := wanted[id], *method{ id @ 'NOW' }
?[id] := wanted[id], *assoc_const{ id @ 'NOW' }
?[id] := wanted[id], *assoc_type{ id @ 'NOW' }
?[id] := wanted[id], *import{ id @ 'NOW' }
"#;

impl Named {
    fn find(moment: Moment, ids: &BTreeSet<Uuid>) -> Result<Self, DbError> {
        let asked = match ids.len() <= NAMED {
            true => ids.clone(),
            false => {
                let of_impls = moment.rows(OF_IMPLS, Database::ids_param(ids))?;
                let of_impls = of_impls.iter().map(|row| to_uuid(&row[0]));
                let of_impls = of_impls.collect::<Result<BTreeSet<_>, _>>()?;
                let others = ids.difference(&of_impls);
                others.chain(&of_impls).copied().take(NAMED).collect()
            }
        };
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

/// Every call and derive of the loaded packages that is not expanded. These can be thousands: use this only if all
/// of them are needed.
pub fn gaps(db: &Database) -> Result<Vec<Gap>, DbError> {
    gaps_where(
        Moment::now(db),
        ALL_GAPS,
        "?[id] := of_call[id, _, _, _, _]",
        BTreeMap::new(),
    )
}

/// Those of [`gaps`] that hide items ([`Gap::hides_items`]). Derives make impls only, and most packages have many that
/// are procedural macros.
pub fn call_gaps(db: &Database) -> Result<Vec<Gap>, DbError> {
    let rules = "?[id] := no_derive[id, _, kind], kind == 'Items'";
    gaps_where(Moment::now(db), ALL_GAPS, rules, BTreeMap::new())
}

/// How often a macro is not expanded for one reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GapCount {
    pub cause: CallGap,
    pub path: String,
    pub place: Place,
    pub count: usize,
}

/// All gaps, by what is missing because of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GapCounts {
    /// Those with [`Gap::hides_items`].
    pub calls: Vec<GapCount>,
    pub types: Vec<GapCount>,
    pub derives: Vec<GapCount>,
    /// On an item that is in the graph as it is written.
    pub attributes: Vec<GapCount>,
}

pub fn gap_counts(db: &Database) -> Result<GapCounts, DbError> {
    let script = format!(
        r#"
?[kind, cause, package, detail, path, place, count(id)] := *macro_gap{{ call_id: id, cause, package, detail @ 'NOW' }},
    *macro_call{{ id, path, on_id: on, place @ 'NOW' }}, kind = {KIND}
"#
    );
    let mut counts = GapCounts::default();
    for row in Moment::now(db).rows(&script, BTreeMap::new())? {
        let list = match row[0].get_str() {
            Some("Items") => &mut counts.calls,
            Some("Type") => &mut counts.types,
            Some("Derive") => &mut counts.derives,
            Some("Attribute") => &mut counts.attributes,
            _ => return Err(DbError::Cozo(format!("no kind of a call: {row:?}"))),
        };
        list.push(GapCount {
            cause: cause_of(&row[1..4])?,
            path: to_string(&row[4])?,
            place: Place::read(&row[5])?,
            count: to_usize(&row[6])?,
        });
    }
    Ok(counts)
}

/// What a gap hides, in a query: its `place`, but `Items` for an attribute whose item is not in the graph. See
/// [`Gap::hides_items`].
const KIND: &str = "if(place == 'Attribute' && is_null(on), 'Items', place)";

/// From the columns `cause`, `package` and `detail`.
fn cause_of(columns: &[DataValue]) -> Result<CallGap, DbError> {
    let [cause, package, detail] = columns else {
        unreachable!("a cause has three columns")
    };
    let found = CallGap::from_parts(&to_string(cause)?, package.get_str(), detail.get_str());
    found.ok_or_else(|| DbError::Cozo(format!("no gap: {columns:?}")))
}

/// Which calls [`pick_gaps`] reads: all that are not expanded.
const ALL_GAPS: &str = "*macro_gap{ call_id: id, cause, package, detail @ 'NOW' }";

/// Only those with a `near[item]` as their owner or as the item that they are on. The rules have to define it, and what they
/// say of a call must not depend on the others.
const NEAR_GAPS: &str = "near[item], *gap_at{ item_id: item, call_id: id @ 'NOW' },
    *macro_gap{ call_id: id, cause, package, detail @ 'NOW' }";

/// For a module: `under[id]`: what is in an `asked[item]`, or in an impl of one that is a type, with itself. Needs [`IMPLS_OF_TYPES`]. Of all items, only those above a
/// `wanted[id]` are looked at: the calls that are not expanded are fewer than the items of a package.
/// `picked[id, kind]`: the calls there, without derives. These are most of the gaps, and make nothing in an item.
const INSIDE_RULES: &str = concat!(
    r#"
wanted[owner] := no_derive[_, owner, _]
climbed[id] := wanted[id]
climbed[outer] := outer_of[_, outer]
# From a file to the `mod` lines that lead to it, and on
climbed[line] := line_of[_, line]
line_of[file, line] := climbed[file], *file_mod{ owner_id: file, declared_by @ 'NOW' }, line in declared_by
"#,
    outer_rules!("outer_of", "climbed"),
    r#"
down[outer, id] := outer_of[id, outer]
down[line, file] := line_of[file, line]
under[id] := asked[id]
typed[item] := asked[item]
under[id] := impl_of[_, id]
under[id] := under[outer], down[outer, id]
picked[id, kind] := no_derive[id, owner, kind], under[owner]
"#
);

/// The same as [`INSIDE_RULES`] for items that are no modules, and `near` for [`NEAR_GAPS`]. It goes down, since there is
/// little in them. Needs [`UP_RULES`] too.
const INSIDE_ITEM_RULES: &str = r#"
under[id] := asked[id]
typed[item] := asked[item]
under[id] := impl_of[_, id]
under[id] := under[outer], *syntax_edge{ source_id: outer, target_id: id, relation_kind @ 'NOW' },
    relation_kind in ["ImplAssociatedItem", "TraitAssociatedItem"]
picked[id, kind] := no_derive[id, owner, kind], under[owner]
near[id] := under[id]
near[id] := reached[id]
"#;

/// `reached[id]`: each `asked[id]` and all that is around it.
const UP_RULES: &str = concat!(
    r#"
reached[id] := asked[id]
reached[outer] := out_of[_, outer]
reached[line] := reached[file], *file_mod{ owner_id: file, declared_by @ 'NOW' }, line in declared_by
"#,
    outer_rules!("out_of", "reached"),
);

/// `around[id]`: the calls for attributes on what is around each `asked[item]`. After `of_call` of [`pick_gaps`] and
/// [`UP_RULES`].
const AROUND_RULES: &str = "around[id] := reached[item], not asked[item], of_call[id, _, item, kind, _], kind == 'Attribute'\n";

/// The calls that are not expanded inside one item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GapsInside {
    pub gaps: Vec<Gap>,
    /// What `gaps` leaves out, since it hides no item: for a module, and for [`gaps_in_items`].
    pub on_items: Option<ItemGaps>,
    /// Attribute macros on the impl, trait or modules around the item. Each can have changed the item or taken it away.
    /// [`gaps_in_items`] counts them in `on_items` instead.
    pub around: Vec<Gap>,
    /// Attributes that are no call of a macro, and still can change the item: `#[test]`. [`gaps_in_items`] leaves them out.
    pub attributes: Vec<OpenAttribute>,
}

/// An attribute of an item, or of what is around it, with which the item may not be there as it is written.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct OpenAttribute {
    /// The item that has it.
    pub on: Uuid,
    pub name: String,
    /// [`AttributeState::Unclear`] or [`AttributeState::Unknown`].
    pub state: AttributeState,
}

/// Derives, attributes and calls in the place of a type that are not expanded, at some items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemGaps {
    pub derives: usize,
    pub attributes: usize,
    pub types: usize,
    /// The most frequent one.
    pub cause: CallGap,
}

impl ItemGaps {
    /// Counts those that do not [hide items](Gap::hides_items). `None` if there are none.
    pub fn of(gaps: &[Gap]) -> Option<Self> {
        let gaps = gaps.iter().filter(|gap| !gap.hides_items());
        Self::sum(gaps.map(|gap| (gap.place, gap.cause.clone(), 1)))
    }

    fn sum(counts: impl Iterator<Item = (Place, CallGap, usize)>) -> Option<Self> {
        let (mut derives, mut attributes, mut types) = (0, 0, 0);
        let mut causes = BTreeMap::<String, (usize, CallGap)>::new();
        for (place, cause, count) in counts {
            match place {
                Place::Derive => derives += count,
                Place::Attribute => attributes += count,
                Place::Type => types += count,
                Place::Items => unreachable!("a call in the place of an item is not at one"),
            }
            causes.entry(cause.to_string()).or_insert((0, cause)).0 += count;
        }
        let most = causes.into_values().max_by_key(|(count, _)| *count);
        most.map(|(_, cause)| Self {
            derives,
            attributes,
            types,
            cause,
        })
    }
}

impl GapCounts {
    /// All but `calls`.
    pub fn on_items(&self) -> Option<ItemGaps> {
        let counts = [&self.types, &self.derives, &self.attributes];
        let counts = counts.into_iter().flatten();
        ItemGaps::sum(counts.map(|found| (found.place, found.cause.clone(), found.count)))
    }
}

/// The calls inside an item that are not expanded: for a module with the modules in it, for a type with its impls and
/// the derives and attributes on it. A module can be given as its `mod` line or as the file that this leads to.
/// What is around the item is looked at for attributes only.
pub fn gaps_in(db: &Database, item: Uuid) -> Result<GapsInside, DbError> {
    let now = Moment::now(db);
    let ids = || Database::ids_param(&[item].into());
    let is_module = "asked[id] <- $ids\n?[id] := asked[id], *module{ id @ 'NOW' }";
    if now.rows(is_module, ids())?.is_empty() {
        return gaps_in_item(now, item);
    }
    // All modules are read once, since derives are in too many of them to go up from each
    let rules = format!(
        r#"
asked[id] <- $ids
is_module[id] := asked[id], *module{{ id @ 'NOW' }}
down[outer, id] := is_module[_], *module{{ id, module_id: outer @ 'NOW' }}, outer != null
down[line, file] := is_module[_], *file_mod{{ owner_id: file, declared_by @ 'NOW' }}, line in declared_by
on_items[owner, kind, cause, count(id)] := is_module[_], of_call[id, owner, _, kind, cause], kind != 'Items'
{INSIDE_RULES}
{IMPLS_OF_TYPES}{SAME_PACKAGE}
{UP_RULES}{AROUND_RULES}
?[id, kind, cause, count] := around[id], kind = 'Around', cause = null, count = 1
?[id, kind, cause, count] := picked[id, kind], kind == 'Items', cause = null, count = 1
?[id, kind, cause, count] := asked[item], of_call[id, _, item, kind, _], cause = null, count = 1
?[id, kind, cause, count] := on_items[id, kind, cause, count], under[id]
"#
    );
    let (mut calls, mut around) = (BTreeSet::new(), BTreeSet::new());
    let mut on_items = Vec::new();
    for row in pick_gaps(now, ALL_GAPS, &rules, ids())? {
        let DataValue::List(cause) = &row[2] else {
            let found = match row[1].get_str() {
                Some("Around") => &mut around,
                _ => &mut calls,
            };
            found.insert(to_uuid(&row[0])?);
            continue;
        };
        let place = Place::read(&row[1])?;
        if place == Place::Items {
            return Err(DbError::Cozo(format!(
                "no kind of a call at an item: {row:?}"
            )));
        }
        on_items.push((place, cause_of(cause)?, to_usize(&row[3])?));
    }
    Ok(GapsInside {
        gaps: gaps_of(now, &calls)?,
        on_items: ItemGaps::sum(on_items.into_iter()),
        around: gaps_of(now, &around)?,
        attributes: open_attributes(now, item)?,
    })
}

fn gaps_in_item(now: Moment, item: Uuid) -> Result<GapsInside, DbError> {
    let rules = format!(
        r#"
asked[id] <- $ids
{INSIDE_ITEM_RULES}
{IMPLS_OF_TYPES}{SAME_PACKAGE}
{UP_RULES}{AROUND_RULES}
?[id, is_around] := around[id], is_around = true
?[id, is_around] := picked[id, _], is_around = false
?[id, is_around] := asked[item], of_call[id, _, item, _, _], is_around = false
?[id, is_around] := under[on], of_call[id, _, on, kind, _], kind == 'Attribute', is_around = false
"#
    );
    let (mut calls, mut around) = (BTreeSet::new(), BTreeSet::new());
    for row in pick_gaps(now, NEAR_GAPS, &rules, Database::ids_param(&[item].into()))? {
        let found = match row[1] == DataValue::from(true) {
            true => &mut around,
            false => &mut calls,
        };
        found.insert(to_uuid(&row[0])?);
    }
    Ok(GapsInside {
        gaps: gaps_of(now, &calls)?,
        on_items: None,
        around: gaps_of(now, &around)?,
        attributes: open_attributes(now, item)?,
    })
}

/// The calls that are not expanded in these items, but for the modules among them, which can have too much in them. Attributes
/// on what is around an item count as those on it.
pub fn gaps_in_items(db: &Database, items: &BTreeSet<Uuid>) -> Result<GapsInside, DbError> {
    let rules = format!(
        "given[id] <- $ids\nis_module[id] := given[id], *module{{ id @ 'NOW' }}\n\
         asked[id] := given[id], not is_module[id]\n{INSIDE_ITEM_RULES}\n{IMPLS_OF_TYPES}{SAME_PACKAGE}\n\
         ?[id] := picked[id, _]\n?[id] := asked[item], of_call[id, _, item, _, _]\n?[id] := under[on], of_call[id, _, on, kind, _], kind == 'Attribute'\n{UP_RULES}{AROUND_RULES}\n?[id] := around[id]"
    );
    let gaps = gaps_where(
        Moment::now(db),
        NEAR_GAPS,
        &rules,
        Database::ids_param(items),
    )?;
    let on_items = ItemGaps::of(&gaps);
    let gaps = gaps.into_iter().filter(Gap::hides_items).collect();
    Ok(GapsInside {
        gaps,
        on_items,
        ..GapsInside::default()
    })
}

/// Those of the item, of its impls if it is a type, and of what is around it.
fn open_attributes(moment: Moment, item: Uuid) -> Result<Vec<OpenAttribute>, DbError> {
    let script = format!(
        r#"
asked[id] <- $ids
typed[id] := asked[id]
{IMPLS_OF_TYPES}{SAME_PACKAGE}
{UP_RULES}
has_it[id] := reached[id]
has_it[id] := impl_of[_, id]
?[id, name, state] := has_it[id], *attribute{{ owner_id: id, name, state @ 'NOW' }}, state in ["Unclear", "Unknown"]
{COMPUTE_ONCE}"#
    );
    let rows = moment.rows(&script, Database::ids_param(&[item].into()))?;
    let found = rows.iter().map(|row| {
        let state = to_string(&row[2])?;
        let state = AttributeState::ALL
            .into_iter()
            .find(|known| known.as_str() == state);
        Ok(OpenAttribute {
            on: to_uuid(&row[0])?,
            name: to_string(&row[1])?.replace(" :: ", "::"),
            state: state
                .ok_or_else(|| DbError::Cozo(format!("no state of an attribute: {row:?}")))?,
        })
    });
    let mut found = found.collect::<Result<Vec<_>, DbError>>()?;
    found.sort_unstable();
    Ok(found)
}

/// The gaps that `rules` pick by their `id`, as for [`pick_gaps`].
fn gaps_where(
    moment: Moment,
    calls: &str,
    rules: &str,
    params: BTreeMap<String, DataValue>,
) -> Result<Vec<Gap>, DbError> {
    let rows = pick_gaps(moment, calls, rules, params)?;
    let calls = rows.iter().map(|row| to_uuid(&row[0]));
    gaps_of(moment, &calls.collect::<Result<_, _>>()?)
}

/// What `rules` answer. They have `of_call[id, owner, on, kind, cause]` for each gap in `calls` ([`ALL_GAPS`] or [`NEAR_GAPS`]), with a [`KIND`] and the
/// columns of [`cause_of`], and `no_derive[id, owner, kind]` for the few that are not derives. A workspace can have
/// thousands, so more is only read about those that are picked. A rule should compare the kind (`kind == 'Items'`):
/// with the text in its place, Cozo sorts all gaps for each such rule.
fn pick_gaps(
    moment: Moment,
    calls: &str,
    rules: &str,
    params: BTreeMap<String, DataValue>,
) -> Result<Vec<Vec<DataValue>>, DbError> {
    let script = format!(
        "of_call[id, owner, on, kind, why] := {calls},\n\
         *macro_call{{ id, owner_id: owner, on_id: on, place @ 'NOW' }}, kind = {KIND}, why = [cause, package, detail]\n\
         no_derive[id, owner, kind] := of_call[id, owner, _, kind, _], kind != 'Derive'\n{rules}\n{COMPUTE_ONCE}"
    );
    moment.rows(&script, params)
}

/// A module, trait or impl that came through a macro call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeContainer {
    pub site: CallSite,
    /// The call has it word for word.
    pub is_in_call: bool,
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
    let (inside, mut params) = inside_rules(Some(file), path);
    let (item, own_name) = match name {
        ContainerName::Module => {
            let own = "*module{ id, name, path, span @ 'NOW' }, length(path) == $length";
            params.insert("length".to_string(), (path.len() as i64).into());
            (own, None)
        }
        ContainerName::Trait(name) => {
            params.insert("own_names".to_string(), DataValue::List(spellings(name)));
            ("*trait{ id, name, span @ 'NOW' }, name in $own_names", None)
        }
        ContainerName::Impl(name) => {
            let own = "*impl{ id, trait_type, span @ 'NOW' }, is_null(trait_type)";
            (own, Some(name))
        }
    };
    let script = format!(
        "{inside}\n?[id, span, call] := inside[id, _], {item}, *item_of_call{{ item_id: id, call_id: call @ 'NOW' }}\n{COMPUTE_ONCE}"
    );
    let mut found = Vec::new();
    for row in now.rows(&script, params)? {
        if let Some(name) = own_name
            && owner_label(now, to_uuid(&row[0])?)?.replace("r#", "") != name.replace("r#", "")
        {
            continue;
        }
        let call = to_uuid(&row[2])?;
        let site = sites(now, &[call].into())?.remove(&call);
        found.push(MadeContainer {
            site: site.ok_or_else(|| no_site(call))?,
            is_in_call: row[1] != DataValue::Null,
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
    let mut last = path.len();
    let params = loop {
        let (_, mut params) = module_rules(&path[..last]);
        params.insert("namespace".to_string(), uuid_value(owner.namespace));
        let script = format!("{HERE_RULE}\n?[id] := here[id]");
        if last == 1 || !now.rows(&script, params.clone())?.is_empty() {
            // A derive or a type makes no item of a module. It can be why the type that follows on the path lacks a
            // method: the type of an impl can be a call.
            let of_type = path.get(last).map_or(Vec::new(), |name| spellings(name));
            params.insert("type_names".to_string(), DataValue::List(of_type));
            break params;
        }
        last -= 1;
    };
    let rules = format!(
        r#"
{HERE_RULE}
type_name[name] := name in $type_names
within[id] := here[id]
inner[id] := here[module], *syntax_edge{{ source_id: module, target_id: id, relation_kind @ 'NOW' }}, relation_kind == "Contains"
# What is in an inner module is not at this path
within[id] := inner[id], *impl{{ id @ 'NOW' }}
within[id] := inner[id], *trait{{ id @ 'NOW' }}
named[id] := inner[id], *struct{{ id, name @ 'NOW' }}, type_name[name]
named[id] := inner[id], *enum{{ id, name @ 'NOW' }}, type_name[name]
named[id] := inner[id], *union{{ id, name @ 'NOW' }}, type_name[name]
near[id] := within[id]
near[id] := named[id]
?[id] := no_derive[id, owner, kind], kind == 'Items', within[owner]
?[id] := type_name[_], no_derive[id, owner, kind], kind == 'Type', within[owner]
# An attribute on a method, impl or trait, and not one on another item of the module
?[id] := type_name[_], no_derive[id, owner, kind], kind == 'Attribute', within[owner], not here[owner]
?[id] := type_name[_], of_call[id, _, item, kind, _], kind == 'Attribute', within[item], not here[item]
?[id] := named[item], of_call[id, _, item, _, _]
"#
    );
    gaps_where(now, NEAR_GAPS, &rules, params)
}

/// `here[id]`: the module with the path of [`module_rules`] in the package `$namespace`. Since the package is known, the
/// packages are not read for it.
const HERE_RULE: &str = r#"
name_at[depth, name] <- $inner_names
path_here[depth, path] := depth = 0, path = $root
path_here[depth, path] := path_here[above, outer], depth = above + 1, name_at[depth, name], path = append(outer, name),
    namespace = $namespace, *module_at{ namespace, path @ 'NOW' }
here[id] := path_here[depth, path], depth == $depth, namespace = $namespace,
    *module_at{ namespace, path, module_id: id @ 'NOW' }
"#;

fn uuid_value(id: Uuid) -> DataValue {
    DataValue::Uuid(UuidWrapper(id))
}

/// Those of these calls that are not expanded.
fn gaps_of(moment: Moment, calls: &BTreeSet<Uuid>) -> Result<Vec<Gap>, DbError> {
    if calls.is_empty() {
        return Ok(Vec::new());
    }
    let script = r#"
asked[id] <- $ids
?[id, name, cause, package, detail, on, place] := asked[id], *macro_gap{ call_id: id, cause, package, detail @ 'NOW' },
    *macro_call{ id, path: name, on_id: on, place @ 'NOW' }
"#;
    let rows = moment.rows(script, Database::ids_param(calls))?;
    let ids = rows.iter().map(|row| to_uuid(&row[0]));
    let sites = sites(moment, &ids.collect::<Result<_, _>>()?)?;
    let mut gaps = Vec::new();
    for row in &rows {
        let id = to_uuid(&row[0])?;
        gaps.push(Gap {
            call: id,
            path: to_string(&row[1])?,
            site: sites.get(&id).cloned().ok_or_else(|| no_site(id))?,
            cause: cause_of(&row[2..5])?,
            on: match &row[5] {
                DataValue::Null => None,
                id => Some(to_uuid(id)?),
            },
            place: Place::read(&row[6])?,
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
            for id in list_of(&row[1])? {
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
    let gaps = gaps_of(now, &inside.values().flatten().copied().collect())?;
    let mut shown = Vec::new();
    for (site, items, calls) in uses.into_values() {
        let inside: BTreeSet<_> = calls
            .iter()
            .filter_map(|call| inside.get(call))
            .flatten()
            .collect();
        let gaps = gaps
            .iter()
            .filter(|gap| inside.contains(&gap.call))
            .cloned();
        let (gaps, on_items) = gaps.partition(Gap::hides_items);
        shown.push(MacroUse {
            site,
            made: show(&known, &items),
            gaps,
            on_items,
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

/// The hash of a file, or null if it is not there.
fn hash_now(file: &DataValue) -> Result<DataValue, DbError> {
    let bytes = std::fs::read(to_string(file)?).ok();
    let hash = bytes.map(|bytes| DataValue::Bytes(FileHash::from_bytes(&bytes).0.to_vec()));
    Ok(hash.unwrap_or(DataValue::Null))
}

/// Whether a file is different now that is no source file of this crate and that its items come from: one that it includes,
/// or one with a macro that it used, for packages that are not loaded. Reads the files.
pub(crate) fn uses_changed_file(db: &Database, namespace: Uuid) -> Result<bool, DbError> {
    let now = Moment::now(db);
    let params = BTreeMap::from([("id".to_string(), uuid_value(namespace))]);
    let script = "?[file, hash] := *included_file{ namespace: $id, file_path: file, file_hash: hash @ 'NOW' }";
    for row in now.rows(script, params.clone())? {
        if hash_now(&row[0])? != row[1] {
            return Ok(true);
        }
    }
    let script = r#"
?[file, hash, root] := *used_macro{ namespace: $id, package_root: root, file_path: file, file_hash: hash @ 'NOW' }
"#;
    let crates = stored_crates(now)?;
    for row in now.rows(script, params)? {
        let root = Path::new(&to_string(&row[2])?).normalize();
        if crates.iter().any(|known| known.root == root) {
            continue;
        }
        if hash_now(&row[0])? != row[1] {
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
    // Without the version if not even the manifest could be read
    let labels = owners.iter().flat_map(|known| {
        let name = known.label.split(' ').next().unwrap_or_default();
        [known.label.as_str().into(), name.into()]
    });
    let params = BTreeMap::from([("packages".to_string(), DataValue::List(labels.collect()))]);
    let rules = "?[id] := *macro_gap{ call_id: id, cause, package @ 'NOW' }, \
        cause in ['NotInPackage', 'Unreadable'], package in $packages";
    let gaps = match owners.is_empty() {
        true => Vec::new(),
        false => gaps_where(now, ALL_GAPS, rules, params)?,
    };
    for gap in gaps {
        let (CallGap::NotInPackage(package) | CallGap::Unreadable { package, .. }) = &gap.cause
        else {
            continue;
        };
        let user = gap.site.namespace;
        let owner = owners.iter().find(|known| {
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
        broken: gaps_of(now, &expanded.collect::<Result<_, _>>()?)?,
    })
}

/// The calls whose row was written or removed after `time`.
/// Without derives: what they make changes with each edit of their type.
fn calls_written_after(moment: Moment, time: i64) -> Result<BTreeSet<Uuid>, DbError> {
    let mut calls = BTreeSet::new();
    for row in moment.rows(
        "?[id, at] := *macro_call{ id, at, place }, place != 'Derive'",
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
