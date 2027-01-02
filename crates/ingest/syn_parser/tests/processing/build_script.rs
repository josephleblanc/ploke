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
    /// The folder of the package: that of the temporary folder, or `pkg` in it.
    root: PathBuf,
}

impl Package {
    fn new(edition: &str, files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let package = Self {
            root: folder.path().to_path_buf(),
            folder,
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

    /// A package in `pkg` of a temporary folder, with `above` in that folder: settings of Cargo that count
    /// for every package below, as for the members of a workspace.
    fn under(edition: &str, files: &[(&str, &str)], above: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path().join("pkg");
        let package = Self { folder, root };
        for (path, text) in above {
            let file = package.folder.path().join(path);
            fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
            fs::write(file, text).expect("a file");
        }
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
        &self.root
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

fn doubt(graph: &ParsedCodeGraph) -> Option<ScriptDoubt> {
    script(graph).run().expect("a result").doubt.clone()
}

/// A script that does not say what it reads: Cargo runs it again when any file of the package is newer
/// (`last_modified_file` of `src/sources/path.rs`).
const WHOLE_PACKAGE: &str = r#"
fn main() {
    println!("cargo:rustc-cfg=probed");
}
"#;

/// Needs nothing that a build script writes.
const SIMPLE_LIBRARY: &str =
    "#[cfg(probed)] pub fn if_probed() {}\n#[cfg(not(probed))] pub fn if_not_probed() {}\n";

#[test]
fn a_script_that_names_no_input_runs_again_when_a_file_of_the_package_is_newer() {
    let package = Package::new(
        "2021",
        &[("build.rs", WHOLE_PACKAGE), ("src/lib.rs", SIMPLE_LIBRARY)],
    );
    package.cargo(&["check"]);
    assert_eq!(doubt(&package.parse("")), None);
    let file = package.path().join("src/other.rs");
    package.write("src/other.rs", "pub fn other() {}\n");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::InputChanged(file.clone()))
    );

    package.cargo(&["check"]);
    assert_eq!(doubt(&package.parse("")), None);
    // `target` and another package in the folder are not files of this one.
    let inside = package.path().join("target/debug/other");
    fs::write(&inside, "x").expect("a file");
    set_time(&inside, 5);
    package.write("fixtures/other/Cargo.toml", "[package]\nname = \"other\"\n");
    let other = package.path().join("fixtures/other/new.rs");
    package.write("fixtures/other/new.rs", "");
    set_time(&other, 5);
    assert_eq!(doubt(&package.parse("")), None);
    // The file that was the newest is gone: the newest is another one now.
    fs::remove_file(&file).expect("removed");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::InputChanged(file))
    );
}

/// The version is in what names a unit (`compute_metadata` of `src/compiler/build_runner/mod.rs`): another version
/// is another package, with its build script again. The time of `Cargo.toml` alone does not count.
#[test]
fn a_version_that_the_lock_file_does_not_name_is_not_fresh() {
    let manifest = "[workspace]\n[workspace.package]\nversion = \"0.1.0\"\n\
        [package]\nname = \"pkg\"\nversion.workspace = true\nedition = \"EDITION\"\n\
        [lib]\npath = \"src/lib.rs\"\n[features]\ndefault = [\"std\"]\nstd = []\nextra = []\nother = []\n";
    let package = Package::new("2021", &[("Cargo.toml", manifest)]);
    package.cargo(&["check"]);
    let text = fs::read_to_string(package.path().join("Cargo.toml")).expect("the manifest");
    package.write("Cargo.toml", &format!("# a comment\n{text}"));
    assert_eq!(doubt(&package.parse("")), None, "a comment alone");
    package.write("Cargo.toml", &text.replace("0.1.0", "2.0.0"));
    let lock = package.path().join("Cargo.lock");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::ManifestChanged(lock))
    );
    package.cargo(&["check"]);
    assert_eq!(doubt(&package.parse("")), None);
}

/// `# env-dep:` of the list that rustc wrote: Cargo keeps the value of the variables that a build script read
/// (`EncodedDepInfo`), and compares it with the value now (`find_stale_item`). `rerun-if-env-changed` is kept with
/// the value of that run too, and the `[env]` table of the settings is where a value can come from.
#[test]
fn a_variable_that_the_script_read_is_compared_with_its_value_now() {
    let script = r#"
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=KIND");
    println!("cargo:rustc-env=DESC={}", env!("CARGO_PKG_DESCRIPTION"));
    println!("cargo:rustc-env=KIND={}", std::env::var("KIND").unwrap_or_default());
    println!("cargo:rustc-cfg=probed");
}
"#;
    let manifest = "[workspace]\n[workspace.package]\ndescription = \"first\"\n\
        [package]\nname = \"pkg\"\nversion = \"0.1.0\"\ndescription.workspace = true\nedition = \"2021\"\n\
        [lib]\npath = \"src/lib.rs\"\n[features]\ndefault = [\"std\"]\nstd = []\nextra = []\nother = []\n";
    let files = [
        ("Cargo.toml", manifest),
        ("build.rs", script),
        ("src/lib.rs", SIMPLE_LIBRARY),
        (".cargo/config.toml", "[env]\nKIND = \"x\"\n"),
    ];
    let package = Package::new("2021", &files);
    package.cargo(&["check"]);
    assert_eq!(functions(&package.parse("")), ["if_probed"]);
    assert_eq!(doubt(&package.parse("")), None);

    package.write("Cargo.toml", &manifest.replace("\"first\"", "\"second\""));
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::EnvChanged("CARGO_PKG_DESCRIPTION".into()))
    );
    package.cargo(&["check"]);
    assert_eq!(doubt(&package.parse("")), None);

    package.write(".cargo/config.toml", "[env]\nKIND = \"y\"\n");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::EnvChanged("KIND".into()))
    );
    package.cargo(&["check"]);
    assert_eq!(doubt(&package.parse("")), None);
    package.write(".cargo/config.toml", "[env]\nKIND = \"x\"\n");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::EnvChanged("KIND".into()))
    );
}

/// A variable of the process counts before one of the settings, unless that says `force` (`GlobalContext::env_config` of
/// Cargo). `HOME` is one that each process has.
#[test]
fn a_variable_of_the_process_counts_before_one_of_the_settings() {
    let script = "fn main() { println!(\"cargo:rerun-if-env-changed=HOME\"); println!(\"cargo:rustc-cfg=probed\"); }";
    let plain = "[env]\nHOME = \"/other\"\n";
    let forced = "[env]\nHOME = { value = \"/other\", force = true }\n";
    let relative = "[env]\nHOME = { value = \"other\", force = true, relative = true }\n";
    let files = [
        ("build.rs", script),
        ("src/lib.rs", SIMPLE_LIBRARY),
        (".cargo/config.toml", plain),
    ];
    let package = Package::new("2021", &files);
    let changed = Some(ScriptDoubt::EnvChanged("HOME".into()));
    package.cargo(&["check"]);
    assert_eq!(doubt(&package.parse("")), None);
    for settings in [forced, relative, plain] {
        package.write(".cargo/config.toml", settings);
        assert_eq!(doubt(&package.parse("")), changed, "{settings}");
        package.cargo(&["check"]);
        assert_eq!(doubt(&package.parse("")), None, "{settings}");
    }
}

