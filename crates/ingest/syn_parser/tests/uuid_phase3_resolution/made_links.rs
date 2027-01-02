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
            let node = graph.find_node_unique(id);
            node.map_or("no item", |node| node.name()).to_string()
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
    let expected = ["Thing -> library", "use $crate::app::t::Thing -> library"];
    assert_eq!(found, all(&expected));
}

/// In edition 2015 `::tools` can be a module in the root, but not if it was written as `$crate`.
#[test]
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

/// Each item that can have a path, in a test of edition 2015 and of 2021 with a module of the library's name. In 2015 the items are
/// read with `syn` 1. rustc ran the same as programs, `p11_*` in tests/rustc_reach/fool.txt.
#[test]
fn dollar_crate_in_each_item_is_the_library() {
    let kinds = [
        "pub fn f(_: $crate::t::Thing) {}",
        "pub fn f() -> Option<$crate::t::Thing> { None }",
        "pub struct Made { pub field: [$crate::t::Thing; 1] }",
        "pub type Made = $crate::t::Thing;",
        "pub const C: &'static [$crate::t::Thing] = &[];",
        "pub trait Has { type Of; } impl Has for u8 { type Of = $crate::t::Thing; }",
        "use $crate::t::Thing; pub fn f(_: Thing) {}",
        "use $crate::t::Thing as Other; pub fn f(_: Other) {}",
        "use $crate::t::*; pub fn f(_: Thing) {}",
        "use $crate::t::{self}; pub fn f(_: t::Thing) {}",
        "use $crate::{t as u}; pub fn f(_: u::Thing) {}",
        "use {$crate as c}; pub fn f(_: c::t::Thing) {}",
        "use {std::fmt, $crate::t::{Thing as Other}}; pub fn f(_: Other, _: &fmt::Debug) {}",
        // What a macro in the place of a type makes has a text of its own.
        "pub fn f(_: $crate::ty!()) {}",
        "pub struct Made { pub field: Option<$crate::ty!()> }",
        "pub type Made = $crate::ty!($crate::ty!());",
        "pub fn f(_: $crate::ty!($crate::t::Thing)) {}",
    ];
    for edition in ["2015", "2021"] {
        for kind in kinds {
            let lib = format!(
                "pub mod t {{\n/// library\npub struct Thing; }}\n#[macro_export]\nmacro_rules! make {{ () => {{ {kind} }} }}\n\
                 #[macro_export]\nmacro_rules! ty {{ () => {{ $crate::t::Thing }}; ($t:ty) => {{ $t }} }}\n"
            );
            let test = "#[macro_use] extern crate app as other;\n\
                pub mod app { pub mod t {\n/// test\npub struct Thing; } }\nmod inner { make! {} }\n";
            let own = manifest("app", "").replace("2021", edition);
            let found = links(&[
                ("app/Cargo.toml", &own),
                ("app/src/lib.rs", &lib),
                ("app/tests/it.rs", test),
            ]);
            let ends = |end: &str| found.iter().filter(|line| line.ends_with(end)).count();
            assert_ne!(ends("-> library"), 0, "{edition}, {kind}: {found:?}");
            assert_eq!(ends("-> test"), 0, "{edition}, {kind}: {found:?}");
        }
    }
}

/// The items that a macro of one edition makes in a package of another one, if it gets `given`. `app` has a module `quiet` in its root,
/// and depends on a package of that name.
fn links_over_editions(app: &str, tools: &str, items: &str, given: &str) -> BTreeSet<String> {
    let needs =
        "[dependencies]\ntools = { path = \"../tools\" }\nquiet = { path = \"../quiet\" }\n";
    let of = |name: &str, edition: &str| manifest(name, "").replace("2021", edition);
    let text =
        format!("#[macro_export]\nmacro_rules! make {{ ($($given:tt)*) => {{ {items} }} }}\n");
    let lib = format!(
        "#[macro_use] extern crate tools;\n\
         pub mod quiet {{\n/// own\npub struct Thing; }}\npub mod inner {{ make! {{ {given} }} }}\n"
    );
    links(&[
        ("app/Cargo.toml", &(of("app", app) + needs)),
        ("app/src/lib.rs", &lib),
        ("tools/Cargo.toml", &of("tools", tools)),
        ("tools/src/lib.rs", &text),
        ("quiet/Cargo.toml", &of("quiet", "2021")),
        ("quiet/src/lib.rs", "pub struct Thing;\n"),
    ])
}

