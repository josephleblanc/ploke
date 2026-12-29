//! What a type means in Rust, against what the type graph says.
//!
//! Each case is a claim of `review-type-ids.md` in `docs/active/agents/2026-12-27_project-survey/`, and
//! the numbers are its sections. An ignored test states what Rust means and was seen to fail. Each
//! source is parsed for edition 2015, which has its own visitor, and for 2021; a failure shows both.

use std::collections::HashMap;

use ploke_core::ItemKind;
use serde_json::Value;
use syn_parser::parser::nodes::{
    AnyNodeId, AnyTypeId, AsAnyNodeId, FunctionNode, OrdinaryTypeUseId,
};
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::type_nodes::{PathSegment, SegmentArguments};
use syn_parser::parser::types::{GenericParamNode, TypeNode};
use syn_parser::resolve::type_resolution_v2::{TypeRelationReport, resolve_types_of_trees};
use syn_parser::{GraphAccess, ParsedCodeGraph};

const EDITIONS: [&str; 2] = ["2015", "2021"];

struct Package {
    graph: ParsedCodeGraph,
    reports: Vec<TypeRelationReport>,
}

impl Package {
    fn parse(edition: &str, files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().expect("temporary folder");
        std::fs::create_dir(dir.path().join("src")).expect("src");
        let manifest =
            format!("[package]\nname = \"parts\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
        for (file, text) in files {
            std::fs::write(dir.path().join(file), text).expect("source file");
        }
        let output = syn_parser::try_run_phases_and_merge(dir.path());
        let mut output = output.expect("the package parses");
        let trees = output.extract_module_trees();
        let graph = output.extract_merged_graph().expect("a graph");
        let reports = resolve_types_of_trees(&graph, &trees).expect("types resolve");
        Self { graph, reports }
    }

    fn node(&self, id: AnyTypeId) -> &TypeNode {
        let mut nodes = self.graph.type_graph().iter().filter(|n| n.id() == id);
        let node = nodes.next().expect("the type is in the graph");
        assert!(nodes.next().is_none(), "{id} is there twice");
        node
    }

    /// All that the graph says about a type or a part of an item: every field, with the types it names
    /// written out in place of their IDs.
    fn shape(&self, part: impl serde::Serialize) -> Value {
        let types = self.graph.type_graph().iter();
        let types = types.map(|node| (uuid(node.id()), node)).collect();
        write_out(serde_json::to_value(part).expect("JSON"), &types)
    }

    fn function(&self, name: &str) -> &FunctionNode {
        let mut found = self.graph.functions().iter().filter(|n| n.name == name);
        found.next().expect("the function is in the graph")
    }

    fn params(&self, name: &str) -> Vec<OrdinaryTypeUseId> {
        let params = self.function(name).parameters.iter();
        params.map(|param| param.type_id).collect()
    }

    /// The type parameters of the functions, traits and impls, with the name of what declares them.
    fn declared(&self) -> Vec<(String, &GenericParamNode)> {
        let functions = self.graph.functions().iter();
        let mut found: Vec<_> = functions
            .map(|node| (node.name.clone(), &node.generic_params))
            .collect();
        for node in self.graph.traits() {
            found.push((node.name.clone(), &node.generic_params));
            let types = node.assoc_types.iter();
            found.extend(types.map(|part| (part.name.clone(), &part.generic_params)));
        }
        for node in self.graph.impls() {
            found.push(("impl".to_string(), &node.generic_params));
        }
        let each = found.into_iter().flat_map(|(owner, params)| {
            let owner = std::iter::repeat(owner);
            owner.zip(params)
        });
        each.collect()
    }

    fn target_name(&self, target: AnyNodeId) -> String {
        let declared = self.declared();
        let mut params = declared.iter();
        if let Some((owner, param)) = params.find(|(_, param)| param.id.as_any() == target) {
            return format!(
                "parameter {} of {owner}",
                param.kind.name().expect("a name")
            );
        }
        let item = self.graph.find_node_unique(target).expect("the target");
        format!("{:?} {}", item.kind(), item.name())
    }

    /// What the types written as `path` are linked to.
    fn links(&self, path: &[&str]) -> Vec<String> {
        let relations = self.reports.iter().flat_map(|report| &report.relations);
        let found = relations.filter_map(|relation| {
            let (source, target) = match *relation {
                TypeRelation::Ordinary { source, target } => {
                    (OrdinaryTypeUseId::from(source).into(), target.as_any())
                }
                TypeRelation::Trait { source, target } => (source.into(), target.as_any()),
            };
            (written_path(self.node(source))? == path).then(|| self.target_name(target))
        });
        found.collect()
    }

    /// The causes given for the types written as `path` that have no link.
    fn causes(&self, path: &[&str]) -> Vec<&str> {
        let missed = self.reports.iter().flat_map(|report| &report.unresolved);
        let missed = missed.filter(|missed| missed.path == path);
        missed.map(|missed| missed.cause.label()).collect()
    }

    /// The path of every named type in the graph.
    fn paths(&self) -> Vec<String> {
        let types = self.graph.type_graph().iter();
        let paths = types.filter_map(written_path);
        paths.map(|path| path.join("::")).collect()
    }
}

/// `check` on `lib` in both editions, 2015 first.
fn both<T: std::fmt::Debug>(lib: &str, check: impl Fn(&Package) -> T) -> [T; 2] {
    EDITIONS.map(|edition| check(&Package::parse(edition, &[("src/lib.rs", lib)])))
}

fn written_path(node: &TypeNode) -> Option<Vec<&str>> {
    match node {
        TypeNode::Named(node) => Some(node.path.names()),
        TypeNode::TraitBound(node) => Some(node.path.names()),
        _ => None,
    }
}

/// The text of the one UUID in an ID.
fn uuid(id: impl serde::Serialize) -> String {
    let mut value = serde_json::to_value(id).expect("JSON");
    while let Value::Object(map) = value {
        value = map.into_iter().next().expect("one field").1;
    }
    value.as_str().expect("a UUID").to_string()
}

fn write_out(value: Value, types: &HashMap<String, &TypeNode>) -> Value {
    match value {
        Value::Object(map) => {
            let parts = map.into_iter().filter(|(key, _)| key != "id");
            let parts = parts.map(|(key, part)| (key, write_out(part, types)));
            Value::Object(parts.collect())
        }
        Value::Array(parts) => {
            let parts = parts.into_iter().map(|part| write_out(part, types));
            Value::Array(parts.collect())
        }
        Value::String(text) => match types.get(&text) {
            Some(node) => write_out(serde_json::to_value(node).expect("JSON"), types),
            None => Value::String(text),
        },
        other => other,
    }
}

/// Two types that differ in Rust.
struct Pair {
    items: &'static str,
    first: &'static str,
    second: &'static str,
}

impl Pair {
    /// Both in one function, so the scope in their IDs is the same. In each edition, whether they have one ID.
    fn share_id(&self) -> [bool; 2] {
        let (items, first, second) = (self.items, self.first, self.second);
        let lib = format!("{items}\npub fn f<'a, 'b>(_: {first}, _: {second}) {{}}\n");
        both(&lib, |package| {
            let params = package.params("f");
            params[0] == params[1]
        })
    }

