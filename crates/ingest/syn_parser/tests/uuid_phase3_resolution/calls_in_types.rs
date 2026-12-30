//! A macro call in the place of a type stands for the type that it makes, and the item is as if that were written.

use std::collections::BTreeMap;

use syn_parser::parser::graph::{GraphAccess, ParsedCodeGraph};
use syn_parser::parser::nodes::{
    AnyNodeId, AnyTypeId, AsAnyNodeId, CallGap, CallOutcome, CallPlace, TypeDefNode,
};
use syn_parser::parser::types::TypeNode;

use super::dependency_macros;
use super::macro_calls::{nodes, outcomes, parse};

const RULES: &str = "\
macro_rules! byte { () => { u8 } }
macro_rules! id { ($t:ty) => { $t } }
macro_rules! list { ($t:ty) => { Vec<id!($t)> } }
macro_rules! wrap { ($($t:tt)*) => { $($t)* } }
pub struct Lamp;
pub trait Get<T> { type Out; const N: u8; fn get(a: T) -> T; }
";

/// `@` stands for the type.
const PLACES: [&str; 27] = [
    "#[derive(Clone)] pub struct S<T: Into<@>>(Box<@>, T);",
    "wrap! { #[derive(Clone, Default)] pub enum E<T: Get<@>> { #[default] A, B(T, @), C(T::Out) } }",
    "unsafe extern \"C\" { pub safe fn e(a: @) -> @; }",
    "impl Lamp { fn bare(a: @) -> @; }",
    "pub struct S { a: @, pub b: Box<@> }",
    "pub struct S(@, #[cfg(unix)] @, #[cfg(windows)] absent!());",
    "pub struct S<T: Into<@> = @>(T) where Box<@>: Clone;",
    "pub enum E { A(@), B { b: &'static @ } }",
    "pub union U { a: *const @ }",
    "pub type A = (@, [@; 2]);",
    "pub fn f<T: Into<@>>(a: @, b: fn(@) -> @, c: &[@]) -> (@, T) where Box<@>: Clone { loop {} }",
    "pub fn f<F: Fn(@) -> @>(f: F) -> impl Iterator<Item = @> { loop {} }",
    "pub fn f(a: Box<dyn Iterator<Item = @>>) {}",
    "#[cfg(unix)] pub const C: @ = 1;",
    "pub static C: @ = 1;",
    "const _: () = {}; const _: @ = { struct Hidden(@); impl Hidden { fn i(a: @) {} } }; const _: () = {};",
    "pub trait T: Into<@> { const N: @; type Out: Into<@>; fn f(&self, a: @) -> @; }",
    "impl Get<@> for Box<@> { type Out = @; const N: @ = 1; fn get(a: @) -> @ { a } }",
    "impl<T: Into<@>> Get<T> for (T, @) where @: Copy { type Out = @; const N: u8 = 1; }",
    "impl Lamp { fn a() {} } impl Lamp { fn b(a: @) {} } impl Lamp { fn c() {} }",
    "#[cfg(unix)] extern \"C\" { fn e(a: @) -> @; static G: @; }",
    "mod inner { pub mod deep { pub struct S(@); } }",
    "wrap! { pub struct S(@); impl Get<@> for S { type Out = @; } }",
    "impl Lamp { fn a() {} wrap! { fn b(a: @) -> @ { a } const D: @ = 1; } }",
    "trait T { type A: Clone; wrap! { type B: Into<@>; fn b(a: @) -> @; } }",
    "#[cfg(unix)] extern \"C\" { wrap! { fn e(a: @) -> @; } }",
    "const _: () = { wrap! { struct Hidden(@); } };",
];

