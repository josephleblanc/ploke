//! Where a `macro_rules!` can be named by an import.
//!
//! The reference ([macro.decl.scope]) and rustc (`define_macro` in `rustc_resolve/src/build_reduced_graph.rs`) give it
//! two scopes:
//!
//! - By path only with `#[macro_export]`, and then in the root of the crate, whatever module or block it is written in.
//! - By the order of the text, with or without the attribute: from its line to the end of the module or block around
//!   it, and further after a module with `#[macro_use]`. Only an import with a single name looks there, and not in edition
//!   2015, where that name is a path from the root.
//!
//! All sources here were given to rustc 1.101. It accepts those with links, and it refuses each import that has none
//! with E0432. The one exception is marked with "known gap".
//!
//! [macro.decl.scope]: https://doc.rust-lang.org/reference/macros-by-example.html#scoping-exporting-and-importing

use std::collections::HashMap;

use syn_parser::parser::nodes::{AnyNodeId, AsAnyNodeId, ImportNode, ImportNodeId};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::{GraphAccess, ModuleTree, ParsedCodeGraph, ParserOutput};

fn parse(edition: &str, files: &[(&str, &str)]) -> ParserOutput {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest =
        format!("[package]\nname = \"scopes\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    for (name, text) in files {
        let file = dir.path().join("src").join(name);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folder");
        std::fs::write(file, text).expect("source file");
    }
    syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses")
}

/// What the imports of one target are linked to.
struct Links<'a> {
    graph: &'a ParsedCodeGraph,
    tree: &'a ModuleTree,
    homes: HashMap<AnyNodeId, String>,
}

impl<'a> Links<'a> {
    /// `root` is the file of the target.
    fn new(output: &'a ParserOutput, root: &str) -> Self {
        let graph = output.merged_graph.as_ref().expect("a graph");
        let mut trees = output.module_trees.iter();
        let tree = trees.find(|tree| {
            let file = tree.modules()[&tree.root()].file_path();
            file.expect("a file").ends_with(root)
        });
        let tree = tree.expect("the target");
        let relations = tree.tree_relations().iter();
        let homes = relations.filter_map(|relation| match relation.rel() {
            SyntacticRelation::Contains { source, target } => {
                let home = tree.modules()[source].path.join("::");
                Some((target.as_any(), home))
            }
            _ => None,
        });
        Self {
            graph,
            tree,
            homes: homes.collect(),
        }
    }

    /// The module of an item, its name, and its docs if it has some.
    fn name(&self, id: AnyNodeId) -> String {
        let home = &self.homes[&id];
        if let AnyNodeId::Import(id) = id {
            return format!("{home} use {}", self.import(id).source_path().join("::"));
        }
        if let AnyNodeId::Macro(id) = id {
            let node = self.graph.get_macro(id).expect("a macro");
            let docs = node.docstring.as_deref().map(str::trim);
            let docs = docs.map(|docs| format!(" ({docs})")).unwrap_or_default();
            return format!("{home} macro {}{docs}", node.name);
        }
        let node = self.graph.find_node_unique(id).expect("an item");
        format!("{home} {}", node.name())
    }

    fn import(&self, id: ImportNodeId) -> &ImportNode {
        let mut imports = self.graph.use_statements().iter();
        imports.find(|import| import.id == id).expect("an import")
    }

    /// The sources of the only import of `path` in `module`, or the reason why it has none.
    fn of(&self, module: &str, path: &str) -> Result<Vec<String>, &'static str> {
        let imports = self.graph.use_statements().iter().filter(|import| {
            import.source_path().join("::") == path
                && self.homes.get(&import.id.as_any()).map(String::as_str) == Some(module)
        });
        let imports: Vec<_> = imports.collect();
        assert_eq!(imports.len(), 1, "imports of `{path}` in `{module}`");
        let import = imports[0].id;