    /// Each alone in a package, so none is dropped. In each edition, whether the graph says the same of both.
    fn share_shape(&self) -> [bool; 2] {
        let shapes = [self.first, self.second].map(|written| {
            let lib = format!("{}\npub fn f<'a, 'b>(_: {written}) {{}}\n", self.items);
            both(&lib, |package| package.shape(package.params("f")))
        });
        [0, 1].map(|edition| shapes[0][edition] == shapes[1][edition])
    }
}

/// 3.1: two different types with one ID. The graph keeps the first and drops the second.
mod one_id {
    use super::*;

    const FN_POINTER: Pair = Pair {
        items: "",
        first: "fn(u8) -> u16",
        second: "fn(u8, u16)",
    };
    const FN_TRAIT: Pair = Pair {
        items: "",
        first: "&'a dyn Fn(u8) -> u16",
        second: "&'a dyn Fn(u8, u16)",
    };
    const BINDING: Pair = Pair {
        items: "pub struct B;\npub trait Tr<X, Y = u8> { type Item; }",
        first: "impl Tr<u8, Item = B>",
        second: "impl Tr<u8, B>",
    };
    const BINDING_NAME: Pair = Pair {
        items: "pub trait Tr { type X; type Y; }",
        first: "&'a dyn Tr<X = u8, Y = u16>",
        second: "&'a dyn Tr<Y = u8, X = u16>",
    };
    // Only syntax: `A<u8>::C` is an error in stable Rust (E0223), so no program has both.
    const ARGUMENT_PLACE: Pair = Pair {
        items: "",
        first: "A<u8>::C",
        second: "A::C<u8>",
    };
    const VARIADIC: Pair = Pair {
        items: "",
        first: "unsafe extern \"C\" fn(u8, ...)",
        second: "unsafe extern \"C\" fn(u8)",
    };
    // `Box<dyn A>` means `Box<dyn A + 'static>`.
    const OBJECT_LIFETIME: Pair = Pair {
        items: "pub trait A {}",
        first: "Box<dyn A + 'a>",
        second: "Box<dyn A>",
    };
    const LIFETIME: Pair = Pair {
        items: "pub struct Foo<'x>(pub &'x u8);",
        first: "Foo<'a>",
        second: "Foo<'b>",
    };
    const CONST: Pair = Pair {
        items: "pub struct A<const N: usize>;",
        first: "A<3>",
        second: "A<4>",
    };

