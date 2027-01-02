//! The files in `small` have items as they are declared in the standard library. So rustc can judge what ploke makes of
//! them with the real one.

use std::{
    process::Command,
    sync::{Arc, LazyLock},
};

use ploke_core::Answer;
use ploke_mbe::Edition;

use super::super::{
    CodeOwner, Doubt, FieldLookup, Impls, Member, Method, MethodName, Operation, OutsideLinks,
    OutsideMethod, StdRecord, Ty,
    args::{ConstText, Literal, ParamKind, WrittenArg},
    methods::{Declared, Runs},
    solve::Solver,
    ty::{Arg, OpenId, PackageId, TypeKey},
};
use super::{Home, KnownType, Record, Unfit, file::READER, known};
use crate::resolve::type_resolution_v2::bodies::{Around, BodyReport, resolve_bodies};
use crate::{
    parser::{
        ParsedCodeGraph,
        graph::GraphAccess,
        std_source::{LINKED, StdSource, StdVersion, UsedStd, small::PACKAGES, tests::small},
    },
    try_run_phases_and_merge,
};

mod closures;
mod given;
mod in_folder;
mod itself;
mod packages;
mod process;
mod quiet;
mod steps;
mod traits_in_scope;
pub(in crate::resolve) mod whole;

fn small_source() -> (tempfile::TempDir, StdSource) {
    small(&PACKAGES)
}

static SMALL: LazyLock<Arc<StdRecord>> = LazyLock::new(|| {
    let (_folder, source) = small_source();
    record_of(&source)
});

/// As if the package had been read with `record`.
pub(in crate::resolve) fn read_with(graph: &mut ParsedCodeGraph, record: &Arc<StdRecord>) {
    let context = graph.crate_context.as_mut().expect("a context");
    context.used.std = Some(UsedStd {
        version: StdVersion {
            release: "1.101.0".into(),
            commit: "abc".into(),
            target: "x".into(),
        },
        record: record.clone(),
    });
}

fn record_of(source: &StdSource) -> Arc<StdRecord> {
    let names = source.packages().expect("the manifest of `std`");
    // One that the reader takes in, and that is not in `small`, would change files without giving them another name.
    let linked = names.iter().filter(|name| LINKED.contains(name));
    assert_eq!(linked.count(), LINKED.len(), "{names:?}");
    let packages = names.into_iter().map(|name| {
        let package = source.read(name);
        package.unwrap_or_else(|error| panic!("{error}")).output
    });
    let packages: Vec<_> = packages.collect();
    let sources = packages.iter().map(|output| {
        let graph = output.merged_graph.as_ref().expect("a graph");
        (graph, &output.module_trees[..])
    });
    let sources: Vec<_> = sources.collect();
    Arc::new(StdRecord::of(&sources).unwrap_or_else(|error| panic!("{error}")))
}

/// Reads `library` with `fn askN(x: Type) {}` for each of `types`, and hands over the impls with the type of each `x`.
fn with_types(edition: &str, library: &str, types: &[&str], ask: impl FnOnce(&Impls<'_>, &[Ty])) {
    with_types_and((edition, &SMALL), library, types, ask);
}

fn with_types_and(
    (edition, record): (&str, &Arc<StdRecord>),
    library: &str,
    types: &[&str],
    ask: impl FnOnce(&Impls<'_>, &[Ty]),
) {
    with_code((edition, record), library, types, |impls, types, _| {
        ask(impls, types)
    });
}

/// The same with what the code of `library` names.
fn with_code(
    (edition, record): (&str, &Arc<StdRecord>),
    library: &str,
    types: &[&str],
    ask: impl FnOnce(&Impls<'_>, &[Ty], &dyn Fn(&mut dyn FnMut(&BodyReport<'_>))),
) {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join("src")).expect("a folder");
    let manifest = format!(
        "[package]\nname = \"ask\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n[dependencies]\nother = \"1\"\nhashbrown = \"0.15\""
    );
    std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("a file");
    let asks = types.iter().enumerate();
    let asks = asks.map(|(at, ty)| format!("fn ask{at}(x: {ty}) {{}}\n"));
    let text = format!("{library}\n{}", asks.collect::<String>());
    std::fs::write(folder.path().join("src/lib.rs"), text).expect("a file");
    let mut output = try_run_phases_and_merge(folder.path()).expect("a package");
    let mut graph = output.extract_merged_graph().expect("a graph");
    let trees = output.extract_module_trees();
    read_with(&mut graph, record);
    let member = Member::read(&graph, &trees, OutsideLinks::default()).expect("a package");
    let impls = member.impls(&[]).expect("impls").remove(0);
    let types = (0..types.len()).map(|at| {
        let mut nodes = graph.functions().iter();
        let node = nodes.find(|node| node.name == format!("ask{at}"));
        let node = node.expect("the question");
        let site = impls.site(CodeOwner::Function(node.id)).expect("a site");
        impls
            .type_at(&site, node.parameters[0].type_id)
            .expect("a type")
    });
    let types: Vec<_> = types.collect();
    ask(&impls, &types, &|each| {
        let around = Around {
            members: &[],
            lookup: &|_| None,
        };
        let code = resolve_bodies(&member, &graph.graph.codes, &trees, around);
        code.expect("the code").bodies.iter().for_each(each);
    });
}

/// What `x.name()` gives for the type of each `ask`, or why that is not known.
fn given<'q>(
    impls: &Impls<'_>,
    types: &[Ty],
    names: &[impl Into<MethodName<'q>> + Copy],
) -> Vec<String> {
    let functions: Vec<_> = impls.functions.values().collect();
    let answers = types.iter().zip(names).enumerate().map(|(at, (ty, name))| {
        let own = functions
            .iter()
            .find(|node| node.name == format!("ask{at}"));
        let site = impls.site(CodeOwner::Function(own.expect("the question").id));
        let found = impls.method(&site.expect("a site"), ty, *name, &[]);
        match found.expect("an answer") {
            Answer::All(all) => {
                let of_std = all.outside.as_ref();
                let of_std = of_std.and_then(|OutsideMethod { one, .. }| one.as_deref());
                match of_std.or(all.one()) {
                    Some(one) => impls.text(&one.output),
                    None => format!("one of several: {all:?}"),
                }
            }
            Answer::AtLeast(some) => match some.gaps() {
                [Doubt::NothingFits] => "nothing".to_string(),
                gaps => {
                    let gaps = gaps.iter().map(|gap| impls.reason(gap));
                    format!("? {}", gaps.collect::<Vec<_>>().join(", "))
                }
            },
        }
    });
    answers.collect()
}

