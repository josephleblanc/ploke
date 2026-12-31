//! Whether a type has a trait, and which method a call means, if the type, trait or impl is in another member of the
//! workspace. The links between members come from the database.

use std::path::Path;

use ploke_core::Answer;
use ploke_db::Database;

use ploke_transform::transform::outside_links;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{AnyNodeId, TypeDefNode};
use syn_parser::resolve::impls::{AssocId, CodeOwner, Declared, Doubt, Member, OutsideLinks, Runs};
use syn_parser::resolve::module_tree::ModuleTree;
use syn_parser::{ParsedCodeGraph, parse_workspace, try_run_phases_and_merge};

const CORE: &str = r#"
pub mod light {
    pub trait Shine { fn shine(&self) -> u8 { 1 } }
    pub trait Glow { fn glow(&self) {} }
    impl<T: Shine> Glow for T {}
    pub struct Lamp;
    pub struct Dark;
    impl Shine for Lamp {}
    impl Lamp { pub fn dim(&self) {} fn hidden(&self) {} }
    impl Clone for Lamp { fn clone(&self) -> Self { Lamp } }
}
pub mod prelude { pub use crate::light::*; pub use crate::small::*; }
pub mod small {
    #[allow(non_camel_case_types)] pub struct u16;
    impl crate::light::Shine for u16 {}
    pub mod u32 {}
}
"#;

const APP: &str = r#"
use core_lib::prelude::*;
pub struct Desk;
impl Shine for Desk {}
pub struct Pair<T>(T);
impl<T: Glow> Shine for Pair<T> { fn shine(&self) -> u8 { 2 } }
pub mod bare { pub struct Holder(core_lib::light::Lamp); }

pub struct Yes1 where Desk: Glow;
pub struct Yes2 where Lamp: Glow;
pub struct Yes3 where Pair<Pair<Lamp>>: Glow;
pub struct Yes4 where Vec<Lamp>: Clone;
pub struct No1 where Dark: Glow;
pub struct No2 where Pair<Dark>: Shine;
pub struct No3 where Vec<Desk>: Clone;
// `u16` is the struct of the other member. `u32` is that of the language, as the other member has only a module.
pub struct Yes5 where u16: Glow;
pub struct Yes6 where u32: Clone;
pub struct Yes7 where u64: Copy;
pub struct No4 where u16: Clone;
pub struct No5 where u32: Glow;
pub struct Lamps(Lamp);
pub struct Pairs(Pair<Lamp>);
"#;

struct Package {
    graph: ParsedCodeGraph,
    trees: Vec<ModuleTree>,
}

fn parse(root: &Path) -> Package {
    let mut parsed = try_run_phases_and_merge(root).expect("the package parses");
    let trees = parsed.extract_module_trees();
    let graph = parsed.extract_merged_graph().expect("a graph");
    Package { graph, trees }
}

fn struct_named<'a>(
    graph: &'a ParsedCodeGraph,
    name: &str,
) -> &'a syn_parser::parser::nodes::StructNode {
    let mut types = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == name => Some(node),
        _ => None,
    });
    types.next().expect("the struct")
}