    #[test]
    fn fn_pointer_id() {
        assert_eq!(FN_POINTER.share_id(), [false; 2]);
    }

    #[test]
    fn fn_pointer_shape() {
        assert_eq!(FN_POINTER.share_shape(), [false; 2]);
    }

    /// The second keeps its own parameters and return type.
    #[test]
    fn fn_pointer_kept() {
        let lib = "pub fn f(_: fn(u8) -> u16, _: fn(u8, u16)) {}\n";
        let found = both(lib, |package| {
            let TypeNode::Function(node) = package.node(package.params("f")[1].into()) else {
                panic!("not a function pointer");
            };
            (node.parameters.len(), node.return_type.is_some())
        });
        assert_eq!(found, [(2, false); 2]);
    }

    /// The fields of a struct share its scope, as the parameters of a function do.
    #[test]
    fn field_ids() {
        let lib = "pub struct S { pub a: fn(u8) -> u16, pub b: fn(u8, u16) }\n";
        let found = both(lib, |package| {
            let nodes = package.graph.type_graph().iter();
            nodes.filter(|n| matches!(n, TypeNode::Function(_))).count()
        });
        assert_eq!(found, [2; 2]);
    }

    #[test]
    fn fn_trait_id() {
        assert_eq!(FN_TRAIT.share_id(), [false; 2]);
    }

    #[test]
    fn fn_trait_shape() {
        assert_eq!(FN_TRAIT.share_shape(), [false; 2]);
    }

    #[test]
    fn binding_id() {
        assert_eq!(BINDING.share_id(), [false; 2]);
    }

    #[test]
    fn binding_shape() {
        assert_eq!(BINDING.share_shape(), [false; 2]);
    }

    #[test]
    fn binding_name_id() {
        assert_eq!(BINDING_NAME.share_id(), [false; 2]);
    }

    #[test]
    fn binding_name_shape() {
        assert_eq!(BINDING_NAME.share_shape(), [false; 2]);
    }

    #[test]
    fn argument_place_id() {
        assert_eq!(ARGUMENT_PLACE.share_id(), [false; 2]);
    }

    #[test]
    fn argument_place_shape() {
        assert_eq!(ARGUMENT_PLACE.share_shape(), [false; 2]);
    }

    #[test]
    fn variadic_id() {
        assert_eq!(VARIADIC.share_id(), [false; 2]);
    }

    #[test]
    fn variadic_shape() {
        assert_eq!(VARIADIC.share_shape(), [false; 2]);
    }

    /// The compiler takes each two of these for one type. A node says what its source says, so here they are two.
    #[test]
    fn fn_pointer_wording() {
        let pairs = [
            ["fn(a: u8)", "fn(b: u8)"],
            ["fn(a: u8)", "fn(u8)"],
            ["for<'x> fn(&'x u8)", "fn(&'x u8)"],
            ["extern fn()", "extern \"C\" fn()"],
            [
                "unsafe extern \"C\" fn(a: ...)",
                "unsafe extern \"C\" fn(...)",
            ],
        ];
        for [first, second] in pairs {
            let pair = Pair {
                items: "",
                first,
                second,
            };
            assert_eq!(pair.share_id(), [false; 2], "{first}");
            assert_eq!(pair.share_shape(), [false; 2], "{first}");
        }
    }

    #[test]
    fn object_lifetime_id() {
        assert_eq!(OBJECT_LIFETIME.share_id(), [false; 2]);
    }

    #[test]
    fn object_lifetime_shape() {
        assert_eq!(OBJECT_LIFETIME.share_shape(), [false; 2]);
    }

    /// Types that differ only in a modifier of a bound.
    #[test]
    fn bound_modifiers() {
        let pairs = [
            ("dyn Fn(&u8)", "dyn for<'c> Fn(&u8)"),
            ("dyn for<'c> Fn(&u8)", "dyn for<'d> Fn(&u8)"),
            ("dyn Send + 'a", "dyn 'a + Send"),
            ("dyn Send + 'a", "dyn Send + 'b"),
            ("dyn Send", "dyn (Send)"),
            ("m!(u8)", "m![u8]"),
        ];
        for (first, second) in pairs {
            let pair = Pair {
                items: "",
                first,
                second,
            };
            assert_eq!(pair.share_id(), [false; 2], "{first} and {second}");
            assert_eq!(pair.share_shape(), [false; 2], "{first} and {second}");
        }
        // `syn` 1 does not know these.
        for (first, second) in [
            ("impl Send + use<'a>", "impl Send + use<'b>"),
            ("impl Tr<A: ~const Send>", "impl Tr<A: Send>"),
        ] {
            let lib = format!("pub fn f<'a, 'b>(_: {first}, _: {second}) {{}}\n");
            let package = Package::parse("2021", &[("src/lib.rs", &lib)]);
            let params = package.params("f");
            assert_ne!(params[0], params[1], "{first} and {second}");
        }
    }