#[test]
fn a_type_that_a_call_makes_is_as_if_it_were_written() {
    let types = [
        ("u8", "byte!()"),
        ("u8", "id![byte! {}]"),
        ("Vec<u8>", "list!(u8)"),
        ("Vec<u8>", "list!(byte!())"),
        ("Vec<u8>", "Vec<crate::nested::byte!()>"),
    ];
    let paths =
        "pub mod nested { macro_rules! inner { () => { u8 } } pub(crate) use inner as byte; }\n";
    for edition in ["2015", "2021"] {
        for place in PLACES {
            for (written, call) in types {
                // There is no `use` of a `macro_rules!` in edition 2015.
                if edition == "2015" && call.contains("::") {
                    continue;
                }
                let of = |ty: &str| {
                    let text = format!("{RULES}{paths}{}\n", place.replace('@', ty));
                    parse(edition, &[("lib.rs", &text)]).expect("parses")
                };
                let (written, made) = (of(written), of(call));
                let absent = outcomes(&made).into_iter().find(|(_, gap)| gap.is_some());
                assert_eq!(absent, None, "{edition}: {place} {call}");
                assert_eq!(nodes(&written), nodes(&made), "{edition}: {place} {call}");
            }
        }
    }
}

/// Name and text of each item with a name, and the text of the impls.
fn texts(graph: &ParsedCodeGraph, file: &str) -> Vec<String> {
    let text = |span: syn_parser::parser::nodes::ItemSpan| {
        file[span.written().expect("written in the file")].to_string()
    };
    let functions = graph.functions().iter().map(|node| text(node.span));
    let impls = graph.impls().iter().map(|node| text(node.span));
    let methods = graph.impls().iter().flat_map(|node| &node.methods);
    let methods = methods.map(|node| text(node.span));
    let consts = graph.consts().iter().map(|node| text(node.span));
    let macros = graph.macros().iter().map(|node| text(node.span));
    let texts = functions.chain(impls).chain(methods).chain(consts);
    texts.chain(macros).collect()
}

/// An edit replaces the text of an item, so that has to be the one with the call.
#[test]
fn an_item_keeps_its_written_text() {
    let first = "macro_rules! byte { () => { u8 } }";
    let item = "/// Doc.\n#[inline]\npub fn f(a: byte!()) -> byte!() { a }";
    let method = "fn on(&self, a: byte!()) {}";
    let of_type = format!("impl From<byte!()> for Lamp {{ {method} }}");
    let inner = "macro_rules! inner { () => {} }";
    let constant = format!("const _: byte!() = {{ {inner} fn hidden() {{}} 1 }};");
    for edition in ["2015", "2021"] {
        for start in ["", "\u{feff}", "#!/usr/bin/env run\n"] {
            let file = format!("{start}{first}\nstruct Lamp;\n{item}\n{of_type}\n{constant}\n");
            let graph = parse(edition, &[("lib.rs", &file)]).expect("parses");
            let mut found = texts(&graph, &file);
            let hidden = "fn hidden() {}";
            let mut expected = [first, item, method, &of_type, inner, &constant, hidden];
            found.sort();
            expected.sort();
            assert_eq!(found, expected);
            let calls = graph.macro_calls().iter();
            for call in calls {
                assert_eq!(&file[call.span.written().expect("in the file")], "byte!()");
            }
            let mut functions = graph.functions().iter();
            let function = functions.find(|node| node.name == "f").expect("`f`");
            assert_eq!(function.body.as_deref(), Some("{ a }"));
        }
    }
}

/// The number of an impl counts in the order of the text, also if one of them has to wait for its types.
#[test]
fn waiting_for_types_changes_no_id_of_another_item() {
    let file = |ty: &str| {
        format!(
            "{RULES}impl Lamp {{ fn a() {{}} }}\nimpl Lamp {{ fn b(a: {ty}) {{}} }}\nimpl Lamp {{ fn c() {{}} }}\n\
             const _: () = (); const _: {ty} = 1; const _: u16 = 2;\nwrap! {{ impl Lamp {{ fn d() {{}} }} }}\n"
        )
    };
    let ids = |ty: &str| {
        let graph = parse("2021", &[("lib.rs", &file(ty))]).expect("parses");
        let impls = graph.impls().iter();
        let impls = impls.map(|node| (node.methods[0].name.clone(), node.id.as_any()));
        let consts = graph.consts().iter();
        let consts = consts.map(|node| (node.value.clone().expect("a value"), node.id.as_any()));
        impls.chain(consts).collect::<BTreeMap<_, _>>()
    };
    let written = ids("u8");
    assert_eq!(written.len(), 7);
    assert_eq!(ids("byte!()"), written);
    assert_eq!(ids("absent!()"), written);
}

