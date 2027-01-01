use super::super::super::impls::{WHOLE, read_with};
use super::names::Leads;
use super::*;
use crate::try_run_phases_and_merge;

/// Bodies that ask the same about the same types, each in its own way: as the type of `x` in `x.go()`, as an argument, for
/// an operator, for the item of a trait.
const ASKS: &str = "
use other::Tea;
pub struct Cup<T>(pub T);
impl<T> Cup<T> { pub fn go(&self) -> u8 { 0 } }
impl<T: Clone> Cup<T> { pub fn copy(&self) -> T { self.0.clone() } }
impl<T: Clone> Clone for Cup<T> { fn clone(&self) -> Self { Cup(self.0.clone()) } }
impl<T> std::ops::Deref for Cup<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }
impl<T> std::ops::Add for Cup<T> { type Output = T; fn add(self, _: Self) -> T { self.0 } }
impl<T> Iterator for Cup<T> { type Item = T; fn next(&mut self) -> Option<T> { None } }
pub trait Glow { type Light; fn glow(&self) -> Self::Light; }
impl<T: Clone> Glow for Cup<T> { type Light = Cup<Cup<T>>; fn glow(&self) -> Cup<Cup<T>> { loop {} } }
impl Glow for Tea { type Light = u8; fn glow(&self) -> u8 { 0 } }
fn lit<T: Glow>(of: T) -> T::Light { of.glow() }
fn sized<T>(of: T) -> T { of }

fn method(x: Cup<Tea>) { x.go(); }
fn bound(x: Cup<Tea>) { x.copy().glow(); }
fn argument(x: Cup<Tea>) { sized(x).go(); }
fn of_trait(x: Cup<Tea>) { lit(x).go(); }
fn written(x: &Cup<Tea>) { <Cup<Tea> as Glow>::glow(x).go(); Cup::<Tea>::clone(x).go(); }
fn operator(x: Cup<Tea>, y: Cup<Tea>) { (x + y).glow(); }
fn behind(x: Cup<Cup<Tea>>) { x.glow().go(); (*x).go(); x.0.0.glow(); }
fn items(x: Cup<Tea>) { for tea in x { tea.glow(); } }
fn adapted(x: Cup<Tea>) { x.map(|tea| Cup(tea)).for_each(|cup| { cup.go(); }); }
fn listed(x: Vec<Cup<Tea>>) { let all: Vec<_> = x.iter().cloned().collect(); all[0].go(); }
fn asked(x: Option<Tea>) -> Option<Cup<Tea>> { let tea = x?; tea.glow(); Some(Cup(tea)) }
fn boxed(x: Box<Cup<Tea>>) { x.clone().go(); let y = *x; y.go(); }
";

/// A package with this library, and with what is known of the whole `std`.
fn parsed(text: &str) -> (ParsedCodeGraph, Vec<ModuleTree>) {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    let manifest = "[package]\nname = \"asks\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\nother = \"1\"";
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a file");
    std::fs::write(folder.path().join("src/lib.rs"), text).expect("a file");
    let mut output = try_run_phases_and_merge(folder.path()).expect("a package");
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, &WHOLE);
    (graph, trees)
}

/// Bodies are done in parallel and share answers. So what one of them gets may not depend on which others have asked
/// before.
#[test]
fn a_body_gets_the_same_in_any_order() {
    let (graph, trees) = parsed(ASKS);
    let index = GraphIndex::new(&graph);
    let package = Package::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let resolver = TypeRelationResolver::new(&index, &trees[0], None);
    let tables = Tables::read(&[&graph]);
    // What each of `codes` gets, one after the other, if nobody has asked before.
    let ask = |codes: &[&Arc<Code>]| -> Vec<String> {
        let impls = package.impls(&[]).expect("impls").remove(0);
        let elsewhere = Elsewhere::default();
        let names = tables.names(&resolver, &impls, &elsewhere);
        let found = codes.iter().map(|code| {
            let site = Site::of(names.names, code).expect("a site");
            let found = walk::uses_in(&names, site, code).expect("the uses");
            format!("{:#?}\n{:#?}", found.uses, found.types)
        });
        found.collect()
    };

    let codes: Vec<_> = graph.graph.codes.iter().collect();
    let first: Vec<_> = codes.iter().map(|code| ask(&[code]).remove(0)).collect();
    let mut orders = [codes.clone(), codes.clone()];
    orders[1].reverse();
    for order in &orders {
        let wrong = order.iter().zip(ask(order)).filter(|(code, found)| {
            let at = codes.iter().position(|own| own.owner == code.owner);
            first[at.expect("the same bodies")] != *found
        });
        let wrong: Vec<_> = wrong.map(|(code, _)| code.owner).collect();
        assert_eq!(wrong, [], "not the same as alone");
    }
}

