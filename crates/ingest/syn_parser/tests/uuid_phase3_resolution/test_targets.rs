//! Tests, examples and benches are targets like the library: each has a module tree over the shared
//! graph.

use std::collections::BTreeSet;
use std::path::Path;

use syn_parser::error::SynParserError;
use syn_parser::parser::graph::GraphNode;
use syn_parser::parser::nodes::{AnyNodeId, AsAnyNodeId};
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::{GraphAccess, ModuleTree, ParserOutput, try_run_phases_and_merge};

fn parse(files: &[(&str, &str)]) -> Result<ParserOutput, SynParserError> {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest = "[package]\nname = \"targets\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (file, text) in files {
        let file = dir.path().join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
        std::fs::write(file, text).expect("source file");
    }
    try_run_phases_and_merge(dir.path())
}

fn functions(output: &ParserOutput) -> BTreeSet<&str> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    graph.functions().iter().map(|node| node.name()).collect()
}

#[test]
fn every_target_has_a_tree_and_shared_files_are_stored_once() {
    let output = parse(&[
        ("src/lib.rs", "pub fn product() {}\n"),
        ("src/main.rs", "fn main() {}\n"),
        ("tests/first.rs", "mod common;\nfn first() {}\n"),
        ("tests/second.rs", "mod common;\nfn second() {}\n"),
        ("tests/common/mod.rs", "pub mod deep;\npub fn help() {}\n"),
        ("tests/common/deep.rs", "pub fn deeper() {}\n"),
        ("examples/shown.rs", "fn shown() {}\n"),
        ("benches/timed.rs", "fn timed() {}\n"),
    ])
    .expect("the package parses");

    let expected = [
        "deeper", "first", "help", "main", "product", "second", "shown", "timed",
    ];
    assert_eq!(functions(&output), BTreeSet::from(expected));

    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut files: Vec<_> = graph
        .modules()
        .iter()
        .filter_map(|module| {
            let file = module.file_path()?;
            let folder = file.ancestors().find(|dir| {
                ["src", "tests", "examples", "benches"]
                    .iter()
                    .any(|name| dir.ends_with(name))
            })?;
            let file = file.strip_prefix(folder.parent()?).ok()?;
            Some((file.display().to_string(), module.path.join("::")))
        })
        .collect();
    files.sort();
    let expected = [
        ("benches/timed.rs", "crate"),
        ("examples/shown.rs", "crate"),
        ("src/lib.rs", "crate"),
        ("src/main.rs", "crate"),
        ("tests/common/deep.rs", "crate::common::deep"),
        ("tests/common/mod.rs", "crate::common"),
        ("tests/first.rs", "crate"),
        ("tests/second.rs", "crate"),
    ];
    assert_eq!(
        files,
        expected.map(|(file, path)| (file.to_string(), path.to_string()))
    );

    let sizes: Vec<_> = output
        .module_trees
        .iter()
        .map(|tree| tree.modules().len())
        .collect();
    // `src/lib.rs`, `src/main.rs`, the bench, the example, then the tests, each with one `mod common;`
    // and one `mod deep;`.
    assert_eq!(sizes, [1, 1, 1, 1, 5, 5]);
}

#[test]
fn a_file_shared_with_the_library_keeps_the_path_it_has_there() {
    let output = parse(&[
        ("src/lib.rs", "pub mod shared;\n"),
        ("src/shared.rs", "pub fn shared() {}\n"),
        (
            "benches/timed.rs",
            "#[path = \"../src/shared.rs\"]\nmod mounted;\n",
        ),
    ])
    .expect("the package parses");
    let graph = output.merged_graph.as_ref().expect("a graph");
    let shared = graph.modules().iter().find(|module| {
        module
            .file_path()
            .is_some_and(|file| file.ends_with("src/shared.rs"))
    });
    let path = &shared.expect("the shared file").path;
    assert_eq!(path.join("::"), "crate::shared");
}

