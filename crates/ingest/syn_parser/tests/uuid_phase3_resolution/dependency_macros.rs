//! Macros of other packages. Each test writes `app` and the packages it depends on.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ploke_core::IdTrait;
use ploke_mbe::Edition;
use syn_parser::parser::graph::{GraphAccess, ParsedCodeGraph};
use syn_parser::parser::nodes::{AsAnyNodeId, CallGap, CallOutcome, TypeDefNode};
use syn_parser::parser::relations::TypeRelation;
use syn_parser::parser::types::TypeNode;
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use syn_parser::{
    KnownPackages, ParserOutput, parse_crate_with_packages, try_run_phases_and_merge,
};

use super::body_names::reports;
use super::macro_calls::{functions, makes, names, outcomes};

/// `files`: by their path. A manifest is written as `name edition` or `name@version edition`, and the lines after the
/// package.
fn output(files: &[(&str, &str)]) -> ParserOutput {
    let dir = tempfile::tempdir().expect("a folder");
    write_files(dir.path(), files);
    try_run_phases_and_merge(&dir.path().join("app")).expect("parses")
}

pub(super) fn write_files(folder: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let place = match *path {
            // Not in the short form of a package
            "root.toml" => folder.join("Cargo.toml"),
            path => folder.join(path),
        };
        std::fs::create_dir_all(place.parent().expect("a folder")).expect("folder");
        let text = if path.ends_with("Cargo.toml") {
            let (package, rest) = text.split_once('\n').unwrap_or((text, ""));
            let (name, edition) = package.split_once(' ').expect("name and edition");
            let (name, version) = name.split_once('@').unwrap_or((name, "0.1.0"));
            format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"{edition}\"\n{rest}"
            )
        } else {
            text.to_string()
        };
        std::fs::write(place, text).expect("a file");
    }
}

pub(super) fn parse(files: &[(&str, &str)]) -> ParsedCodeGraph {
    output(files).extract_merged_graph().expect("a graph")
}

fn exported(name: &str, function: &str) -> String {
    format!("#[macro_export]\n{}", makes(name, function))
}

/// The calls that are not expanded.
fn gaps(graph: &ParsedCodeGraph) -> Vec<(String, CallGap)> {
    let outcomes = outcomes(graph).into_iter();
    outcomes
        .filter_map(|(name, gap)| Some((name, gap?)))
        .collect()
}

#[test]
fn all_ways_to_name_a_macro_of_a_dependency() {
    let tools = format!(
        "{}{}mod inner {{ {} }}\npub use inner::*;\n",
        exported("one", "one"),
        exported("two", "two"),
        exported("deep", "deep"),
    );
    let lib = "#[macro_use]\nextern crate old_tools;\n\
        two! {}\nmod a { tools::one! {} }\nmod b { use tools::*; one! {} }\n\
        mod c { use tools::deep as d; d! {} }\nmod e { ::tools::two! {} }\nmod f { old! {} }\n\
        use tools::two;\n";
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\nold-tools = { path = \"../old\" }\n",
        ),
        ("app/src/lib.rs", lib),
        ("tools/Cargo.toml", "tools 2021"),
        ("tools/src/lib.rs", &tools),
        ("old/Cargo.toml", "old-tools 2015"),
        ("old/src/lib.rs", &exported("old", "old")),
    ]);
    assert_eq!(gaps(&graph), []);
    let expected = [
        "lib.rs crate::a::one",
        "lib.rs crate::b::one",
        "lib.rs crate::c::deep",
        "lib.rs crate::e::two",
        "lib.rs crate::f::old",
        "lib.rs crate::two",
    ];
    assert_eq!(functions(&graph), names(&expected));
    let mut packages: Vec<_> = graph
        .macro_calls()
        .iter()
        .map(|call| (call.path.join("::"), call.package.clone()))
        .collect();
    packages.sort();
    let expected = [
        ("d", "tools 0.1.0"),
        ("old", "old-tools 0.1.0"),
        ("one", "tools 0.1.0"),
        ("tools::one", "tools 0.1.0"),
        ("tools::two", "tools 0.1.0"),
        ("two", "tools 0.1.0"),
    ];
    // `::tools::two` has an empty first part
    let expected = expected.map(|(path, package)| (path.to_string(), Some(package.to_string())));
    let packages: Vec<_> = packages
        .into_iter()
        .map(|(path, package)| (path.trim_start_matches("::").to_string(), package))
        .collect();
    let mut sorted = packages.clone();
    sorted.sort();
    assert_eq!(sorted, expected);
}

/// `$crate` in a macro of `tools` is `tools`, also if the caller has a macro of that name.
#[test]
fn dollar_crate_means_the_package_of_the_macro() {
    let tools = format!(
        "#[macro_export]\nmacro_rules! outer {{ () => {{ $crate::inner! {{}} }} }}\n{}",
        exported("inner", "from_tools"),
    );
    let lib = format!("{}tools::outer! {{}}\n", exported("inner", "from_app"));
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\n",
        ),
        ("app/src/lib.rs", &lib),
        ("tools/Cargo.toml", "tools 2021"),
        ("tools/src/lib.rs", &tools),
    ]);
    assert_eq!(gaps(&graph), []);
    assert_eq!(functions(&graph), names(&["lib.rs crate::from_tools"]));
}

/// The name in the text is the key in the manifest, or the name of the library.
#[test]
fn a_dependency_can_have_another_name() {
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nshort = { path = \"../tools\", package = \"long-tools\" }\nmd-5 = { path = \"../md\" }\n",
        ),
        ("app/src/lib.rs", "short::one! {}\nmd5::two! {}\n"),
        ("tools/Cargo.toml", "long-tools 2021"),
        ("tools/src/lib.rs", &exported("one", "one")),
        ("md/Cargo.toml", "md-5 2021\n[lib]\nname = \"md5\"\n"),
        ("md/src/lib.rs", &exported("two", "two")),
    ]);
    assert_eq!(gaps(&graph), []);
    let expected = ["lib.rs crate::one", "lib.rs crate::two"];
    assert_eq!(functions(&graph), names(&expected));
}

/// No lock file says which features `facade` has, so it is read with all of them. Then it has `base` too.
#[test]
fn a_package_read_with_all_features_has_its_optional_dependencies() {
    let registry = "home/registry/src/index.crates.io-1949cf8c6b5b557f";
    let dir = tempfile::tempdir().expect("a folder");
    let facade = "facade 2021\n[features]\nmore = [\"base\"]\n[dependencies]\nbase = { version = \"0.1\", optional = true }\n";
    let files = [
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nfacade = \"0.1\"\n",
        ),
        ("app/src/lib.rs", "facade::one! {}\n"),
        (&format!("{registry}/facade-0.1.0/Cargo.toml"), facade),
        (
            &format!("{registry}/facade-0.1.0/src/lib.rs"),
            "#[cfg(feature = \"more\")]\npub use base::one;\n",
        ),
        (&format!("{registry}/base-0.1.0/Cargo.toml"), "base 2021"),
        (
            &format!("{registry}/base-0.1.0/src/lib.rs"),
            &exported("one", "one"),
        ),
    ];
    write_files(dir.path(), &files);
    let known = KnownPackages::in_home(dir.path().join("home"));
    let output = parse_crate_with_packages(&dir.path().join("app"), &known);
    let graph = output.expect("parses").extract_merged_graph();
    let graph = graph.expect("a graph");
    assert_eq!(functions(&graph), names(&["lib.rs crate::one"]));
}