/// Each line is `Type . method = what it gives`. For `nothing`, rustc has to refuse the call.
#[track_caller]
fn check(edition: &str, library: &str, lines: &[&str]) {
    let lines = lines.iter().map(|line| {
        let (ty, rest) = line.split_once(" . ").expect("a method");
        let (name, answer) = rest.split_once(" = ").expect("an answer");
        (ty, name, answer)
    });
    let lines: Vec<_> = lines.collect();
    let types: Vec<_> = lines.iter().map(|(ty, _, _)| *ty).collect();
    let names: Vec<_> = lines.iter().map(|(_, name, _)| *name).collect();
    with_types(edition, library, &types, |impls, types| {
        let found = given(impls, types, &names);
        let expected: Vec<_> = lines.iter().map(|(_, _, answer)| *answer).collect();
        assert_eq!(found, expected);
    });

    let mut text = format!("#![allow(warnings)]\n{library}\n");
    let first = text.lines().count();
    for (at, (ty, name, answer)) in lines.iter().enumerate() {
        // Stable code cannot name the allocator.
        let answer = answer.replace(", std::alloc::Global>", ">");
        let answer = if answer == "nothing" { "_" } else { &answer };
        text += &format!("fn ask{at}(mut x: {ty}) {{ let _: {answer} = x.{name}(); }}\n");
    }
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("lib.rs");
    std::fs::write(&file, text).expect("a file");
    let done = Command::new("rustc")
        .arg(format!("--edition={edition}"))
        .args([
            "--crate-type=lib",
            "--emit=metadata",
            "--error-format=short",
        ])
        .arg("--out-dir")
        .args([folder.path(), &file])
        .output()
        .expect("rustc runs");
    let errors = String::from_utf8_lossy(&done.stderr);
    for (at, (ty, name, answer)) in lines.iter().enumerate() {
        let line = format!("lib.rs:{}:", first + at + 1);
        let is_refused = errors.lines().any(|error| error.contains(&line));
        assert_eq!(is_refused, *answer == "nothing", "{ty} . {name}\n{errors}");
    }
}

#[test]
fn methods_of_std_are_found_with_what_they_give() {
    check(
        "2021",
        "",
        &[
            "Vec<u8> . len = usize",
            "Vec<u8> . first = std::option::Option<&u8>",
            "Vec<u8> . iter = std::slice::Iter<u8>",
            "Vec<Option<u8>> . pop = std::option::Option<std::option::Option<u8>>",
            "Vec<u8> . into_iter = std::vec::IntoIter<u8, std::alloc::Global>",
            "&Vec<u8> . into_iter = std::slice::Iter<u8>",
            "[u16; 3] . into_iter = std::array::IntoIter<u16, 3>",
            "&[u16; 3] . into_iter = std::slice::Iter<u16>",
            "[u16; 3] . len = usize",
            "Box<[u8]> . into_vec = std::vec::Vec<u8, std::alloc::Global>",
            "Box<Vec<u8>> . pop = std::option::Option<u8>",
            "Box<dyn Iterator<Item = u8>> . next = std::option::Option<u8>",
            "Option<Vec<u8>> . as_deref = std::option::Option<&[u8]>",
            "Option<Box<Vec<u8>>> . as_deref = std::option::Option<&std::vec::Vec<u8, std::alloc::Global>>",
            "Option<&u8> . cloned = std::option::Option<u8>",
            "Option<u8> . cloned = nothing",
            "Result<u8, &'static str> . as_ref = std::result::Result<&u8, &&str>",
            "std::slice::Iter<'static, u8> . enumerate = std::iter::Enumerate<std::slice::Iter<u8>>",
            "std::iter::Enumerate<std::slice::Iter<'static, u8>> . next = std::option::Option<(usize, &u8)>",
            "&mut std::ops::Range<usize> . rev = std::iter::Rev<&mut std::ops::Range<usize>>",
            "&'static str . trim = &str",
            "u8 . leading_zeros = u32",
            "std::process::Command . spawn = std::result::Result<std::process::Child, std::io::Error>",
            "&&&std::path::Path . exists = bool",
        ],
    );
}

/// rustc looks at the output of a method that is in no trait, and at which traits the prelude of the edition has.
#[test]
fn methods_that_the_type_does_not_have() {
    let lines = [
        "Option<u8> . as_deref = nothing",
        "&'static str . clone = &str",
        "std::ptr::NonNull<str> . clone = std::ptr::NonNull<str>",
        "std::future::Ready<u8> . into_future = nothing",
    ];
    check("2021", "", &lines);
    let line = "std::future::Ready<u8> . into_future = std::future::Ready<u8>";
    check("2024", "", &[line]);
}