// A library or a program that cannot be read is an error. A test, example or bench is left out and named.
#[test]
fn a_target_that_cannot_be_read_is_left_out_unless_it_is_a_product() {
    let library = ("src/lib.rs", "pub fn product() {}\n");
    let good = ("tests/good.rs", "mod common;\nfn good() {}\n");
    let common = ("tests/common/mod.rs", "pub fn help() {}\n");
    let broken = "fn broken( {}\n";
    let skipped = |output: &ParserOutput| -> Vec<(String, SynParserError)> {
        let graph = output.merged_graph.as_ref().expect("a graph");
        let skipped = graph.skipped_targets.iter();
        let name = |root: &Path| root.file_name().expect("a file").display().to_string();
        skipped
            .map(|target| (name(&target.root), target.error.clone()))
            .collect()
    };

    let unused = [library, good, common, ("tests/ui/wrong.rs", broken)];
    let output = parse(&unused).expect("no target uses the broken file");
    assert_eq!(
        functions(&output),
        BTreeSet::from(["good", "help", "product"])
    );
    assert!(skipped(&output).is_empty());

    // The root of a target, a file that it uses, one that is missing, and two items with one ID.
    let bad = [
        (vec![("tests/bad.rs", broken)], "bad.rs"),
        (
            vec![
                ("tests/bad.rs", "mod helper;\nfn bad() {}\n"),
                ("tests/helper/mod.rs", broken),
            ],
            "mod.rs",
        ),
        (
            vec![("examples/bad.rs", "#[path = \"gone.rs\"]\nmod gone;\n")],
            "",
        ),
        (
            vec![(
                "benches/bad.rs",
                "#[a::b]\nfn twice() {}\n#[a::c]\nfn twice() {}\n",
            )],
            "",
        ),
    ];
    for (files, broken_file) in bad {
        let files: Vec<_> = [library, good, common].into_iter().chain(files).collect();
        let output = parse(&files).expect("the rest of the package");
        assert_eq!(
            functions(&output),
            BTreeSet::from(["good", "help", "product"])
        );
        let skipped = skipped(&output);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, "bad.rs");
        if !broken_file.is_empty() {
            let SynParserError::Syn { source_path, .. } = &skipped[0].1 else {
                panic!("not a syntax error: {}", skipped[0].1);
            };
            assert!(source_path.ends_with(broken_file), "{source_path:?}");
        }
    }

    for product in ["src/unused.rs", "src/main.rs", "src/bin/tool.rs"] {
        let error = parse(&[library, good, common, (product, broken)]).map(|_| ());
        let Err(SynParserError::PartialParsing { errors, .. }) = error else {
            panic!("{product}: {error:?}");
        };
        assert!(
            matches!(&errors[0], SynParserError::Syn { source_path, .. } if source_path.ends_with(product))
        );
    }
}

/// The paths of a target that lead nowhere, and the type paths that lead to `name`.
fn unlinked(output: &ParserOutput, root: &str) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let is_root = |tree: &ModuleTree| {
        let module = &tree.modules()[&tree.root()];
        module.file_path().is_some_and(|file| file.ends_with(root))
    };
    let place = output
        .module_trees
        .iter()
        .position(is_root)
        .expect("a tree");
    let tree = &output.module_trees[place];
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types resolve");
    let report = &reports[place];
    let imports = tree.unresolved_imports().iter().map(|unresolved| {
        let mut all = graph.use_statements().iter();
        let import = all.find(|import| import.id == unresolved.import);
        let path = import.expect("the import").source_path().join("::");
        format!("use {path}: {}", unresolved.cause.label())
    });
    let types = report.unresolved.iter();
    let types = types.map(|gap| format!("{}: {}", gap.path.join("::"), gap.cause.label()));
    imports.chain(types).collect()
}

#[test]
fn tests_and_programs_can_name_the_library() {
    let library = r#"
pub mod shapes {
    pub struct Lamp;
    pub mod deep { pub struct Deep; }
    pub mod prelude { pub use super::deep::*; pub use super::Lamp as Light; struct Private; }
}
mod hidden { pub struct Hidden; pub trait Glow {} }
pub use hidden::*;
pub use shapes::Lamp as Renamed;
pub fn make() {}
"#;
    let user = r#"
use my_targets::make;
use my_targets::shapes::{self, Lamp};
use my_targets::{Glow, Hidden, Renamed};
use my_targets::gone::Nothing;
mod inner {
    use my_targets::shapes::prelude::*;
    fn from_glob(a: Deep, b: Light, c: Private) {}
}
mod other {
    use super::shapes::deep;
    fn through_an_import(a: deep::Deep) {}
}
struct Own;
impl Glow for Own {}
fn all(a: Lamp, b: shapes::deep::Deep, c: Hidden, d: Renamed, e: my_targets::shapes::Lamp, f: ::my_targets::Hidden) {}
fn main() {}
"#;
    let manifest = |edition: &str| {
        format!("[package]\nname = \"my-targets\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n")
    };
    let files = [
        ("Cargo.toml", &*manifest("2021")),
        ("src/lib.rs", library),
        ("src/main.rs", user),
        ("tests/user.rs", user),
    ];
    let output = parse(&files).expect("the package parses");
    for root in ["src/main.rs", "tests/user.rs"] {
        let expected = ["use my_targets::gone::Nothing: glob?", "Private: glob?"];
        assert_eq!(unlinked(&output, root), expected, "{root}");
    }
    assert_eq!(unlinked(&output, "src/lib.rs"), Vec::<String>::new());

    let user = r#"
extern crate my_targets;
extern crate my_targets as renamed;
mod inner {
    use my_targets::shapes::Lamp;
    use renamed::Hidden;
    fn all(a: Lamp, b: Hidden, c: ::my_targets::shapes::Lamp, d: ::renamed::Renamed) {}
}
"#;
    let files = [
        ("Cargo.toml", &*manifest("2015")),
        ("src/lib.rs", library),
        ("tests/user.rs", user),
    ];
    let output = parse(&files).expect("the package parses");
    assert_eq!(unlinked(&output, "tests/user.rs"), Vec::<String>::new());
}

