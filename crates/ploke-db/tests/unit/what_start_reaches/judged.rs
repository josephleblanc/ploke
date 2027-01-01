//! The judge of the cases by what rustc runs, over the rows that the database has.
//!
//! The rule is [`ploke_test_utils::ran`], the same as in `cargo xtask check-reach --programs`: each function that rustc compiles
//! into a program has to be an item that the rows reach from `main`, or a gap on the way has to be able to hide it. Here the
//! items are named from the database: a function by its way of modules, a method by the type and the trait of its impl, an
//! item of a trait by the trait. The database has no item for a closure or for a function in a function, so the names of
//! rustc for those match nothing, and are told as not matched.

use std::collections::{BTreeSet, HashMap};

use cozo::DataValue;
use ploke_db::{Database, DbError, to_uuid};
use ploke_test_utils::ran::{self, Function, Item, Key, Node, Part, Scope};
use uuid::Uuid;

use super::rule::{End, Reachable};

/// What an item is, as far as its name goes.
#[derive(Debug, Clone)]
enum Kind {
    Function { name: String, module: Uuid },
    Method { name: String, owner: Uuid },
    Trait(String),
    Type(String),
    Module { name: String, parent: Option<Uuid> },
    Impl { ty: Uuid, of_trait: Option<Uuid> },
}

/// The items that name the way of a function, and what a type leads to.
struct Names {
    kinds: HashMap<Uuid, Kind>,
    leads: HashMap<Uuid, Vec<Uuid>>,
}

fn text(value: &DataValue) -> String {
    match value {
        DataValue::List(names) => names.iter().map(text).collect::<Vec<_>>().join("::"),
        _ => value.get_str().unwrap_or_default().to_string(),
    }
}

/// The third column of a row, when it is not null.
fn some_id(value: &DataValue) -> Result<Option<Uuid>, DbError> {
    match value {
        DataValue::Null => Ok(None),
        value => to_uuid(value).map(Some),
    }
}

impl Names {
    fn read(db: &Database) -> Result<Self, DbError> {
        let mut kinds = HashMap::new();
        let query = |script: &str| -> Result<Vec<Vec<DataValue>>, DbError> {
            Ok(db.raw_query(script)?.rows)
        };
        for row in query("?[id, name, module] := *function{ id, name, module_id: module @ 'NOW' }")?
        {
            kinds.insert(
                to_uuid(&row[0])?,
                Kind::Function {
                    name: text(&row[1]),
                    module: to_uuid(&row[2])?,
                },
            );
        }
        for row in query("?[id, name, owner] := *method{ id, name, owner_id: owner @ 'NOW' }")? {
            kinds.insert(
                to_uuid(&row[0])?,
                Kind::Method {
                    name: text(&row[1]),
                    owner: to_uuid(&row[2])?,
                },
            );
        }
        for table in ["trait", "struct", "enum", "union", "type_alias"] {
            for row in query(&format!("?[id, name] := *{table}{{ id, name @ 'NOW' }}"))? {
                let name = text(&row[1]);
                kinds.insert(
                    to_uuid(&row[0])?,
                    if table == "trait" {
                        Kind::Trait(name)
                    } else {
                        Kind::Type(name)
                    },
                );
            }
        }
        for row in query("?[id, name, parent] := *module{ id, name, module_id: parent @ 'NOW' }")? {
            kinds.insert(
                to_uuid(&row[0])?,
                Kind::Module {
                    name: text(&row[1]),
                    parent: some_id(&row[2])?,
                },
            );
        }
        for row in query(
            "?[impl, ty, of_trait] := *impl{ id: impl, self_type: ty, trait_type: of_trait @ 'NOW' }",
        )? {
            kinds.insert(
                to_uuid(&row[0])?,
                Kind::Impl {
                    ty: to_uuid(&row[1])?,
                    of_trait: some_id(&row[2])?,
                },
            );
        }
        let leads = super::rule::leads(db)?;
        Ok(Self { kinds, leads })
    }

    /// The modules around an item, from the outside, without the crate root.
    fn way_of(&self, mut module: Uuid) -> Vec<String> {
        let mut way = Vec::new();
        while let Some(Kind::Module { name, parent }) = self.kinds.get(&module) {
            // The crate root has no parent and is not a part of a path.
            if parent.is_none() {
                break;
            }
            way.insert(0, name.clone());
            module = parent.expect("a module with a parent, as above");
        }
        way
    }