/// The code compiles, so a trait of another package has no method for the same place. But `len(self)` in it would come
/// before `len(&self)`.
#[test]
fn a_trait_that_is_not_read_does_not_hide_the_method() {
    let library = "use other::Shape;";
    let types = ["std::ops::Range<usize>", "Vec<u8>", "Vec<u8>"];
    with_types("2021", library, &types, |impls, types| {
        let found = given(impls, types, &["enumerate", "len", "missing"]);
        let first = "std::iter::Enumerate<std::ops::Range<usize>>";
        assert_eq!(found[..2], [first, "? methods of other::Shape"]);
        assert!(
            found[2].contains(r#"traits: [["other", "Shape"]]"#),
            "{found:?}"
        );
    });
}

/// The method that a feature gives comes last, and private ones never.
#[test]
fn methods_behind_a_feature_and_private_ones() {
    let library = "pub trait Extra: Iterator + Sized { fn intersperse(self) -> char { 'x' } }\nimpl<I: Iterator> Extra for I {}\n\
        pub trait Hidden { fn hidden(&self) -> char { 'x' } }\nimpl<T> Hidden for Option<T> {}";
    check(
        "2021",
        library,
        &[
            "std::ops::Range<usize> . intersperse = char",
            "Option<u8> . hidden = char",
            "Option<u8> . is_none_at_all = nothing",
        ],
    );
    with_types("2021", "", &["Option<u8>"], |impls, types| {
        assert_eq!(given(impls, types, &["flatten_all"]), ["u8"]);
    });
    let library = "#![feature(iter_intersperse)]\npub trait Extra: Iterator + Sized { fn intersperse(self) -> char { 'x' } }\nimpl<I: Iterator> Extra for I {}";
    with_types(
        "2021",
        library,
        &["std::ops::Range<usize>"],
        |impls, types| {
            let found = given(impls, types, &["intersperse"]).remove(0);
            assert!(found.starts_with("one of several"), "{found}");
        },
    );
}

/// Before edition 2021 `array.into_iter()` gives references, and before 2024 `boxed_slice.into_iter()` does.
#[test]
fn into_iter_depends_on_the_edition() {
    let array = "[u16; 3] . into_iter = std::slice::Iter<u16>";
    check("2018", "", &[array]);
    let boxed = "Box<[u8]> . into_iter = std::slice::Iter<u8>";
    for edition in ["2018", "2021"] {
        check(edition, "", &[boxed]);
    }
}

/// Bodies are done in parallel and share answers. The one about `x.go()` is not another one if a body has asked before in
/// its own way whether the type is `Sized`.
#[test]
fn an_answer_does_not_depend_on_who_asked_before() {
    let library = "pub struct Cup<T>(T);\nimpl<T> Cup<T> { pub fn go(&self) -> u8 { 0 } }";
    let mut answers = Vec::new();
    for is_asked in [false, true] {
        with_types("2021", library, &["Cup<other::Tea>"], |impls, types| {
            let mut functions = impls.functions.values();
            let own = functions.find(|node| node.name == "ask0");
            let own = CodeOwner::Function(own.expect("the question").id);
            let site = impls.site(own).expect("a site");
            let Ty::Item(_, args) = &types[0] else {
                panic!("{types:?}");
            };
            let [Arg::Type(tea)] = &args[..] else {
                panic!("{types:?}");
            };
            if is_asked {
                let goal = impls.goal_of_std(tea.clone(), "marker::Sized", Vec::new());
                impls.ask(&site, &goal, &[]).expect("an answer");
            }
            let found = impls.method(&site, &types[0], "go", &[]);
            answers.push(found.expect("an answer"));
        });
    }
    assert_eq!(answers[0], answers[1]);
}

/// The edition is that of the macro that has written `into_iter`, if one has. rustc 1.101 says the same for a macro of a
/// package of the other edition.
#[test]
fn into_iter_depends_on_the_edition_of_its_author() {
    let (array, slice) = ("std::array::IntoIter<u16, 3>", "std::slice::Iter<u16>");
    for (package, author, expected) in [
        ("2021", None, array),
        ("2021", Some(Edition::E2018), slice),
        ("2018", None, slice),
        ("2018", Some(Edition::E2021), array),
    ] {
        with_types(package, "", &["[u16; 3]"], |impls, types| {
            let name = MethodName {
                text: "into_iter",
                edition: author,
            };
            assert_eq!(given(impls, types, &[name]), [expected]);
        });
    }
}

#[test]
fn types_and_traits_of_the_package_meet_those_of_std() {
    let library = "pub struct Lamp(Vec<u8>);\nimpl std::ops::Deref for Lamp { type Target = Vec<u8>; fn deref(&self) -> &Vec<u8> { &self.0 } }\n\
        impl std::ops::Index<char> for Lamp { type Output = u16; fn index(&self, _: char) -> &u16 { loop {} } }\n\
        pub struct Lights;\nimpl Iterator for Lights { type Item = Lamp; fn next(&mut self) -> Option<Lamp> { None } }";
    check(
        "2021",
        library,
        &[
            "Lamp . len = usize",
            "Lamp . first = std::option::Option<&u8>",
            "Lights . next = std::option::Option<Lamp>",
            "Lights . enumerate = std::iter::Enumerate<Lights>",
            "std::iter::Enumerate<Lights> . next = std::option::Option<(usize, Lamp)>",
            "Vec<Lamp> . first = std::option::Option<&Lamp>",
            "Lamp . missing = nothing",
        ],
    );
}

#[test]
fn associated_types_and_public_fields_have_values() {
    let types = [
        "<Vec<u8> as IntoIterator>::Item",
        "<Vec<u8> as IntoIterator>::IntoIter",
        "<Vec<u8> as std::ops::Deref>::Target",
        "<[u8] as std::ops::Index<usize>>::Output",
        "<std::ops::Range<usize> as Iterator>::Item",
        "<bool as std::str::FromStr>::Err",
        "std::io::Result<u8>",
    ];
    with_types("2021", "", &types, |impls, types| {
        let found = types
            .iter()
            .map(|ty| Solver::new(impls, &[]).normal(ty).expect("a type"));
        let found: Vec<_> = found.map(|ty| impls.text(&ty)).collect();
        let expected = [
            "u8",
            "std::vec::IntoIter<u8, std::alloc::Global>",
            "[u8]",
            "u8",
            "usize",
            "std::str::ParseBoolError",
            "std::result::Result<u8, std::io::Error>",
        ];
        assert_eq!(found, expected);
    });
    let types = ["std::ops::Range<u8>", "std::process::Child"];
    with_types("2021", "", &types, |impls, types| {
        let own = impls.functions.values().next().expect("a question");
        let site = impls.site(CodeOwner::Function(own.id)).expect("a site");
        let field = |at: usize, name: &str| match impls.field(&site, &types[at], name) {
            Ok(FieldLookup::One { ty, .. }) => impls.text(&ty),
            other => format!("{other:?}"),
        };
        assert_eq!([field(0, "end"), field(1, "id")], ["u8", "u32"]);
        assert!(field(1, "handle").contains("NothingFits"));
    });
}

/// Nobody writes these impls, so ploke must not say that there is none.
#[test]
fn traits_with_impls_of_the_compiler_stay_open() {
    let library = "#[derive(PartialEq)] pub struct Lamp;\npub fn asks<T>() where Lamp: std::marker::StructuralPartialEq {}\n\
        pub fn tells<T>() where Lamp: std::clone::Clone {}";
    with_types("2021", library, &[], |impls, _| {
        let holds = |name: &str| {
            let own = impls.functions.values().find(|node| node.name == name);
            let site = impls.site(CodeOwner::Function(own.expect("a function").id));
            impls.hold(&[], &site.expect("a site").known()[1..])
        };
        assert!(matches!(holds("asks"), Ok(Err(_))), "{:?}", holds("asks"));
        assert!(
            matches!(holds("tells"), Ok(Ok(false))),
            "{:?}",
            holds("tells")
        );
    });
}

/// What is in a `HashMap` is a type of `hashbrown`. Code can only name that of the package that it asks for itself.
#[test]
fn a_package_inside_of_std_is_read_but_has_no_name() {
    let library = "use std::collections::HashMap;\n\
        pub fn held<T>() where HashMap<u8, *const u8>: Send {}\npub fn free<T>() where HashMap<u8, u8>: Send {}";
    with_types(
        "2021",
        library,
        &["hashbrown::HashMap<u8, u8>"],
        |impls, types| {
            let holds = |name: &str| {
                let own = impls.functions.values().find(|node| node.name == name);
                let site = impls.site(CodeOwner::Function(own.expect("a function").id));
                impls.hold(&[], &site.expect("a site").known()[1..])
            };
            assert!(matches!(holds("held"), Ok(Ok(false))));
            assert!(matches!(holds("free"), Ok(Ok(true))));
            assert!(!matches!(types[0], Ty::Item(..)), "{:?}", types[0]);
        },
    );
}

/// The macro of `libc` writes the derive with its path.
#[test]
fn a_type_of_libc_inside_of_std_is_known() {
    let library = "use std::{process::Command, time::SystemTime};\n\
        pub fn sent() where SystemTime: Send {}\npub fn copied() where SystemTime: Copy {}\n\
        pub fn started() where Command: Send {}";
    with_types("2021", library, &[], |impls, _| {
        let holds = |name: &str| {
            let own = impls.functions.values().find(|node| node.name == name);
            let site = impls.site(CodeOwner::Function(own.expect("a function").id));
            let site = site.expect("a site");
            impls.hold(&[], site.known())
        };
        assert!(matches!(holds("sent"), Ok(Ok(true))), "{:?}", holds("sent"));
        assert!(matches!(holds("copied"), Ok(Ok(true))));
        // A `pid_t`, which is a `c_int` of `core` under its other name
        let started = holds("started");
        assert!(matches!(started, Ok(Ok(true))), "{started:?}");
    });
}

/// `PhantomData<T>` has no field, but is `Send` only if `T` is.
#[test]
fn an_auto_trait_asks_for_the_parameter_of_phantom_data() {
    let library = "use std::marker::PhantomData;\n\
        pub struct Held(PhantomData<*const u8>);\npub struct Free(PhantomData<u8>);\n\
        pub fn held<T>() where Held: Send {}\npub fn free<T>() where Free: Send {}";
    with_types("2021", library, &[], |impls, _| {
        let holds = |name: &str| {
            let own = impls.functions.values().find(|node| node.name == name);
            let site = impls.site(CodeOwner::Function(own.expect("a function").id));
            impls.hold(&[], &site.expect("a site").known()[1..])
        };
        assert!(matches!(holds("held"), Ok(Ok(false))));
        assert!(matches!(holds("free"), Ok(Ok(true))));
    });
}

#[test]
fn a_record_that_other_code_has_made_is_not_used() {
    let (folder, source) = small_source();
    let cache = folder.path().join("cache");
    let version = StdVersion {
        release: "1.2.3".to_string(),
        commit: "abc".to_string(),
        target: "x86".to_string(),
    };
    let load = || StdRecord::load(&cache, &version).expect("a folder");
    let make = || StdRecord::load_or_make(&cache, &version, || Ok(source.clone()));
    assert!(make().is_ok() && load().is_ok());

    let [own, other] = [READER, "0123456789abcdef"].map(|code| version.file_by(&cache, code));
    assert_ne!(own, other);
    std::fs::rename(&own, &other).expect("the file has the name of its code");
    assert!(matches!(load(), Err(Unfit::Missing)));
    assert!(make().is_ok() && load().is_ok());
    assert!(own.exists() && other.exists());

    // The same if a file has the name of this code, and its first lines say that another one has made it.
    let text = std::fs::read(&own).expect("the file");
    let [head, wrong] = [READER, "0123456789abcdef"].map(|code| version.head_by(code));
    let rest = text.strip_prefix(head.as_bytes()).expect("the first lines");
    std::fs::write(&own, [wrong.as_bytes(), rest].concat()).expect("the file");
    assert!(matches!(load(), Err(Unfit::Other(_))));
}

#[test]
fn a_variant_is_found_by_its_type_and_by_a_name_of_its_own() {
    let found = |path: &str| {
        let path: Vec<_> = path.split("::").map(str::to_string).collect();
        let found = SMALL.0.variant_at(&path);
        found.map(|(of, name)| format!("{} {name}", of.path))
    };
    let some = Some("option::Option Some".to_string());
    assert_eq!(found("std::option::Option::Some"), some);
    assert_eq!(found("core::option::Option::Some"), some);
    assert_eq!(found("std::prelude::v1::Some"), some);
    assert_eq!(found("std::option::Option::is_some"), None);
    assert_eq!(found("std::option::Option"), None);
    // `thin-vec` has a path of one name, and is read without a record
    assert_eq!(
        known()
            .variant_at(&["std".to_string()])
            .map(|(_, name)| name),
        None
    );
}

/// `std::collections` still has `Bound` from the time before it moved to `std::ops`.
#[test]
fn an_item_is_called_by_the_public_path_next_to_its_definition() {
    let found = |path: &str| {
        let path: Vec<_> = path.split("::").map(str::to_string).collect();
        SMALL.0.type_at(&path).map(|of| of.path.clone())
    };
    let range = Some("ops::Range".to_string());
    assert_eq!(found("std::ops::Range"), range);
    assert_eq!(found("std::collections::Range"), range);
    assert_eq!(found("core::ops::Range"), range);
}

#[test]
fn a_record_is_the_same_after_it_was_a_file() {
    let (bytes, packages) = SMALL
        .0
        .std()
        .to_bytes(PackageId::STD)
        .expect("a record that can be written");
    assert_eq!(packages, [PackageId::STD]);
    let again = Record::from_bytes(bytes.clone(), packages);
    let again = again.to_bytes(PackageId::STD);
    assert!(again.expect("a record that can be written").0 == bytes);
}

#[test]
fn a_file_that_does_not_fit_is_not_used() {
    let (folder, source) = small_source();
    let cache = folder.path().join("cache");
    let version = StdVersion {
        release: "1.2.3".to_string(),
        commit: "abc".to_string(),
        target: "x86".to_string(),
    };
    let load = |version: &StdVersion| StdRecord::load(&cache, version).expect("a folder");
    assert!(matches!(load(&version), Err(Unfit::Missing)));
    let made = StdRecord::load_or_make(&cache, &version, || Ok(source.clone()));
    made.unwrap_or_else(|error| panic!("{error}"));
    assert!(load(&version).is_ok());
    let again = StdRecord::load_or_make(&cache, &version, || panic!("it is there"));
    assert!(again.is_ok());

    // One bit, a part that is missing, and the file of another version under this name
    let path = cache.join(format!("1.2.3-abc-x86-{READER}"));
    let good = std::fs::read(&path).expect("the file");
    let mut changed = good.clone();
    *changed.last_mut().expect("a byte") ^= 1;
    let other = String::from_utf8_lossy(&good[..60]).replace("1.2.3", "1.2.4");
    let other = [other.as_bytes(), &good[60..]].concat();
    assert!(other != good);
    for bad in [
        &changed[..],
        &good[..good.len() - 1],
        &good[..9],
        &other[..],
        b"",
    ] {
        std::fs::write(&path, bad).expect("the file");
        assert!(matches!(load(&version), Err(Unfit::Other(_))));
    }
    let again = StdRecord::load_or_make(&cache, &version, || Ok(source.clone()));
    assert!(again.is_ok() && load(&version).is_ok());

    // The source of another rustc
    let later = StdVersion {
        commit: "abd".to_string(),
        ..version
    };
    let wrong = StdRecord::load_or_make(&cache, &later, || Ok(source));
    let error = wrong.err().expect("another commit").to_string();
    assert_eq!(error, "the source is that of rustc abc, and not of abd");
    assert!(matches!(load(&later), Err(Unfit::Missing)));
}

/// Each is a process in truth. The source is asked for with the lock, so it counts who makes one.
#[test]
fn one_makes_a_record_and_the_others_wait() {
    let (folder, source) = small_source();
    let cache = folder.path().join("cache");
    let version = StdVersion {
        release: "1.2.3".to_string(),
        commit: "abc".to_string(),
        target: "x86".to_string(),
    };
    std::fs::create_dir(&cache).expect("a folder");
    let left = cache.join("1.2.2-abc-x86-0123456789abcdef.part77");
    std::fs::write(&left, "half").expect("a file");
    let made = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| {
                let record = StdRecord::load_or_make(&cache, &version, || {
                    made.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    Ok(source.clone())
                });
                record.unwrap_or_else(|error| panic!("{error}"));
            });
        }
    });
    assert_eq!(made.into_inner(), 1);
    assert!(!left.exists());
}