#[test]
fn impls_of_other_members_count() {
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    let write = |file: &str, text: &str| {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        std::fs::write(file, text).expect("write file");
    };
    write(
        "Cargo.toml",
        "[workspace]\nresolver = \"2\"\nmembers = [\"app\", \"core\"]\n",
    );
    let package = |name: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n")
    };
    // Without a known release, no answer is whole.
    write("rust-toolchain", "1.101.0\n");
    write("core/Cargo.toml", &package("core-lib"));
    write("core/src/lib.rs", CORE);
    let depends = "[dependencies]\ncore-lib = { path = \"../core\" }\n";
    write("app/Cargo.toml", &(package("app") + depends));
    write("app/src/lib.rs", APP);
    let db = Database::init_with_schema().expect("database");
    let parsed = parse_workspace(root, None).expect("the workspace parses");
    db.store_workspace(parsed).expect("stored");

    let (app, core) = (parse(&root.join("app")), parse(&root.join("core")));
    let read = |package: &'_ Package| {
        let id = package
            .graph
            .crate_context
            .as_ref()
            .expect("a context")
            .namespace;
        outside_links(&db, id).expect("links")
    };
    let app_member = Member::read(&app.graph, &app.trees, read(&app)).expect("a member");
    let core_member = Member::read(&core.graph, &core.trees, read(&core)).expect("a member");
    let impls = app_member.impls(&[&core_member]).expect("impls").remove(0);

    for (names, expected) in [
        (
            &["Yes1", "Yes2", "Yes3", "Yes4", "Yes5", "Yes6", "Yes7"][..],
            true,
        ),
        (&["No1", "No2", "No3", "No4", "No5"][..], false),
    ] {
        for name in names {
            let goals = impls
                .asked_by(struct_named(&app.graph, name).id.into())
                .expect("a question");
            let answer = impls.hold(&[], &goals).expect("an answer");
            assert_eq!(answer, Ok(expected), "{name}");
        }
    }

    // Without the links, nothing is said about such a type.
    let app_alone = Member::read(&app.graph, &app.trees, OutsideLinks::default());
    let app_alone = app_alone.expect("a member");
    let alone = app_alone.impls(&[&core_member]).expect("impls").remove(0);
    for name in ["Yes5", "Yes6", "No4", "No5"] {
        let item = struct_named(&app.graph, name).id.into();
        let goals = alone.asked_by(item).expect("a question");
        let answer = alone.hold(&[], &goals).expect("an answer");
        assert!(answer.is_err(), "{name}: {answer:?}");
    }

    // `x.name()` in the root of `app` for an `x` of the type in `of`, and the method that it means
    let method = |of: &str, name: &str| {
        let node = struct_named(&app.graph, of);
        let site = impls.site(CodeOwner::Item(node.id.into())).expect("a site");
        let ty = impls
            .type_at(&site, node.fields[0].type_id)
            .expect("a type");
        let found = impls.method(&site, &ty, name, &[]).expect("an answer");
        match &found {
            Answer::AtLeast(some) if *some.gaps() == [Doubt::NothingFits] => "nothing".to_string(),
            Answer::All(all) if all.one().is_some() => {
                let method = all.one().expect("one");

                let of_impls = [&app, &core].into_iter().flat_map(|own| own.graph.impls());
                let of_traits = [&app, &core].into_iter().flat_map(|own| own.graph.traits());
                let mut homes = of_impls.map(|node| (AnyNodeId::from(node.id), &node.methods));
                let mut traits = of_traits.map(|node| (AnyNodeId::from(node.id), &node.methods));
                let Runs::One(AssocId::Method(runs)) = method.runs else {
                    panic!("the method that runs");
                };
                let is_home = |(_, methods): &(AnyNodeId, &Vec<_>)| {
                    let mut methods = methods.iter();
                    methods.any(|own: &syn_parser::parser::nodes::MethodNode| own.id == runs)
                };
                let home = match (homes.find(is_home), traits.find(is_home)) {
                    (Some(_), _) => "impl",
                    (_, Some(_)) => "trait",
                    _ => "nowhere",
                };
                let declared = match method.declared {
                    Declared::Here(_) => "here",
                    Declared::Outside(_) => "std",
                    Declared::Unnamed(_) => "a trait without a path",
                };
                format!("{home}, {declared}")
            }
            other => format!("{other:?}"),
        }
    };
    assert_eq!(method("Lamps", "dim"), "impl, here");
    assert_eq!(method("Lamps", "shine"), "trait, here");
    assert_eq!(method("Pairs", "shine"), "impl, here");
    assert_eq!(method("Lamps", "glow"), "trait, here");
    assert_eq!(method("Lamps", "clone"), "impl, std");
    // Private in the other member
    assert_eq!(method("Lamps", "hidden"), "nothing");
    // No trait of the other member is in scope here.
    assert_eq!(method("Holder", "shine"), "nothing");
    assert_eq!(method("Holder", "dim"), "impl, here");
}
