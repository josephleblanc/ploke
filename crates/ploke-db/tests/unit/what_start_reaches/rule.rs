//! What can run once some code runs, as far as the database tells.
//!
//! For the cases in `tests/rustc_reach`. It is no check that keeps code away from
//! something: that one is not designed yet.
//!
//! The rule takes more than what really runs, never less, apart from the gaps that it gives:
//! - Code runs, or hands on, everything that it names. For an item of a trait, that is the item of any impl.
//! - `x.name()` runs each method called `name`.
//! - What nobody writes, such as `Drop`, an operator, `?` or what `std` calls back, belongs to a type: whoever names a
//!   type, or has it in a signature or field, can run all its impls of traits that are not stored.
//! - An impl inside a function counts wherever its type or trait is used.
//! - A value whose type or function is not told by its own type (`T`, `dyn Any`, `fn()`) is answered for by the code that
//!   makes it. Where that code need not be on the way, it is open: for what the caller hands over, and for a static.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use cozo::DataValue;
use itertools::Itertools;
use ploke_core::Answer;
use ploke_db::code_uses::{Cause, CodeGap, Target, uses_of_all};
use ploke_db::{Database, DbError, to_uuid};
use ploke_transform::schema::body_uses::{GapCause, Meant, is_of_std};
use syn_parser::parser::bodies::UseKind;
use uuid::Uuid;

/// What code can do besides running items that are stored.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum End {
    /// It names this path of the standard library.
    Std(Vec<String>),
    /// It can lead anywhere: the cause and the name.
    Open(&'static str, String),
}

/// From each item to others.
#[derive(Default)]
pub struct Links {
    pub next: HashMap<Uuid, BTreeSet<Uuid>>,
    pub ends: HashMap<Uuid, BTreeSet<End>>,
}

/// From each item to those that can run, or that exist, because of it.
#[derive(Default)]
pub struct Reachable {
    /// What the code names, where exactly one item is meant.
    pub exact: Links,
    /// The whole rule. That something is in reach here is safe to say and clears nothing.
    pub all: Links,

    /// Calls that stand where items could and are not expanded. They can add an impl for any type.
    pub everywhere: BTreeSet<End>,
    /// From an item to the types in its header, fields and variants.
    types: HashMap<Uuid, BTreeSet<Uuid>>,
    /// Functions that get values about which their signature does not tell everything. What these run is known once
    /// the caller is.
    pub handed: HashSet<Uuid>,
}

/// Two columns of IDs, the second as a list of all for the first.
fn pairs(db: &Database, script: &str) -> Result<HashMap<Uuid, Vec<Uuid>>, DbError> {
    let rows = db.raw_query(script)?.rows;
    let rows = rows
        .iter()
        .map(|row| Ok((to_uuid(&row[0])?, to_uuid(&row[1])?)));
    let rows: Vec<_> = rows.collect::<Result<_, DbError>>()?;
    Ok(rows.into_iter().into_group_map())
}

/// From a type to the item that names it, in the same package or another.
pub fn leads(db: &Database) -> Result<HashMap<Uuid, Vec<Uuid>>, DbError> {
    pairs(db, &format!("{LEADS_TO}?[type, item] := leads[type, item]"))
}

fn text(value: &DataValue) -> String {
    match value {
        DataValue::List(names) => names.iter().map(text).join("::"),
        _ => value.get_str().unwrap_or_default().to_string(),
    }
}

/// The type or trait that a type leads to, in the same package or another.
const LEADS_TO: &str = "
leads[type, item] := *type_relation{ source_id: type, target_id: item @ 'NOW' }
leads[type, item] := *outside_link{ source_id: type, target_id: item @ 'NOW' }
";

/// `header[owner, type]`: all types that are written at an item, inside of others too.
const HEADER: &str = "
header[owner, type] := *type_use{ owner_id: owner, root_type_id: type @ 'NOW' }
header[owner, type] := header[owner, outer], *type_contains{ parent_type_id: outer, child_type_id: type @ 'NOW' }
";

