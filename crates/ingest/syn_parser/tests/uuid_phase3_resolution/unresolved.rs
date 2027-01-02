//! Every `use`, type path and macro call that is not linked is reported with its cause.

use std::collections::BTreeMap;

use syn_parser::parser::nodes::{AsAnyNodeId, CallPlace, MacroCallOwner, TypeDefNode};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::parser::types::{GenericParamKind, GenericParamNode};
use syn_parser::{GraphAccess, ParsedCodeGraph, resolve::module_tree::ModuleTree};

fn parse(edition: &str, files: &[(&str, &str)]) -> (ParsedCodeGraph, ModuleTree) {
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest = format!(
        "[package]\nname = \"gaps\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n\
         [dependencies]\nother-crate = \"1\"\nother-crate-b = \"1\"\n[dev-dependencies]\ntest-tool = \"1\"\n\
         [target.'cfg(unix)'.dependencies]\nonly-unix = \"1\"\n"
    );
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (name, text) in files {
        let file = dir.path().join("src").join(name);
        std::fs::create_dir_all(file.parent().expect("src")).expect("folder");
        std::fs::write(file, text).expect("source");
    }
    let mut output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
    let tree = output.extract_module_trees().remove(0);
    (output.extract_merged_graph().expect("a graph"), tree)
}

/// The cause for each path, as a label.
fn causes(graph: &ParsedCodeGraph, tree: &ModuleTree) -> BTreeMap<String, &'static str> {
    let mut found = BTreeMap::new();
    for unresolved in tree.unresolved_imports() {
        let import = graph.use_statements().iter();
        let import = import
            .filter(|import| import.id == unresolved.import)
            .collect::<Vec<_>>();
        let path = import[0].source_path().join("::");
        found.insert(format!("use {path}"), unresolved.cause.label());
    }
    let report = crate::common::type_report(graph, tree);
    for unresolved in &report.unresolved {
        found.insert(unresolved.path.join("::"), unresolved.cause.label());
    }
    found
}

/// The names that the glob import of `path` brings in.
fn through_glob(graph: &ParsedCodeGraph, tree: &ModuleTree, path: &str) -> Vec<String> {
    let mut globs = graph
        .use_statements()
        .iter()
        .filter(|import| import.is_glob);
    let glob = globs.find(|import| import.source_path.join("::") == path);
    let glob = glob.expect("the import").id;
    let links = tree.tree_relations().iter();
    let mut names: Vec<_> = links
        .filter_map(|link| match link.rel() {
            SyntacticRelation::ImportedBy { source, target } if *target == glob => {
                let item = graph.find_node_unique(source.as_any()).expect("the item");
                Some(item.name().to_string())
            }
            _ => None,
        })
        .collect();
    names.sort();
    names
}

#[test]
fn every_gap_has_a_cause() {
    let lib = r#"
mod made { other_crate::make!(); }
mod plain { pub struct Real; pub enum Pick { One } pub fn act() {} }
pub mod tree { pub mod branch { pub struct Leaf; } }
pub mod other_crate_b { pub struct Same; }
mod user { use crate::other_crate_b; }

use made::Made;
use other_crate::Thing;
use test_tool::Tool;
use plain::Real;
use plain::Pick::Two;
use plain::Absent;
use tree::branch;
pub use std::fmt::Debug;

pub trait Shape { type Unit; fn unit(&self) -> Self::Unit; }
pub struct Uses<T: Shape + Clone + Debug> {
    real: Real,
    leaf: branch::Leaf,
    built_in: u8,
    prelude: Option<Thing>,
    projection: T::Unit,
    of_a_missing_trait: T::Item,
    made: Made,
    function: plain::act,
    nothing: Nowhere,
}
pub struct Sized<const N: usize>;
pub fn sized<const N: usize>(_: Sized<N>) {}
pub fn other<T: Shape>(_: T::Other) {}
"#;
    let (graph, tree) = parse("2021", &[("lib.rs", lib)]);
    let expected = [
        ("Clone", "other crate"),
        ("Debug", "other crate"),
        ("Made", "macro?"),
        ("N", "const parameter"),
        ("Nowhere", "not found"),
        ("Option", "other crate"),
        ("Self", "trait `Self`"),
        ("T::Item", "trait without link"),
        ("T::Other", "no such associated type"),
        ("Thing", "other crate"),
        ("plain::act", "other kind"),
        ("u8", "builtin"),
        ("usize", "builtin"),
        ("use made::Made", "macro?"),
        ("use other_crate::Thing", "other crate"),
        ("use plain::Absent", "not found"),
        ("use plain::Pick::Two", "inside item"),
        ("use std::fmt::Debug", "other crate"),
        ("use test_tool::Tool", "other crate"),
    ];
    let expected = expected.map(|(path, cause)| (path.to_string(), cause));
    assert_eq!(causes(&graph, &tree), BTreeMap::from(expected));
}

