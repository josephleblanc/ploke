//! Every type node of a graph is used by an item of that graph, and every type that an item names is there.
//!
//! An item uses the types in its own fields and, through them, the types inside those.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use ploke_common::workspace_root;
use ploke_core::IdTrait;
use serde_json::Value;
use syn_parser::parser::CodeGraph;
use syn_parser::parser::nodes::{
    AnyTypeId, AssocConstNode, AssocTypeNode, ConstNode, EnumNode, FieldNode, FunctionNode,
    ImplNode, MethodNode, OrdinaryTypeUseId, ParamData, StaticNode, StructNode, TraitNode,
    TraitTypeSourceId, TypeAliasNode, TypeDefNode, UnionNode, VariantNode,
};
use syn_parser::parser::type_nodes::Bound;
use syn_parser::parser::types::{
    GenericParamKind, GenericParamNode, TypeNode, TypeWherePredicate, WherePredicate,
};
use syn_parser::{GraphAccess, ParsedCodeGraph};
use uuid::Uuid;

/// What names types in its own fields. Each struct is taken apart without `..`, so that a new field does not
/// compile until it is listed here. [`check_fields`] finds one that is listed as `_` and has a type.
trait NamesTypes {
    fn named_types(&self) -> Vec<AnyTypeId>;
}

/// The types that all of `$part` name, in one list.
macro_rules! types_in {
    ($($part:expr),* $(,)?) => {{
        let mut all: Vec<AnyTypeId> = Vec::new();
        $(all.extend($part.named_types());)*
        all
    }};
}

impl<T: NamesTypes> NamesTypes for Vec<T> {
    fn named_types(&self) -> Vec<AnyTypeId> {
        self.iter().flat_map(T::named_types).collect()
    }
}

impl<T: NamesTypes> NamesTypes for Option<T> {
    fn named_types(&self) -> Vec<AnyTypeId> {
        self.iter().flat_map(T::named_types).collect()
    }
}

impl NamesTypes for OrdinaryTypeUseId {
    fn named_types(&self) -> Vec<AnyTypeId> {
        vec![(*self).into()]
    }
}

impl NamesTypes for TraitTypeSourceId {
    fn named_types(&self) -> Vec<AnyTypeId> {
        vec![(*self).into()]
    }
}

impl NamesTypes for Bound {
    fn named_types(&self) -> Vec<AnyTypeId> {
        match self {
            Self::Trait(id) => id.named_types(),
            Self::Lifetime(_) | Self::Captures(_) => Vec::new(),
        }
    }
}

impl NamesTypes for CodeGraph {
    fn named_types(&self) -> Vec<AnyTypeId> {
        let Self {
            functions,
            defined_types,
            type_graph: _,
            impls,
            traits,
            relations: _,
            modules: _,
            consts,
            statics,
            macros: _,
            use_statements: _,
            macro_calls: _,
            foreign_types: _,
            unread_items: _,
        } = self;
        types_in![functions, defined_types, impls, traits, consts, statics]
    }
}

impl NamesTypes for TypeDefNode {
    fn named_types(&self) -> Vec<AnyTypeId> {
        match self {
            Self::Struct(node) => node.named_types(),
            Self::Enum(node) => node.named_types(),
            Self::TypeAlias(node) => node.named_types(),
            Self::Union(node) => node.named_types(),
        }
    }
}

impl NamesTypes for GenericParamNode {
    fn named_types(&self) -> Vec<AnyTypeId> {
        let Self { id: _, kind } = self;
        match kind {
            GenericParamKind::Type {
                name: _,
                bounds,
                default,
            } => types_in![bounds, default],
            GenericParamKind::Lifetime { name: _, bounds: _ } => Vec::new(),
            GenericParamKind::Const {
                name: _,
                type_id,
                default: _,
            } => type_id.named_types(),
        }
    }
}

impl NamesTypes for WherePredicate {
    fn named_types(&self) -> Vec<AnyTypeId> {
        match self {
            Self::Type(predicate) => predicate.named_types(),
            Self::Lifetime(_) => Vec::new(),
        }
    }
}

/// `names_types!(Node { with types } without { the others })`
macro_rules! names_types {
    ($($Node:ident { $($field:ident),* } without { $($other:ident),* })*) => {$(
        impl NamesTypes for $Node {
            fn named_types(&self) -> Vec<AnyTypeId> {
                let Self { $($field,)* $($other: _,)* } = self;
                types_in![$($field),*]
            }
        }
    )*};
}