impl Reachable {
    /// For all code that is stored.
    pub fn read(db: &Database) -> Result<Self, DbError> {
        let mut all = Self::default();
        all.add_types(db)?;
        let impls = Impls::read(db)?;
        for (of, items) in &impls.of_types {
            all.all.next.entry(*of).or_default().extend(items);
        }
        let traits = ids(db, "?[id] := *trait{ id @ 'NOW' }")?;
        let aliases = ids(db, "?[id] := *type_alias{ id @ 'NOW' }")?;
        for (owner, answer) in uses_of_all(db)? {
            let (uses, gaps) = match answer {
                Answer::All(uses) => (uses, Vec::new()),
                Answer::AtLeast(more) => {
                    let gaps = more.gaps().to_vec();
                    (more.found, gaps)
                }
            };
            all.add_all(owner, &impls.of_any);
            for one in uses {
                match one.target {
                    Target::Std(path) => {
                        if one.how == Meant::One {
                            let ends = all.exact.ends.entry(owner).or_default();
                            ends.insert(End::Std(path.clone()));
                        }
                        all.end(owner, End::Std(path));
                    }
                    Target::Item(id) => {
                        if one.how == Meant::One && one.kind != UseKind::Impl {
                            all.exact.next.entry(owner).or_default().insert(id);
                        }

                        all.add_all(owner, &[id]);
                        if one.kind == UseKind::Impl {
                            all.add_impl(owner, id, &impls, &aliases);
                        } else if one.kind == UseKind::Type && traits.contains(&id) {
                            // It may be a `dyn`
                            all.add_all(owner, impls.types_for(id));
                        }
                        if one.how == Meant::AnyImpl {
                            all.add_all(owner, impls.items_for(id));
                        }
                    }
                }
            }
            for gap in &gaps {
                all.add_gap(owner, gap, &impls);
            }
        }
        all.add_macros(db)?;
        all.add_handed(db, &impls)?;
        Ok(all)
    }

    /// `owner` has an impl for `of`, a type or trait, in its code.
    fn add_impl(&mut self, owner: Uuid, of: Uuid, impls: &Impls, aliases: &HashSet<Uuid>) {
        let mut todo = vec![of];
        while let Some(of) = todo.pop() {
            self.add_all(of, &[owner]);
            for item in impls.items.get(&of).into_iter().flatten() {
                self.add_all(*item, &[owner]);
            }
            if aliases.contains(&of) {
                todo.extend(self.types.get(&of).into_iter().flatten());
            }
        }
    }

    /// Values that say nothing of what they run.
    fn add_handed(&mut self, db: &Database, impls: &Impls) -> Result<(), DbError> {
        let own = format!(
            "{HEADER}
loose[type] := *function_type{{ type_id: type @ 'NOW' }}
loose[type] := *trait_object_type{{ type_id: type @ 'NOW' }}
loose[type] := *impl_trait_type{{ type_id: type @ 'NOW' }}
?[id] := header[id, type], loose[type]"
        );
        let own = ids(db, &own)?;
        // `Self` in a trait is a type of the caller.
        let generic = "
?[id] := *generic_type{ owner_id: id @ 'NOW' }
?[id] := *trait{ id @ 'NOW' }";
        let generic = ids(db, generic)?;
        let is_loose = |start: Uuid| {
            let all = follow(&self.types, start);
            all.keys().any(|id| own.contains(id))
        };

        let functions = "?[id, name] := *function{ id, name @ 'NOW' }\n?[id, name] := *method{ id, name @ 'NOW' }";
        for id in ids(db, functions)? {
            let around = impls.owners.get(&id);
            let is_generic = generic.contains(&id) || around.is_some_and(|of| generic.contains(of));
            if is_generic || is_loose(id) {
                self.handed.insert(id);
            }
        }
        let statics = db
            .raw_query("?[id, name] := *static{ id, name @ 'NOW' }")?
            .rows;
        for row in &statics {
            let id = to_uuid(&row[0])?;
            if is_loose(id) {
                let open = End::Open("a value that other code can put in a static", text(&row[1]));
                self.all.ends.entry(id).or_default().insert(open);
            }
        }
        Ok(())
    }

    fn add_all(&mut self, from: Uuid, to: &[Uuid]) {
        self.all.next.entry(from).or_default().extend(to);
    }

    fn end(&mut self, from: Uuid, end: End) {
        self.all.ends.entry(from).or_default().insert(end);
    }

