//! What a build script told Cargo decides which items a package has. ploke reads it from what Cargo saved.
//!
//! These tests run the Cargo that is installed, on small packages without dependencies. So they also tell when
//! Cargo saves it in another form.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use itertools::Itertools as _;
use ploke_core::Answer;
use syn_parser::discovery::{BuildScript, GapCause, ScriptDoubt, run_discovery_phase};
use syn_parser::parser::bodies::UseKind;
use syn_parser::parser::graph::{GraphAccess as _, ParsedCodeGraph};
use syn_parser::parser::nodes::{AnyNodeId, CallGap, CallOutcome};
use syn_parser::resolve::type_resolution_v2::bodies::{LeadTo, resolve_types_and_bodies};
use syn_parser::try_run_phases_and_merge;

/// `edition` stands for that of the test.
const MANIFEST: &str = "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"EDITION\"\n\
    [lib]\npath = \"src/lib.rs\"\n[features]\ndefault = [\"std\"]\nstd = []\nextra = []\nother = []\n";

const SCRIPT: &str = r#"
use std::{env, fs, path::Path};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=words.txt");
    println!("cargo:rustc-cfg=probed");
    println!("cargo:rustc-cfg=abi=\"v2\"");
    println!("cargo:rustc-cfg=feature=\"found\"");
    if env::var_os("CARGO_FEATURE_EXTRA").is_some() {
        println!("cargo:rustc-cfg=with_extra");
    }
    let out = env::var("OUT_DIR").unwrap();
    println!("cargo:rustc-env=GENERATED={}/second.rs", out);
    let made = "pub fn generated() {}\nmacro_rules! make { ($n:ident) => { pub fn $n() {} } }\nmake! { by_macro }";
    fs::write(Path::new(&out).join("first.rs"), made).unwrap();
    fs::write(Path::new(&out).join("second.rs"), "pub fn second() {}").unwrap();
}
"#;

const LIBRARY: &str = r#"
#[cfg(probed)] pub fn if_probed() {}
#[cfg(not(probed))] pub fn if_not_probed() {}
#[cfg(abi = "v2")] pub fn if_v2() {}
#[cfg(abi = "v1")] pub fn if_v1() {}
#[cfg(feature = "found")] pub fn if_found() {}
#[cfg(with_extra)] pub fn if_extra() {}
include!(concat!(env!("OUT_DIR"), "/first.rs"));
make! { after }
pub mod inner { include!(env!("GENERATED")); }
"#;

struct Package {
    folder: tempfile::TempDir,
}

impl Package {
    fn new(edition: &str, files: &[(&str, &str)]) -> Self {
        let package = Self {
            folder: tempfile::tempdir().expect("a folder"),
        };
        let usual = [
            ("Cargo.toml", MANIFEST),
            ("build.rs", SCRIPT),
            ("words.txt", "one"),
            ("src/lib.rs", LIBRARY),
        ];
        for (path, text) in usual.iter().chain(files) {
            package.write(path, &text.replace("EDITION", edition));
        }
        package
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.path().join(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        fs::write(path, text).expect("a file");
    }

    fn cargo(&self, arguments: &[&str]) {
        let done = Command::new("cargo")
            .args(arguments)
            .current_dir(self.path())
            .env_remove("RUSTFLAGS")
            .output()
            .expect("cargo runs");
        let text = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "cargo {arguments:?}: {text}");
    }

    fn parse(&self, below: &str) -> ParsedCodeGraph {
        let output = try_run_phases_and_merge(&self.path().join(below));
        output.expect("parses").merged_graph.expect("a graph")
    }

    /// Everything that Cargo has saved.
    fn saved(&self, ending: &str) -> Vec<PathBuf> {
        let files = walkdir::WalkDir::new(self.path().join("target"));
        let files = files.into_iter().flatten().map(|file| file.into_path());
        files.filter(|file| file.ends_with(ending)).collect()
    }
}

