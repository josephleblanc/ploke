//! What `x.name()` means, by the lookup in `resolve::impls::methods`. rustc judges each answer: every method in a test
//! gives another type, so a call that is given the type of ploke's answer compiles only if it is the right one.

use std::process::Command;

use ploke_core::Answer;
use syn_parser::{
    parser::{
        ParsedCodeGraph,
        graph::GraphAccess,
        nodes::{ItemSpan, MethodNode, TypeDefNode},
    },
    resolve::impls::{
        Arg, AssocId, Candidates, CodeOwner, Declared, Doubt, FieldLookup, Goal, Impls, Method,
        Runs, TraitKey, Ty, Unlisted, impls_of_trees,
    },
};

use super::impls_of_type::parse;

/// `Out7` for a method that gives it.
fn shown(graph: &ParsedCodeGraph, ty: &Ty) -> String {
    let name_of = |id: &_| {
        let mut types = graph.defined_types().iter();
        types.find_map(|node| match node {
            TypeDefNode::Struct(node) => {
                let own = syn_parser::parser::nodes::OrdinaryTypeDefId::from(node.id);
                (own == *id).then(|| node.name.clone())
            }
            _ => None,
        })
    };
    let args = |args: &[syn_parser::resolve::impls::Arg]| {
        let args = args.iter().map(|arg| match arg {
            syn_parser::resolve::impls::Arg::Type(ty) => shown(graph, ty),
            other => format!("{other:?}"),
        });
        match args.collect::<Vec<_>>() {
            args if args.is_empty() => String::new(),
            args => format!("<{}>", args.join(", ")),
        }
    };
    match ty {
        Ty::Item(syn_parser::resolve::impls::TypeKey::Own(id), own) => {
            format!("{}{}", name_of(id).expect("a struct"), args(own))
        }
        Ty::Builtin(name) => name.to_string(),
        Ty::Reference(false, inner) => format!("&'static {}", shown(graph, inner)),
        Ty::Tuple(parts) if parts.is_empty() => "()".to_string(),
        Ty::Open(_) => "_".to_string(),
        other => format!("{other:?}"),
    }
}

/// Each line of `asked` is `Type.name = answer`. The answer is what the method gives, `outside`, `none` or, if ploke must
/// not say it for sure, `?` with what it found: `? Out1 Out2`. The code stands in `fn ask`, which can have bounds.
#[track_caller]
fn check(lib: &str, asked: &[&str]) {
    let mut own = lib.to_string();
    for (at, line) in asked.iter().enumerate() {
        let (ty, _) = split(line);
        own += &format!("\npub struct PlokeAsk{at}({ty});");
    }
    let mut own_module = own.clone();
    if !own.contains("fn ask") {
        own_module += "\npub fn ask() {}";
    }
    let (graph, trees) = parse(&own_module);
    let mut impls = impls_of_trees(&graph, &trees).expect("impls");
    let impls: Impls<'_> = impls.remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = ask.expect("`fn ask`");
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");

    let mut wrong = Vec::new();
    let mut judged = format!("#![allow(warnings)]\n{lib}\n");
    let mut lines = Vec::new();
    for (at, line) in asked.iter().enumerate() {
        let (ty, rest) = split(line);
        let (name, expected) = rest.split_once(" = ").expect("an answer");
        let mut asks = graph.defined_types().iter().filter_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == format!("PlokeAsk{at}") => Some(node),
            _ => None,
        });
        let field = asks.next().expect("the question").fields[0].type_id;
        let ty_of_ask = impls.type_at(&site, field).expect("a type");
        let text = |methods: &[syn_parser::resolve::impls::Method]| {
            let outputs = methods.iter().map(|method| shown(&graph, &method.output));
            outputs.collect::<Vec<_>>().join(" ")
        };
        let found = impls.method(&site, &ty_of_ask, name, &[]);
        let answer = match found.expect("an answer") {
            Answer::All(all) => match (all.one(), &all.methods[..]) {
                (Some(method), _) => shown(&graph, &method.output),
                (None, []) => "outside".to_string(),
                (None, methods) => format!("one of {}", text(methods)),
            },
            Answer::AtLeast(some) if some.gaps() == [Doubt::NothingFits] => "none".to_string(),
            Answer::AtLeast(some) => {
                let found = text(&some.found.methods);
                format!("? {found}").trim().to_string()
            }
        };

        let listed = expected.split('/').next().expect("an answer");
        if answer != listed {
            wrong.push(format!("{line}, ploke says {answer}"));
        }
        // rustc: the line has to compile, or not for `none`.
        let first = expected
            .trim_start_matches("? ")
            .trim_start_matches("one of ");
        // No space in a type but for a lifetime
        let first = first.replace("'static ", "'static_");
        let first = first
            .split(' ')
            .next()
            .expect("a type")
            .replace("'static_", "'static ");
        // `Out1/usize`: ploke lists the first, and rustc takes the second.
        let first = first
            .rsplit_once('/')
            .map_or(first.clone(), |(_, taken)| taken.to_string());
        let given = match first.as_str() {
            "outside" | "none" | "?" => "_",
            first => first,
        };
        lines.push((judged.lines().count() + 1, *line, first == "none"));
        judged += &format!("fn ask{at}(x: {ty}) {{ let _: {given} = x.{name}(); }}\n");
    }
    assert!(wrong.is_empty(), "{lib}\n{wrong:#?}");

    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, &judged).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .arg("--out-dir")
        .args([dir.path(), &file])
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    for (number, line, is_none) in lines {
        let is_refused = errors.contains(&format!("lib.rs:{number}:"));
        assert_eq!(is_refused, is_none, "{line}\n{errors}");
    }
    assert!(!errors.contains("lib.rs:1:"), "{errors}");
}

fn split(line: &str) -> (&str, &str) {
    let (question, answer) = line.rsplit_once(" = ").expect("an answer");
    let dot = question.rfind('.').expect("a method");
    (
        &line[..dot],
        &line[dot + 1..question.len() + 3 + answer.len()],
    )
}

const OUTPUTS: &str = "
pub struct Out1; pub struct Out2; pub struct Out3; pub struct Out4;
";

/// The table in `design-trait-resolution.md`.
#[test]
fn order_of_rustc() {
    let lib = "pub struct Lamp; pub struct Wrap(Lamp); pub struct Gen<T>(T);
impl Lamp { pub fn a(&self) -> Out1 { Out1 } pub fn b(&self) -> Out1 { Out1 } pub fn c(&self) -> Out1 { Out1 }
    pub fn rc(self: std::rc::Rc<Self>) -> Out1 { Out1 } }
pub trait Tr { fn a(self) -> Out2; fn b(&self) -> Out2; } impl Tr for Lamp { fn a(self) -> Out2 { Out2 } fn b(&self) -> Out2 { Out2 } }
pub trait Dim { fn d(self) -> Out3; } impl Dim for &Lamp { fn d(self) -> Out3 { Out3 } }
pub trait Bright { fn d(self) -> Out4; } impl Bright for &mut Lamp { fn d(self) -> Out4 { Out4 } }
impl std::ops::Deref for Wrap { type Target = Lamp; fn deref(&self) -> &Lamp { &self.0 } }
pub trait Cc { fn c(&self) -> Out2; } impl Cc for Wrap { fn c(&self) -> Out2 { Out2 } }
pub trait Ea { fn e(&self) -> Out1; } impl<T: Copy> Ea for Gen<T> { fn e(&self) -> Out1 { Out1 } }
pub trait Eb { fn e(&self) -> Out2; } impl Eb for Gen<String> { fn e(&self) -> Out2 { Out2 } }
mod inner { pub struct P; impl P { fn g(&self) -> super::Out1 { super::Out1 } } }
pub trait Gg { fn g(&self) -> Out2; } impl Gg for inner::P { fn g(&self) -> Out2 { Out2 } }";
    check(
        &format!("{OUTPUTS}{lib}"),
        &[
            "Lamp.a = Out2",
            "&'static Lamp.a = Out1",
            "Lamp.b = Out1",
            "Lamp.d = Out3",
            "&'static mut Lamp.d = Out4",
            "Wrap.c = Out2",
            "Wrap.b = Out1",
            "inner::P.g = Out2",
            "Gen<String>.e = Out2",
            "Gen<u8>.e = Out1",
            "std::rc::Rc<Lamp>.rc = Out1",
            "Box<Lamp>.c = Out1",
            "&'static &'static Wrap.b = Out1",
        ],
    );
}

