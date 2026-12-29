//! Shows that a node table notices a wrong value: every value of every node with a row is changed in turn, and the
//! table has to name exactly that one.
//!
//! The values come from the node as `serde` writes it, not from the rules in `parser/expect.rs`. So a field that the
//! rules forget is changed here too, and then no report names it.

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use syn_parser::parser::ParsedCodeGraph;
use syn_parser::parser::expect::Mismatch;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::relations::SyntacticRelation;

use crate::relations::{Miscount, miscounts};

/// Fields that hold IDs of types. A table does not see a change in them; the marks on the node structs say what does.
const TYPES: [&str; 8] = [
    "type_id",
    "return_type",
    "self_type",
    "trait_type",
    "super_traits",
    "bounds",
    "default",
    "subject",
];

/// Lists of items that have rows of their own. This row only has their names.
const ITEMS: [&str; 4] = ["methods", "assoc_consts", "assoc_types", "imports"];

/// Fields that hold IDs of other nodes. This row has the names of those nodes, or says that there is none.
const NODES: [&str; 3] = ["items", "owner", "resolved_definition"];

/// One change, in the place `pointer` of the JSON of a node.
struct Change {
    pointer: String,
    /// Other values, each with the path that the report has to name, or `None` for an ID. The first one that fits the
    /// type is used.
    tries: Vec<(Option<String>, Value)>,
    /// `null` only fits an `Option`. Of all others one has to fit.
    is_null: bool,
}

/// Changes every value of `node`, and requires that `check` reports just that value. Returns the number of changes.
/// `examples` are other nodes of the same kind, which lend a value where this one has none.
pub fn assert_each_is_reported<N>(
    node: &N,
    check: impl Fn(&N) -> Vec<Mismatch>,
    examples: &[&N],
) -> usize
where
    N: PartialEq + Serialize + DeserializeOwned,
{
    let write = |node: &N| serde_json::to_value(node).expect("a node can be written");
    let original = write(node);
    let mut changes = Changes {
        examples: examples.iter().copied().map(write).collect(),
        found: Vec::new(),
    };
    changes.collect(&original, "", "", "");
    let mut count = 0;
    for change in changes.found {
        let pointer = &change.pointer;
        let changed = change.tries.into_iter().find_map(|(path, value)| {
            let mut root = original.clone();
            *root.pointer_mut(pointer).expect("it is there") = value;
            let changed: N = serde_json::from_value(root).ok()?;
            (changed != *node).then_some((path, changed))
        });
        let Some((path, changed)) = changed else {
            assert!(
                change.is_null,
                "no other value for {pointer}: add an example"
            );
            continue;
        };
        let found = check(&changed).into_iter().map(|found| found.path);
        let found: Vec<_> = found.collect();
        let path: Vec<_> = path.into_iter().collect();
        assert_eq!(found, path, "after a change at {pointer}");
        count += 1;
    }
    count
}

/// Takes each relation of `file` away, doubles it, and gives it another end, one change at a time. The comparison has to
/// name just the relations concerned. Returns the number of changes.
pub fn assert_each_relation_is_reported(file: &ParsedCodeGraph) -> usize {
    let original = file.relations();
    let miscount = |relation, expected, found| Miscount {
        relation,
        expected,
        found,
    };
    let assert_reported = |changed: &[SyntacticRelation], mut expected: Vec<Miscount>| {
        expected.sort_by_key(|miscount| miscount.relation);
        assert_eq!(miscounts(file, changed), expected);
    };
    let mut count = 0;
    for (index, relation) in original.iter().enumerate() {
        let mut changed = original.to_vec();
        changed.remove(index);
        assert_reported(&changed, vec![miscount(*relation, 1, 0)]);
        changed.extend([*relation; 2]);
        assert_reported(&changed, vec![miscount(*relation, 1, 2)]);
        count += 2;
        for end in ["source", "target"] {
            let other = with_other_end(*relation, end, original);
            let mut changed = original.to_vec();
            changed[index] = other;
            let expected = vec![miscount(*relation, 1, 0), miscount(other, 0, 1)];
            assert_reported(&changed, expected);
            count += 1;
        }
    }
    count
}