    /// The types at each item, and what a type is made of.
    fn add_types(&mut self, db: &Database) -> Result<(), DbError> {
        let named =
            format!("{LEADS_TO}{HEADER}?[owner, item] := header[owner, type], leads[type, item]");
        let parts = "
?[of, part] := *field{ id: part, owner_id: of @ 'NOW' }
?[of, part] := *variant{ id: part, owner_id: of @ 'NOW' }
?[of, part] := *variant{ id: of, owner_id: part @ 'NOW' }
?[of, part] := *method{ id: of, owner_id: part @ 'NOW' }, *impl{ id: part @ 'NOW' }
?[of, part] := *assoc_const{ id: of, owner_id: part @ 'NOW' }, *impl{ id: part @ 'NOW' }
";
        for script in [&named, parts] {
            for (of, items) in pairs(db, script)? {
                self.add_all(of, &items);
                self.types.entry(of).or_default().extend(items);
            }
        }
        let objects = format!(
            "{LEADS_TO}{HEADER}?[owner, type] := header[owner, object], *trait_object_type{{ type_id: object @ 'NOW' }},
                *type_contains{{ parent_type_id: object, child_type_id: bound @ 'NOW' }}, leads[bound, trait],
                *impl{{ id: impl, trait_type: header @ 'NOW' }}, leads[header, trait],
                *type_user{{ target_id: type, role, owner_id: impl @ 'NOW' }}, role == 'ImplSelf'"
        );
        for (of, items) in pairs(db, &objects)? {
            self.add_all(of, &items);
        }

        let outside = format!(
            "{HEADER}?[owner, path] := header[owner, type], *outside_name{{ source_id: type, path @ 'NOW' }}"
        );
        for row in &db.raw_query(&outside)?.rows {
            let names = row[1].get_slice().unwrap_or_default().iter();
            let path: Vec<_> = names.map(text).collect();
            if is_of_std(&path) {
                self.end(to_uuid(&row[0])?, End::Std(path));
            }
        }
        let gaps = format!(
            "{HEADER}?[owner, path, cause] := header[owner, type], *outside_name{{ source_id: type, path @ 'NOW' }},
                *outside_gap{{ source_id: type, cause @ 'NOW' }}, cause != 'StandardLibrary'"
        );
        for row in &db.raw_query(&gaps)?.rows {
            let open = End::Open("type of a package that is not stored", text(&row[1]));
            self.end(to_uuid(&row[0])?, open);
        }
        Ok(())
    }

    fn add_gap(&mut self, owner: Uuid, gap: &CodeGap, impls: &Impls) {
        let name = gap.path.rsplit("::").next().unwrap_or_default();
        let by_name = impls.methods.get(name).map_or(&[][..], Vec::as_slice);
        use GapCause::*;
        let open = match &gap.cause {
            // What has another type than those that are stored is of `std`, whose types stand where the value is made.
            Cause::Inside(NeedsTypes, _) => {
                self.add_all(owner, by_name);
                return;
            }
            // The compiler calls the same for each field, and the types of these belong to the type.
            Cause::Inside(Derived, _) => return,
            Cause::Inside(Doubt, _) if gap.kind == Some(UseKind::Drop) => "what a value drops",
            Cause::OfTrait | Cause::Inside(Doubt | NoSuchItem, _) => {
                self.add_all(owner, by_name);
                "which impl is meant"
            }
            Cause::Inside(OfValue, _) => "a call of what a value holds",
            Cause::Inside(MacroCall, _) => "a macro call that is not expanded",
            Cause::Inside(MaybeMade, _) => "a name that a macro may make",
            Cause::Inside(InBody | Name, _) => "a name without a link",
            Cause::Inside(Foreign, _) => "foreign code",
            Cause::Inside(Unread | UnreadPart, _) => "code that is not read",
            Cause::Inside(Attribute, _) => "an attribute macro",
            Cause::Inside(PackageDerive, _) => "a derive of a package",
            Cause::Outside(_) | Cause::ThroughAlias => "a name of a package that is not stored",
            Cause::OldTypes(_) => "the types of a package that has changed",
        };
        self.end(owner, End::Open(open, gap.path.clone()));
    }

    /// Calls that are not expanded, apart from those in code.
    fn add_macros(&mut self, db: &Database) -> Result<(), DbError> {
        let script = "?[place, on, path] := *macro_gap{ call_id: id @ 'NOW' }, *macro_call{ id, place, on_id: on, path @ 'NOW' }";
        for row in &db.raw_query(script)?.rows {
            let path = text(&row[2]);
            match (row[0].get_str(), &row[1]) {
                (Some("Attribute"), DataValue::Uuid(on)) => {
                    self.end(on.0, End::Open("an attribute macro", path))
                }
                (Some("Derive"), DataValue::Uuid(on)) => {
                    self.end(on.0, End::Open("a derive that is not expanded", path))
                }
                _ => {
                    self.everywhere
                        .insert(End::Open("a macro call for items", path));
                }
            }
        }
        Ok(())
    }

    /// Where the code of `start` can end, each with the items on the way there.
    pub fn ends_of(&self, start: Uuid) -> BTreeMap<End, Vec<Uuid>> {
        let mut found = self.all.ends_of(start);
        if self.handed.contains(&start) {
            let open = End::Open("what the caller hands over", String::new());
            found.insert(open, vec![start]);
        }
        found
    }

    /// The same by names alone that each mean exactly one item.
    pub fn exact_ends_of(&self, start: Uuid) -> BTreeMap<End, Vec<Uuid>> {
        self.exact.ends_of(start)
    }
}

impl Links {
    fn ends_of(&self, start: Uuid) -> BTreeMap<End, Vec<Uuid>> {
        let before = follow(&self.next, start);
        let mut found = BTreeMap::new();
        for id in before.keys() {
            for end in self.ends.get(id).into_iter().flatten() {
                found.entry(end.clone()).or_insert_with(|| {
                    let mut way = vec![*id];
                    let mut at = *id;
                    while at != start {
                        at = before[&at];
                        way.push(at);
                    }
                    way.reverse();
                    way
                });
            }
        }
        found
    }
}