names_types! {
    FunctionNode { parameters, return_type, generic_params, where_predicates }
        without {
            id, name, span, visibility, header, variadic, attributes, docstring, body, tracking_hash, cfgs
        }
    MethodNode { parameters, return_type, generic_params, where_predicates }
        without {
            id, name, span, visibility, header, variadic, attributes, docstring, body, tracking_hash, cfgs
        }
    ParamData { type_id } without { name, is_mutable, is_self }
    StructNode { fields, generic_params, where_predicates }
        without { id, name, span, visibility, attributes, docstring, tracking_hash, cfgs }
    UnionNode { fields, generic_params, where_predicates }
        without { id, name, span, visibility, attributes, docstring, tracking_hash, cfgs }
    EnumNode { variants, generic_params, where_predicates }
        without { id, name, span, visibility, attributes, docstring, tracking_hash, cfgs }
    VariantNode { fields } without { id, name, discriminant, attributes, cfgs }
    FieldNode { type_id } without { id, name, visibility, attributes, cfgs }
    TypeAliasNode { type_id, generic_params, where_predicates }
        without { id, name, span, visibility, attributes, docstring, tracking_hash, cfgs }
    TraitNode {
        methods, assoc_consts, assoc_types, generic_params, where_predicates, super_traits
    } without { id, name, span, visibility, is_unsafe, is_auto, attributes, docstring, tracking_hash, cfgs }
    ImplNode {
        self_type, trait_type, methods, assoc_consts, assoc_types, generic_params, where_predicates
    } without { id, span, is_negative, is_unsafe, attributes, docstring, cfgs }
    AssocConstNode { type_id }
        without { id, name, span, visibility, value, attributes, docstring, tracking_hash, cfgs }
    AssocTypeNode { bounds, type_id, generic_params, where_predicates }
        without { id, name, span, visibility, attributes, docstring, tracking_hash, cfgs }
    ConstNode { type_id }
        without { id, name, span, visibility, value, attributes, docstring, tracking_hash, cfgs }
    StaticNode { type_id }
        without {
            id, name, span, visibility, is_mutable, value, attributes, docstring, tracking_hash, cfgs
        }
    TypeWherePredicate { subject, bounds } without { binder }
}

/// Every UUID written in `value`.
fn uuids(value: &Value) -> HashSet<Uuid> {
    match value {
        Value::String(text) => Uuid::parse_str(text).into_iter().collect(),
        Value::Array(parts) => parts.iter().flat_map(uuids).collect(),
        Value::Object(parts) => parts.values().flat_map(uuids).collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) => HashSet::new(),
    }
}

/// Compares the walk below with all IDs in the serialized graph, which has every field.
fn check_fields(graph: &CodeGraph, place: &str) {
    let types: HashSet<Uuid> = graph.type_graph.iter().map(|n| n.id().uuid()).collect();
    let type_ids = |value: &Value| uuids(value).intersection(&types).copied().collect();

    let items = CodeGraph {
        type_graph: Vec::new(),
        ..graph.clone()
    };
    let written: HashSet<Uuid> = type_ids(&serde_json::to_value(&items).expect("JSON"));
    let named: HashSet<Uuid> = graph.named_types().iter().map(|id| id.uuid()).collect();
    let forgotten = written.difference(&named).count();
    assert_eq!(forgotten, 0, "{place}: types in fields listed as `_`");

    for node in &graph.type_graph {
        let value = serde_json::to_value(node).expect("JSON");
        let mut kinds = value.as_object().expect("one kind").values();
        let written: HashSet<Uuid> = type_ids(&kinds.next().expect("a node")["syntax"]);
        let children: HashSet<Uuid> = node.child_type_ids().iter().map(|id| id.uuid()).collect();
        let forgotten = written.difference(&children).count();
        assert_eq!(forgotten, 0, "{place}: `child_type_ids` of {node:?}");
    }
}

/// Follows the types from the items. Returns how many type nodes there are.
fn check_usage(graph: &CodeGraph, place: &str) -> usize {
    let nodes: HashMap<AnyTypeId, &TypeNode> =
        graph.type_graph.iter().map(|n| (n.id(), n)).collect();
    assert_eq!(nodes.len(), graph.type_graph.len(), "{place}: a type twice");
    let mut used = HashSet::new();
    let mut queue = graph.named_types();
    while let Some(id) = queue.pop() {
        if used.insert(id) {
            let node = nodes.get(&id);
            let node = node.unwrap_or_else(|| panic!("{place}: {id} is named and not there"));
            queue.extend(node.child_type_ids());
        }
    }
    let types = graph.type_graph.iter();
    let unused: Vec<_> = types.filter(|node| !used.contains(&node.id())).collect();
    assert!(
        unused.is_empty(),
        "{place}: no item uses {} of {} types, such as {:?}",
        unused.len(),
        nodes.len(),
        unused[0]
    );
    check_fields(graph, place);
    nodes.len()
}

