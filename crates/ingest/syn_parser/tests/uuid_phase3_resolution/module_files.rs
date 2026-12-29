//! Each `mod name;` leads to the file that rustc reads for it, and a module's path comes from its
//! declarations.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use syn_parser::parser::graph::GraphNode;
use syn_parser::parser::nodes::{FieldNode, TypeDefNode};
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
        assert!(
            lib[kept.span.written().expect("in the file")]
                .starts_with("#[cfg_attr(unix, cfg_attr(not")
        );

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

// Shapes from `hyper` 1.7.0 (methods) and `self_cell` 1.2.2 (two methods of one name).
#[test]
fn conditions_on_parts_of_items_are_applied() {
    let lib = r#"
pub struct Lamp { #[cfg(windows)] pub off: u8, #[cfg(unix)] pub on: u8, #[cfg(test)] pub tried: u8 }
pub struct Pair(#[cfg(windows)] u8, u16);
pub union Either { #[cfg(windows)] a: u8, b: i8 }
pub enum Kind {
    #[cfg(windows)] Off,
    #[cfg_attr(unix, cfg(windows))] AlsoOff,
    On { #[cfg(windows)] off: u8, on: u8 },
    Tuple(#[cfg(windows)] u8, u16),
}
impl Lamp {
    #[cfg(windows)] pub fn same(&self) -> u8 { 1 }
    #[cfg(not(windows))] pub fn same(&self) -> u8 { 2 }
    #[cfg(windows)] const OFF: u8 = 0;
    #[cfg(windows)] make! {}
}
pub trait Glow {
    #[cfg(windows)] type Off: Clone;
    type On: Copy;
    #[cfg(windows)] const OFF: u8;
    #[cfg(windows)] fn off(&self);
    fn on(&self);
}
impl Glow for Lamp { #[cfg(windows)] type Off = u8; type On = u8; fn on(&self) {} }
"#;
    for edition in ["2015", "2021"] {
        let manifest =
            format!("[package]\nname = \"files\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        let (graph, _) = parse(&[("Cargo.toml", &manifest), ("src/lib.rs", lib)]);
        let mut parts = Vec::new();
        let of_fields = |parts: &mut Vec<String>, owner: &str, fields: &[FieldNode]| {
            for field in fields {
                let name = field.name.as_deref().unwrap_or("_");
                parts.push(format!("{owner}.{name}"));
            }
        };
        for node in graph.defined_types() {
            match node {
                TypeDefNode::Struct(node) => of_fields(&mut parts, &node.name, &node.fields),
                TypeDefNode::Union(node) => of_fields(&mut parts, &node.name, &node.fields),
                TypeDefNode::Enum(node) => {
                    for variant in &node.variants {
                        parts.push(format!("Kind::{}", variant.name));
                        of_fields(&mut parts, &variant.name, &variant.fields);
                    }
                }
                other => panic!("{other:?}"),
            }
        }
        let expected = [
            "Lamp.on",
            "Lamp.tried",
            "Pair._",
            "Either.b",
            "Kind::On",
            "On.on",
            "Kind::Tuple",
            "Tuple._",
        ];
        assert_eq!(parts, expected, "{edition}");

        let mut parts = Vec::new();
        for node in graph.impls() {
            parts.extend(node.methods.iter().map(|item| item.name.as_str()));
            parts.extend(node.assoc_consts.iter().map(|item| item.name.as_str()));
            parts.extend(node.assoc_types.iter().map(|item| item.name.as_str()));
        }
        assert_eq!(parts, ["same", "on", "On"], "{edition}");
        let node = &graph.traits()[0];
        assert_eq!(node.methods.len(), 1, "{edition}");
        assert_eq!(node.assoc_consts.len(), 0, "{edition}");
        assert_eq!(node.assoc_types.len(), 1, "{edition}");
        let bounds = node.associated_type_bounds.iter();
        let bounds = bounds.map(|b| (b.associated_type_index, &*b.associated_type_name));
        assert_eq!(bounds.collect::<Vec<_>>(), [(0, "On")], "{edition}");
        assert_eq!(graph.macro_calls().len(), 0, "{edition}");
    }
}

// The text of an inactive part belongs to the item, so a change in it changes the item's hash.
#[test]
fn a_change_in_an_inactive_part_is_noticed() {
    let hash = |ty: &str| {
        let lib = format!("pub struct Lamp {{ #[cfg(windows)] pub off: {ty}, pub on: u8 }}\n");
        let (graph, _) = parse(&[("src/lib.rs", &lib)]);
        match &graph.defined_types()[0] {
            TypeDefNode::Struct(node) => node.tracking_hash,
            other => panic!("{other:?}"),
        }
    };
    assert_ne!(hash("u8"), hash("u16"));
}