fn type_of(graph: &ParsedCodeGraph, id: AnyTypeId) -> &TypeNode {
    let mut types = graph.type_graph().iter();
    types.find(|node| node.id() == id).expect("a type")
}

/// From an item to the calls in its types, and from each to its macro, its text and the type.
#[test]
fn a_call_says_which_type_of_which_item_it_is() {
    let lib = format!(
        "{RULES}pub struct S(byte!());\nimpl S {{ fn on(a: list!(byte!())) {{}} }}\npub type A = absent!();\nconst C: wrap!(u8) = 1;\n"
    );
    let graph = parse("2021", &[("lib.rs", &lib)]).expect("parses");
    let find = |path: &str, is_nested: bool| {
        let mut calls = graph.macro_calls().iter();
        let call = calls.find(|call| call.path == [path] && call.outer.is_some() == is_nested);
        let call = call.expect(path);
        let CallPlace::Type { owner, made } = call.place else {
            panic!("{path} makes items");
        };
        (call, AnyNodeId::from(owner), made)
    };
    let mut types = graph.defined_types().iter();
    let mut item = |name: &str| {
        let node = types.find(|node| match node {
            TypeDefNode::Struct(node) => node.name == name,
            TypeDefNode::TypeAlias(node) => node.name == name,
            _ => false,
        });
        node.expect(name)
    };

    let TypeDefNode::Struct(lamp) = item("S") else {
        panic!("a struct");
    };
    let (call, owner, made) = find("byte", false);
    assert_eq!(
        (owner, made),
        (lamp.id.as_any(), Some(lamp.fields[0].type_id))
    );
    assert_eq!(call.made_text.as_deref(), Some("u8"));
    assert!(call.definition.is_some());

    let method = &graph.impls()[0].methods[0];
    let (list, owner, made) = find("list", false);
    assert_eq!(
        (owner, made),
        (method.id.as_any(), Some(method.parameters[0].type_id))
    );
    let (id, owner, _) = find("id", true);
    assert_eq!((owner, id.outer), (method.id.as_any(), Some(list.id)));
    let (byte, owner, made) = find("byte", true);
    assert_eq!((owner, byte.outer), (method.id.as_any(), Some(id.id)));
    let TypeNode::Named(node) = type_of(&graph, made.expect("a type").into()) else {
        panic!("a name");
    };
    assert_eq!(node.path, ["u8"]);

    let (_, owner, made) = find("wrap", false);
    let constant = &graph.consts()[0];
    assert_eq!(
        (owner, made),
        (constant.id.as_any(), Some(constant.type_id))
    );

    let TypeDefNode::TypeAlias(alias) = item("A") else {
        panic!("an alias");
    };
    let (call, owner, made) = find("absent", false);
    assert_eq!((owner, made), (alias.id.as_any(), None));
    assert_eq!(call.outcome, CallOutcome::Gap(CallGap::NotFound));
    let ty = type_of(&graph, alias.type_id.into());
    assert!(matches!(ty, TypeNode::Macro(node) if node.name == "absent"));
}

