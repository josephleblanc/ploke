//! Tests, examples and benches are targets like the library: each has a module tree over the shared
//! graph.

use std::collections::BTreeSet;
use std::path::Path;

use ploke_core::{IdTrait, ItemKind};
use syn_parser::error::SynParserError;
use syn_parser::parser::graph::GraphNode;
use syn_parser::parser::nodes::{AnyNodeId, AsAnyNodeId, PrimaryNodeId};
use syn_parser::parser::relations::{SyntacticRelation, TypeRelation};
use syn_parser::parser::types::TypeNode;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::{
    GraphAccess, ModuleTree, ParserOutput, try_run_phases_and_merge, try_run_phases_and_resolve,
};

const MANIFEST: &str = "[package]\nname = \"targets\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

fn parse(files: &[(&str, &str)]) -> Result<ParserOutput, SynParserError> {
    parse_with(MANIFEST, files)
}

fn parse_with(manifest: &str, files: &[(&str, &str)]) -> Result<ParserOutput, SynParserError> {
    let dir = tempfile::tempdir().expect("temporary folder");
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
fn every_target_has_a_tree_and_its_own_modules() {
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
        ("tests/common/deep.rs", "crate::common::deep"),
        ("tests/common/mod.rs", "crate::common"),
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

    for product in ["src/lib.rs", "src/main.rs", "src/bin/tool.rs"] {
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

/// `path -> crate::module::Item` for each type path and import of a target that leads to an item.
fn linked(output: &ParserOutput, root: &str) -> Vec<String> {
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
    let item = |id: AnyNodeId| {
        let mut modules = graph.modules().iter();
        let contains = |item: &PrimaryNodeId| item.as_any() == id;
        let home = modules.find(|module| {
            module
                .items()
                .is_some_and(|items| items.iter().any(contains))
        });
        let node = graph.find_node_unique(id).expect("the item");
        let home = home.map_or(String::new(), |home| home.path.join("::"));
        let kind = format!("{id:?}");
        let kind = kind.split('(').next().unwrap_or_default();
        format!("{home}::{} ({kind})", node.name())
    };
    let imports = tree
        .tree_relations()
        .iter()
        .filter_map(|link| match link.rel() {
            SyntacticRelation::ImportedBy { source, target } => {
                let import = graph
                    .use_statements()
                    .iter()
                    .find(|import| import.id == *target)?;
                let glob = if import.is_glob { "::*" } else { "" };
                Some(format!(
                    "use {}{glob} -> {}",
                    import.source_path().join("::"),
                    item(source.as_any())
                ))
            }
            _ => None,
        });
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types resolve");
    let types = reports[place]
        .relations
        .iter()
        .filter_map(|link| match link {
            TypeRelation::Ordinary { source, target } => {
                let mut types = graph.type_graph().iter();
                let node = types.find(|node| node.id().uuid() == source.uuid())?;
                let TypeNode::Named(node) = node else {
                    return None;
                };
                Some(format!(
                    "{} -> {}",
                    node.path.join("::"),
                    item(target.as_any())
                ))
            }
            _ => None,
        });
    let mut all: Vec<_> = imports.chain(types).collect();
    all.sort();
    all.dedup();
    all
}

#[test]
fn a_glob_import_brings_in_only_what_the_module_may_see() {
    let output = parse(&[
        (
            "src/lib.rs",
            "pub mod shapes {
    mod imp { pub(super) struct Lamp; pub(crate) struct Fan; pub struct Torch; }
    pub use self::imp::*;
}
mod home { pub struct Lamp; }
use shapes::*;
use home::*;
pub fn check(a: Lamp, b: Torch) {}
",
        ),
        (
            "tests/t.rs",
            "mod helpers { pub struct Lamp; pub struct Fan; }
use helpers::*;
use targets::shapes::*;
fn check(a: Lamp, b: Fan, c: Torch) {}
",
        ),
    ])
    .expect("what a module cannot see is no second candidate");

    let library = linked(&output, "src/lib.rs");
    assert!(library.contains(&"Lamp -> crate::home::Lamp (Struct)".to_string()));
    assert!(library.contains(&"Torch -> crate::shapes::imp::Torch (Struct)".to_string()));
    let test = linked(&output, "tests/t.rs");
    for expected in [
        "Fan -> crate::helpers::Fan (Struct)",
        "Lamp -> crate::helpers::Lamp (Struct)",
        "Torch -> crate::shapes::imp::Torch (Struct)",
    ] {
        assert!(
            test.contains(&expected.to_string()),
            "{expected}: {test:#?}"
        );
    }
}

#[test]
fn a_private_alias_of_the_library_is_not_the_name_from_std() {
    let output = parse(&[
        (
            "src/lib.rs",
            "mod imp { pub(crate) type Result<T> = std::result::Result<T, u8>; pub struct Lamp; }
pub mod api { pub use crate::imp::*; }
",
        ),
        (
            "tests/t.rs",
            "use targets::api::*;\nfn run() -> Result<Lamp, u8> { Ok(Lamp) }\n",
        ),
    ])
    .expect("the package parses");
    let test = linked(&output, "tests/t.rs");
    assert!(test.contains(&"Lamp -> crate::imp::Lamp (Struct)".to_string()));
    let result = test.iter().find(|link| link.starts_with("Result -> "));
    assert_eq!(result, None);
}

#[test]
fn a_private_module_does_not_hide_the_function_of_the_same_name() {
    let output = parse(&[
        (
            "src/lib.rs",
            "mod connect { pub fn connect() {} pub struct Link; }\npub use connect::*;\n",
        ),
        (
            "tests/t.rs",
            "use targets::connect;\nfn t() { connect() }\n",
        ),
    ])
    .expect("the package parses");
    assert_eq!(
        linked(&output, "tests/t.rs"),
        ["use targets::connect -> crate::connect::connect (Function)"]
    );
}

#[test]
fn a_shared_file_reached_through_the_library_names_the_items_of_the_library() {
    let output = parse(&[
        ("src/lib.rs", "pub mod shared;\npub struct Lamp;\n"),
        ("src/shared.rs", "pub use crate::Lamp;\n"),
        (
            "src/main.rs",
            "mod shared;
pub struct Lamp;
use targets::shared::Lamp as LibLamp;
fn check(a: LibLamp, b: targets::shared::Lamp, c: targets::Lamp, d: shared::Lamp) {}
",
        ),
    ])
    .expect("the package parses");
    let graph = output.merged_graph.as_ref().expect("a graph");
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types resolve");
    let lamp_of = |root: &str| {
        let module = graph.modules().iter().find(|module| {
            let file = module.file_path();
            file.is_some_and(|file| file.ends_with(root))
        });
        let items = module.and_then(|module| module.items()).expect("items");
        let lamp = graph.defined_types().iter().find(|node| {
            let id = node.any_id();
            node.name() == "Lamp" && items.iter().any(|item| item.as_any() == id)
        });
        lamp.expect("the struct").any_id()
    };
    let place = output.module_trees.iter().position(|tree| {
        let root = tree.modules()[&tree.root()].file_path();
        root.is_some_and(|file| file.ends_with("src/main.rs"))
    });
    let links: BTreeSet<_> = reports[place.expect("a tree")]
        .relations
        .iter()
        .filter_map(|link| {
            let TypeRelation::Ordinary { source, target } = link else {
                return None;
            };
            let mut types = graph.type_graph().iter();
            let TypeNode::Named(node) = types.find(|node| node.id().uuid() == source.uuid())?
            else {
                return None;
            };
            let from_library = target.as_any() == lamp_of("src/lib.rs");
            assert!(from_library || target.as_any() == lamp_of("src/main.rs"));
            Some((node.path.join("::"), from_library))
        })
        .collect();
    let expected = [
        ("LibLamp", true),
        ("shared::Lamp", false),
        ("targets::Lamp", true),
        ("targets::shared::Lamp", true),
    ];
    assert_eq!(
        links,
        BTreeSet::from(expected.map(|(path, library)| (path.to_string(), library)))
    );
}

#[test]
fn a_path_from_the_outside_never_starts_in_a_local_module() {
    let output = parse(&[
        ("src/lib.rs", "pub struct Torch;\n"),
        (
            "tests/t.rs",
            "mod inside {
    mod targets { pub struct Torch; }
    use ::targets::Torch as Outer;
    use self::targets::Torch as Inner;
    fn f(_: Outer, _: Inner) {}
}
",
        ),
    ])
    .expect("the package parses");
    let test = linked(&output, "tests/t.rs");
    for expected in [
        "Inner -> crate::inside::targets::Torch (Struct)",
        "Outer -> crate::Torch (Struct)",
    ] {
        assert!(
            test.contains(&expected.to_string()),
            "{expected}: {test:#?}"
        );
    }
}

// Discovery lists `src`, and `tests` and the like only if Cargo looks for targets there.
#[test]
fn the_files_that_mod_lines_name_are_read_wherever_they_are() {
    let manifest = format!(
        "{MANIFEST}autotests = false
[lib]
path = \"lib.rs\"
[[test]]
name = \"all\"
path = \"tests/all/main.rs\"
[[test]]
name = \"checks\"
path = \"checks/it.rs\"
[[example]]
name = \"demo\"
path = \"demos/demo.rs\"
"
    );
    let files = [
        ("lib.rs", "pub mod beside;\n"),
        ("beside.rs", "pub mod deep { pub mod below; }\n"),
        ("beside/deep/below.rs", "pub fn in_library() {}\n"),
        ("tests/all/main.rs", "mod lamps;\n"),
        ("tests/all/lamps.rs", "fn lamp_works() {}\n"),
        ("checks/it.rs", "mod helper;\n"),
        ("checks/helper/mod.rs", "fn help() {}\n"),
        (
            "demos/demo.rs",
            "#[path = \"../extra/part.rs\"]\nmod part;\n",
        ),
        ("extra/part.rs", "mod inner;\nfn part() {}\n"),
        ("extra/inner.rs", "fn inner() {}\n"),
        ("extra/unused.rs", "fn unused() {}\n"),
    ];
    let output = parse_with(&manifest, &files).expect("the package parses");
    let expected = ["help", "in_library", "inner", "lamp_works", "part"];
    assert_eq!(functions(&output), BTreeSet::from(expected));

    let graph = output.merged_graph.as_ref().expect("a graph");
    assert!(graph.skipped_targets.is_empty());
    let below = graph.modules().iter().find(|module| {
        let file = module.file_path();
        file.is_some_and(|file| file.ends_with("below.rs"))
    });
    let path = below.map(|module| module.path.join("::"));
    assert_eq!(path.as_deref(), Some("crate::beside::deep::below"));
    // The stored list of files tells later what may have changed.
    let context = graph.crate_context.as_ref().expect("a context");
    let listed = |name: &str| context.files.iter().any(|file| file.ends_with(name));
    assert!(listed("extra/inner.rs") && !listed("extra/unused.rs"));
}

#[test]
fn an_error_in_a_file_outside_the_usual_folders_counts_for_who_uses_it() {
    let broken = "fn broken( {}\n";
    let library = "[lib]\npath = \"code/lib.rs\"\n";
    let test = "[[test]]\nname = \"it\"\npath = \"checks/it.rs\"\n";
    let manifest = format!("{MANIFEST}{library}{test}");
    let files = [
        ("code/lib.rs", "pub fn product() {}\n"),
        ("checks/it.rs", "mod helper;\n"),
        ("checks/helper.rs", broken),
    ];
    let output = parse_with(&manifest, &files).expect("only the test is left out");
    let graph = output.merged_graph.as_ref().expect("a graph");
    assert_eq!(graph.skipped_targets.len(), 1);

    let files = [
        ("code/lib.rs", "mod helper;\n"),
        ("code/helper.rs", broken),
        ("checks/it.rs", "fn it() {}\n"),
    ];
    let error = parse_with(&manifest, &files).map(|_| ());
    assert!(error.is_err(), "the library needs the file");
}

#[test]
fn a_file_that_does_not_parse_is_not_taken_for_an_empty_one() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let write = |file: &str, text: &str| {
        let file = dir.path().join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
        std::fs::write(file, text).expect("source file");
    };
    write("Cargo.toml", MANIFEST);
    write("src/lib.rs", "pub fn product() {}\n");
    write("tests/bad.rs", "fn broken( {}\n");
    let files = try_run_phases_and_resolve(dir.path()).expect("the library parses");
    assert_eq!(files.graphs.len(), 1);
    assert!(files.unparsed[0].path.ends_with("tests/bad.rs"));
    assert!(files.all_parsed().is_err());
}

