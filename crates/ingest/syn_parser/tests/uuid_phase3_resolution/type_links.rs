//! Which definition a type in the source is linked to, against what it means to rustc.
//!
//! Each source is parsed for edition 2015, which has its own visitor, and for 2021; a failure shows both.

use syn_parser::parser::nodes::{
    AnyNodeId, AnyTypeId, AsAnyNodeId, FunctionNode, OrdinaryTypeUseId,
};
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::types::{GenericParamNode, TypeNode};
use syn_parser::resolve::type_resolution_v2::{TypeRelationReport, resolve_types_of_trees};
use syn_parser::resolve::unresolved::UnresolvedTypeSource;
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
        for node in self.graph.traits() {
            if let Some(found) = node.assoc_types.iter().find(|n| n.id.as_any() == target) {
                return format!("{} of trait {}", found.name, node.name);
            }
        }
        for node in self.graph.impls() {
            if let Some(found) = node.assoc_types.iter().find(|n| n.id.as_any() == target) {
                return format!("{} of impl", found.name);
            }
        }
        let item = self.graph.find_node_unique(target).expect("the target");
        format!("{:?} {}", item.kind(), item.name())
    }

    /// The links of the types whose path ends in `name` after something else, or their causes with a `-`.
    fn associated(&self, name: &str) -> Vec<String> {
        let is_meant = |id: AnyTypeId| match self.node(id) {
            TypeNode::Named(node) => {
                node.path.last().is_some_and(|last| last == name)
                    && (node.path.len() > 1 || node.qualifier.is_some())
            }
            _ => false,
        };
        let mut found = Vec::new();
        for report in &self.reports {
            for relation in &report.relations {
                if let TypeRelation::Ordinary { source, target } = relation
                    && is_meant((*source).into())
                {
                    found.push(self.target_name(target.as_any()));
                }
            }
            for missed in &report.unresolved {
                if let UnresolvedTypeSource::Ordinary(source) = missed.source
                    && is_meant(source.into())
                {
                    found.push(format!("-{}", missed.cause.label()));
                }
            }
        }
        found
    }

    /// What the types written as `path` are linked to.
    fn links(&self, path: &[&str]) -> Vec<String> {
        let relations = self.reports.iter().flat_map(|report| &report.relations);
        let found = relations.filter_map(|relation| {
            let (source, target) = match *relation {
                TypeRelation::Ordinary { source, target } => {
                    (AnyTypeId::from(source), target.as_any())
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
}

/// `check` on `lib` in both editions, 2015 first.
fn both<T: std::fmt::Debug>(lib: &str, check: impl Fn(&Package) -> T) -> [T; 2] {
    EDITIONS.map(|edition| check(&Package::parse(edition, &[("src/lib.rs", lib)])))
}

fn written_path(node: &TypeNode) -> Option<&[String]> {
    match node {
        TypeNode::Named(node) => Some(&node.path),
        TypeNode::TraitRef(node) => Some(&node.path),
        _ => None,
    }
}

/// rustc takes `Self` in an impl for the type of its header, in a struct, enum or union for that type,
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

    /// The type of the header is no item, so there is nothing to link to.
    #[test]
    fn header_without_a_name() {
        for header in ["&'static u8", "[u8; 3]", "(u8, u16)"] {
            let lib = format!(
                "pub trait Tr {{ fn f(self) -> Self; }}\n\
                 impl Tr for {header} {{ fn f(self) -> Self {{ self }} }}\n"
            );
            let found = both(&lib, |p| {
                let mut causes = p.causes(&["Self"]);
                causes.sort();
                causes.join(", ")
            });
            assert_eq!(found, ["`Self` of a header, trait `Self`"; 2], "{header}");
        }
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
            assert_eq!(found, [["Out of trait Tr"]; 2], "{text}");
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
            // As in `gimli`: the import hides the trait, unless it is for a macro.
            (
                "pub mod m { pub trait In {} }\nuse m::*;\nuse outside::In;\npub fn f(_: &In) {}",
                &["In"],
                "several candidates",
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
        let found = both(lib, |p| p.links(&["Out"]));
        assert_eq!(found, [["Out of trait Tr"]; 2]);
    }
}

/// A crate is a module and not a type.
#[test]
fn extern_crate_makes_no_type() {
    let found = both("extern crate core;\n", |p| p.graph.type_graph().len());
    assert_eq!(found, [0; 2]);
}

/// `T::Out`, `Self::Out` and `<T as Tr>::Out`, which rustc looks up in the traits that are asked of `T`.
mod associated_types {
    use super::*;

    /// What rustc says of `Out` in the last line of each text.
    fn check(cases: &[(&str, &str)]) {
        for &(text, expected) in cases {
            let found = both(text, |p| {
                let mut found = p.associated("Out");
                found.sort();
                found.join(", ")
            });
            assert_eq!(found, [expected; 2], "{text}");
        }
    }

    #[test]
    fn of_a_parameter() {
        check(&[
            (
                "pub trait Tr { type Out; }\npub fn f<T: Tr>(_: T::Out) {}",
                "Out of trait Tr",
            ),
            (
                "pub trait Tr { type Out; }\npub fn f<T>(_: T::Out) where T: Tr {}",
                "Out of trait Tr",
            ),
            (
                "pub trait Tr { type Out; }\npub fn f<T>(_: <T>::Out) where T: Tr {}",
                "Out of trait Tr",
            ),
            // The bound is on the impl, or on the method only.
            (
                "pub trait Tr { type Out; }\npub struct S<T>(T);\nimpl<T: Tr> S<T> { pub fn m(_: T::Out) {} }",
                "Out of trait Tr",
            ),
            (
                "pub trait Tr { type Out; }\npub struct S<T>(T);\nimpl<T> S<T> { pub fn m(_: T::Out) where T: Tr {} }",
                "Out of trait Tr",
            ),
            (
                "pub trait Tr { type Out; }\npub trait Q<T: Tr> { const C: Option<T::Out>; }",
                "Out of trait Tr",
            ),
            // Another trait of the bounds has other types.
            (
                "pub trait Tr { type Out; }\npub trait No { type Other; }\npub fn f<T: No + Clone + Tr>(_: T::Out) {}",
                "Out of trait Tr",
            ),
        ]);
    }

    #[test]
    fn of_a_supertrait() {
        let traits = "pub mod m { pub trait Top { type Out; } pub trait Mid: Top {} }\n\
                      pub trait Low where Self: m::Mid {}\n";
        for text in [
            "pub fn f<T: Low>(_: T::Out) {}",
            "pub fn f<T: m::Mid>(_: T::Out) {}",
            "pub trait Q: Low { fn m(_: Self::Out); }",
            "pub trait Q { fn m(_: Self::Out) where Self: Low; }",
            "pub struct S<T>(T);\nimpl<T: m::Mid> S<T> { pub fn m(_: T::Out) {} }",
        ] {
            check(&[(&format!("{traits}{text}"), "Out of trait Top")]);
        }
    }

    /// In an impl it is what the impl gives, also for a trait of another package.
    #[test]
    fn of_self_in_an_impl() {
        check(&[
            (
                "pub struct S;\nimpl Iterator for S { type Item = u8; type Out = u8; fn next(&mut self) -> Option<Self::Out> { None } }",
                "Out of impl",
            ),
            (
                "pub trait Tr { type Out; }\npub trait Low: Tr { fn f(_: Self::Out); }\n\
                 impl<T: Tr> Low for T { fn f(_: Self::Out) {} }",
                "Out of trait Tr, Out of trait Tr",
            ),
            // Only the trait of the impl counts, not what is asked of the type.
            (
                "pub trait Tr { type Out; }\npub trait No {}\nimpl<T: Tr> No for T { const C: Option<Self::Out> = None; }",
                "-no such associated type",
            ),
            (
                "pub trait Tr { type Out; }\nimpl<T: Tr> Drop for T { const C: Option<Self::Out> = None; }",
                "-trait without link",
            ),
        ]);
    }

    #[test]
    fn of_a_named_trait() {
        check(&[
            (
                "pub trait Tr { type Out; }\npub fn f<T: Tr>(_: <T as Tr>::Out) {}",
                "Out of trait Tr",
            ),
            (
                "pub trait Tr { type Out; }\npub fn f(_: <Vec<u8> as Tr>::Out) {}",
                "Out of trait Tr",
            ),
            // E0576 in rustc: a supertrait does not count here.
            (
                "pub trait Tr { type Out; }\npub trait Low: Tr {}\npub fn f<T: Low>(_: <T as Low>::Out) {}",
                "-no such associated type",
            ),
            (
                "pub fn f<T: Iterator>(_: <T as Iterator>::Out) {}",
                "-trait without link",
            ),
        ]);
    }

    #[test]
    fn of_self_as_the_trait_of_the_impl() {
        let one = "pub trait Tr<A = u8> { type Out; }\npub trait No { fn f(); }\npub struct S;\n";
        for (text, expected) in [
            (
                "impl Tr for S { type Out = u8; const C: Option<<Self as Tr>::Out> = None; }",
                "Out of impl",
            ),
            (
                "impl Tr<&'static [u8]> for S { type Out = u8; const C: Option<<Self as Tr<&[u8]>>::Out> = None; }",
                "Out of impl",
            ),
            // Another impl gives this one.
            (
                "impl Tr<u8> for S { type Out = u8; const C: Option<<Self as Tr<u16>>::Out> = None; }",
                "Out of trait Tr",
            ),
            (
                "impl Tr<u8> for S { type Out = u8; const C: Option<<S as Tr<u8>>::Out> = None; }",
                "Out of trait Tr",
            ),
            (
                "impl No for S { fn f() { } const C: Option<<Self as Tr>::Out> = None; }",
                "Out of trait Tr",
            ),
            (
                "impl std::ops::Add for S { type Out = u8; const C: Option<<Self as std::ops::Add>::Out> = None; }",
                "Out of impl",
            ),
            (
                "impl std::ops::Add for S { type Out = u8; const C: Option<<Self as std::ops::Sub>::Out> = None; }",
                "-trait without link",
            ),
        ] {
            check(&[(&format!("{one}{text}"), expected)]);
        }
    }

    #[test]
    fn without_a_link() {
        check(&[
            // `Iterator` and `Clone` are in `std`.
            (
                "pub trait No {}\npub fn f<T: Iterator + No>(_: T::Out) {}",
                "-trait without link",
            ),
            (
                "pub trait No {}\npub fn f<T: No>(_: T::Out) {}",
                "-no such associated type",
            ),
            // `?Tr` asks for nothing.
            (
                "pub trait Tr { type Out; }\npub fn f<T: ?Tr>(_: T::Out) {}",
                "-no such associated type",
            ),
            // E0221 in rustc
            (
                "pub trait A { type Out; }\npub trait B { type Out; }\npub fn f<T: A + B>(_: T::Out) {}",
                "-several candidates",
            ),
            // E0223 in rustc
            ("pub fn f(_: <Vec<u8>>::Out) {}", "-needs types"),
            (
                "pub trait Tr { type Out; }\npub fn f<T: Tr>(_: T::A::Out) {}",
                "-needs types",
            ),
        ]);
    }

    /// The bounds of a trait of the library mean what they mean there, not in the test that uses it.
    #[test]
    fn of_a_trait_in_the_library() {
        let lib = "pub mod inner { pub trait Real { type Out; } }\nuse inner::Real as Top;\npub trait Low: Top {}\n";
        let main = "use parts::Low;\npub trait Top { type Out; }\nfn f<T: Low>(_: T::Out) {}\nfn main() {}\n";
        let found = EDITIONS.map(|edition| {
            let files = [("src/lib.rs", lib), ("src/main.rs", main)];
            Package::parse(edition, &files).associated("Out")
        });
        assert_eq!(found, [["Out of trait Real"]; 2]);
    }
}