/// `facade` has no macro of its own: it passes on one of `base`, and one that a macro of `base` makes.
#[test]
fn a_macro_can_come_through_another_package() {
    let base = format!(
        "{}#[macro_export]\nmacro_rules! define {{ ($name:ident) => {{ #[macro_export] macro_rules! $name {{ () => {{ fn defined() {{}} }} }} }} }}\n",
        exported("one", "one"),
    );
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nfacade = { path = \"../facade\" }\n",
        ),
        (
            "app/src/lib.rs",
            "facade::one! {}\nmod a { facade::parts::one! {} }\nfacade::made! {}\n",
        ),
        (
            "facade/Cargo.toml",
            "facade 2021\n[dependencies]\nbase = { path = \"../base\" }\n",
        ),
        (
            "facade/src/lib.rs",
            "pub use base::one;\npub use base as parts;\nbase::define! { made }\n",
        ),
        ("base/Cargo.toml", "base 2021"),
        ("base/src/lib.rs", &base),
    ]);
    assert_eq!(gaps(&graph), []);
    let expected = [
        "lib.rs crate::a::one",
        "lib.rs crate::defined",
        "lib.rs crate::one",
    ];
    assert_eq!(functions(&graph), names(&expected));
}

/// The manifest decides which of two definitions there is.
#[test]
fn the_features_that_are_asked_for_decide() {
    let tools = format!(
        "#[cfg(feature = \"fast\")]\n{}#[cfg(not(feature = \"fast\"))]\n{}",
        exported("one", "fast"),
        exported("one", "slow"),
    );
    for (asks, expected) in [
        ("", "lib.rs crate::slow"),
        (", features = [\"fast\"]", "lib.rs crate::fast"),
        (", features = [\"all\"]", "lib.rs crate::fast"),
    ] {
        let manifest =
            format!("app 2021\n[dependencies]\ntools = {{ path = \"../tools\"{asks} }}\n");
        let graph = parse(&[
            ("app/Cargo.toml", &manifest),
            ("app/src/lib.rs", "tools::one! {}\n"),
            (
                "tools/Cargo.toml",
                "tools 2021\n[features]\nfast = []\nall = [\"fast\"]\n",
            ),
            ("tools/src/lib.rs", &tools),
        ]);
        assert_eq!(gaps(&graph), [], "{asks}");
        assert_eq!(functions(&graph), names(&[expected]), "{asks}");
    }
}

/// `gen` is a keyword in edition 2024 and a name in 2021. The rules are read as their package says, so
/// `$name:ident` takes it only as a raw name or in the older edition.
#[test]
fn a_macro_keeps_the_edition_of_its_package() {
    let tools = "#[macro_export]\nmacro_rules! either { ($e:expr) => { fn expression() {} }; ($($t:tt)*) => { fn other() {} } }\n";
    for (edition, expected) in [
        ("2021", "lib.rs crate::other"),
        ("2024", "lib.rs crate::expression"),
    ] {
        let manifest = format!("tools {edition}");
        let graph = parse(&[
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\n",
            ),
            // `$e:expr` takes `const { .. }` from edition 2024 on
            ("app/src/lib.rs", "tools::either! { const { 1 } }\n"),
            ("tools/Cargo.toml", &manifest),
            ("tools/src/lib.rs", tools),
        ]);
        assert_eq!(gaps(&graph), [], "{edition}");
        assert_eq!(functions(&graph), names(&[expected]), "{edition}");
    }
}

#[test]
fn a_call_that_cannot_be_expanded_says_why() {
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\ngone = { path = \"../gone\" }\ntools = { path = \"../tools\" }\nderive = { path = \"../derive\" }\n",
        ),
        (
            "app/src/lib.rs",
            "gone::one! {}\ntools::absent! {}\ntools::private! {}\nderive::build! {}\nunlisted::m! {}\nstd::thread_local! {}\n",
        ),
        ("tools/Cargo.toml", "tools 2021"),
        ("tools/src/lib.rs", &makes("private", "private")),
        (
            "derive/Cargo.toml",
            "derive 2021\n[lib]\nproc-macro = true\n",
        ),
        (
            "derive/src/lib.rs",
            "use proc_macro::TokenStream;\n#[proc_macro]\npub fn build(input: TokenStream) -> TokenStream { input }\n",
        ),
    ]);
    let expected = [
        (
            "derive::build",
            CallGap::Procedural {
                package: "derive 0.1.0".to_string(),
                name: "build".to_string(),
            },
        ),
        ("gone::one", CallGap::NotOnDisk("gone".to_string())),
        (
            "std::thread_local",
            CallGap::OtherPackage("std".to_string()),
        ),
        (
            "tools::absent",
            CallGap::NotInPackage("tools 0.1.0".to_string()),
        ),
        (
            "tools::private",
            CallGap::NotInPackage("tools 0.1.0".to_string()),
        ),
        ("unlisted::m", CallGap::NotFound),
    ];
    let expected = expected.map(|(path, gap)| (path.to_string(), gap));
    assert_eq!(gaps(&graph), expected);
    assert_eq!(functions(&graph), names(&[]));
}

/// A dependency with an error does not stop the package, and the user is told where the error is.
#[test]
fn an_error_in_a_dependency_is_told() {
    let half = format!("{}mod bad;\n", exported("good", "good"));
    let bad = format!("{}fn ( {{\n", exported("lost", "lost"));
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nhalf = { path = \"../half\" }\ntorn = { path = \"../torn\" }\n",
        ),
        (
            "app/src/lib.rs",
            "half::good! {}\nhalf::lost! {}\ntorn::any! {}\nfn after() {}\n",
        ),
        ("half/Cargo.toml", "half 2021"),
        ("half/src/lib.rs", &half),
        ("half/src/bad.rs", &bad),
        ("torn/Cargo.toml", "torn 2021\n[dependencies\n"),
        ("torn/src/lib.rs", &exported("any", "any")),
    ]);
    assert_eq!(
        functions(&graph),
        names(&["lib.rs crate::after", "lib.rs crate::good"])
    );
    let gaps = gaps(&graph).into_iter();
    let told: Vec<_> = gaps
        .map(|(path, gap)| match gap {
            CallGap::Unreadable { package, error } => (path, package, error),
            other => panic!("{path} is {other:?}"),
        })
        .collect();
    let [(lost, half, bad_file), (any, torn, manifest)] = &told[..] else {
        panic!("two gaps, not {told:?}");
    };
    assert_eq!((&lost[..], &half[..]), ("half::lost", "half 0.1.0"));
    assert!(bad_file.contains("half/src/bad.rs"), "{bad_file}");
    assert_eq!((&any[..], &torn[..]), ("torn::any", "torn"));
    assert!(manifest.contains("torn/Cargo.toml"), "{manifest}");
}

/// The tests of a package call its own procedural macros by the name of the library.
#[test]
fn a_test_calls_a_procedural_macro_of_its_package() {
    let graph = parse(&[
        ("app/Cargo.toml", "app 2021\n[lib]\nproc-macro = true\n"),
        (
            "app/src/lib.rs",
            "use proc_macro::TokenStream;\n#[proc_macro]\npub fn build(input: TokenStream) -> TokenStream { input }\n",
        ),
        (
            "app/tests/calls.rs",
            "use app::build;\napp::build! {}\nbuild! {}\n",
        ),
    ]);
    let gap = CallGap::Procedural {
        package: "app 0.1.0".to_string(),
        name: "build".to_string(),
    };
    let expected = [
        ("app::build".to_string(), gap.clone()),
        ("build".to_string(), gap),
    ];
    assert_eq!(gaps(&graph), expected);
}