    #[test]
    fn lifetime_id() {
        assert_eq!(LIFETIME.share_id(), [false; 2]);
    }

    #[test]
    fn lifetime_shape() {
        assert_eq!(LIFETIME.share_shape(), [false; 2]);
    }

    #[test]
    fn const_id() {
        assert_eq!(CONST.share_id(), [false; 2]);
    }

    #[test]
    fn const_shape() {
        assert_eq!(CONST.share_shape(), [false; 2]);
    }

    /// `?Sized` takes a requirement away, `Sized` states it.
    #[test]
    fn maybe_sized_id() {
        let lib = "pub fn f<T: ?Sized, U: Sized>(_: &T, _: U) {}\n";
        let found = both(lib, |package| {
            let params = &package.function("f").generic_params;
            params[0].kind.bounds() == params[1].kind.bounds()
        });
        assert_eq!(found, [false; 2]);
    }

    #[test]
    fn maybe_sized_shape() {
        let bound = |lib: &str| {
            both(lib, |package| {
                package.shape(package.function("f").generic_params[0].kind.bounds())
            })
        };
        let maybe = bound("pub fn f<T: ?Sized>(_: &T) {}\n");
        let sized = bound("pub fn f<T: Sized>(_: &T) {}\n");
        assert_eq!([0, 1].map(|at| maybe[at] == sized[at]), [false; 2]);
    }

    /// The `U` of each associated type is its own parameter.
    #[test]
    fn assoc_bound_ids() {
        let lib = "pub trait Tr { type A<U>: Into<U>; type B<U>: Into<U>; }\n";
        let found = both(lib, |package| {
            let types = &package.graph.traits()[0].assoc_types;
            let bounds = [0, 1].map(|at| &types[at].bounds[0]);
            bounds[0] == bounds[1]
        });
        assert_eq!(found, [false; 2]);
    }
}

/// 3.3: rustc takes `Self` in an impl for the type of its header, in a struct, enum or union for that type,
/// and in a trait for a parameter of the trait.
mod self_type {
    use super::*;

    #[test]
    fn impl_header() {
        let lib = "pub struct T;\npub trait Tr { fn f() -> Self; }\n\
                   impl Tr for T { fn f() -> Self { T } }\n";
        assert_eq!(both(lib, |p| p.links(&["Self"])), [["Struct T"]; 2]);
    }

    #[test]
    fn impl_parameter() {
        let lib = "pub struct T;\npub trait Tr { fn f(self) -> Self; }\n\
                   impl<T> Tr for T { fn f(self) -> Self { self } }\n";
        // The receiver `self` and the return type have one ID.
        let expected = ["parameter T of impl"];
        assert_eq!(both(lib, |p| p.links(&["Self"])), [expected; 2]);
    }

    #[test]
    fn plain_parameter() {
        let lib = "pub trait Tr { fn f(self) -> Self; }\n\
                   impl<T> Tr for T { fn f(self) -> Self { self } }\n";
        let expected = ["parameter T of impl"];
        assert_eq!(both(lib, |p| p.links(&["Self"])), [expected; 2]);
    }

    #[test]
    fn in_struct() {
        let lib = "pub struct Node { pub next: Option<Box<Self>> }\n";
        assert_eq!(both(lib, |p| p.links(&["Self"])), [["Struct Node"]; 2]);
    }

    #[test]
    fn in_enum() {
        let lib = "pub enum List { End, More(Box<Self>) }\n";
        assert_eq!(both(lib, |p| p.links(&["Self"])), [["Enum List"]; 2]);
    }

    #[test]
    fn in_union() {
        let lib = "pub union Bits { pub whole: u8, pub next: *const Self }\n";
        assert_eq!(both(lib, |p| p.links(&["Self"])), [["Union Bits"]; 2]);
    }

    /// A parameter of the method does not change what the header of the impl means.
    #[test]
    fn method_parameter() {
        let lib = "pub struct T;\nimpl T { pub fn f<T>(_: T) -> Self { loop {} } }\n";
        assert_eq!(both(lib, |p| p.links(&["Self"])), [["Struct T"]; 2]);
    }

    /// The graph has no node for the parameter `Self` of a trait. It says so, with the cause.
    #[test]
    fn in_trait() {
        let lib = "pub trait Tr { fn f() -> Self; }\n";
        let found = both(lib, |package| {
            (
                package.links(&["Self"]).len(),
                package.causes(&["Self"]).join(","),
            )
        });
        assert_eq!(found, EDITIONS.map(|_| (0, "trait `Self`".to_string())));
    }
}

/// Names that lead to the wrong definition, or to none.
mod names {
    use super::*;

