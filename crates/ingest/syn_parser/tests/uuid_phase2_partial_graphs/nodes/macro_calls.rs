//! Macro calls in the place of an item, and types in `extern` blocks. Neither has an ID, so they have no table: the
//! list of a file is compared as a whole, and then every value of it is changed in turn.

use std::fmt::Debug;

use ploke_test_tables::corrupt::assert_each_is_reported;
use ploke_test_tables::{FixtureFile, ledger};
use serde::{Serialize, de::DeserializeOwned};
use syn_parser::discovery::run_discovery_phase;
use syn_parser::parser::analyze_files_parallel;
use syn_parser::parser::expect::{Expect, SourceFile, Src, mismatches};
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::{ExpectedForeignType, ExpectedMacroCall, ForeignType};

const ABSENT: &str = "not (feature = \"absent\")";
const MISSING: &str = "not (feature = \"missing\")";

/// A value that the parser gets wrong, as a report shows it: its path in the list, and what is there.
type Fault = (&'static str, &'static str);

fn check<N>(want: Vec<N::Want>, got: &[N], file: &SourceFile, faults: &[Fault])
where
    N: Expect + Clone + Debug + PartialEq + Serialize + DeserializeOwned,
{
    let found = mismatches(&want, &got.to_vec(), file);
    let places: Vec<_> = found.iter().map(|one| (&*one.path, &*one.found)).collect();
    let report: Vec<_> = found.iter().map(ToString::to_string).collect();
    assert_eq!(places, faults, "\n{}\n", report.join("\n"));

    let examples: Vec<_> = got.iter().collect();
    for (index, (want, got)) in want.iter().zip(got).enumerate() {
        if !mismatches(want, got, file).is_empty() {
            // A change can repair a part of the fault.
            continue;
        }
        let check = |changed: &N| mismatches(want, changed, file);
        let count = assert_each_is_reported(got, check, &examples);
        println!("{index}: {count} changes");
    }
}

/// A call without conditions.
fn call(path: &[&'static str], owner: &'static str, text: &'static str) -> ExpectedMacroCall {
    ExpectedMacroCall {
        path: path.to_vec(),
        owner,
        span: Src::Whole(text),
        cfgs: vec![],
    }
}

#[test]
fn every_value_of_a_macro_call_is_compared() {
    let file = FixtureFile::open("fixture_rare_items", "src/macro_calls.rs");
    let want = vec![
        call(&["nothing"], "mod macro_calls", "nothing!();"),
        ExpectedMacroCall {
            cfgs: vec![ABSENT],
            ..call(
                &["std", "thread_local"],
                "mod macro_calls",
                "/// A path with two names, attributes and a condition.\n#[cfg(not(feature = \"absent\"))]\nstd::thread_local! {\n    static LOCAL: u8 = 1;\n}",
            )
        },
        call(&["nothing"], "impl Owner", "nothing!(in an impl);"),
        ExpectedMacroCall {
            cfgs: vec![MISSING],
            ..call(
                &["nothing"],
                "trait Named",
                "#[cfg(not(feature = \"missing\"))]\n    nothing! { in a trait }",
            )
        },
        // Other than in a node, the conditions are all that apply: first those around the call.
        ExpectedMacroCall {
            cfgs: vec![ABSENT, MISSING],
            ..call(
                &["nothing"],
                "mod inner",
                "#[cfg(not(feature = \"missing\"))]\n    nothing!(in a module);",
            )
        },
        ExpectedMacroCall {
            cfgs: vec![ABSENT, MISSING],
            ..call(
                &["nothing"],
                "mod macro_calls",
                "#[cfg(not(feature = \"missing\"))]\n    nothing!(in an extern block);",
            )
        },
        call(&["nothing"], "const IN_CONST", "nothing!(in a const);"),
        call(&["nothing"], "static IN_STATIC", "nothing!(in a static);"),
    ];
    // The parser leaves out the condition of the `extern` block, which it keeps for functions, statics and types there.
    let faults = [
        ("[5].cfgs[0]", "\"not (feature = \\\"missing\\\")\""),
        ("[5].cfgs[1]", "nothing"),
    ];
    check(want, file.graph.macro_calls(), &file.source, &faults);
}

/// Only nightly Rust has them, so they are in no fixture.
#[test]
fn every_value_of_a_foreign_type_is_compared() {
    let lib = r#"
extern "C" { type Plain; }
#[cfg(not(feature = "absent"))]
mod js {
    #[cfg(not(feature = "missing"))]
    extern "C" {
        /// Doc.
        #[cfg(not(feature = "gone"))]
        pub type Opaque;
        #[cfg(feature = "absent")]
        type Off;
    }
}
"#;
    for edition in ["2015", "2021"] {
        let folder = tempfile::tempdir().expect("a folder");
        let manifest = format!(
            "[package]\nname = \"foreign\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n"
        );
        std::fs::write(folder.path().join("Cargo.toml"), manifest).expect("manifest");
        std::fs::create_dir(folder.path().join("src")).expect("src");
        std::fs::write(folder.path().join("src/lib.rs"), lib).expect("lib.rs");
        let found = run_discovery_phase(None, &[folder.path().to_path_buf()]).expect("a package");
        let graph = analyze_files_parallel(&found, 0).remove(0);
        let graph = graph.expect("the file parses");
        let file = SourceFile::read(folder.path(), &graph.file_path, graph.crate_namespace);
        let mut file = file.expect("the file is there");
        file.names = ledger::names(&graph, &file.text);

        let want = vec![
            ExpectedForeignType {
                name: "Plain",
                owner: "mod crate",
                span: Src::Whole("type Plain;"),
                cfgs: vec![],
            },
            ExpectedForeignType {
                name: "Opaque",
                owner: "mod js",
                span: Src::Whole(
                    "/// Doc.\n        #[cfg(not(feature = \"gone\"))]\n        pub type Opaque;",
                ),
                cfgs: vec![ABSENT, MISSING, "not (feature = \"gone\")"],
            },
        ];
        check::<ForeignType>(want, graph.foreign_types(), &file, &[]);
    }
}