/// `From::from` is declared in `std`, and our impl has the function. Where `std` has the impl, its code says what runs, or it
/// stays the function of any impl.
#[test]
fn a_function_of_a_trait_of_std_is_that_of_our_impl() {
    let text = "
pub struct Lamp;
pub struct Cup;
impl From<Lamp> for Cup { fn from(_: Lamp) -> Cup { Cup } }
impl From<u8> for Cup { fn from(_: u8) -> Cup { Cup } }
impl std::fmt::Display for Cup { fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { Ok(()) } }
fn go(lamps: Vec<Lamp>, cups: Vec<Cup>) {
    lamps.into_iter().map(Cup::from).count();
    Some(1).map(Cup::from);
    cups.iter().map(ToString::to_string).count();
    cups.into_iter().map(Cup::from).count();
}
";
    let (graph, trees) = parsed(text);
    let (_, code) = resolve_types_and_bodies(&graph, &trees).expect("the code");
    let impls = graph
        .impls()
        .iter()
        .filter(|node| node.methods[0].name == "from");
    let from = impls.map(|node| LeadTo::Item(BodyTargetId::Method(node.methods[0].id)));
    let [of_lamp, of_number] = &from.collect::<Vec<_>>()[..] else {
        panic!("there are two")
    };
    let any = |path: [&str; 4]| {
        (
            How::AnyImpl,
            LeadTo::Outside(path.map(str::to_string).to_vec()),
        )
    };
    let wanted = [
        (How::One, of_lamp.clone()),
        (How::One, of_number.clone()),
        any(["std", "string", "ToString", "to_string"]),
        // `impl<T> From<T> for T` gives back what it gets.
        (How::Quiet, any(["std", "convert", "From", "from"]).1),
    ];
    let uses = code.bodies.iter().flat_map(|body| &body.uses);
    let values = uses.filter(|one| one.kind == UseKind::Value && one.path.len() > 1);
    let leads = values.map(|one| match &one.leads {
        Answer::All(leads) => leads.iter().map(|own| (own.how, own.to.clone())).collect(),
        open => panic!("{open:?}"),
    });
    assert_eq!(leads.collect::<Vec<Vec<_>>>().concat(), wanted);
}

