//! Links from code to the items of other packages: from the paths in `body` to `body_outside`.

use super::*;
use crate::schema::body_uses::{GapCause, Limit, METHOD_CALL, Meant, TARGET_TABLES, is_of_std};
use std::collections::HashSet;
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::code::DOLLAR_CRATE;
use syn_parser::resolve::impls::{is_beside_type, is_in_std_trait, items_of_std_traits};

impl Offers {
    /// `Lamp::name`, where `of` is `Lamp`.
    pub(super) fn member(&self, of: &Item, name: &str) -> Found {
        let members = self.members.get(&of.id);
        match members
            .and_then(|members| members.get(name))
            .map(Vec::as_slice)
        {
            Some([one]) => Ok(BTreeSet::from([one.clone()])),
            Some([_, ..]) => Err(Gap::Ambiguous),
            // It may lead to a type of another package
            _ if of.table == "type_alias" => Err(Gap::InsideItem(of.id)),
            _ => Err(Gap::OfTrait(of.clone())),
        }
    }
}

impl Lookup<'_> {
    /// `name` in a trait that `use other::*` brings in, where `module` of `package` is behind that path.
    pub(super) fn in_traits(
        &mut self,
        (package, module): (Uuid, Uuid),
        name: &str,
    ) -> Result<Found, TransformError> {
        let offers = &self.offers[&package];
        let names = offers.names.get(&module).into_iter().flatten();
        // Each with whether it is sure that no name further out hides it.
        let mut traits = BTreeSet::new();
        let mut outside = BTreeSet::new();
        let mut own_names = Vec::new();
        for (own, offer) in names.flat_map(|(own, all)| all.iter().map(move |offer| (own, offer))) {
            own_names.push((own.clone(), offer.clone()));
            let is_sure = match self.names.hidden.get(own) {
                Some(true) => continue,
                Some(false) => false,
                None => true,
            };
            match offer {
                Offer::Item { item, .. } if item.table == "trait" => {
                    traits.insert((item.clone(), is_sure));
                }
                Offer::Item { .. } | Offer::Hidden(_) => {}
                Offer::Outside(path) => {
                    outside.insert((path.clone(), is_sure));
                }
            }
        }
        let more = offers.more.get(&module).cloned().unwrap_or_default();
        let (mut found, mut gaps) = (BTreeSet::new(), Vec::new());
        let mut add = |end: Found| match end {
            Ok(items) => found.extend(items),
            Err(gap) if is_nowhere(&gap) => {}
            Err(gap) => gaps.push(gap),
        };
        let if_sure = |is_sure: bool, end: Found| match end {
            Ok(_) if !is_sure => Err(Gap::MaybeHidden(name.to_string())),
            end => end,
        };
        let spaces = std::mem::replace(&mut self.names.spaces, vec![Space::Type]);
        for (mut path, is_sure) in outside {
            let end = self.follow(package, &path)?;
            path.push(name.to_string());
            match end {
                Ok(items) if items.iter().all(|item| item.table != "trait") => {}
                Ok(_) => add(if_sure(is_sure, self.follow(package, &path)?)),
                Err(Gap::StandardLibrary(mut paths)) => {
                    paths.retain(|path| is_in_std_trait(path, name) != Some(false));
                    if !paths.is_empty() {
                        let paths = paths.into_iter();
                        let paths = paths.map(|path| [path, vec![name.to_string()]].concat());
                        add(Err(Gap::StandardLibrary(paths.collect())));
                    }
                }
                Err(gap) => add(Err(gap)),
            }
        }
        self.names.spaces = spaces;
        let mut hidden = self.names.hidden.clone();
        if more.iter().any(Option::is_some) {
            for (own, offer) in own_names {
                if let Some(is_sure) = self.hides_type(package, &offer)? {
                    *hidden.entry(own).or_default() |= is_sure;
                }
            }
        }
        let around = std::mem::replace(&mut self.names.hidden, hidden);
        for glob in &more {
            add(match glob {
                Some(path) => {
                    let any = ["*", name].map(str::to_string);
                    self.follow(package, &[&path[..], &any].concat())?
                }
                None => Err(Gap::MaybeFromMacro(name.to_string())),
            });
        }
        self.names.hidden = around;
        for (of, is_sure) in traits {
            add(if_sure(is_sure, self.offers[&package].member(&of, name)));
        }
        Ok(match (found.is_empty(), gaps.len()) {
            (true, 0) => Err(Gap::NotExported(format!("*::{name}"))),
            (false, 0) => Ok(found),
            (true, 1) => Err(gaps.remove(0)),
            _ => Err(Gap::Ambiguous),
        })
    }

    /// Whether a name for this is one of a type, trait or module, so that it hides such a name of a glob import, and whether
    /// that is sure.
    fn hides_type(&mut self, package: Uuid, offer: &Offer) -> Result<Option<bool>, TransformError> {
        let hides = match offer {
            Offer::Item { space, .. } => Hidden::In(*space),
            Offer::Outside(path) => Hidden::Outside(path.clone()),
            Offer::Hidden(hides) => hides.clone(),
        };
        let spaces = std::mem::replace(&mut self.names.spaces, vec![Space::Type]);
        let left = self.not_hidden(package, &[hides], &[]);
        self.names.spaces = spaces;
        Ok(match left? {
            None => Some(false),
            Some(left) => left.is_empty().then_some(true),
        })
    }
}