/// Such a type stays the call, also inside of what another call made.
#[test]
fn a_call_that_is_not_expanded_says_why() {
    let lib = format!(
        "{RULES}macro_rules! value {{ () => {{ 1 + 1 }} }}\nmacro_rules! endless {{ () => {{ (endless!(),) }} }}\n\
         macro_rules! odd {{ () => {{ dyn* Send }} }}\nmacro_rules! many {{ () => {{ fn f() {{}} }} }}\n\
         pub fn f(_: value!(), _: Vec<id!(1)>, _: endless!(), _: odd!(), _: list!(absent!()), _: many!()) {{}}\n"
    );
    for edition in ["2015", "2021"] {
        let graph = parse(edition, &[("lib.rs", &lib)]).expect("parses");
        let gaps = outcomes(&graph).into_iter();
        let gaps = gaps.filter_map(|(name, gap)| Some((name, gap?.kind_str())));
        let expected = [
            ("absent", "NotFound"),
            ("endless", "TooDeep"),
            ("id", "Call"),
            ("many", "Type"),
            ("odd", "Type"),
            ("value", "Type"),
        ];
        let expected = expected.map(|(name, gap)| (name.to_string(), gap));
        assert_eq!(gaps.collect::<Vec<_>>(), expected);
        let types = graph.type_graph().iter();
        let left = types.filter(|node| matches!(node, TypeNode::Macro(_)));
        assert_eq!(left.count(), 6, "{edition}");
        assert_eq!(graph.functions()[0].parameters.len(), 6);
    }
}

/// The length of an array and a value are expressions, in which patterns can be macros too. They stay text.
#[test]
fn a_call_in_an_expression_stays_text() {
    let lib = "macro_rules! some { ($p:pat) => { Some($p) } }\nmacro_rules! two { () => { 2 } }\n\
        pub const A: [(); { let some!(_) = Some(1) else { panic!() }; 0 }] = [];\n\
        pub struct S([u8; two!()]);\nconst _: [(); { match Some(1) { some!(_) => 0, None => 1 } }] = [];\n";
    let graph = parse("2021", &[("lib.rs", lib)]).expect("parses");
    assert_eq!(graph.macro_calls(), []);
    let lengths = graph.type_graph().iter().filter_map(|node| match node {
        TypeNode::Array(node) => Some(node.length.as_str()),
        _ => None,
    });
    let mut lengths: Vec<_> = lengths.collect();
    lengths.sort();
    assert_eq!(lengths.len(), 3);
    assert_eq!(lengths[0], "two ! ()");
    assert!(lengths[1].contains("some ! (_)") && lengths[2].contains("some ! (_)"));
}

/// As for items: the first `mod` line counts, and the call says that another one has another type.
#[test]
fn a_file_of_two_targets_says_where_types_differ() {
    let byte = |ty: &str| format!("macro_rules! byte {{ () => {{ {ty} }} }}\nmod shared;\n");
    let files = [
        ("lib.rs", byte("u8")),
        ("main.rs", format!("{}fn main() {{}}\n", byte("u16"))),
        ("shared.rs", "pub struct S(byte!());\n".to_string()),
    ];
    let files = files.each_ref().map(|(name, text)| (*name, text.as_str()));
    let graph = parse("2021", &files).expect("parses");
    let [call] = graph.macro_calls() else {
        panic!("one call");
    };
    assert_eq!(call.outcome, CallOutcome::ExpandedForFirstMount);
    assert_eq!(call.made_text.as_deref(), Some("u8"));
}

/// The conditions of the item and of the field are those of the call: a test sees its own definition.
#[test]
fn a_call_in_a_part_for_tests_has_the_macro_of_tests() {
    let lib = "macro_rules! byte { () => { u8 } }\n#[cfg(test)] macro_rules! byte { () => { u16 } }\n\
        pub struct S { a: byte!(), #[cfg(test)] b: byte!() }\n#[cfg(test)] fn f(_: byte!()) {}\n";
    let graph = parse("2021", &[("lib.rs", lib)]).expect("parses");
    let made = graph.macro_calls().iter();
    let made: Vec<_> = made
        .map(|call| (call.made_text.as_deref().expect("a text"), call.cfgs.len()))
        .collect();
    assert_eq!(made, [("u8", 0), ("u16", 1), ("u16", 1)]);
}