        let relations = self.tree.tree_relations().iter();
        let sources = relations.filter_map(|relation| match relation.rel() {
            SyntacticRelation::ImportedBy { source, target } if *target == import => {
                Some(self.name(source.as_any()))
            }
            _ => None,
        });
        let mut sources: Vec<_> = sources.collect();
        sources.sort();
        let mut unresolved = self.tree.unresolved_imports().iter();
        let unresolved = unresolved.find(|unresolved| unresolved.import == import);
        match unresolved {
            Some(unresolved) => {
                assert!(sources.is_empty(), "`{path}` is linked and unresolved");
                Err(unresolved.cause.label())
            }
            None => Ok(sources),
        }
    }
}

/// The same for the import of `path` in `module`, in a library that is one file.
fn sources(edition: &str, text: &str, module: &str, path: &str) -> Result<Vec<String>, String> {
    let output = parse(edition, &[("lib.rs", text)]);
    let found = Links::new(&output, "lib.rs").of(module, path);
    found.map_err(str::to_string)
}

fn linked<const N: usize>(sources: [&str; N]) -> Result<Vec<String>, String> {
    Ok(sources.map(str::to_string).to_vec())
}

fn not_found() -> Result<Vec<String>, String> {
    Err("not found".to_string())
}

#[test]
fn an_exported_macro_is_in_the_root_and_not_in_its_module() {
    for edition in ["2015", "2021"] {
        for attribute in [
            "#[macro_export]",
            "#[macro_export(local_inner_macros)]",
            "#[cfg_attr(not(feature = \"absent\"), macro_export)]",
        ] {
            let text = format!(
                "mod a {{ pub mod b {{ {attribute} macro_rules! m {{ () => {{}} }} }} }}\n\
                 mod by_root {{ use crate::m; }}\n\
                 mod by_module {{ use crate::a::b::m; }}"
            );
            let found = |module, path| sources(edition, &text, module, path);
            let place = format!("{edition} {attribute}");
            let expected = linked(["crate::a::b macro m"]);
            assert_eq!(found("crate::by_root", "crate::m"), expected, "{place}");
            let by_module = found("crate::by_module", "crate::a::b::m");
            assert_eq!(by_module, not_found(), "{place}");
        }
    }
}

#[test]
fn a_macro_without_the_attribute_has_no_path() {
    let macros = "macro_rules! m { () => {} }\n\
                  pub mod a { macro_rules! n { () => {} } }\n\
                  pub mod b { #[cfg_attr(feature = \"absent\", macro_export)] macro_rules! o { () => {} } }\n";
    for edition in ["2015", "2021"] {
        for path in [
            "crate::m",
            "super::m",
            "crate::n",
            "crate::a::n",
            "crate::o",
            "crate::b::o",
        ] {
            let text = format!("{macros} mod user {{ use {path}; }}");
            let found = sources(edition, &text, "crate::user", path);
            assert_eq!(found, not_found(), "{edition} {path}");
        }
        let text = format!("{macros} use self::m;");
        assert_eq!(sources(edition, &text, "crate", "self::m"), not_found());
    }
}

#[test]
fn a_glob_import_takes_exported_macros_from_the_root_only() {
    let text = "/// not exported\nmacro_rules! m { () => {} }\n\
                mod a { #[macro_export] macro_rules! n { () => {} } pub fn act() {} }\n\
                mod of_root { use crate::*; }\n\
                mod of_module { use crate::a::*; }";
    let root = linked([
        "crate a",
        "crate of_module",
        "crate of_root",
        "crate::a macro n",
    ]);
    assert_eq!(sources("2021", text, "crate::of_root", "crate"), root);
    let module = linked(["crate::a act"]);
    assert_eq!(
        sources("2021", text, "crate::of_module", "crate::a"),
        module
    );
}

#[test]
fn a_macro_stands_beside_a_module_and_a_function_of_its_name() {
    let text = "pub mod m { #[macro_export] macro_rules! m { () => {} } }\n\
                pub fn f() {}\n\
                mod a { #[macro_export] macro_rules! f { () => {} } }\n\
                mod user { use crate::m; use crate::f; }";
    let found = |path| sources("2021", text, "crate::user", path);
    assert_eq!(found("crate::m"), linked(["crate m", "crate::m macro m"]));
    assert_eq!(found("crate::f"), linked(["crate f", "crate::a macro f"]));
}