/// The folders in and below `folder` that hold a package.
fn packages(folder: &Path) -> Vec<PathBuf> {
    let manifest = std::fs::read_to_string(folder.join("Cargo.toml"));
    let is_package = manifest.is_ok_and(|text| text.contains("[package]"));
    let mut found = Vec::new();
    if is_package {
        found.push(folder.to_path_buf());
    }
    for entry in std::fs::read_dir(folder).expect("a folder of fixtures") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            found.extend(packages(&path));
        }
    }
    found.sort();
    found
}

#[test]
fn each_type_of_a_fixture_is_used() {
    let tests = workspace_root().join("tests");
    let mut types = 0;
    for folder in ["fixture_crates", "fixture_workspace"] {
        for package in packages(&tests.join(folder)) {
            let place = package.display().to_string();
            let files = syn_parser::try_run_phases_and_resolve(&package);
            let files = files.unwrap_or_else(|error| panic!("{place}: {error}"));
            for file in &files.graphs {
                check_usage(&file.graph, &file.file_path.display().to_string());
            }
            let output = syn_parser::merge_parsed_files(files);
            let mut output = output.unwrap_or_else(|error| panic!("{place}: {error}"));
            let merged = output.extract_merged_graph().expect("a graph");
            types += check_usage(&merged.graph, &place);
        }
    }
    assert!(types > 1000, "only {types} types in all fixtures");
}

/// Types in each place that has some.
const EVERY_PLACE: &str = r#"
pub struct Fields<T: Clone = u8> where Vec<T>: Send { pub one: [T; 2] }
pub enum Variants<T: 'static> { Tuple(Box<T>), Named { two: &'static T } }
pub union Bits { pub three: u32, pub four: f32 }
pub type Alias<T> = Option<(T, i8)>;
pub const FIVE: i16 = { struct Inner(u128); 5 };
pub static SIX: &[i32] = &[];
pub fn seven<const N: usize>(eight: fn(i64) -> char) -> impl Iterator<Item = bool> { [].into_iter() }
pub trait Acts<T>: From<T> {
    const NINE: isize;
    type Made: Into<String>;
    fn ten<U: AsRef<str>>(&self, eleven: *const U) -> Self::Made;
}
impl<T> Acts<T> for Fields<T> where T: Copy {
    const NINE: isize = 9;
    type Made = <T as Iterator>::Item;
    fn ten<U: AsRef<str>>(&self, eleven: *const U) -> Self::Made { loop {} }
}
extern "C" { pub fn twelve(thirteen: u64); }
pub mod inner { pub fn fourteen(_: super::Bits) {} }
"#;

/// The graph of the package, once merged for all targets and once for a single one.
fn both_ways(package: &Path) -> [ParsedCodeGraph; 2] {
    let files = syn_parser::try_run_phases_and_resolve(package).expect("the package parses");
    let mut one = ParsedCodeGraph::merge_new(files.graphs.clone()).expect("one target");
    one.build_tree_and_prune().expect("a module tree");
    let mut all = syn_parser::merge_parsed_files(files).expect("the files merge");
    [all.extract_merged_graph().expect("a graph"), one]
}

#[test]
fn a_file_that_no_target_uses_leaves_no_types() {
    for edition in ["2015", "2021"] {
        let folder = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir(folder.path().join("src")).expect("src");
        let write = |file: &str, text: &str| {
            std::fs::write(folder.path().join(file), text).expect("a file");
        };
        let manifest =
            format!("[package]\nname = \"parts\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        write("Cargo.toml", &manifest);
        write("src/lib.rs", "pub mod used;\npub fn root(_: u8) {}\n");
        write("src/used.rs", EVERY_PLACE);

        let ids = |graph: &ParsedCodeGraph| -> BTreeSet<AnyTypeId> {
            graph.type_graph().iter().map(TypeNode::id).collect()
        };
        let without = both_ways(folder.path());
        write("src/stray.rs", EVERY_PLACE);
        let with = both_ways(folder.path());
        for (with, without) in with.iter().zip(&without) {
            assert!(ids(without).len() > 50, "{} types", ids(without).len());
            check_usage(&with.graph, edition);
            assert_eq!(ids(with), ids(without), "{edition}");
        }
    }
}