/// The same kind of relation, where `end` is that of the next relation in the file that makes a new one. If there is none
/// it is an ID that no node has.
fn with_other_end(
    relation: SyntacticRelation,
    end: &str,
    all: &[SyntacticRelation],
) -> SyntacticRelation {
    let write = |relation: &SyntacticRelation| {
        let value = serde_json::to_value(relation).expect("a relation can be written");
        value[relation.kind_str()].clone()
    };
    let (kind, original) = (relation.kind_str(), write(&relation));
    let place = all.iter().position(|other| *other == relation);
    let (before, after) = all.split_at(place.expect("a relation of the file"));
    let others = after.iter().chain(before);
    let others = others.map(|other| write(other)[end].clone());
    let mut tries = others.chain([other_id(&original[end])]).map(|id| {
        let mut changed = original.clone();
        changed[end] = id;
        serde_json::from_value(json!({ kind: changed })).ok()
    });
    let new = tries.find_map(|other| other.filter(|other| !all.contains(other)));
    new.expect("the last ID is new")
}

/// An ID is a UUID inside of newtypes and enum variants.
fn is_id(value: &Value) -> bool {
    match value {
        Value::Object(map) if map.len() == 1 => map.values().all(is_id),
        Value::String(text) => uuid::Uuid::parse_str(text).is_ok(),
        _ => false,
    }
}

fn other_id(id: &Value) -> Value {
    match id {
        Value::Object(map) => {
            let map = map.iter().map(|(name, id)| (name.clone(), other_id(id)));
            Value::Object(map.collect())
        }
        _ => json!(uuid::Uuid::nil()),
    }
}

/// `'a` in the bounds of a type, which a table counts with the traits there. `lifetime_bounds` in the tests of `ploke-db`
/// compares the names.
fn is_lifetime_bound(value: &Value) -> bool {
    value.get("Lifetime").is_some_and(Value::is_string)
}

struct Changes {
    examples: Vec<Value>,
    found: Vec<Change>,
}

impl Changes {
    fn add(&mut self, pointer: &str, tries: Vec<(Option<String>, Value)>) {
        self.found.push(Change {
            pointer: pointer.to_string(),
            tries,
            is_null: false,
        });
    }

