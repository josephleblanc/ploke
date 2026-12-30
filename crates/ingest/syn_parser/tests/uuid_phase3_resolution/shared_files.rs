//! A file that several `mod` lines lead to is a module of its own for each, as in rustc. The first keeps the IDs that
//! the file has alone. See `design-shared-files.md`.

use std::collections::{BTreeMap, BTreeSet};

use syn_parser::parser::graph::GraphNode;
use syn_parser::parser::nodes::{AsAnyNodeId, ModuleNodeId};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::{GraphAccess, ParserOutput, try_run_phases_and_merge};
use tempfile::TempDir;
use uuid::Uuid;

const MANIFEST: &str = "[package]\nname = \"shared\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

struct Package(TempDir);

impl Package {
    fn new(files: &[(&str, &str)]) -> Self {
        let package = Self(tempfile::tempdir().expect("temporary folder"));
        package.write("Cargo.toml", MANIFEST);
        for (file, text) in files {
            package.write(file, text);
        }
        package
    }

    fn write(&self, file: &str, text: &str) {
        let file = self.0.path().join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
        std::fs::write(file, text).expect("source file");
    }

    fn remove(&self, file: &str) {
        std::fs::remove_file(self.0.path().join(file)).expect("the file is there");
    }

    fn parse(&self) -> ParserOutput {
        try_run_phases_and_merge(self.0.path()).expect("the package parses")
    }
}

/// `file of the target: path of the module` for the module that each item is in.
fn modules(output: &ParserOutput) -> BTreeMap<ModuleNodeId, Vec<String>> {
    let mut found = BTreeMap::<_, Vec<String>>::new();
    for tree in &output.module_trees {
        let root = tree.modules()[&tree.root()].file_path().expect("a file");
        let root = root.file_name().expect("a name").display();
        for (id, module) in tree.modules() {
            let path = format!("{root}: {}", module.path.join("::"));
            found.entry(*id).or_default().push(path);
        }
    }
    found.values_mut().for_each(|paths| paths.sort());
    found
}

/// Each function with its module and ID, by `file of the target: path`.
fn functions(output: &ParserOutput) -> BTreeMap<String, Uuid> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let modules = modules(output);
    let around: BTreeMap<_, _> = graph
        .relations()
        .iter()
        .filter_map(|relation| match *relation {
            SyntacticRelation::Contains { source, target } => Some((target.as_any(), source)),
            _ => None,
        })
        .collect();
    let mut found = BTreeMap::new();
    for node in graph.functions() {
        let module = around[&node.id.as_any()];
        for path in &modules[&module] {
            let before = found.insert(format!("{path}::{}", node.name()), node.id.as_any().uuid());
            assert_eq!(before, None, "{path}::{}", node.name());
        }
    }
    found
}

fn names(output: &ParserOutput) -> Vec<String> {
    functions(output).into_keys().collect()
}

fn ids(output: &ParserOutput) -> BTreeSet<Uuid> {
    functions(output).into_values().collect()
}

const TWICE: [(&str, &str); 2] = [
    (
        "src/lib.rs",
        "pub mod safe { pub struct Save; #[path = \"../twice.rs\"] pub mod inner; }\n\
         pub mod risky { pub struct Save; #[path = \"../twice.rs\"] pub mod inner; }\n",
    ),
    ("src/twice.rs", "pub fn run(_: super::Save) {}\n"),
];

#[test]
fn two_lines_in_one_target_give_two_modules() {
    let output = Package::new(&TWICE).parse();
    let expected = [
        "lib.rs: crate::risky::inner::run",
        "lib.rs: crate::safe::inner::run",
    ];
    assert_eq!(names(&output), expected);
    assert_eq!(ids(&output).len(), 2);
}

/// What `super::` leads to is another item for each.
#[cfg(feature = "typed_type_graph")]
#[test]
fn a_path_leads_to_the_items_around_its_own_module() {
    use syn_parser::parser::relations::TypeRelation;
    use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;

    let output = Package::new(&TWICE).parse();
    let graph = output.merged_graph.as_ref().expect("a graph");
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types");
    let linked: BTreeSet<_> = reports
        .iter()
        .flat_map(|report| &report.relations)
        .filter_map(|relation| match relation {
            TypeRelation::Ordinary { target, .. } => Some(target.as_any()),
            _ => None,
        })
        .collect();
    let all = graph.defined_types().iter().map(|node| node.any_id());
    assert_eq!(linked, all.collect(), "both `Save` are used");
}