    #[test]
    fn assoc_bound() {
        let lib = "pub struct U;\npub trait Tr { type Out<U>: Into<U>; }\n";
        let expected = ["parameter U of Out"];
        assert_eq!(both(lib, |p| p.links(&["U"])), [expected; 2]);
    }

    /// `::a::S` starts at the crate root in edition 2015 only.
    fn global_links(path: &[&str]) -> Vec<String> {
        let lib = "pub mod a { pub trait Tr { type Out; } pub struct S; }\n\
                   pub fn f<T: ::a::Tr>(_: ::a::S, _: T) {}\n";
        Package::parse("2015", &[("src/lib.rs", lib)]).links(path)
    }

    #[test]
    fn global_type() {
        assert_eq!(global_links(&["", "a", "S"]), ["Struct S"]);
    }

    #[test]
    fn global_bound() {
        assert_eq!(global_links(&["", "a", "Tr"]), ["Trait Tr"]);
    }

    #[test]
    fn global_qualifier() {
        let lib = "pub mod a { pub trait Tr { type Out; } }\npub struct W<T>(T);\n\
                   impl<T> W<T> where T: a::Tr { pub fn f(_: <T as ::a::Tr>::Out) {} }\n";
        let package = Package::parse("2015", &[("src/lib.rs", lib)]);
        assert_eq!(package.links(&["", "a", "Tr"]), ["Trait Tr"]);
    }

    /// In edition 2021 `::parts` is the library of the package, seen from its program.
    #[test]
    fn library_bound() {
        let program = "fn f<T: ::parts::Tr>(_: ::parts::S, _: T) {}\nfn main() {}\n";
        let library = "pub trait Tr {}\npub struct S;\n";
        let files = [("src/lib.rs", library), ("src/main.rs", program)];
        let package = Package::parse("2021", &files);
        assert_eq!(package.links(&["", "parts", "S"]), ["Struct S"]);
        assert_eq!(package.links(&["", "parts", "Tr"]), ["Trait Tr"]);
    }

    /// A name declared in the crate comes before that of a primitive type.
    #[test]
    fn primitive_name() {
        let lib = "#[allow(non_camel_case_types)]\npub struct f16;\npub fn f(_: f16) {}\n";
        assert_eq!(both(lib, |p| p.links(&["f16"])), [["Struct f16"]; 2]);
    }

    /// Whatever has the name of a primitive type comes before it, except a module. The path is that of `f`,
    /// and the result its links and the cause if there are none.
    #[test]
    fn primitive_order() {
        let cases = [
            ("mod m { pub struct u8; } use m::u8;", "Struct u8"),
            ("mod m { pub struct u8; } use m::*;", "Struct u8"),
            ("type u8 = bool;", "TypeAlias u8"),
            ("mod m { pub struct u8; }", "builtin"),
            ("mod u8 {}", "builtin"),
            ("mod m { pub mod u8 {} } use m::u8;", "builtin"),
            ("use std::u8;", "builtin"),
            ("fn u8() {}", "builtin"),
            ("use std::fmt::*;", "builtin"),
            ("", "builtin"),
        ];
        for (items, expected) in cases {
            let lib = format!("{items}\npub fn f(_: u8) {{}}\n");
            let found = both(&lib, |p| links_or_causes(p, &["u8"]));
            assert_eq!(found, [[expected]; 2], "{items}");
        }
        let lib = "trait u8 {}\npub fn f(_: &u8) {}\n";
        let found = both(lib, |p| links_or_causes(p, &["u8"]));
        assert_eq!(found, [["Trait u8"], ["other kind"]]);
        let lib = "pub struct u8;\npub fn f<u8>(_: u8) {}\n";
        assert_eq!(both(lib, |p| p.links(&["u8"])), [["parameter u8 of f"]; 2]);
    }

    /// The links of the types written as `path`, and the causes of those that have none.
    fn links_or_causes(package: &Package, path: &[&str]) -> Vec<String> {
        let mut found = package.links(path);
        found.extend(package.causes(path).iter().map(|cause| cause.to_string()));
        found
    }

    const MODULE_T: &str =
        "pub mod T { pub struct Out; pub trait Tr {} }\npub trait Tr { type Out; }\n";