/// `<u8 as Unit>::Of` has no value, so rustc goes on to the trait.
#[test]
fn a_method_without_an_output_is_passed() {
    let lib =
        "pub struct Gen<T>(T); pub trait Unit { type Of; } impl Unit for bool { type Of = Out1; }
impl<T> Gen<T> { pub fn h(&self) -> T::Of where T: Unit { todo!() } }
pub trait Hh { fn h(&self) -> Out2; } impl<T> Hh for Gen<T> { fn h(&self) -> Out2 { Out2 } }";
    check(
        &format!("{OUTPUTS}{lib}"),
        &["Gen<bool>.h = Out1", "Gen<u8>.h = Out2"],
    );
}

/// `T: Shape` counts as if the type had the method, also without the trait in scope. Another trait in scope comes after.
#[test]
fn bounds_and_objects() {
    let lib = "mod inner { use super::*; pub trait Shape: Above { fn a(&self) -> Out1; fn make(&self) -> Self::Unit; type Unit; }
    pub trait Above { fn up(&self) -> Out2; } pub trait Plain { fn p(&self) -> Out3; } impl Plain for super::Lamp { fn p(&self) -> Out3 { Out3 } } }
pub trait Every { fn a(&self) -> Out4; fn p(&self) -> Out4; } impl<T: ?Sized> Every for T { fn a(&self) -> Out4 { Out4 } fn p(&self) -> Out4 { Out4 } }
pub struct Lamp; pub fn ask() {}";
    check(
        &format!("{OUTPUTS}{lib}"),
        &[
            // `&Box<..>` comes before the `*`, and `Every` is for all types.
            "Box<dyn inner::Shape<Unit = Out3>>.a = Out4",
            "&'static dyn inner::Shape<Unit = Out3>.a = Out1",
            "&'static dyn inner::Shape<Unit = Out3>.up = Out2",
            "&'static dyn inner::Shape<Unit = Out3>.make = Out3",
            "&'static dyn inner::Plain.p = Out3",
            "Lamp.p = Out4",
            "Vec<Lamp>.p = ? Out4",
        ],
    );
}

/// `use` lines decide which traits count: by name, as `_`, through `*`, and hidden by another item of the same name.
#[test]
fn traits_in_scope() {
    let lib = "pub struct Lamp;
mod a { pub trait One { fn a(&self) -> super::Out1; } impl One for super::Lamp { fn a(&self) -> super::Out1 { super::Out1 } }
    pub trait Two { fn b(&self) -> super::Out2; } impl Two for super::Lamp { fn b(&self) -> super::Out2 { super::Out2 } } }
mod b { pub trait Three { fn c(&self) -> super::Out3; } impl Three for super::Lamp { fn c(&self) -> super::Out3 { super::Out3 } }
    pub trait Four { fn d(&self) -> super::Out4; } impl Four for super::Lamp { fn d(&self) -> super::Out4 { super::Out4 } } }
use a::One as _; use b::*; pub struct Four;";
    check(
        &format!("{OUTPUTS}{lib}"),
        &[
            "Lamp.a = Out1",
            "Lamp.b = none",
            "Lamp.c = Out3",
            "Lamp.d = none",
        ],
    );
}

type Meant = Answer<Candidates, Doubt>;

fn is_open(found: &Meant) -> bool {
    match found {
        Answer::All(_) => false,
        Answer::AtLeast(some) => some.gaps() != [Doubt::NothingFits],
    }
}

/// The method, if it is the only one and nothing is missing.
fn one(found: &Meant) -> Option<&Method> {
    match found {
        Answer::All(all) => all.one(),
        Answer::AtLeast(_) => None,
    }
}

/// The answer for `x.name()` in the root of the library, and the header of the impl with the method that runs.
fn lookup(lib: &str, ty: &str, name: &str) -> (String, Meant) {
    let lib = format!("{lib} pub struct PlokeAsk({ty});");
    let (graph, trees) = parse(&lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let mut asks = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == "PlokeAsk" => Some(node),
        _ => None,
    });
    let node = asks.next().expect("the question");
    let site = impls.site(CodeOwner::Item(node.id.into())).expect("a site");
    let ty = impls
        .type_at(&site, node.fields[0].type_id)
        .expect("a type");
    let found = impls.method(&site, &ty, name, &[]).expect("an answer");
    let runs = match one(&found).map(|method| &method.runs) {
        Some(Runs::One(id)) => Some(*id),
        _ => None,
    };

    let mut homes = graph.impls().iter().filter(|node| {
        let mut methods = node.methods.iter();
        methods.any(|method| Some(AssocId::Method(method.id)) == runs)
    });
    let header = homes.next().map(|node| match node.span {
        ItemSpan::Written { place, .. } => lib[place.range()]
            .split(" {")
            .next()
            .expect("text")
            .to_string(),
        ItemSpan::Made { .. } => panic!("no macros here"),
    });
    (header.unwrap_or_default(), found)
}

/// A macro call that is not expanded can give the type a method of its own, which comes before that of a trait.
#[test]
fn what_a_macro_can_make() {
    let lib = "pub struct Lamp; pub trait Tr { fn a(&self); } impl<T> Tr for T { fn a(&self) {} } http::items!(Lamp);";
    assert!(is_open(&lookup(lib, "Lamp", "a").1));
    // It can also make a trait whose method takes `self`, which is before `&self`.
    assert!(is_open(&lookup(lib, "fn(u8)", "a").1));
    // Here `Tr` is at the first place, and only `std` can give a `fn` a method of its own.
    assert!(one(&lookup(lib, "&'static fn(u8)", "a").1).is_some());
    assert!(is_open(&lookup(lib, "&'static Lamp", "a").1));
}

/// The trait is not in the package, but the method that runs is.
#[test]
fn impls_of_foreign_traits() {
    let lib = "pub struct Lamp; pub struct Dark; impl http::Shine for Lamp { fn shine(&self) -> u8 { 1 } }";
    let used = format!("use http::Shine; {lib}");
    let (header, found) = lookup(&used, "&'static Lamp", "shine");
    assert_eq!(header, "impl http::Shine for Lamp");
    let method = one(&found).expect("one method");
    assert_eq!(
        method.declared,
        Declared::Outside(["http", "Shine", "shine"].map(String::from).to_vec())
    );
    assert_eq!(method.output, Ty::Builtin("u8"));
    // `http` can have an impl for every type, so this can be one of its methods, but not ours.
    assert_eq!(
        outside_names(&lookup(&used, "Dark", "shine").1),
        "of http::Shine"
    );

    // Another name of the same trait: what runs can be ours.
    let other = format!("use http::prelude::Shine; {lib}");
    assert!(is_open(&lookup(&other, "Lamp", "shine").1));
    // `http` can have an impl for `&Lamp`, but that comes after ours.
    assert!(one(&lookup(&used, "Lamp", "shine").1).is_some());
    assert!(is_open(&lookup(&used, "&'static &'static Lamp", "shine").1));
    // Not in scope
    assert_nothing_fits(&lookup(lib, "Lamp", "shine").1);
}

/// A call that is written means something. So this is no complete answer, which would say that the call runs nothing.
#[track_caller]
fn assert_nothing_fits(found: &Meant) {
    let Answer::AtLeast(some) = found else {
        panic!("{found:?} is complete");
    };
    assert_eq!(some.found, Candidates::default());
    assert_eq!(some.gaps(), [Doubt::NothingFits]);
}

/// `Lamp::name` and `<T as Tr>::name` have no steps: the type is that of the impl, and there is no `self`.
#[test]
fn paths() {
    let lib = "pub struct Lamp; pub struct Gen<T>(T); pub trait Make { fn make() -> Self; fn both() -> u16; }
impl Lamp { pub fn new() -> u8 { 1 } pub fn both() -> u8 { 1 } } impl Gen<u8> { pub fn only() -> u8 { 1 } } impl Gen<u16> { pub fn only() -> u16 { 1 } }
impl Make for Lamp { fn make() -> Self { Lamp } fn both() -> u16 { 1 } } impl<T> Make for Gen<T> { fn make() -> Self { todo!() } fn both() -> u16 { 1 } }
impl std::ops::Deref for Gen<bool> { type Target = Lamp; fn deref(&self) -> &Lamp { todo!() } } impl Default for Lamp { fn default() -> Self { Lamp } }
pub struct A(Lamp); pub struct B(Gen<u16>); pub struct C(Gen<bool>); pub fn ask<T: Make>(x: T) {}";
    let (graph, trees) = parse(lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let site = impls
        .site(CodeOwner::Function(graph.functions()[0].id))
        .expect("a site");
    let type_of = |of: &str| {
        let mut asks = graph.defined_types().iter().filter_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == of => Some(node.fields[0].type_id),
            _ => None,
        });
        let id = asks
            .next()
            .unwrap_or(graph.functions()[0].parameters[0].type_id);
        impls.type_at(&site, id).expect("a type")
    };
    let make = impls.trait_with(graph.traits()[0].id, Vec::new());
    let item = |of: &str, of_trait, name: &str| {
        let found = impls
            .item(&site, &type_of(of), of_trait, name, &[])
            .expect("an answer");
        match one(&found) {
            Some(method) => match &method.output {
                Ty::Param(_) => "T".to_string(),
                output => shown(&graph, output),
            },
            None => {
                assert_nothing_fits(&found);
                "None".to_string()
            }
        }
    };

    assert_eq!(item("A", None, "new"), "u8");
    assert_eq!(item("A", None, "both"), "u8");
    assert_eq!(item("A", Some(&make), "both"), "u16");
    assert_eq!(item("A", None, "default"), "Lamp");
    assert_eq!(item("B", None, "only"), "u16");
    assert_eq!(item("B", None, "make"), "Gen<u16>");
    // `Deref` does not count.
    assert_eq!(item("C", None, "new"), "None");
    assert_eq!(item("T", None, "make"), "T");
}