#[test]
fn a_macro_is_exported_from_a_block_too() {
    let text = "const _: () = { #[macro_export] macro_rules! m { () => {} } };\n\
                fn body() { #[macro_export] macro_rules! n { () => {} } }\n\
                mod user { use crate::m; use crate::n; }";
    let found = |path| sources("2021", text, "crate::user", path);
    assert_eq!(found("crate::m"), linked(["crate macro m"]));
    // Known gap: rustc finds it, but the graph has nothing of what is in the body of a function.
    assert_eq!(found("crate::n"), not_found());
}

#[test]
fn only_the_macro_whose_condition_holds_is_exported() {
    let text = "#[cfg(not(feature = \"absent\"))]\nmod a {\n/// on\n#[macro_export]\nmacro_rules! m { () => {} } }\n\
                #[cfg(feature = \"absent\")]\nmod b {\n/// off\n#[macro_export]\nmacro_rules! m { () => {} } }\n\
                mod user { use crate::m; }";
    let found = sources("2021", text, "crate::user", "crate::m");
    assert_eq!(found, linked(["crate::a macro m (on)"]));
}

#[test]
fn a_re_export_gives_a_macro_a_path() {
    let text = "mod a { macro_rules! m { () => {} } pub(crate) use m; }\n\
                mod b { #[macro_export] macro_rules! n { () => {} } pub use n as renamed; }\n\
                mod user { use crate::a::m; use crate::b::renamed; }";
    let found = |module, path| sources("2021", text, module, path);
    assert_eq!(found("crate::a", "m"), linked(["crate::a macro m"]));
    assert_eq!(found("crate::b", "n"), linked(["crate::b macro n"]));
    let user = "crate::user";
    assert_eq!(found(user, "crate::a::m"), linked(["crate::a use m"]));
    assert_eq!(found(user, "crate::b::renamed"), linked(["crate::b use n"]));
}

#[test]
fn a_single_name_is_a_macro_from_further_up_in_the_text() {
    let one = "/// one\nmacro_rules! m { () => {} }\n";
    let two = "/// two\nmacro_rules! m { () => {} }\n";
    let user = "mod user { pub(crate) use m; }\n";
    for (text, expected) in [
        (format!("{one}{user}"), linked(["crate macro m (one)"])),
        (format!("{user}{one}"), not_found()),
        (format!("{one}{two}{user}"), linked(["crate macro m (two)"])),
        (format!("{one}{user}{two}"), linked(["crate macro m (one)"])),
        // The module between them ends its own macro.
        (
            format!("{one} mod a {{ {two} }} {user}"),
            linked(["crate macro m (one)"]),
        ),
        (
            format!("{one} #[macro_use] mod a {{ {two} }} {user}"),
            linked(["crate::a macro m (two)"]),
        ),
        (
            format!("{one} mod a {{ #![macro_use] {two} }} {user}"),
            linked(["crate::a macro m (two)"]),
        ),
        (
            format!("#[macro_use] mod a {{ #[macro_use] mod b {{ {one} }} }} {user}"),
            linked(["crate::a::b macro m (one)"]),
        ),
        (
            format!("#[macro_use] mod a {{ mod b {{ {one} }} }} {user}"),
            not_found(),
        ),
        (
            format!("mod a {{ #[macro_use] mod b {{ {one} }} }} {user}"),
            not_found(),
        ),
    ] {
        let found = sources("2021", &text, "crate::user", "m");
        assert_eq!(found, expected, "{text}");
    }
    // Here the name is a path from the root.
    let text = format!("{one}{user}");
    assert_eq!(sources("2015", &text, "crate::user", "m"), not_found());
}