/// Items of each of the three packages, with all that is declared of them.
#[test]
fn signatures_are_complete() {
    let (mut found, mut all) = (Vec::new(), Vec::new());
    for (path, expected) in [
        (
            "std::vec::Vec::push",
            "std::vec::Vec<T, A> | push(self: &mut std::vec::Vec<T, A>, T) where T: std::marker::Sized, A: std::alloc::Allocator, A: std::marker::Sized",
        ),
        (
            "std::option::Option::map",
            "std::option::Option<T> | map<U, F>(self: std::option::Option<T>, F) -> std::option::Option<U> where T: std::marker::Sized, U: std::marker::Sized, F: std::ops::FnOnce<(T,)>, F: std::ops::FnOnce<(T,), Output = U>, F: std::marker::Sized",
        ),
        (
            "std::iter::Iterator::map",
            "map<B, F>(self: Self, F) -> std::iter::Map<Self, F> where B: std::marker::Sized, F: std::marker::Sized, Self: std::marker::Sized, F: std::ops::FnMut<(<Self as std::iter::Iterator>::Item,)>, F: std::ops::FnOnce<(<Self as std::iter::Iterator>::Item,), Output = B>",
        ),
        (
            "std::process::Command::new",
            "std::process::Command | new<S>(S) -> std::process::Command where S: std::process::AsPath, S: std::marker::Sized",
        ),
        (
            "std::mem::count_all",
            "count_all<impl>(&mut impl) -> usize where impl: std::iter::Iterator, impl: std::iter::Iterator<Item = u8>, impl: std::marker::Sized",
        ),
        (
            "std::mem::swap",
            "swap<T>(&mut T, &mut T) where T: std::marker::Sized",
        ),
        (
            "str::parse",
            "str | parse<F>(self: &str) -> std::result::Result<F, <F as std::str::FromStr>::Err> where F: std::str::FromStr, F: std::marker::Sized",
        ),
        ("u8::MAX", "u8 | MAX: u8"),
    ] {
        let path: Vec<_> = path.split("::").collect();
        found.extend(SMALL.signatures(&path));
        all.push(expected);
    }
    assert_eq!(found, all);
    assert!(SMALL.open().is_empty(), "{:?}", SMALL.open());
}

