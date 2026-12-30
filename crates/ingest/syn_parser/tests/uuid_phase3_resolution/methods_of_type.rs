//! What `x.name()` means, by the lookup in `resolve::impls::methods`. rustc judges each answer: every method in a test
//! gives another type, so a call that is given the type of ploke's answer compiles only if it is the right one.

use std::process::Command;

use syn_parser::{
    parser::{
        ParsedCodeGraph,
        graph::GraphAccess,
        nodes::{ItemSpan, TypeDefNode},
    },
    resolve::impls::{
        CodeOwner, Declared, FieldLookup, Impls, Lookup, TraitKey, TraitRef, Ty, impls_of_trees,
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
        let answer = match impls
            .method(&site, &ty_of_ask, name, &[])
            .expect("an answer")
        {
            Lookup::One(method) => shown(&graph, &method.output),
            Lookup::OneOf { methods, .. } => format!("one of {}", text(&methods)),
            Lookup::Unknown { methods, .. } => format!("? {}", text(&methods)).trim().to_string(),
            Lookup::Outside => "outside".to_string(),
            Lookup::None => "none".to_string(),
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

/// The answer for `x.name()` in the root of the library, and the header of the impl with the method that runs.
fn lookup(lib: &str, ty: &str, name: &str) -> (String, Lookup) {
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
    let runs = match &found {
        Lookup::One(method) => method.runs,
        _ => None,
    };
    let mut homes = graph.impls().iter().filter(|node| {
        let mut methods = node.methods.iter();
        methods.any(|method| Some(method.id) == runs)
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
    assert!(matches!(lookup(lib, "Lamp", "a").1, Lookup::Unknown { .. }));
    // It can also make a trait whose method takes `self`, which is before `&self`.
    assert!(matches!(
        lookup(lib, "fn(u8)", "a").1,
        Lookup::Unknown { .. }
    ));
    // Here `Tr` is at the first place, and only `std` can give a `fn` a method of its own.
    assert!(matches!(
        lookup(lib, "&'static fn(u8)", "a").1,
        Lookup::One(_)
    ));
    assert!(matches!(
        lookup(lib, "&'static Lamp", "a").1,
        Lookup::Unknown { .. }
    ));
}

/// The trait is not in the package, but the method that runs is.
#[test]
fn impls_of_foreign_traits() {
    let lib = "pub struct Lamp; pub struct Dark; impl http::Shine for Lamp { fn shine(&self) -> u8 { 1 } }";
    let used = format!("use http::Shine; {lib}");
    let (header, found) = lookup(&used, "&'static Lamp", "shine");
    assert_eq!(header, "impl http::Shine for Lamp");
    let Lookup::One(method) = found else {
        panic!("one method");
    };
    assert_eq!(
        method.declared,
        Declared::Outside("http::Shine::shine".to_string())
    );
    assert_eq!(method.output, Ty::Builtin("u8"));
    // `http` can have an impl for every type, so this can be one of its methods, but not ours.
    assert_eq!(lookup(&used, "Dark", "shine").1, Lookup::Outside);
    // Another name of the same trait: what runs can be ours.
    let other = format!("use http::prelude::Shine; {lib}");
    assert!(matches!(
        lookup(&other, "Lamp", "shine").1,
        Lookup::Unknown { .. }
    ));
    // `http` can have an impl for `&Lamp`, but that comes after ours.
    assert!(matches!(lookup(&used, "Lamp", "shine").1, Lookup::One(_)));
    assert!(matches!(
        lookup(&used, "&'static &'static Lamp", "shine").1,
        Lookup::Unknown { .. }
    ));
    // Not in scope
    assert_eq!(lookup(lib, "Lamp", "shine").1, Lookup::None);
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
    let make = graph.traits()[0].id;
    let make = TraitRef {
        key: TraitKey::Own(make),
        args: Vec::new(),
    };
    let item = |of: &str, of_trait, name: &str| {
        let found = impls
            .item(&site, &type_of(of), of_trait, name, &[])
            .expect("an answer");
        match found {
            Lookup::One(method) => match method.output {
                Ty::Param(_) => "T".to_string(),
                output => shown(&graph, &output),
            },
            other => format!("{other:?}"),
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

/// `http` is another package. A name that is used as a type is not that of a trait, which could have the method.
#[test]
fn names_of_other_packages() {
    let answer = |uses: &str| {
        let lib = "pub struct Lamp; pub trait Tr { fn a(&self); } impl Tr for Lamp { fn a(&self) {} } use http::Method;";
        lookup(&format!("{lib} {uses}"), "Lamp", "a").1
    };
    let Lookup::Unknown { methods, because } = answer("") else {
        panic!("`Method` can be a trait");
    };
    assert_eq!((methods.len(), because.len()), (1, 1));
    assert!(matches!(answer("pub fn f(x: Method) {}"), Lookup::One(_)));
    assert!(matches!(
        answer("pub fn f<T: Method>(x: T) {}"),
        Lookup::Unknown { .. }
    ));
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
    assert!(matches!(answer("Q", "is"), Lookup::Unknown { .. }));
    // `Into::into` takes `self`, so it is before `&self`. rustc asks for the type that it gives, and takes no other method.
    assert_eq!(answer("R", "into"), Lookup::Outside);
    // Two impls fit, so which one runs is open, but not which method it is.
    let Lookup::One(method) = answer("R", "a") else {
        panic!("one method");
    };
    assert_eq!(method.runs, None);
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
            other => format!("{other:?}"),
        }
    };
    assert_eq!(field("Q1", "inner"), "Lamp 0");
    assert_eq!(field("Q2", "glow"), "u8 2");
    assert_eq!(field("Q3", "inner"), "None");
    assert_eq!(field("Q1", "missing"), "None");
}