/// What `Asked::name` is, as the text of each item that it can mean. A `_` in the type stands for arguments that nobody wrote.
fn items(lib: &str, asked: &str, name: &str) -> (bool, Vec<String>) {
    let lib = format!("{lib} pub struct PlokeAsk({asked});");
    let (graph, trees) = parse(&lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let mut asks = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == "PlokeAsk" => Some(node),
        _ => None,
    });
    let node = asks.next().expect("the question");
    let site = impls.site(CodeOwner::Item(node.id.into())).expect("a site");
    let ty = impls.type_at(&site, node.fields[0].type_id);
    let ty = ty.expect("a type");
    let found = impls.item(&site, &ty, None, name, &[]).expect("an answer");
    let Answer::All(all) = found else {
        panic!("{asked}::{name}: {found:?}");
    };
    let (is_one, methods) = (all.one().is_some(), all.methods);

    let mut homes: Vec<(AssocId, &str)> = Vec::new();
    let text = |span: ItemSpan| match span {
        ItemSpan::Written { place, .. } => &lib[place.range()],
        ItemSpan::Made { .. } => panic!("no macros here"),
    };
    let of_traits = graph.traits().iter();
    let of_traits = of_traits.map(|node| (&node.methods, &node.assoc_consts));
    let of_impls = graph.impls().iter();
    let of_impls = of_impls.map(|node| (&node.methods, &node.assoc_consts));
    for (methods, consts) in of_traits.chain(of_impls) {
        let methods = methods.iter();
        homes.extend(methods.map(|own| (AssocId::Method(own.id), text(own.span))));
        let consts = consts.iter();
        homes.extend(consts.map(|own| (AssocId::Const(own.id), text(own.span))));
    }
    let mut all: Vec<_> = methods
        .iter()
        .map(|method| {
            let Runs::One(id) = method.runs else {
                panic!("{asked}::{name}: {method:?}");
            };
            let home = homes.iter().find(|(own, _)| *own == id);
            home.expect("a home").1.to_string()
        })
        .collect();
    all.sort_unstable();
    (is_one, all)
}

/// A const is found as a function is: that of the type first, then those of traits, with the default of the trait.
#[test]
fn consts_of_a_type() {
    let lib = "pub struct Lamp; pub struct Dark; pub struct Gen<T>(T); pub trait Tr { const A: u8 = 1; const B: u8 = 2; }
impl Tr for Lamp { const A: u8 = 3; const B: u8 = 4; } impl Lamp { pub const B: u8 = 5; } impl Tr for Dark { const B: u8 = 6; }
impl Gen<u8> { pub const C: u8 = 7; } impl Gen<u16> { pub const C: u8 = 8; }";
    let one = |asked: &str, name: &str| {
        let (is_one, mut all) = items(lib, asked, name);
        assert!(is_one, "{asked}::{name}: {all:?}");
        all.remove(0)
    };
    assert_eq!(one("Lamp", "A"), "const A: u8 = 3;");
    assert_eq!(one("Lamp", "B"), "pub const B: u8 = 5;");
    assert_eq!(one("Dark", "A"), "const A: u8 = 1;");
    assert_eq!(one("Dark", "B"), "const B: u8 = 6;");
    assert_eq!(one("Gen<u16>", "C"), "pub const C: u8 = 8;");
    let (is_one, all) = items(lib, "Gen<_>", "C");
    assert_eq!(
        (is_one, &all[..]),
        (
            false,
            &["pub const C: u8 = 7;", "pub const C: u8 = 8;"].map(String::from)[..]
        )
    );
}

/// `Gen::new()` for a `Gen<T>`: nobody wrote what `T` is, also not in what the function is asked for.
#[test]
fn arguments_that_nobody_wrote() {
    let lib = "pub struct Gen<T>(T); pub struct Two<T, U>(T, U); pub trait Tr { fn of() -> u8; } impl<T> Gen<T> { pub fn new() {} }
impl Gen<u8> { pub fn only() {} } impl Tr for Two<u8, u16> { fn of() -> u8 { 1 } } impl Tr for Two<u8, u8> { fn of() -> u8 { 2 } }";
    let text = |all: &[&str]| all.iter().map(|text| text.to_string()).collect::<Vec<_>>();
    assert_eq!(
        items(lib, "Gen<_>", "new"),
        (true, text(&["pub fn new() {}"]))
    );
    assert_eq!(
        items(lib, "Gen<_>", "only"),
        (true, text(&["pub fn only() {}"]))
    );
    assert_eq!(
        items(lib, "Two<_, u16>", "of"),
        (true, text(&["fn of() -> u8 { 1 }"]))
    );
}

/// `http` is another package. A name that is used as a type is not that of a trait, which could have the method.

#[test]
fn names_of_other_packages() {
    let answer = |uses: &str| {
        let lib = "pub struct Lamp; pub trait Tr { fn a(&self); } impl Tr for Lamp { fn a(&self) {} } use http::Method;";
        lookup(&format!("{lib} {uses}"), "Lamp", "a").1
    };
    let Answer::AtLeast(some) = answer("") else {
        panic!("`Method` can be a trait");
    };
    assert_eq!((some.found.methods.len(), some.gaps().len()), (1, 1));
    assert!(one(&answer("pub fn f(x: Method) {}")).is_some());
    assert!(is_open(&answer("pub fn f<T: Method>(x: T) {}")));
}

/// A method that `std` gives to `Vec` with `&self` comes before one of our trait for `&Vec<_>` too.
#[test]
fn own_methods_of_std() {
    let lib = "pub trait Tr { fn len(&self) -> Out1; fn b(&self) -> Out2; } impl<T: ?Sized> Tr for T { fn len(&self) -> Out1 { Out1 } fn b(&self) -> Out2 { Out2 } }";
    check(
        &format!("{OUTPUTS}{lib}"),
        &[
            "&'static Vec<u8>.len = ? Out1/usize",
            "&'static mut Vec<u8>.len = ? Out1",
            "&'static [u8].len = ? Out1/usize",
            "Box<u8>.len = Out1",
            "&'static Box<u8>.len = Out1",
        ],
    );
}

/// Our impls of traits of `std` run too, and what `std` has first is not ours.
#[test]
fn traits_of_std() {
    let lib = "#[derive(Clone)] pub struct Lamp; pub struct Many(Vec<Lamp>); pub struct Bulb;
impl Iterator for Many { type Item = Lamp; fn next(&mut self) -> Option<Lamp> { self.0.pop() } }
impl Lamp { pub fn count(&self) -> Out1 { Out1 } pub fn len(&self) -> Out1 { Out1 } pub fn into(&self) -> Out1 { Out1 } }
impl Many { pub fn count(&self) -> Out2 { Out2 } }
impl From<Bulb> for Lamp { fn from(_: Bulb) -> Lamp { Lamp } }";
    check(
        &format!("{OUTPUTS}{lib}"),
        &[
            "Lamp.clone = Lamp",
            "&'static Lamp.clone = Lamp",
            "Lamp.count = Out1",
            "Many.count = outside",
            "&'static Many.count = Out2",
            "Vec<Lamp>.len = outside",
            "Lamp.len = Out1",
        ],
    );
}

