//! Names are looked up as in rustc: for types, values and macros apart, and a name of the module itself hides
//! the same name from a glob import.

use ploke_core::IdTrait;
use syn_parser::parser::nodes::{AsAnyNodeId, GraphNode, ImportNode, TypeDefNode};
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::resolve::type_resolution_v2::{exports_of_library, resolve_types_of_trees};
use syn_parser::resolve::unresolved::outside::ExportTo;
use syn_parser::{GraphAccess, ParserOutput, try_run_phases_and_merge};

fn parse(text: &str) -> ParserOutput {
    parse_in("2021", text)
}

fn parse_in(edition: &str, text: &str) -> ParserOutput {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest = format!(
        "[package]\nname = \"names\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n\
         [dependencies]\ndep = \"1\"\n"
    );
    std::fs::create_dir(dir.path().join("src")).expect("folder");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), text).expect("source file");
    try_run_phases_and_merge(dir.path()).expect("the package parses")
}

/// The docs of the item that the only parameter of the function `go` is linked to.
fn parameter_of_go(text: &str) -> Option<String> {
    let output = parse(text);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types");
    let mut functions = graph.functions().iter();
    let go = functions.find(|node| node.name() == "go").expect("`go`");
    assert_eq!(go.parameters.len(), 1);
    let target = reports[0].relations.iter().find_map(|link| match link {
        TypeRelation::Ordinary { source, target }
            if source.uuid() == go.parameters[0].type_id.uuid() =>
        {
            Some(target.as_any())
        }
        _ => None,
    })?;
    let mut types = graph.defined_types().iter();
    let docs = match types.find(|node| node.any_id() == target).expect("a type") {
        TypeDefNode::Struct(node) => &node.docstring,
        TypeDefNode::Enum(node) => &node.docstring,
        TypeDefNode::TypeAlias(node) => &node.docstring,
        TypeDefNode::Union(node) => &node.docstring,
    };
    Some(docs.as_deref().expect("docs").trim().to_string())
}

/// The kinds of the items that the import of `path` is linked to.
fn kinds_through(output: &ParserOutput, path: &str) -> Vec<&'static str> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut imports = graph.use_statements().iter();
    let is_wanted = |import: &&ImportNode| import.source_path().join("::") == path;
    let import = imports.find(is_wanted).expect("the import").id;
    let links = output.module_trees[0].tree_relations().iter();
    let mut kinds: Vec<_> = links
        .filter_map(|link| match link.rel() {
            SyntacticRelation::ImportedBy { source, target } if *target == import => {
                let id = source.as_any();
                let is_function = graph.functions().iter().any(|node| node.id.as_any() == id);
                let is_module = graph.modules().iter().any(|node| node.id.as_any() == id);
                Some(match (is_function, is_module) {
                    (true, _) => "function",
                    (_, true) => "module",
                    _ => "other",
                })
            }
            _ => None,
        })
        .collect();
    kinds.sort();
    kinds
}

// `Error(..)` is a type and a value, and the enum is only a type.
#[test]
fn a_type_hides_a_glob_struct_that_is_also_a_value() {
    for own in [
        "enum Error { Bad }",
        "struct Error { a: u8 }",
        "type Error = u8;",
    ] {
        let text = format!(
            "/// glob\npub struct Error(pub String);\n\
             pub mod parse {{ use super::*;\n/// own\npub {own}\npub fn go(_: Error) {{}} }}"
        );
        assert_eq!(parameter_of_go(&text).as_deref(), Some("own"), "{own}");
    }
}

#[test]
fn an_import_hides_a_glob_struct_that_is_also_a_value() {
    let text = "pub mod x {\n/// named\npub enum Kind { A } }\n\
                pub mod y {\n/// glob\npub struct Kind(pub u8); }\n\
                pub mod a { use crate::x::Kind; use crate::y::*; pub fn go(_: Kind) {} }";
    assert_eq!(parameter_of_go(text).as_deref(), Some("named"));
}

#[test]
fn an_import_brings_in_the_module_and_the_function_of_its_name() {
    let output = parse(
        "pub mod ns { pub mod dot { pub struct Point; } pub fn dot() {} }\n\
         pub mod user { use crate::ns::dot; pub fn go(_: dot::Point) { dot() } }",
    );
    let found = kinds_through(&output, "crate::ns::dot");
    assert_eq!(found, ["function", "module"]);
}

