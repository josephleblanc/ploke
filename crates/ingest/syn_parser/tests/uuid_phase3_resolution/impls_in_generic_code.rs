//! What a type has inside of generic code, where bounds count besides impls, and what `<X as Tr>::Out` is there. rustc
//! judges each answer. Many shapes are from its own tests, `tests/ui/traits/next-solver` and `tests/ui/traits/cycles`.

use std::process::Command;

use syn_parser::GraphAccess;
use syn_parser::parser::nodes::{StructNode, TypeDefNode};
use syn_parser::resolve::impls::{Goal, Impls, Limits, Ty};

use super::impls_of_type::{impls, parse};

/// It has a method that counts only if the inherent one does not.
const JUDGE: &str = "\npub trait PlokeNot { fn ploke_is() {} }\n";

fn answer(impls: &Impls<'_>, node: &StructNode, is_value: bool) -> String {
    let known = impls.bounds_in(node.id.into()).expect("bounds");
    let ty_of = |at: usize| impls.type_in(node.id.into(), node.fields[at].type_id);
    let (ty, other) = (ty_of(0).expect("a type"), ty_of(1).expect("a type"));
    if is_value {
        let Ty::Assoc(of) = ty else {
            panic!("no associated type: {ty:?}");
        };
        let whole = Ty::Assoc(of.clone());
        let (value, _) = impls.normal_with_steps(&known, &whole).expect("a value");
        let (other, _) = impls.normal_with_steps(&known, &other).expect("a value");
        let is_same = impls.hold(&known, &[Goal::Equal(*of, other.clone())]);
        return match is_same.expect("an answer") {
            Ok(true) => "yes".to_string(),
            Ok(false) => format!("{value:?} and not {other:?}"),
            Err(_) if value == whole => "open".to_string(),
            Err(_) => format!("open and {value:?}"),
        };
    }
    let Ty::Object(goals) = other else {
        panic!("no traits: {other:?}");
    };
    let goals: Vec<Goal> = goals.iter().map(|goal| goal.of_object(&ty)).collect();
    match impls.hold(&known, &goals).expect("an answer") {
        Ok(true) => "yes".to_string(),
        Ok(false) => "no".to_string(),
        Err(_) => "open".to_string(),
    }
}

/// Each line of `asked` is `Type: Trait`, or `Type = Type` for two that have to be the same. They are asked where the
/// parameters `params`, written without bounds, and the bounds `predicates` count. With `?` in front, ploke must not
/// decide it. Whatever was asked before, the answer has to stay.
#[track_caller]
fn compare(lib: &str, params: &str, predicates: &str, asked: &[&str]) {
    compare_with("", lib, params, predicates, asked);
}