fn functions(graph: &ParsedCodeGraph) -> Vec<&str> {
    let functions = graph.functions().iter();
    functions.map(|node| node.name.as_str()).sorted().collect()
}

fn script(graph: &ParsedCodeGraph) -> &BuildScript {
    let context = graph.crate_context.as_ref().expect("a context");
    context.build_script.as_ref().expect("a build script")
}

fn cause(graph: &ParsedCodeGraph) -> &GapCause {
    match script(graph) {
        BuildScript::Gap(gap) => &gap.cause,
        BuildScript::Ran(run) => panic!("no gap: {run:?}"),
    }
}

/// Every item that the script brings, and none that it takes away.
const WITH_SCRIPT: [&str; 7] = [
    "after",
    "by_macro",
    "generated",
    "if_found",
    "if_probed",
    "if_v2",
    "second",
];

#[test]
fn the_saved_result_of_a_build_script_decides_which_items_exist() {
    for edition in ["2015", "2021"] {
        let package = Package::new(edition, &[]);
        package.cargo(&["check"]);
        let graph = package.parse("");
        assert_eq!(script(&graph).kind_str(), "Read", "{edition}");
        assert_eq!(functions(&graph), WITH_SCRIPT, "{edition}");
        assert!(graph.undecided_cfgs.is_empty(), "{edition}");
        let not_expanded = graph.macro_calls().iter();
        let mut not_expanded = not_expanded.filter(|call| call.outcome != CallOutcome::Expanded);
        assert_eq!(not_expanded.next(), None, "{edition}");
    }
}

#[test]
fn without_a_saved_result_the_graph_says_what_is_missing_and_what_to_do() {
    let package = Package::new("2021", &[]);
    // For another profile. The script can give other results there.
    package.cargo(&["check", "--release"]);
    let graph = package.parse("");
    assert_eq!(
        cause(&graph),
        &GapCause::NotSaved(package.path().join("target"))
    );
    let problem = script(&graph).problem().expect("a problem");
    assert!(
        problem.contains("run `cargo check -p pkg@0.1.0` in `"),
        "{problem}"
    );
    assert_eq!(functions(&graph), ["if_not_probed"]);
    let undecided: Vec<_> = graph.undecided_cfgs.iter().collect();
    assert_eq!(
        undecided,
        ["abi = \"v1\"", "abi = \"v2\"", "probed", "with_extra"]
    );
    let gaps: Vec<_> = graph
        .macro_calls()
        .iter()
        .map(|call| &call.outcome)
        .collect();
    let by_script = CallOutcome::Gap(CallGap::BuildScript(problem));
    assert_eq!(
        gaps,
        [&by_script, &CallOutcome::Gap(CallGap::NotFound), &by_script]
    );
}

#[test]
fn the_result_for_the_same_features_is_taken() {
    let package = Package::new("2021", &[]);
    package.cargo(&["check", "--features", "extra"]);
    let graph = package.parse("");
    let expected = GapCause::OtherFeatures {
        built: vec!["default, extra, std".to_string()],
        wanted: vec!["default".to_string(), "std".to_string()],
    };
    assert_eq!(cause(&graph), &expected);

    // The script does not ask for these, so its result is the same with them.
    package.cargo(&["check", "--no-default-features", "--features", "other"]);
    assert_eq!(functions(&package.parse("")), WITH_SCRIPT);

    // A newer one with a feature that counts does not replace it.
    package.write("src/lib.rs", &format!("{LIBRARY}\n// changed\n"));
    fs::remove_dir_all(package.path().join("target")).expect("removed");
    package.cargo(&["check"]);
    package.cargo(&["check", "--features", "extra"]);
    let graph = package.parse("");
    assert_eq!(script(&graph).kind_str(), "Read");
    assert_eq!(functions(&graph), WITH_SCRIPT);
}