#[test]
fn macro_calls_are_recorded_where_items_can_stand() {
    let lib = r#"
mod file;
outer! {}
#[cfg(windows)] never!();
pub struct S;
impl S { in_impl!(); }
pub trait T { in_trait!(); }
pub fn f() { statement!(); statement! {} }
const _: () = { #[wasm_bindgen] extern "C" { fn js(); } };
"#;
    for edition in ["2015", "2021"] {
        let files = [("lib.rs", lib), ("file.rs", "some::in_file!();\n")];
        let (graph, _) = parse(edition, &files);
        let mut calls: Vec<_> = graph
            .macro_calls()
            .iter()
            .map(|call| {
                let owner = match call.place {
                    CallPlace::Items(owner)
                    | CallPlace::Derive { owner, .. }
                    | CallPlace::Attribute { owner, .. } => match owner {
                        MacroCallOwner::Module(id) => {
                            graph.get_module_checked(id).unwrap().name.as_str()
                        }
                        MacroCallOwner::Impl(_) => "impl",
                        MacroCallOwner::Trait(_) => "trait",
                        MacroCallOwner::Initializer(_) => "const",
                        MacroCallOwner::Code(_) => "code",
                    },
                    CallPlace::Type { .. } => "type",
                };
                format!("{} in {owner}", call.path.join("::"))
            })
            .collect();
        calls.sort();
        let expected = [
            "in_impl in impl",
            "in_trait in trait",
            "outer in crate",
            "some::in_file in file",
            "wasm_bindgen in const",
        ];
        assert_eq!(calls, expected, "edition {edition}");
    }
}

#[test]
fn both_editions_have_the_same_generic_parameters() {
    let lib = r#"
pub trait Bound<'a> {}
pub struct Uses<'a, 'b: 'a, T: Bound<'a> + ?Sized, U = Vec<u8>, const N: usize = 3>(&'a T, &'b [U; N]);
pub trait Act<T: Clone> { fn act<U: Into<T>>(&self, value: U); }
impl<T: Clone> Act<T> for Vec<T> { fn act<U: Into<T>>(&self, value: U) {} }
pub fn free<F: Fn(u8) -> u8>(f: F) {}
"#;
    let params = |edition| {
        let (graph, tree) = parse(edition, &[("lib.rs", lib)]);
        assert!(!causes(&graph, &tree).contains_key("T"), "{edition}");
        let name = |param: &GenericParamNode| match &param.kind {
            GenericParamKind::Type {
                name,
                bounds,
                lifetimes: _,
                default,
            } => {
                format!(
                    "{name} with {} bounds, default: {}",
                    bounds.len(),
                    default.is_some()
                )
            }
            GenericParamKind::Lifetime { name, bounds } => format!("'{name}: {bounds:?}"),
            GenericParamKind::Const { name, .. } => format!("const {name}"),
        };
        let mut found = Vec::new();
        for node in graph.functions() {
            found.extend(node.generic_params.iter().map(name));
        }
        for node in graph.traits() {
            found.extend(node.generic_params.iter().map(name));
            let methods = node.methods.iter();
            found.extend(methods.flat_map(|method| &method.generic_params).map(name));
        }
        for node in graph.impls() {
            found.extend(node.generic_params.iter().map(name));
            let methods = node.methods.iter();
            found.extend(methods.flat_map(|method| &method.generic_params).map(name));
        }
        for node in graph.defined_types() {
            if let TypeDefNode::Struct(node) = node {
                found.extend(node.generic_params.iter().map(name));
            }
        }
        found
    };
    let expected = params("2021");
    assert_eq!(expected.len(), 11);
    assert_eq!(params("2015"), expected);
}

#[test]
fn an_item_of_another_target_is_reported_once() {
    let files = [
        ("lib.rs", "pub fn library(a: Nowhere) {}\n"),
        ("main.rs", "fn program(a: Nothing) {}\nfn main() {}\n"),
    ];
    let dir = tempfile::tempdir().expect("temporary folder");
    std::fs::create_dir(dir.path().join("src")).expect("src");
    let manifest = "[package]\nname = \"gaps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (name, text) in files {
        std::fs::write(dir.path().join("src").join(name), text).expect("source");
    }
    let mut output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
    let graph = output.extract_merged_graph().expect("a graph");
    let mut paths: Vec<_> = output
        .extract_module_trees()
        .iter()
        .flat_map(|tree| causes(&graph, tree).into_keys())
        .collect();
    paths.sort();
    assert_eq!(paths, ["Nothing", "Nowhere"]);
}

