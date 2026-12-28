//! Each `mod name;` leads to the file that rustc reads for it, and a module's path comes from its
//! declarations.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use syn_parser::parser::graph::GraphNode;
use syn_parser::parser::nodes::TypeDefNode;
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::{GraphAccess, ParsedCodeGraph, try_run_phases_and_merge};

fn parse(files: &[(&str, &str)]) -> (ParsedCodeGraph, Vec<ModuleTree>) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest = "[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (file, text) in files {
        let file = dir.path().join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
        std::fs::write(file, text).expect("source file");
    }
    let mut output = try_run_phases_and_merge(dir.path()).expect("the package parses");
    let trees = output.extract_module_trees();
    (output.extract_merged_graph().expect("a graph"), trees)
}

/// The file of each file module, by its path in the crate.
fn files(graph: &ParsedCodeGraph) -> BTreeMap<String, String> {
    let root = graph.modules().iter().filter_map(|module| {
        let file = module.file_path()?;
        let source = file.ancestors().find(|dir| dir.ends_with("src"))?;
        let file = file.strip_prefix(source).ok()?.display().to_string();
        assert_eq!(module.path.last(), Some(&module.name), "{file}");
        Some((module.path.join("::"), file))
    });
    root.collect()
}

fn expect(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let pairs = pairs.iter().map(|(a, b)| (a.to_string(), b.to_string()));
    pairs.collect()
}

#[test]
fn a_file_mounted_with_a_path_attribute_can_declare_modules() {
    let (graph, trees) = parse(&[
        ("src/lib.rs", "#[path = \"sub/other.rs\"]\npub mod p;\n"),
        (
            "src/sub/other.rs",
            "pub mod child;\npub mod inline { pub mod deep; }\n",
        ),
        ("src/sub/child.rs", "pub struct Child;\n"),
        ("src/sub/inline/deep.rs", "pub struct Deep;\n"),
        ("src/sub/unused.rs", "pub struct Unused;\n"),
    ]);
    let expected = expect(&[
        ("crate", "lib.rs"),
        ("crate::p", "sub/other.rs"),
        ("crate::p::child", "sub/child.rs"),
        ("crate::p::inline::deep", "sub/inline/deep.rs"),
    ]);
    assert_eq!(files(&graph), expected);
    let types: BTreeSet<_> = graph.defined_types().iter().map(|ty| ty.name()).collect();
    assert_eq!(types, BTreeSet::from(["Child", "Deep"]));

    let links = trees[0].tree_relations().iter().filter(|link| {
        matches!(
            link.rel(),
            SyntacticRelation::ResolvesToDefinition { .. } | SyntacticRelation::CustomPath { .. }
        )
    });
    assert_eq!(links.count(), 3);
    for module in trees[0].modules().values() {
        let stored = graph.modules().iter().find(|node| node.id == module.id);
        assert_eq!(stored.map(|node| &node.path), Some(&module.path));
    }
}

#[test]
fn a_path_attribute_starts_at_the_folder_that_rustc_uses() {
    let (graph, _) = parse(&[
        (
            "src/lib.rs",
            "pub mod a;\npub mod b;\npub mod inl {\n    #[path = \"x.rs\"]\n    pub mod p;\n}\n#[path = \"moved\"]\npub mod dir { pub mod y; }\n",
        ),
        (
            "src/a.rs",
            "#[path = \"beside.rs\"]\npub mod p;\npub mod inl {\n    #[path = \"x.rs\"]\n    pub mod q;\n}\npub mod c;\n",
        ),
        (
            "src/b/mod.rs",
            "#[path = \"in_b.rs\"]\npub mod p;\npub mod c;\n",
        ),
        ("src/inl/x.rs", "pub struct A;\n"),
        ("src/moved/y.rs", "pub struct B;\n"),
        ("src/beside.rs", "pub struct C;\n"),
        ("src/a/inl/x.rs", "pub struct D;\n"),
        ("src/a/c.rs", "pub struct E;\n"),
        ("src/b/in_b.rs", "pub struct F;\n"),
        ("src/b/c/mod.rs", "pub struct G;\n"),
    ]);
    let expected = expect(&[
        ("crate", "lib.rs"),
        ("crate::a", "a.rs"),
        ("crate::a::c", "a/c.rs"),
        ("crate::a::inl::q", "a/inl/x.rs"),
        ("crate::a::p", "beside.rs"),
        ("crate::b", "b/mod.rs"),
        ("crate::b::c", "b/c/mod.rs"),
        ("crate::b::p", "b/in_b.rs"),
        ("crate::dir::y", "moved/y.rs"),
        ("crate::inl::p", "inl/x.rs"),
    ]);
    assert_eq!(files(&graph), expected);
}

#[test]
fn an_unused_file_does_not_take_the_place_of_a_module() {
    let (graph, _) = parse(&[
        (
            "src/lib.rs",
            "#[path = \"other.rs\"]\npub mod p;\npub mod q {}\n",
        ),
        ("src/other.rs", "pub struct Used;\n"),
        ("src/p.rs", "pub struct Unused;\n"),
        ("src/p/mod.rs", "pub struct AlsoUnused;\n"),
        ("src/q.rs", "pub struct NotThis;\n"),
    ]);
    let expected = expect(&[("crate", "lib.rs"), ("crate::p", "other.rs")]);
    assert_eq!(files(&graph), expected);
    assert_eq!(graph.defined_types().len(), 1);
}