// `find` may use its private `Tool`, and so may `inner`, but `pub use find::*` in the root cannot take it.
#[test]
fn a_glob_import_takes_only_what_its_own_module_may_see() {
    let output = parse(&[(
        "src/lib.rs",
        "mod find { pub struct Finder; use crate::Tool; mod inner { use crate::Tool; } }
pub use find::*;
mod tool { pub struct Tool; }
pub use tool::*;
",
    )])
    .expect("the package parses");
    let links = linked(&output, "src/lib.rs");
    let of_tool: Vec<_> = links
        .iter()
        .filter(|link| link.contains("use crate::Tool "))
        .collect();
    assert_eq!(of_tool, ["use crate::Tool -> crate::tool::Tool (Struct)"]);
}

/// The traits that the paths in a package lead to, as `path -> name`.
fn linked_traits(output: &ParserOutput) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types resolve");
    let links = reports[0].relations.iter().filter_map(|link| match link {
        TypeRelation::Trait { source, target } => {
            let mut types = graph.type_graph().iter();
            let node = types.find(|node| node.id().uuid() == source.uuid());
            let Some(TypeNode::TraitRef(node)) = node else {
                panic!("a trait link that starts at {node:?}");
            };
            let target = graph.find_node_unique(target.as_any()).expect("the trait");
            Some(format!("{} -> {}", node.path.join("::"), target.name()))
        }
        _ => None,
    });
    let mut links: Vec<_> = links.collect();
    links.sort();
    links
}