    /// In `T::Out` a type parameter `T` comes before a module `T`, whatever declares the parameter.
    #[test]
    fn parameter_before_module() {
        let uses = [
            "pub fn f<T: Tr>(_: T::Out) {}",
            "pub fn f<T: Tr>() -> Option<T::Out> { None }",
            "pub fn f<T: Tr>() where T::Out: Copy {}",
            "pub struct S<T: Tr>(pub T::Out);",
            "pub enum E<T: Tr> { A(T::Out) }",
            "pub union U<T: Tr> { pub a: *const T::Out }",
            "pub type A<T: Tr> = Option<T::Out>;",
            "pub trait Q<T: Tr>: Into<T::Out> {}",
            "pub trait Q<T: Tr> { fn m(_: T::Out); }",
            "pub trait Q<T: Tr> { const C: Option<T::Out>; }",
            "pub trait Q<T: Tr> { type A: Into<T::Out>; }",
            "pub trait Q { type A<T: Tr>: Into<T::Out>; }",
            "pub trait Q { fn m<T: Tr>(_: T::Out); }",
            "pub trait P<X> {}\nimpl<T: Tr> P<T::Out> for Vec<T> {}",
            "pub struct S<T>(T);\nimpl<T: Tr> S<T> { pub fn m(_: T::Out) {} }",
            "pub struct S<T>(T);\nimpl<T: Tr> S<T> { pub const C: Option<T::Out> = None; }",
            "pub trait Q { type A; }\nimpl<T: Tr> Q for Vec<T> { type A = T::Out; }",
            "pub struct S;\nimpl S { pub fn m<T: Tr>(_: T::Out) {} }",
        ];
        for text in uses {
            let lib = format!("{MODULE_T}{text}\n");
            let found = both(&lib, |p| links_or_causes(p, &["T", "Out"]));
            assert_eq!(found, [["needs types"]; 2], "{text}");
        }
    }

    /// A parameter does not reach past its item, and hides nothing in a path that starts elsewhere.
    #[test]
    fn module_beside_parameter() {
        let cases: [(&str, &[&str]); 4] = [
            ("pub fn f<T>(_: self::T::Out) {}", &["self", "T", "Out"]),
            ("pub fn f<T>(_: crate::T::Out) {}", &["crate", "T", "Out"]),
            ("pub fn f<T>() {}\npub fn g(_: T::Out) {}", &["T", "Out"]),
            (
                "pub struct S;\nimpl S { pub fn f<T>() {} pub fn g(_: T::Out) {} }",
                &["T", "Out"],
            ),
        ];
        for (text, path) in cases {
            let lib = format!("{MODULE_T}{text}\n");
            let found = both(&lib, |p| links_or_causes(p, path));
            assert_eq!(found, [["Struct Out"]; 2], "{text}");
        }
        let lib = format!("{MODULE_T}pub fn f<T>(_: ::T::Out) {{}}\n");
        let package = Package::parse("2015", &[("src/lib.rs", &lib)]);
        assert_eq!(package.links(&["", "T", "Out"]), ["Struct Out"]);
        let lib = format!("{MODULE_T}pub fn f<T: Tr>(_: <T as crate::Tr>::Out) {{}}\n");
        let found = both(&lib, |p| links_or_causes(p, &["crate", "Tr"]));
        assert_eq!(found, [["Trait Tr"]; 2]);
    }

    /// `U: T::Tr` and `U: T` are errors in rustc if `T` is a parameter: it does not go on to the module or the trait.
    #[test]
    fn parameter_as_bound() {
        let lib = format!("{MODULE_T}pub fn f<T, U: T::Tr>() {{}}\n");
        let found = both(&lib, |p| links_or_causes(p, &["T", "Tr"]));
        assert_eq!(found, [["needs types"]; 2]);
        let lib = "pub trait T {}\npub fn f<T, U: T>() {}\n";
        let found = both(lib, |p| links_or_causes(p, &["T"]));
        assert_eq!(found, [["needs types"]; 2]);
    }

    const BARE: &str = "pub trait Tr<X = u8> {}\npub trait Of {}\npub struct S;\n";

    /// Before edition 2021 a trait stands for its trait object without `dyn`, and has the link that `dyn Tr` has.
    #[test]
    fn bare_trait_object() {
        let uses = [
            "pub fn f(_: &Tr) {}",
            "pub fn f(_: Box<Tr>) {}",
            "pub fn f(_: Box<Tr<S>>) {}",
            "pub fn f(_: &(Tr)) {}",
            "pub fn f() -> Option<*const Tr> { None }",
            "pub struct Has { pub a: Box<Tr> }",
            "pub type Alias = Tr;",
            "impl Tr { pub fn m(&self) {} }",
            "impl Of for Tr {}",
            "impl Of for Vec<Box<Tr>> {}",
        ];
        for text in uses {
            let lib = format!("{BARE}{text}\n");
            let found = ["2015", "2018", "2021", "2024"].map(|edition| {
                let package = Package::parse(edition, &[("src/lib.rs", &lib)]);
                links_or_causes(&package, &["Tr"])
            });
            // rustc from 2021 on: "expected a type, found a trait".
            let expected = [["Trait Tr"], ["Trait Tr"], ["other kind"], ["other kind"]];
            assert_eq!(found, expected, "{text}");
        }
    }