#[test]
fn a_type_path_follows_file_modules_and_prefers_local_names() {
    let lib = r#"
mod file;
mod other_crate { pub struct Local; }
pub struct Uses(file::InFile, file::nested::Deep, other_crate::Local);
"#;
    let file = "pub struct InFile;\npub mod nested { pub struct Deep; }\n";
    let (graph, tree) = parse("2021", &[("lib.rs", lib), ("file.rs", file)]);
    assert_eq!(causes(&graph, &tree), BTreeMap::new());
}

#[test]
fn macros_bounds_and_empty_globs_are_not_silent() {
    let lib = r#"
pub mod made { make!(); }
pub mod nothing {}
pub mod private { fn hidden() {} }
use crate::made::*;
use crate::nothing::*;
use crate::private::*;
use ::other_crate::First;
use ::std::fmt::Write;
use only_unix::Second;
use gaps::Third;
pub struct Uses { a: ty_macro!(u8), b: ::other_crate::Fourth }
pub fn takes<T: ::std::fmt::Display>(items: impl Iterator<Item: Missing + Clone>) {}
"#;
    let expected = [
        ("::other_crate::Fourth", "other crate"),
        ("Clone", "other crate"),
        ("Iterator", "other crate"),
        ("Missing", "glob?"),
        ("::std::fmt::Display", "other crate"),
        ("ty_macro!", "macro"),
        ("use ::other_crate::First", "other crate"),
        ("use ::std::fmt::Write", "other crate"),
        ("use crate::made", "macro?"),
        ("use gaps::Third", "other crate"),
        ("use only_unix::Second", "other crate"),
    ];
    let expected = expected.map(|(path, cause)| (path.to_string(), cause));
    let (graph, tree) = parse("2021", &[("lib.rs", lib)]);
    assert_eq!(causes(&graph, &tree), BTreeMap::from(expected));
}

#[test]
fn a_leading_colon_means_another_crate_except_in_edition_2015() {
    let lib = "pub mod inner { pub struct Own; pub trait Act {} }\n\
               pub mod user { pub struct Uses<T: ::inner::Act>(::inner::Own, T); }\n";
    let (graph, tree) = parse("2015", &[("lib.rs", lib)]);
    assert_eq!(causes(&graph, &tree), BTreeMap::new());
    let (graph, tree) = parse("2021", &[("lib.rs", lib)]);
    let expected = [
        ("::inner::Own", "other crate"),
        ("::inner::Act", "other crate"),
    ];
    let expected = expected.map(|(path, cause)| (path.to_string(), cause));
    assert_eq!(causes(&graph, &tree), BTreeMap::from(expected));
}

