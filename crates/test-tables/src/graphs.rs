//! Compares whole graphs, for what has to stay the same from one graph to another.
//!
//! The values are those that `serde` writes, so that no list of a graph and no field of a node can be forgotten.

use std::collections::BTreeMap;

use serde_json::Value;
use syn_parser::parser::expect::{Mismatch, field};
use syn_parser::parser::graph::CodeGraph;
use uuid::Uuid;

use crate::names::Names;

/// The elements of each list of one or more graphs. Their order in the list does not count.
pub struct Contents {
    /// By the name of the list, and then by the ID of the element. A relation, a macro call or a foreign type has no ID,
    /// and goes by its text.
    lists: BTreeMap<String, BTreeMap<String, Vec<Value>>>,
}

/// One value that is not the same.
pub struct Difference {
    /// The list and the element.
    pub item: String,
    pub value: Mismatch,
}

impl Contents {
    pub fn of<'a>(graphs: impl IntoIterator<Item = &'a CodeGraph>) -> Self {
        let mut lists: BTreeMap<_, BTreeMap<_, Vec<_>>> = BTreeMap::new();
        for graph in graphs {
            let Value::Object(graph) = serde_json::to_value(graph).expect("a graph can be written")
            else {
                panic!("a graph has fields");
            };
            for (name, elements) in graph {
                let Value::Array(elements) = elements else {
                    panic!("`{name}` is no list");
                };
                let list = lists.entry(name).or_default();
                for element in elements {
                    list.entry(key(&element)).or_default().push(element);
                }
            }
        }
        Self { lists }
    }

    /// Every difference of `found`, with `self` as what is expected.
    pub fn differences(&self, found: &Self, names: &Names) -> Vec<Difference> {
        let mut all = Vec::new();
        let empty = BTreeMap::new();
        for list in union(&self.lists, &found.lists) {
            let expected = self.lists.get(list).unwrap_or(&empty);
            let found = found.lists.get(list).unwrap_or(&empty);
            for key in union(expected, found) {
                let elements = |all: &BTreeMap<String, Vec<Value>>| {
                    all.get(key).map(Vec::as_slice).unwrap_or_default().to_vec()
                };
                let (expected, found) = (elements(expected), elements(found));
                let mut values = Vec::new();
                if expected.len() == found.len() {
                    for (expected, found) in expected.iter().zip(&found) {
                        compare(expected, found, "", names, &mut values);
                    }
                } else {
                    let count = |elements: &[Value]| format!("{} of them", elements.len());
                    values.push(Mismatch {
                        path: "count".to_string(),
                        expected: count(&expected),
                        found: count(&found),
                    });
                }
                let item = Uuid::parse_str(key).ok().and_then(|id| names.get(id));
                let element = expected.first().or(found.first()).expect("one has it");
                let item = item.map_or_else(|| show(element, names), str::to_string);
                all.extend(values.into_iter().map(|value| Difference {
                    item: format!("{list}: {item}"),
                    value,
                }));
            }
        }
        all
    }

    /// Changes each value of each element in turn, and takes the element away and doubles it. Just that has to be
    /// reported. Returns the number of changes.
    pub fn assert_each_change_is_reported(&self, names: &Names) -> usize {
        let mut count = 0;
        for (list, elements) in &self.lists {
            for (id, element) in elements
                .iter()
                .flat_map(|(id, all)| all.iter().map(move |one| (id, one)))
            {
                let of = |elements: Vec<Value>| Self {
                    lists: [(list.clone(), [(id.clone(), elements)].into())].into(),
                };
                let original = of(vec![element.clone()]);
                assert_eq!(original.differences(&original, names).len(), 0);
                let mut assert_one = |changed: Vec<Value>, path: &str| {
                    let found = original.differences(&of(changed), names).into_iter();
                    let found: Vec<_> = found.map(|difference| difference.value.path).collect();
                    assert_eq!(found, [path], "{list}: {}", show(element, names));
                    count += 1;
                };
                assert_one(Vec::new(), "count");
                assert_one(vec![element.clone(); 2], "count");
                for (pointer, path) in leaves(element) {
                    let mut changed = element.clone();
                    *changed.pointer_mut(&pointer).expect("it is there") = "other".into();
                    assert_one(vec![changed], &path);
                }
            }
        }
        count
    }
}