/// `http` is a package that only rustc has. ploke does not know what is in it.
#[track_caller]
fn compare_with(http: &str, lib: &str, params: &str, predicates: &str, asked: &[&str]) {
    let args = params.split(", ").filter(|param| !param.is_empty());
    let args = args.map(|param| match param.strip_prefix("const ") {
        Some(name) => format!("[(); {}],", name.trim_end_matches(": usize")),
        None => format!("std::marker::PhantomData<{param}>,"),
    });
    let args: String = args.collect();
    let parts = asked.iter().map(|line| {
        let line = line.trim_start_matches('?');
        match (line.split_once(": "), line.rsplit_once(" = ")) {
            (Some((ty, of_trait)), _) => (ty, of_trait, false),
            (None, Some((ty, other))) => (ty, other, true),
            (None, None) => panic!("no question: {line}"),
        }
    });
    let parts: Vec<_> = parts.collect();
    let mut own = lib.to_string();
    let mut judged = format!("#![allow(warnings)]\npub mod http {{ {http} }}\n{lib}\n{JUDGE}");
    let first = judged.lines().count() + 1;
    for (at, (ty, other, is_value)) in parts.iter().enumerate() {
        let sign = match is_value {
            true => (*other).to_string(),
            false => format!("dyn {other}"),
        };
        own += &format!("\npub struct Ask{at}<{params}>({ty}, {sign}) where {predicates};");
        judged += &match is_value {
            true => format!(
                "pub fn ask{at}<{params}>() where {predicates} {{ \
                 let _: std::marker::PhantomData<{other}> = std::marker::PhantomData::<{ty}>; }}\n"
            ),
            false => format!(
                "pub fn ask{at}<{params}>() where {predicates} {{ \
                 pub struct PlokeIs<T: ?Sized, Args>(std::marker::PhantomData<T>, Args); \
                 impl<T: ?Sized, Args> PlokeNot for PlokeIs<T, Args> {{}} \
                 impl<{params}{comma}PlokeT: ?Sized + {other}> PlokeIs<PlokeT, ({args})> \
                 where {predicates} {{ fn ploke_is() -> u8 {{ 0 }} }} \
                 let _: () = PlokeIs::<{ty}, ({args})>::ploke_is(); }}\n",
                comma = if params.is_empty() { "" } else { ", " },
            ),
        };
    }

    let (graph, trees) = parse(&own);
    let nodes = parts.iter().enumerate().map(|(at, (_, _, is_value))| {
        let mut nodes = graph.defined_types().iter().filter_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == format!("Ask{at}") => Some(node),
            _ => None,
        });
        (nodes.next().expect("the question"), *is_value)
    });
    let nodes: Vec<_> = nodes.collect();
    let alone = nodes.iter().map(|(node, is_value)| {
        let impls = impls(&graph, &trees);
        answer(&impls, node, *is_value)
    });
    let alone: Vec<_> = alone.collect();
    let all = impls(&graph, &trees);
    let one = |(node, is_value): &(&StructNode, bool)| answer(&all, node, *is_value);
    let after: Vec<_> = nodes.iter().map(one).collect();
    assert_eq!(alone, after, "one after the other");
    let all = impls(&graph, &trees);
    let one = |(node, is_value): &(&StructNode, bool)| answer(&all, node, *is_value);
    let mut after: Vec<_> = nodes.iter().rev().map(one).collect();
    after.reverse();
    assert_eq!(alone, after, "the last one first");
    let all = impls(&graph, &trees);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for (node, is_value) in &nodes {
                    answer(&all, node, *is_value);
                }
            });
        }
    });
    let one = |(node, is_value): &(&StructNode, bool)| answer(&all, node, *is_value);
    let after: Vec<_> = nodes.iter().map(one).collect();
    assert_eq!(alone, after, "after several threads");
    // A question that ends too early is open. It is never decided by that.
    for (depth, work) in [(2, 20_000), (4, 20_000), (8, 20_000), (48, 5), (48, 40)] {
        let few = impls(&graph, &trees).with_limits(Limits { depth, work });
        for ((node, is_value), alone) in nodes.iter().zip(&alone) {
            let answer = answer(&few, node, *is_value);
            assert!(
                answer == *alone || answer.starts_with("open"),
                "{}: {answer} with {depth} and {work}, else {alone}",
                node.name
            );
        }
    }

    // Also where a question ends too early, that does not depend on what was asked before.
    for depth in [2, 4, 8, 12] {
        let limits = Limits {
            depth,
            ..Limits::default()
        };
        let new = || impls(&graph, &trees).with_limits(limits);
        let ask = |impls: &Impls<'_>, at: usize| answer(impls, nodes[at].0, nodes[at].1);
        let alone: Vec<_> = (0..nodes.len()).map(|at| ask(&new(), at)).collect();
        let all = new();
        let after: Vec<_> = (0..nodes.len()).map(|at| ask(&all, at)).collect();
        assert_eq!(alone, after, "one after the other, at most {depth} deep");
        let all = new();
        let mut after: Vec<_> = (0..nodes.len()).rev().map(|at| ask(&all, at)).collect();
        after.reverse();
        assert_eq!(alone, after, "the last one first, at most {depth} deep");
    }

    let dir = tempfile::tempdir().expect("temporary folder");
    let file = dir.path().join("lib.rs");
    std::fs::write(&file, &judged).expect("source");
    let output = Command::new("rustc")
        .args(["--edition=2021", "--crate-type=lib", "--emit=metadata"])
        .args(["--error-format=short", "--out-dir"])
        .args([dir.path(), &file])
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    let start = format!("{}:", file.display());
    let mut has = vec![false; parts.len()];
    for line in errors.lines().filter(|line| line.contains(": error")) {
        let place = line
            .strip_prefix(&start)
            .and_then(|line| line.split(':').next()?.parse().ok());
        let at = place.and_then(|line: usize| line.checked_sub(first));
        // `()` is asked for and `u8` is there: the trait holds.
        let is_answer = line.contains("E0308") && at.is_some_and(|at| !parts[at].2);
        assert!(is_answer, "rustc has other errors:\n{errors}\n{judged}");
        has[at.expect("a line")] = true;
    }

    let mut wrong = Vec::new();
    for (at, (line, answer)) in asked.iter().zip(&alone).enumerate() {
        let rustc = match parts[at].2 || has[at] {
            true => "yes",
            false => "no",
        };
        let expected = if line.starts_with('?') { "open" } else { rustc };
        if answer != expected {
            wrong.push(format!("{line}: {answer}, rustc {rustc}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{lib}\n<{params}> where {predicates}\n{wrong:#?}"
    );
}

/// `IntoIter: Iterator<Item = Self::Item>` is written in `std`, and so is what `ToOwned` and `IntoFuture` promise.
#[test]
fn what_std_promises_of_associated_types() {
    compare(
        "use std::future::{Future, IntoFuture};
pub trait Shine {} impl<I: Iterator<Item = u8>> Shine for (I,) {}",
        "J, O, F",
        "J: IntoIterator, O: ToOwned + ?Sized, F: IntoFuture",
        &[
            "<J::IntoIter as Iterator>::Item = J::Item",
            "J::IntoIter: Iterator<Item = J::Item>",
            "J::IntoIter: IntoIterator<Item = J::Item>",
            "?std::iter::Peekable<J::IntoIter>: Iterator<Item = J::Item>",
            "(J::IntoIter,): Shine",
            "O::Owned: std::borrow::Borrow<O>",
            "O::Owned: Clone",
            "<F::IntoFuture as Future>::Output = F::Output",
            "F::IntoFuture: IntoFuture<Output = F::Output>",
        ],
    );
    compare(
        "pub trait Shine {} impl<I: Iterator<Item = u8>> Shine for (I,) {}",
        "J",
        "J: IntoIterator<Item = u8>",
        &[
            "<J::IntoIter as Iterator>::Item = u8",
            "(J::IntoIter,): Shine",
        ],
    );
}

/// The value of an impl may not be said as long as nobody knows whether the impl counts.
#[test]
fn an_impl_in_doubt_has_no_value() {
    // Nobody can say what the macro makes: `impl Foo for Lamp`, or an own `impl Tr for Lamp`.
    let lib = "http::more!();
pub trait Foo {} pub trait Tr { type Out; } pub struct Lamp;
impl<T: Foo> Tr for T { type Out = u8; }";
    let (graph, trees) = parse(&format!("{lib}\npub struct Ask0(<Lamp as Tr>::Out, u8);"));
    let impls = impls(&graph, &trees);
    let mut nodes = graph.defined_types().iter().filter_map(|node| match node {
        TypeDefNode::Struct(node) if node.name == "Ask0" => Some(node),
        _ => None,
    });
    let node = nodes.next().expect("the question");
    assert_eq!(answer(&impls, node, true), "open");
}

/// Such code has no answer in rustc: "overflow evaluating the requirement". ploke must come to an end too.
#[test]
fn a_value_that_has_itself_inside() {
    let lib = "pub trait Out { type Out; } pub trait Of<X> { type Out; } pub struct Lamp;
pub trait Tr {} impl Tr for Lamp {} impl<X> Of<X> for Lamp { type Out = X; }
impl<T: Out> Out for T where <T as Out>::Out: Tr { type Out = <T as Out>::Out; }
pub struct Ask0(<Lamp as Out>::Out, dyn Tr);
pub struct Ask1(<<Lamp as Out>::Out as Of<u8>>::Out, dyn Tr);
pub struct Ask2<T>(<T as Out>::Out, dyn Tr) where T: Out<Out = Vec<<T as Out>::Out>>;
pub struct Ask3<T>(<<T as Out>::Out as Of<u8>>::Out, dyn Tr) where T: Out<Out = Vec<<T as Out>::Out>>;
pub struct Ask4<T, U>(<T as Out>::Out, dyn Tr) where T: Out<Out = <U as Out>::Out>, U: Out<Out = <T as Out>::Out>;";
    let (graph, trees) = parse(lib);
    let impls = impls(&graph, &trees);
    for name in ["Ask0", "Ask1", "Ask2", "Ask3", "Ask4", "Ask0", "Ask1"] {
        let mut nodes = graph.defined_types().iter().filter_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == name => Some(node),
            _ => None,
        });
        let node = nodes.next().expect("the question");
        assert_ne!(answer(&impls, node, false), "yes", "{name}");
    }
}