/// Two packages of one name are in the same folder.
#[test]
fn the_result_of_another_package_with_the_same_name_is_not_taken() {
    let other = MANIFEST.replace("0.1.0", "0.2.0")
        + "[dependencies]\nold = { path = \"old\", package = \"pkg\" }\n";
    let files = [
        ("Cargo.toml", other.as_str()),
        (
            "build.rs",
            "fn main() { println!(\"cargo::rustc-cfg=newer\"); }",
        ),
        (
            "src/lib.rs",
            "#[cfg(newer)] pub fn newer() {}\n#[cfg(probed)] pub fn older() {}",
        ),
        ("old/Cargo.toml", MANIFEST),
        ("old/build.rs", SCRIPT),
        ("old/src/lib.rs", LIBRARY),
    ];
    let package = Package::new("2021", &files);
    package.cargo(&["check"]);
    assert_eq!(package.saved("run/stdout").len(), 2);
    let graph = package.parse("");
    assert_eq!(functions(&graph), ["newer"]);
    // Opened by itself, `old` is not built in the folder of the other one. So Cargo's rule for workspaces says.
    let old = package.parse("old");
    assert_eq!(script(&old).kind_str(), "NotSaved");
    package.cargo(&["check", "--manifest-path", "old/Cargo.toml"]);
    assert_eq!(functions(&package.parse("old")), WITH_SCRIPT);
}

fn set_time(file: &Path, seconds: u64) {
    let time = SystemTime::now() + Duration::from_secs(seconds);
    let file = fs::File::options().write(true).open(file).expect("opens");
    file.set_modified(time).expect("a time");
}

#[test]
fn a_result_that_is_older_than_its_sources_is_used_with_a_doubt() {
    let package = Package::new("2021", &[]);
    package.cargo(&["check"]);
    let doubt = || {
        let graph = package.parse("");
        assert_eq!(functions(&graph), WITH_SCRIPT);
        script(&graph).run().expect("a result").doubt.clone()
    };
    set_time(&package.path().join("src/lib.rs"), 60);
    assert_eq!(doubt(), None);
    let words = package.path().join("words.txt");
    set_time(&words, 60);
    assert_eq!(doubt(), Some(ScriptDoubt::InputChanged(words)));
    let file = package.path().join("build.rs");
    set_time(&file, 60);
    assert_eq!(doubt(), Some(ScriptDoubt::ScriptChanged(file)));
}

#[test]
fn the_build_folder_is_the_one_in_the_settings_of_cargo() {
    for setting in [
        "target-dir = \"elsewhere\"",
        "build-dir = \"{workspace-root}/elsewhere\"",
    ] {
        let config = format!("[build]\n{setting}\n");
        let package = Package::new("2021", &[(".cargo/config.toml", &config)]);
        package.cargo(&["check"]);
        assert!(package.path().join("elsewhere/debug/build").is_dir());
        assert_eq!(functions(&package.parse("")), WITH_SCRIPT, "{setting}");
    }
    let unknown = "[build]\nbuild-dir = \"{workspace-path-hash}/x\"\n";
    let package = Package::new("2021", &[(".cargo/config.toml", unknown)]);
    let graph = package.parse("");
    assert!(matches!(cause(&graph), GapCause::BuildFolder(_)));
}

#[test]
fn a_member_of_a_workspace_is_built_in_the_folder_of_the_workspace() {
    let files = [
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"parts/*\"]\nresolver = \"2\"\n",
        ),
        ("parts/a/Cargo.toml", MANIFEST),
        ("parts/a/build.rs", SCRIPT),
        ("parts/a/src/lib.rs", LIBRARY),
    ];
    let package = Package::new("2021", &files);
    package.cargo(&["check", "-p", "pkg"]);
    assert_eq!(functions(&package.parse("parts/a")), WITH_SCRIPT);
}

