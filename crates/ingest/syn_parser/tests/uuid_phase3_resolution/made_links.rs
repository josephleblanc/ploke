//! Names in the items that macro calls make, and names of these items.

use std::collections::BTreeSet;

use syn_parser::parser::graph::GraphNode as _;
use syn_parser::parser::nodes::AsAnyNodeId;
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::parser::types::TypeNode;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::{GraphAccess, try_run_phases_and_merge};

/// The links of the types and imports of the package `app`, as `path -> docs or name of the target`, and the causes
/// of those that have none.
fn links(files: &[(&str, &str)]) -> BTreeSet<String> {
    let dir = tempfile::tempdir().expect("a folder");
    for (path, text) in files {
        let place = dir.path().join(path);
        std::fs::create_dir_all(place.parent().expect("a folder")).expect("folder");
        std::fs::write(place, text).expect("a file");
    }
    let mut output = try_run_phases_and_merge(&dir.path().join("app")).expect("parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let name = |id| {
        let structs = graph.defined_types().iter();
        let docs = structs.filter(|node| node.any_id() == id).find_map(|node| {
            use syn_parser::parser::nodes::TypeDefNode::Struct;
            match node {
                Struct(node) => node.docstring.clone(),
                _ => None,
            }
        });
        let macros = graph.macros().iter().filter(|node| node.id.as_any() == id);
        let docs = docs.or_else(|| macros.last().and_then(|node| node.docstring.clone()));
        docs.map(|docs| docs.trim().to_string()).unwrap_or_else(|| {
            graph
                .find_node_unique(id)
                .expect("an item")
                .name()
                .to_string()
        })
    };
    let mut found = BTreeSet::new();
    let reports = resolve_types_of_trees(&graph, &trees).expect("types resolve");
    for (tree, report) in trees.iter().zip(&reports) {
        for relation in &report.relations {
            let TypeRelation::Ordinary { source, target } = relation else {
                continue;
            };
            let mut types = graph.type_graph().iter();
            let node = types.find(|node| node.id() == (*source).into());
            let Some(TypeNode::Named(node)) = node else {
                panic!("a link that starts at {node:?}");
            };
            found.insert(format!(
                "{} -> {}",
                node.path.join("::"),
                name(target.as_any())
            ));
        }
        for gap in &report.unresolved {
            found.insert(format!("{} : {}", gap.path.join("::"), gap.cause.label()));
        }
        let path = |id| {
            let mut imports = graph.use_statements().iter();
            let import = imports.find(|import| import.id == id).expect("the import");
            format!("use {}", import.source_path().join("::"))
        };
        for relation in tree.tree_relations() {
            if let SyntacticRelation::ImportedBy { source, target } = relation.rel() {
                found.insert(format!("{} -> {}", path(*target), name(source.as_any())));
            }
        }
        for gap in tree.unresolved_imports() {
            found.insert(format!("{} : {}", path(gap.import), gap.cause.label()));
        }
    }
    found
}

fn manifest(name: &str, rest: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{rest}")
}

fn links_of(lib: &str) -> BTreeSet<String> {
    links(&[
        ("app/Cargo.toml", &manifest("app", "")),
        ("app/src/lib.rs", lib),
    ])
}

fn all(lines: &[&str]) -> BTreeSet<String> {
    lines.iter().map(|line| line.to_string()).collect()
}

#[test]
fn made_and_written_types_lead_to_each_other() {
    let lib = "pub mod inner {\n/// inner\npub struct In; }\n/// written\npub struct Written;\n\
        macro_rules! make { ($name:ident) => {\n/// made\npub struct $name(pub Written);\n\
        pub mod deep { use crate::inner::In; pub fn f(_: In, _: super::$name) {} } } }\n\
        make!(Made);\npub fn g(_: Made) {}\npub mod user { use crate::Made as Other; pub fn h(_: Other) {} }";
    let expected = [
        "In -> inner",
        "Made -> made",
        "Other -> made",
        "Written -> written",
        "super::Made -> made",
        "use crate::Made -> made",
        "use crate::inner::In -> inner",
    ];
    assert_eq!(links_of(lib), all(&expected));
}

/// The usual way to give a macro a path, here for one that is itself made by a call.
#[test]
fn a_made_macro_is_found_by_the_order_of_the_text() {
    let make = "macro_rules! make { ($name:ident) => {\n/// made\nmacro_rules! $name { () => {} }\n\
        pub(crate) use $name; } }\n";
    let user = "pub mod user { use crate::a::m; }";
    let lib = format!("{make} pub mod a {{ make!(m); }}\n{user}");
    let expected = ["use crate::a::m -> m", "use m -> made"];
    assert_eq!(links_of(&lib), all(&expected));

    // Written before and after what is made.
    let lib = format!(
        "{make}/// first\nmacro_rules! n {{ () => {{}} }}\npub mod b {{ use n as before; }}\nmake!(m);\n\
         pub mod c {{ use m as after; }}\n/// last\nmacro_rules! n {{ () => {{}} }}\npub mod d {{ use n as again; }}"
    );
    let expected = ["use m -> made", "use n -> first", "use n -> last"];
    assert_eq!(links_of(&lib), all(&expected));
}

