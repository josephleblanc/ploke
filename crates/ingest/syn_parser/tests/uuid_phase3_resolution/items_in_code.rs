//! Items in the code of a function, as in `fn go() { struct Lamp; .. }`. As in rustc, only the block sees their names, and
//! they come before the names around it.

use std::collections::HashSet;

use syn_parser::parser::nodes::{AsAnyNodeId, GraphNode, PrimaryNodeId};
use syn_parser::parser::relations::SyntacticRelation;
use syn_parser::{GraphAccess, ParserOutput};

use super::body_names::uses;
use super::initializer_items::{docs_of_self_types, parse};

/// The names of the functions in the graph, in the order of their text.
fn functions(output: &ParserOutput) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut all: Vec<_> = graph.functions().iter().collect();
    all.sort_by_key(|node| node.span);
    all.iter().map(|node| node.name().to_string()).collect()
}

#[test]
fn a_block_comes_before_what_is_around_it() {
    let output = parse(
        r#"
/// outer
pub struct Lamp;
pub trait Glow {}
fn first() {
    impl Glow for Lamp {}
    if true {
        /// inner
        struct Lamp;
        impl Glow for Lamp {}
        loop {
            /// deepest
            struct Bulb;
            impl Glow for Bulb {}
            impl Glow for (Lamp,) {}
            impl Lamp {}
        }
    }
    impl Lamp { fn go() {
        /// in a method
        struct Lamp;
        impl Glow for Lamp {}
        impl Lamp {}
    } }
}
impl Lamp {}
const SIZE: usize = {
    /// of the constant
    struct Lamp;
    fn in_it() {
        impl Glow for Lamp {}
        mod apart { pub struct Lamp; }
    }
    1
};
"#,
    );
    let expected = [
        "outer",
        "inner",
        "deepest",
        "no link",
        "inner",
        "outer",
        "in a method",
        "in a method",
        "outer",
        "of the constant",
    ];
    assert_eq!(docs_of_self_types(&output), expected);
}