/// What only the rest of the call decides is no reason to doubt: `into()` is that of `Into`, whatever it gives. And a type
/// of `std` that is imported is no trait.
#[test]
fn what_rustc_leaves_open() {
    let lib = "use std::backtrace::Backtrace; use std::any::Any; pub struct Lamp;
pub trait Tr<T> { fn a(&self) -> Out1; } impl Tr<u8> for Lamp { fn a(&self) -> Out1 { Out1 } } impl Tr<u16> for Lamp { fn a(&self) -> Out1 { Out1 } }
pub trait Is { fn is(&self) -> Out2; fn b(&self) -> Out2; } impl<T: ?Sized> Is for T { fn is(&self) -> Out2 { Out2 } fn b(&self) -> Out2 { Out2 } }
impl Lamp { pub fn into(&self) -> Out3 { Out3 } }";
    check(
        &format!("{OUTPUTS}{lib}"),
        &[
            "Lamp.b = Out2",
            "&'static Lamp.into = Out3",
            "&'static dyn Any.b = Out2",
        ],
    );
    // `dyn Any` has a method `is`, with a parameter.
    let (graph, trees) = parse(&format!(
        "{OUTPUTS}{lib} pub struct Q(&'static dyn Any); pub struct R(Lamp);"
    ));
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let answer = |of: &str, name: &str| {
        let mut asks = graph.defined_types().iter().filter_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == of => Some(node),
            _ => None,
        });
        let node = asks.next().expect("the question");
        let site = impls.site(CodeOwner::Item(node.id.into())).expect("a site");
        let ty = impls
            .type_at(&site, node.fields[0].type_id)
            .expect("a type");
        impls.method(&site, &ty, name, &[]).expect("an answer")
    };
    assert!(is_open(&answer("Q", "is")));

    // `Into::into` takes `self`, so it is before `&self`. rustc asks for the type that it gives, and takes no other method.
    assert_eq!(outside_names(&answer("R", "into")), "of std::convert::Into");
    // Two impls fit, so which one runs is open, but not which method it is.
    let found = answer("R", "a");
    let method = one(&found).expect("one method");
    assert!(matches!(method.runs, Runs::Open(_)));
}

/// Parameters of the impl and the method are put into what a call gives.
#[test]
fn what_a_call_gives() {
    let lib = "pub struct Gen<T>(T); pub struct Lamp; pub trait Shape { type Unit; fn unit(&self) -> Self::Unit; }
impl<T> Gen<T> { pub fn inner(&self) -> &'static T { todo!() } pub fn other<U>(&self) -> Gen<U> { todo!() } pub fn own(self) -> Self { self } }
impl<T: Shape> Shape for Gen<T> { type Unit = Gen<T::Unit>; fn unit(&self) -> Self::Unit { todo!() } }
impl Shape for Lamp { type Unit = u8; fn unit(&self) -> u8 { 1 } }";
    check(
        &format!("{OUTPUTS}{lib}"),
        &[
            "Gen<Lamp>.inner = &'static Lamp",
            "Gen<Gen<Lamp>>.unit = Gen<Gen<u8>>",
            "&'static Gen<u8>.inner = &'static u8",
            "Gen<u8>.own = Gen<u8>",
        ],
    );
}

#[test]
fn fields() {
    let lib = "pub struct Lamp { pub glow: u8 } pub struct Gen<T> { pub inner: T, pub pair: (T, u16) } pub fn ask() {}
pub struct Q1(Gen<Lamp>); pub struct Q2(&'static Box<Lamp>); mod m { pub struct Hidden { inner: u8 } } pub struct Q3(m::Hidden);";
    let (graph, trees) = parse(lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let site = impls
        .site(CodeOwner::Function(graph.functions()[0].id))
        .expect("a site");
    let field = |of: &str, name: &str| {
        let mut asks = graph.defined_types().iter().filter_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == of => Some(node),
            _ => None,
        });
        let id = asks.next().expect("the question").fields[0].type_id;
        let ty = impls.type_at(&site, id).expect("a type");
        match impls.field(&site, &ty, name).expect("an answer") {
            FieldLookup::One { ty, by } => format!("{} {}", shown(&graph, &ty), by.len()),
            FieldLookup::Unknown(because) => format!("{because:?}"),
        }
    };
    assert_eq!(field("Q1", "inner"), "Lamp 0");

    assert_eq!(field("Q2", "glow"), "u8 2");
    assert_eq!(field("Q3", "inner"), "[NothingFits]");
    assert_eq!(field("Q1", "missing"), "[NothingFits]");
}

/// What can run in `fn ask`, where the type of `x` is known only by a bound, or is `dyn`. Each method is named by the header
/// of its impl or trait.
#[test]
fn what_can_run() {
    let lib = "pub struct Lamp; pub struct Bulb; impl Bulb { pub fn glow(&self) {} }
pub trait Shape { fn a(&self); fn b(&self) {} } impl Shape for Lamp { fn a(&self) {} } impl Shape for Bulb { fn a(&self) {} fn b(&self) {} }
trait Near { fn c(&self); } impl Near for Lamp { fn c(&self) {} } pub trait Made { fn d(&self) {} } impl Made for Lamp { http::items!(); }
impl Clone for Lamp { fn clone(&self) -> Lamp { Lamp } } impl std::fmt::Write for Lamp { fn write_str(&mut self, _: &str) -> std::fmt::Result { Ok(()) } }
impl http::Shine for Lamp { fn shine(&self) {} }";
    let asks = [
        (
            "T: Shape",
            "T",
            "a",
            "impl Shape for Lamp, impl Shape for Bulb, above",
        ),
        (
            "T: Shape",
            "T",
            "b",
            "pub trait Shape, impl Shape for Bulb, above",
        ),
        (
            "T",
            "&dyn Shape",
            "a",
            "impl Shape for Lamp, impl Shape for Bulb, above",
        ),
        ("T: Near", "T", "c", "impl Near for Lamp"),
        (
            "T: Clone",
            "T",
            "clone",
            "impl Clone for Lamp, outside, above",
        ),
        (
            "T",
            "&mut dyn std::fmt::Write",
            "write_str",
            "impl std::fmt::Write for Lamp, outside, above",
        ),
        // Nothing of the package has these.
        ("T: Iterator", "T", "map", "outside, above"),
        // An `async` block has no impl, and its code can be ours.
        (
            "T",
            "std::pin::Pin<&mut dyn Future<Output = u8>>",
            "poll",
            "outside, without an impl, above",
        ),
        (
            "T: Future<Output = u8>",
            "std::pin::Pin<&mut T>",
            "poll",
            "outside, without an impl, above",
        ),
        ("T", "Vec<Lamp>", "len", "not ours"),
        (
            "T: http::Shine",
            "T",
            "shine",
            "impl http::Shine for Lamp, outside, above",
        ),
        ("T", "Lamp", "clone", "impl Clone for Lamp"),
        // `Bulb` has a `glow`, and `Shine` can have one too.
        ("T: http::Shine", "T", "glow", "not ours"),
    ];
    for has_macro in [false, true] {
        for (bound, ty, name, expected) in asks {
            // The call in `impl Made` can also make the `d` of `Lamp`.
            let lib = match has_macro {
                true => lib.to_string(),
                false => lib.replace("http::items!();", ""),
            };
            let lib = format!("{lib} fn ask<{bound}>(x: {ty}, y: T) {{}}");
            let expected = match (has_macro, expected) {
                (true, "not ours" | "impl Clone for Lamp") => continue,
                (true, expected) => format!("{expected}, macro call"),
                (false, expected) => expected.to_string(),
            };
            assert_eq!(can_run(&lib, name), expected, "{ty}.{name} with {bound}");
        }
    }
    let made = format!("{lib} fn ask(x: Lamp) {{}}");
    assert_eq!(can_run(&made, "d"), "pub trait Made, above, macro call");
    let made = made.replace("http::items!();", "");
    assert_eq!(can_run(&made, "d"), "pub trait Made");
    // An attribute that is not expanded can add to its impl.
    let made = made.replace("impl Made for", "#[http::more] impl Made for");
    assert_eq!(can_run(&made, "d"), "pub trait Made, above, macro call");
}

/// `a, b of C, D`: types and traits, and `?` with a reason if there can be more.
fn outside_names(found: &Meant) -> String {
    let (all, gaps) = match found {
        Answer::All(all) => (all, 0),
        Answer::AtLeast(some) => (&some.found, some.gaps().len()),
    };
    assert_eq!(all.methods, []);
    let of = all.outside.as_ref().expect("a method outside");

    let text = |paths: &[Vec<String>]| {
        let paths = paths.iter().map(|path| path.join("::"));
        paths.collect::<Vec<_>>().join(", ")
    };
    let mut all = text(&of.types);
    if !of.traits.is_empty() {
        all = format!("{all} of {}", text(&of.traits));
    }
    if of.is_any_impl {
        all += ", any impl";
    }
    if gaps > 0 {
        all += " ?";
    }

    all.trim().to_string()
}

/// A list of functions that code must not call names them by type or trait: `std::process::Command::spawn`.
#[test]
fn names_of_methods_outside() {
    let lib = "use std::process::Command as Run; pub type Mine = Run; pub struct Lamp; impl std::ops::Deref for Lamp { type Target = Run; fn deref(&self) -> &Run { todo!() } }";
    let names = |ty: &str, name: &str| outside_names(&lookup(lib, ty, name).1);
    assert_eq!(names("Run", "spawn"), "std::process::Command");
    assert_eq!(names("&'static mut Mine", "spawn"), "std::process::Command");
    assert_eq!(names("Lamp", "spawn"), "std::process::Command");
    assert_eq!(
        names("Box<Run>", "spawn"),
        "std::boxed::Box, std::process::Command"
    );
    assert_eq!(names("std::fs::File", "set_len"), "std::fs::File");
    assert_eq!(names("[u8; 3]", "sort"), "array, slice");
    assert_eq!(
        names("std::path::PathBuf", "exists"),
        "std::path::PathBuf, std::path::Path"
    );
    // The table does not have all methods of `str`, and these come first.
    assert_eq!(names("&'static str", "clone"), "str of std::clone::Clone");
    // Nobody here knows what `*` makes of it, or whether it is another name for `Command`.
    assert_eq!(names("http::Command", "spawn"), "http::Command ?");
    // In scope, and perhaps a trait
    let used = format!("use http::Spawn; {lib}");
    let found = lookup(&used, "Lamp", "spawn").1;
    assert_eq!(
        outside_names(&found),
        "std::process::Command of http::Spawn"
    );
    let of_trait = format!("{lib} pub fn ask<T: std::io::Write>(x: T) {{}}");
    let (graph, trees) = parse(&of_trait);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = &graph.functions()[0];
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
    let ty = impls
        .type_at(&site, ask.parameters[0].type_id)
        .expect("a type");
    let found = impls
        .method(&site, &ty, "write_all", &[])
        .expect("an answer");
    // Any impl of `Write` can be meant, also one of whoever calls.
    let method = one(&found).expect("one method");
    let path = ["std", "io", "Write", "write_all"].map(String::from);
    assert_eq!(method.declared, Declared::Outside(path.to_vec()));
    assert!(matches!(method.runs, Runs::Open(_)));
}

/// `<T as http::Shine>::shine` can be that of `Lamp`, and `<Bulb as http::Shine>::shine` is not in the package.
#[test]
fn paths_with_foreign_traits() {
    let lib = "pub struct Lamp; pub struct Bulb; impl http::Shine for Lamp { fn shine() {} }
pub fn ask<T: http::Shine>(x: T, y: Bulb, z: Lamp) {} pub struct Has<T: http::Shine>(T);";
    let (graph, trees) = parse(lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = &graph.functions()[0];
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
    let has = graph.defined_types().iter().find_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == "Has" => Some(node.id),
        _ => None,
    });
    let of_trait = impls.bounds_in(has.expect("`Has`").into()).expect("bounds");
    let of_trait = of_trait.iter().find_map(|goal| match goal {
        Goal::Has(_, of) if matches!(of.key, TraitKey::Outside { .. }) => Some(of),
        _ => None,
    });
    let answer = |at: usize| {
        let ty = impls.type_at(&site, ask.parameters[at].type_id);
        let found = impls.item(&site, &ty.expect("a type"), of_trait, "shine", &[]);
        found.expect("an answer")
    };
    assert!(is_open(&answer(0)));
    assert_eq!(outside_names(&answer(1)), "of http::Shine");
    let found = answer(2);
    let method = one(&found).expect("one method");
    assert!(matches!(method.runs, Runs::One(_)));
}