/// Cargo before 2026 has `build/<name>-<number>` for the output and `.fingerprint/<name>-<number>` for the record.
#[test]
fn the_older_form_of_the_build_folder_is_read_too() {
    let package = Package::new("2021", &[]);
    package.cargo(&["check"]);
    let debug = package.path().join("target/debug");
    let build = debug.join("build");
    let units: Vec<_> = fs::read_dir(build.join("pkg")).expect("units").collect();
    assert_eq!(units.len(), 3);
    for unit in units {
        let unit = unit.expect("a unit").path();
        let number = unit.file_name().expect("a number").to_string_lossy();
        let name = format!("pkg-{number}");
        let place = build.join(&name);
        fs::create_dir_all(debug.join(".fingerprint")).expect("a folder");
        fs::rename(
            unit.join("fingerprint"),
            debug.join(".fingerprint").join(&name),
        )
        .expect("moved");
        fs::rename(unit.join("out"), &place).expect("moved");
        if unit.join("run").is_dir() {
            let files = place.with_extension("files");
            fs::rename(&place, &files).expect("moved");
            fs::create_dir(&place).expect("a folder");
            fs::rename(&files, place.join("out")).expect("moved");
            fs::rename(unit.join("run/stdout"), place.join("output")).expect("moved");
            fs::rename(unit.join("run/root-output"), place.join("root-output")).expect("moved");
        }
    }
    fs::remove_dir_all(build.join("pkg")).expect("removed");
    assert_eq!(functions(&package.parse("")), WITH_SCRIPT);
}

/// A dependency is read for its macros. It is built in the folder of the package that uses it.
#[test]
fn a_macro_that_a_build_script_brings_can_be_called_from_another_package() {
    let tools = "#[cfg(probed)] #[macro_export] macro_rules! probed { () => { pub fn from_cfg() {} } }\n\
        include!(concat!(env!(\"OUT_DIR\"), \"/macros.rs\"));\n";
    let tools_script = "fn main() { println!(\"cargo::rustc-cfg=probed\");\n\
        let file = std::path::Path::new(&std::env::var(\"OUT_DIR\").unwrap()).join(\"macros.rs\");\n\
        std::fs::write(file, \"#[macro_export] macro_rules! written { () => { pub fn from_file() {} } }\").unwrap(); }";
    let manifest = MANIFEST.replace("pkg", "tools");
    let app = format!("{MANIFEST}[dependencies]\ntools = {{ path = \"tools\" }}\n");
    let files = [
        ("Cargo.toml", app.as_str()),
        ("build.rs", "fn main() {}"),
        ("src/lib.rs", "tools::probed! {}\ntools::written! {}\n"),
        ("tools/Cargo.toml", &manifest),
        ("tools/build.rs", tools_script),
        ("tools/src/lib.rs", tools),
    ];
    let package = Package::new("2021", &files);
    assert_eq!(functions(&package.parse("")), [""; 0]);
    package.cargo(&["check"]);
    assert_eq!(functions(&package.parse("")), ["from_cfg", "from_file"]);
}

/// A rescan compares this hash and reads a package again only if it is another one.
#[test]
fn a_change_of_the_saved_result_changes_the_hash_of_the_inputs() {
    let package = Package::new("2021", &[]);
    let hash = || {
        let folder = package.path().to_path_buf();
        let found = run_discovery_phase(None, &[folder.clone()]).expect("discovery");
        found.crate_contexts[&folder].inputs_hash.expect("a hash")
    };
    let mut hashes = vec![hash()];
    // The versions in it decide which macros a dependency has.
    package.cargo(&["generate-lockfile"]);
    hashes.push(hash());
    package.cargo(&["check"]);
    hashes.push(hash());
    assert_eq!(hash(), hashes[2]);
    let written = package.saved("out/second.rs").pop().expect("a file");
    fs::write(written, "pub fn third() {}").expect("written");
    hashes.push(hash());
    let output = package.saved("run/stdout").pop().expect("an output");
    let text = fs::read_to_string(&output).expect("reads") + "cargo::rustc-cfg=more\n";
    fs::write(output, text).expect("written");
    hashes.push(hash());
    for (at, one) in hashes.iter().enumerate() {
        assert!(!hashes[..at].contains(one), "change {at}");
    }
}