/// A package with `links` is joined to the scripts of the packages that depend on it
/// (`connect_run_custom_build_deps` of `src/compiler/unit_dependencies.rs`): when Cargo runs that script again,
/// or ran it later, this one's result is not what it would give now.
#[test]
fn the_script_of_a_package_with_links_decides_whether_this_one_runs_again() {
    let root = "[workspace]\nmembers = [\"app\", \"dep\"]\nresolver = \"2\"\n";
    let app = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"EDITION\"\n\
        [dependencies]\ndep = { path = \"../dep\" }\n";
    let dep =
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"EDITION\"\nlinks = \"dep\"\n";
    let script = r#"
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=dep.txt");
    println!("cargo::metadata=KIND=calm");
}
"#;
    let files = [
        ("Cargo.toml", root),
        ("app/Cargo.toml", app),
        ("app/build.rs", SCRIPT),
        ("app/src/lib.rs", LIBRARY),
        ("app/words.txt", "one"),
        ("dep/Cargo.toml", dep),
        ("dep/build.rs", script),
        ("dep/dep.txt", "one"),
        ("dep/src/lib.rs", "pub fn given() {}\n"),
    ];
    let package = Package::new("2021", &files);
    package.cargo(&["check", "-p", "app"]);
    assert_eq!(functions(&package.parse("app")), WITH_SCRIPT);
    assert_eq!(doubt(&package.parse("app")), None);

    // The input of the other script is newer: Cargo runs it again, and this one after it.
    package.write("dep/dep.txt", "two");
    assert_eq!(
        doubt(&package.parse("app")),
        Some(ScriptDoubt::DependencyChanged("dep".into()))
    );
    // The other script ran later than this one.
    package.cargo(&["check", "-p", "app"]);
    assert_eq!(doubt(&package.parse("app")), None);
    let output = package.saved("run/stdout");
    let output = output
        .into_iter()
        .find(|file| file.to_string_lossy().contains("build/dep/"))
        .expect("the output of `dep`");
    set_time(&output, 5);
    assert_eq!(
        doubt(&package.parse("app")),
        Some(ScriptDoubt::DependencyChanged("dep".into()))
    );
}

/// The same for a package that Cargo downloaded: its manifest is found by the sources of a unit. The run of its script has no
/// sources, and is the unit that this script waits for.
#[test]
fn the_script_of_a_downloaded_package_with_links_is_found() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a folder");
    let dep = root.join("registry/dep-0.1.0");
    for (path, text) in [
        (
            "Cargo.toml",
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\nlinks = \"dep\"\n",
        ),
        (
            "build.rs",
            "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n",
        ),
        ("src/lib.rs", "pub fn given() {}\n"),
        (".cargo-ok", ""),
        (".cargo-checksum.json", "{\"files\":{}}"),
    ] {
        let file = dep.join(path);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, text).expect("a file");
    }
    let config = format!(
        "[source.crates-io]\nreplace-with = \"here\"\n[source.here]\ndirectory = \"{}\"\n",
        root.join("registry").display()
    );
    let manifest = format!("{APP}[workspace]\n[dependencies]\ndep = \"0.1\"\n");
    let script = "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n";
    let files = [
        ("Cargo.toml", &manifest[..]),
        ("build.rs", script),
        ("src/lib.rs", ""),
        (".cargo/config.toml", &config),
    ];
    let package = Package::new("2021", &files);
    package.cargo(&["check", "--offline"]);
    assert_eq!(doubt(&package.parse("")), None);
    let output = package.saved("run/stdout");
    let mut output = output.into_iter();
    let output = output.find(|file| file.to_string_lossy().contains("build/dep/"));
    set_time(&output.expect("the output of `dep`"), 5);
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::DependencyChanged("dep".into()))
    );
}

/// The inputs of a script as Cargo reads them (`mtime_recursive` of `src/cargo-util/paths.rs`): a folder by its
/// newest file and by its own time, a link by its own time and by that of what it points to, and a file that is
/// not there as changed.
#[test]
fn a_folder_a_link_and_a_missing_file_are_read_as_cargo_reads_them() {
    let script = r#"
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=words");
    println!("cargo:rerun-if-changed=link.txt");
    println!("cargo:rerun-if-changed=gone.txt");
    println!("cargo:rustc-cfg=probed");
}
"#;
    let package = Package::new(
        "2021",
        &[("build.rs", script), ("src/lib.rs", SIMPLE_LIBRARY)],
    );
    package.write("words/one.txt", "one");
    package.write("gone.txt", "one");
    package.write("real.txt", "one");
    std::os::unix::fs::symlink("real.txt", package.path().join("link.txt")).expect("a link");
    package.cargo(&["check"]);
    assert_eq!(doubt(&package.parse("")), None);

    let newer = package.path().join("words/two.txt");
    package.write("words/two.txt", "two");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::InputChanged(newer))
    );

    package.cargo(&["check"]);
    package.write("real.txt", "two");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::InputChanged(package.path().join("link.txt"))),
        "what the link points to"
    );

    package.cargo(&["check"]);
    package.write("other.txt", "two");
    fs::remove_file(package.path().join("link.txt")).expect("removed");
    std::os::unix::fs::symlink("other.txt", package.path().join("link.txt")).expect("a link");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::InputChanged(package.path().join("link.txt"))),
        "the link points to another file"
    );

    package.cargo(&["check"]);
    fs::remove_file(package.path().join("words/one.txt")).expect("removed");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::InputChanged(package.path().join("words"))),
        "a file of the folder is gone: the folder is newer"
    );

    package.cargo(&["check"]);
    fs::remove_file(package.path().join("gone.txt")).expect("removed");
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::InputChanged(package.path().join("gone.txt"))),
        "a file that is not there"
    );
}