    /// The node says what the source says, a path without `dyn`, so its ID is that of any other path.
    #[test]
    fn bare_trait_node() {
        let lib = format!("{BARE}pub fn f(_: &Tr, _: &dyn Tr) {{}}\n");
        let package = Package::parse("2018", &[("src/lib.rs", &lib)]);
        let kinds = package.params("f").into_iter().map(|id| {
            let TypeNode::Reference(node) = package.node(id.into()) else {
                panic!("not a reference");
            };
            match package.node(node.referenced.into()) {
                TypeNode::Named(_) => "path",
                TypeNode::TraitObject(_) => "trait object",
                other => panic!("{other:?}"),
            }
        });
        assert_eq!(kinds.collect::<Vec<_>>(), ["path", "trait object"]);
        assert_eq!(package.links(&["Tr"]), ["Trait Tr"; 2]);
    }

    /// `Self` in `impl Tr` is that trait object, and has the link of the header.
    #[test]
    fn bare_trait_self() {
        let lib = format!("{BARE}impl Tr {{ pub fn m(&self) -> &Self {{ self }} }}\n");
        let found = both(&lib, |p| links_or_causes(p, &["Self"]));
        assert_eq!(found, [["Trait Tr"], ["other kind"]]);
    }

    /// The other rules for names hold for these traits too.
    #[test]
    fn bare_trait_lookup() {
        let cases: [(&str, &[&str], &str); 5] = [
            (
                "pub mod m { pub trait In {} }\nuse m::In as Other;\npub fn f(_: &Other) {}",
                &["Other"],
                "Trait In",
            ),
            (
                "pub mod m { pub trait In {} }\npub fn f(_: &m::In) {}",
                &["m", "In"],
                "Trait In",
            ),
            (
                "pub trait In {}\npub fn f<In>(_: &In) {}",
                &["In"],
                "parameter In of f",
            ),
            ("pub fn In() {}\npub fn f(_: &In) {}", &["In"], "other kind"),
            // As in `gimli`: the import hides the trait, though its own item is not known.
            (
                "pub mod m { pub trait In {} }\nuse m::*;\nuse outside::In;\npub fn f(_: &In) {}",
                &["In"],
                "glob?",
            ),
        ];
        for (text, path, expected) in cases {
            let package = Package::parse("2018", &[("src/lib.rs", text)]);
            assert_eq!(links_or_causes(&package, path), [expected], "{text}");
        }
    }

    /// `<T>::Out` is the associated type of `T`, whatever else is named `Out`.
    #[test]
    fn qualified_name() {
        let lib = "pub trait Tr { type Out; }\npub fn f<T: Tr, Out>(_: <T>::Out, _: T) {}\n";
        let found = both(lib, |p| {
            (p.links(&["Out"]).len(), p.causes(&["Out"]).join(","))
        });
        assert_eq!(found, EDITIONS.map(|_| (0, "needs types".to_string())));
    }

    /// `N` in `A<N>` is a value, and the parser cannot tell it from a type by its form.
    #[test]
    #[ignore = "new: the const argument `N` is stored as a type named `N`"]
    fn const_argument() {
        let lib = "pub struct A<const N: usize>;\npub fn f<const N: usize>(_: A<N>) {}\n";
        assert_eq!(both(lib, Package::paths), [["usize", "usize", "A"]; 2]);
    }
}

/// What is stored that the source does not say, or the other way round.
mod parts {
    use super::*;

    /// `U` is an argument of `Conv`, and `Out` has none.
    #[test]
    fn projection_arguments() {
        let lib = "pub trait Conv<U> { type Out; }\n\
                   pub fn f<T: Conv<U>, U>(_: <T as Conv<U>>::Out) {}\n";
        let found = both(lib, |package| {
            let TypeNode::Named(node) = package.node(package.params("f")[0].into()) else {
                panic!("not a path");
            };
            let qualified = node.qualified.as_ref().expect("a projection");
            let conv = qualified.trait_ref.expect("the trait of the projection");
            let conv = package.node(conv.into());
            assert_eq!(written_path(conv), Some(vec!["Conv"]));
            let own = matches!(
                node.path.segments[..],
                [PathSegment {
                    arguments: SegmentArguments::None,
                    ..
                }]
            );
            (
                own,
                node.path.names().join("::"),
                conv.child_type_ids().len(),
            )
        });
        assert_eq!(found, EDITIONS.map(|_| (true, "Out".to_string(), 1)));
    }

