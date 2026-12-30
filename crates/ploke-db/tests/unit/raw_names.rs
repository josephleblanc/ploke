//! A name that is a keyword is written `r#match`. The lookups find it with and without `r#`.

use std::path::{Path, PathBuf};

use ploke_core::io_types::EmbeddingData;
use ploke_db::Database;
use ploke_db::helpers::{
    graph_resolve_edges, graph_resolve_exact, keep_items_of, keep_modules_at,
    resolve_nodes_by_canon,
};

const LIB: &str = "\
pub fn r#match() {}
pub fn matches() {}
pub fn r#plain() {}
pub fn typed() {}
pub mod r#type {
    pub struct r#struct;
    impl r#struct { pub fn r#fn(&self) {} }
    pub struct Other;
    impl Other { pub fn r#fn(&self) {} }
    pub mod r#type {}
}
pub mod r#loop;
";
const LOOP: &str = "pub const r#static: u8 = 1;\n";

struct Stored {
    /// Its name has a `#` too.
    folder: PathBuf,
    db: Database,
    _parent: tempfile::TempDir,
}

fn stored() -> Stored {
    let parent = tempfile::tempdir().expect("a folder");
    let folder = parent.path().join("in c#");
    std::fs::create_dir_all(folder.join("src")).expect("a folder");
    let manifest = "[package]\nname = \"raw\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(folder.join("Cargo.toml"), manifest).expect("a manifest");
    std::fs::write(folder.join("src/lib.rs"), LIB).expect("a file");
    std::fs::write(folder.join("src/loop.rs"), LOOP).expect("a file");
    let mut output = syn_parser::try_run_phases_and_merge(&folder).expect("the package parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let db = Database::init_with_schema().expect("a database");
    db.store_crate(graph, &trees).expect("stored");
    Stored {
        folder,
        db,
        _parent: parent,
    }
}

fn path(module: &str) -> Vec<String> {
    module.split("::").map(str::to_string).collect()
}

/// The code of each item.
fn code(items: &[EmbeddingData]) -> Vec<&'static str> {
    let source = |item: &EmbeddingData| match item.file_path.ends_with("loop.rs") {
        true => LOOP,
        false => LIB,
    };
    let code = items.iter();
    let code = code.map(|item| &source(item)[item.start_byte..item.end_byte]);
    code.collect()
}

#[test]
fn an_item_is_found_by_both_spellings_of_its_name() {
    let Stored { folder, db, .. } = &stored();
    let cases = [
        (
            "function",
            "lib.rs",
            "crate",
            "match",
            "pub fn r#match() {}",
        ),
        (
            "function",
            "lib.rs",
            "crate",
            "matches",
            "pub fn matches() {}",
        ),
        (
            "function",
            "lib.rs",
            "crate",
            "plain",
            "pub fn r#plain() {}",
        ),
        ("function", "lib.rs", "crate", "typed", "pub fn typed() {}"),
        (
            "struct",
            "lib.rs",
            "crate::type",
            "struct",
            "pub struct r#struct;",
        ),
        (
            "const",
            "loop.rs",
            "crate::loop",
            "static",
            "pub const r#static: u8 = 1;",
        ),
    ];
    let raw = |name: &str| name.replace("crate::", "crate::r#");
    for (table, file, module, name, expected) in cases {
        let file = folder.join("src").join(file);
        for module in [path(module), path(&raw(module))] {
            for name in [name.to_string(), format!("r#{name}")] {
                let place = format!("{module:?} {name}");
                let found = graph_resolve_exact(db, table, &file, &module, &name);
                let found = found.unwrap_or_else(|error| panic!("{place}: {error}"));
                assert_eq!(code(&found), [expected], "{place}");
                let found = resolve_nodes_by_canon(db, table, &module, &name).expect("a lookup");
                assert_eq!(code(&found), [expected], "{place}, in any file");
                let links = graph_resolve_edges(db, table, &file, &module, &name).expect("links");
                let id = graph_resolve_exact(db, table, &file, &module, &name).expect("it")[0].id;
                assert!(!links.is_empty(), "{place}");
                assert!(
                    links
                        .iter()
                        .all(|link| link.source_id == id || link.target_id == id)
                );
            }
        }
    }
}

#[test]
fn no_other_name_is_found() {
    let Stored { folder, db, .. } = &stored();
    let find = |file: &Path, module: &str, name: &str| {
        let found = graph_resolve_exact(db, "function", file, &path(module), name);
        found.expect("a lookup").len()
    };
    let lib = folder.join("src/lib.rs");
    for name in [
        "matc",
        "r#matc",
        "r#r#match",
        "#match",
        "r#",
        "",
        "Match",
        "r",
    ] {
        assert_eq!(find(&lib, "crate", name), 0, "{name}");
    }
    for module in [
        "crate::r#typ",
        "crate::r#r#type",
        "r#type",
        "crate::type::none",
        "crate::#",
    ] {
        assert_eq!(find(&lib, module, "match"), 0, "{module}");
    }
    assert_eq!(find(&folder.join("src/loop.rs"), "crate", "match"), 0);
}

#[test]
fn owners_and_modules_are_told_apart_by_both_spellings() {
    let Stored { folder, db, .. } = &stored();
    let lib = folder.join("src/lib.rs");
    let methods = graph_resolve_exact(db, "method", &lib, &path("crate::type"), "fn");
    let methods = methods.expect("a lookup");
    assert_eq!(methods.len(), 2);
    let of = |owner: &str| {
        let kept = keep_items_of(db, methods.clone(), owner).expect("a lookup");
        kept.iter().map(|item| item.id).collect::<Vec<_>>()
    };
    assert_eq!(of("struct"), of("r#struct"));
    assert_eq!(of("struct").len(), 1);
    assert_eq!(of("Other").len(), 1);
    assert_ne!(of("struct"), of("Other"));
    assert!(of("struc").is_empty());

    let modules = resolve_nodes_by_canon(db, "module", &path("crate::type"), "type");
    let modules = modules.expect("a lookup");
    assert_eq!(modules.len(), 2);
    for spelling in ["crate::type", "crate::r#type"] {
        let own = keep_modules_at(db, modules.clone(), &path(spelling)).expect("a lookup");
        assert_eq!(own.len(), 1, "{spelling}");
        assert!(code(&own)[0].starts_with("pub mod r#type {\n    pub struct"));
    }
}