/// `U` is unknown for all of the way. An impl that is chosen is not asked again, and answers are kept. Each of the two is
/// enough here; without both, this ends at the limit.
#[test]
fn long_ways_through_std_with_an_open_type() {
    let long = format!("{}U{}", "std::iter::Enumerate<".repeat(30), ">".repeat(30));
    let library = format!(
        "pub struct Gen<T>(T); pub trait Walk {{ type Item; }} impl<T> Walk for Gen<T> {{ type Item = T; }}\n\
        pub trait Of {{}} impl<T, U> Of for T where {long}: Iterator, T: Walk<Item = U> {{}}\n\
        pub fn yes() where Gen<std::ops::Range<usize>>: Of {{}}\npub fn no() where Gen<u8>: Of {{}}"
    );
    with_types("2021", &library, &[], |impls, _| {
        let holds = |name: &str| {
            let own = impls.functions.values().find(|node| node.name == name);
            let site = impls.site(CodeOwner::Function(own.expect("a function").id));
            let known = site.expect("a site").known().to_vec();
            impls.hold(&[], &known[..1]).expect("an answer")
        };
        assert_eq!([holds("yes"), holds("no")], [Ok(true), Ok(false)]);
    });
}

/// Each public type of the real `std`, with `Lamp` for its parameters: rustc says whether something is dropped, and ploke
/// what of this package runs then. Nothing runs only for the types below, and somebody has looked at each.
#[test]
fn what_is_dropped_in_each_type_of_std() {
    let record = &*whole::WHOLE;
    let library = "pub struct Lamp; impl Drop for Lamp { fn drop(&mut self) {} }
        pub struct Pipe; impl std::io::Write for Pipe { fn write(&mut self, all: &[u8]) -> std::io::Result<usize> { Ok(1) } fn flush(&mut self) -> std::io::Result<()> { Ok(()) } }
        pub struct Rank; impl PartialEq for Rank { fn eq(&self, _: &Rank) -> bool { true } } impl Eq for Rank {}
        impl PartialOrd for Rank { fn partial_cmp(&self, _: &Rank) -> Option<std::cmp::Ordering> { None } }
        impl Ord for Rank { fn cmp(&self, _: &Rank) -> std::cmp::Ordering { std::cmp::Ordering::Equal } }
        pub struct Many; impl Iterator for Many { type Item = Lamp; fn next(&mut self) -> Option<Lamp> { None } }";
    // Their own `Drop` calls what it asks of the type.
    let by_bounds = [
        ("std::io::BufWriter<Pipe>", "flush, write"),
        (
            "std::collections::binary_heap::PeekMut<'static, Rank>",
            "cmp, eq, partial_cmp",
        ),
        ("std::vec::Splice<'static, Many>", "drop, next"),
        ("std::io::LineWriter<Pipe>", "flush, write"),
        // These ask for nothing, though other methods of the type do.
        ("std::collections::BinaryHeap<Rank>", ""),
        ("std::collections::BTreeMap<Rank, u8>", ""),
    ];
    let public = |of: &&KnownType| {
        matches!(&of.home, Home::Public(library) if library == "std") && !of.is_alias()
    };
    let types: Vec<(String, Vec<bool>)> = record
        .0
        .std()
        .types
        .iter()
        .filter(public)
        .map(|of| {
            // The allocator stays what it is by default.
            let params = of.params.iter().take_while(|param| param.default.is_none());
            (
                of.path.clone(),
                params
                    .map(|param| matches!(param.kind, ParamKind::Const(_)))
                    .collect(),
            )
        })
        .collect();
    let mut lines: Vec<String> = types
        .iter()
        .map(|(path, params)| {
            let args = params
                .iter()
                .map(|is_const| if *is_const { "1" } else { "Lamp" });
            let args = args.collect::<Vec<_>>().join(", ");
            format!("std::{path}<{args}>").replace("<>", "")
        })
        .collect();
    // rustc refuses some, such as `Splice<Lamp>`. Those get another line until none is left.
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("main.rs");
    let answers = loop {
        let asked = lines.iter().map(|ty| match ty.is_empty() {
            true => "println!(\"refused\");\n".to_string(),
            false => format!("println!(\"{{}}\", std::mem::needs_drop::<{ty}>());\n"),
        });
        let text = format!(
            "#![allow(warnings)] fn main() {{\n{}}} {library}",
            asked.collect::<String>()
        );
        std::fs::write(&file, text).expect("a file");
        let done = Command::new("rustc")
            .args(["--edition=2021", "--error-format=short", "-o"])
            .args([&folder.path().join("judge"), &file])
            .output()
            .expect("rustc runs");
        if done.status.success() {
            let done = Command::new(folder.path().join("judge")).output();
            break String::from_utf8(done.expect("it runs").stdout).expect("text");
        }
        let errors = String::from_utf8_lossy(&done.stderr).into_owned();
        let mut is_known = false;
        for error in errors.lines() {
            let line = error
                .split("main.rs:")
                .nth(1)
                .and_then(|rest| rest.split(':').next());
            if let Some(line) = line.and_then(|line| line.parse::<usize>().ok()) {
                lines[line - 2].clear();
                is_known = true;
            }
        }
        assert!(is_known, "{errors}");
    };
    let answers: Vec<_> = answers.lines().collect();
    assert_eq!(answers.len(), types.len());
    let asked: Vec<_> = types
        .iter()
        .zip(answers)
        .filter(|(_, answer)| *answer != "refused")
        .collect();
    let asks: Vec<_> = std::iter::once("Lamp")
        .chain(by_bounds.map(|(ty, _)| ty))
        .collect();
    with_types_and(("2021", &record), library, &asks, |impls, asked_types| {
        let lamp = &asked_types[0];
        let site = impls.functions.values().next().expect("the question").id;
        let site = impls.site(CodeOwner::Function(site)).expect("a site");
        for (ty, (text, expected)) in asked_types[1..].iter().zip(by_bounds) {
            let (runs, end): (_, String) = match impls.drops(&site, ty).expect("an answer") {
                Answer::All(runs) => (runs, String::new()),
                Answer::AtLeast(more) => {
                    let gaps = more.gaps().iter().map(|gap| format!(" ? {gap:?}"));
                    let gaps = gaps.collect::<String>();
                    (more.found, gaps)
                }
            };
            let mut names: Vec<_> = runs
                .iter()
                .filter_map(|run| match (&run.declared, &run.runs) {
                    (Declared::Outside(path), Runs::One(_)) => path.last().map(String::as_str),
                    _ => None,
                })
                .collect();
            names.sort();
            names.dedup();
            assert_eq!(format!("{}{end}", names.join(", ")), expected, "{text}");
        }
        let (mut silent, mut open, mut wrong, mut right) = (Vec::new(), Vec::new(), Vec::new(), 0);
        for ((path, params), needs_drop) in &asked {
            let args = params.iter().map(|is_const| match is_const {
                true => {
                    let one = ConstText::Literal(Literal::int(false, 1));
                    WrittenArg::of_text(one, OpenId::Unread, |_| Err(())).expect("no name")
                }
                false => WrittenArg::of_type(lamp.clone(), OpenId::Unread),
            });
            let args: Vec<_> = args.collect();
            let of = record.0.std().types.iter().find(|of| {
                of.path == *path && matches!(&of.home, Home::Public(library) if library == "std")
            });
            let ty = of.and_then(|of| of.with(&args)).expect("the type");
            match impls.drops(&site, &ty).expect("an answer") {
                Answer::All(runs) => match (runs.is_empty(), *needs_drop == "true") {
                    (true, true) => silent.push(&path[..]),
                    (false, false) => wrong.push(&path[..]),
                    _ => right += 1,
                },
                Answer::AtLeast(_) => open.push(&path[..]),
            }
        }
        let refused = types.len() - asked.len();
        println!(
            "{right} right, {refused} refused by rustc, silent: {silent:#?}\nopen: {open:#?}\nwrong: {wrong:#?}"
        );
        assert_eq!(wrong, [""; 0]);
        assert_eq!(silent, [""; 0]);
    });
}