// As in `crossterm` and `jni`.
#[test]
fn an_import_does_not_bring_in_what_it_may_not_see() {
    let output = parse(
        "pub mod net { mod connect { pub fn connect() {} } pub use self::connect::*; }\n\
         pub mod user { use crate::net::connect; pub fn go() { connect() } }",
    );
    let found = kinds_through(&output, "crate::net::connect");
    assert_eq!(found, ["function"]);
}

#[test]
fn a_glob_import_does_not_bring_in_impls() {
    let output = parse(
        "pub mod a { pub fn one() {} pub struct Lamp; impl Lamp {} }\n\
         pub mod user { use crate::a::*; }",
    );
    // The struct and the function.
    let found = kinds_through(&output, "crate::a");
    assert_eq!(found, ["function", "other"]);
}

// `dot` first seems to be only a function, until the glob import in `ns` is linked. Meanwhile it must not lead
// to the module in `other`.
#[test]
fn a_half_linked_import_does_not_lead_to_a_wrong_item() {
    let text = "pub mod ns { pub fn dot() {} pub use inner::*;\n\
                pub mod inner { pub mod dot {\n/// right\npub struct Point; } } }\n\
                pub mod other { pub mod dot {\n/// wrong\npub struct Point; } }\n\
                pub mod user { use crate::ns::dot; use crate::other::*; use self::dot::Point;\n\
                pub fn go(_: Point) { dot() } }";
    assert_eq!(parameter_of_go(text).as_deref(), Some("right"));
    let glob = text.replace("self::dot::Point", "self::dot::*");
    assert_eq!(parameter_of_go(&glob).as_deref(), Some("right"));
}

// In `zvariant`: `use super::*; pub use serialize::serialize_optional as serialize;`.
#[test]
fn an_import_does_not_hide_the_module_that_its_path_goes_through() {
    let text = "pub mod inner { pub mod error {\n/// kind\npub struct Kind; pub fn error() {} } }\n\
                pub mod user { use crate::inner::*; pub use error::error;\n\
                pub fn go(_: error::Kind) { error() } }";
    assert_eq!(kinds_through(&parse(text), "error::error"), ["function"]);
    assert_eq!(parameter_of_go(text).as_deref(), Some("kind"));
}

// In `h2`: `Config` is only a type, so a value of that name could still come from the glob import. The import
// there is not linked at first, and must not count as such a value.
#[test]
fn an_import_that_is_not_linked_yet_is_not_a_target() {
    let text = "pub mod proto { mod connection {\n/// outer\npub struct Config { a: u8 } }\n\
                mod streams { mod inner { use super::Config; pub fn go(_: Config) {} }\n\
                use crate::proto::*;\n/// inner\npub struct Config { b: u8 } }\n\
                pub use self::connection::Config; }";
    assert_eq!(parameter_of_go(text).as_deref(), Some("inner"));
}

/// `use a::{self as b}` brings the module `a`, as `use a::{self}` does, and its path is `a`.
#[test]
fn self_with_another_name_is_an_import_of_the_module() {
    let text = "pub mod outer { pub mod inner {} pub fn inner() {} }\n\
                use outer::inner::{self as other};\n";
    for edition in ["2015", "2021"] {
        let output = parse_in(edition, text);
        let graph = output.merged_graph.as_ref().expect("a graph");
        let [import] = graph.use_statements() else {
            panic!("one import");
        };
        assert_eq!(import.source_path().join("::"), "outer::inner");
        assert_eq!(import.visible_name, "other");
        assert_eq!(import.original_name.as_deref(), Some("inner"));
        assert!(import.is_self_import);
        assert!(kinds_through(&output, "outer::inner").contains(&"module"));
    }
}

/// The kinds of the items that the import with the visible name `name` is linked to, or why there are none.
fn import_named(output: &ParserOutput, name: &str) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut imports = graph.use_statements().iter();
    let import = imports.find(|import| import.visible_name == name);
    let import = import.expect("the import").id;
    let tree = &output.module_trees[0];
    let links = tree.tree_relations().iter();
    let mut found: Vec<_> = links
        .filter_map(|link| match link.rel() {
            SyntacticRelation::ImportedBy { source, target } if *target == import => {
                let item = graph.find_node_unique(source.as_any()).expect("the item");
                Some(format!("{:?}", item.kind()))
            }
            _ => None,
        })
        .collect();
    let gaps = tree.unresolved_imports().iter();
    let gaps = gaps.filter(|gap| gap.import == import);
    found.extend(gaps.map(|gap| gap.cause.label().to_string()));
    found.sort();
    found
}