// A name of the test comes before the name of the library, and a type leads to the right item.
#[test]
fn a_module_with_the_name_of_the_library_comes_first() {
    let output = parse(&[
        ("src/lib.rs", "pub struct Lamp;\n"),
        (
            "tests/user.rs",
            "mod targets { pub struct Lamp; }\nfn f(a: targets::Lamp) {}\nuse targets::Lamp;\n",
        ),
    ])
    .expect("the package parses");
    let graph = output.merged_graph.as_ref().expect("a graph");
    let tree = &output.module_trees[1];
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types resolve");
    let report = &reports[1];
    let in_test = |id: AnyNodeId| {
        let mut links = tree.tree_relations().iter().map(|link| link.rel());
        links.any(|link| matches!(link, SyntacticRelation::Contains { target, .. } if target.as_any() == id))
    };
    let targets: Vec<_> = report
        .relations
        .iter()
        .map(|link| match link {
            TypeRelation::Ordinary { target, .. } => in_test(target.as_any()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(targets, [true]);
}

// F94, shape from `regex-automata` 0.1.10.
#[test]
fn an_import_goes_through_a_glob_re_export() {
    let library = r#"
pub mod dense { pub use super::imp::*; }
mod imp { pub struct Dfa; pub use self::more::*; mod more { pub struct More; } }
use dense::{Dfa, More};
fn f(a: Dfa, b: More) {}
"#;
    let output = parse(&[("src/lib.rs", library)]).expect("the package parses");
    assert_eq!(unlinked(&output, "src/lib.rs"), Vec::<String>::new());
}

// Shape from `h2` 0.4.10: `connection` and `streams` each have a `Config`, and each reads the other's module.
#[test]
fn a_name_hides_the_same_name_from_a_glob_import_in_every_module() {
    let library = r#"
mod proto {
    pub struct Config;
    pub mod streams {
        use super::*;
        pub struct Config;
        pub mod store { use super::*; fn f(a: Config) {} }
    }
}
"#;
    let output = parse(&[("src/lib.rs", library)]).expect("the package parses");
    assert_eq!(unlinked(&output, "src/lib.rs"), Vec::<String>::new());
}

// Shape from `syn` 1.0.109. The type comes from a macro, so the import cannot be linked, and it must not
// be linked to itself through the glob import of the module it names.
#[test]
fn an_import_is_not_linked_to_itself() {
    for glob in ["use super::*;", "pub use super::*;"] {
        let library = format!(
            "pub use expr::Expr;\nmod expr {{ {glob} make! {{ pub struct Expr; }} }}\nfn f(a: Expr) {{}}\n"
        );
        let output = parse(&[("src/lib.rs", &library)]).expect("the package parses");
        let expected = ["use expr::Expr: macro?", "Expr: macro?"];
        assert_eq!(unlinked(&output, "src/lib.rs"), expected, "{glob}");
    }
}

// The file belongs to both targets, and `crate` is another root in each.
#[test]
fn a_file_of_two_targets_names_the_items_of_each() {
    let output = parse(&[
        ("src/lib.rs", "pub struct Lamp;\npub mod shared;\n"),
        ("src/shared.rs", "use crate::Lamp;\npub fn f(a: Lamp) {}\n"),
        (
            "tests/user.rs",
            "struct Lamp;\n#[path = \"../src/shared.rs\"]\nmod shared;\n",
        ),
    ])
    .expect("the package parses");
    for root in ["src/lib.rs", "tests/user.rs"] {
        assert_eq!(unlinked(&output, root), Vec::<String>::new(), "{root}");
    }
}

// `extern crate` at the root makes the name known in the whole crate. Shape from `zbus`.
#[test]
fn extern_crate_names_the_library_everywhere() {
    let output = parse(&[
        (
            "src/lib.rs",
            "extern crate self as me;\npub struct Lamp;\npub mod inner { use me::Lamp; fn f(a: Lamp, b: ::me::Lamp) {} }\n",
        ),
        (
            "tests/user.rs",
            "extern crate targets as other;\nmod inner { use other::Lamp; fn f(a: Lamp, b: other::inner::Gone) {} }\n",
        ),
    ])
    .expect("the package parses");
    assert_eq!(unlinked(&output, "src/lib.rs"), Vec::<String>::new());
    let expected = ["other::inner::Gone: not found"];
    assert_eq!(unlinked(&output, "tests/user.rs"), expected);
}