/// One message for all differences.
pub fn message(differences: &[Difference]) -> String {
    let lines = differences
        .iter()
        .map(|one| format!("{}\n{}\n", one.item, one.value));
    lines.collect()
}

fn union<'a, T>(
    one: &'a BTreeMap<String, T>,
    two: &'a BTreeMap<String, T>,
) -> std::collections::BTreeSet<&'a String> {
    one.keys().chain(two.keys()).collect()
}

/// The ID of a node, which can be inside of the variant of an enum.
fn key(element: &Value) -> String {
    let id = |id: &Value| {
        let mut id = id;
        while let Value::Object(map) = id {
            id = map.values().next().expect("an ID in it");
        }
        id.as_str().expect("a UUID").to_string()
    };
    match element {
        Value::Object(map) => match (map.get("id"), map.values().next()) {
            (Some(own), _) => id(own),
            (None, Some(inner)) if map.len() == 1 && inner.get("id").is_some() => id(&inner["id"]),
            _ => element.to_string(),
        },
        _ => element.to_string(),
    }
}

fn compare(expected: &Value, found: &Value, path: &str, names: &Names, out: &mut Vec<Mismatch>) {
    match (expected, found) {
        (Value::Object(one), Value::Object(two)) if one.keys().eq(two.keys()) => {
            for (name, expected) in one {
                compare(expected, &two[name], &field(path, name), names, out);
            }
        }
        (Value::Array(one), Value::Array(two)) if one.len() == two.len() => {
            for (index, (expected, found)) in one.iter().zip(two).enumerate() {
                compare(expected, found, &format!("{path}[{index}]"), names, out);
            }
        }
        _ if expected != found => out.push(Mismatch {
            path: path.to_string(),
            expected: show(expected, names),
            found: show(found, names),
        }),
        _ => {}
    }
}

/// The value as text, with names in the place of IDs.
fn show(value: &Value, names: &Names) -> String {
    fn named(value: &Value, names: &Names) -> Value {
        let name = |text: &str| Uuid::parse_str(text).ok().and_then(|id| names.get(id));
        match value {
            Value::Object(map) => {
                let map = map.iter();
                Value::Object(map.map(|(k, v)| (k.clone(), named(v, names))).collect())
            }
            Value::Array(list) => list.iter().map(|value| named(value, names)).collect(),
            Value::String(text) => name(text).unwrap_or(text).into(),
            _ => value.clone(),
        }
    }
    named(value, names).to_string()
}

/// Where the values are that hold no others: as a pointer, and as [`compare`] names the place.
fn leaves(value: &Value) -> Vec<(String, String)> {
    let inside = |inner: &Value, name: &str, step: &dyn Fn(&str) -> String| {
        let leaves = leaves(inner).into_iter();
        let leaves = leaves.map(|(pointer, path)| (format!("/{name}{pointer}"), step(&path)));
        leaves.collect::<Vec<_>>()
    };
    let join = |step: &str, path: &str| match path {
        "" => step.to_string(),
        _ if path.starts_with('[') => format!("{step}{path}"),
        _ => format!("{step}.{path}"),
    };
    match value {
        Value::Object(map) if !map.is_empty() => {
            let fields = map.iter();
            let fields =
                fields.flat_map(|(name, inner)| inside(inner, name, &|path| join(name, path)));
            fields.collect()
        }
        Value::Array(list) if !list.is_empty() => {
            let elements = list.iter().enumerate().flat_map(|(index, inner)| {
                inside(inner, &index.to_string(), &|path| {
                    join(&format!("[{index}]"), path)
                })
            });
            elements.collect()
        }
        _ => vec![(String::new(), String::new())],
    }
}