fn can_run(lib: &str, name: &str) -> String {
    let (graph, trees) = parse(lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = ask.expect("`fn ask`");
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
    let ty = impls.type_at(&site, ask.parameters[0].type_id);
    let ty = ty.expect("a type");
    let found = impls.method(&site, &ty, name, &[]).expect("an answer");
    let all = match &found {
        Answer::All(all) => all,
        Answer::AtLeast(some) => &some.found,
    };
    let Some(method) = all.methods.first() else {
        assert!(all.outside.is_some(), "{name} is a method: {found:?}");
        return "not ours".to_string();
    };
    let (methods, gaps) = match impls.reach(method) {
        Answer::All(methods) => (methods, Vec::new()),
        Answer::AtLeast(some) => (some.found.clone(), some.gaps().to_vec()),
    };

    let header = |span: ItemSpan| {
        let ItemSpan::Written { place, .. } = span else {
            panic!("no macros here");
        };
        let text = lib[place.range()].split(" {").next().expect("text");
        text.to_string()
    };
    let of_traits = graph.traits().iter().map(|node| (node.span, &node.methods));
    let of_impls = graph.impls().iter().map(|node| (node.span, &node.methods));
    let homes: Vec<_> = of_traits.chain(of_impls).collect();
    let mut all: Vec<String> = methods
        .iter()
        .map(|id| {
            let mut homes = homes.iter();
            let is_it = |own: &MethodNode| AssocId::Method(own.id) == *id;
            let home = homes.find(|(_, methods)| methods.iter().any(is_it));

            header(home.expect("a home").0)
        })
        .collect();
    let mut doubts = Vec::new();
    for gap in gaps {
        match gap {
            Unlisted::Outside => all.push("outside".to_string()),
            Unlisted::WithoutImpl => all.push("without an impl".to_string()),
            Unlisted::Above => all.push("above".to_string()),
            Unlisted::Doubt(doubt) => doubts.push(impls.reason(&doubt)),
        }
    }
    all.extend(doubts);
    all.join(", ")
}

/// A call of what a value holds runs an impl of ours if there is one, and otherwise the code of a closure, a function or an
/// `async` block, which have no impl. So the list is never complete, also not in a package that nobody uses.
#[test]
fn closures_and_async_blocks_have_no_impl() {
    let lib = "pub fn ask(x: impl Fn(u8), y: &dyn FnMut(u8), z: Box<dyn Future<Output = u8>>, w: impl Shape) {}
trait Shape {} pub fn give() { ask(|_| (), &mut |_| (), Box::new(async { 1 }), 1u8) }
struct Lamp; impl Future for Lamp { type Output = u8; fn poll(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<u8> { todo!() } }";
    let (graph, trees) = parse(lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = ask.expect("`fn ask`");
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
    let reach = |at: usize, name: &str| {
        let ty = impls.type_at(&site, ask.parameters[at].type_id);
        let ty = match ty.expect("a type") {
            Ty::Reference(_, inner) => *inner,
            Ty::Item(_, args) => match &args[0] {
                Arg::Type(ty) => ty.clone(),
                Arg::Const(_) | Arg::Open(_) => panic!("a type"),
            },
            ty => ty,
        };
        let (Ty::Opaque(_, goals) | Ty::Object(goals)) = &ty else {
            panic!("{ty:?} has no bounds");
        };
        let key = goals.iter().find_map(|goal| match goal {
            Goal::Has(_, of) => Some(of.key.clone()),
            _ => None,
        });

        let method = Method {
            declared: Declared::Outside(vec![name.to_string()]),
            of_std: None,
            runs: Runs::Open(key.expect("a trait")),
            by: Vec::new(),
            on: Ty::Open(None),
            of_trait: None,
            output: Ty::Open(None),
        };
        impls.reach(&method)
    };
    for (at, name, count) in [(0, "call", 0), (1, "call_mut", 0), (2, "poll", 1)] {
        let Answer::AtLeast(some) = reach(at, name) else {
            panic!("{name} is complete");
        };
        assert_eq!(some.found.len(), count, "{name}");
        assert!(some.gaps().contains(&Unlisted::WithoutImpl), "{name}");
    }
    // For a trait of ours without an impl there is no value, so nothing runs.
    assert_eq!(reach(3, "a"), Answer::All(Vec::new()));
}

/// As rustc looks for a method, one in no trait does not count if a part of what it gives has no value here.
#[test]
fn a_method_without_an_output_in_generic_code() {
    let lib = "pub struct Lamp<I>(I); pub struct Desk; pub trait Below { fn name(&self) -> u16; } impl<I> Below for Lamp<I> { fn name(&self) -> u16 { 0 } }
impl<I: Iterator> Iterator for Lamp<I> where I::Item: Clone { type Item = u8; fn next(&mut self) -> Option<u8> { None } }
impl<I: Iterator> Lamp<I> { fn name(&self) -> <Self as Iterator>::Item where I::Item: Clone { todo!() } fn other(&self) -> <Self as Iterator>::Item where I::Item: Clone { todo!() } }";
    check(
        &format!("{lib}\nfn ask() {{}}"),
        &[
            "Lamp<std::vec::IntoIter<u8>>.name = u8",
            "Lamp<std::vec::IntoIter<Desk>>.name = u16",
            "Lamp<std::vec::IntoIter<Desk>>.other = none",
        ],
    );
}

#[test]
fn a_method_of_a_hidden_type() {
    // Of these traits only `Clone` is in scope.
    let (graph, trees) = parse(
        "use std::fmt; mod inner { pub trait Shape { fn area(&self) -> u8; } }
pub fn ask(x: impl fmt::Debug, y: impl fmt::Display + Clone, z: impl inner::Shape) { x.fmt(todo!()); y.fmt(todo!()); y.clone(); z.area(); }",
    );
    let mut impls = impls_of_trees(&graph, &trees).expect("impls");
    let impls = impls.remove(0);
    let ask = graph.functions().iter().find(|node| node.name == "ask");
    let ask = ask.expect("`fn ask`");
    let site = impls.site(CodeOwner::Function(ask.id)).expect("a site");
    for (at, name) in [(0, "fmt"), (1, "fmt"), (1, "clone"), (2, "area")] {
        let ty = impls.type_at(&site, ask.parameters[at].type_id);
        let ty = ty.expect("a type");
        let found = impls.method(&site, &ty, name, &[]);
        match found.expect("an answer") {
            Answer::All(found) => assert!(found.one().is_some(), "{name}: {found:?}"),
            open => panic!("{name} of {ty:?}: {open:?}"),
        }
    }
}

/// Each `x.area()` is asked of ploke in the site of its function. rustc judges: it refuses the functions in `refused`, since
/// the trait is not in scope there.
#[test]
fn a_trait_has_to_be_in_scope() {
    let lib = "pub mod inner {
    pub trait Shape { fn area(&self) -> u8 { 0 } }
    pub trait Lamp { type Out: Shape; }
    pub trait Two: Shape { fn two(&self) {} }
    impl Shape for super::Low {} impl Two for super::Low {}
    pub fn make() -> impl Shape { super::Low }
}
pub struct Dim; pub struct Low;
pub fn param<T: inner::Shape>(x: T) { x.area(); }
pub fn part<T: inner::Lamp>(x: T::Out) { x.area(); }
pub fn argument(x: impl inner::Shape) { x.area(); }
pub fn behind<T: inner::Lamp>(x: &T::Out) { x.area(); }
pub fn list<T>(x: Vec<T>) where Vec<T>: inner::Shape { x.area(); }
pub fn object(x: &dyn inner::Shape) { x.area(); }
pub fn over<T: Iterator>(x: T::Item) where T::Item: inner::Two { x.area(); }
pub fn equal<T: Iterator<Item = U>, U: inner::Shape>(x: T::Item) { x.area(); }
impl inner::Shape for Dim { fn area(&self) -> u8 { let x = Low; x.area() } }
impl inner::Two for Dim { fn two(&self) { let x = Low; x.area(); } }
impl std::fmt::Display for Low { #[allow(unconditional_recursion)] fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { let x = Low; x.fmt(f) } }
impl Low { pub fn own(&self) { let x = Low; x.area(); } }";
    let refused = ["part", "behind", "list", "over", "two", "own"];

    let (graph, trees) = parse(lib);
    let mut impls = impls_of_trees(&graph, &trees).expect("impls");
    let impls = impls.remove(0);
    let mut wrong = Vec::new();
    let mut check = |name: &str, site, ty: Ty, method: &str| {
        let found = impls.method(&site, &ty, method, &[]).expect("an answer");
        let is_there = match &found {
            // The list of `std` does not have all methods of `Vec`, so it can be one of these.
            Answer::All(all) if name == "list" => all.one().is_some(),
            Answer::All(all) => all.one().is_some() || all.outside.is_some(),
            Answer::AtLeast(some) => {
                assert_eq!(some.gaps(), [Doubt::NothingFits], "{name}: {found:?}");
                false
            }
        };
        if is_there == refused.contains(&name) {
            wrong.push(format!("{name}: {found:?}"));
        }
    };
    for node in graph.functions() {
        if node.name == "make" {
            continue;
        }
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = impls.type_at(&site, node.parameters[0].type_id);
        check(&node.name, site, ty.expect("a type"), "area");
    }
    let methods = || graph.impls().iter().flat_map(|node| &node.methods);
    let own = methods().find(|node| node.name == "own").expect("`own`");
    let own = impls.site(CodeOwner::Method(own.id)).expect("a site");
    let low = impls.self_type(&own).expect("`Low`");
    for node in methods() {
        let site = impls.site(CodeOwner::Method(node.id)).expect("a site");
        let method = if node.name == "fmt" { "fmt" } else { "area" };
        check(&node.name, site, low.clone(), method);
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, lib).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .arg("--out-dir")
        .args([dir.path(), &file])
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    for (at, line) in lib.lines().enumerate() {
        let Some(name) = line.split("fn ").nth(1).filter(|_| !line.starts_with(' ')) else {
            continue;
        };
        let name = name.split(['<', '(']).next().expect("a name");
        let is_refused = errors.contains(&format!("lib.rs:{}:", at + 1));
        assert_eq!(is_refused, refused.contains(&name), "{line}\n{errors}");
    }
}

/// `http::Shine` can have `Deref` above it. A method of ours is behind that only if a trait of ours has it, or if the bound
/// names a type of ours.
#[test]
fn a_trait_outside_can_lead_to_another_type() {
    let lib = "pub struct Bulb; impl Bulb { pub fn glow(&self) {} } pub trait Near { fn near(&self); } impl Near for str { fn near(&self) {} }";
    for (bound, name, is_open) in [
        ("T: http::Shine", "glow", false),
        ("T: http::Shine<Bulb>", "glow", true),
        ("T: http::Shine<Out = Bulb>", "glow", true),
        ("T: http::Shine", "near", true),
    ] {
        let lib = format!("{lib} fn ask<{bound}>(x: T) {{}}");
        let (graph, trees) = parse(&lib);
        let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
        let node = graph.functions().iter().find(|node| node.name == "ask");
        let node = node.expect("the question");
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = impls.type_at(&site, node.parameters[0].type_id);
        let found = impls.method(&site, &ty.expect("a type"), name, &[]);
        // Which type outside it is stays open: `Shine` says it.
        let found = found.expect("an answer");
        let (is_outside, has_gap) = match &found {
            Answer::All(all) => (all.outside.is_some(), !all.undecided.is_empty()),
            Answer::AtLeast(some) => (some.found.outside.is_some(), true),
        };
        match is_open {
            true => assert!(has_gap, "{bound} {name}: {found:?}"),
            false => assert!(is_outside, "{bound} {name}: {found:?}"),
        }
    }
}

/// `http::Shine` can use each type that a bound names, whatever trait that bound is of. rustc judges: with this `http`, each of
/// these calls is that of our own `glow`.
#[test]
fn a_trait_outside_can_use_the_types_of_other_bounds() {
    let lib = "pub struct Own; pub struct Bulb; impl Bulb { pub fn glow(&self) -> Own { Own } }
pub trait Near {} impl dyn Near { pub fn glow(&self) -> Own { Own } } pub trait Low: Iterator<Item = Bulb> {}";
    let to_item =
        "pub trait Shine: Iterator + std::ops::Deref<Target = <Self as Iterator>::Item> {}";
    let of_error = "pub trait Service: Iterator { type Error: std::ops::Deref<Target = <Self as Iterator>::Item>; }";
    let to_other = "pub trait Shine<F: Iterator>: std::ops::Deref<Target = F::Item> {}";
    for (http, bounds, is_open) in [
        (to_item, "T: http::Shine + Iterator<Item = Bulb>", true),
        (to_item, "T: http::Shine + Low", true),
        (
            to_item,
            "T: http::Shine + Iterator<Item = Box<dyn Near>>",
            true,
        ),
        (
            to_other,
            "T: http::Shine<F>, F: Iterator<Item = Bulb>",
            true,
        ),
        (to_other, "T: http::Shine<F>, F: Low", true),
        (to_item, "T: http::Shine + Iterator<Item = u8>", false),
        (to_other, "T: http::Shine<F>, F: Iterator<Item = u8>", false),
        (to_item, "T: http::Shine, F: Iterator<Item = Bulb>", false),
        (of_error, "T: http::Service + Iterator<Item = Bulb>", true),
        (of_error, "T: http::Service + Low", true),
        (
            of_error,
            "T: http::Service + Iterator<Item = Box<dyn Near>>",
            true,
        ),
        (
            of_error,
            "T: http::Service + Iterator<Item = F>, F: std::ops::Deref<Target = Bulb>",
            true,
        ),
        (of_error, "T: http::Service + Iterator<Item = u8>", false),
        (
            of_error,
            "T: http::Service + Iterator<Item = u8>, F: Iterator<Item = Bulb>",
            false,
        ),
    ] {
        let params = match bounds.contains(", F") {
            true => "T, F",
            false => "T",
        };
        let ty = match bounds.contains("Service") {
            true => "<T as http::Service>::Error",
            false => "T",
        };
        let own = format!(
            "{lib}\npub fn ask<{params}>(x: {ty}) where {bounds} {{ let own: Own = x.glow(); }}"
        );
        let judged = format!("#![allow(warnings)]\npub mod http {{ {http} }}\n{own}");
        let dir = tempfile::tempdir().expect("temporary folder");
        let file = dir.path().join("lib.rs");
        std::fs::write(&file, judged).expect("source");
        let output = Command::new("rustc")
            .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
            .arg("--out-dir")
            .args([dir.path(), &file])
            .output()
            .expect("rustc runs");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), is_open, "{bounds}: {errors}");

        let (graph, trees) = parse(&own);
        let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
        let node = graph.functions().iter().find(|node| node.name == "ask");
        let node = node.expect("the question");
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = impls.type_at(&site, node.parameters[0].type_id);
        let found = impls.method(&site, &ty.expect("a type"), "glow", &[]);
        let found = found.expect("an answer");
        // Nobody knows what `http` asks for, so it is as open where rustc finds nothing.
        let Answer::AtLeast(some) = &found else {
            panic!("{bounds}: {found:?}");
        };
        assert!(some.found.methods.is_empty(), "{bounds}: {found:?}");
        assert!(some.found.outside.is_some(), "{bounds}: {found:?}");
    }
}

/// Asks what the call in each `pub fn name(x: ..) { x.method(..); }` of `lib` means. rustc judges: it refuses the functions in
/// `refused` and no other. ploke must not be sure of a method in one of these. Returns those where it is not sure of any.
fn calls_judged(lib: &str, refused: &[&str]) -> Vec<String> {
    let (graph, trees) = parse(lib);
    let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
    let functions = lib.lines().enumerate().filter_map(|(at, line)| {
        let name = line.strip_prefix("pub fn ")?.split(['<', '(']).next()?;
        let method = line.rsplit_once(" x.")?.1.split('(').next()?;
        Some((at, name, method))
    });
    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, lib).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .arg("--out-dir")
        .args([dir.path(), &file])
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    let mut open = Vec::new();
    for (at, name, method) in functions {
        let is_refused = errors.contains(&format!("lib.rs:{}:", at + 1));
        assert_eq!(is_refused, refused.contains(&name), "{name}: {errors}");
        let node = graph.functions().iter().find(|node| node.name == name);
        let node = node.expect("the function");
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = impls.type_at(&site, node.parameters[0].type_id);
        let found = impls.method(&site, &ty.expect("a type"), method, &[]);
        match found.expect("an answer") {
            Answer::All(all) if all.one().is_some() => assert!(!is_refused, "{name}: {all:?}"),
            Answer::AtLeast(some) if some.gaps() == [Doubt::NothingFits] => {
                assert!(is_refused, "{name}: nothing fits")
            }
            _ => open.push(name.to_string()),
        }
    }
    open
}