/// `self` in braces brings in what the path before it is as a type or module: a module, an enum or a trait. For
/// anything else, rustc has an error.
#[test]
fn self_in_braces_brings_in_no_function() {
    let cases = [
        ("mod b { pub struct X; } pub fn b() {}", "Module"),
        ("enum b { V } pub fn b() {}", "Enum"),
        ("trait b {} pub fn b() {}", "Trait"),
        ("use crate::other as b; pub fn b() {}", "Import"),
        ("struct b;", "other kind"),
        ("type b = u8;", "other kind"),
        ("fn b() {}", "other kind"),
        ("use crate::other_fn as b;", "through import"),
    ];
    for (item, expected) in cases {
        for (written, name) in [("self", "b"), ("self as c", "c")] {
            for edition in ["2015", "2021"] {
                let text = format!(
                    "pub mod other {{}} pub fn other_fn() {{}}\npub mod a {{ pub {item} }}\n\
                     pub mod user {{ use crate::a::b::{{{written}}}; }}"
                );
                let output = parse_in(edition, &text);
                let import = match (name, expected) {
                    // `a` has an import with the name `b` too.
                    ("b", "Import" | "through import") => continue,
                    _ => import_named(&output, name),
                };
                assert_eq!(import, [expected], "{item} {written} {edition}");
            }
        }
    }
}

#[test]
fn self_in_braces_leads_to_the_types_of_the_module() {
    for (written, name) in [("self", "b"), ("self as c", "c")] {
        let text = format!(
            "pub mod a {{ pub mod b {{\n/// right\npub struct X; }} pub fn b() {{}} }}\n\
             pub mod user {{ use crate::a::b::{{{written}}}; pub fn go(_: {name}::X) {{}} }}"
        );
        assert_eq!(parameter_of_go(&text).as_deref(), Some("right"));
    }
    let text = "pub mod a {\n/// right\npub enum E { V } }\n\
                pub mod user { use crate::a::E::{self as F, V}; pub fn go(_: F) {} }";
    assert_eq!(parameter_of_go(text).as_deref(), Some("right"));
}

/// Nor does it bring in the `macro_rules!` that a path of one name would mean.
#[test]
fn self_in_braces_brings_in_no_macro() {
    let text = "pub mod o { pub mod dot {} }\n\
                pub mod m { macro_rules! dot { () => {} }\nuse crate::o::*; pub use dot::{self}; }";
    assert_eq!(import_named(&parse(text), "dot"), ["Module"]);
}

/// From another crate, `{self}` cannot be a macro or a function. So it hides a module from a glob import, and does
/// not hide a function.
#[test]
fn self_in_braces_from_another_crate_is_a_module() {
    let text = "pub mod o { pub mod fmt {\n/// wrong\npub struct X; } pub fn fmt() {} }\n\
                pub mod user { use dep::fmt::{self}; use crate::o::*; pub fn go(_: fmt::X) {}\n\
                pub mod inner { use super::fmt as show; } }";
    assert_eq!(parameter_of_go(text), None);
    assert_eq!(import_named(&parse(text), "show"), ["Function", "Import"]);
}

/// What each import is linked to: the item and the variants, sorted. An import says where it is.
fn names_through(output: &ParserOutput) -> std::collections::BTreeMap<String, Vec<String>> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut names = std::collections::HashMap::new();
    for node in graph.defined_types() {
        names.insert(node.any_id(), node.name().to_string());
        if let TypeDefNode::Enum(node) = node {
            let variants = node.variants.iter();
            names.extend(variants.map(|v| (v.id.into(), format!("{}::{}", node.name, v.name))));
        }
    }
    let home = |id| {
        let mut modules = graph.modules().iter();
        let home = modules.find(|module| module.items().is_some_and(|items| items.contains(&id)));
        home.expect("a module").path.join("::")
    };
    for node in graph.use_statements() {
        let name = format!(
            "{} in {}",
            node.source_path().join("::"),
            home(node.id.into())
        );
        names.insert(node.id.as_any(), name);
    }
    let mut found = std::collections::BTreeMap::new();
    for link in output.module_trees[0].tree_relations() {
        let (source, target) = match link.rel() {
            SyntacticRelation::ImportedBy { source, target } => (source.as_any(), target),
            SyntacticRelation::VariantImportedBy { source, target } => ((*source).into(), target),
            _ => continue,
        };
        let links: &mut Vec<_> = found.entry(names[&target.as_any()].clone()).or_default();
        links.push(names[&source].clone());
        links.sort();
    }
    found
}

