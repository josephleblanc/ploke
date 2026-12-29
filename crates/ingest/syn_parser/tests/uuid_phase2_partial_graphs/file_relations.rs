//! The relations of each file by itself, compared with those that its nodes call for, see
//! [`ploke_test_tables::relations`].
//!
//! Before this file, a row said to which module, impl or trait its item belongs, `modules.rs` compared the list of items
//! of a module with its `Contains` relations, and `variants.rs` wanted each kind of relation in some fixture. The gaps:
//!
//! - Nothing compared `ModuleImports`, `StructField`, `UnionField`, `VariantField` and `EnumVariant`, and of
//!   `InitializerItem` there was only the number of all in one text.
//! - A relation too many was noticed only if it was `Contains` or had an associated item with a row as its target.
//!
//! The relations between files come from merging them: `uuid_phase3_resolution/merging.rs`.

use ploke_test_tables::corrupt::assert_each_relation_is_reported;
use ploke_test_tables::fixtures::{FixtureFile, fixture_names};
use ploke_test_tables::parsed_fixture;
use ploke_test_tables::relations::problems;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::relations::SyntacticRelation;

#[test]
fn each_file_has_the_relations_of_its_nodes_and_no_others() {
    let mut messages = String::new();
    for fixture in fixture_names() {
        for graph in parsed_fixture(&fixture) {
            messages += &problems(&FixtureFile::of_graph(&fixture, graph));
        }
    }
    assert!(messages.is_empty(), "\n{messages}");
}

/// Each relation is lost, doubled, and given another source and another target in turn.
#[test]
fn a_change_of_any_relation_is_reported() {
    let mut count = 0;
    for fixture in fixture_names() {
        let files = parsed_fixture(&fixture).iter();
        count += files.map(assert_each_relation_is_reported).sum::<usize>();
    }
    println!("{count} changes");
    assert!(count > 0);
}

/// No row says in which block an item is. The test above finds out from the places of both, and this one has it from the
/// source.
#[test]
fn an_item_belongs_to_the_innermost_block_around_it() {
    let file = FixtureFile::open("fixture_rare_items", "src/nested_blocks.rs");
    let names = &file.source.names;
    let blocks = file
        .graph
        .relations()
        .iter()
        .filter_map(|relation| match relation {
            SyntacticRelation::InitializerItem { .. } => {
                let (block, item) = (&names[&relation.source()], &names[&relation.target()]);
                Some((block.as_str(), item.as_str()))
            }
            _ => None,
        });
    let mut blocks: Vec<_> = blocks.collect();
    blocks.sort();
    let expected = [
        ("const BLOCK", "struct InBoth"),
        ("const OUTER", "fn code"),
        ("const OUTER", "impl Own"),
        ("const OUTER", "mod around"),
        ("const OUTER", "static INNER"),
        ("const OUTER", "struct Own"),
        ("static INNER", "const LAST"),
        ("static INNER", "struct Deepest"),
    ];
    assert_eq!(blocks, expected);
}