#[test]
fn a_dependency_can_have_the_macro_of_a_type() {
    let tools = "pub struct Tool;\n#[macro_export]\nmacro_rules! inner { () => { $crate::Tool } }\n\
        #[macro_export]\nmacro_rules! tool { () => { Option<$crate::inner!()> } }\n";
    for edition in ["2015", "2021"] {
        let lib = "#[macro_use] extern crate tools;\npub struct S(tool!());\nimpl From<tool!()> for S {}\n";
        let graph = dependency_macros::parse(&[
            (
                "app/Cargo.toml",
                &format!("app {edition}\n[dependencies]\ntools = {{ path = \"../tools\" }}\n"),
            ),
            ("app/src/lib.rs", lib),
            ("tools/Cargo.toml", "tools 2021"),
            ("tools/src/lib.rs", tools),
        ]);
        let calls = outcomes(&graph);
        assert_eq!(calls.len(), 4);
        assert!(calls.iter().all(|(_, gap)| gap.is_none()), "{calls:?}");
        let packages = graph
            .macro_calls()
            .iter()
            .map(|call| call.package.as_deref());
        assert!(packages.eq([Some("tools 0.1.0"); 4]));
        let names = graph.type_graph().iter().filter_map(|node| match node {
            TypeNode::Named(node) if node.path.last()? == "Tool" => Some(node.path.join("::")),
            _ => None,
        });
        let names: Vec<_> = names.collect();
        assert_eq!(names.len(), 2);
        assert!(
            names
                .iter()
                .all(|name| name.trim_start_matches("::") == "tools::Tool"),
            "{names:?}"
        );
    }
}

/// The impl of a derive repeats the parameters and bounds of the item. A call that is not expanded in the item stays
/// one in the impl. `byte!(1)` would become a `u8` if its argument got lost on the way.
#[test]
fn a_call_that_a_derived_impl_repeats_is_not_expanded_either() {
    let items = [
        "#[derive(Clone)] pub struct S<T: Into<@>>(T);",
        "#[derive(Clone)] pub struct S<T>(T) where Box<@>: Into<T>;",
        "#[derive(Clone)] pub struct S<T, const N: @>(T);",
        "wrap! { #[derive(Clone)] pub enum S<T: Into<@>> { A(T) } }",
    ];
    for edition in ["2015", "2021"] {
        for item in items {
            for call in ["absent!(u8)", "byte!(1)", "list!(byte!(1))"] {
                let text = format!("{RULES}{}\n", item.replace('@', call));
                let graph = parse(edition, &[("lib.rs", &text)]).expect("parses");
                let calls = graph.macro_calls();
                let derive = calls.iter().find(|it| it.place.derives_on().is_some());
                let derive = derive.expect("the derive");
                assert_eq!(derive.outcome, CallOutcome::Expanded, "{text}");
                assert_eq!(graph.impls().len(), 1, "{text}");
                let mut repeated = calls.iter().filter(|it| it.outer == Some(derive.id));
                let only = repeated.next().expect("the call in the impl");
                assert!(matches!(only.outcome, CallOutcome::Gap(_)), "{text}");
                assert_eq!(repeated.count(), 0, "{text}");
            }
        }
    }
}

/// The derive sees the type that a call in a field made, with the parameters in it.
#[test]
fn a_parameter_in_a_call_reaches_the_bounds_of_a_derive() {
    let made = |ty: &str| {
        let text = format!("{RULES}#[derive(Clone)] pub struct S<T: Get<u8>>({ty});\n");
        let graph = parse("2021", &[("lib.rs", &text)]).expect("parses");
        let mut calls = graph.macro_calls().iter();
        let derive = calls.find(|it| it.place.derives_on().is_some());
        derive.and_then(|it| it.made_text.clone()).expect("an impl")
    };
    let written = made("Vec<T::Out>");
    assert!(
        written.contains("T :: Out: ::core::clone::Clone"),
        "{written}"
    );
    assert_eq!(made("list!(T::Out)"), written);
}