/// A type that is not known says why, and is not the same as another one with the same cause.
#[test]
fn a_gap_in_a_record_has_its_cause() {
    let odd = "\npub struct Odd { pub b: NoSuch, pub c: NoSuch }";
    let core = include_str!("small/core.rs").to_string() + odd;
    let (_folder, source) = small(&[
        ("core", &core),
        ("alloc", include_str!("small/alloc.rs")),
        ("libc", include_str!("small/libc.rs")),
        ("hashbrown", include_str!("small/hashbrown.rs")),
        ("std", include_str!("small/std.rs")),
    ]);
    let record = record_of(&source);
    with_types_and(("2021", &record), "", &["core::Odd"], |impls, types| {
        let field = |name: &str| {
            let Ty::Item(TypeKey::Std(id), args) = &types[0] else {
                panic!("{types:?}");
            };
            let ty = record.0.field_of(*id, args, name).expect("a field");
            let Ty::Open(id) = ty else {
                panic!("{ty:?}");
            };
            (id, impls.reason(&Doubt::Type(id)))
        };
        let (b, c) = (field("b"), field("c"));
        assert_eq!(b.1, "name NoSuch (not found)");
        assert_eq!(b.1, c.1);
        assert_ne!(b.0, c.0);
    });
}

/// `x[i]` where nobody has read an impl. A conversion of `i` could make it fit that one, and rustc converts a struct only if
/// it has `CoerceUnsized`, so for `std::range::Range` the way goes on to the slice.
#[test]
fn an_index_that_is_never_converted_does_not_fit_an_unread_impl() {
    let library = "fn hides() { http::make!(Lamp); }";
    let types = [
        "&'static [u8]",
        "std::ops::Range<usize>",
        "std::range::Range<usize>",
        "Box<u8>",
        "&'static u8",
    ];
    with_types("2021", library, &types, |impls, types| {
        let site = impls.functions.values().find(|node| node.name == "ask0");
        let site = impls.site(CodeOwner::Function(site.expect("the question").id));
        let site = site.expect("a site");
        let ends = types[1..].iter().map(|at| {
            let end = impls.index_step(&site, &types[0], (at, &[]));
            match end.expect("an answer") {
                Ok(end) => impls.text(&end),
                Err(gaps) => gaps.iter().map(|gap| impls.reason(gap)).collect(),
            }
        });
        let unread = "an impl can be inside of code";
        let ends: Vec<_> = ends.collect();
        assert_eq!(ends, ["[u8]", "[u8]", unread, unread]);
    });
}