#[test]
fn each_block_can_repeat_a_name() {
    let output = parse(
        r#"
pub trait Glow {}
fn first() {
    { #[doc = "one"] struct Lamp; impl Glow for Lamp {} }
    { #[doc = "two"] struct Lamp; impl Glow for Lamp {} fn go() {} }
    { fn go() {} }
}
fn go() {}
"#,
    );
    assert_eq!(docs_of_self_types(&output), ["one", "two"]);
    assert_eq!(functions(&output), ["first", "go", "go", "go"]);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let ids = graph.functions().iter().map(|node| node.id);
    assert_eq!(ids.collect::<HashSet<_>>().len(), 4);
}

#[test]
fn an_import_in_a_block_counts_only_there() {
    let output = parse(
        r#"
mod shop {
    /// from the shop
    pub struct Lamp;
}
/// outer
struct Lamp;
trait Glow {}
fn first() {
    use shop::Lamp as Other;
    impl Glow for Other {}
    { use shop::*; impl Glow for Lamp {} }
    { use shop::Lamp; impl Glow for Lamp {} }
}
fn second() {
    trait Shade {}
    impl Shade for Other {}
}
"#,
    );
    // The name of `*` comes after the one of the module only if the glob stands in the module.
    let expected = ["from the shop", "from the shop", "from the shop", "no link"];
    assert_eq!(docs_of_self_types(&output), expected);
}

#[test]
fn what_a_macro_can_make_hides_the_name_outside() {
    let output = parse(
        r#"
/// outer
pub struct Lamp;
trait Glow {}
macro_rules! make { ($name:ident) => { struct $name; } }
fn first() {
    make!(Lamp);
    impl Glow for Lamp {}
}
fn second() {
    make!(Bulb);
    impl Glow for Lamp {}
}
fn third() {
    unknown!(Lamp);
    { trait Inner {} impl Inner for Lamp {} }
}
fn fourth() {
    macro other($name:ident) { struct Lamp; }
    other!(Bulb);
    impl Glow for Lamp {}
}
"#,
    );
    let expected = ["no link", "outer", "no link", "outer"];
    assert_eq!(docs_of_self_types(&output), expected);
}

#[test]
fn the_function_has_a_link_to_each_item() {
    let output = parse(
        r#"
struct Lamp;
impl Lamp { fn go() { fn inner() { const SIZE: usize = 1; } } }
fn run(_: impl Fn()) { run(|| { static LEVEL: u8 = 1; }); }
"#,
    );
    let graph = output.merged_graph.as_ref().expect("a graph");
    let links = graph.relations().iter();
    let links = links.filter_map(|relation| match relation {
        SyntacticRelation::CodeItem { source, target } => Some((source.kind_str(), *target)),
        _ => None,
    });
    let links: HashSet<_> = links.collect();
    let find = |name: &str| {
        let function = graph
            .functions()
            .iter()
            .map(|one| (one.name(), one.id.into()));
        let consts = graph.consts().iter().map(|one| (one.name(), one.id.into()));
        let statics = graph
            .statics()
            .iter()
            .map(|one| (one.name(), one.id.into()));
        let mut all = function.chain(consts).chain(statics);
        let found: Option<(_, PrimaryNodeId)> = all.find(|(own, _)| *own == name);
        found.expect("it has a node").1
    };
    let wanted = [
        ("Method", find("inner")),
        ("Function", find("SIZE")),
        ("Function", find("LEVEL")),
    ];
    assert_eq!(links, HashSet::from(wanted));
    // The module is still the nearest one of the item, which says in which file it is.
    let module = graph.modules()[0].items().expect("items");
    for (_, item) in wanted {
        assert!(module.contains(&item), "{}", item.as_any());
    }
}

/// Each use stands with the line of the item that it leads to.
#[test]
fn code_finds_the_items_of_its_blocks() {
    let found = uses(
        "\
fn helper() {}
fn go() {
fn helper() { other(); }
fn other() { helper(); }
helper();
{ const TOP: u8 = 1; let a = TOP; helper(); }
struct Lamp(u8);
impl Lamp { fn new() -> Lamp { Lamp(1) } fn on(&self) -> u8 { self.0 } }
let lamp = Lamp::new();
lamp.on();
enum Mode { Off }
let mode = Mode::Off;
}
fn after() { helper(); }
",
    );
    let wanted = [
        "other Call Function@4",
        "helper Call Function@3",
        "helper Call Function@3",
        "TOP Value Const@6",
        "helper Call Function@3",
        "Lamp Call Struct@7",
        "Lamp::new Call Method@8",
        "on MethodCall Method@8",
        "Mode::Off Value Variant",
        "helper Call Function@1",
    ];
    assert_eq!(found, wanted);
}

/// A trait of the block counts for method calls below it, and not outside.
#[test]
fn a_trait_of_a_block_is_in_scope_there() {
    let found = uses(
        "\
pub struct Lamp;
fn go(lamp: Lamp) {
trait Glow { fn glow(&self) {} }
impl Glow for Lamp {}
lamp.glow();
{ lamp.glow(); }
}
fn after(lamp: Lamp) { lamp.glow(); }
",
    );
    assert_eq!(
        found[..2],
        ["glow MethodCall Method@3", "glow MethodCall Method@3"]
    );
    assert!(found[2].starts_with("glow MethodCall ?"), "{found:?}");
}

/// The signature of an item in code asks the names of the block, and a parameter of the function does not count in it.
#[test]
fn types_of_items_in_code_see_the_block() {
    let found = uses(
        "\
pub struct Lamp;
impl Lamp { fn off(&self) {} }
fn go<T>(given: T) {
struct Lamp;
impl Lamp { fn on(&self) {} }
fn make() -> Lamp { loop {} }
make().on();
}
fn after(lamp: Lamp) { lamp.off(); }
",
    );
    let wanted = [
        "make Call Function@6",
        "on MethodCall Method@5",
        "off MethodCall Method@2",
    ];
    assert_eq!(found, wanted);
}