#[test]
fn include_brings_the_items_of_a_file_beside_the_one_with_the_call() {
    let manifest = "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"EDITION\"\n[lib]\npath = \"src/lib.rs\"\n[package.metadata]\nx = 1\n";
    let files = [
        ("Cargo.toml", manifest),
        (
            "src/lib.rs",
            "macro_rules! before { () => { pub fn by_before() {} } }\n\
             macro_rules! brings { ($file:literal) => { include! { $file } } }\n\
             pub mod a { include!(\"parts/first.rs\"); }\nstd::include!(\"parts/second.in\",);\n\
             brings! { \"parts/third.rs\" }\nlater! {}\n\
             include!(\"parts/none.rs\");\ninclude!(concat!(env!(\"NOBODY\"), \"/x.rs\"));\ninclude!(\"../value.rs\");\n\
             include!(\"../deep.rs\");\n",
        ),
        (
            "src/parts/first.rs",
            "/// Docs.\npub fn first() {}\nbefore! {}\ninclude!(\"nested.rs\");\n",
        ),
        (
            "src/parts/nested.rs",
            "pub struct Nested; impl Nested { pub fn method(&self) {} }\n",
        ),
        (
            "src/parts/second.in",
            "macro_rules! later { () => { pub fn by_later() {} } }\n#[cfg(windows)] fn no() {}\n",
        ),
        ("src/parts/third.rs", "pub fn third() {}\n"),
        ("value.rs", "[1, 2]\n"),
        // Rust would read `outer/beside.rs`.
        ("deep.rs", "pub mod outer { pub mod beside; }\n"),
        ("src/outer/beside.rs", "pub fn wrong() {}\n"),
    ];
    for edition in ["2015", "2021"] {
        let package = Package::new(edition, &files);
        fs::remove_file(package.path().join("build.rs")).expect("removed");
        let graph = package.parse("");
        let found = functions(&graph);
        assert_eq!(
            found,
            ["by_before", "by_later", "first", "third"],
            "{edition}"
        );
        let first = graph.functions().iter().find(|node| node.name == "first");
        let first = first.expect("it is there");
        assert_eq!(first.docstring.as_deref(), Some("Docs."), "{edition}");
        let call = first.span.call().expect("made by a call");
        let call = graph.macro_calls().iter().find(|one| one.id == call);
        let text = call.and_then(|call| call.made_text.as_deref());
        assert!(
            text.expect("its text").contains("pub fn first() {}"),
            "{edition}"
        );
        let method = graph.impls().iter().flat_map(|node| &node.methods);
        assert_eq!(method.count(), 1, "{edition}");
        let gaps = graph
            .macro_calls()
            .iter()
            .filter_map(|call| match &call.outcome {
                CallOutcome::Gap(gap) => Some(gap.to_string()),
                _ => None,
            });
        let gaps: Vec<_> = gaps.sorted().collect();
        let [missing, unknown, value] = &gaps[..] else {
            panic!("{edition}: {gaps:?}");
        };
        let [beside] = graph.unread_items() else {
            panic!("{edition}: {:?}", graph.unread_items());
        };
        assert_eq!(beside.text, "mod beside ;", "{edition}");
        assert_eq!(beside.cause.kind_str(), "NoFile", "{edition}");
        assert!(missing.contains("parts/none.rs"), "{missing}");
        assert!(
            unknown.contains("cannot work out `env ! (\"NOBODY\")`"),
            "{unknown}"
        );
        assert!(value.contains("not a list of items"), "{value}");
    }
}