/// `Cut<_>` leaves open which of the bounds counts, so none of them says that the method is not there.
#[test]
fn conditions_about_what_one_of_several_bounds_gives() {
    let lib = "pub trait Give<A> { type Out; } pub trait Trim {} impl Trim for String {}
pub trait Low: Give<u8, Out = u8> {} pub trait Both: Give<u8, Out = u8> + Give<u16, Out = String> {}
pub trait Holder { type In: Give<u8, Out = u8> + Give<u16>; }
pub trait Named<A>: Give<A, Out = String> {}
pub trait Cut<R> { fn cut(&self, by: R) {} } impl<A: Give<B>, B> Cut<B> for A where <A as Give<B>>::Out: Trim {}
pub trait Tie<R> { fn tie(&self, by: R) {} } impl<A: Give<B, Out = String>, B> Tie<B> for A {}
pub fn two<T: Give<u8, Out = u8> + Give<u16, Out = String>>(x: T) { x.cut(1u16); }
pub fn turned<T: Give<u16, Out = String> + Give<u8, Out = u8>>(x: T) { x.cut(1u16); }
pub fn above<T: Both>(x: T) { x.cut(1u16); }
pub fn beside(x: impl Low + Give<u16, Out = String>) { x.cut(1u16); }
pub fn two_tie<T: Give<u8, Out = u8> + Give<u16, Out = String>>(x: T) { x.tie(1u16); }
pub fn above_tie<T: Both>(x: T) { x.tie(1u16); }
pub fn silent<T: Give<u8, Out = u8> + Give<u16>>(x: T) where <T as Give<u16>>::Out: Trim { x.cut(1u16); }
pub fn silent_tie<T: Give<u8, Out = u8> + Give<u16>>(x: T) where T: Named<u16> { x.tie(1u16); }
pub fn inner<H: Holder>(x: H::In) where <H::In as Give<u16>>::Out: Trim { x.cut(1u16); }
pub fn one<T: Give<u8, Out = u8>>(x: T) { x.cut(1u8); }
pub fn twice<T: Give<u8, Out = u8> + Low>(x: T) { x.cut(1u8); }
pub fn one_tie<T: Give<u8, Out = u8>>(x: T) { x.tie(1u8); }";
    let refused = ["one", "twice", "one_tie"];
    assert_eq!(calls_judged(lib, &refused), Vec::<String>::new());
}