#[test]
fn a_block_is_around_its_imports_and_ends_its_macros() {
    let text = "/// around\nmacro_rules! m { () => {} }\n\
                const _: () = { mod own { pub(crate) use m; }\n\
                /// inside\nmacro_rules! m { () => {} } use m; };\n\
                mod user { pub(crate) use m; }";
    let found = |module| sources("2021", text, module, "m");
    assert_eq!(found("crate"), linked(["crate macro m (inside)"]));
    assert_eq!(found("crate::own"), linked(["crate macro m (around)"]));
    assert_eq!(found("crate::user"), linked(["crate macro m (around)"]));
}

#[test]
fn a_macro_of_the_text_hides_one_of_the_root() {
    let text = "/// named\n#[macro_export]\nmacro_rules! m { () => {} }\n\
                mod a {\n/// nearer\nmacro_rules! m { () => {} } pub(crate) use m; }\n\
                mod user { use crate::m; }";
    let found = |module, path| sources("2021", text, module, path);
    assert_eq!(
        found("crate::a", "m"),
        linked(["crate::a macro m (nearer)"])
    );
    let by_path = found("crate::user", "crate::m");
    assert_eq!(by_path, linked(["crate macro m (named)"]));

    // In the root both are there.
    let text = "mod a {\n/// named\n#[macro_export]\nmacro_rules! m { () => {} } }\n\
                /// nearer\nmacro_rules! m { () => {} }\nuse m as other;";
    let root = sources("2021", text, "crate", "m");
    assert_eq!(root, linked(["crate macro m (nearer)"]));
}

// The order of the text goes through the files, in the order of their `mod name;`.
#[test]
fn macros_go_from_file_to_file_in_the_order_of_the_modules() {
    let macros = "/// first\nmacro_rules! m { () => {} }\n/// last\nmacro_rules! m { () => {} }\n";
    let inner = format!("#![macro_use]\n{macros}");
    let user = "pub(crate) use m;";
    for (lib, all_macros, expected) in [
        (
            "#[macro_use]\nmod z_macros;\nmod a_user;",
            macros,
            linked(["crate::z_macros macro m (last)"]),
        ),
        (
            "mod z_macros;\nmod a_user;",
            &inner,
            linked(["crate::z_macros macro m (last)"]),
        ),
        ("mod z_macros;\nmod a_user;", macros, not_found()),
        (
            "mod a_user;\n#[macro_use]\nmod z_macros;",
            macros,
            not_found(),
        ),
    ] {
        let files = [
            ("lib.rs", lib),
            ("z_macros.rs", all_macros),
            ("a_user.rs", user),
        ];
        let output = parse("2021", &files);
        let found = Links::new(&output, "lib.rs").of("crate::a_user", "m");
        assert_eq!(found.map_err(str::to_string), expected, "{lib}");
    }
}

#[test]
fn each_target_has_its_own_root() {
    let shared = "#[macro_export]\nmacro_rules! both { () => {} }";
    let output = parse(
        "2021",
        &[
            (
                "lib.rs",
                "pub mod shared; pub mod a { #[macro_export] macro_rules! m { () => {} } }",
            ),
            (
                "main.rs",
                "mod shared; mod own { #[macro_export] macro_rules! n { () => {} } }\n\
                 mod right { use scopes::m; use crate::n; use crate::both; }\n\
                 mod wrong { use crate::m; use scopes::n; use scopes::a::m as by_module; }\n\
                 fn main() {}",
            ),
            ("shared.rs", shared),
        ],
    );
    let program = Links::new(&output, "main.rs");
    let homes_of_library = Links::new(&output, "lib.rs").homes;
    let program = Links {
        homes: homes_of_library.into_iter().chain(program.homes).collect(),
        ..program
    };
    let found = |module, path| program.of(module, path).map_err(str::to_string);
    let right = "crate::right";
    assert_eq!(found(right, "scopes::m"), linked(["crate::a macro m"]));
    assert_eq!(found(right, "crate::n"), linked(["crate::own macro n"]));
    let both = linked(["crate::shared macro both"]);
    assert_eq!(found(right, "crate::both"), both);
    for path in ["crate::m", "scopes::n", "scopes::a::m"] {
        assert_eq!(found("crate::wrong", path), not_found(), "{path}");
    }
}