/// What `fill()` in the function `ask` runs, by the docs. `?` if that is open.
fn call_in_ask(package: &Package) -> String {
    let mut output = try_run_phases_and_merge(package.path()).expect("parses");
    let trees = output.extract_module_trees();
    let graph = output.extract_merged_graph().expect("a graph");
    let bodies = resolve_types_and_bodies(&graph, &trees).expect("bodies").1;
    let uses = bodies.bodies.iter().flat_map(|body| &body.uses);
    let mut calls = uses.filter(|one| one.kind == UseKind::Call);
    let call = calls.next().expect("one call");
    assert!(calls.next().is_none());
    let functions = graph.functions().iter();
    let docs: Vec<_> = functions
        .map(|node| (AnyNodeId::from(node.id), &node.docstring))
        .collect();
    match &call.leads {
        Answer::All(found) => found
            .iter()
            .map(|lead| match &lead.to {
                LeadTo::Item(id) => {
                    let own = docs.iter().find(|(own, _)| *own == AnyNodeId::from(*id));
                    own.and_then(|(_, docs)| docs.as_deref())
                        .expect("docs")
                        .trim()
                }
                other => panic!("{other:?}"),
            })
            .join(", "),
        Answer::AtLeast(_) => "?".to_string(),
    }
}

/// Only what the script said the last time, for the same sources and features, is the answer. After everything else Cargo runs
/// it again, and it can say something else: each doubt here stands for a build that calls the other function.
#[test]
fn a_call_that_the_script_decides_is_certain_only_if_its_result_is() {
    let text = r#"fn main() {
        println!("cargo:rerun-if-changed=build.rs");
        println!("cargo:rerun-if-changed=words.txt");
        println!("cargo:rustc-check-cfg=cfg(loud, calm)");
        println!("cargo:rustc-cfg=calm");
        let words = std::fs::read_to_string("words.txt").unwrap();
        assert!(words != "stop");
        if words == "loud" || std::env::var_os("CARGO_FEATURE_EXTRA").is_some() {
            println!("cargo:rustc-cfg=loud");
        }
    }"#;
    let library = "#[cfg(loud)] /// loud\n pub fn fill() {} #[cfg(not(loud))] /// quiet\n pub fn fill() {}\n\
        pub fn ask() { fill() }";
    let calm = library.replace("(loud)", "(calm)");
    let new = || {
        let files = [
            ("build.rs", text),
            ("src/lib.rs", library),
            ("rust-toolchain", "1.101.0\n"),
        ];
        Package::new("2021", &files)
    };
    let package = new();
    assert_eq!(call_in_ask(&package), "?", "no build yet");
    package.cargo(&["check", "--features", "extra"]);
    assert_eq!(call_in_ask(&package), "?", "other features");
    package.cargo(&["check"]);
    assert_eq!(call_in_ask(&package), "quiet");

    package.write("words.txt", "loud");
    set_time(&package.path().join("words.txt"), 5);
    assert_eq!(call_in_ask(&package), "?", "an input is newer");

    // Two results for the same features, and nothing says why. What both said stays.
    package.write("words.txt", "loud");
    package.cargo(&["check", "--config", "profile.dev.opt-level=1"]);
    let graph = package.parse("");
    let doubt = &script(&graph).run().expect("a result").doubt;
    assert_eq!(*doubt, Some(ScriptDoubt::Disagrees));
    assert_eq!(call_in_ask(&package), "?", "two results");
    package.write("src/lib.rs", &calm);
    assert_eq!(call_in_ask(&package), "loud", "both said `calm`");

    package.write("src/lib.rs", library);
    package.cargo(&["check"]);
    assert_eq!(call_in_ask(&package), "loud");

    let file = package.path().join("build.rs");
    set_time(&file, 60);
    assert_eq!(call_in_ask(&package), "?", "the script is newer");
    package.write("src/lib.rs", &calm);
    assert_eq!(
        call_in_ask(&package),
        "?",
        "the script is newer, and could say less"
    );

    // A script that stops leaves nothing.
    let package = new();
    package.write("words.txt", "stop");
    let done = Command::new("cargo")
        .arg("check")
        .current_dir(package.path())
        .output();
    assert!(!done.expect("cargo runs").status.success());
    assert_eq!(call_in_ask(&package), "?", "the script stopped");
}