/// `bitflags` is taken from the registry, where it is because ploke itself is built with it.
#[test]
fn the_lock_file_says_whether_a_version_is_a_guess() {
    let ours = include_str!("../../../../../Cargo.lock");
    let versions = ours.split("name = \"bitflags\"\nversion = \"").skip(1);
    let mut versions = versions.filter_map(|rest| rest.split('"').next());
    let version = versions
        .find(|version| version.starts_with("2."))
        .expect("ploke needs bitflags 2");
    let lock = |version: &str, source: &str| {
        format!(
            "version = 4\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"bitflags\"]\n\
             [[package]]\nname = \"bitflags\"\nversion = \"{version}\"\n{source}"
        )
    };
    let registry = "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let manifest = "app 2021\n[dependencies]\nbitflags = \"2\"\n";
    let patch = "app 2021\n[dependencies]\nbitflags = \"0.1\"\n[patch.crates-io]\nbitflags = { path = \"../mine\" }\n";
    let mine = "#[macro_export]\nmacro_rules! bitflags { ($($t:tt)*) => { fn patched() {} } }\n";
    let outcome = |manifest: &str, lock: Option<String>| {
        let mut files = vec![
            ("app/Cargo.toml", manifest),
            (
                "app/src/lib.rs",
                "bitflags::bitflags! { struct Flags: u8 { const A = 1; } }\n",
            ),
            ("mine/Cargo.toml", "bitflags 2021"),
            ("mine/src/lib.rs", mine),
        ];
        files.extend(lock.as_deref().map(|lock| ("app/Cargo.lock", lock)));
        let graph = parse(&files);
        let mut calls = graph.macro_calls().iter();
        let call = calls.find(|call| call.outer.is_none());
        let call = call.expect("the call is written");
        let package = call.package.clone().expect("of another package");
        (package, call.outcome.clone(), functions(&graph))
    };

    let (package, sure, _) = outcome(manifest, Some(lock(version, registry)));
    assert_eq!(package, format!("bitflags {version}"));
    assert_eq!(sure, CallOutcome::Expanded);
    // No such version is on disk.
    let (_, guess, _) = outcome(manifest, Some(lock("2.0.99", registry)));
    assert_eq!(guess, CallOutcome::ExpandedVersionGuess);
    let (_, guess, _) = outcome(manifest, None);
    assert_eq!(guess, CallOutcome::ExpandedVersionGuess);

    let (package, sure, made) = outcome(patch, Some(lock("0.1.0", "")));
    assert_eq!(package, "bitflags 0.1.0");
    assert_eq!(sure, CallOutcome::Expanded);
    assert_eq!(made, names(&["lib.rs crate::patched"]));
}

/// `app` with `tools` that has one macro if the feature `more` is on, and another one if not.
fn with_feature(manifest: &str, others: &[(&str, &str)]) -> ParsedCodeGraph {
    let tools = format!(
        "#[cfg(feature = \"more\")]\n{}#[cfg(not(feature = \"more\"))]\n{}",
        exported("make", "with_more"),
        exported("make", "without"),
    );
    let mut files = vec![
        ("app/Cargo.toml", manifest),
        ("app/src/lib.rs", "tools::make! {}\n"),
        (
            "tools/Cargo.toml",
            "tools 2021\n[features]\nmore = []\nplain = []\n",
        ),
        ("tools/src/lib.rs", &tools),
    ];
    files.extend(others);
    parse(&files)
}

/// Cargo builds `tools` once, with what all packages of the build ask for.
#[test]
fn features_of_the_whole_build_count() {
    let graph = with_feature(
        "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\nother = { path = \"../other\" }\n",
        &[
            (
                "other/Cargo.toml",
                "other 2021\n[dependencies]\ntools = { path = \"../tools\", features = [\"more\"] }\n",
            ),
            ("other/src/lib.rs", ""),
        ],
    );
    assert_eq!(functions(&graph), names(&["lib.rs crate::with_more"]));
}

/// Cargo adds up the features of all tables that count for the platform.
#[test]
fn a_table_for_another_target_adds_no_features() {
    let graph = with_feature(
        "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\n\
         [target.'cfg(not(any(unix, windows)))'.dependencies]\n\
         tools = { path = \"../tools\", features = [\"more\"] }\n",
        &[],
    );
    assert_eq!(functions(&graph), names(&["lib.rs crate::without"]));
    let graph = with_feature(
        "app 2021\n[dependencies]\ntools = { path = \"../tools\", features = [\"more\"] }\n\
         [target.'cfg(any(unix, windows))'.dependencies]\n\
         tools = { path = \"../tools\", features = [\"plain\"] }\n",
        &[],
    );
    assert_eq!(functions(&graph), names(&["lib.rs crate::with_more"]));
    let graph = with_feature(
        "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\n\
         [target.x86_64-unknown-linux-gnu.dependencies]\n\
         tools = { path = \"../tools\", features = [\"more\"] }\n",
        &[],
    );
    assert_eq!(functions(&graph), names(&["lib.rs crate::with_more"]));
}

/// Cargo reads only the lock file of the workspace.
#[test]
fn the_lock_file_of_a_member_does_not_count() {
    let ours = include_str!("../../../../../Cargo.lock");
    let mut versions = ours.split("name = \"bitflags\"\nversion = \"").skip(1);
    let version = versions.find(|version| version.starts_with("2."));
    let version = version.and_then(|rest| rest.split('"').next());
    let version = version.expect("ploke needs bitflags 2");
    let lock = |version: &str| {
        format!(
            "version = 4\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"bitflags\"]\n\
             [[package]]\nname = \"bitflags\"\nversion = \"{version}\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
        )
    };
    let package = |workspace: &str| {
        let graph = parse(&[
            ("root.toml", workspace),
            ("Cargo.lock", &lock(version)),
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nbitflags = \"2\"\n",
            ),
            (
                "app/src/lib.rs",
                "bitflags::bitflags! { struct Flags: u8 { const A = 1; } }\n",
            ),
            ("app/Cargo.lock", &lock("2.0.99")),
        ]);
        let mut calls = graph.macro_calls().iter();
        let call = calls.find(|call| call.outer.is_none());
        call.expect("the call is written").outcome.clone()
    };
    let member = package("[workspace]\nmembers = [\"app\"]\n");
    assert_eq!(member, CallOutcome::Expanded);
    let excluded = package("[workspace]\nexclude = [\"app\"]\n");
    assert_eq!(excluded, CallOutcome::ExpandedVersionGuess);
}

/// The source names the library, which can have another name than its package. That is in the manifest of the other.
#[test]
fn a_downloaded_library_can_have_another_name() {
    let dir = tempfile::tempdir().expect("a folder");
    let locked = "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [\"rustls-webpki\"]\n\
        [[package]]\nname = \"rustls-webpki\"\nversion = \"0.1.0\"\n\
        source = \"registry+https://github.com/rust-lang/crates.io-index\"\n";
    let download = "home/registry/src/index.crates.io-1949cf8c6b5b557f/rustls-webpki-0.1.0";
    let files = [
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nrustls-webpki = \"0.1\"\nmine = { path = \"../mine\" }\n\
             short = { path = \"../mine\", package = \"mine\" }\n",
        ),
        ("app/Cargo.lock", locked),
        ("app/src/lib.rs", "pub use webpki::Cert;\n"),
        ("mine/Cargo.toml", "mine 2021\n[lib]\nname = \"my-own\"\n"),
        ("mine/src/lib.rs", ""),
        (
            &format!("{download}/Cargo.toml"),
            "rustls-webpki 2021\n[lib]\nname = \"webpki\"\n",
        ),
        (&format!("{download}/src/lib.rs"), "pub struct Cert;\n"),
    ];
    write_files(dir.path(), &files);
    let known = KnownPackages::in_home(dir.path().join("home"));
    let output = parse_crate_with_packages(&dir.path().join("app"), &known);
    let graph = output.expect("parses").extract_merged_graph();
    let graph = graph.expect("a graph");
    let found = ["webpki", "rustls_webpki", "my_own", "mine", "short"];
    let found = found.map(|name| graph.is_dependency(name));
    assert_eq!(found, [true, false, true, false, true]);
}

