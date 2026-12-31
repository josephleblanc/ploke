//! What code sees of the packages that it depends on.

use std::path::Path;

use super::{
    super::{
        super::{ask, operation, ty},
        PackageRecords,
    },
    *,
};
use crate::parser::{KnownPackages, Unrecorded};

const BASE: &str = "
    pub struct Lamp;
    pub struct Wire;
    pub trait Glow { fn glow(&self) -> u8 { 1 } }
    impl Glow for Lamp {}
    impl Glow for u16 {}
    impl Lamp { pub fn wire(&self) -> Wire { Wire } }
    pub mod parts {
        pub struct Bulb;
        pub enum Colour { Red, Blue(u8) }
    }
    mod off;
    mod inner { pub struct Hidden; }
    pub fn hidden() -> inner::Hidden { loop {} }
    pub struct Bare(*const u8);
    pub struct Of<T>(T);
    impl core::ops::Index<u8> for Wire { type Output = u8; fn index(&self, _: u8) -> &u8 { &1 } }";
const MIDDLE: &str = "
    pub use lights::Lamp as Light;
    pub use lights::parts::*;
    pub use lights::Glow;
    pub use maker::*;
    pub trait Shine { fn shine(&self) -> u32; }
    impl Shine for Light { fn shine(&self) -> u32 { 1 } }
    pub struct Own;
    impl lights::Glow for Own {}
    pub fn bulb() -> Option<Bulb> { None }
    pub fn count(x: u8) -> gone::Count { loop {} }";
const NOISY: &str = "
    pub use gone::*;
    #[macro_export]
    macro_rules! quiet { () => {} }
    absent::make!();
    pub struct Loud;
    pub struct Raw(*const u8);
    pub trait Hum {}
    impl Loud { #[gone::swap] pub fn own(&self) -> u8 { 1 } }
    #[gone::swap] pub trait Dim: Clone { type Out: Clone; fn dim(&self) -> u8 { 1 } }
    #[gone::swap] pub type Same = Loud;";
/// All that it depends on is known, and that is nothing.
const STILL: &str = "
    absent::make!();
    pub struct Calm;";

/// Writes a package that depends on others in the same folder: `name`, or `name = other` for another name in the code.
fn write(folder: &Path, name: &str, uses: &[&str], text: &str) {
    let uses = uses.iter().map(|line| match line.split_once(" = ") {
        Some((name, package)) => {
            format!("{name} = {{ package = \"{package}\", path = \"../{package}\" }}\n")
        }
        None => format!("{line} = {{ path = \"../{line}\" }}\n"),
    });
    let mut uses: String = uses.collect();
    if text != STILL {
        uses += "gone = \"1\"\n";
    }
    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{uses}"
    );
    let root = folder.join(name);
    std::fs::create_dir_all(root.join("src")).expect("a folder");
    std::fs::write(root.join("Cargo.toml"), manifest).expect("a file");
    std::fs::write(root.join("src/lib.rs"), text).expect("a file");
}