/// A bound counts before an impl, also where it says less. `alias-bound-preference.rs`, `param-candidate-shadows-project.rs`.
#[test]
fn bounds_hide_impls() {
    compare(
        "pub trait Foo { type Assoc; } pub trait Bar {} pub trait Of<X> { type Assoc; }
impl<T> Foo for T { type Assoc = i32; }
impl<T> Bar for T where T: Foo<Assoc = i32> {}
impl<T> Of<u64> for T { type Assoc = T; }
pub trait Alias { type Assoc: Into<u32>; }
impl<T: Into<u32>> Alias for T { type Assoc = T; }",
        "T, U, V",
        "T: Foo, U: Alias, V: Of<u32, Assoc = V>",
        &[
            "T: Bar",
            "U: Bar",
            "V: Bar",
            "Vec<T>: Bar",
            "<Vec<T> as Foo>::Assoc = i32",
            "<U as Foo>::Assoc = i32",
            "U::Assoc: Into<u32>",
            "U::Assoc: Into<U::Assoc>",
            "U::Assoc: Alias",
            "V: Of<u32>",
            "V: Of<u64>",
            "V: Of<u64, Assoc = V>",
            "<V as Of<u32>>::Assoc = V",
        ],
    );
}

#[test]
fn a_bound_on_another_type_than_a_parameter() {
    compare(
        "pub trait Tr {} pub trait Out { type Out; } pub struct Lamp<T>(T); pub struct Desk;
impl<T: Tr> Tr for Lamp<T> {} impl Out for Desk { type Out = u8; }
impl<T> Out for Vec<T> { type Out = T; }",
        "T, U",
        "T: 'static, U: 'static, Vec<T>: Tr, Lamp<U>: Tr, Desk: Out<Out = u8>, Vec<U>: Out<Out = Desk>, for<'a> &'a T: Tr",
        &[
            "Vec<T>: Tr",
            "Lamp<Vec<T>>: Tr",
            "Vec<U>: Tr",
            "T: Tr",
            "U: Tr",
            "Lamp<T>: Tr",
            "Lamp<Lamp<U>>: Tr",
            "&'static T: Tr",
            "Lamp<&'static T>: Tr",
            "&'static U: Tr",
            "<Desk as Out>::Out = u8",
            "<Vec<U> as Out>::Out = Desk",
            "<Vec<T> as Out>::Out = T",
        ],
    );
}