/// `typenum` has its traits in this way.
#[test]
fn conditions_about_what_a_bound_gives() {
    let lib = "pub struct Less; pub struct Same;
pub trait Cmp<R> { type Out; } pub trait Own<R, C> {} pub trait Trim {} impl Trim for Less {}
impl<A, B> Own<B, Less> for A {} impl<A, B> Own<B, Same> for A {}
pub trait Equal<R> { fn equal(&self) {} } impl<A: Cmp<B> + Own<B, <A as Cmp<B>>::Out>, B> Equal<B> for A {}
pub trait Cut<R> { fn cut(&self) {} } impl<A: Cmp<B>, B> Cut<B> for A where <A as Cmp<B>>::Out: Trim {}
pub fn param<A: Cmp<B>, B>(x: A) { x.equal(); }
pub fn hidden<B>(x: impl Cmp<B>) { x.equal(); }
pub fn beside<A: Cmp<B>, B>(x: impl Cmp<B>, y: A) { x.equal(); }
pub fn given<B>(x: impl Cmp<B, Out = Less>) { x.equal(); }
pub fn param_cut<A: Cmp<B>, B>(x: A) { x.cut(); }
pub fn hidden_cut<B>(x: impl Cmp<B>) { x.cut(); }
pub fn beside_cut<A: Cmp<B>, B>(x: impl Cmp<B>, y: A) { x.cut(); }
pub fn given_cut<B>(x: impl Cmp<B, Out = Less>) { x.cut(); }";
    let refused = [
        "param",
        "hidden",
        "beside",
        "param_cut",
        "hidden_cut",
        "beside_cut",
    ];
    assert_eq!(calls_judged(lib, &refused), Vec::<String>::new());
}

/// Whether `T: http::Layer` holds, only `http` says. If not, `T::Unit` is no type, and rustc does not take `made`.
#[test]
fn an_output_that_only_another_package_knows() {
    let lib = "pub struct Lamp<T>(T); impl<T> Lamp<T> { pub fn made<S>(&self, x: S) -> T::Unit where T: http::Layer<S> { todo!() } pub fn all<S>(&self, x: S) where T: http::Layer<S> {} }";
    for (bound, name, is_sure) in [
        ("", "made", false),
        ("", "all", true),
        (": http::Layer<u8>", "made", true),
    ] {
        let lib = format!("{lib} fn ask<T{bound}>(x: Lamp<T>) {{}}");
        let (graph, trees) = parse(&lib);
        let impls = impls_of_trees(&graph, &trees).expect("impls").remove(0);
        let node = graph.functions().iter().find(|node| node.name == "ask");
        let node = node.expect("the question");
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = impls.type_at(&site, node.parameters[0].type_id);
        let found = impls.method(&site, &ty.expect("a type"), name, &[]);
        match found.expect("an answer") {
            Answer::All(all) => assert!(is_sure && all.one().is_some(), "{name}: {all:?}"),
            Answer::AtLeast(some) => {
                assert!(!is_sure, "{bound} {name}: {some:?}");
                let is_layer = |gap: &Doubt| format!("{gap:?}").contains("Layer");
                assert!(some.gaps().iter().any(is_layer), "{:?}", some.gaps());
            }
        }
    }
}