/// A trait of `std` that is called by its path runs what the type has, and the type comes from all that the code says. An impl of
/// `std` runs nothing but what its code asks of the types, if all of that is known. If it is not, or for a type that only the
/// caller knows, it stays that of any impl. Each certain one is what the real compiler ran.
#[test]
fn a_call_by_the_path_of_a_trait_of_std_is_that_of_our_impl() {
    let items = "
pub struct G;
impl Clone for G { fn clone(&self) -> G { G } }
impl Default for G { fn default() -> G { G } }
impl PartialEq for G { fn eq(&self, _: &G) -> bool { true } }
impl PartialEq<u8> for G { fn eq(&self, _: &u8) -> bool { true } }
impl std::hash::Hash for G { fn hash<H: std::hash::Hasher>(&self, _: &mut H) {} }
impl From<u8> for G { fn from(_: u8) -> G { G } }
impl From<G> for String { fn from(_: G) -> String { String::new() } }
impl Iterator for G { type Item = u8; fn next(&mut self) -> Option<u8> { None } }
#[derive(Clone, Default, Hash)]
pub struct Made { of: G }
pub struct Own<T>(T);
impl<T: Clone> Clone for Own<T> { fn clone(&self) -> Self { Own(Clone::clone(&self.0)) } }
pub struct Holds { g: G, all: Vec<G> }
pub fn take(_: G) {}
";
    let clone = "clone::Clone::clone";
    let default = "default::Default::default";
    let cases = [
        ("Clone::clone(&h.g);", "3"),
        ("::core::clone::Clone::clone(g);", "3"),
        ("let _: G = Clone::clone(&mut G);", "3"),
        (
            "let _: Vec<G> = [G].iter().map(Clone::clone).collect();",
            "3",
        ),
        ("Clone::clone(m);", "derive Made"),
        // `Self` is `&G`, whose impl is in `std` and only copies it.
        ("Clone::clone(&g);", "quiet clone::Clone::clone"),
        // This one calls ours in turn.
        ("Clone::clone(&h.all);", clone),
        ("Clone::clone(t);", clone),
        ("Clone::clone(&1u8);", "quiet clone::Clone::clone"),
        ("let _: G = Default::default();", "4"),
        ("take(Default::default());", "4"),
        ("let g = Default::default(); take(g);", "4"),
        (
            "let mut all = Vec::new(); all.push(Default::default()); take(all.remove(0));",
            "4",
        ),
        ("Holds { g: Default::default(), all: Vec::new() };", "4"),
        ("Holds { g: G, all: Default::default() };", default),
        ("PartialEq::eq(g, g);", "5"),
        ("PartialEq::eq(g, &1u8);", "6"),
        ("PartialEq::<u8>::eq(g, &1);", "6"),
        // The default method, which calls `eq` of `G`.
        ("PartialEq::ne(g, g);", "quiet cmp::PartialEq::ne or 5"),
        (
            "PartialEq::eq(&Some(G), &None);",
            "quiet cmp::PartialEq::eq or 5",
        ),
        ("std::hash::Hash::hash(g, state);", "7"),
        ("let _: G = From::from(1u8);", "8"),
        ("let _: G = From::from(G);", "quiet convert::From::from"),
        ("let _: String = From::from(G);", "9"),
        (
            "let _: G = Into::into(1u8);",
            "quiet convert::Into::into or 8",
        ),
        ("Iterator::next(&mut G);", "10"),
        ("Clone::clone(&Own(G));", "14"),
        ("Clone::clone(&missing());", clone),
        ("Default::default();", default),
    ];
    let functions = cases.iter().enumerate().map(|(number, (code, _))| {
        format!(
            "fn go{number}<T: Clone, H: std::hash::Hasher>(g: &G, h: &Holds, m: &Made, t: &T, state: &mut H) {{ {code} }}\n"
        )
    });
    let text = format!("{items}{}", functions.collect::<String>());
    let (graph, trees) = parsed(&text);
    let (_, all) = resolve_types_and_bodies(&graph, &trees).expect("the code");
    let meant = |lead: &Lead| match (lead.how, &lead.to) {
        (How::AnyImpl, LeadTo::Outside(path)) => path[1..].join("::"),
        (How::Quiet, LeadTo::Outside(path)) => format!("quiet {}", path[1..].join("::")),
        (How::One, LeadTo::Item(BodyTargetId::Method(id))) => {
            let mut impls = graph.impls().iter();
            let of = impls.find(|node| node.methods.iter().any(|own| own.id == *id));
            let of = of.expect("its impl");
            match (&of.derived_by, of.span.written()) {
                (None, Some(at)) => (text[..at.start].matches('\n').count() + 1).to_string(),
                _ => "derive Made".to_string(),
            }
        }
        other => format!("{other:?}"),
    };
    let mut wrong = Vec::new();
    for (number, (code, wanted)) in cases.iter().enumerate() {
        let name = format!("go{number}");
        let go = graph.functions().iter().find(|node| node.name() == name);
        let go = BodyOwnerId::Function(go.expect("the function").id);
        let body = all.bodies.iter().find(|body| body.owner == go);
        // All other paths have one name, or are those of `Vec`.
        let uses = body.expect("its code").uses.iter().filter(|one| {
            let is_of_trait = one.path.len() > 1 && one.path[0] != "Vec";
            is_of_trait && matches!(one.kind, UseKind::Call | UseKind::Value)
        });
        let found = uses.map(|one| match &one.leads {
            Answer::All(leads) => leads.iter().map(meant).collect::<Vec<_>>().join(" or "),
            open => format!("{open:?}"),
        });
        let found = found.collect::<Vec<_>>();
        if found != [*wanted] {
            wrong.push((code, found));
        }
    }
    assert_eq!(wrong, []);
}

/// Two impls of one trait have the same path. If either can be meant, it is not sure that nothing else runs.
#[test]
fn one_that_runs_nothing_hides_no_other() {
    let path = |name: &str| ["std", "clone", "Clone", name].map(str::to_string).to_vec();
    let lead = |how, name| Leads {
        found: vec![Lead {
            how,
            to: LeadTo::Outside(path(name)),
        }],
        ..Leads::default()
    };
    let cases = [
        ((How::Quiet, "clone"), (How::One, "clone"), vec![How::One]),
        ((How::One, "clone"), (How::Quiet, "clone"), vec![How::One]),
        (
            (How::Quiet, "clone"),
            (How::Quiet, "clone"),
            vec![How::Quiet],
        ),
        (
            (How::Quiet, "clone"),
            (How::OneOf, "clone"),
            vec![How::OneOf],
        ),
        (
            (How::Quiet, "clone"),
            (How::AnyImpl, "clone"),
            vec![How::OneOf, How::AnyImpl],
        ),
        (
            (How::Quiet, "clone"),
            (How::One, "clone_from"),
            vec![How::OneOf, How::OneOf],
        ),
    ];
    for (one, other, expected) in cases {
        let found = lead(one.0, one.1).or(lead(other.0, other.1)).found;
        let found: Vec<_> = found.iter().map(|lead| lead.how).collect();
        assert_eq!(found, expected, "{one:?} {other:?}");
    }
}