/// With `far` in the lock file and not on disk, nobody knows what it asks `load` for.
#[test]
fn a_package_that_is_not_on_disk_can_ask_for_more() {
    let dir = tempfile::tempdir().expect("a folder");
    let locked = |name: &str, needs: &str| {
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\n\
             source = \"registry+https://github.com/rust-lang/crates.io-index\"\ndependencies = [{needs}]\n"
        )
    };
    let app = |needs: &str| {
        format!("[[package]]\nname = \"app\"\nversion = \"0.1.0\"\ndependencies = [{needs}]\n")
    };
    let unread = RefCell::new(Vec::new());
    let outcome = |manifest: &str, lock: String| {
        write_files(
            dir.path(),
            &[
                ("app/Cargo.toml", manifest),
                ("app/Cargo.lock", &lock),
                ("app/src/lib.rs", "load::load! {}\n"),
                (
                    "home/registry/src/index.crates.io-1949cf8c6b5b557f/load-0.1.0/Cargo.toml",
                    "load 2021",
                ),
                (
                    "home/registry/src/index.crates.io-1949cf8c6b5b557f/load-0.1.0/src/lib.rs",
                    &exported("load", "loaded"),
                ),
            ],
        );
        let known = KnownPackages::in_home(dir.path().join("home"));
        let output = parse_crate_with_packages(&dir.path().join("app"), &known);
        let graph = output.expect("parses").extract_merged_graph();
        let graph = graph.expect("a graph");
        assert_eq!(functions(&graph), names(&["lib.rs crate::loaded"]));
        unread.replace(graph.crate_context.expect("the crate").unread_files);
        graph.graph.macro_calls[0].outcome.clone()
    };
    let load = "app 2021\n[dependencies]\nload = \"0.1\"\n";
    let lock = [app("\"load\""), locked("load", "")].concat();
    assert_eq!(outcome(load, lock), CallOutcome::Expanded);
    let far = format!("{load}far = \"0.1\"\n");
    let needs = [
        app("\"load\", \"far\""),
        locked("far", "\"load\""),
        locked("load", ""),
    ];
    assert_eq!(
        outcome(&far, needs.concat()),
        CallOutcome::ExpandedVersionGuess
    );
    // The lock file is older than the manifest.
    let old = [app("\"load\""), locked("load", "")].concat();
    assert_eq!(outcome(&far, old), CallOutcome::ExpandedVersionGuess);
    // For another platform, it is no part of the build.
    let there = format!("{load}[target.'cfg(windows)'.dependencies]\nfar = \"0.1\"\n");
    assert_eq!(outcome(&there, needs.concat()), CallOutcome::Expanded);
    assert_eq!(unread.take(), []);
    // It is on disk, and its manifest cannot be read.
    let manifest = (
        "home/registry/src/index.crates.io-1949cf8c6b5b557f/far-0.1.0/Cargo.toml",
        "far 2021\n[",
    );
    write_files(dir.path(), &[manifest]);
    assert_eq!(
        outcome(&far, needs.concat()),
        CallOutcome::ExpandedVersionGuess
    );
    let files = unread.take().into_iter().map(|file| file.path);
    assert_eq!(files.collect::<Vec<_>>(), [dir.path().join(manifest.0)]);
    let torn = [app("\"load\""), "<<<<<<< HEAD\n".to_string()].concat();
    assert_eq!(outcome(load, torn), CallOutcome::ExpandedVersionGuess);
    let files = unread.take().into_iter().map(|file| file.path);
    let lock = dir.path().join("app/Cargo.lock");
    assert_eq!(files.collect::<Vec<_>>(), [lock]);
}

#[test]
fn a_file_that_is_mounted_twice_is_in_both_modules() {
    let lib = format!(
        "{}#[path = \"twice.rs\"]\nmod left;\n{}#[path = \"twice.rs\"]\nmod right;\n",
        makes("side", "in_left"),
        makes("side", "in_right"),
    );
    let graph = parse(&[
        ("app/Cargo.toml", "app 2021"),
        ("app/src/lib.rs", &lib),
        ("app/src/twice.rs", "fn written() {}\nside! {}\n"),
    ]);
    let made: BTreeSet<_> = graph
        .functions()
        .iter()
        .map(|node| &node.name[..])
        .collect();
    assert_eq!(made, BTreeSet::from(["in_left", "in_right", "written"]));
    let written = graph.functions().iter();
    assert_eq!(written.filter(|node| node.name == "written").count(), 2);
}

/// Cargo refuses this if both are always there, but an optional dependency can lead back.
#[test]
fn packages_that_depend_on_each_other_end() {
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\n",
        ),
        (
            "app/src/lib.rs",
            "tools::absent! {}\ntools::deeper::absent! {}\n",
        ),
        (
            "tools/Cargo.toml",
            "tools 2021\n[dependencies]\nother = { path = \"../other\" }\n",
        ),
        (
            "tools/src/lib.rs",
            "pub use other::*;\npub use other::deep as deeper;\ntools::absent! {}\n",
        ),
        (
            "other/Cargo.toml",
            "other 2021\n[dependencies]\ntools = { path = \"../tools\" }\n",
        ),
        (
            "other/src/lib.rs",
            "pub use tools::*;\npub use tools::deeper::deep;\ntools::absent! {}\ntools::deeper::absent! {}\n",
        ),
    ]);
    let gap = || CallGap::NotInPackage("tools 0.1.0".to_string());
    let expected = [
        ("tools::absent".to_string(), gap()),
        ("tools::deeper::absent".to_string(), gap()),
    ];
    assert_eq!(gaps(&graph), expected);
}

/// The name of the macro that makes `one` and `two` is only an argument, once to a macro of the same package and
/// once to one of another package.
#[test]
fn a_macro_can_be_called_by_a_name_that_is_passed_on() {
    let pass = "#[macro_export]\nmacro_rules! pass { (($($name:tt)*)) => { $($name)*! {} } }\n";
    let makes_macro = |name: &str| {
        format!(
            "macro_rules! make_{name} {{ () => {{ #[macro_export] macro_rules! {name} \
             {{ () => {{ fn {name}() {{}} }} }} }} }}\n"
        )
    };
    let facade = format!(
        "{pass}{}{}pass! {{ (make_one) }}\nbase::pass! {{ (make_two) }}\n",
        makes_macro("one"),
        makes_macro("two"),
    );
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nfacade = { path = \"../facade\" }\n",
        ),
        ("app/src/lib.rs", "facade::one! {}\nfacade::two! {}\n"),
        (
            "facade/Cargo.toml",
            "facade 2021\n[dependencies]\nbase = { path = \"../base\" }\n",
        ),
        ("facade/src/lib.rs", &facade),
        ("base/Cargo.toml", "base 2021"),
        ("base/src/lib.rs", pass),
    ]);
    assert_eq!(gaps(&graph), []);
    let expected = ["lib.rs crate::one", "lib.rs crate::two"];
    assert_eq!(functions(&graph), names(&expected));
}