#[test]
fn a_made_macro_with_the_attribute_is_in_the_root() {
    let lib = "pub mod a { macro_rules! make { () => {\n/// made\n#[macro_export]\nmacro_rules! m { () => {} } } }\n\
        make!(); }\npub mod b { use crate::m; use crate::a::m as wrong; }";
    let expected = ["use crate::a::m : not found", "use crate::m -> made"];
    assert_eq!(links_of(lib), all(&expected));
}

/// `$crate` in the macro of another package is that package, also if this one has the same path.
#[test]
fn dollar_crate_of_a_dependency_is_not_this_crate() {
    let tools = "pub mod t { pub struct Thing; }\n#[macro_export]\nmacro_rules! make { () => {\n\
        /// made\npub struct Made(pub $crate::t::Thing);\npub mod inner { use $crate::t::Thing; pub fn f(_: Thing) {} } } }\n";
    let lib = "pub mod t {\n/// own\npub struct Thing; }\ntools::make! {}\n";
    let found = links(&[
        (
            "app/Cargo.toml",
            &manifest("app", "[dependencies]\ntools = { path = \"../tools\" }\n"),
        ),
        ("app/src/lib.rs", lib),
        ("tools/Cargo.toml", &manifest("tools", "")),
        ("tools/src/lib.rs", tools),
    ]);
    let wrong: Vec<_> = found.iter().filter(|line| line.ends_with("own")).collect();
    assert_eq!(wrong, Vec::<&String>::new(), "{found:?}");
}

/// The same in a test that calls a macro of the package's library.
#[test]
fn dollar_crate_of_the_library_is_not_the_test() {
    let lib = "pub mod t {\n/// library\npub struct Thing; }\n#[macro_export]\nmacro_rules! make { () => {\n\
        pub fn f(_: $crate::t::Thing) {} } }\n";
    let test = "mod t {\n/// test\npub struct Thing; }\napp::make! {}\n";
    let found = links(&[
        ("app/Cargo.toml", &manifest("app", "")),
        ("app/src/lib.rs", lib),
        ("app/tests/it.rs", test),
    ]);
    let linked: Vec<_> = found.iter().filter(|line| line.contains("Thing")).collect();
    assert_eq!(linked.len(), 1, "{found:?}");
    assert!(linked[0].ends_with("-> library"), "{found:?}");
}

/// Inside the braces of an import only `tools::t` is left of `$crate::t`, and a module may have that name.
#[test]
fn dollar_crate_in_braces_is_not_a_module_of_its_name() {
    let tools = "pub mod t { pub struct Thing; }\n#[macro_export]\nmacro_rules! make { () => {\n\
        use {$crate::t::Thing}; pub fn f(_: Thing) {} } }\n";
    let lib = "pub mod tools { pub mod t {\n/// own\npub struct Thing; } }\n::tools::make! {}\n";
    let found = links(&[
        (
            "app/Cargo.toml",
            &manifest("app", "[dependencies]\ntools = { path = \"../tools\" }\n"),
        ),
        ("app/src/lib.rs", lib),
        ("tools/Cargo.toml", &manifest("tools", "")),
        ("tools/src/lib.rs", tools),
    ]);
    let wrong: Vec<_> = found.iter().filter(|line| line.ends_with("own")).collect();
    assert_eq!(wrong, Vec::<&String>::new(), "{found:?}");
}

/// The same for the library of the package, in a test with a module of the library's name.
#[test]
fn dollar_crate_in_braces_is_the_library() {
    let lib = "pub mod t {\n/// library\npub struct Thing; }\n#[macro_export]\nmacro_rules! make { () => {\n\
        use {$crate::t::Thing}; pub fn f(_: Thing) {} } }\n";
    let test = "mod app { pub mod t {\n/// test\npub struct Thing; } }\n::app::make! {}\n";
    let found = links(&[
        ("app/Cargo.toml", &manifest("app", "")),
        ("app/src/lib.rs", lib),
        ("app/tests/it.rs", test),
    ]);
    let expected = ["Thing -> library", "use ::app::t::Thing -> library"];
    assert_eq!(found, all(&expected));
}

/// In edition 2015 `::tools` can be a module in the root, but not if it was written as `$crate`.
#[test]
#[ignore = "in edition 2015 `::tools` is also a path to a module, and a made path looks the same"]
fn dollar_crate_in_edition_2015_is_not_a_module_of_the_root() {
    let tools = "pub mod t { pub struct Thing; }\n#[macro_export]\nmacro_rules! make { () => {\n\
        pub struct Made(pub $crate::t::Thing);\npub mod inner { use $crate::t::Thing; pub fn f(_: Thing) {} } } }\n";
    let lib = "#[macro_use] extern crate tools as other;\npub mod tools { pub mod t {\n/// own\npub struct Thing; } }\nmake! {}\n";
    let old = manifest("app", "[dependencies]\ntools = { path = \"../tools\" }\n");
    let old = old.replace("2021", "2015");
    assert!(old.contains("2015"), "{old}");
    let found = links(&[
        ("app/Cargo.toml", &old),
        ("app/src/lib.rs", lib),
        ("tools/Cargo.toml", &manifest("tools", "")),
        ("tools/src/lib.rs", tools),
    ]);
    let wrong: Vec<_> = found.iter().filter(|line| line.ends_with("own")).collect();
    assert_eq!(wrong, Vec::<&String>::new(), "{found:?}");
}
