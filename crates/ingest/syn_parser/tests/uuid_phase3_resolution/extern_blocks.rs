//! Functions and statics in `extern` blocks are items of the module around the block.

use syn_parser::parser::nodes::{AsAnyNodeId, GraphNode};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::{GraphAccess, ParserOutput, error::SynParserError, try_run_phases_and_merge};

fn parse(edition: &str, text: &str) -> Result<ParserOutput, SynParserError> {
    let dir = tempfile::tempdir().expect("temporary folder");
    let manifest =
        format!("[package]\nname = \"foreign\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
    std::fs::create_dir(dir.path().join("src")).expect("folder");
    std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
    std::fs::write(dir.path().join("src/lib.rs"), text).expect("source file");
    try_run_phases_and_merge(dir.path())
}

const BLOCKS: &str = r#"
pub struct Lamp;
mod raw {
    use super::Lamp;
    #[cfg(windows)]
    extern "system" { fn only_on_windows(); }
    #[cfg(unix)]
    extern "C" {
        /// Counts.
        pub fn strlen(text: *const u8) -> usize;
        fn printf(format: *const u8, ...) -> i32;
        #[cfg(windows)]
        fn also_only_on_windows();
        pub static mut CURRENT: Lamp;
    }
    fn normal() {}
}
use raw::strlen;
"#;

#[test]
fn the_items_of_an_extern_block_are_items_of_its_module() {
    for edition in ["2015", "2021"] {
        // In edition 2015, `use` paths start at the crate root, as `raw::strlen` does.
        let output = parse(edition, BLOCKS).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        let mut functions: Vec<_> = graph.functions().iter().collect();
        functions.sort_by_key(|node| node.name());
        let found: Vec<_> = functions
            .iter()
            .map(|node| (node.name(), node.parameters.len(), node.body.is_some()))
            .collect();
        // Only a function with a body is not from an `extern` block.
        let expected = [
            ("normal", 0, true),
            ("printf", 1, false),
            ("strlen", 1, false),
        ];
        assert_eq!(found, expected, "edition {edition}");
        let strlen = functions[2];
        assert!(strlen.return_type.is_some());
        assert_eq!(strlen.docstring.as_deref().map(str::trim), Some("Counts."));
        assert_eq!(strlen.cfgs, ["unix"]);
        let text = &BLOCKS[strlen.span.0..strlen.span.1];
        assert!(
            text.ends_with("pub fn strlen(text: *const u8) -> usize;"),
            "{text}"
        );

        let current = &graph.statics()[0];
        assert_eq!((current.name(), graph.statics().len()), ("CURRENT", 1));
        assert!(current.is_mutable && current.value.is_none());

        let raw = graph.modules().iter().find(|module| module.name() == "raw");
        let items = raw.and_then(|module| module.items()).expect("items");
        for id in [strlen.id.as_any(), current.id.as_any()] {
            assert!(items.iter().any(|item| item.as_any() == id));
        }
        let mut links = output.module_trees[0].tree_relations().iter();
        assert!(
            links.any(|link| matches!(link.rel(),
            SyntacticRelation::ImportedBy { source, .. } if source.as_any() == strlen.id.as_any()))
        );
    }
}

#[test]
fn an_extern_block_can_say_what_is_safe() {
    let text = r#"
unsafe extern "C" {
    pub safe fn abs(value: i32) -> i32;
    pub unsafe fn free(memory: *mut u8);
    safe static LIMIT: i32;
    pub unsafe static HOOK: unsafe extern "C" fn(i32);
}
"#;
    let output = parse("2024", text).expect("the package parses");
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut names: Vec<_> = graph.functions().iter().map(|node| node.name()).collect();
    names.extend(graph.statics().iter().map(|node| node.name()));
    names.sort();
    assert_eq!(names, ["HOOK", "LIMIT", "abs", "free"]);
}

// Nightly Rust has them, and `wasm_bindgen` turns them into structs. The graph has no node for either.
#[test]
fn types_of_extern_blocks_are_reported() {
    let text = "mod js { extern \"C\" { type Opaque; #[cfg(windows)] type Off; } }\n\
                #[cfg(windows)] mod gone { extern \"C\" { type Hidden; } }\n";
    for edition in ["2015", "2021"] {
        let output = parse(edition, text).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        let found = graph.foreign_types().iter().map(|node| &node.name[..]);
        assert_eq!(found.collect::<Vec<_>>(), ["Opaque"], "edition {edition}");
        let js = graph.modules().iter().find(|module| module.name() == "js");
        assert_eq!(graph.foreign_types()[0].owner, js.expect("module `js`").id);
    }
}