#[test]
fn an_import_of_a_variant_leads_to_the_variant() {
    let output = parse(
        "pub enum Mode { Off, Dim { level: u8 } }\n\
         pub mod a { pub use crate::Mode::Off; }\n\
         pub mod b { use crate::a::Off as Dark; }\n\
         pub mod c { pub use crate::Mode; }\n\
         pub mod d { use crate::c::Mode::{self, Dim}; use crate::Mode::Missing; }",
    );
    let found = names_through(&output);
    let expected = [
        ("crate::Mode in crate::c", "Mode"),
        ("crate::Mode::Off in crate::a", "Mode::Off"),
        ("crate::a::Off in crate::b", "crate::Mode::Off in crate::a"),
        ("crate::c::Mode in crate::d", "crate::Mode in crate::c"),
        ("crate::c::Mode::Dim in crate::d", "Mode::Dim"),
    ];
    let expected = expected.map(|(name, link)| (name.to_string(), vec![link.to_string()]));
    assert_eq!(found, expected.into());
    let unresolved = output.module_trees[0].unresolved_imports();
    let causes: Vec<_> = unresolved
        .iter()
        .map(|import| import.cause.label())
        .collect();
    assert_eq!(causes, ["inside item"], "`Missing`");
}

#[test]
fn a_glob_import_of_an_enum_brings_in_its_variants() {
    let output = parse(
        "pub enum Mode { Off, Dim(u8) }\n\
         pub mod a { pub use crate::Mode::*; }\n\
         pub mod b { use crate::a::Off; }",
    );
    let found = names_through(&output);
    assert_eq!(
        found["crate::Mode in crate::a"],
        ["Mode", "Mode::Dim", "Mode::Off"]
    );
    assert_eq!(found["crate::a::Off in crate::b"], ["Mode::Off"]);
}

// A variant is a type to the lookup, though it cannot stand in place of one.
#[test]
fn an_imported_variant_hides_a_glob_struct_of_its_name() {
    let text = "pub enum Mode { Off(u8) }\npub mod x {\n/// glob\npub struct Off; }\n\
                pub mod a { use crate::Mode::Off; use crate::x::*; pub fn go(_: Off) {} }";
    assert_eq!(
        parameter_of_go(text),
        None,
        "an error in rustc: `Off` is no type"
    );
}

/// In edition 2015 a path starts at the root, and a package is there only by `extern crate`. So a name that the root has from a glob
/// alone is that of the glob, also if Cargo gives a package that name (rustc ran it: `p00_root_glob_*` in
/// `tests/rustc_reach/fool.txt`).
#[test]
fn a_glob_of_the_root_comes_before_a_package_in_edition_2015() {
    let line = "extern crate dep;";
    for (edition, head, path, expected) in [
        ("2015", "", "dep::T", vec!["first::dep::T"]),
        ("2015", "", "::dep::T", vec!["first::dep::T"]),
        ("2015", line, "dep::T", vec!["dep::T"]),
        ("2015", "", "std::T", vec!["std::T"]),
        ("2015", "", "core::T", vec!["first::core::T"]),
        ("2015", "#![no_std]", "core::T", vec!["core::T"]),
        ("2015", "#![no_std]", "std::T", vec!["first::std::T"]),
        (
            "2015",
            "#![cfg_attr(unix, allow(unused))]",
            "std::T",
            vec!["std::T"],
        ),
        (
            "2015",
            "#![cfg_attr(test, no_std)]",
            "std::T",
            vec!["first::std::T", "std::T"],
        ),
        (
            "2015",
            "#![cfg_attr(test, no_std)]",
            "core::T",
            vec!["core::T", "first::core::T"],
        ),
        ("2021", "", "::dep::T", vec!["dep::T"]),
        ("2021", "", "::core::T", vec!["core::T"]),
    ] {
        let text = format!(
            "{head} extern crate first; use first::*; pub mod user {{ pub use {path} as Mine; }}"
        );
        let output = parse_in(edition, &text);
        let graph = output.merged_graph.as_ref().expect("a graph");
        let exports = exports_of_library(graph, &output.module_trees).expect("exports");
        let names = exports.expect("a library").names;
        let found = names.into_iter().filter(|export| export.name == "Mine");
        let found: Vec<_> = found
            .map(|export| match export.to {
                ExportTo::Outside(path) => path.join("::"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(found, expected, "{edition} {head} {path}");
    }
}