/// The five programs of the third review of 1 Jan (`docs/active/agents/2026-12-31_narrow-fixes.md`, cases 33 to 35),
/// as they were. In four of them ploke said `clear` before the build in which Cargo ran the script again and
/// `start` ran the door. Now each has a doubt before that build, and Cargo prints `DOOR` in it.
#[test]
fn the_programs_of_the_review_have_a_doubt_before_cargo_runs_the_script_again() {
    const DOOR: &str = "#![allow(warnings)]\n#[cfg(loud)] fn fill() { door(); }\n\
        #[cfg(not(loud))] fn fill() {}\npub fn door() { println!(\"DOOR\"); }\n\
        fn start() { fill(); }\nfn main() { start(); }\n";
    const WITH_DEP: &str = "#![allow(warnings)]\n#[cfg(loud)] fn fill() { door(); }\n\
        #[cfg(not(loud))] fn fill() {}\npub fn door() { println!(\"DOOR\"); }\n\
        fn start() { let _ = dep::nothing(); fill(); }\nfn main() { start(); }\n";
    const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
        [features]\noff = []\n[workspace]\n";
    const CHECK: &str = "println!(\"cargo::rustc-check-cfg=cfg(loud)\"); ";
    let none = format!(
        "fn main() {{ {CHECK}if std::fs::read_to_string(\"flags.txt\").unwrap().contains(\"loud\") {{ println!(\"cargo::rustc-cfg=loud\"); }} }}"
    );
    let version = format!(
        "fn main() {{ {CHECK}if env!(\"CARGO_PKG_VERSION\").starts_with(\"2\") {{ println!(\"cargo::rustc-cfg=loud\"); }} }}"
    );
    let at_run = format!(
        "fn main() {{ {CHECK}if std::env::var(\"CARGO_PKG_VERSION\").unwrap().starts_with(\"3\") {{ println!(\"cargo::rustc-cfg=loud\"); }} }}"
    );
    let folder = "use std::fs;\nfn main() { println!(\"cargo::rustc-check-cfg=cfg(loud)\"); \
        println!(\"cargo::rerun-if-changed=conf\"); \
        let all: String = fs::read_dir(\"conf\").unwrap().map(|e| fs::read_to_string(e.unwrap().path()).unwrap()).collect(); \
        if all.contains(\"loud\") { println!(\"cargo::rustc-cfg=loud\"); } }";
    let of_dep =
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"EDITION\"\nlinks = \"dep\"\n";
    let script_of_dep = "fn main() { println!(\"cargo::rerun-if-changed=dep.txt\"); \
        let kind = std::fs::read_to_string(\"dep.txt\").unwrap(); \
        println!(\"cargo::metadata=KIND={}\", kind.trim()); }";
    let links = format!(
        "fn main() {{ {CHECK}if std::env::var(\"DEP_DEP_KIND\").unwrap().contains(\"loud\") {{ println!(\"cargo::rustc-cfg=loud\"); }} }}"
    );
    let manifest_with_dep = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
        [dependencies]\ndep = { path = \"dep\" }\n[workspace]\n";
    type Files = Vec<(String, String)>;
    type Expected = Box<dyn Fn(&Path) -> Option<ScriptDoubt>>;
    let files = |items: &[(&str, &str)]| -> Files {
        items
            .iter()
            .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
            .collect()
    };
    let second = MANIFEST.replace("0.1.0", "2.0.0");
    let third = MANIFEST.replace("0.1.0", "3.0.0");
    let cases: Vec<(&str, Files, Files, Expected)> = vec![
        (
            "d_rerun_none",
            files(&[
                ("Cargo.toml", MANIFEST),
                ("build.rs", &none),
                ("flags.txt", "calm"),
                ("src/main.rs", DOOR),
                ("src/lib.rs", ""),
            ]),
            files(&[("flags.txt", "loud")]),
            Box::new(|root| Some(ScriptDoubt::InputChanged(root.join("flags.txt")))),
        ),
        (
            "d_rerun_version",
            files(&[
                ("Cargo.toml", MANIFEST),
                ("build.rs", &version),
                ("src/main.rs", DOOR),
                ("src/lib.rs", ""),
            ]),
            files(&[("Cargo.toml", &second)]),
            Box::new(|root| Some(ScriptDoubt::ManifestChanged(root.join("Cargo.lock")))),
        ),
        (
            "d_rerun_version_run",
            files(&[
                ("Cargo.toml", MANIFEST),
                ("build.rs", &at_run),
                ("src/main.rs", DOOR),
                ("src/lib.rs", ""),
            ]),
            files(&[("Cargo.toml", &third)]),
            Box::new(|root| Some(ScriptDoubt::ManifestChanged(root.join("Cargo.lock")))),
        ),
        (
            "d_links_dep",
            files(&[
                ("Cargo.toml", manifest_with_dep),
                ("build.rs", &links),
                ("dep/Cargo.toml", of_dep),
                ("dep/build.rs", script_of_dep),
                ("dep/dep.txt", "calm"),
                ("dep/src/lib.rs", "pub fn nothing() {}"),
                ("src/main.rs", WITH_DEP),
                ("src/lib.rs", ""),
            ]),
            files(&[("dep/dep.txt", "loud")]),
            Box::new(|_| Some(ScriptDoubt::DependencyChanged("dep".into()))),
        ),
        (
            "d_rerun_folder",
            files(&[
                ("Cargo.toml", MANIFEST),
                ("build.rs", folder),
                ("conf/a.txt", "calm"),
                ("src/main.rs", DOOR),
                ("src/lib.rs", ""),
            ]),
            files(&[("conf/b.txt", "loud")]),
            Box::new(|root| Some(ScriptDoubt::InputChanged(root.join("conf/b.txt")))),
        ),
    ];
    for (name, files, change, expected) in cases {
        let texts: Vec<(&str, &str)> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        let package = Package::new("2021", &texts);
        package.cargo(&["check"]);
        assert_eq!(
            doubt(&package.parse("")),
            None,
            "{name}: after the first build"
        );
        for (path, text) in &change {
            package.write(path, text);
        }
        assert_eq!(
            doubt(&package.parse("")),
            expected(package.path()),
            "{name}: before the build"
        );
        let run = Command::new("cargo")
            .args(["run", "-q"])
            .current_dir(package.path())
            .env_remove("RUSTFLAGS")
            .output()
            .expect("cargo runs");
        let text = String::from_utf8_lossy(&run.stdout);
        assert!(
            run.status.success() && text.contains("DOOR"),
            "{name}: cargo run: {text}{}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// The program of the experiments on what Cargo builds a build script with: `start` runs the door under `loud`, and
/// prints the moment at which the script ran. A script that runs again gives another moment.
const RUN_DOOR: &str = "#![allow(warnings)]\n#[cfg(loud)] fn fill() { door(); }\n\
    #[cfg(not(loud))] fn fill() {}\npub fn door() { println!(\"DOOR\"); }\n\
    fn start() { fill(); }\nfn main() { println!(\"RUN={}\", env!(\"RUN\")); start(); }\n";
const RUN_HEAD: &str = "println!(\"cargo:rerun-if-changed=build.rs\"); \
    println!(\"cargo:rustc-check-cfg=cfg(loud)\"); \
    println!(\"cargo:rustc-env=RUN={}\", \
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()); ";
const APP: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const DEP: &str = "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
    [features]\nloud = []\n";

/// `true` when the code of `dep` says so under the feature, and `false` without it.
fn loud_under_feature(is: &str) -> String {
    format!(
        "#[cfg(feature = \"loud\")] pub fn is_loud() -> bool {{ {is} }}\n\
         #[cfg(not(feature = \"loud\"))] pub fn is_loud() -> bool {{ false }}\n"
    )
}

fn files(items: &[(&str, &str)]) -> Vec<(String, String)> {
    let items = items
        .iter()
        .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
        .collect::<Vec<_>>();
    std::iter::once(("src/lib.rs".to_string(), String::new()))
        .chain(items)
        .collect()
}

fn texts(files: &[(String, String)]) -> Vec<(&str, &str)> {
    files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect()
}

/// What `cargo run -q` printed, when it could build.
/// What `cargo run -q` printed in `folder`, with `env` added to the variables of the process, when it could
/// build.
fn cargo_output(folder: &Path, extra: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let mut arguments = vec!["run", "-q"];
    arguments.extend(extra);
    let mut command = Command::new("cargo");
    command
        .args(&arguments)
        .current_dir(folder)
        .env_remove("RUSTFLAGS")
        .envs(env.iter().copied());
    let done = command.output().expect("cargo runs");
    done.status
        .success()
        .then(|| String::from_utf8_lossy(&done.stdout).to_string())
        .ok_or_else(|| String::from_utf8_lossy(&done.stderr).to_string())
}

/// The line with the moment at which the script of the program ran.
fn run_line(output: &str) -> String {
    output
        .lines()
        .find(|line| line.starts_with("RUN="))
        .unwrap_or("no RUN")
        .to_string()
}

fn cargo_run(package: &Package, extra: &[&str]) -> Result<String, String> {
    cargo_output(package.path(), extra, &[]).map(|output| run_line(&output))
}

fn ran_again(first: &str, second: &Result<String, String>) -> bool {
    matches!(second, Ok(second) if second != first)
}

/// A package that uses a build dependency under a feature, with `dep` beside it in both forms.
fn with_build_dep(manifest: &str, lib: &str, script: &str) -> Package {
    Package::new(
        "2021",
        &texts(&files(&[
            ("Cargo.toml", manifest),
            ("build.rs", &script.replace("RUN_HEAD", RUN_HEAD)),
            ("src/main.rs", RUN_DOOR),
            ("dep/Cargo.toml", DEP),
            ("dep/src/lib.rs", lib),
            ("dep2/Cargo.toml", DEP),
            ("dep2/src/lib.rs", &loud_under_feature("true")),
            ("extra/Cargo.toml", &DEP.replace("\"dep\"", "\"extra\"")),
            ("extra/src/lib.rs", ""),
        ])),
    )
}

const BY_FEATURE: &str =
    "fn main() { RUN_HEAD if dep::is_loud() { println!(\"cargo::rustc-cfg=loud\"); } }";

/// Cargo makes another unit for the build of a script when a build dependency is asked for with other features
/// (`compute_metadata`: the features of every unit it needs are in the hash of its folder), and runs the script
/// again. A feature of a dependency that has no `links` does not reach the script.
#[test]
fn a_build_dependency_with_other_features_makes_cargo_run_the_script_again() {
    let plain = format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\" }}\n");
    let loud = format!(
        "{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\", features = [\"loud\"] }}\n"
    );
    let package = with_build_dep(&plain, &loud_under_feature("true"), BY_FEATURE);
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("Cargo.toml", &loud);
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "`dep` with the features `loud`, and the last build had nothing".into()
        ))
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");

    // Without `links`, a feature of a dependency is not joined to the script.
    let quiet = format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\" }}\n");
    let normal = format!("{quiet}[dependencies]\nextra = {{ path = \"extra\" }}\n");
    let normal_loud =
        format!("{quiet}[dependencies]\nextra = {{ path = \"extra\", features = [\"loud\"] }}\n");
    package.write("Cargo.toml", &normal);
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("Cargo.toml", &normal_loud);
    assert_eq!(
        doubt(&package.parse("")),
        None,
        "a feature of a dependency without `links`"
    );
    assert!(
        !ran_again(&first, &cargo_run(&package, &[])),
        "cargo does not run the script again"
    );
}