/// `path` starts in the standard library.
pub(super) fn in_std(path: &[String]) -> Gap {
    let paths = match path {
        [of @ .., any, name] if any == "*" => items_of_std_traits(of, name),
        _ => Some(vec![path.to_vec()]),
    };
    match paths {
        Some(paths) if paths.is_empty() => Gap::NotExported(path.join("::")),
        Some(paths) => Gap::StandardLibrary(paths.into_iter().collect()),
        None => Gap::MaybeFromGlob(path[0].clone()),
    }
}

pub(super) fn read_members(
    db: &Db<MemStorage>,
    stored: &StoredCrates,
    offers: &mut Offers,
) -> Result<(), TransformError> {
    let schema = ExportedMemberSchema::SCHEMA;
    let table = table_named(schema.relation)?;
    let name_at = table.place_of(schema.name())?;
    for (key, vals) in stored.rows(db, table)? {
        let name = key[name_at].get_str();
        let name = name.ok_or_else(|| no_table(schema.relation))?;
        let id = &vals[table.val_index(schema.item_id())?];
        let item = Item {
            id: first_id(std::slice::from_ref(id))?,
            table: table.text(&vals, schema.item_table())?,
        };
        let members = offers.members.entry(first_id(&key)?).or_default();
        members.entry(name.to_string()).or_default().push(item);
    }
    Ok(())
}

/// In which namespaces the name of a use can be. A pattern says no more: `Lamp { .. }` is a type, `TOP` a value.
fn spaces_of(kind: UseKind) -> &'static [Space] {
    use UseKind::*;
    match kind {
        Call | MethodCall | Value | Operator | Deref | Drop => &[Space::Value],
        Literal | Type | Impl => &[Space::Type],
        Pattern => &[Space::Type, Space::Value],
        MacroCall => &[Space::Macro],
    }
}

/// The one item that a use of this kind can mean.
fn target_of(kind: UseKind, found: BTreeSet<Item>) -> Result<Uuid, Gap> {
    use UseKind::*;
    let fits = |item: &Item| {
        let known = TARGET_TABLES.iter().find(|(table, _)| *table == item.table);
        let (_, target_kind) = known?;
        let is_type = ["Enum", "Trait", "TypeAlias"].contains(target_kind);
        let is_free = match kind {
            // Such a name is a new variable
            Pattern => is_type || ["Function", "Method"].contains(target_kind),
            Type | Impl => false,
            // A path that leads to a function starts in a module, and that is no trait or type with methods.
            MethodCall | Operator | Deref | Drop => *target_kind != "Method",
            Call | Value | Literal | MacroCall => is_type,
        };
        (!is_free).then_some(item.id)
    };
    let fitting: Vec<_> = found.iter().filter_map(fits).collect();
    match (&fitting[..], found.first()) {
        ([one], _) => Ok(*one),
        ([], Some(other)) => Err(Gap::OtherKind(other.id)),
        _ => Err(Gap::Ambiguous),
    }
}