/// As in rustc, `both!` never means an attribute or a derive, also if one of that name is nearer.
#[test]
fn a_call_does_not_mean_an_attribute() {
    let derive = "use proc_macro::TokenStream;\n\
        #[proc_macro_attribute]\npub fn both(_: TokenStream, item: TokenStream) -> TokenStream { item }\n\
        #[proc_macro_derive(Other)]\npub fn other(_: TokenStream) -> TokenStream { TokenStream::new() }\n";
    let graph = parse(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\ntools = { path = \"../tools\" }\nderive = { path = \"../derive\" }\n",
        ),
        (
            "app/src/lib.rs",
            "#[macro_use]\nextern crate tools;\nuse derive::{both, other};\nboth! {}\nother! {}\n",
        ),
        ("tools/Cargo.toml", "tools 2021"),
        (
            "tools/src/lib.rs",
            &format!("{}{}", exported("both", "both"), exported("other", "other")),
        ),
        (
            "derive/Cargo.toml",
            "derive 2021\n[lib]\nproc-macro = true\n",
        ),
        ("derive/src/lib.rs", derive),
    ]);
    assert_eq!(gaps(&graph), []);
    let expected = ["lib.rs crate::both", "lib.rs crate::other"];
    assert_eq!(functions(&graph), names(&expected));
}

/// `use bitflags::bitflags;` brings the macro. It brings no module, so `bitflags` in a path is still the package.
#[test]
fn a_macro_can_have_the_name_of_its_package() {
    let same = "[dependencies]\nsame = { path = \"../same\" }\n";
    let app = format!(
        "{same}both = {{ path = \"../both\" }}\nfacade = {{ path = \"../facade\" }}\nderive = {{ path = \"../derive\" }}\n"
    );
    let lib = "use same::same;\nsame! {}\nmod a { use same::same; same! {} mod b { same::same! {} } }\n\
        mod c { same::same! {} }\nmod d { facade::same! {} }\nmod e { use facade::*; same! {} }\n\
        mod f { use both::both; both! {} mod g { use super::both; both::inner! {} } }\n\
        mod h { use derive::derive; derive! {} }\n";
    let both = format!(
        "{}{}pub mod both {{ pub use crate::hidden as inner; }}\n",
        exported("both", "both"),
        exported("hidden", "inner"),
    );
    for edition in ["2018", "2021"] {
        let graph = parse(&[
            ("app/Cargo.toml", &format!("app {edition}\n{app}")),
            ("app/src/lib.rs", lib),
            ("same/Cargo.toml", "same 2021"),
            ("same/src/lib.rs", &exported("same", "same")),
            ("both/Cargo.toml", "both 2021"),
            ("both/src/lib.rs", &both),
            ("facade/Cargo.toml", &format!("facade 2021\n{same}")),
            ("facade/src/lib.rs", "pub use same::same;\n"),
            (
                "derive/Cargo.toml",
                "derive 2021\n[lib]\nproc-macro = true\n",
            ),
            (
                "derive/src/lib.rs",
                "use proc_macro::TokenStream;\n#[proc_macro]\npub fn derive(input: TokenStream) -> TokenStream { input }\n",
            ),
        ]);
        let gap = CallGap::Procedural {
            package: "derive 0.1.0".to_string(),
            name: "derive".to_string(),
        };
        assert_eq!(gaps(&graph), [("derive".to_string(), gap)], "{edition}");
        let expected = [
            "lib.rs crate::a::b::same",
            "lib.rs crate::a::same",
            "lib.rs crate::c::same",
            "lib.rs crate::d::same",
            "lib.rs crate::e::same",
            "lib.rs crate::f::both",
            "lib.rs crate::f::g::inner",
            "lib.rs crate::same",
        ];
        assert_eq!(functions(&graph), names(&expected), "{edition}");
    }
}

/// The types of the fields of each struct: `Desk: ::tools::Bulb -> dep`. The last part is the first line of the
/// docs of the item that the type is linked to.
fn fields(output: &ParserOutput) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let reports = resolve_types_of_trees(graph, &output.module_trees).expect("types");
    let mut fields = Vec::new();
    for node in graph.defined_types() {
        let TypeDefNode::Struct(node) = node else {
            continue;
        };
        for field in &node.fields {
            let id = field.type_id.uuid();
            let mut types = graph.type_graph().iter();
            let path = types.find_map(|node| match node {
                TypeNode::Named(named) if named.id().uuid() == id => Some(named.path.join("::")),
                _ => None,
            });
            let mut links = reports.iter().flat_map(|report| &report.relations);
            let target = links.find_map(|link| match link {
                TypeRelation::Ordinary { source, target } if source.uuid() == id => {
                    Some(target.as_any())
                }
                _ => None,
            });
            let docs = graph.defined_types().iter().find_map(|node| match node {
                TypeDefNode::Struct(node) if Some(node.id.as_any()) == target => {
                    node.docstring.clone()
                }
                _ => None,
            });
            let docs = docs.map(|docs| format!(" -> {}", docs.trim()));
            let path = path.expect("a path");
            fields.push(format!("{}: {path}{}", node.name, docs.unwrap_or_default()));
        }
    }
    fields.sort();
    fields
}

/// `app` has a `Bulb` too, and so has the test. What a macro makes says whose it means, in the words of rustc:
/// `::tools::Bulb` for that of another crate, `crate::Bulb` for that of the crate where the call stands.
#[test]
fn an_item_says_which_crate_a_macro_means() {
    let lamp = "#[macro_export]\nmacro_rules! lamp { ($name:ident) => { pub struct $name(pub $crate::Bulb); } }\n";
    let own = "#[macro_export]\nmacro_rules! own { ($name:ident) => {\n\
        mod $name { use {$crate::Bulb as One, $crate::Other}; pub struct Used(One, Other); }\n\
        ::light::with! { $crate::Bulb, $name }\nmacro_rules! later { ($n:ident) => { pub struct $n($crate::Bulb); } }\n\
        later! { Late } } }\n";
    let with = "#[macro_export]\nmacro_rules! with { ($p:path, $name:ident) => { pub struct Both($p, $crate::Bulb); } }\n";
    let bulb = "pub struct Bulb;\n";
    let output = output(&[
        (
            "app/Cargo.toml",
            "app 2021\n[dependencies]\nlight = { path = \"../tools\", package = \"tools\" }\n",
        ),
        (
            "app/src/lib.rs",
            &format!(
                "/// app\n{bulb}/// other\npub struct Other;\n{own}light::lamp! {{ Desk }}\nown! {{ a }}\n"
            ),
        ),
        (
            "app/tests/t.rs",
            &format!(
                "/// test\n{bulb}/// wrong\npub struct Other;\nmod t {{ app::own! {{ b }} }}\n"
            ),
        ),
        ("tools/Cargo.toml", "tools 2021"),
        ("tools/src/lib.rs", &format!("{bulb}{lamp}{with}")),
    ]);
    let expected = [
        // In the test
        "Both: $crate::app::Bulb -> app",
        "Both: $crate::tools::Bulb",
        // In the library
        "Both: $crate::tools::Bulb",
        "Both: crate::Bulb -> app",
        "Desk: $crate::tools::Bulb",
        "Late: $crate::app::Bulb -> app",
        "Late: crate::Bulb -> app",
        "Used: One -> app",
        "Used: One -> app",
        "Used: Other -> other",
        "Used: Other -> other",
    ];
    assert_eq!(fields(&output), expected);
    let graph = output.merged_graph.as_ref().expect("a graph");
    let mut calls = graph.macro_calls().iter();
    let desk = calls.find(|call| call.path.join("::") == "light::lamp");
    let made = desk.and_then(|call| call.made_text.as_deref());
    let made = made.expect("a text").replace(' ', "");
    assert_eq!(made, "pubstructDesk(pub::tools::Bulb);");
    // The way to a macro is written as before.
    let paths: BTreeSet<_> = graph
        .macro_calls()
        .iter()
        .map(|call| call.path.join("::"))
        .collect();
    let expected = ["::light::with", "app::own", "later", "light::lamp", "own"];
    assert_eq!(paths, names(&expected));
}