#[test]
fn an_import_path_goes_through_file_modules() {
    let lib = "mod outer;\npub use crate::outer::deep;\nuse crate::outer::deep::*;\nuse outer::deep::Kept as Again;\n";
    // The function `deep` has the name of the module it is in.
    let outer = "pub mod deep;\npub use deep::deep;\npub mod plain;\n";
    let deep =
        "pub struct Kept;\npub fn deep() {}\nuse crate::outer::plain;\nuse super::plain::*;\n";
    let files = [
        ("lib.rs", lib),
        ("outer.rs", outer),
        ("outer/deep.rs", deep),
        ("outer/plain.rs", "pub struct Inner;\n"),
    ];
    let (graph, tree) = parse("2021", &files);
    assert_eq!(causes(&graph, &tree), BTreeMap::new());
    let from_deep = through_glob(&graph, &tree, "crate::outer::deep");
    assert_eq!(from_deep, ["Kept", "deep"]);
    assert_eq!(through_glob(&graph, &tree, "super::plain"), ["Inner"]);
}

#[test]
fn a_glob_brings_in_what_the_importing_module_may_see() {
    let lib = r#"
mod home {
    struct Private;
    pub(self) struct Own;
    pub(super) struct Above;
    pub(in crate::home) struct Within;
    pub(crate) struct Everywhere;
    use std::fmt::Debug;
    mod tests {
        mod deeper { use crate::home::*; }
        use super::*;
        fn check(a: Private, b: Own) {}
    }
}
mod other { use super::home::*; }
"#;
    let (graph, tree) = parse("2021", &[("lib.rs", lib)]);
    let all = [
        "Above",
        "Debug",
        "Everywhere",
        "Own",
        "Private",
        "Within",
        "tests",
    ];
    assert_eq!(through_glob(&graph, &tree, "super"), all);
    assert_eq!(through_glob(&graph, &tree, "crate::home"), all);
    assert_eq!(
        through_glob(&graph, &tree, "super::home"),
        ["Above", "Everywhere"]
    );
    let expected = BTreeMap::from([("use std::fmt::Debug".to_string(), "other crate")]);
    assert_eq!(causes(&graph, &tree), expected);
}

// rustc accepts all of these. The module after `in` is always one that the item is in.
#[test]
fn a_restricted_item_does_not_need_a_public_path() {
    let below = |name: &str| format!("mod t {{ use {name}::*; fn check(a: W) {{}} }}");
    let super_module = format!(
        "mod a {{ pub(super) mod b {{ pub(in crate::a::b) struct W; {} }} }}",
        below("super")
    );
    let same_name = format!(
        "mod home {{ pub(in crate::home) struct W; pub fn home() {{}} {} }}\npub use home::home;",
        below("super")
    );
    let relative = format!(
        "mod a {{ mod b {{ pub(in super::super) struct W; {} }} }}",
        below("super")
    );
    for lib in [super_module, same_name, relative] {
        let (graph, tree) = parse("2021", &[("lib.rs", &lib)]);
        let names = through_glob(&graph, &tree, "super");
        assert!(names.contains(&"W".to_string()), "{lib}: {names:?}");
        assert_eq!(causes(&graph, &tree), BTreeMap::new(), "{lib}");
    }

    let inner = format!(
        "mod inner {{ pub(in crate::imp::inner) struct W; {} }}",
        below("super")
    );
    let files = [("lib.rs", "#[path = \"x.rs\"]\nmod imp;"), ("x.rs", &inner)];
    let (graph, tree) = parse("2021", &files);
    assert_eq!(through_glob(&graph, &tree, "super"), ["W", "t"]);
}

#[test]
fn a_module_visible_above_can_be_imported_through() {
    let lib = "mod a { pub(super) mod b { pub struct Lamp; } }\nuse a::b::Lamp;\nuse a::b;\nfn f(l: Lamp, m: b::Lamp) {}";
    let (graph, tree) = parse("2021", &[("lib.rs", lib)]);
    assert_eq!(causes(&graph, &tree), BTreeMap::new());
}