/// `nested-alias-bound.rs`, `alias-bound-shadowed-by-env.rs`, `non-rigid-non-self-bound.rs`, `candidates-equal-modulo-norm-1.rs`.
#[test]
fn promises_of_associated_types() {
    compare(
        "pub trait A { type A: B; } pub trait B { type B: C; } pub trait C {}
pub trait Super { type Assoc; } pub trait Bound { type Assoc: Super<Assoc = u32>; } pub trait Trait: Super {}
pub trait Rigid { type Rigid: Elaborate<Assoc = String> + Into<String> + Default; }
pub trait Elaborate: Into<Self::Assoc> { type Assoc; }",
        "T, U, V",
        "T: A, U: Bound<Assoc: Trait>, V: Rigid",
        &[
            "T::A: B",
            "T::A: C",
            "<T::A as B>::B: C",
            "<T::A as B>::B: B",
            "U::Assoc: Super",
            "U::Assoc: Trait",
            "<U::Assoc as Super>::Assoc = u32",
            "U::Assoc: Super<Assoc = u8>",
            "V::Rigid: Into<String>",
            "V::Rigid: Default",
            "<V::Rigid as Elaborate>::Assoc = String",
        ],
    );
}

/// `non-rigid-non-self-bound.rs`: the bound is about `<T::Inner as B>::Outer as Id>::This`, and that is the type itself.
#[test]
fn a_promise_two_steps_away() {
    compare(
        "pub trait Bound {} pub trait Id { type This; } impl<T> Id for T { type This = T; }
pub trait B { type Outer; } pub trait A { type Inner: B<Outer: Id<This: Bound>>; }",
        "T",
        "T: A, <T::Inner as B>::Outer: Id<This = <T::Inner as B>::Outer>",
        &["<T::Inner as B>::Outer: Bound", "T: Bound"],
    );
    compare(
        "pub trait Bound {} pub trait B { type Outer; } pub trait A { type Inner: B<Outer: Bound>; }
pub trait Twice { type Inner: Iterator<Item: IntoIterator<Item: Bound>>; } pub trait Low: Twice {}
pub trait Of<X> { type Out: B<Outer: Into<X>>; }",
        "T, U, V, X",
        "T: A, U: Low, V: Of<X>",
        &[
            "<T::Inner as B>::Outer: Bound",
            "T::Inner: Bound",
            "<U::Inner as Iterator>::Item: IntoIterator",
            "<<U::Inner as Iterator>::Item as IntoIterator>::Item: Bound",
            "<U::Inner as Iterator>::Item: Bound",
            "<V::Out as B>::Outer: Into<X>",
            "?<V::Out as B>::Outer: Into<u8>",
        ],
    );
}

/// `param-env-alias-bound-conflict.rs`, `candidates-equal-modulo-norm-2.rs`, `cyclic-normalization-to-error-nalgebra.rs`.
#[test]
fn bounds_that_name_each_other() {
    compare(
        "pub trait IntoFoo { type Item; type IntoIter: Foo<Item = Self::Item>; } pub trait Foo { type Item; }
pub trait DimMin<D> { type Output; } pub trait Bar { type Item; type Assoc: AsRef<[Self::Item]>; }",
        "I, E, R, C, T",
        "I: 'static, for<'a> &'a I: IntoFoo<Item = E>, R: DimMin<C>, <R as DimMin<C>>::Output: DimMin<C, Output = <R as DimMin<C>>::Output>, \
         T: Bar<Item = u32>, <T as Bar>::Assoc: AsRef<[u32]>",
        &[
            "<&'static I as IntoFoo>::IntoIter: Foo<Item = E>",
            "<<&'static I as IntoFoo>::IntoIter as Foo>::Item = E",
            "<<R as DimMin<C>>::Output as DimMin<C>>::Output = <R as DimMin<C>>::Output",
            "<R as DimMin<C>>::Output: DimMin<R>",
            "<T as Bar>::Assoc: AsRef<[u32]>",
            "<T as Bar>::Assoc: AsRef<[u8]>",
        ],
    );
}

/// To know whether a bound is about `T`, its subject `T::Out` has to be known, and for that the same bound is read.
#[test]
fn a_bound_about_an_associated_type_of_its_own_trait() {
    let lib = "pub trait Out { type Out; } pub trait Tr {} impl Tr for u8 {} impl<T: Out<Out = u8>> Tr for Vec<T> {}
impl<T: Out> Out for Vec<T> { type Out = T::Out; } impl Out for u16 { type Out = u8; }";
    let asked = [
        "T: Out<Out = u8>",
        "T::Out: Out",
        "<<T as Out>::Out as Out>::Out = T",
        "<<Vec<Vec<T>> as Out>::Out as Out>::Out = T",
        "u8: Out",
        "u16: Out<Out = u8>",
        "Vec<T>: Tr",
        "Vec<u16>: Tr",
        "Vec<Vec<u16>>: Tr",
        "<T::Out as Out>::Out: Out",
    ];
    compare(lib, "T", "<T as Out>::Out: Out<Out = T>, T: Out", &asked);
    compare(lib, "T", "T: Out, <T as Out>::Out: Out<Out = T>", &asked);
    compare(
        lib,
        "T",
        "<T as Out>::Out: Out<Out = T>, T: Out<Out = u8>",
        &[
            "T: Out<Out = u8>",
            "u8: Out<Out = T>",
            "Vec<T>: Tr",
            "Vec<Vec<T>>: Tr",
            "<T::Out as Out>::Out = T",
        ],
    );
}