/// Each item that can have a path after `::`, or one of a `use`. What starts it has the edition of the macro: in 2015 the root of the
/// package comes first, later there are only packages. rustc ran the same as programs, `p07_*` to `p09_*` in
/// tests/rustc_reach/fool.txt.
#[test]
fn a_path_starts_as_the_edition_of_its_macro_says() {
    let kinds = [
        "pub fn f(_: ::quiet::Thing) {}",
        "pub fn f() -> Option<::quiet::Thing> { None }",
        "pub struct Made { pub field: [::quiet::Thing; 1] }",
        "pub type Made = ::quiet::Thing;",
        "pub const C: &'static [::quiet::Thing] = &[];",
        "pub trait Has { type Of; } impl Has for u8 { type Of = ::quiet::Thing; }",
        "pub struct Made; impl From<::quiet::Thing> for Made { fn from(_: ::quiet::Thing) -> Self { Made } }",
        "use ::quiet::Thing; pub fn f(_: Thing) {}",
        "use quiet::Thing; pub fn f(_: Thing) {}",
        "use quiet::Thing as Other; pub fn f(_: Other) {}",
        "use quiet::*; pub fn f(_: Thing) {}",
        "use quiet::{self}; pub fn f(_: quiet::Thing) {}",
        "use quiet as q; pub fn f(_: q::Thing) {}",
        "use ::{quiet as q}; pub fn f(_: q::Thing) {}",
        "use {std::fmt, quiet::{Thing as Other}}; pub fn f(_: Other, _: &fmt::Debug) {}",
        // The impl of a derive repeats the paths of its item.
        "#[derive(Clone)] pub struct Made<X: Into<::quiet::Thing>>(X);",
        "#[derive(Clone)] pub struct Made<X>(X) where X: Into<::quiet::Thing>;",
        "#[derive(Clone)] pub struct Made<X: Iterator<Item = ::quiet::Thing>>(X::Item);",
    ];
    for (app, tools) in [
        ("2021", "2015"),
        ("2015", "2021"),
        ("2018", "2015"),
        ("2015", "2024"),
    ] {
        for kind in kinds {
            let found = links_over_editions(app, tools, kind, "");
            let all: Vec<_> = found
                .iter()
                .filter(|line| line.contains("quiet") || line.contains("Thing"))
                .collect();
            let own = all.iter().filter(|line| line.ends_with("-> own")).count();
            assert!(!all.is_empty(), "{app}, {tools}, {kind}: {found:?}");
            if tools == "2015" {
                let is_good =
                    |line: &&&String| line.ends_with("-> own") || line.ends_with("quiet -> quiet");
                assert!(
                    all.iter().all(|line| is_good(&line)),
                    "{app}, {tools}, {kind}: {found:?}"
                );
            } else {
                assert_eq!(own, 0, "{app}, {tools}, {kind}: {found:?}");
            }
        }
    }
}

/// In one item the same words can come from the macro and from its caller. Its derives do not say which is which.
#[test]
fn a_derive_is_refused_if_a_path_has_two_meanings() {
    let items = "#[derive(Clone)] pub struct Made<X: Into<::quiet::Thing> + Into<$($given)*>>(X);";
    for (app, tools) in [("2021", "2015"), ("2015", "2021")] {
        for (given, impls) in [
            ("::quiet::Thing", 0),
            ("::quiet", 0),
            ("super::quiet::Thing", 1),
        ] {
            let found = links_over_editions(app, tools, items, given);
            let made = found.iter().filter(|line| line.contains("Clone")).count();
            assert_eq!(made, impls, "{app}, {tools}, {given}: {found:?}");
        }
    }
}