/// Types have no lifetimes here, so whether something holds for every lifetime is seen only from how they are written.
#[test]
fn bounds_for_every_lifetime() {
    let lib = "
pub struct Buf<'a>(&'a u8);
pub type Stream<'a> = &'a Buf<'a>;
pub trait Parser { fn parse(&self) {} }
impl<F, T> Parser for F where F: Fn(Stream) -> Option<T> {}
pub trait Plain { fn plain(&self) {} }
impl<A> Plain for fn(A) {}
pub trait PlainBack { fn back(&self) {} }
impl<A> PlainBack for fn() -> A {}
pub trait Own { fn own(&self) {} }
impl Own for fn(&u8) {}
pub trait Two { fn two(&self) {} }
impl<F: Fn(&u8, &u8)> Two for F {}
pub trait Fixed<'x> { fn fixed(&self) {} }
pub trait All { fn all(&self) {} }
impl<T: for<'x> Fixed<'x>> All for T {}
pub trait OfRef { fn of_ref(&self) {} }
impl<T> OfRef for T where for<'x> &'x T: Small {}
pub trait Small {}
pub struct St; impl Small for &'static St {} impl Fixed<'static> for St {}
pub struct Ge; impl<'a> Small for &'a Ge {} impl<'a> Fixed<'a> for Ge {}
pub struct Re<'a>(&'a u8); impl<'a> Fixed<'a> for Re<'a> {}
pub struct Lo<'a>(&'a u8); impl<'a, 'b: 'a> Fixed<'b> for Lo<'a> {}
pub fn p1<'a>(x: fn(Stream<'a>) -> Option<u8>) { x.parse(); }
pub fn p2(x: fn(Stream) -> Option<u8>) { x.parse(); }
pub fn p3(x: for<'a> fn(Stream<'a>) -> Option<u8>) { x.parse(); }
pub fn p4(x: for<'a, 'b> fn(&'a Buf<'b>) -> Option<u8>) { x.parse(); }
pub fn p5(x: fn(&'static Buf<'static>) -> Option<u8>) { x.parse(); }
pub fn p6<'a>(x: for<'b> fn(&'b Buf<'a>) -> Option<u8>) { x.parse(); }
pub fn q1(x: fn(&u8)) { x.plain(); }
pub fn q2(x: fn(&'static u8)) { x.plain(); }
pub fn q3<'a>(x: fn(&'a u8)) { x.plain(); }
pub fn q4(x: fn() -> &'static u8) { x.back(); }
pub fn o1(x: fn(&u8)) { x.own(); }
pub fn o2<'a>(x: fn(&'a u8)) { x.own(); }
pub fn o3(x: fn(&'static u8)) { x.own(); }
pub fn t1(x: fn(&u8, &u8)) { x.two(); }
pub fn t2(x: for<'a> fn(&'a u8, &'a u8)) { x.two(); }
pub fn f1(x: St) { x.all(); }
pub fn f2(x: Ge) { x.all(); }
pub fn f3(x: Re) { x.all(); }
pub fn f5<'a, T: Fixed<'a>>(x: T) { x.all(); }
pub fn f6<T: for<'a> Fixed<'a>>(x: T) { x.all(); }
pub fn r1(x: St) { x.of_ref(); }
pub fn r2(x: Ge) { x.of_ref(); }
pub fn r3<'a, T>(x: T) where &'a T: Small { x.of_ref(); }
pub fn r4<T>(x: T) where for<'a> &'a T: Small { x.of_ref(); }
pub fn d1<'a>(x: Box<dyn Fn(Stream<'a>) -> Option<u8>>) { x.parse(); }
pub fn d2(x: Box<dyn Fn(Stream) -> Option<u8>>) { x.parse(); }
pub fn g1<'a, F: Fn(Stream<'a>) -> Option<u8>>(x: F) { x.parse(); }
pub fn g2<F: Fn(Stream) -> Option<u8>>(x: F) { x.parse(); }
pub fn i1<'a>(x: impl Fn(Stream<'a>) -> Option<u8>) { x.parse(); }
pub trait Gives { fn gives(&self) {} } impl<F: Fn(&u8) -> T, T> Gives for F {}
pub trait GivesRef { fn gives_ref(&self) {} } impl<F: Fn(&u8) -> &u8> GivesRef for F {}
pub trait Once { fn once(&self) {} } impl<F: FnOnce(&u8)> Once for F {}
pub trait Same<A> {} impl<A> Same<A> for A {}
pub trait AsRef2 { fn as_ref2(&self) {} } impl<T: for<'x> Same<&'x u8>> AsRef2 for T {}
pub trait Outline<'x> {} pub trait Shape<'x>: Outline<'x> {} pub trait Still<'x>: Outline<'static> {}
pub trait Lined { fn lined(&self) {} } impl<T: for<'x> Outline<'x>> Lined for T {}
pub trait Boxed { fn boxed(&self) {} } impl<F: Fn(Box<dyn Small + '_>)> Boxed for F {}
pub fn v1(x: fn(&u8) -> &u8) { x.gives(); }
pub fn v2(x: fn(&u8) -> &'static u8) { x.gives(); }
pub fn v3(x: fn(&u8) -> &u8) { x.gives_ref(); }
pub fn v4<F: Fn(&u8) -> &u8>(x: F) { x.gives(); }
pub fn v5(x: Box<fn(&u8) -> &u8>) { x.gives(); }
pub fn v6(x: Box<fn(&u8) -> u8>) { x.gives(); }
pub fn s1<'a, F: Fn(&'a u8)>(x: F) { x.once(); }
pub fn s2<F: Fn(&u8)>(x: F) { x.once(); }
pub fn s3<'a>(x: &fn(&'a u8)) { x.once(); }
pub fn s4(x: &fn(&u8)) { x.once(); }
pub fn a1<'a>(x: &'a u8) { x.as_ref2(); }
pub fn l1<T: for<'a> Shape<'a>>(x: T) { x.lined(); }
pub fn l2<T: for<'a> Still<'a>>(x: T) { x.lined(); }
pub fn l3<'a, T: Shape<'a>>(x: T) { x.lined(); }
pub fn b1(x: fn(Box<dyn Small>)) { x.boxed(); }
pub fn b2(x: fn(Box<dyn Small + '_>)) { x.boxed(); }";
    let refused = [
        "p1", "p5", "p6", "q1", "o2", "o3", "t2", "f1", "f3", "f5", "r1", "r3", "d1", "g1", "i1",
        "v1", "v4", "v5", "s1", "s3", "a1", "l2", "l3", "b1",
    ];
    assert_eq!(calls_judged(lib, &refused), refused);
}

/// `x: impl Fn(<Low as Id>::Item) -> u8` says it of the type of `x`, and the function says it again, once with `u8` put in.
#[test]
fn a_bound_with_a_known_associated_type_is_one() {
    let lib = "pub trait Id { type Item; } pub struct Low; impl Id for Low { type Item = u8; }
pub struct Deep<I>(I); impl<I: Id> Id for Deep<I> { type Item = I::Item; }
pub trait Go<A> { fn go(&mut self, by: A) {} } impl<F, A> Go<A> for F where F: Fn(A) -> String {}
pub fn plain(mut x: impl Fn(<Low as Id>::Item) -> u8) { x.go(1u8); }
pub fn deep<I: Id>(mut x: impl Fn(<Deep<I> as Id>::Item) -> u8, y: I::Item) { x.go(y); }
pub fn param<F: Fn(<Low as Id>::Item) -> u8>(mut x: F) { x.go(1u8); }
pub fn fits(mut x: impl Fn(<Low as Id>::Item) -> String) { x.go(1u8); }
pub fn twice<F: Fn(<Low as Id>::Item) -> String + Fn(u8) -> String>(mut x: F) { x.go(1u8); }";
    let refused = ["plain", "deep", "param"];
    assert_eq!(calls_judged(lib, &refused), Vec::<String>::new());
}