/// As [`with_types`], in a package that depends on `base`, `middle`, `noisy` and `still`.
fn with_packages(library: &str, types: &[&str], ask: impl FnOnce(&Impls<'_>, &[Ty])) {
    with_packages_called(["noisy", "still"], library, types, ask);
}

/// `called`: the names of `noisy` and `still`.
fn with_packages_called(
    [noisy, still]: [&str; 2],
    library: &str,
    types: &[&str],
    ask: impl FnOnce(&Impls<'_>, &[Ty]),
) {
    let folder = tempfile::tempdir().expect("a folder");
    let folder = folder.path();
    write(folder, "base", &[], BASE);
    let off = "#![cfg(feature = \"off\")] impl crate::Glow for u32 {}";
    std::fs::write(folder.join("base/src/off.rs"), off).expect("a file");
    write(
        folder,
        "maker",
        &[],
        "#[proc_macro_derive(Make)] pub fn make() {}",
    );
    let manifest = folder.join("maker/Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("a file");
    std::fs::write(manifest, text + "[lib]\nproc-macro = true\n").expect("a file");
    write(folder, "middle", &["lights = base", "maker"], MIDDLE);
    write(folder, noisy, &[], NOISY);
    write(folder, still, &[], STILL);
    let asks = types.iter().enumerate();
    let asks = asks.map(|(at, ty)| format!("fn ask{at}(x: {ty}) {{}}\n"));
    let text = format!("{library}\n{}", asks.collect::<String>());
    write(folder, "top", &["base", "middle", noisy, still], &text);
    // Its tests use a package that depends on it.
    write(
        folder,
        "helper",
        &["top"],
        "pub use top::*; pub struct Held; pub trait Show {}",
    );
    let manifest = folder.join("top/Cargo.toml");
    let text = std::fs::read_to_string(&manifest).expect("a file");
    let more = "[dev-dependencies]\nhelper = { path = \"../helper\" }\n";
    std::fs::write(manifest, text + more).expect("a file");

    let mut output = try_run_phases_and_merge(&folder.join("top")).expect("a package");
    let graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    let context = graph.crate_context.as_ref().expect("a context");
    let packages = KnownPackages::in_home(folder.join("cargo"));
    let std = StdRecord(SMALL.0.clone());
    let mut records = PackageRecords::new(&packages, context, Some(std));
    let known = records.known_to(context).expect("records");
    for missing in records.missing() {
        assert_eq!(&missing.name, "gone");
        assert_eq!(missing.why, Unrecorded::NotOnDisk);
    }
    let made: Vec<_> = records.counts().map(|(name, ..)| name).collect();
    assert_eq!(made.len(), 7, "{made:?}");

    let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let impls = member.impls_with(&[], &known).expect("impls").remove(0);
    let types = (0..types.len()).map(|at| {
        let mut nodes = graph.functions().iter();
        let node = nodes.find(|node| node.name == format!("ask{at}"));
        let node = node.expect("the question");
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        let ty = node.parameters[0].type_id;
        impls.type_at(&site, ty).expect("a type")
    });
    let types: Vec<_> = types.collect();
    ask(&impls, &types);
}

#[test]
fn a_type_is_the_same_by_each_name() {
    let types = [
        "base::Lamp",
        "middle::Light",
        "middle::Bulb",
        "middle::Colour",
        "Bulb",
        "noisy::Loud",
        "gone::Thing",
        "noisy::Thing",
        "u8",
    ];
    with_packages("use middle::*;", &types, |impls, types| {
        let found: Vec<_> = types.iter().map(|ty| impls.text(ty)).collect();
        let expected = [
            "base::Lamp",
            "base::Lamp",
            "base::parts::Bulb",
            "base::parts::Colour",
            "base::parts::Bulb",
            "noisy::Loud",
            "gone::Thing",
            "noisy::Thing",
            // `middle` has no `u8` of its own.
            "u8",
        ];
        assert_eq!(found, expected);
        assert_eq!(types[0], types[1]);
        // It can come from `gone`, so nobody knows it.
        assert!(matches!(types[7], Ty::Outside { .. }));
    });
}

#[test]
fn an_impl_counts_wherever_it_is() {
    let library = "
        pub struct Mine;
        impl middle::Glow for Mine {}
        fn both() where base::Lamp: middle::Shine {}
        fn other() where middle::Own: base::Glow {}
        fn mine() where Mine: base::Glow {}
        fn number() where u16: middle::Glow {}
        fn none() where middle::Own: middle::Shine {}
        fn no_number() where u8: middle::Glow {}
        fn off() where u32: middle::Glow {}
        fn noisy() where noisy::Loud: base::Glow {}
        fn unread() where base::Lamp: gone::Blink {}";
    with_packages(library, &[], |impls, _| {
        let holds = |name: &str| {
            let own = impls.functions.values().find(|node| node.name == name);
            let site = impls.site(CodeOwner::Function(own.expect("a function").id));
            let site = site.expect("a site");
            let goals = site.known();
            impls.hold(&[], goals).expect("an answer")
        };
        for name in ["both", "other", "mine", "number"] {
            assert_eq!(holds(name), Ok(true), "{name}");
        }
        for name in ["none", "no_number", "off"] {
            assert_eq!(holds(name), Ok(false), "{name}");
        }
        let because = |name: &str| {
            let doubts = holds(name).expect_err(name);
            let doubts = doubts.iter().map(|doubt| impls.reason(doubt));
            doubts.collect::<Vec<_>>()
        };
        assert_eq!(because("noisy"), ["macro call absent::make! in noisy"]);
        assert_eq!(because("unread"), ["trait gone::Blink"]);
    });
}

/// Whether what the function `name` asks for holds, or why nobody knows.
fn answer_of(impls: &Impls<'_>, name: &str) -> Result<bool, String> {
    let own = impls.functions.values().find(|node| node.name == name);
    let site = impls.site(CodeOwner::Function(own.expect("a function").id));
    let site = site.expect("a site");
    let answer = impls.hold(&[], site.known()).expect("an answer");
    answer.map_err(|doubts| {
        let reasons = doubts.iter().map(|doubt| impls.reason(doubt));
        reasons.collect::<Vec<_>>().join(", ")
    })
}

/// An impl can be in the package of the type only if that depends on the package of the trait. The numbers of the packages
/// follow their names, and say nothing of that.
#[test]
fn what_a_package_can_name_does_not_follow_its_name() {
    for [noisy, still] in [["noisy", "still"], ["a_noisy", "a_still"]] {
        let library = format!(
            "
            fn below() where {noisy}::Loud: base::Glow {{}}
            fn none() where {still}::Calm: base::Glow {{}}
            fn of_std() where {still}::Calm: Clone {{}}"
        );
        with_packages_called([noisy, still], &library, &[], |impls, _| {
            let answers = ["below", "none", "of_std"].map(|name| answer_of(impls, name));
            let of = |package: &str| Err(format!("macro call absent::make! in {package}"));
            assert_eq!(answers, [of(noisy), Ok(false), of(still)]);
        });
    }
}

#[test]
fn a_method_of_another_package_is_found() {
    let types = [
        "middle::Light",
        "&base::Lamp",
        "Box<middle::Own>",
        "middle::Own",
        "noisy::Loud",
    ];
    let names = ["glow", "wire", "glow", "shine", "loud"];
    // `Make` is only a macro.
    with_packages(
        "use middle::{Glow, Make, Shine};",
        &types,
        |impls, types| {
            let expected = [
                "u8",
                "base::Wire",
                "u8",
                "nothing",
                "? macro call absent::make! in noisy",
            ];
            assert_eq!(given(impls, types, &names), expected);
        },
    );
}

/// What an item says that an attribute macro gets is open in the record of its package too.
#[test]
fn what_an_attribute_macro_gets_is_open_in_another_package() {
    let types = ["noisy::Same", "noisy::Loud"];
    with_packages("", &types, |impls, types| {
        assert!(matches!(types[0], Ty::Open(_)), "{:?}", types[0]);
        let found = given(impls, &types[1..], &["own"]);
        assert!(found[0].starts_with('?'), "{found:?}");
    });
}

/// rustc takes this, and only inside of the impl.
#[test]
fn the_trait_of_an_impl_is_imported_in_it() {
    let library = "
        mod far { pub trait Far { fn far(&self) -> u8; } }
        impl far::Far for base::Lamp { fn far(&self) -> u8 { 1 } }
        impl far::Far for u8 { fn far(&self) -> u8 { base::Lamp.far() } }";
    with_packages(library, &["base::Lamp"], |impls, types| {
        assert_eq!(given(impls, types, &["far"]), ["nothing"]);
        let nodes = impls.links.impl_nodes.values();
        let mut sites = nodes.flat_map(|node| &node.methods).map(|node| {
            let site = impls.site(CodeOwner::Method(node.id));
            site.expect("a site")
        });
        let site = sites.find(|site| impls.self_type(site) == Some(&Ty::Builtin("u8")));
        let found = impls.method(&site.expect("an impl"), &types[0], "far", &[]);
        let Answer::All(found) = found.expect("an answer") else {
            panic!("the method is not found");
        };
        assert!(found.meant().is_some());
    });
}

/// In the tests of `top`, `helper::Mine` is `Mine`. As long as nobody says so, the answer is open.
#[test]
fn a_package_below_its_own_tests_is_open() {
    let library = "
        pub struct Mine;
        pub trait Far { fn far(&self) -> u8; }
        impl Far for Mine { fn far(&self) -> u8 { 1 } }";
    with_packages(library, &["Mine", "helper::Mine"], |impls, types| {
        let expected = [
            "u8",
            "? package top, which is also a dependency of its tests",
        ];
        assert_eq!(given(impls, types, &["far", "far"]), expected);
    });
    // `helper` can have `impl Far for Held`.
    let library = "pub trait Far {} pub struct Mine; fn held() where helper::Held: Far {} fn shown() where Mine: helper::Show {} fn other() where helper::Held: base::Glow {}";
    with_packages(library, &[], |impls, _| {
        let expected = "package helper, which depends on the package itself";
        assert_eq!(answer_of(impls, "held"), Err(expected.to_string()));
        assert_eq!(answer_of(impls, "shown"), Err(expected.to_string()));
        assert_eq!(answer_of(impls, "other"), Ok(false));
    });
}

/// Asks each `Type: Trait` of `asked`, in a package that has `library` besides.
fn answers_in(library: &str, asked: &[&str]) -> Vec<(String, Result<bool, String>)> {
    let asks = asked.iter().enumerate();
    let asks = asks.map(|(at, goal)| format!("fn goal{at}() where {goal} {{}}\n"));
    let library = format!("{library}\n{}", asks.collect::<String>());
    let mut found = Vec::new();
    with_packages(&library, &[], |impls, _| {
        let answers = asked.iter().enumerate();
        let answers =
            answers.map(|(at, goal)| (goal.to_string(), answer_of(impls, &format!("goal{at}"))));
        found = answers.collect();
    });
    found
}

#[track_caller]
fn check_answers(library: &str, asked: &[(&str, Result<bool, &str>)]) {
    let goals: Vec<_> = asked.iter().map(|(goal, _)| *goal).collect();
    let expected = asked.iter().map(|(goal, answer)| {
        let answer = answer.map_err(str::to_string);
        (goal.to_string(), answer)
    });
    assert_eq!(answers_in(library, &goals), expected.collect::<Vec<_>>());
}

/// An impl can be in the package of a type in its header, and `&`, `Box` and `Pin` count as what is in them. Of a `Box` that
/// is its first argument, and not the allocator (`OrphanChecker::visit_ty` in `rustc_next_trait_solver/src/coherence.rs`).
#[test]
fn an_unread_impl_of_our_package_can_be_for_a_box_of_our_type() {
    let library = "
        use std::ops::Index;
        absent::make!();
        pub struct Lamp;
        pub trait Shape {}";
    let open = Err("macro call");
    let asked = [
        ("Lamp: Index<u8>", open),
        ("&'static Lamp: Index<u8>", open),
        ("Box<Lamp>: Index<u8>", open),
        ("&'static Box<&'static Lamp>: Index<u8>", open),
        ("Box<dyn Shape>: Index<u8>", open),
        ("u8: Index<Box<Lamp>>", open),
        ("Vec<Lamp>: Index<u8>", Ok(false)),
        ("Box<Vec<Lamp>>: Index<u8>", Ok(false)),
        ("Box<u8>: Index<u8>", Ok(false)),
        ("Box<u8, Lamp>: Index<u8>", Ok(false)),
    ];
    check_answers(library, &asked);
}

/// A derive on a type can write an impl for a `Box` of it too.
#[test]
fn a_derive_that_nobody_read_can_write_an_impl_for_a_box_of_the_type() {
    let library = "
        use std::ops::Index;
        #[derive(gone::Make)] pub struct Lamp;
        pub struct Desk;";
    let open = Err("macro call");
    let asked = [
        ("Lamp: Index<u8>", open),
        ("Box<Lamp>: Index<u8>", open),
        ("u8: Index<Lamp>", open),
        ("Vec<Lamp>: Index<u8>", Ok(false)),
        ("Box<Desk>: Index<u8>", Ok(false)),
    ];
    check_answers(library, &asked);
}

/// The same question for a type of another package: is there something unread in a package that can have the impl?
#[test]
fn an_unread_impl_of_another_package_can_be_for_its_type() {
    let library = "use std::ops::Index; pub struct Mine;";
    let open = Err("macro call absent::make! in noisy");
    let of_still = Err("macro call absent::make! in still");
    let asked = [
        ("noisy::Loud: Index<u8>", open),
        ("Box<noisy::Loud>: Index<u8>", open),
        ("u8: Index<noisy::Loud>", open),
        ("dyn noisy::Hum: Index<u8>", open),
        ("Vec<noisy::Loud>: Index<u8>", Ok(false)),
        // `Of` is in `base`, which has no such impl, and `noisy` may not write one.
        ("base::Of<noisy::Loud>: base::Glow", Ok(false)),
        // `still` cannot name `Mine`, and an impl for each type may only be in the package of the trait. `noisy` depends on
        // `gone`, and nobody knows on what that depends.
        ("Mine: Index<still::Calm>", Ok(false)),
        ("Mine: Index<noisy::Loud>", open),
        ("still::Calm: Index<Mine>", of_still),
        ("noisy::Loud: Index<Mine>", open),
        ("base::Bare: Index<u8>", Ok(false)),
    ];
    check_answers(library, &asked);
}

/// Whether a type of another package is `Send` can be said by an unread impl beside it. Only the package of the type can have
/// one, and only for the type itself, not for `dyn` or what is around it (E0117, E0321).
#[test]
fn an_unread_impl_beside_a_type_can_say_whether_it_is_send() {
    let library = "
        use std::ops::Index;
        absent::make!();
        pub trait Shape {}
        pub struct Raw(*const u8);
        pub struct Held(noisy::Raw);
        pub struct Sent(*const u8);
        unsafe impl Send for Sent {}";
    let ours = Err("macro call");
    let theirs = Err("macro call absent::make! in noisy");
    let asked = [
        ("noisy::Raw: Send", theirs),
        ("Option<noisy::Raw>: Send", theirs),
        ("(noisy::Raw, u8): Send", theirs),
        ("base::Bare: Send", Ok(false)),
        ("base::Lamp: Send", Ok(true)),
        ("Raw: Send", ours),
        ("dyn Shape: Send", Ok(false)),
        ("*const Raw: Send", Ok(false)),
        ("Sent: Send", Ok(true)),
        // What is around the type is asked by its parts, and here these are known.
        ("(Sent, Sent): Send", Ok(true)),
        ("Option<Sent>: Send", Ok(true)),
    ];
    check_answers(library, &asked);
    let library = "pub struct Held(noisy::Raw); pub struct Bare(base::Bare);";
    let asked = [("Held: Send", theirs), ("Bare: Send", Ok(false))];
    check_answers(library, &asked);
}

/// `Drop` can be in the package of the type only (E0117), and may not have been read.
#[test]
fn an_unread_drop_of_another_package_is_a_gap() {
    let types = ["noisy::Loud", "base::Lamp", "Option<noisy::Loud>"];
    with_packages("", &types, |impls, types| {
        let own = impls.functions.values().find(|node| node.name == "ask0");
        let site = impls.site(CodeOwner::Function(own.expect("a function").id));
        let site = site.expect("a site");
        let gaps = types.iter().map(|ty| {
            let found = impls.drops(&site, ty).expect("an answer");
            let gaps = match &found {
                Answer::All(_) => &[][..],
                Answer::AtLeast(some) => some.gaps(),
            };
            gaps.iter().map(|gap| impls.reason(gap)).collect::<Vec<_>>()
        });
        let of_noisy = vec!["macro call absent::make! in noisy".to_string()];
        assert_eq!(
            gaps.collect::<Vec<_>>(),
            [of_noisy.clone(), vec![], of_noisy]
        );
    });
}

/// What `T` is by the question that the function `goal` asks, and else why nobody knows. The site is that of `empty`, which has
/// no bounds.
fn value_in(impls: &Impls<'_>) -> Result<String, String> {
    let own = impls.functions.values().find(|node| node.name == "goal");
    let site = impls.site(CodeOwner::Function(own.expect("a function").id));
    let site = site.expect("a site");
    let is_param = |leaf: ty::Leaf<'_>| match leaf {
        ty::Leaf::Param(_) => Some(Arg::Type(Ty::Var(0))),
        _ => None,
    };
    let goal = site.known().last().expect("the goal").replace(&is_param);
    let own = impls.functions.values().find(|node| node.name == "empty");
    let site = impls.site(CodeOwner::Function(own.expect("a function").id));
    let reply = impls.ask(&site.expect("a site"), &goal, &[ask::VarKind::Any]);
    let reply = reply.expect("an answer");
    match &reply.values[..] {
        [Some(Arg::Type(value))] => Ok(impls.text(value)),
        _ => Err(match &reply.holds {
            ask::Holds::Maybe { doubts, .. } => {
                let doubts = doubts.iter().map(|doubt| impls.reason(doubt));
                doubts.collect::<Vec<_>>().join(", ")
            }
            _ => "no value".to_string(),
        }),
    }
}

/// The only impl that is known gives an unknown its value only if no other one can be hidden.
#[test]
fn an_unknown_in_a_box_gets_no_value_beside_an_unread_impl() {
    let library = "
        use std::ops::Index;
        fn empty() {}
        pub struct Lamp;
        impl Index<u8> for Box<Lamp> { type Output = u8; fn index(&self, _: u8) -> &u8 { &1 } }
        fn goal<T>() where Box<T>: Index<u8> {}";
    with_types("2021", library, &[], |impls, _| {
        assert_eq!(value_in(impls).as_deref(), Ok("Lamp"));
    });
    let library = format!("{library} absent::make!();");
    with_types("2021", &library, &[], |impls, _| {
        assert_eq!(value_in(impls), Err("macro call".to_string()));
    });
}

/// `*x` of a `Box` is part of the language, whatever its allocator is, and calls nothing.
#[test]
fn a_box_with_its_allocator_is_opened_by_the_language() {
    let library = "absent::make!(); pub struct Lamp;";
    with_packages(library, &["Box<Lamp>", "Lamp"], |impls, types| {
        let own = impls.functions.values().find(|node| node.name == "ask0");
        let site = impls.site(CodeOwner::Function(own.expect("a function").id));
        let site = site.expect("a site");
        for is_written in [false, true] {
            let deref = operation::Operation::Deref { is_written };
            let found = impls.operation(&site, &types[0], deref).expect("an answer");
            assert_eq!(found.runs, Answer::All(Vec::new()));
            assert_eq!(found.ty, Answer::All(types[1].clone()));
        }
    });
}

/// Another package can have an impl with a type of its own where the unknown stands, if it can name what stands before that.
#[test]
fn an_unknown_argument_gets_no_value_beside_an_unread_impl_of_another_package() {
    let library = "
        use std::ops::Index;
        fn empty() {}
        fn goal<T>() where base::Wire: Index<T> {}";
    with_packages(library, &[], |impls, _| {
        let of_noisy = "macro call absent::make! in noisy";
        assert_eq!(value_in(impls), Err(of_noisy.to_string()));
    });
}