/// `more-object-bound.rs`, `supertrait-alias-2.rs`, `supertrait-alias-4.rs`.
#[test]
fn objects_and_what_is_above_them() {
    compare(
        "pub trait Top { type A; type B; } pub trait Mid: Top<A = u8> {} pub trait Low: Mid + Send { type C: Clone; }
pub trait Generic<X> {} pub trait Both: Generic<u8> + Generic<u16> {} pub trait Own<T>: Generic<T> {}
pub trait Tr {} impl<T: ?Sized + Top<B = u16>> Tr for Box<T> {}
pub trait Sup<T> { type Assoc; } pub trait Foo<A, B>: Sup<A, Assoc = A> + Sup<B, Assoc = B> {}",
        "T",
        "T: Clone + 'static",
        &[
            "dyn Low<B = T, C = u8>: Top",
            "dyn Low<B = T, C = u8>: Top<A = u8, B = T>",
            "dyn Low<B = T, C = u8>: Top<A = u16>",
            "<dyn Low<B = T, C = u8> as Top>::A = u8",
            "<dyn Low<B = T, C = u8> as Top>::B = T",
            "<dyn Low<B = T, C = u8> as Low>::C = u8",
            "dyn Low<B = T, C = u8>: Send",
            "dyn Low<B = T, C = u8>: Sync",
            "dyn Low<B = T, C = u8>: Sized",
            "Box<dyn Low<B = T, C = u8>>: Send",
            "Box<dyn Low<B = u16, C = u8>>: Tr",
            "Box<dyn Low<B = T, C = u8>>: Tr",
            "dyn Both: Generic<u8>",
            "dyn Both: Generic<u16>",
            "dyn Both: Generic<u32>",
            "dyn Own<T>: Generic<T>",
            "dyn Own<T>: Generic<u8>",
            "<dyn Foo<u8, T> as Sup<u8>>::Assoc = u8",
            "<dyn Foo<u8, T> as Sup<T>>::Assoc = T",
        ],
    );
}

/// `dyn Iterator<Item = str>` can be written, but it is no iterator.
#[test]
fn objects_that_break_a_promise() {
    compare(
        "pub trait Tr {} impl Tr for u8 {} pub trait Of { type Out: Tr; } pub trait Low: Of + Above<u8> {} pub trait Above<X> {}
pub trait Sized2 { type Out; } pub trait Loose { type Out: ?Sized; } pub trait Same { type Out: Of<Out = Self::Two>; type Two; }",
        "T, U",
        "T: Tr",
        &[
            "dyn Of<Out = u8>: Of",
            "dyn Of<Out = u16>: Of",
            "dyn Of<Out = T>: Of",
            "dyn Of<Out = U>: Of",
            "dyn Low<Out = u8>: Low",
            "dyn Low<Out = u16>: Low",
            "dyn Low<Out = u16>: Above<u8>",
            "dyn Low<Out = u16>: Of",
            "dyn Loose<Out = str>: Loose",
            "dyn Sized2<Out = Vec<U>>: Sized2",
            "dyn Iterator<Item = T>: Iterator",
            "Box<dyn Iterator<Item = T>>: Iterator<Item = T>",
            "dyn Same<Out = dyn Of<Out = u8>, Two = u8>: Same",
        ],
    );
}

/// rustc takes "yes" in a circle only for `Send` and the like. `only-one-coinductive-step-needed.rs`,
/// `manual-auto-trait-impl-recursion-162850-small.rs`.
#[test]
fn circles() {
    compare(
        "use std::marker::PhantomData;
pub trait A {} pub trait B {} pub struct Lamp; impl<T: B> A for Vec<T> {} impl<T> B for T where Vec<T>: A {}
pub struct List<T>(Option<Box<List<T>>>, T); pub struct Raw<T>(*const T); unsafe impl<T: Send> Send for Raw<T> {}
pub struct One<T>(Raw<Two<T>>, T); pub struct Two<T>(Vec<One<T>>); pub struct Cell<T>(Raw<Cell<T>>, std::rc::Rc<T>);
pub trait Shine {} impl<T: Shine> Shine for Box<T> {} impl<T: Shine> Shine for Option<T> {}
impl<T: Shine> Shine for List<T> where Option<Box<List<T>>>: Shine {}
pub trait Indirect {} impl<T: Send> Indirect for T {} pub struct Holds<T>(PhantomData<T>, *const u8);
unsafe impl<T> Send for Holds<T> where T: Indirect {}
pub trait Grow {} impl<T> Grow for Vec<T> where Vec<T>: Clone {} impl Shine for u8 {}",
        "T",
        "T: Send",
        &[
            "Vec<Lamp>: A",
            "Lamp: B",
            "List<T>: Send",
            "List<T>: Sync",
            "One<T>: Send",
            "Two<T>: Send",
            "Two<T>: Sync",
            "Cell<T>: Send",
            "List<u8>: Shine",
            "Box<u8>: Shine",
            "Holds<List<T>>: Send",
            "Holds<*const u8>: Send",
            "Holds<Holds<T>>: Indirect",
            "Vec<T>: Grow",
            "Vec<u8>: Grow",
        ],
    );
}