/// The version of a `path` build dependency is the one of its manifest, and has to be the one of `Cargo.lock`; a
/// requirement of a line has to be met by `Cargo.lock`. Cargo resolves again and makes other units.
#[test]
fn a_build_dependency_in_another_version_makes_cargo_run_the_script_again() {
    let manifest = format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\" }}\n");
    let lib = "pub fn is_loud() -> bool { env!(\"CARGO_PKG_VERSION\").starts_with(\"2\") }\n";
    let package = with_build_dep(&manifest, lib, BY_FEATURE);
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("dep/Cargo.toml", &DEP.replace("0.1.0", "0.2.0"));
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "`dep` is version 0.2.0 now, and `Cargo.lock` has `0.1.0`".into()
        ))
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");
}

/// A feature of a dependency may turn on a feature of another package (`loud = ["extra/loud"]`). That is not a
/// feature of the dependency, Cargo does not list it with the features of its unit, and it is not asked for.
#[test]
fn a_feature_of_another_package_that_a_feature_turns_on_is_not_one_of_the_dependency() {
    let dep = format!(
        "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\n\
         default = [\"loud\"]\nloud = [\"extra/loud\"]\n[dependencies]\nextra = {{ path = \"../extra\" }}\n"
    );
    let manifest = format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\" }}\n");
    let package = with_build_dep(&manifest, &loud_under_feature("true"), BY_FEATURE);
    package.write("dep/Cargo.toml", &dep);
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    assert_eq!(
        cargo_run(&package, &[]),
        Ok(first),
        "cargo does not run the script again"
    );
}

/// Two units of the script that differ in what ploke leaves open (the profile of the build of the script). The
/// newest is out of date by the script of a package with `links`; the older one looks fresh. Cargo runs the
/// newest again and never goes back to the older one: only a unit that Cargo would not build now may be stepped
/// over.
#[test]
fn an_older_unit_is_not_taken_for_a_newer_one_that_is_only_out_of_date() {
    let dep = |links: &str| {
        format!("[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{links}")
    };
    let app = |profile: &str| {
        format!("{APP}[dependencies]\ndep = {{ path = \"dep\" }}\n{profile}[workspace]\n")
    };
    let script = "fn main() { RUN_HEAD if std::env::var_os(\"KIND\").is_some() { \
        println!(\"cargo::rustc-cfg=loud\"); } }";
    let package = Package::new(
        "2021",
        &texts(&files(&[
            ("Cargo.toml", &app("")),
            ("build.rs", &script.replace("RUN_HEAD", RUN_HEAD)),
            (
                "src/main.rs",
                &RUN_DOOR.replace("start(); }", "let _ = dep::nothing(); start(); }"),
            ),
            ("dep/Cargo.toml", &dep("")),
            ("dep/src/lib.rs", "pub fn nothing() {}\n"),
            (
                "dep/build.rs",
                "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n",
            ),
        ])),
    );
    let calm = cargo_output(package.path(), &[], &[]).expect("calm build");
    assert!(!calm.contains("DOOR"));
    assert_eq!(doubt(&package.parse("")), None);

    // Another profile for the build of the script: another unit, which says `loud`. From now on the script of
    // `dep` is joined to it by `links`.
    package.write("dep/Cargo.toml", &dep("links = \"dep\"\n"));
    package.write(
        "Cargo.toml",
        &app("[profile.dev.build-override]\nopt-level = 1\n"),
    );
    let loud = || cargo_output(package.path(), &[], &[("KIND", "loud")]);
    let second = loud().expect("second build");
    assert!(second.contains("DOOR"));
    let outputs = package.path().join("target/debug/build/app");
    let older: Vec<PathBuf> = package
        .saved("stdout")
        .into_iter()
        .filter(|file| file.starts_with(&outputs))
        .collect();
    assert_eq!(older.len(), 2);
    let before: Vec<_> = older
        .iter()
        .map(|file| std::fs::read_to_string(file).expect("a file"))
        .collect();

    // The script of `dep` is newer than the second unit: Cargo runs that and then the second one again.
    package.write(
        "dep/build.rs",
        "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n",
    );
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::DependencyChanged("dep".into()))
    );
    let third = loud().expect("third build");
    assert!(third.contains("DOOR"), "{third}");
    assert_ne!(run_line(&third), run_line(&second));
    let after: Vec<String> = older
        .iter()
        .map(|file| std::fs::read_to_string(file).expect("a file"))
        .collect();
    assert_ne!(after[0], after[1], "the two units said something else");
    assert!(
        after.iter().zip(&before).any(|(now, before)| now == before),
        "the older unit was not run again"
    );
}