#[test]
fn a_program_finds_its_own_modules() {
    let manifest = "[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[[bin]]\nname = \"tool\"\npath = \"src/cli/start.rs\"\n";
    let (graph, _) = parse(&[
        ("Cargo.toml", manifest),
        ("src/lib.rs", "pub mod r#type;\n"),
        ("src/type.rs", "pub struct Kind;\n"),
        ("src/cli/start.rs", "mod helper;\nfn main() {}\n"),
        ("src/cli/helper.rs", "pub struct Helper;\n"),
    ]);
    let names: BTreeSet<_> = graph.defined_types().iter().map(|ty| ty.name()).collect();
    assert_eq!(names, BTreeSet::from(["Helper", "Kind"]));
    let helper = graph.modules().iter().find(|module| {
        let file = module.file_path();
        file.is_some_and(|file| file.ends_with(Path::new("cli/helper.rs")))
    });
    let path = &helper.expect("helper.rs").path;
    assert_eq!(path.join("::"), "crate::helper");
}

#[test]
fn conditional_attributes_are_applied() {
    let lib = r#"
#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(windows, path = "windows.rs")]
pub mod imp;
#[cfg_attr(unix, cfg(windows))]
pub fn removed() {}
#[cfg_attr(unix, cfg_attr(not(windows), inline, cfg(unix)))]
pub fn kept() {}
const _: () = {
    #[cfg_attr(unix, cfg(windows))]
    impl Clone for S {}
};
pub struct S;
impl S {
    #[cfg_attr(windows, inline)]
    pub fn plain(&self) {}
}
"#;
    for edition in ["2015", "2021"] {
        let manifest =
            format!("[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        let (graph, _) = parse(&[
            ("Cargo.toml", &manifest),
            ("src/lib.rs", lib),
            ("src/unix.rs", "pub struct Unix;\n"),
            ("src/windows.rs", "pub struct Windows;\n"),
        ]);
        let expected = expect(&[("crate", "lib.rs"), ("crate::imp", "unix.rs")]);
        assert_eq!(files(&graph), expected, "{edition}");

        let functions = graph.functions();
        assert_eq!(functions.len(), 1, "{edition}");
        let kept = &functions[0];
        let names: Vec<_> = kept.attributes.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["cfg_attr", "cfg_attr", "inline"], "{edition}");
        assert_eq!(kept.cfgs, ["unix"], "{edition}");
        // The text of the item still starts at its first attribute.
        assert!(lib[kept.span.0..kept.span.1].starts_with("#[cfg_attr(unix, cfg_attr(not"));

        assert_eq!(graph.impls().len(), 1, "{edition}");
        let plain = &graph.impls()[0].methods[0];
        assert_eq!(plain.attributes.len(), 1, "{edition}");
    }
}

// Shape from `serde_derive_internals`: its library is `lib.rs` beside `src`.
#[test]
fn a_library_outside_src_can_mount_src_mod_rs() {
    let manifest = "[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\npath = \"lib.rs\"\n";
    let (graph, _) = parse(&[
        ("Cargo.toml", manifest),
        ("lib.rs", "#[path = \"src/mod.rs\"]\npub mod internals;\n"),
        ("src/mod.rs", "pub mod ty;\n"),
        ("src/ty.rs", "pub struct Kind;\n"),
    ]);
    let expected = expect(&[
        ("crate::internals", "mod.rs"),
        ("crate::internals::ty", "ty.rs"),
    ]);
    assert_eq!(files(&graph), expected);
    assert_eq!(graph.defined_types().len(), 1);
}

// A workspace member such as `../other` has dots in the paths of its files.
#[test]
fn a_package_path_with_dots_finds_its_modules() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let package = dir.path().join("other");
    std::fs::create_dir_all(package.join("src")).expect("package");
    std::fs::create_dir(dir.path().join("workspace")).expect("workspace");
    let manifest = "[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(package.join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(package.join("src/lib.rs"), "pub mod inner;\n").expect("lib.rs");
    std::fs::write(package.join("src/inner.rs"), "pub struct Inner;\n").expect("inner.rs");
    let mut output = try_run_phases_and_merge(&dir.path().join("workspace/../other"))
        .expect("the package parses");
    let graph = output.extract_merged_graph().expect("a graph");
    let expected = expect(&[("crate", "lib.rs"), ("crate::inner", "inner.rs")]);
    assert_eq!(files(&graph), expected);
}

// A field was stored as `idunnamed_fieldLamp\0`, and a struct lost every field after the 255th.
#[test]
fn fields_keep_their_names_and_none_is_lost() {
    let many: String = (0..300).map(|n| format!("f{n}: u8, ")).collect();
    let lib = format!(
        "pub struct Lamp {{ pub id: u8, pub r#type: u8 }}\npub struct Pair(u8, u16);\n\
         pub union Either {{ a: u8, b: i8 }}\npub struct Many {{ {many} }}\n"
    );
    for edition in ["2015", "2021"] {
        let manifest =
            format!("[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        let (graph, _) = parse(&[("Cargo.toml", &manifest), ("src/lib.rs", &lib)]);
        let fields = |name: &str| -> Vec<Option<String>> {
            let mut types = graph.defined_types().iter();
            let fields = types.find_map(|node| match node {
                TypeDefNode::Struct(node) if node.name == name => Some(&node.fields),
                TypeDefNode::Union(node) if node.name == name => Some(&node.fields),
                _ => None,
            });
            let fields = fields.expect("the type").iter();
            fields.map(|field| field.name.clone()).collect()
        };
        let named =
            |names: &[&str]| -> Vec<_> { names.iter().map(|n| Some(n.to_string())).collect() };
        assert_eq!(fields("Lamp"), named(&["id", "r#type"]), "{edition}");
        assert_eq!(fields("Pair"), [None, None], "{edition}");
        assert_eq!(fields("Either"), named(&["a", "b"]), "{edition}");
        assert_eq!(fields("Many").len(), 300, "{edition}");
    }
}