#[test]
fn impls_that_differ_in_an_argument() {
    compare(
        "pub trait Of<X> { type Out; } pub struct Lamp; pub struct Desk<T>(T);
impl Of<u8> for Lamp { type Out = u8; } impl Of<Lamp> for Lamp { type Out = Desk<Lamp>; }
impl<X> Of<Vec<X>> for Lamp { type Out = X; } impl<T, X: Of<T>> Of<X> for Desk<T> { type Out = X::Out; }
pub trait Next { type Out; } impl<T> Next for T where Lamp: Of<T> { type Out = <Lamp as Of<T>>::Out; }",
        "T, U",
        "U: Of<T, Out = Desk<T>>",
        &[
            "Lamp: Of<u8>",
            "Lamp: Of<u16>",
            "Lamp: Of<Vec<T>>",
            "Lamp: Of<T>",
            "<Lamp as Of<Vec<T>>>::Out = T",
            "<Desk<u8> as Of<Lamp>>::Out = u8",
            "<Desk<T> as Of<U>>::Out = Desk<T>",
            "Desk<T>: Of<Lamp>",
            "Desk<Vec<T>>: Of<Lamp, Out = T>",
            "<Vec<T> as Next>::Out = T",
            "<Vec<Desk<U>> as Next>::Out = Desk<U>",
            "T: Next",
            "<Lamp as Next>::Out = Desk<Lamp>",
        ],
    );
}

/// `[T; 0]: Default` holds for all types, `[T; 3]` asks it of `T`, and of `N` nobody knows. `array-default.rs`.
#[test]
fn constants() {
    compare(
        "pub trait Tr {} pub struct Row<T, const N: usize>([T; N]); impl<T> Tr for Row<T, 3> {} pub struct Lamp;
pub trait Len { type Out; } impl<T, const N: usize> Len for [T; N] { type Out = Row<T, N>; }
pub trait Flag<const B: bool> {} impl Flag<true> for Lamp {} impl<const B: bool> Flag<B> for u8 {}
pub trait Same<const N: usize> {} impl<T, const N: usize> Same<N> for Row<T, N> {}",
        "T, const N: usize",
        "T: Clone",
        &[
            "Row<T, 3>: Tr",
            "Row<T, 4>: Tr",
            "Row<T, N>: Tr",
            "<[T; N] as Len>::Out = Row<T, N>",
            "<[T; 0x3] as Len>::Out = Row<T, 3>",
            "<[T; 3] as Len>::Out: Tr",
            "Lamp: Flag<true>",
            "Lamp: Flag<false>",
            "u8: Flag<false>",
            "Row<T, N>: Same<N>",
            "Row<T, N>: Same<3>",
            "[T; N]: Clone",
            "[T; N]: Copy",
            "[u8; N]: Copy",
            "[Lamp; 0]: Default",
            "[Lamp; 3]: Default",
            "[u8; 3]: Default",
            "[u8; N]: Default",
        ],
    );
}

/// `incomplete-guidance-normalize-impl-header.rs`, `assemble-normalizing-self-ty-impl-ambiguity.rs`, `supertrait-alias-3.rs`.
#[test]
fn associated_types_in_headers() {
    compare(
        "pub trait Id { type This; } impl<T> Id for T { type This = T; } pub trait Tr {} pub struct Lamp; pub struct Desk;
impl Tr for <Lamp as Id>::This {} impl Tr for Vec<<Desk as Id>::This> {}
pub trait Alloc<R> { type Buffer; } impl Alloc<()> for Lamp { type Buffer = u8; } pub struct Left<S>(S);
pub trait Made<R> {} impl<R> Made<R> for Left<<Lamp as Alloc<R>>::Buffer> where Lamp: Alloc<R> {}
pub trait Other<T> {} impl<T> Other<T> for T {} pub trait Super<T> { type Assoc; }
pub trait Foo<A, B>: Super<<A as Id>::This, Assoc = A> { type FooAssoc: Other<<Self as Super<<A as Id>::This>>::Assoc>; }",
        "T, F",
        "F: Foo<T, u8>",
        &[
            "Lamp: Tr",
            "Desk: Tr",
            "Vec<Desk>: Tr",
            "Vec<Lamp>: Tr",
            "<T as Id>::This: Tr",
            "Left<u8>: Made<()>",
            "Left<u16>: Made<()>",
            "Left<u8>: Made<u8>",
            "F: Super<T>",
            "<F as Super<T>>::Assoc = T",
            "F::FooAssoc: Other<T>",
            "F::FooAssoc: Other<u8>",
            "F: Super<u8>",
        ],
    );
}

/// Two impls for all types that differ in what they ask of an associated type are refused, but one with a bound that fails
/// is no obstacle for the other.
#[test]
fn conditions_choose_the_impl() {
    compare(
        "pub trait Kind { type Kind; } pub struct Big; pub struct Small; pub struct Lamp; pub struct Desk;
impl Kind for Lamp { type Kind = Big; } impl Kind for Desk { type Kind = Small; }
impl<T> Kind for Vec<T> { type Kind = Big; } impl<T: Kind> Kind for Option<T> { type Kind = T::Kind; }
pub trait ByKind<K> { type Out; } impl<T> ByKind<Big> for T { type Out = Vec<T>; } impl<T> ByKind<Small> for T { type Out = T; }
pub trait Store { type Out; } impl<T: Kind> Store for T where T: ByKind<T::Kind> { type Out = <T as ByKind<T::Kind>>::Out; }
pub trait Tr {} impl<T: Kind<Kind = Big>> Tr for T {}",
        "T, U",
        "T: Kind<Kind = Small>, U: Kind",
        &[
            "<Lamp as Store>::Out = Vec<Lamp>",
            "<Desk as Store>::Out = Desk",
            "<Option<Option<Desk>> as Store>::Out = Option<Option<Desk>>",
            "<Option<Vec<U>> as Store>::Out = Vec<Option<Vec<U>>>",
            "<T as Store>::Out = T",
            "<Option<T> as Store>::Out = Option<T>",
            "U: Store",
            "Lamp: Tr",
            "Desk: Tr",
            "Option<Lamp>: Tr",
            "Option<T>: Tr",
            "U: Tr",
            "Option<U>: Tr",
        ],
    );
}