fn unreadable(what: &str) -> TransformError {
    TransformError::Database(format!("a row of `body` cannot be read: {what}"))
}

/// An entry of `links` or `outside` in `body`.
struct Use<'v> {
    kind: UseKind,
    is_one_of: bool,
    to: &'v DataValue,
    places: &'v [DataValue],
}

fn read_uses(list: &DataValue) -> Result<Vec<Use<'_>>, TransformError> {
    let uses = list.get_slice().ok_or_else(|| unreadable("no list"))?;
    let uses = uses.iter().map(|one| {
        let Some([kind, how, to, places]) = one.get_slice() else {
            return Err(unreadable("not four parts"));
        };
        let how = how.get_str().and_then(Meant::from_name);
        let kind = kind.get_str().and_then(UseKind::from_name);
        Ok(Use {
            kind: kind.ok_or_else(|| unreadable("the kind of use"))?,
            is_one_of: how.ok_or_else(|| unreadable("how it is meant"))? == Meant::OneOf,
            to,
            places: places.get_slice().ok_or_else(|| unreadable("the places"))?,
        })
    });
    uses.collect()
}

fn names_of(one: &Use) -> Result<Vec<String>, TransformError> {
    let path = one.to.get_slice().ok_or_else(|| unreadable("a path"))?;
    let path = path.iter().map(|name| name.get_str().map(str::to_string));
    path.collect::<Option<_>>()
        .ok_or_else(|| unreadable("a path"))
}