#[test]
fn a_glob_reads_a_module_mounted_with_a_path_attribute() {
    let files = [
        (
            "lib.rs",
            "#[path = \"x.rs\"]\nmod imp;\nuse imp::*;\nfn f(p: P) {}",
        ),
        ("x.rs", "pub struct P;"),
    ];
    let (graph, tree) = parse("2021", &files);
    assert_eq!(through_glob(&graph, &tree, "imp"), ["P"]);
    assert_eq!(causes(&graph, &tree), BTreeMap::new());
}

/// Else no wrong name in a module with an `#[instrument]` would be told. A block that is not in the graph is an excuse.
#[test]
fn an_attribute_on_a_known_item_excuses_no_name() {
    let lib = r#"
mod plain { #[other_crate::wrap] pub fn act() {} pub struct Real; }
mod block { #[other_crate::wrap] extern "C" { fn act(); } }
use plain::{Real, Absent};
use block::Hidden;
"#;
    let (graph, tree) = parse("2021", &[("lib.rs", lib)]);
    assert_eq!(graph.macro_calls().len(), 2);
    let expected = [
        ("use block::Hidden", "macro?"),
        ("use plain::Absent", "not found"),
    ];
    let expected = expected.map(|(path, cause)| (path.to_string(), cause));
    assert_eq!(causes(&graph, &tree), BTreeMap::from(expected));
}

/// A name that a `use` below a glob import names is known, also if the module has other glob imports: rustc refuses code
/// where two of them give different things. A macro can still hide it.
#[test]
fn a_named_import_behind_a_glob_import_is_known() {
    let lib = "
use other_crate::*;
use std::{fmt, path::PathBuf};
use other_crate_b::Named;
pub mod below { use super::*;
    pub fn path(_: PathBuf, _: fmt::Error, _: Named, _: Nobody) {}
    pub mod again { use super::*; use super::PathBuf as Same; pub fn deep(_: fmt::Result, _: Same) {} }
}
pub mod hidden { use super::*; other_crate::make!(); pub fn made(_: std::fmt::Write, _: PathBuf) {} }
";
    // In edition 2015 a package is a name of the root only by such a line.
    let lines = "extern crate other_crate; extern crate other_crate_b;";
    for (edition, lines) in [("2015", lines), ("2018", ""), ("2021", "")] {
        let (graph, tree) = parse(edition, &[("lib.rs", &format!("{lines}{lib}"))]);
        let report = crate::common::type_report(&graph, &tree);
        let mut found: Vec<_> = report
            .unresolved
            .iter()
            .map(|name| (name.path.join("::"), name.cause.label(), name.outside.len()))
            .collect();
        found.sort();
        let expected = [
            ("Named", "other crate", 1),
            ("Nobody", "glob?", 1),
            ("PathBuf", "macro?", 0),
            ("PathBuf", "other crate", 0),
            ("Same", "other crate", 0),
            ("fmt::Error", "other crate", 0),
            ("fmt::Result", "other crate", 0),
            // `other_crate` can have a `std` too, and what a glob import brings comes before the names of packages.
            ("std::fmt::Write", "other crate", 2),
        ];
        let expected = expected.map(|(name, cause, outside)| (name.to_string(), cause, outside));
        assert_eq!(found, expected, "{edition}");
    }
}

/// Without `extern crate other_crate_b;` the name is not that of the package in edition 2015: `other_crate` has to have it.
#[test]
fn in_edition_2015_a_name_without_a_line_is_that_of_the_glob() {
    let lib = "extern crate other_crate; use other_crate::*; use other_crate_b::Named; pub fn go(_: Named) {}";
    for (edition, cause, path) in [
        ("2015", "glob?", "other_crate::other_crate_b::Named"),
        ("2018", "other crate", "other_crate_b::Named"),
    ] {
        let (graph, tree) = parse(edition, &[("lib.rs", lib)]);
        let report = crate::common::type_report(&graph, &tree);
        let [name] = &report.unresolved[..] else {
            panic!("one name");
        };
        let outside: Vec<_> = name.outside.iter().map(|path| path.join("::")).collect();
        assert_eq!(
            (name.cause.label(), outside),
            (cause, vec![path.to_string()]),
            "{edition}"
        );
    }
}