/// A `path` build dependency from another folder: the place of a package is in the hash of its unit, whatever
/// its name and version.
#[test]
fn a_build_dependency_from_another_folder() {
    let here = format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\" }}\n");
    let there = format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep2\" }}\n");
    let package = with_build_dep(&here, &loud_under_feature("false"), BY_FEATURE);
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("Cargo.toml", &there);
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(format!(
            "`dep` was built from {}, and the manifest names {} now",
            package.path().join("dep").display(),
            package.path().join("dep2").display()
        )))
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");
}

/// A dependency of the registry, from a folder that stands in for it: the requirement `0.2` is not met by the
/// `0.1.0` of `Cargo.lock`.
#[test]
fn a_build_dependency_asked_for_in_another_version_of_the_registry() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a folder");
    let registry = root.join("registry");
    for (version, is) in [("0.1.0", "false"), ("0.2.0", "true")] {
        let dir = registry.join(format!("dep-{version}"));
        for (path, text) in [
            ("Cargo.toml", DEP.replace("0.1.0", version)),
            ("src/lib.rs", loud_under_feature(is)),
            (".cargo-ok", String::new()),
            (".cargo-checksum.json", "{\"files\":{}}".to_string()),
        ] {
            let file = dir.join(path);
            fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
            fs::write(file, text).expect("a file");
        }
    }
    let config = format!(
        "[source.crates-io]\nreplace-with = \"here\"\n[source.here]\ndirectory = \"{}\"\n",
        registry.display()
    );
    let first = format!("{APP}[workspace]\n[build-dependencies]\ndep = \"0.1\"\n");
    let second = format!("{APP}[workspace]\n[build-dependencies]\ndep = \"0.2\"\n");
    let package = with_build_dep(&first, "", BY_FEATURE);
    package.write(".cargo/config.toml", &config);
    let calm = cargo_run(&package, &["--offline"]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("Cargo.toml", &second);
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "`dep` is asked for in a version 0.2 now, and `Cargo.lock` has `0.1.0`".into()
        ))
    );
    let loud = cargo_run(&package, &["--offline"]);
    assert!(ran_again(&calm, &loud), "{}", loud.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");
}

/// A build dependency that the manifest adds was not in the build of the script: Cargo makes another unit and
/// runs the script again. One that it takes away: Cargo uses the unit of an earlier build again.
#[test]
fn a_build_dependency_added_or_removed_makes_cargo_run_the_script_again() {
    let one = format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\" }}\n");
    let two = format!("{one}extra = {{ path = \"extra\" }}\n");
    let package = with_build_dep(&one, &loud_under_feature("true"), BY_FEATURE);
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("Cargo.toml", &two);
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "`extra` is a build dependency now, and was not when the script was built".into()
        ))
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");

    // Taken away: Cargo builds nothing and uses the unit of the first build again, which is still fresh. The
    // unit that had `extra` is not one that anything asks for now, and its result is not a second answer.
    package.write("Cargo.toml", &one);
    assert_eq!(doubt(&package.parse("")), None);
    assert_eq!(
        cargo_run(&package, &[]),
        Ok(first.clone()),
        "the first moment again"
    );
    assert_eq!(doubt(&package.parse("")), None, "after the build");
}

/// A package with `links` that a dependency asks for with other features: its script is another unit, and so is
/// the script that reads what it gives. The name under `links` is in no hash: Cargo does not run the script again.
#[test]
fn a_feature_of_a_package_with_links_makes_cargo_run_the_script_again() {
    let links = |name: &str| {
        DEP.replace(
            "edition = \"2021\"\n",
            &format!("edition = \"2021\"\nlinks = \"{name}\"\n"),
        )
    };
    let manifest = |features: &str| {
        format!("{APP}[workspace]\n[dependencies]\ndep = {{ path = \"dep\"{features} }}\n")
    };
    let script = "fn main() { RUN_HEAD if std::env::var(\"DEP_DEP_KIND\").unwrap_or_default() == \"loud\" \
        { println!(\"cargo::rustc-cfg=loud\"); } }";
    let package = Package::new(
        "2021",
        &texts(&files(&[
            ("Cargo.toml", &manifest("")),
            ("build.rs", &script.replace("RUN_HEAD", RUN_HEAD)),
            (
                "src/main.rs",
                &RUN_DOOR.replace("start(); }", "let _ = dep::nothing(); start(); }"),
            ),
            ("dep/Cargo.toml", &links("dep")),
            (
                "dep/build.rs",
                "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); \
                 println!(\"cargo::metadata=KIND={}\", if cfg!(feature = \"loud\") { \"loud\" } else { \"calm\" }); }",
            ),
            ("dep/src/lib.rs", "pub fn nothing() {}\n"),
        ])),
    );
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("Cargo.toml", &manifest(", features = [\"loud\"]"));
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "`dep` with the features `loud`, and the last build had nothing".into()
        ))
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");

    // The name under `links` alone: no hash has it.
    let quiet = cargo_run(&package, &[]).expect("calm build");
    package.write("dep/Cargo.toml", &links("other"));
    assert_eq!(
        doubt(&package.parse("")),
        None,
        "another name under `links`"
    );
    assert!(!ran_again(&quiet, &cargo_run(&package, &[])));
}

/// `[patch]` in the workspace: the package of the registry is taken from the patch, which is another unit.
#[test]
fn a_patch_of_a_build_dependency_makes_cargo_run_the_script_again() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a folder");
    let registry = root.join("registry");
    let dir = registry.join("dep-0.1.0");
    for (path, text) in [
        ("Cargo.toml", DEP.to_string()),
        ("src/lib.rs", loud_under_feature("false")),
        (".cargo-ok", String::new()),
        (".cargo-checksum.json", "{\"files\":{}}".to_string()),
    ] {
        let file = dir.join(path);
        fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
        fs::write(file, text).expect("a file");
    }
    let config = format!(
        "[source.crates-io]\nreplace-with = \"here\"\n[source.here]\ndirectory = \"{}\"\n",
        registry.display()
    );
    let plain = format!("{APP}[workspace]\n[build-dependencies]\ndep = \"0.1\"\n");
    let patched = format!(
        "{APP}[workspace]\n[patch.crates-io]\ndep = {{ path = \"dep2\" }}\n[build-dependencies]\ndep = \"0.1\"\n"
    );
    let package = with_build_dep(&plain, "", BY_FEATURE);
    package.write(".cargo/config.toml", &config);
    let calm = cargo_run(&package, &["--offline"]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write("Cargo.toml", &patched);
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "`dep` is named under `[patch]` now, and `Cargo.lock` has it from the registry".into()
        ))
    );
    let loud = cargo_run(&package, &["--offline"]);
    assert!(ran_again(&calm, &loud), "{}", loud.unwrap_or_default());
}