#[test]
fn a_trait_path_that_starts_with_two_colons_is_linked_everywhere() {
    let manifest = |edition: &str| {
        format!("[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n")
    };
    for (edition, path) in [("2015", "::shapes::Lit"), ("2021", "::lamps::shapes::Lit")] {
        let source = format!(
            "pub mod shapes {{ pub trait Lit {{ type T; }} }}
pub struct Lamp;
pub fn bound<L: {path}>(_: L) {{}}
pub fn clause<L>(_: L) where L: {path} {{}}
pub fn object(_: &{path}<T = u8>) {{}}
pub fn some(_: Lamp) -> <Lamp as {path}>::T {{}}
impl {path} for Lamp {{ type T = (); }}
"
        );
        let source = source.replace("&::", "&dyn ::");
        // Only this line lets a library use its own name.
        let source = format!("extern crate self as lamps;\n{source}");
        let files = [("src/lib.rs", &*source)];
        let output = parse_with(&manifest(edition), &files).expect("the package parses");
        assert_eq!(
            linked_traits(&output),
            vec![format!("{path} -> Lit"); 5],
            "{edition}"
        );
    }
}

#[test]
fn a_name_behind_a_qualifier_is_not_looked_up_in_scope() {
    let source = "pub trait Of { type T; }\npub fn f<T, S: Of>(t: <S as Of>::T) {}\n";
    let output = parse(&[("src/lib.rs", source)]).expect("the package parses");
    let graph = output.merged_graph.as_ref().expect("a graph");
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types resolve");
    let ordinary = reports[0].relations.iter().filter_map(|link| match link {
        TypeRelation::Ordinary { source, target } => {
            let mut types = graph.type_graph().iter();
            let node = types.find(|node| node.id().uuid() == source.uuid());
            Some((node.expect("the type is in the graph"), target.kind()))
        }
        _ => None,
    });
    let mut names: Vec<_> = ordinary
        .map(|(node, kind)| match node {
            TypeNode::Named(node) => (node.path.join("::"), kind),
            other => panic!("a link that starts at {other:?}"),
        })
        .collect();
    names.sort_by(|(a, _), (b, _)| a.cmp(b));
    // Not the parameter `T`.
    let expected = [("S", ItemKind::GenericParam), ("T", ItemKind::AssocType)];
    assert_eq!(names, expected.map(|(name, kind)| (name.to_string(), kind)));
}