    /// A crate is a module and not a type.
    #[test]
    fn extern_crate() {
        let lib = "extern crate core;\n";
        assert_eq!(both(lib, Package::paths), [[""; 0]; 2]);
    }

    #[test]
    fn negative_impl() {
        // Only nightly Rust has negative impls.
        let shapes = ["impl Tr for X {}", "impl !Tr for X {}"].map(|written| {
            let lib = format!("pub trait Tr {{}}\npub struct X;\n{written}\n");
            both(&lib, |package| {
                let mut shape = package.shape(&package.graph.impls()[0]);
                shape["span"].take();
                shape
            })
        });
        let same = [0, 1].map(|edition| shapes[0][edition] == shapes[1][edition]);
        assert_eq!(same, [false; 2]);
    }

    #[test]
    fn lifetime_predicate() {
        let lib = "pub struct Foo;\npub fn f() where Vec<Foo>: 'static {}\n";
        let found = both(lib, |package| {
            let count = package.function("f").where_predicates.len();
            (count, package.links(&["Foo"]))
        });
        assert_eq!(found, EDITIONS.map(|_| (1, vec!["Struct Foo".to_string()])));
    }

    #[test]
    fn const_default() {
        let shapes = ["const N: usize = 3", "const N: usize"].map(|written| {
            let lib = format!("pub trait Tr<{written}> {{}}\n");
            both(&lib, |package| {
                package.shape(&package.graph.traits()[0].generic_params)
            })
        });
        let same = [0, 1].map(|edition| shapes[0][edition] == shapes[1][edition]);
        assert_eq!(same, [false; 2]);
    }

    /// The parser keeps the text of every length. What is stored is tested in `ploke-db`.
    #[test]
    fn array_lengths() {
        let lib = "pub fn f<const N: usize>(_: [u8; N], _: [u8; 4usize], _: [u8; 1_024], _: [u8; 1 + 2]) {}\n";
        let found = both(lib, |package| {
            let sizes = package.params("f").into_iter().map(|id| {
                let TypeNode::Array(node) = package.node(id.into()) else {
                    panic!("not an array");
                };
                node.length.0.clone()
            });
            sizes.collect::<Vec<_>>()
        });
        assert_eq!(found, [["N", "4usize", "1_024", "1 + 2"]; 2]);
    }

    /// Whether `[u8; first]` and `[u8; second]` are one type, in each edition.
    fn same_length(first: &str, second: &str) -> [bool; 2] {
        let lib =
            format!("pub fn f<'a, const N: usize>(_: [u8; {first}], _: [u8; {second}]) {{}}\n");
        both(&lib, |package| {
            let params = package.params("f");
            params[0] == params[1]
        })
    }

    #[test]
    fn length_without_layout() {
        let lengths = [
            ["{N+1}", "{ /* one */ N\n+ 1 // more\n }"],
            ["A::<{N}>::B", "A :: < { N } > :: B"],
            ["m!(a,-b)", "m!(a, -b)"],
            ["m!({&'a b})", "m!({ & 'a b })"],
        ];
        for [first, second] in lengths {
            assert_eq!(same_length(first, second), [true; 2], "{first}");
        }
        assert_eq!(same_length("m!(a == b)", "m!(a = = b)"), [false; 2]);
        assert_eq!(same_length("m!(a ..= b)", "m!(a .. = b)"), [false; 2]);
    }
}

/// Two cases of `type_use_resolution.rs` that `type_relations_v2.rs` does not have (5.3).
mod resolver_cases {
    use super::*;
    use crate::common::build_tree_for_tests;
    use crate::common::type_relation_resolution::*;

    fn check(fixture: &str, expected: ExpectedTypeRelation<'_>) {
        let (graph, tree) = build_tree_for_tests(fixture);
        let report = crate::common::type_report(&graph, &tree);
        let view = TypeRelationView::new(&graph, &report);
        view.assert_once(expected).expect("the relation");
    }

    #[test]
    fn math_operation_return() {
        let owner = item(
            &["crate", "func", "return_types", "restricted_duplicate"],
            "math_operation_producer",
            ItemKind::Function,
        );
        let target = item(&["crate"], "MathOperation", ItemKind::TypeAlias);
        let source = ordinary_source(owner, TypeUseSourceSlot::FunctionReturn, root());
        check(
            "fixture_types",
            ordinary_relation(source, ordinary_item(target)),
        );
    }

    #[test]
    fn trait_argument() {
        let owner = impl_block(
            &["crate", "inner_mod"],
            &["InnerStruct"],
            Some(&["TopLevelTrait"]),
        );
        let source = ordinary_source(owner, TypeUseSourceSlot::ImplTrait, named(&["T"]));
        check(
            "fixture_conflation",
            ordinary_relation(source, ordinary_type_param(owner, "T")),
        );
    }
}