/// `select_assoc_candidate_ignores_unnormalizable_candidate.rs`, `discard-impls-shadowed-by-env-1.rs`.
#[test]
fn several_bounds_about_one_type() {
    compare(
        "pub trait Super { type SuperAssoc; } pub trait Trait: Super<SuperAssoc = Self::TraitAssoc> { type TraitAssoc; }
impl<T, U> Trait for T where T: Super<SuperAssoc = U> { type TraitAssoc = U; }
pub trait Of<X> { type Out; } pub trait Pick {} impl<T, X> Pick for (T, X) where T: Of<X, Out = u8> {}",
        "T, U, V",
        "T: Trait, Vec<T>: Super<SuperAssoc = u8>, Vec<U>: Super, V: Of<T> + Of<U, Out = u8>",
        &[
            "T: Super",
            "<T as Super>::SuperAssoc = T::TraitAssoc",
            "Vec<T>: Trait",
            "<Vec<T> as Trait>::TraitAssoc = u8",
            "<Vec<U> as Trait>::TraitAssoc = <Vec<U> as Super>::SuperAssoc",
            "V: Of<T, Out = u8>",
            "V: Of<U, Out = u8>",
            "(V, U): Pick",
            "(V, T): Pick",
        ],
    );
}

#[test]
fn own_and_foreign_fields_decide_about_threads() {
    compare(
        "use std::{cell::{Cell, RefCell}, rc::Rc, sync::{Arc, Mutex, RwLock}, collections::HashMap};
pub struct Lamp<T>(T, Vec<Arc<T>>); pub struct Desk<T: Out>(T::Out); pub trait Out { type Out; }
pub enum Any<T> { One(Rc<T>), Two } pub struct Boxed(Box<dyn Fn() + Send>); pub struct Shared<'a, T>(&'a T);
impl Out for u8 { type Out = Rc<u8>; } impl Out for u16 { type Out = Mutex<Cell<u8>>; }",
        "T, U, O",
        "T: Send + 'static, U: Send + Sync + 'static, O: Out",
        &[
            "Lamp<T>: Send",
            "Lamp<U>: Send",
            "Desk<u8>: Send",
            "Desk<u16>: Sync",
            "Desk<O>: Send",
            "Any<u8>: Send",
            "Boxed: Send",
            "Boxed: Sync",
            "Shared<'static, T>: Send",
            "Shared<'static, U>: Send",
            "Mutex<T>: Sync",
            "?RwLock<T>: Sync",
            "RwLock<U>: Sync",
            "HashMap<T, U>: Send",
            "HashMap<Rc<u8>, U>: Send",
            "RefCell<U>: Sync",
            "Arc<Mutex<T>>: Sync",
            "*mut u8: Send",
            "fn(Rc<u8>) -> Rc<u8>: Send",
            "?std::sync::mpsc::Sender<T>: Send",
            "Cell<T>: Unpin",
        ],
    );
}

#[test]
fn defaults_of_parameters() {
    compare(
        "pub trait Add<R: ?Sized = Self> { type Out; } pub struct Lamp<T, U = Vec<T>>(T, U); pub trait Tr {}
impl<T> Add for Lamp<T> { type Out = T; } impl<T, U> Add<U> for Vec<Lamp<T, U>> { type Out = Lamp<T>; }
impl<T: Add> Tr for T {} pub trait Low: Add {} pub trait Deep<A = u8, B = Lamp<A>> {} impl Deep for u8 {}",
        "T, L",
        "L: Low",
        &[
            "Lamp<T>: Add",
            "Lamp<T>: Add<Lamp<T, Vec<T>>>",
            "Lamp<T, u8>: Add",
            "Lamp<T>: Tr",
            "Lamp<T, T>: Tr",
            "<Lamp<T> as Add>::Out = T",
            "Vec<Lamp<T, u8>>: Add<u8>",
            "Vec<Lamp<T, u8>>: Tr",
            "L: Add<L>",
            "L: Tr",
            "L: Add<u8>",
            "u8: Deep<u8, Lamp<u8, Vec<u8>>>",
            "u8: Deep<u8, u8>",
        ],
    );
}

/// rustc takes both bounds as given. No type is like that, so nothing can call such code.
#[test]
fn bounds_that_no_type_keeps() {
    compare(
        "pub trait Shape { type Unit; } pub trait Dim {} impl Dim for u8 {}",
        "T",
        "T: Shape<Unit = u8> + Shape<Unit = u16>",
        &[
            "?T: Shape<Unit = u16>",
            "?<T as Shape>::Unit: Dim",
            "T: Shape",
        ],
    );
    compare(
        "pub trait Shape { type Unit; } pub trait Dim {} impl Dim for u8 {} pub trait Lamp: Shape<Unit = u8> {}",
        "T",
        "T: Shape<Unit = u8> + Lamp",
        &[
            "T: Shape<Unit = u8>",
            "T: Shape<Unit = u16>",
            "<T as Shape>::Unit = u8",
        ],
    );
}