/// The text of such an item has the name of the library, which can also be that of a module. In a package of edition 2015 a path
/// also says that the macro has a later one.
#[test]
fn a_use_behind_a_script_says_which_crate_a_macro_means() {
    let uses = [
        ("use $crate::Tr;", vec!["$crate::tools::Tr"]),
        (
            "use $crate::{a::Tr, b::*};",
            vec!["$crate::tools::a::Tr", "$crate::tools::b::*"],
        ),
        (
            "use {std::fmt::Debug, $crate::Tr as _, $crate::{self as t}};",
            vec!["std::fmt::Debug", "$crate::tools::Tr", "$crate::tools"],
        ),
        ("use ::tools::Tr;", vec!["::tools::Tr"]),
        ("use tools::Tr;", vec!["tools::Tr"]),
    ];
    for edition in ["2015", "2021"] {
        for (made, expected) in &uses {
            let tools = format!(
                "#[macro_export]\nmacro_rules! make {{ () => {{ #[cfg(loud)] {made} }} }}\n"
            );
            let output = output(&[
                (
                    "app/Cargo.toml",
                    &format!("app {edition}\n[dependencies]\ntools = {{ path = \"../tools\" }}\n"),
                ),
                ("app/build.rs", "fn main() {}"),
                (
                    "app/src/lib.rs",
                    "#[macro_use] extern crate tools as other;\nmod tools {}\nmake! {}\n",
                ),
                ("tools/Cargo.toml", "tools 2021"),
                ("tools/src/lib.rs", &tools),
            ]);
            let graph = output.merged_graph.as_ref().expect("a graph");
            let used = graph
                .unread_items()
                .iter()
                .flat_map(|item| item.perhaps_used.iter().flatten());
            let used: Vec<_> = used.map(|path| path.join("::")).collect();
            let expected = expected.iter().map(|path| match (edition, *made) {
                ("2015", "use ::tools::Tr;") => format!("$packages{path}"),
                ("2015", "use tools::Tr;") => format!("$scope::{path}"),
                // This part is a path of its own.
                ("2015", _) if path.starts_with("std") => format!("$scope::{path}"),
                _ => path.to_string(),
            });
            assert_eq!(used, expected.collect::<Vec<_>>(), "{edition}, {made}");
        }
    }
}

/// A download does not change, but its build script can say something else in the next build. The value of the
/// variable is in the `[env]` table of the settings, where Cargo and ploke both read it: a result made with another
/// value would not hold (the script named the variable with `rerun-if-env-changed`).
#[test]
fn a_scan_that_knows_packages_sees_a_new_build() {
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path().canonicalize().expect("a folder");
    let load = "home/registry/src/index.crates.io-1949cf8c6b5b557f/load-0.1.0";
    let here = root.join("home/registry/src/index.crates.io-1949cf8c6b5b557f");
    let config = |kind: &str| {
        format!(
            "[source.crates-io]\nreplace-with = \"here\"\n[source.here]\ndirectory = \"{}\"\n[env]\nLOAD_KIND = \"{kind}\"\n",
            here.display()
        )
    };
    let script = "fn main() {\n println!(\"cargo:rerun-if-env-changed=LOAD_KIND\");\n\
                  println!(\"cargo:rustc-cfg={}\", std::env::var(\"LOAD_KIND\").unwrap());\n}\n";
    let library = format!(
        "#[cfg(first)]\n{}#[cfg(second)]\n{}",
        exported("load", "in_first"),
        exported("load", "in_second")
    );
    write_files(
        &root,
        &[
            ("app/.cargo/config.toml", &config("first")),
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nload = \"0.1\"\n",
            ),
            ("app/src/lib.rs", "load::load! {}\n"),
            (&format!("{load}/Cargo.toml"), "load 2021"),
            (&format!("{load}/build.rs"), script),
            (&format!("{load}/src/lib.rs"), &library),
            (&format!("{load}/.cargo-ok"), ""),
            (&format!("{load}/.cargo-checksum.json"), "{\"files\":{}}"),
        ],
    );
    let known = KnownPackages::in_home(root.join("home"));
    for (kind, made) in [("first", "in_first"), ("second", "in_second")] {
        write_files(&root, &[("app/.cargo/config.toml", &config(kind))]);
        let mut cargo = std::process::Command::new("cargo");
        cargo.args(["check", "--offline"]);
        cargo.env_remove("RUSTFLAGS").current_dir(root.join("app"));
        let done = cargo.output().expect("cargo runs");
        let error = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "{error}");
        // The second time, what the first scan has read is still right.
        for _ in 0..2 {
            let output = parse_crate_with_packages(&root.join("app"), &known);
            let graph = output.expect("parses").extract_merged_graph();
            let graph = graph.expect("a graph");
            assert_eq!(gaps(&graph), []);
            let made = format!("lib.rs crate::{made}");
            assert_eq!(functions(&graph), names(&[&made]));
        }
    }
}

/// Nor does the text of a download say which compiler the next build has.
#[test]
fn a_scan_that_knows_packages_sees_another_compiler() {
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path().canonicalize().expect("a folder");
    let load = "home/registry/src/index.crates.io-1949cf8c6b5b557f/load-0.1.0";
    let library = format!(
        "#[rustversion::before(1.80)]\n{}#[rustversion::since(1.80)]\n{}",
        exported("load", "in_old"),
        exported("load", "in_new")
    );
    write_files(
        &root,
        &[
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nload = \"0.1\"\n",
            ),
            ("app/src/lib.rs", "load::load! {}\n"),
            (
                &format!("{load}/Cargo.toml"),
                "load 2021\n[dependencies]\nrustversion = \"1\"\n",
            ),
            (&format!("{load}/src/lib.rs"), &library),
            (&format!("{load}/.cargo-ok"), ""),
        ],
    );
    let known = KnownPackages::in_home(root.join("home"));
    for (minor, made) in [(79, "in_old"), (80, "in_new")] {
        let said =
            format!(r#"{{"outputs":{{"1":{{"stdout":"rustc 1.{minor}.0 (0 2024-06-10)\n"}}}}}}"#);
        write_files(&root, &[("app/target/.rustc_info.json", &said)]);
        for _ in 0..2 {
            let output = parse_crate_with_packages(&root.join("app"), &known);
            let graph = output.expect("parses").extract_merged_graph();
            let made = format!("lib.rs crate::{made}");
            assert_eq!(functions(&graph.expect("a graph")), names(&[&made]));
        }
    }
}