/// Where rustc asks whose type it is, `Box<T, A>` counts as `T`: only the first argument is looked at (`OrphanChecker::visit_ty`,
/// `rustc_next_trait_solver/src/coherence.rs`). With the whole record `Box` has the allocator as a second one. `Pin` counts as its
/// argument, `&` and `&mut` as what they point to, and `Vec`, `Rc` and `Arc` as themselves.
#[test]
fn a_box_with_its_allocator_counts_as_what_is_in_it() {
    let library = "pub struct Lamp; http::make!(Lamp);";
    let unread = "macro call";
    for record in [&SMALL, &whole::WHOLE] {
        let is_small = Arc::ptr_eq(record, &SMALL);
        // The list of `std` written by hand has `Box<T, A: Allocator = Global>` too, and no `Pin` and no `Add`.
        let mut local = vec!["Lamp", "Box<Lamp>", "Box<Box<Lamp>>", "&Lamp", "&mut Lamp"];
        let mut foreign = Vec::new();
        if !is_small {
            local.extend(["std::pin::Pin<Lamp>", "std::pin::Pin<Box<Lamp>>"]);
            foreign.extend([
                "Vec<Lamp>",
                "std::rc::Rc<Lamp>",
                "std::sync::Arc<Lamp>",
                "Box<[Lamp]>",
            ]);
        }
        // Whether the package of `Lamp` can have the impl, which is not read. Each question is asked twice, in its own
        // function, so that one answer does not come from the other.
        let text = |prefix: &str| {
            let lines = local.iter().chain(&foreign).enumerate();
            lines
                .map(|(at, wrapper)| {
                    format!("fn {prefix}{at}() where {wrapper}: std::ops::Add<u8> {{}}")
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let library = format!("{library}\n{}\n{}", text("a"), text("b"));
        with_types_and(("2021", record), &library, &[], |impls, _| {
            let because = |name: &str| {
                let node = impls.functions.values().find(|node| node.name == name);
                let site = impls.site(CodeOwner::Function(node.expect("a function").id));
                let site = site.expect("a site");
                let found = impls.hold(&[], site.known()).expect("an answer");
                found.map_err(|doubts| {
                    let reasons = doubts.iter().map(|doubt| impls.reason(doubt));
                    reasons.collect::<Vec<_>>()
                })
            };
            for prefix in ["a", "b"] {
                for (at, wrapper) in local.iter().enumerate() {
                    let reasons = because(&format!("{prefix}{at}")).expect_err("it is open");
                    assert!(
                        reasons.contains(&unread.to_string()),
                        "{wrapper}: {reasons:?}"
                    );
                }
                for (at, wrapper) in foreign.iter().enumerate() {
                    let found = because(&format!("{prefix}{}", local.len() + at));
                    // Only `core` and `alloc` can have it, and both are read.
                    assert_eq!(found, Ok(false), "{wrapper}");
                }
            }
        });
    }
}

/// The name of the method that an operation runs.
fn named(method: &Method) -> String {
    match &method.declared {
        Declared::Outside(path) => path.join("::"),
        Declared::Unnamed(name) => name.clone(),
        Declared::Here(_) => "here".to_string(),
    }
}

/// What `*x` runs and gives for the type of each `ask`.
fn by_a_star(impls: &Impls<'_>, types: &[Ty]) -> Vec<String> {
    types
        .iter()
        .enumerate()
        .map(|(at, ty)| {
            let node = impls
                .functions
                .values()
                .find(|node| node.name == format!("ask{at}"));
            let site = impls.site(CodeOwner::Function(node.expect("a function").id));
            let outcome = impls
                .operation(
                    &site.expect("a site"),
                    ty,
                    Operation::Deref { is_written: false },
                )
                .expect("an answer");
            let Answer::All(runs) = &outcome.runs else {
                panic!("{at} {}: {:?}", impls.text(ty), outcome.runs);
            };
            let runs = runs.iter().map(named).collect::<Vec<_>>();
            let Answer::All(given) = &outcome.ty else {
                panic!("{at} {}: {:?}", impls.text(ty), outcome.ty);
            };
            format!("{runs:?} -> {}", impls.text(given))
        })
        .collect()
}

/// `*x` of a `Box` is part of the language and no call, also with the allocator. `*x` of a `Pin<Box<T>>` is the `Deref` of `Pin`.
#[test]
fn what_a_box_and_a_pin_box_give_by_a_star() {
    let library = "pub struct Lamp; impl std::ops::Deref for Lamp { type Target = u8; fn deref(&self) -> &u8 { &0 } }";
    // The list of `std` written by hand has `Box<T, A: Allocator = Global>` too, and no `Pin`.
    let types = ["Box<Lamp>", "Box<u8>"];
    with_types_and(("2021", &SMALL), &library, &types, |impls, types| {
        assert_eq!(by_a_star(impls, &types), ["[] -> Lamp", "[] -> u8"]);
    });
    let types = [
        "Box<Lamp>",
        "std::pin::Pin<Box<Lamp>>",
        "Box<Box<Lamp>>",
        "std::pin::Pin<Lamp>",
    ];
    with_types_and(("2021", &whole::WHOLE), &library, &types, |impls, types| {
        let deref = "std::ops::Deref::deref";
        let expected = [
            "[] -> Lamp",
            &format!("[\"{deref}\"] -> Lamp"),
            "[] -> std::boxed::Box<Lamp, std::alloc::Global>",
            // The `deref` of `Pin` calls that of `Lamp`.
            &format!("[\"{deref}\", \"{deref}\"] -> u8"),
        ]
        .map(String::from);
        assert_eq!(by_a_star(impls, &types), expected);
    });
}

/// rustc takes any items from an attribute on an item of a trait, or on the trait itself. So each type with the trait can
/// have the method that is asked for, and `go(self)` comes before the `go(&self)` that is written. The others can too: an impl
/// in a function counts for the whole package.
#[test]
fn a_macro_can_give_a_trait_more_items() {
    let types = ["S", "Box<S>", "O", "Vec<S>"];
    for of_trait in [
        "trait Tr { #[other::swap] fn far(self) where Self: Sized {} }",
        "trait Tr { #[other::swap] const N: u8 = 1; }",
        "trait Tr { #[other::swap] type N; }",
        "#[other::swap] trait Tr {}",
    ] {
        let own = "impl S { fn go(&self) -> u8 { 0 } } impl O { fn go(&self) -> u8 { 0 } }";
        let library = format!("struct S; struct O; {of_trait} impl Tr for S {{}} {own}");
        with_types("2021", &library, &types, |impls, types| {
            let found = given(impls, types, &["go"; 4]);
            assert_eq!(found, ["? macro call"; 4], "{of_trait}");
        });
    }
}

/// It can also change the `self` of a method that is written, so neither method is certain any more.
#[test]
fn a_macro_can_move_a_method_of_a_trait() {
    for of_trait in [
        "trait Tr { #[other::swap] fn go(&self) -> u16 { 0 } }",
        "#[other::swap] trait Tr { fn go(&self) -> u16 { 0 } }",
    ] {
        let own = "impl S { fn go(&self) -> u8 { 0 } }";
        let library = format!("struct S; {of_trait} impl Tr for S {{}} impl Tr for u8 {{}} {own}");
        with_types("2021", &library, &["S", "u8"], |impls, types| {
            let found = given(impls, types, &["go"; 2]);
            assert_eq!(found, ["? macro call"; 2], "{of_trait}");
        });
    }
}