    /// The name of the item that a type leads to, or `?` when no stored item names it.
    fn type_name(&self, ty: Uuid) -> String {
        self.leads
            .get(&ty)
            .into_iter()
            .flatten()
            .find_map(|id| match self.kinds.get(id) {
                Some(Kind::Type(name)) | Some(Kind::Trait(name)) => Some(name.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "?".to_string())
    }

    /// How rustc names the item, when it is code: `start`, `m::start`, `<L as T>::go`, `T::go`.
    fn key_of(&self, id: Uuid) -> Option<Key> {
        let (way, name) = match self.kinds.get(&id)? {
            Kind::Function { name, module } => (
                self.way_of(*module).into_iter().map(Part::Named).collect(),
                name.clone(),
            ),
            Kind::Method { name, owner } => match self.kinds.get(owner)? {
                Kind::Impl { ty, of_trait } => (
                    vec![Part::Impl {
                        ty: vec![self.type_name(*ty)],
                        of_trait: of_trait.map(|of| vec![self.type_name(of)]),
                        bare: false,
                    }],
                    name.clone(),
                ),
                Kind::Trait(trait_name) => (vec![Part::Named(trait_name.clone())], name.clone()),
                _ => return None,
            },
            Kind::Trait(_) | Kind::Type(_) | Kind::Module { .. } | Kind::Impl { .. } => {
                return None;
            }
        };
        Some(Key {
            function: Function {
                raw: name.clone(),
                way,
                item: Item::Named(name),
            }
            .normal(),
            closure: None,
        })
    }
}

/// What a gap of the rows leaves open, as in `check-reach`: each cause says what it can hide.
fn scope_of(end: &End) -> (Scope, String) {
    match end {
        // The code of `std` calls back into the methods of our impls.
        End::Std(path) => (Scope::Impls, format!("std: {}", path.join("::"))),
        End::Open(cause, name) => {
            let word = name.rsplit("::").next().unwrap_or_default().to_string();
            let scope = match *cause {
                "what a value drops" => Scope::Drop,
                "which impl is meant" | "a name without a link" => Scope::Named(word),
                "a name of a package that is not stored"
                | "type of a package that is not stored"
                | "the types of a package that has changed" => Scope::Impls,
                _ => Scope::Anything,
            };
            (scope, format!("{cause}: {name}"))
        }
    }
}

/// Judges one program: `ran` is what rustc compiles into it. `main` is the root when the rows have it, as rustc compiles
/// the whole program from there.
pub fn judge(db: &Database, all: &Reachable, ran: &[Function]) -> Result<ran::Judged, DbError> {
    let names = Names::read(db)?;
    let mut ids: BTreeSet<Uuid> = all.all.next.keys().copied().collect();
    ids.extend(all.all.next.values().flatten().copied());
    ids.extend(all.all.ends.keys().copied());
    ids.extend(all.exact.next.keys().copied());
    ids.extend(all.exact.next.values().flatten().copied());
    let items: Vec<_> = ids.into_iter().collect();
    let at: HashMap<Uuid, usize> = items.iter().enumerate().map(|(at, id)| (*id, at)).collect();
    let path_of = |id: &Uuid| -> String {
        let key = names.key_of(*id);
        key.map_or_else(String::new, |key| key.function.short())
    };
    let paths: Vec<String> = items.iter().map(path_of).collect();
    let mut nodes: Vec<Node> = items
        .iter()
        .enumerate()
        .map(|(number, id)| {
            let is_code = matches!(
                names.kinds.get(id),
                Some(Kind::Function { .. }) | Some(Kind::Method { .. })
            );
            Node {
                path: paths[number].as_str(),
                package: "app",
                is_code,
                key: names.key_of(*id),
                gaps: all
                    .all
                    .ends
                    .get(id)
                    .into_iter()
                    .flatten()
                    .map(scope_of)
                    .collect(),
                steps: all
                    .all
                    .next
                    .get(id)
                    .into_iter()
                    .flatten()
                    .filter_map(|to| {
                        let is_sure = all
                            .exact
                            .next
                            .get(id)
                            .is_some_and(|exact| exact.contains(to));
                        at.get(to).map(|to| (*to, is_sure))
                    })
                    .collect(),
            }
        })
        .collect();
    let start = items
        .iter()
        .position(|id| {
            names
                .key_of(*id)
                .is_some_and(|key| key.function.raw == "main" && key.function.way.is_empty())
        })
        .or_else(|| {
            items.iter().position(|id| {
                names
                    .key_of(*id)
                    .is_some_and(|key| key.function.raw == "start" && key.function.way.is_empty())
            })
        })
        .expect("`start` is an item of the rows");
    // A macro call for items that is not expanded can be anywhere, as [`Reachable::everywhere`] says.
    nodes[start]
        .gaps
        .extend(all.everywhere.iter().map(scope_of));
    Ok(ran::judge(&nodes, start, ran, "app"))
}