/// `app` calls a macro of a download, one of a package with a `path`, and one that a download makes with the macro of
/// a patched package. Each scan gives what one without any knowledge gives, whatever has changed.
#[test]
fn a_scan_that_knows_packages_gives_the_same() {
    let dir = tempfile::tempdir().expect("a folder");
    let registry = |package: &str| {
        format!("home/registry/src/index.crates.io-1949cf8c6b5b557f/{package}-0.1.0")
    };
    let locked = |name: &str, source: bool, needs: &str| {
        let source = match source {
            true => "source = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
            false => "",
        };
        format!(
            "[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\n{source}dependencies = [{needs}]\n"
        )
    };
    let lock = [
        locked("app", false, "\"load\", \"top\", \"mine\""),
        locked("load", true, ""),
        locked("top", true, "\"low\""),
        locked("low", false, ""),
        locked("mine", false, ""),
    ];
    let manifest = "app 2021\n[dependencies]\nload = \"0.1\"\ntop = \"0.1\"\nmine = { path = \"../mine\" }\n\
                    [patch.crates-io]\nlow = { path = \"../low\" }\n";
    let top =
        "low::define! {}\n#[macro_export]\nmacro_rules! top { () => { $crate::defined! {} } }\n";
    let define = |name: &str| {
        format!(
            "#[macro_export]\nmacro_rules! define {{ () => {{\n\
             #[macro_export] macro_rules! defined {{ () => {{ fn {name}() {{}} }} }} }} }}\n"
        )
    };
    let (load, top_folder) = (registry("load"), registry("top"));
    let write = |files: &[(String, String)]| {
        let files: Vec<_> = files
            .iter()
            .map(|(path, text)| (&**path, &**text))
            .collect();
        write_files(dir.path(), &files);
    };
    let one = |path: &str, text: String| write(&[(path.to_string(), text)]);
    write(&[
        ("app/Cargo.toml".into(), manifest.into()),
        (
            "app/src/lib.rs".into(),
            "load::load! {}\ntop::top! {}\nmine::mine! {}\n".into(),
        ),
        ("app/Cargo.lock".into(), lock.concat()),
        ("mine/Cargo.toml".into(), "mine 2021".into()),
        ("mine/src/lib.rs".into(), exported("mine", "mine_1")),
        ("low/Cargo.toml".into(), "low 2021".into()),
        ("low/src/lib.rs".into(), define("low_1")),
        (format!("{load}/Cargo.toml"), "load 2021".into()),
        (format!("{load}/src/lib.rs"), exported("load", "load_1")),
        (format!("{load}/.cargo-ok"), String::new()),
        (
            format!("{top_folder}/Cargo.toml"),
            "top 2021\n[dependencies]\nlow = \"0.1\"\n".into(),
        ),
        (format!("{top_folder}/src/lib.rs"), top.into()),
        (format!("{top_folder}/.cargo-ok"), String::new()),
    ]);

    let known = KnownPackages::in_home(dir.path().join("home"));
    let scan = |known: &KnownPackages| {
        let output = parse_crate_with_packages(&dir.path().join("app"), known);
        let graph = output.expect("parses").extract_merged_graph();
        graph.expect("a graph")
    };
    let check = |made: [&str; 3]| {
        let graph = scan(&known);
        assert_eq!(gaps(&graph), []);
        let made = made.map(|name| format!("lib.rs crate::{name}"));
        let made: Vec<_> = made.iter().map(String::as_str).collect();
        assert_eq!(functions(&graph), names(&made));
        graph
    };
    let same_as_new = |graph: &ParsedCodeGraph| {
        let new = scan(&KnownPackages::in_home(dir.path().join("home")));
        assert_eq!(format!("{:?}", graph.graph), format!("{:?}", new.graph));
    };
    same_as_new(&check(["load_1", "low_1", "mine_1"]));
    same_as_new(&check(["load_1", "low_1", "mine_1"]));
    one("mine/src/lib.rs", exported("mine", "mine_2"));
    same_as_new(&check(["load_1", "low_1", "mine_2"]));
    one("low/src/lib.rs", define("low_2"));
    same_as_new(&check(["load_1", "low_2", "mine_2"]));

    // Nobody writes into a download. If one did, this would show that it is not read again.
    one(&format!("{load}/src/lib.rs"), exported("load", "load_2"));
    check(["load_1", "low_2", "mine_2"]);
    // Another package is there now, so all names are looked up again.
    one(
        &format!("{}/Cargo.toml", registry("new")),
        "new 2021".to_string(),
    );
    same_as_new(&check(["load_2", "low_2", "mine_2"]));
}

/// Before edition 2021, `[1, 2].into_iter()` does not find the method of the array, and whoever has written the name of the
/// method decides which edition counts.
#[test]
fn a_method_name_has_the_edition_of_its_author() {
    let macros = "\
#[macro_export] macro_rules! each { ($b:expr) => { $b.each() } }
#[macro_export] macro_rules! named { ($b:expr, $m:ident) => { $b.$m() } }
#[macro_export] macro_rules! nested { ($b:expr) => { $crate::each!($b.inner()) } }
#[macro_export] macro_rules! made { () => { fn go() { [1u8].made(); } } }";
    let calls = |code: &str| {
        let output = output(&[
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nbase = { path = \"../base\" }\n",
            ),
            ("app/src/lib.rs", code),
            ("base/Cargo.toml", "base 2018"),
            ("base/src/lib.rs", macros),
        ]);
        let all = reports(&output);
        let calls = all.iter().flat_map(|report| {
            let calls = report.code.method_calls.iter();
            calls.map(|(_, call)| (report.code.text(call.name).to_string(), call.edition))
        });
        calls.collect::<BTreeMap<_, _>>()
    };
    let base = Some(Edition::E2018);
    let wanted = |names: &[(&str, Option<Edition>)]| {
        let names = names.iter().map(|(name, own)| (name.to_string(), *own));
        names.collect::<BTreeMap<_, _>>()
    };
    let code = "fn go() { base::each!([1u8]); base::named!([1u8], named); [1u8].own(); }";
    let expected = [("each", base), ("named", None), ("own", None)];
    assert_eq!(calls(code), wanted(&expected));
    let expected = [("each", base), ("inner", base)];
    assert_eq!(
        calls("fn go() { base::nested!([1u8]); }"),
        wanted(&expected)
    );
    assert_eq!(calls("base::made!();"), wanted(&[("made", base)]));
}

/// Which of the names `Debug`, `test` and `thread_local` may not be those of the prelude, in the order of the text.
fn hidden_by(line: &str) -> Vec<String> {
    let app = "app 2021\n[dependencies]\nabsent = \"1\"\nplain = { path = \"../plain\" }\n\
               mixed = { path = \"../mixed\" }\ntorn = { path = \"../torn\" }\n\
               scripted = { path = \"../scripted\" }\nmacros = { path = \"../macros\" }\n";
    let lib =
        format!("{line}\n#[derive(Debug)] struct S;\n#[test] fn t() {{}}\nthread_local! {{}}\n");
    let plain = exported("one", "one");
    let torn = format!("{plain}mod bad;\n");
    let macros =
        "use proc_macro::TokenStream as T;\n#[proc_macro] pub fn two(item: T) -> T { item }\n";
    let graph = parse(&[
        ("app/Cargo.toml", app),
        ("app/src/lib.rs", &lib),
        ("plain/Cargo.toml", "plain 2021"),
        ("plain/src/lib.rs", &plain),
        (
            "mixed/Cargo.toml",
            "mixed 2021\n[dependencies]\nmacros = { path = \"../macros\" }\n",
        ),
        ("mixed/src/lib.rs", &plain),
        ("torn/Cargo.toml", "torn 2021"),
        ("torn/src/lib.rs", &torn),
        ("torn/src/bad.rs", "fn ( {\n"),
        ("scripted/Cargo.toml", "scripted 2021"),
        ("scripted/build.rs", "fn main() {}\n"),
        ("scripted/src/lib.rs", &plain),
        (
            "macros/Cargo.toml",
            "macros 2021\n[lib]\nproc-macro = true\n",
        ),
        ("macros/src/lib.rs", macros),
    ]);
    let of_std = CallGap::OtherPackage("std".to_string());
    let hidden = gaps(&graph).into_iter().filter(|(_, gap)| *gap != of_std);
    hidden.map(|(name, _)| name).collect()
}

