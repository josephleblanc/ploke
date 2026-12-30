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
        let text = &BLOCKS[strlen.span.written().expect("in the file")];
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
    for edition in ["2015", "2024"] {
        let output = parse(edition, text).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        let functions = graph.functions().iter();
        let functions =
            functions.map(|node| (node.name(), node.header.is_unsafe, node.span.written()));
        let mut found: Vec<_> = functions.collect();
        let statics = graph.statics().iter();
        // Whether a static is safe is not stored.
        found.extend(statics.map(|node| (node.name(), true, node.span.written())));
        found.sort_by_key(|item| item.0);
        let expected = [
            (
                "HOOK",
                true,
                "pub unsafe static HOOK: unsafe extern \"C\" fn(i32);",
            ),
            ("LIMIT", true, "safe static LIMIT: i32;"),
            ("abs", false, "pub safe fn abs(value: i32) -> i32;"),
            ("free", true, "pub unsafe fn free(memory: *mut u8);"),
        ];
        let expected = expected.map(|(name, is_unsafe, code)| {
            let start = text.find(code).expect("the item");
            (name, is_unsafe, Some(start..start + code.len()))
        });
        assert_eq!(found, expected, "edition {edition}");
    }
}

/// The words that `syn` 1 does not know are in the text of a body and of a value too.
#[test]
fn the_code_around_an_unsafe_extern_block_is_kept_as_written() {
    let text = "\u{feff}#!/usr/bin/env run
fn body() { unsafe extern \"C\" { safe fn inner(); } inner() }
const VALUE: u8 = { unsafe extern \"C\" { safe static HIDDEN: u8; } 1 };
macro_rules! later { () => { unsafe extern \"C\" { safe fn given(); } } }
";
    let read = |edition: &str| {
        let mut output = parse(edition, text).expect("the package parses");
        let graph = output.extract_merged_graph().expect("a graph");
        let body = graph.functions().iter().find(|node| node.name() == "body");
        let body = body.expect("the function").clone();
        let value = graph.consts()[0].value.clone();
        (body.body, body.span, value, graph.macros()[0].body.clone())
    };
    let (body, span, value, rules) = read("2015");
    let whole = |code: &str| {
        code.parse::<proc_macro2::TokenStream>()
            .unwrap()
            .to_string()
    };
    let block = "{ unsafe extern \"C\" { safe fn inner(); } inner() }";
    assert_eq!(body, Some(whole(block)));
    assert_eq!(
        &text[span.written().expect("in the file")],
        format!("fn body() {block}")
    );
    let block = "{ unsafe extern \"C\" { safe static HIDDEN: u8; } 1 }";
    assert_eq!(value, Some(whole(block)));
    let macro_body = "() => { unsafe extern \"C\" { safe fn given(); } }";
    assert_eq!(rules, Some(whole(macro_body)));
    assert_eq!(read("2015"), read("2021"));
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

// `#[wasm_bindgen]` makes methods of the functions, so two constructors do not clash. `js-sys` has many.
#[test]
fn a_block_with_an_attribute_macro_is_a_macro_call() {
    let text = r#"
#[wasm_bindgen]
extern "C" {
    type Alpha;
    #[wasm_bindgen(constructor)]
    fn new() -> Alpha;
    type Beta;
    #[wasm_bindgen(constructor)]
    fn new(size: u32) -> Beta;
}
#[link(name = "m")]
#[allow(clashing_extern_declarations)]
#[automatically_derived]
extern "C" { fn cos(x: f64) -> f64; }
"#;
    for edition in ["2015", "2021"] {
        let output = parse(edition, text).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        let names = graph.functions().iter().map(|node| node.name());
        assert_eq!(names.collect::<Vec<_>>(), ["cos"], "edition {edition}");
        assert!(graph.foreign_types().is_empty());
        let calls = graph.macro_calls().iter().map(|call| call.path.join("::"));
        assert_eq!(calls.collect::<Vec<_>>(), ["wasm_bindgen"]);
    }
}

#[test]
fn a_macro_call_has_the_conditions_of_its_block() {
    let text = "#[cfg(unix)]\nextern \"C\" { #[cfg(not(windows))] absent! {} }\n\
                pub struct S;\n#[cfg(unix)]\nimpl S { absent! {} }\n\
                #[cfg(windows)]\nextern \"C\" { absent! {} }\n";
    for edition in ["2015", "2021"] {
        let output = parse(edition, text).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        let calls = graph.macro_calls().iter();
        let mut found: Vec<_> = calls.map(|call| call.cfgs.join(", ")).collect();
        found.sort();
        assert_eq!(found, ["unix", "unix, not (windows)"], "edition {edition}");
    }
}

/// `syn` 1 reads it as a parameter with the name `self`.
#[test]
fn self_with_a_type_is_a_receiver() {
    let text =
        "pub struct S;\nimpl S { fn a(self: Box<Self>, b: u8) {} fn c(self: &mut Self) {} }\n";
    for edition in ["2015", "2021"] {
        let output = parse(edition, text).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        let methods = graph.impls()[0].methods.iter();
        let parameters = methods.flat_map(|method| &method.parameters);
        let found: Vec<_> = parameters.map(|parameter| parameter.is_self).collect();
        assert_eq!(found, [true, false, true], "edition {edition}");
    }
}