/// What stands above `http::Far` can give a type more than its bounds say here. `generic-array` has `ArrayLength: Unsigned`,
/// where `Unsigned` of `typenum` is `Copy`.
#[test]
fn a_trait_outside_can_have_others_above_it() {
    let http = "pub trait Far: Copy + Iterator<Item = u8> {} pub trait Plain {}";
    let lib = "pub trait Near: http::Far {} pub trait Out { type Out: http::Far; type Plain; } pub trait Every { type Out; } \
               impl<T> Every for T { type Out = u16; }";
    compare_with(
        http,
        lib,
        "T, U, V, O",
        "T: Near, U: http::Far, V: Clone, O: Out, Vec<V>: http::Far",
        &[
            "?T: Clone",
            "?T: Iterator",
            "?U: Copy",
            "?U: Send",
            "?O::Out: Clone",
            "?Vec<V>: Copy",
            "T: Sized",
            "V: Copy",
            "O: Clone",
            "O::Plain: Clone",
            "Vec<O>: Copy",
            "V: Every",
            "<V as Every>::Out = u16",
        ],
    );
    compare_with(
        http,
        lib,
        "T, U",
        "T: Iterator + http::Far, U: Iterator + Clone",
        &[
            "?<T as Iterator>::Item = u8",
            "?T: Iterator<Item = u8>",
            "U: Iterator<Item = u8>",
        ],
    );
}

/// `tower` has `Service`, and only that says that its `Error` is `Sized`.
#[test]
fn what_a_trait_outside_promises() {
    compare_with(
        "pub trait Service { type Error; type Body: Iterator<Item = u8> + ?Sized; }",
        "pub trait Own { type Error; }",
        "T, O",
        "T: http::Service, O: Own",
        &[
            "?<T as http::Service>::Error: Sized",
            "?<T as http::Service>::Error: Clone",
            "?<T as http::Service>::Body: Iterator",
            "<O as Own>::Error: Sized",
            "<O as Own>::Error: Clone",
        ],
    );
}

/// As far as rustc goes, which is more than one stack has space for: each struct has the one before it as its field.
#[test]
fn a_question_goes_as_deep_as_in_rustc() {
    let chain = |count: usize| {
        let all = (1..=count).map(|at| {
            let before = at - 1;
            format!(
                "pub struct S{at}(pub S{before}); impl Shape for S{at} where S{before}: Shape {{}}\n"
            )
        });
        let first = "pub trait Shape {} pub struct S0(pub u8); impl Shape for S0 {}\n";
        std::iter::once(first.to_string())
            .chain(all)
            .collect::<String>()
    };
    let asked = ["S100: Shape", "S100: Send", "S40: Shape", "S100: Copy"];
    compare(&chain(100), "", "", &asked);
    // For rustc this is an error.
    let lib = chain(140) + "pub struct Ask0(S140, dyn Shape); pub struct Ask1(S140, dyn Send);";
    let (graph, trees) = parse(&lib);
    let impls = impls(&graph, &trees);
    for node in graph.defined_types() {
        if let TypeDefNode::Struct(node) = node
            && node.name.starts_with("Ask")
        {
            assert_eq!(answer(&impls, node, false), "open", "{}", node.name);
        }
    }
}

/// Each of these leads to the one before it. With a small limit the later ones end too early, and have to do so also if the
/// answer about the earlier ones is there already.
#[test]
fn an_answer_that_is_there_does_not_make_a_question_shorter() {
    compare(
        "pub trait Shape {} pub trait Every { type Out; } pub struct Wrap<T>(pub T); pub struct Pair<T, U>(pub T, pub U);
         impl Shape for u8 {} impl<T: Shape> Shape for Wrap<T> {}
         impl<T: Shape, U: Shape> Shape for Pair<T, U> {}
         impl Every for u8 { type Out = u16; } impl<T: Every> Every for Wrap<T> { type Out = Wrap<T::Out>; }",
        "T",
        "T: Shape",
        &[
            "Wrap<u8>: Shape",
            "Wrap<Wrap<u8>>: Shape",
            "Wrap<Wrap<Wrap<u8>>>: Shape",
            "Wrap<Wrap<Wrap<Wrap<u8>>>>: Shape",
            "Wrap<Wrap<Wrap<Wrap<Wrap<Wrap<u8>>>>>>: Shape",
            "Wrap<Wrap<Wrap<Wrap<Wrap<Wrap<Wrap<Wrap<Wrap<u8>>>>>>>>>: Shape",
            "Pair<Wrap<Wrap<Wrap<u8>>>, Wrap<Wrap<Wrap<Wrap<u8>>>>>: Shape",
            "Wrap<Wrap<T>>: Shape",
            "Wrap<Wrap<Wrap<Wrap<T>>>>: Shape",
            "Wrap<Wrap<Wrap<Wrap<u16>>>>: Shape",
            "<Wrap<Wrap<u8>> as Every>::Out = Wrap<Wrap<u16>>",
            "<Wrap<Wrap<Wrap<Wrap<u8>>>> as Every>::Out = Wrap<Wrap<Wrap<Wrap<u16>>>>",
            "<Wrap<Wrap<Wrap<Wrap<Wrap<Wrap<u8>>>>>> as Every>::Out = Wrap<Wrap<Wrap<Wrap<Wrap<Wrap<u16>>>>>>",
        ],
    );
}