/// The programs `prelude_*` of `tests/rustc_reach/hidden.txt` run such a macro.
#[test]
fn a_package_that_is_not_known_can_hide_the_prelude() {
    for line in [
        "#[macro_use] extern crate absent;",
        "#[macro_use] extern crate mixed;",
        "#[macro_use] extern crate torn;",
        "#[macro_use] extern crate scripted;",
        "#[macro_use] extern crate plain; #[macro_use] extern crate mixed as other;",
        "#[macro_use] extern crate mixed as other; #[macro_use] extern crate plain;",
    ] {
        assert_eq!(hidden_by(line), ["Debug", "test", "thread_local"], "{line}");
    }
    // Derives and attributes are not found by the text above.
    let unread = "#[macro_use] #[path = \"../../../outside.rs\"] mod gone;";
    assert_eq!(hidden_by(unread), ["thread_local"]);
}

/// `use absent::*` too: rustc refuses a name that a glob and the prelude have (E0659).
#[test]
fn what_cannot_hide_the_prelude() {
    for line in [
        "",
        "use absent::*;",
        "extern crate absent;",
        "#[macro_use(other)] extern crate absent;",
        "#[macro_use] extern crate plain;",
        "#[macro_use] extern crate macros;",
        "#[macro_use] extern crate std as other;",
        "mixed::unknown! {}",
    ] {
        let unknown = line.contains("unknown").then_some("mixed::unknown");
        assert_eq!(hidden_by(line), Vec::from_iter(unknown), "{line}");
    }
}

/// A `use` with the name goes before the prelude without a word, whoever makes the macro that it leads to: no
/// `AmbiguityKind` of rustc is about that. The programs `use_*` of `tests/rustc_reach/fool.txt` run such a macro.
#[test]
fn a_use_that_says_the_name_can_hide_the_prelude() {
    const NAMES: &str = "{Debug, test, thread_local}";
    let all = |line: &str| line.replace("NAMES", NAMES);
    // The three names, without the macros that are not read themselves
    let hidden_by = |line: &str| {
        let mut hidden = hidden_by(&all(line));
        hidden.retain(|name| ["Debug", "test", "thread_local"].contains(&&**name));
        hidden
    };
    for line in [
        "use mixed::NAMES;",
        "use mixed::{x as Debug, y as test, z as thread_local};",
        "use mixed::deep::NAMES;",
        "use torn::NAMES;",
        "use scripted::NAMES;",
        // A module of our own that passes on what it has from there
        "mod inner { pub use mixed::*; } use inner::NAMES;",
        "mod inner { pub(crate) use mixed::NAMES; } use self::inner::NAMES;",
        "mod deep { pub use mixed::*; } mod inner { pub use crate::deep::*; } use inner::NAMES;",
        "use mixed::{x, y, z}; mod inner { } use self::{x as Debug, y as test, z as thread_local};",
        // What is not read in the module can make such a `use`.
        "mod inner { #[derive(mixed::Make)] struct Lid; } use inner::NAMES;",
        "mod inner { #[mixed::make] struct Lid; } use inner::NAMES;",
        "mod inner { mixed::make! {} } use inner::NAMES;",
        "mod inner { use mixed::Clone; #[derive(Clone)] struct Lid; } use inner::NAMES;",
        "mod inner { use mixed::derive; #[derive(Clone)] struct Lid; } use inner::NAMES;",
        "mod inner { use mixed::bench; #[bench] fn lid() {} } use inner::NAMES;",
        "macro_rules! lid { () => { #[derive(mixed::Make)] struct Lid; } }\nmod inner { lid! {} } use inner::NAMES;",
        "use crate::gone::NAMES;",
        // The `use` goes before a glob too.
        "use mixed::NAMES; use plain::*;",
    ] {
        assert_eq!(hidden_by(line), ["Debug", "test", "thread_local"], "{line}");
    }
    for line in [
        "use std::{fmt::Debug, thread_local};",
        // These do not say the name, or bring no macro.
        "use mixed::{Debug as _, test as other};",
        "use mixed::thread_local::{self};",
        "mod inner { use mixed::NAMES; }",
        // Modules of our own in which all is read
        "mod inner { pub(crate) struct Lid; } use self::inner::NAMES;",
        "mod inner { #[derive(Clone)] struct Lid; #[test] fn lid() {} } use inner::NAMES;",
        "mod inner { use std::clone::Clone; #[derive(Clone)] struct Lid; } use inner::NAMES;",
        "mod inner { thread_local! {} pub use plain::*; } use inner::NAMES;",
        "macro_rules! lid { () => { #[derive(Clone)] struct Lid; } }\nmod inner { lid! {} } use inner::NAMES;",
        "mod one { pub use crate::two::*; } mod two { pub use crate::one::*; } use one::NAMES;",
        "#[derive(mixed::Make)] struct Lid; mod inner {} use inner::NAMES;",
    ] {
        assert_eq!(hidden_by(line), Vec::<String>::new(), "{line}");
    }
    // Only one of them
    assert_eq!(hidden_by("use mixed::test;"), ["test"]);
    // Read in full, and nothing that it needs has a macro that is not known. rustc refuses a `use` of nothing, so in an item it
    // is a gap of another kind.
    assert_eq!(
        hidden_by("use plain::NAMES;"),
        ["Debug", "test", "thread_local"]
    );
}

/// `derive` is a macro of the prelude too, so every derive below such a `use` can be something else.
#[test]
fn a_use_that_says_derive_can_hide_it() {
    for (line, is_hidden) in [
        ("use mixed::derive;", true),
        ("use mixed::x as derive;", true),
        ("use absent::derive;", true),
        ("mod inner { pub use mixed::*; } use inner::derive;", true),
        ("mod inner {} use inner::derive;", false),
        ("use core::prelude::v1::derive;", false),
        (
            "mod inner { pub(crate) use core::prelude::v1::derive; } use inner::*;",
            false,
        ),
        ("use mixed::*;", false),
        ("use mixed::derive as other;", false),
        ("mod inner { use mixed::derive; }", false),
    ] {
        let wanted: &[&str] = if is_hidden { &["Debug"] } else { &[] };
        assert_eq!(hidden_by(line), wanted, "{line}");
    }
}

/// The cause says which line it is, also if that stands below the call.
#[test]
fn the_cause_names_the_use_that_can_hide_the_prelude() {
    let files = |lib: &str| {
        parse(&[
            (
                "app/Cargo.toml",
                "app 2021\n[dependencies]\nfront = { path = \"../front\" }\n",
            ),
            ("app/src/lib.rs", lib),
            (
                "front/Cargo.toml",
                "front 2021\n[dependencies]\next = { path = \"../ext\" }\n",
            ),
            ("front/src/lib.rs", "#[derive(ext::Make)] pub struct Lid;\n"),
            ("ext/Cargo.toml", "ext 2021\n[lib]\nproc-macro = true\n"),
            (
                "ext/src/lib.rs",
                "use proc_macro::TokenStream as T;\n#[proc_macro_derive(Make)] pub fn make(_: T) -> T { T::new() }\n",
            ),
        ])
    };
    let wanted = CallGap::Unreadable {
        package: "front 0.1.0".to_string(),
        error: "`use front::other` can bring a macro of this name: a procedural macro of `ext 0.1.0` can make more"
            .to_string(),
    };
    for lib in [
        "use front::other as thread_local; thread_local! {}",
        "thread_local! {} use front::other as thread_local;",
    ] {
        let found = gaps(&files(lib));
        assert_eq!(
            found,
            [("thread_local".to_string(), wanted.clone())],
            "{lib}"
        );
    }
}