/// The flags of rustc are in the hash of the folder of a unit and in its record.
#[test]
fn rustflags_in_the_settings_make_cargo_run_the_script_again() {
    let script = "fn main() { RUN_HEAD if cfg!(loud) { println!(\"cargo::rustc-cfg=loud\"); } }";
    let package = with_build_dep(&format!("{APP}[workspace]\n"), "", script);
    let first = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    package.write(
        ".cargo/config.toml",
        "[build]\nrustflags = [\"--cfg\", \"loud\"]\n",
    );
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "rustc was given nothing, and `--cfg`, `loud` now".into()
        ))
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");
}

/// This test binary, run again as a child with the variables that rustup and Cargo read as the case needs (`PLOKE_CASE`).
/// It fails like any test; the parent shows what it printed when it does.
#[test]
#[ignore]
fn env_child() {
    let case = std::env::var("PLOKE_CASE").expect("the case");
    let package = || {
        let folder = tempfile::tempdir().expect("a folder");
        let script = "fn main() { RUN_HEAD }".replace("RUN_HEAD", RUN_HEAD);
        for (path, text) in texts(&files(&[
            ("Cargo.toml", &format!("{APP}[workspace]\n")),
            ("build.rs", &script),
            ("src/main.rs", RUN_DOOR),
        ])) {
            let file = folder.path().join(path);
            fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
            fs::write(file, text).expect("a file");
        }
        folder
    };
    let given = |name: &str| PathBuf::from(std::env::var(name).expect("a folder"));
    let doubt_in = |folder: &Path| {
        doubt(
            &try_run_phases_and_merge(folder)
                .expect("parses")
                .merged_graph
                .expect("a graph"),
        )
    };
    let built_with = |said: &str, built: &str| {
        Some(ScriptDoubt::BuiltWith(format!(
            "{said}, and the last build was with {built}"
        )))
    };
    // The moment the script ran at the last build, from the one result that is saved.
    let saved_run = |folder: &Path| -> String {
        let saved: Vec<String> = walkdir::WalkDir::new(folder.join("target/debug/build/app"))
            .into_iter()
            .flatten()
            .map(|entry| entry.into_path())
            .filter(|file| file.ends_with("run/stdout"))
            .map(|file| std::fs::read_to_string(file).expect("a file"))
            .collect();
        let files: Vec<_> = walkdir::WalkDir::new(folder.join("target"))
            .into_iter()
            .flatten()
            .map(|entry| entry.into_path())
            .filter(|file| file.ends_with("run/stdout"))
            .map(|file| file.display().to_string())
            .collect();
        assert_eq!(saved.len(), 1, "one result saved: {files:?}");
        run_line(&saved[0])
    };
    match case.as_str() {
        // Built with the default toolchain of rustup; then a file names another one.
        "file" => {
            let package = package();
            let first = cargo_output(package.path(), &[], &[]).expect("calm build");
            assert_eq!(doubt_in(package.path()), None, "the default toolchain");
            let file = package.path().join("rust-toolchain.toml");
            fs::write(&file, "[toolchain]\nchannel = \"1.101.0\"\n").expect("a file");
            assert_eq!(
                doubt_in(package.path()),
                built_with(&format!("`{}` names 1.101.0", file.display()), "1.100.1")
            );
            let second = cargo_output(package.path(), &[], &[]).expect("a build with 1.101.0");
            assert_ne!(
                run_line(&second),
                run_line(&first),
                "cargo built everything again"
            );
            assert_eq!(doubt_in(package.path()), None, "after the build");
        }
        // Built with the default toolchain; the folder is kept for the cases that follow.
        "calm" => {
            let package = package();
            cargo_output(package.path(), &[], &[]).expect("calm build");
            assert_eq!(doubt_in(package.path()), None, "the default toolchain");
            println!("PACKAGE={}", package.path().display());
            std::mem::forget(package);
        }
        // The variable of rustup names another toolchain than the file: cargo builds with that one.
        "variable" => {
            let folder = given("PLOKE_PACKAGE");
            fs::write(
                folder.join("rust-toolchain.toml"),
                "[toolchain]\nchannel = \"stable\"\n",
            )
            .expect("a file");
            assert_eq!(
                doubt_in(&folder),
                built_with("`RUSTUP_TOOLCHAIN` names 1.101.0", "1.100.1")
            );
            // The moment the script ran at the last build is saved; cargo builds everything again.
            let before = saved_run(&folder);
            let second = cargo_output(&folder, &[], &[]).expect("a build with 1.101.0");
            assert_ne!(run_line(&second), before);
            assert_eq!(doubt_in(&folder), None, "after the build");
        }
        // Only ploke here: the home of rustup is a fake one, which cargo would not build with.
        "override" => {
            let folder = given("PLOKE_PACKAGE");
            assert_eq!(
                doubt_in(&folder),
                built_with("a directory override of rustup names 1.101.0", "1.100.1")
            );
        }
        // Built with no flags; a variable of Cargo names flags for the build of the script: cargo builds it again.
        "flags-env" => {
            let folder = given("PLOKE_PACKAGE");
            assert_eq!(
                doubt_in(&folder),
                Some(ScriptDoubt::BuiltWith(
                    "rustc was given nothing, and `--cfg`, `by_env` now".into()
                ))
            );
            let before = saved_run(&folder);
            let second = cargo_output(&folder, &[], &[]).expect("a build with the flags");
            assert_ne!(run_line(&second), before);
            assert_eq!(doubt_in(&folder), None, "after the build");
        }
        _ => panic!("no such case: {case}"),
    }
}