#[test]
fn the_library_and_a_program_have_their_own_modules() {
    let output = Package::new(&[
        ("src/lib.rs", "mod cli;\nfn save() {}\n"),
        ("src/main.rs", "mod cli;\nfn save() {}\nfn main() {}\n"),
        ("src/cli.rs", "mod deep;\nfn run() { crate::save() }\n"),
        ("src/cli/deep.rs", "fn deeper() {}\n"),
    ])
    .parse();
    let expected = [
        "lib.rs: crate::cli::deep::deeper",
        "lib.rs: crate::cli::run",
        "lib.rs: crate::save",
        "main.rs: crate::cli::deep::deeper",
        "main.rs: crate::cli::run",
        "main.rs: crate::main",
        "main.rs: crate::save",
    ];
    assert_eq!(names(&output), expected);
    assert_eq!(ids(&output).len(), 7);
}

/// The library has the first reading, also if a program comes before it by name.
#[test]
fn the_library_keeps_the_ids() {
    let lib = [
        (
            "src/lib.rs",
            "pub mod deep { #[path = \"../both.rs\"] pub mod both; }\n",
        ),
        ("src/both.rs", "pub fn help() {}\n"),
    ];
    let package = Package::new(&lib);
    let alone = functions(&package.parse());
    package.write(
        "src/bin/a.rs",
        "#[path = \"../both.rs\"]\nmod both;\nfn main() {}\n",
    );
    let both = functions(&package.parse());
    let of_lib = "lib.rs: crate::deep::both::help";
    assert_eq!(both[of_lib], alone[of_lib]);
    assert_ne!(both["a.rs: crate::both::help"], alone[of_lib]);
}

fn with_common(tests: &[&str]) -> Package {
    let package = Package::new(&[
        ("src/lib.rs", "pub fn product() {}\n"),
        ("tests/common/mod.rs", "pub mod deep;\npub fn help() {}\n"),
        ("tests/common/deep.rs", "pub fn deeper() {}\n"),
    ]);
    for test in tests {
        package.write(&format!("tests/{test}.rs"), "mod common;\nfn test() {}\n");
    }
    package
}

/// A second use only adds items. If the first one goes, the next takes its IDs, and nothing else of it is left.
#[test]
fn ids_when_a_file_starts_or_stops_being_shared() {
    let package = with_common(&["b", "c"]);
    let two = functions(&package.parse());
    let shared = ["common::help", "common::deep::deeper"];
    let of = |all: &BTreeMap<String, Uuid>, test: &str| {
        shared.map(|item| all[&format!("{test}.rs: crate::{item}")])
    };

    package.write("tests/d.rs", "mod common;\nfn test() {}\n");
    let three = functions(&package.parse());
    assert_eq!(three.len(), two.len() + 3);
    assert!(two.iter().all(|(name, id)| three[name] == *id));

    package.remove("tests/b.rs");
    let later = functions(&package.parse());
    assert_eq!(later.len(), two.len());
    assert_eq!(
        of(&later, "c"),
        of(&two, "b"),
        "the next in order takes over"
    );
    assert_eq!(of(&later, "d"), of(&three, "d"));
    let gone = of(&two, "c");
    assert!(later.values().all(|id| !gone.contains(id)));
    assert_eq!(later["c.rs: crate::test"], two["c.rs: crate::test"]);

    package.remove("tests/d.rs");
    let alone = functions(&package.parse());
    let expected = functions(&with_common(&["c"]).parse());
    assert_eq!(
        alone.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>()
    );
    assert_eq!(of(&alone, "c"), of(&two, "b"));
}

/// The macro of the text above is another one for each, and what it makes too.
#[cfg(feature = "expand_macros")]
#[test]
fn macros_are_expanded_for_each_place() {
    use syn_parser::parser::nodes::CallOutcome;

    let lib = "macro_rules! side { () => { fn in_left() {} } }\nmod left { #[path = \"../twice.rs\"] mod it; }\n\
               macro_rules! side { () => { fn in_right() {} } }\nmod right { #[path = \"../twice.rs\"] mod it; }\n";
    let output = Package::new(&[
        ("src/lib.rs", lib),
        ("src/twice.rs", "fn written() {}\nside! {}\n"),
    ])
    .parse();
    let expected = [
        "lib.rs: crate::left::it::in_left",
        "lib.rs: crate::left::it::written",
        "lib.rs: crate::right::it::in_right",
        "lib.rs: crate::right::it::written",
    ];
    assert_eq!(names(&output), expected);
    let calls = output.merged_graph.as_ref().expect("a graph").macro_calls();
    assert_eq!(calls.len(), 2);
    assert!(
        calls
            .iter()
            .all(|call| call.outcome == CallOutcome::Expanded)
    );
}