/// Whether nothing can have the name at this path. Then another meaning of the same use is the right one.
pub(super) fn is_nowhere(gap: &Gap) -> bool {
    match gap {
        Gap::NotExported(_) | Gap::OtherKind(_) => true,
        // A type gets the name from a trait. A trait has it or not.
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

/// The rows of `open_code_at` and `open_code_total` for one crate, without the crate.
#[derive(Default)]
struct OpenCode {
    names: BTreeSet<(String, Uuid)>,
    /// By the package, the cause and more about it.
    owners: BTreeMap<[String; 3], BTreeSet<Uuid>>,
}

impl OpenCode {
    fn add<'n>(
        &mut self,
        owner: Uuid,
        limit: Limit,
        why: [&str; 3],
        kind: &str,
        path: impl IntoIterator<Item = &'n str>,
    ) {
        let is_named = matches!(limit, Limit::SameName | Limit::Renamed);
        // The words of a `Front` are no names.
        let is_name = |name: &&str| !matches!(*name, "" | DOLLAR_CRATE);
        for name in path.into_iter().filter(|name| is_named && is_name(name)) {
            let name = match kind == UseKind::MethodCall.as_str() {
                true => format!("{METHOD_CALL}{name}"),
                false => name.to_string(),
            };
            self.names.insert((name, owner));
        }
        if limit.has_any_name() {
            let why = why.map(str::to_string);
            self.owners.entry(why).or_default().insert(owner);
        }
    }

    /// `gaps` as in `body`.
    fn add_inside(&mut self, owner: Uuid, gaps: &DataValue) -> Result<(), TransformError> {
        for gap in gaps.get_slice().ok_or_else(|| unreadable("no gaps"))? {
            let Some([kind, cause, detail, path, _]) = gap.get_slice() else {
                return Err(unreadable("a gap has not five parts"));
            };
            let texts = [kind, cause, path].map(DataValue::get_str);
            let [Some(kind), Some(cause), Some(path)] = texts else {
                return Err(unreadable("a gap"));
            };
            let limit = GapCause::from_name(cause)
                .ok_or_else(|| unreadable(cause))?
                .limit();
            let detail = detail.get_str().unwrap_or_default();
            self.add(owner, limit, ["", cause, detail], kind, path.split("::"));
        }
        Ok(())
    }

    /// `gaps` as in `body_outside`, about `uses`.
    fn add_outside(
        &mut self,
        owner: Uuid,
        gaps: &[DataValue],
        uses: &[Use<'_>],
    ) -> Result<(), TransformError> {
        for gap in gaps {
            let Some([position, cause, detail]) = gap.get_slice() else {
                return Err(unreadable("a gap has not three parts"));
            };
            let position = position.get_int().and_then(|at| usize::try_from(at).ok());
            let one = position.and_then(|at| uses.get(at));
            let (Some(one), Some(cause)) = (one, cause.get_str()) else {
                return Err(unreadable("a gap to another package"));
            };
            // The other causes have the path here, and that is another one for each name
            let is_package = ["NotStored", "NoLibrary", "MaybeFromGlob"].contains(&cause);
            let detail = detail.get_str().filter(|_| is_package).unwrap_or_default();
            let path = one.to.get_slice().ok_or_else(|| unreadable("a path"))?;
            let path = path.iter().filter_map(DataValue::get_str);
            let package = path.clone().next().unwrap_or_default();
            let why = [package, cause, detail];
            self.add(owner, Limit::outside(cause), why, one.kind.as_str(), path);
        }
        Ok(())
    }
}

/// Looks up what the code of `user` names of other packages. `add` takes a table, a row, and how many columns are keys.
pub(super) fn link_code(
    db: &Db<MemStorage>,
    packages: &Packages,
    offers: &mut HashMap<Uuid, Offers>,
    user: Uuid,
    stored: &StoredCrates,
    add: &mut impl FnMut(&'static str, Vec<DataValue>, usize),
) -> Result<(), TransformError> {
    let schema = BodySchema::SCHEMA;
    let table = table_named(schema.relation)?;
    let column = |name: &str| table.val_index(name);
    let (links_at, outside_at) = (column(schema.links())?, column(schema.outside())?);
    let (gaps_at, kind_at) = (column(schema.gaps())?, column(schema.owner_kind())?);
    let members_at = column(schema.in_members())?;
    let mut open = OpenCode::default();
    // Code names the same item again and again
    let mut known: HashMap<(UseKind, Vec<String>), Result<Uuid, Gap>> = HashMap::new();
    for (key, vals) in stored.rows(db, table)? {
        let owner = first_id(&key)?;
        open.add_inside(owner, &vals[gaps_at])?;
        let outside = read_uses(&vals[outside_at])?;
        let (mut links, mut in_std, mut gaps) = (Vec::new(), Vec::new(), Vec::new());

        let mut targets = BTreeSet::new();
        // The uses with a list of meanings, of which one is there
        let own = read_uses(&vals[links_at])?;
        let in_members = read_uses(&vals[members_at])?;
        for one in &in_members {
            targets.insert(first_id(std::slice::from_ref(one.to))?);
        }
        let own = own.iter().chain(&in_members).filter(|one| one.is_one_of);
        let mut found: HashSet<_> = own
            .flat_map(|one| one.places.iter().map(|place| (one.kind, place)))
            .collect();
        // What is written where a built-in type can be meant: `["str", "len"]`
        let mut in_types = HashMap::new();
        for one in outside.iter().filter(|one| one.is_one_of) {
            if let Some(names) = in_built_in(&names_of(one)?) {
                let names = names.to_vec();
                in_types.extend(one.places.iter().map(|at| ((one.kind, at), names.clone())));
            }
        }
        // Where it is not meant, since a glob import brings in the name.
        let mut hides_type = HashSet::new();
        let mut ends = Vec::new();
        for one in &outside {
            let path = names_of(one)?;
            let has_it = one.places.iter().map(|place| (one.kind, place));
            let names = has_it.clone().find_map(|at| in_types.get(&at));
            let is_glob = names.is_some_and(|names| path.ends_with(names));
            let is_of_type = names.is_some() && (!is_glob || in_built_in(&path).is_some());
            if is_of_std(&path) {
                ends.push((None, is_of_type));
                continue;
            }
            let asked = (one.kind, path);
            if !known.contains_key(&asked) {
                let mut lookup = Lookup {
                    db,
                    packages,
                    offers,
                    names: Names {
                        spaces: spaces_of(one.kind).to_vec(),
                        with_members: true,
                        hidden: HashMap::new(),
                    },
                    open: Vec::new(),
                };
                let found = lookup.first_of(user, std::slice::from_ref(&asked.1))?;
                let found = found.and_then(|found| target_of(one.kind, found));
                known.insert(asked.clone(), found);
            }
            let mut end = known[&asked].clone();
            if let Some(names) = names.filter(|_| is_glob) {
                if let Err(Gap::StandardLibrary(paths)) = &mut end {
                    paths.retain(|path| is_beside_type(path, names.len()) != Some(false));
                    if paths.is_empty() {
                        end = Err(Gap::NotExported(asked.1.join("::")));
                    }
                }
                if matches!(end, Ok(_) | Err(Gap::StandardLibrary(_))) {
                    hides_type.extend(has_it);
                }
            }
            ends.push((Some(end), is_of_type));
        }

        let (mut nowhere, mut unmeant) = (Vec::new(), Vec::new());
        for (at, (one, (end, is_of_type))) in outside.iter().zip(ends).enumerate() {
            let position = DataValue::from(at as i64);
            let has_it = one.places.iter().map(|place| (one.kind, place));
            if one.is_one_of && is_of_type && has_it.clone().all(|at| hides_type.contains(&at)) {
                unmeant.push(position);
                continue;
            }
            let Some(end) = end else {
                found.extend(has_it);
                continue;
            };
            match &end {
                Ok(target) => {
                    targets.insert(*target);
                    links.push(DataValue::List(vec![position, uuid_value(*target)]));
                    found.extend(has_it);
                }
                Err(Gap::StandardLibrary(paths)) => {
                    in_std.extend(paths.iter().map(|path| {
                        let path = path.iter().map(|name| name.as_str().into());
                        DataValue::List(vec![position.clone(), DataValue::List(path.collect())])
                    }));
                    found.extend(has_it);
                }
                Err(gap) => {
                    let is_nowhere = one.is_one_of && is_nowhere(gap);
                    let (cause, detail, _) = gap.clone().columns();
                    let detail = detail.map_or(DataValue::Null, DataValue::from);
                    let gap = DataValue::List(vec![position.clone(), cause.into(), detail]);

                    match is_nowhere {
                        true => nowhere.push((one, position, gap)),

                        false => {
                            gaps.push(gap);
                            found.extend(has_it);
                        }
                    }
                }
            }
        }
        for (one, position, gap) in nowhere {
            let mut places = one.places.iter();
            match places.all(|place| found.contains(&(one.kind, place))) {
                true => unmeant.push(position),
                false => gaps.push(gap),
            }
        }
        open.add_outside(owner, &gaps, &outside)?;
        let owner = uuid_value(owner);
        for target in targets {
            let row = vec![
                uuid_value(user),
                uuid_value(target),
                owner.clone(),
                vals[kind_at].clone(),
            ];
            add(BodyOutsideUserSchema::SCHEMA.relation, row, 3);
        }
        let lists = [links, in_std, gaps, unmeant];
        if lists.iter().all(Vec::is_empty) {
            continue;
        }
        let row = [vec![owner], lists.map(DataValue::List).to_vec()].concat();

        add(BodyOutsideSchema::SCHEMA.relation, row, 1);
    }
    for (name, owner) in open.names {
        let row = vec![uuid_value(user), name.into(), uuid_value(owner)];
        add(OpenCodeAtSchema::SCHEMA.relation, row, 3);
    }
    for ([package, cause, detail], owners) in open.owners {
        let row = [package, cause, detail].map(DataValue::from);
        let count = [DataValue::from(owners.len() as i64)];
        let row = [&[uuid_value(user)], &row[..], &count].concat();
        add(OpenCodeTotalSchema::SCHEMA.relation, row, 4);
    }
    Ok(())
}