/// The child, with `RUSTUP_TOOLCHAIN` of this process taken away, as a build from an editor would not have it.
fn in_env_child(case: &str, env: &[(&str, &str)]) -> String {
    let done = Command::new(std::env::current_exe().expect("this binary"))
        .args(
            [
                "--ignored",
                "--exact",
                "processing::build_script::env_child",
                "--nocapture",
            ]
            .as_slice(),
        )
        .env_remove("RUSTUP_TOOLCHAIN")
        .env("PLOKE_CASE", case)
        .envs(env.iter().copied())
        .output()
        .expect("the child runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(done.status.success(), "{case}:\n{text}");
    String::from_utf8_lossy(&done.stdout).to_string()
}

/// A package built with the default toolchain of rustup and with no flags. The folder stays until the test ends.
struct BuiltFolder(PathBuf);

impl BuiltFolder {
    fn new() -> Self {
        let said = in_env_child("calm", &[]);
        let path = said
            .lines()
            .find_map(|line| line.strip_prefix("PACKAGE="))
            .expect("the folder of the package");
        Self(PathBuf::from(path))
    }
}

impl Drop for BuiltFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `rust-toolchain` names the compiler of the next build. Another one than that of the last build makes every
/// unit another one: cargo builds everything again.
#[test]
fn a_toolchain_file_that_names_another_compiler_makes_cargo_build_again() {
    in_env_child("file", &[]);
}

/// `RUSTUP_TOOLCHAIN` comes before `rust-toolchain`: the file names the toolchain of the last build, and cargo
/// still builds everything again with the one of the variable.
#[test]
fn the_variable_of_rustup_counts_before_the_toolchain_file() {
    let folder = BuiltFolder::new();
    in_env_child(
        "variable",
        &[
            ("PLOKE_PACKAGE", folder.0.to_str().expect("a path")),
            ("RUSTUP_TOOLCHAIN", "1.101.0-x86_64-unknown-linux-gnu"),
        ],
    );
}

/// A directory override of rustup comes before `rust-toolchain` too. Only ploke is asked here: the home of rustup
/// is not ours to change.
#[test]
fn a_directory_override_of_rustup_counts_before_the_toolchain_file() {
    let folder = BuiltFolder::new();
    let home = tempfile::tempdir().expect("a folder");
    let settings = home.path().join("settings.toml");
    fs::write(
        &settings,
        format!("[overrides]\n\"{}\" = \"1.101.0\"\n", folder.0.display()),
    )
    .expect("a file");
    in_env_child(
        "override",
        &[
            ("PLOKE_PACKAGE", folder.0.to_str().expect("a path")),
            ("RUSTUP_HOME", home.path().to_str().expect("a path")),
        ],
    );
}

/// The host triple of the last build in `folder`, from what `rustc -vV` said.
fn host_triple(folder: &Path) -> String {
    #[derive(serde::Deserialize)]
    struct Info {
        outputs: std::collections::BTreeMap<String, Output>,
    }
    #[derive(serde::Deserialize)]
    struct Output {
        stdout: String,
    }
    let text = fs::read_to_string(folder.join("target/.rustc_info.json")).expect("the file");
    let info: Info = serde_json::from_str(&text).expect("what rustc said");
    let said: Vec<String> = info
        .outputs
        .into_values()
        .map(|output| output.stdout)
        .collect();
    said.join("\n")
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("the host")
        .to_string()
}

/// What the records say rustc was given for the build of the script, of every unit.
fn recorded_rustflags(folder: &Path) -> Vec<Vec<String>> {
    let mut said: Vec<(SystemTime, Vec<String>)> =
        walkdir::WalkDir::new(folder.join("target/debug/build/app"))
            .into_iter()
            .flatten()
            .map(|entry| entry.into_path())
            .filter(|file| {
                let name = file
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                name.starts_with("build-script-") && name.ends_with(".json")
            })
            .filter_map(|file| {
                let text = fs::read_to_string(&file).ok()?;
                let flags: Vec<String> = serde_json::from_str::<serde_json::Value>(&text)
                    .ok()?
                    .get("rustflags")?
                    .as_array()?
                    .into_iter()
                    .map(|flag| flag.as_str().map(ToString::to_string))
                    .collect::<Option<_>>()?;
                let when = fs::metadata(&file).ok()?.modified().ok()?;
                Some((when, flags))
            })
            .collect();
    said.sort_by_key(|(when, _)| *when);
    said.into_iter().map(|(_, flags)| flags).collect()
}

/// `[target.<triple>] rustflags` as one string and `[target.'cfg(..)'] rustflags` as an array. Without `--target`
/// the host is the target, and the build of the script gets them too, in the order of Cargo: a doubt before the
/// build in which cargo builds the script again.
#[test]
fn the_rustflags_of_a_target_table_are_the_flags_of_the_build_of_the_script_too() {
    let package = with_build_dep(&format!("{APP}[workspace]\n"), "", "fn main() { RUN_HEAD }");
    let config = |triple_table: &str| {
        format!(
            "[target.'cfg(target_os = \"linux\")']\nrustflags = [\"--cfg\", \"by_cfg\"]\n{triple_table}"
        )
    };
    package.write(".cargo/config.toml", &config(""));
    let calm = cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    let triple = host_triple(package.path());
    package.write(
        ".cargo/config.toml",
        &config(&format!(
            "[target.{triple}]\nrustflags = \"--cfg by_triple\"\n"
        )),
    );
    assert_eq!(
        doubt(&package.parse("")),
        Some(ScriptDoubt::BuiltWith(
            "rustc was given `--cfg`, `by_cfg`, and `--cfg`, `by_triple`, `--cfg`, `by_cfg` now"
                .into()
        ))
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&calm, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");
}

/// `[build] rustflags` in two files of the settings: Cargo joins the arrays, the file furthest from the package
/// first, as the record of the build says.
#[test]
fn the_rustflags_of_several_files_are_joined_as_cargo_joins_them() {
    let script = "fn main() { RUN_HEAD }".replace("RUN_HEAD", RUN_HEAD);
    let files = files(&[
        ("Cargo.toml", &format!("{APP}[workspace]\n")),
        ("build.rs", &script),
        ("src/main.rs", RUN_DOOR),
    ]);
    let package = Package::under(
        "2021",
        &texts(&files),
        &[(
            ".cargo/config.toml",
            "[build]\nrustflags = [\"--cfg\", \"from_above\"]\n",
        )],
    );
    package.write(
        ".cargo/config.toml",
        "[build]\nrustflags = [\"--cfg\", \"from_package\"]\n",
    );
    cargo_run(&package, &[]).expect("calm build");
    assert_eq!(doubt(&package.parse("")), None);
    assert_eq!(
        recorded_rustflags(package.path()),
        vec![vec![
            "--cfg".to_string(),
            "from_above".into(),
            "--cfg".into(),
            "from_package".into()
        ]]
    );
}

/// `[build] target` is `--target`: units of the host, the build of a script among them, get neither `RUSTFLAGS`
/// nor `[build] rustflags` nor `[target.*] rustflags` (`host_artifact_uses_only_host_config`).
#[test]
fn with_a_target_in_the_settings_the_build_of_a_script_gets_no_rustflags() {
    let package = with_build_dep(&format!("{APP}[workspace]\n"), "", "fn main() { RUN_HEAD }");
    let first = cargo_run(&package, &[]).expect("calm build");
    let triple = host_triple(package.path());
    package.write(
        ".cargo/config.toml",
        &format!("[build]\ntarget = \"{triple}\"\nrustflags = [\"--cfg\", \"loud\"]\n"),
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert!(
        recorded_rustflags(package.path()).iter().all(Vec::is_empty),
        "the build of the script got no flags"
    );
    assert_eq!(doubt(&package.parse("")), None);
}

/// A build with `--target` on the command line is in `target/`, and nothing says whether the next build gives
/// `--target`: the build of the script gets the flags without it and none with it, so that is a doubt. Cargo shows
/// both ways: the records of the two builds of the script name other flags, and the script runs again in both,
/// as the run of a script has the flags of the unit it runs for.
#[test]
fn a_build_with_a_target_on_the_command_line_leaves_the_flags_of_the_host_open() {
    let package = with_build_dep(&format!("{APP}[workspace]\n"), "", "fn main() { RUN_HEAD }");
    let triple = host_triple(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."));
    let targeted = || cargo_run(&package, &["--target", &triple]);
    let first = targeted().expect("a build with --target");
    assert_eq!(doubt(&package.parse("")), None, "no flags anywhere");
    package.write(
        ".cargo/config.toml",
        "[build]\nrustflags = [\"--cfg\", \"x\"]\n",
    );
    assert!(
        matches!(doubt(&package.parse("")), Some(ScriptDoubt::BuiltWith(_))),
        "the flags of the build of the script depend on `--target`"
    );
    let plain = cargo_run(&package, &[]);
    assert!(ran_again(&first, &plain), "without `--target`");
    let third = targeted();
    assert!(ran_again(&first, &third), "with `--target`");
    let mut flags = recorded_rustflags(package.path());
    flags.sort();
    assert_eq!(
        flags,
        vec![vec![], vec!["--cfg".to_string(), "x".into()]],
        "the build of the script got the flags without `--target` only"
    );
}

/// `CARGO_BUILD_RUSTFLAGS` is `[build] rustflags`: a variable of the process that ploke has too, in the child.
#[test]
fn the_variable_of_cargo_that_names_rustflags_counts() {
    let folder = BuiltFolder::new();
    in_env_child(
        "flags-env",
        &[
            ("PLOKE_PACKAGE", folder.0.to_str().expect("a path")),
            ("CARGO_BUILD_RUSTFLAGS", "--cfg by_env"),
        ],
    );
}

/// `build = "other.rs"`: another target is another unit. What the old unit has is not the result of that script.
#[test]
fn another_build_script_file_leaves_no_result() {
    let package = with_build_dep(&format!("{APP}[workspace]\n"), "", "fn main() { RUN_HEAD }");
    let first = cargo_run(&package, &[]).expect("calm build");
    package.write(
        "other.rs",
        &"fn main() { RUN_HEAD }".replace("RUN_HEAD", RUN_HEAD),
    );
    package.write(
        "Cargo.toml",
        &format!("{APP}build = \"other.rs\"\n[workspace]\n"),
    );
    let graph = package.parse("");
    assert!(
        matches!(script(&graph), BuildScript::Gap(_)),
        "{}",
        script(&graph).kind_str()
    );
    let second = cargo_run(&package, &[]);
    assert!(ran_again(&first, &second), "{}", second.unwrap_or_default());
    assert_eq!(doubt(&package.parse("")), None, "after the build");
}

/// What a build dependency asks for in its own dependencies is in the unit of the build of the script too
/// (`compute_metadata`): another feature, another folder, a dependency added or another version of a `path`
/// dependency make Cargo run the script again. Ploke follows the units as far as they go.
#[test]
fn what_a_build_dependency_asks_for_in_its_own_dependencies_makes_cargo_run_the_script_again() {
    let dep = |deps: &str| {
        format!(
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{deps}"
        )
    };
    let sub = |name: &str, version: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n[features]\nloud = []\n"
        )
    };
    let sublib = "#[cfg(feature = \"loud\")] pub fn is_loud() -> bool { true }\n\
                  #[cfg(not(feature = \"loud\"))] pub fn is_loud() -> bool { false }\n";
    let first = "sub = { path = \"../sub\" }\n";
    let package = Package::new(
        "2021",
        &texts(&files(&[
            (
                "Cargo.toml",
                &format!("{APP}[workspace]\n[build-dependencies]\ndep = {{ path = \"dep\" }}\n"),
            ),
            ("build.rs", &BY_FEATURE.replace("RUN_HEAD", RUN_HEAD)),
            ("src/main.rs", RUN_DOOR),
            ("dep/Cargo.toml", &dep(first)),
            (
                "dep/src/lib.rs",
                "pub fn is_loud() -> bool { sub::is_loud() }\n",
            ),
            ("sub/Cargo.toml", &sub("sub", "0.1.0")),
            ("sub/src/lib.rs", sublib),
            ("sub2/Cargo.toml", &sub("sub", "0.1.0")),
            ("sub2/src/lib.rs", sublib),
            ("sub3/Cargo.toml", &sub("sub2", "0.1.0")),
            ("sub3/src/lib.rs", sublib),
        ])),
    );
    let mut last = cargo_run(&package, &[]).expect("a calm build");
    assert_eq!(doubt(&package.parse("")), None, "nothing changed");
    // (a) the same package from another folder
    package.write("dep/Cargo.toml", &dep("sub = { path = \"../sub2\" }\n"));
    assert!(
        matches!(doubt(&package.parse("")), Some(ScriptDoubt::BuiltWith(_))),
        "another folder"
    );
    let run = cargo_run(&package, &[]);
    assert!(ran_again(&last, &run), "another folder: {run:?}");
    last = run.expect("a build");
    assert_eq!(
        doubt(&package.parse("")),
        None,
        "built for the other folder"
    );
    // (b) a feature turned on
    package.write(
        "dep/Cargo.toml",
        &dep("sub = { path = \"../sub2\", features = [\"loud\"] }\n"),
    );
    assert!(
        matches!(doubt(&package.parse("")), Some(ScriptDoubt::BuiltWith(_))),
        "a feature of the dependency of the build dependency"
    );
    let run = cargo_run(&package, &[]);
    assert!(ran_again(&last, &run), "a feature: {run:?}");
    last = run.expect("a build");
    assert_eq!(doubt(&package.parse("")), None, "built with the feature");
    // (c) a dependency added
    package.write(
        "dep/Cargo.toml",
        &dep(
            "sub = { path = \"../sub2\", features = [\"loud\"] }\nsub2 = { path = \"../sub3\" }\n",
        ),
    );
    assert!(
        matches!(doubt(&package.parse("")), Some(ScriptDoubt::BuiltWith(_))),
        "a dependency added"
    );
    let run = cargo_run(&package, &[]);
    assert!(ran_again(&last, &run), "added: {run:?}");
    last = run.expect("a build");
    assert_eq!(doubt(&package.parse("")), None, "built with the addition");
    // (d) another version of a `path` dependency of the build dependency
    package.write("sub3/Cargo.toml", &sub("sub2", "0.2.0"));
    assert!(
        matches!(doubt(&package.parse("")), Some(ScriptDoubt::BuiltWith(_))),
        "another version"
    );
    let run = cargo_run(&package, &[]);
    assert!(ran_again(&last, &run), "another version: {run:?}");
    // (e) a feature of the build dependency turns on one of its dependency, by the key of the line
    for (at, (name, line)) in [
        ("far-sub", "far-sub/loud"),
        ("far-sub", "far-sub?/loud"),
        ("sub", "sub?/loud"),
    ]
    .into_iter()
    .enumerate()
    {
        // `?` is only for an optional dependency, which another entry turns on.
        let (optional, turned_on) = match line.contains('?') {
            true => (", optional = true", format!("\"dep:{name}\", ")),
            false => ("", String::new()),
        };
        // Its own name for each, or Cargo takes the unit of the case before.
        let with = |far: &str| {
            dep(&format!(
                "{name} = {{ package = \"sub\", path = \"../sub2\"{optional} }}\n[features]\ndefault = [\"far{at}\"]\nfar{at} = [{turned_on}{far}]\n"
            ))
        };
        package.write("dep/Cargo.toml", &with(""));
        package.write(
            "dep/src/lib.rs",
            &format!(
                "pub fn is_loud() -> bool {{ {}::is_loud() }}\n",
                name.replace('-', "_")
            ),
        );
        last = cargo_run(&package, &[]).expect("a build");
        assert_eq!(doubt(&package.parse("")), None, "{line}: built without it");
        package.write("dep/Cargo.toml", &with(&format!("\"{line}\"")));
        let said = doubt(&package.parse(""));
        assert!(
            matches!(said, Some(ScriptDoubt::BuiltWith(_))),
            "{line}: {said:?}"
        );
        let run = cargo_run(&package, &[]);
        assert!(ran_again(&last, &run), "{line}: {run:?}");
    }
}