/// A `mod` line can come from a macro, and be the first or the second.
#[cfg(feature = "expand_macros")]
#[test]
fn a_line_that_a_macro_makes_has_its_own_module() {
    let output = Package::new(&[
        (
            "src/lib.rs",
            "macro_rules! module { ($name:ident) => { mod $name { #[path = \"../both.rs\"] mod it; } } }\n\
             module! { first }\nmod written { #[path = \"../both.rs\"] mod it; }\nmodule! { last }\n",
        ),
        ("src/both.rs", "fn both() {}\n"),
    ])
    .parse();
    let expected = [
        "lib.rs: crate::first::it::both",
        "lib.rs: crate::last::it::both",
        "lib.rs: crate::written::it::both",
    ];
    assert_eq!(names(&output), expected);
    assert_eq!(ids(&output).len(), 3);
}

/// The root file of the library is a module of a test here.
#[test]
fn a_root_file_can_be_a_module_of_another_target() {
    let output = Package::new(&[
        ("src/lib.rs", "mod inner;\nfn product() {}\n"),
        ("src/inner.rs", "fn deep() {}\n"),
        (
            "tests/all.rs",
            "#[path = \"../src/lib.rs\"]\nmod product;\n",
        ),
    ])
    .parse();
    let expected = [
        "all.rs: crate::product::inner::deep",
        "all.rs: crate::product::product",
        "lib.rs: crate::inner::deep",
        "lib.rs: crate::product",
    ];
    assert_eq!(names(&output), expected);
    // Asked for the root module of the library, the graph has one.
    let graph = output.merged_graph.as_ref().expect("a graph");
    let root = graph.get_root_module_checked().expect("the library");
    assert_eq!(root.path, ["crate"]);
}

/// rustc refuses that. The rest of the package is read all the same, as before.
#[test]
fn a_file_that_leads_to_itself_ends() {
    let output = Package::new(&[
        ("src/lib.rs", "mod a;\nmod b;\n"),
        ("src/a.rs", "#[path = \"b.rs\"]\nmod b;\nfn in_a() {}\n"),
        ("src/b.rs", "#[path = \"a.rs\"]\nmod a;\nfn in_b() {}\n"),
    ])
    .parse();
    let expected = [
        "lib.rs: crate::a::b::in_b",
        "lib.rs: crate::a::in_a",
        "lib.rs: crate::b::a::in_a",
        "lib.rs: crate::b::in_b",
    ];
    assert_eq!(names(&output), expected);
}

/// `async` is a name in edition 2015 only. The library, which has the first reading, goes on.
#[test]
fn a_file_that_does_not_parse_in_the_edition_of_one_target_is_an_error_for_that_target() {
    let package = Package::new(&[
        ("src/lib.rs", "mod both;\n"),
        ("src/both.rs", "fn async() {}\n"),
        (
            "tests/new.rs",
            "#[path = \"../src/both.rs\"]\nmod both;\nfn test() {}\n",
        ),
        ("tests/other.rs", "fn other() {}\n"),
    ]);
    let manifest = MANIFEST.replace("2021", "2015");
    let test = "[[test]]\nname = \"new\"\npath = \"tests/new.rs\"\nedition = \"2021\"\n";
    package.write("Cargo.toml", &format!("{manifest}{test}"));
    let output = package.parse();
    assert_eq!(
        names(&output),
        ["lib.rs: crate::both::async", "other.rs: crate::other"]
    );
    let graph = output.merged_graph.as_ref().expect("a graph");
    let [skipped] = &graph.skipped_targets[..] else {
        panic!("{:?}", graph.skipped_targets);
    };
    assert!(skipped.root.ends_with("tests/new.rs"));
    assert!(
        skipped.error.to_string().contains("both.rs"),
        "{}",
        skipped.error
    );
}

/// Checked with rustc 1.101: in edition 2015 `::foo::run` is the module of the package, in 2021 that of the dependency
/// `foo`. ploke reads the file for one target, and says so.
#[test]
fn a_target_with_the_root_file_of_another_one_is_told() {
    let package = Package::new(&[(
        "src/all.rs",
        "mod foo { pub fn run() {} }\npub fn main() { ::foo::run() }\n",
    )]);
    let more = "[lib]\npath = \"src/all.rs\"\n[[bin]]\nname = \"old\"\npath = \"src/all.rs\"\nedition = \"2015\"\n";
    package.write("Cargo.toml", &format!("{MANIFEST}{more}"));
    let output = package.parse();
    assert_eq!(
        names(&output),
        ["all.rs: crate::foo::run", "all.rs: crate::main"]
    );
    let skipped = output
        .merged_graph
        .as_ref()
        .expect("a graph")
        .skipped_targets
        .iter();
    let told: Vec<_> = skipped.map(|target| target.error.to_string()).collect();
    let expected =
        "the bin `old` has the same root file as the lib `shared`, and only that one is read";
    assert_eq!(told, [expected]);
}