    /// `path` is what a report calls `value`, and `field` the name of the field that holds it.
    fn collect(&mut self, value: &Value, path: &str, pointer: &str, field: &str) {
        let here = |value: Value| (Some(path.to_string()), value);
        if !value.is_null() && !path.is_empty() {
            self.add(pointer, vec![here(Value::Null)]);
            self.found.last_mut().expect("just added").is_null = true;
        }
        // These are compared as one value.
        match field {
            "span" | "declaration_span" => {
                let end = |index: usize| value[index].as_u64().expect("a number");
                self.add(pointer, vec![here(json!([end(0) + 1, end(1)]))]);
                self.add(
                    pointer,
                    vec![here(json!([end(0), end(1).checked_sub(1).unwrap_or(1)]))],
                );
                return;
            }
            "visibility" => {
                let tries = vec![here(json!("Inherited")), here(json!("Public"))];
                return self.add(pointer, tries);
            }
            "abi" => {
                self.add(
                    pointer,
                    vec![here(json!("Rust")), here(json!("ExternDefault"))],
                );
                return self.add(pointer, vec![here(json!({"Named": "other"}))]);
            }
            "tracking_hash" => return self.add(pointer, vec![here(other_id(value))]),
            "file_hash" => return self.add(pointer, vec![here(json!([0; 32].to_vec()))]),
            // Not that of a generic parameter, which has a `kind` for its values.
            "kind" if path == "kind" => {
                let tries = [
                    json!("ExternCrate"),
                    json!({"UseStatement": "Public"}),
                    json!("DeclarativeMacro"),
                    json!({"ProcedureMacro": {"kind": "Derive"}}),
                ];
                return self.add(pointer, tries.map(here).into());
            }
            _ => {}
        }
        if is_id(value) {
            // The ID of the node itself is not in its row: the node is looked up with it.
            let is_in_row = NODES.contains(&field) || (field == "id" && path != "id");
            let path = is_in_row.then(|| path.to_string());
            assert!(
                field == "id" || NODES.contains(&field) || TYPES.contains(&field),
                "`{field}` holds an ID. Who checks it?"
            );
            return self.add(pointer, vec![(path, other_id(value))]);
        }
        match value {
            Value::Null => {
                let mut examples = self.examples_of(field);
                if TYPES.contains(&field) {
                    // Some kinds never have one, such as a default of a generic parameter of a method.
                    examples.extend(TYPES.iter().flat_map(|field| self.examples_of(field)));
                }
                if NODES.contains(&field) {
                    examples.extend(self.examples_of("id"));
                }
                let tries = examples.into_iter().chain([json!("other")]).map(here);
                self.add(pointer, tries.collect());
            }
            Value::Bool(is_set) => self.add(pointer, vec![here(json!(!is_set))]),
            Value::Number(number) => panic!("{path} is {number}: say here how to change it"),
            Value::String(text) => self.add(pointer, vec![here(json!(format!("{text}_")))]),
            Value::Array(list) => self.collect_list(list, path, pointer, field),
            Value::Object(map) => {
                for (name, value) in map {
                    // The name of an enum variant is not part of a path, and neither is `kind`, the enum in a generic
                    // parameter.
                    let is_variant = name.starts_with(|first: char| first.is_ascii_uppercase());
                    let path = match path {
                        _ if is_variant => path.to_string(),
                        "" => name.clone(),
                        _ if name == "kind" => path.to_string(),
                        _ => format!("{path}.{name}"),
                    };
                    let field = if is_variant { field } else { name };
                    self.collect(value, &path, &format!("{pointer}/{name}"), field);
                }
            }
        }
    }

    fn collect_list(&mut self, list: &[Value], path: &str, pointer: &str, field: &str) {
        // Of a list of types a table only has the number, so a report names the list. That of `exports` is always 0.
        let at = |index: usize, value: &Value| match is_id(value) || is_lifetime_bound(value) {
            true if !NODES.contains(&field) => Some(path.to_string()),
            _ => Some(format!("{path}[{index}]")),
        };
        if let [rest @ .., last] = list {
            self.add(pointer, vec![(at(rest.len(), last), json!(rest))]);
        }
        let mut more = list.to_vec();
        for example in self.examples_of(field) {
            more.extend(example.as_array().into_iter().flatten().cloned());
        }
        if field == "exports" {
            more.extend(self.examples_of("id"));
        }
        more.push(json!("other"));
        let longer = more.iter().map(|extra| {
            let longer: Vec<_> = list.iter().chain([extra]).collect();
            (at(list.len(), extra), json!(longer))
        });
        self.add(pointer, longer.collect());

        for (index, value) in list.iter().enumerate() {
            let pointer = format!("{pointer}/{index}");
            let path = format!("{path}[{index}]");
            if is_lifetime_bound(value) {
                continue;
            }
            // An attribute is compared as one value, and of an item that has a row only the name.
            if ["attributes", "file_attrs"].contains(&field) || ITEMS.contains(&field) {
                let mut other = value.clone();
                let name = if field == "imports" {
                    "visible_name"
                } else {
                    "name"
                };
                other[name] = json!("other");
                self.add(&pointer, vec![(Some(path), other)]);
            } else {
                self.collect(value, &path, &pointer, field);
            }
        }
    }

    /// The values of the fields with this name, at any depth of the examples.
    fn examples_of(&self, field: &str) -> Vec<Value> {
        fn search(field: &str, value: &Value, out: &mut Vec<Value>) {
            match value {
                Value::Object(map) => {
                    for (name, value) in map {
                        if name == field && !value.is_null() {
                            out.push(value.clone());
                        }
                        search(field, value, out);
                    }
                }
                Value::Array(list) => list.iter().for_each(|value| search(field, value, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for example in &self.examples {
            search(field, example, &mut out);
        }
        out
    }
}