/// Everything that `start` leads to, with the item before it on the way.
fn follow(next: &HashMap<Uuid, BTreeSet<Uuid>>, start: Uuid) -> BTreeMap<Uuid, Uuid> {
    let mut before = BTreeMap::from([(start, start)]);
    let mut todo = vec![start];
    while let Some(id) = todo.pop() {
        for next in next.get(&id).into_iter().flatten() {
            if !before.contains_key(next) {
                before.insert(*next, id);
                todo.push(*next);
            }
        }
    }
    before
}

fn ids(db: &Database, script: &str) -> Result<HashSet<Uuid>, DbError> {
    let rows = db.raw_query(script)?.rows;
    rows.iter().map(|row| to_uuid(&row[0])).collect()
}

struct Impls {
    /// The methods in all impls and traits, by name.
    methods: HashMap<String, Vec<Uuid>>,
    /// The items of each impl and trait, and the way back.
    items: HashMap<Uuid, Vec<Uuid>>,
    owners: HashMap<Uuid, Uuid>,
    /// The types that a trait has an impl for.
    for_types: HashMap<Uuid, Vec<Uuid>>,

    /// From the item of a trait to those of the same name in its impls.
    of_items: HashMap<Uuid, Vec<Uuid>>,
    /// From a type to the items of its impls of traits that are not stored.
    of_types: HashMap<Uuid, Vec<Uuid>>,
    /// The same for impls that are for no type that is stored, such as `impl<T> Drop for T`.
    of_any: Vec<Uuid>,
}

impl Impls {
    fn read(db: &Database) -> Result<Self, DbError> {
        let mut names: HashMap<Uuid, String> = HashMap::new();
        let mut owners = HashMap::new();

        let mut items: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        let mut methods: HashMap<String, Vec<Uuid>> = HashMap::new();
        for table in ["method", "assoc_const", "assoc_type"] {
            let script =
                format!("?[owner, id, name] := *{table}{{ id, owner_id: owner, name @ 'NOW' }}");
            for row in &db.raw_query(&script)?.rows {
                let (owner, id, name) = (to_uuid(&row[0])?, to_uuid(&row[1])?, text(&row[2]));
                items.entry(owner).or_default().push(id);
                owners.insert(id, owner);

                if table == "method" {
                    methods.entry(name.clone()).or_default().push(id);
                }
                names.insert(id, name);
            }
        }
        let traits = "?[impl, type] := *impl{ id: impl, trait_type: type, is_negative @ 'NOW' }, is_negative == false, type != null";
        let of_trait = format!(
            "{LEADS_TO}?[impl, trait] := *impl{{ id: impl, trait_type: type @ 'NOW' }}, leads[type, trait]"
        );
        let of_type = "?[impl, type] := *type_user{ target_id: type, role, owner_id: impl @ 'NOW' }, role == 'ImplSelf'
?[impl, type] := *type_user{ target_id: at, role, owner_id: impl @ 'NOW' }, role == 'ImplSelf',
    *outside_link{ source_id: at, target_id: type @ 'NOW' }";
        let of_trait = pairs(db, &of_trait)?;
        let of_type = pairs(db, of_type)?;
        let mut found = Self {
            methods,
            items: HashMap::new(),
            owners,
            for_types: HashMap::new(),

            of_items: HashMap::new(),
            of_types: HashMap::new(),
            of_any: Vec::new(),
        };
        for of_impl in pairs(db, traits)?.into_keys() {
            let own = items.get(&of_impl).map_or(&[][..], Vec::as_slice);
            let stored = of_trait.get(&of_impl).into_iter().flatten();
            let stored = stored.filter_map(|of| items.get(of)).flatten();
            let stored: Vec<_> = stored.collect();
            for (of, item) in stored.iter().cartesian_product(own) {
                if names[*of] == names[item] {
                    found.of_items.entry(**of).or_default().push(*item);
                }
            }
            let types = of_type.get(&of_impl);
            if let Some(traits) = of_trait.get(&of_impl) {
                for of in traits {
                    let known = found.for_types.entry(*of).or_default();
                    known.extend(types.into_iter().flatten());
                }
                continue;
            }

            match types {
                Some(types) => {
                    for of in types {
                        found.of_types.entry(*of).or_default().extend(own);
                    }
                }
                None => found.of_any.extend(own),
            }
        }
        found.items = items;
        Ok(found)
    }

    fn types_for(&self, of_trait: Uuid) -> &[Uuid] {
        self.for_types.get(&of_trait).map_or(&[], Vec::as_slice)
    }

    fn items_for(&self, item: Uuid) -> &[Uuid] {
        self.of_items.get(&item).map_or(&[], Vec::as_slice)
    }
}
