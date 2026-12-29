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

fn written_path(node: &TypeNode) -> Option<&[String]> {
    match node {
        TypeNode::Named(node) => Some(&node.path),
        TypeNode::TraitBound(node) => Some(&node.path),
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
    #[ignore = "3.1: `fn(u8) -> u16` and `fn(u8, u16)` have one type ID"]
    fn fn_pointer_id() {
        assert_eq!(FN_POINTER.share_id(), [false; 2]);
    }

    #[test]
    fn fn_pointer_shape() {
        assert_eq!(FN_POINTER.share_shape(), [false; 2]);
    }

    /// The second keeps its own parameters and return type.
    #[test]
    #[ignore = "3.1: `fn(u8, u16)` after `fn(u8) -> u16` is read back as the first"]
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
    #[ignore = "3.1: two fields with different function pointers have one type ID"]
    fn field_ids() {
        let lib = "pub struct S { pub a: fn(u8) -> u16, pub b: fn(u8, u16) }\n";
        let found = both(lib, |package| {
            let nodes = package.graph.type_graph().iter();
            nodes.filter(|n| matches!(n, TypeNode::Function(_))).count()
        });
        assert_eq!(found, [2; 2]);
    }

    #[test]
    #[ignore = "3.1: `Fn(u8) -> u16` and `Fn(u8, u16)` have one type ID"]
    fn fn_trait_id() {
        assert_eq!(FN_TRAIT.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `Fn(u8) -> u16` is that of `Fn(u8, u16)`"]
    fn fn_trait_shape() {
        assert_eq!(FN_TRAIT.share_shape(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: `Tr<u8, Item = B>` and `Tr<u8, B>` have one type ID"]
    fn binding_id() {
        assert_eq!(BINDING.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `Tr<u8, Item = B>` is that of `Tr<u8, B>`"]
    fn binding_shape() {
        assert_eq!(BINDING.share_shape(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: `Tr<X = u8, Y = u16>` and `Tr<Y = u8, X = u16>` have one type ID"]
    fn binding_name_id() {
        assert_eq!(BINDING_NAME.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `Tr<X = u8, Y = u16>` is that of `Tr<Y = u8, X = u16>`"]
    fn binding_name_shape() {
        assert_eq!(BINDING_NAME.share_shape(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: `A<u8>::C` and `A::C<u8>` have one type ID"]
    fn argument_place_id() {
        assert_eq!(ARGUMENT_PLACE.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `A<u8>::C` is that of `A::C<u8>`"]
    fn argument_place_shape() {
        assert_eq!(ARGUMENT_PLACE.share_shape(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: `fn(u8, ...)` and `fn(u8)` have one type ID"]
    fn variadic_id() {
        assert_eq!(VARIADIC.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `fn(u8, ...)` is that of `fn(u8)`"]
    fn variadic_shape() {
        assert_eq!(VARIADIC.share_shape(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: `Box<dyn A + 'a>` and `Box<dyn A>` have one type ID"]
    fn object_lifetime_id() {
        assert_eq!(OBJECT_LIFETIME.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `Box<dyn A + 'a>` is that of `Box<dyn A>`"]
    fn object_lifetime_shape() {
        assert_eq!(OBJECT_LIFETIME.share_shape(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: `Foo<'a>` and `Foo<'b>` have one type ID"]
    fn lifetime_id() {
        assert_eq!(LIFETIME.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `Foo<'a>` is that of `Foo<'b>`"]
    fn lifetime_shape() {
        assert_eq!(LIFETIME.share_shape(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: `A<3>` and `A<4>` have one type ID"]
    fn const_id() {
        assert_eq!(CONST.share_id(), [false; 2]);
    }

    #[test]
    #[ignore = "3.1: the node of `A<3>` is that of `A<4>`"]
    fn const_shape() {
        assert_eq!(CONST.share_shape(), [false; 2]);
    }

    /// `?Sized` takes a requirement away, `Sized` states it.
    #[test]
    #[ignore = "3.1: the bounds `?Sized` and `Sized` have one type ID"]
    fn maybe_sized_id() {
        let lib = "pub fn f<T: ?Sized, U: Sized>(_: &T, _: U) {}\n";
        let found = both(lib, |package| {
            let params = &package.function("f").generic_params;
            params[0].kind.bounds() == params[1].kind.bounds()
        });
        assert_eq!(found, [false; 2]);
    }

    #[test]
    #[ignore = "section 4: `?Sized` is stored as the bound `Sized`"]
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
    #[ignore = "3.4: the bounds of two associated types have one type ID"]
    fn assoc_bound_ids() {
        let lib = "pub trait Tr { type A<U>: Into<U>; type B<U>: Into<U>; }\n";
        let found = both(lib, |package| {
            let bounds = &package.graph.traits()[0].associated_type_bounds;
            assert_eq!(bounds.len(), 2);
            bounds[0].bound_type_id == bounds[1].bound_type_id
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
    #[ignore = "3.4: `U` in the bound of `Out<U>` is linked to a struct named `U`"]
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
    #[ignore = "3.6: the bound `::a::Tr` has no link in edition 2015"]
    fn global_bound() {
        assert_eq!(global_links(&["a", "Tr"]), ["Trait Tr"]);
    }

    #[test]
    #[ignore = "3.6: `::a::Tr` in `<T as ::a::Tr>::Out` has no link in edition 2015"]
    fn global_qualifier() {
        let lib = "pub mod a { pub trait Tr { type Out; } }\npub struct W<T>(T);\n\
                   impl<T> W<T> where T: a::Tr { pub fn f(_: <T as ::a::Tr>::Out) {} }\n";
        let package = Package::parse("2015", &[("src/lib.rs", lib)]);
        assert_eq!(package.links(&["a", "Tr"]), ["Trait Tr", "Trait Tr"]);
    }

    /// In edition 2021 `::parts` is the library of the package, seen from its program.
    #[test]
    #[ignore = "3.6: the bound `::parts::Tr` has no link in a program of edition 2021"]
    fn library_bound() {
        let program = "fn f<T: ::parts::Tr>(_: ::parts::S, _: T) {}\nfn main() {}\n";
        let library = "pub trait Tr {}\npub struct S;\n";
        let files = [("src/lib.rs", library), ("src/main.rs", program)];
        let package = Package::parse("2021", &files);
        assert_eq!(package.links(&["", "parts", "S"]), ["Struct S"]);
        assert_eq!(package.links(&["parts", "Tr"]), ["Trait Tr"]);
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
            ("trait u8 {}", "other kind"),
        ];
        for (items, expected) in cases {
            let lib = format!("{items}\npub fn f(_: u8) {{}}\n");
            let found = both(&lib, |p| {
                let mut found = p.links(&["u8"]);
                found.extend(p.causes(&["u8"]).iter().map(|cause| cause.to_string()));
                found
            });
            assert_eq!(found, [[expected]; 2], "{items}");
        }
        let lib = "pub struct u8;\npub fn f<u8>(_: u8) {}\n";
        assert_eq!(both(lib, |p| p.links(&["u8"])), [["parameter u8 of f"]; 2]);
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
    #[ignore = "3.8: `U` of `<T as Conv<U>>::Out` is also an argument of the projection"]
    fn projection_arguments() {
        let lib = "pub trait Conv<U> { type Out; }\n\
                   pub fn f<T: Conv<U>, U>(_: <T as Conv<U>>::Out) {}\n";
        let found = both(lib, |package| {
            let TypeNode::Named(node) = package.node(package.params("f")[0].into()) else {
                panic!("not a path");
            };
            let source = node.qualified_trait.expect("the trait of the projection");
            let TypeNode::Named(conv) = package.node(source.into()) else {
                panic!("not a path");
            };
            (node.arguments.len(), conv.arguments.len())
        });
        assert_eq!(found, [(0, 1); 2]);
    }

    /// A crate is a module and not a type.
    #[test]
    #[ignore = "3.11: `extern crate core` stores a type named `core`"]
    fn extern_crate() {
        let lib = "extern crate core;\n";
        assert_eq!(both(lib, Package::paths), [[""; 0]; 2]);
    }

    #[test]
    #[ignore = "section 4: `impl !Tr for X` is stored as `impl Tr for X`"]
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
    #[ignore = "section 4: `where Vec<Foo>: 'static` is dropped with its subject"]
    fn lifetime_predicate() {
        let lib = "pub struct Foo;\npub fn f() where Vec<Foo>: 'static {}\n";
        let found = both(lib, |package| {
            let count = package.function("f").where_predicates.len();
            (count, package.links(&["Foo"]))
        });
        assert_eq!(found, EDITIONS.map(|_| (1, vec!["Struct Foo".to_string()])));
    }

    #[test]
    #[ignore = "section 4: the default of a const parameter is dropped"]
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
                node.size.clone().expect("a length")
            });
            sizes.collect::<Vec<_>>()
        });
        assert_eq!(found, [["N", "4usize", "1_024", "1 + 2"]; 2]);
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