// `mod a;` has the visibility and the place, not the module of its file, to which such an import leads.
#[test]
fn an_import_leads_to_the_module_of_a_file() {
    let output = parse(&[
        (
            "Cargo.toml",
            "[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", "mod a;\n"),
        (
            "src/a.rs",
            "pub struct Lamp;\nmod b { use super::{self as outer}; fn f(a: outer::Lamp) {} }\n",
        ),
    ])
    .expect("the package parses");
    assert_eq!(unlinked(&output, "src/lib.rs"), Vec::<String>::new());
}

// The constructor of a struct is as private as its fields, so the name brings only the type.
#[test]
fn an_import_brings_no_constructor_that_it_may_not_see() {
    let of = |field: &str| {
        let text = format!(
            "mod a {{ pub struct Lamp({field}u8); }}\nmod b {{ pub fn Lamp(_: u8) {{}} }}\n\
             pub mod c {{ pub use crate::a::Lamp; pub use crate::b::*; pub use Lamp as Other; }}\n"
        );
        let manifest = "[package]\nname = \"half\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        let output = parse(&[("Cargo.toml", manifest), ("src/lib.rs", &text)]);
        let output = output.expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        let mut imports = graph.use_statements().iter();
        let other = imports.find(|import| import.visible_name == "Other");
        let other = other.expect("the import").id.as_any();
        let links = output.module_trees[0].tree_relations().iter();
        let sources = links.filter_map(|link| match link.rel() {
            SyntacticRelation::ImportedBy { source, target } if target.as_any() == other => {
                Some(source.as_any())
            }
            _ => None,
        });
        sources.count()
    };
    assert_eq!(of("pub "), 1, "the glob import is hidden");
    assert_eq!(
        of(""),
        2,
        "the struct, and the function through the glob import"
    );
}
