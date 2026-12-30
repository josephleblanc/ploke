//! Which items of a package are kept, given its features, platform and build script.

use super::targets::{function_names, parsed_package};

const HEAD: &str = "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\n";

const LIBRARY: &str = r#"
#[cfg(unix)]
pub mod on_unix;
#[cfg(windows)]
pub mod on_windows;
#[cfg(all(target_os = "linux", target_arch = "wasm32"))]
pub fn on_wasm() {}
#[cfg(feature = "std")]
pub fn with_std() {}
#[cfg(feature = "extra")]
pub fn with_extra() {}
#[cfg(any(windows, has_probe))]
pub fn with_probe() {}
#[cfg(not(has_probe))]
pub fn without_probe() {}
#[cfg(test)]
fn in_tests() {}
"#;

const KEPT: [&str; 4] = ["in_tests", "unix_only", "with_std", "without_probe"];

fn kept_and_undecided(edition: &str, extra: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let features = "[features]\ndefault = [\"std\"]\nstd = []\nfull = [\"extra\"]\nextra = []\n";
    let manifest = format!("{HEAD}edition = \"{edition}\"\n{features}");
    let mut files = vec![
        ("Cargo.toml", manifest.as_str()),
        ("src/lib.rs", LIBRARY),
        ("src/on_unix.rs", "pub fn unix_only() {}\n"),
        ("src/on_windows.rs", "pub fn windows_only() {}\n"),
    ];
    files.extend(extra);
    let (_tmp, output) = parsed_package(&files);
    let kept = function_names(&output);
    let graph = output.merged_graph.as_ref().unwrap();
    (
        kept.into_iter().map(str::to_string).collect(),
        graph.undecided_cfgs.iter().cloned().collect(),
    )
}

#[test]
fn only_items_of_the_active_configuration_are_kept() {
    for edition in ["2015", "2021"] {
        let (kept, undecided) = kept_and_undecided(edition, &[]);
        assert_eq!(kept, KEPT, "edition {edition}");
        assert!(undecided.is_empty(), "edition {edition}: {undecided:?}");
    }
}

#[test]
fn names_a_build_script_may_set_are_reported() {
    let (kept, undecided) = kept_and_undecided("2021", &[("build.rs", "fn main() {}\n")]);
    assert_eq!(kept, KEPT);
    assert_eq!(undecided, ["has_probe"]);
}

#[test]
fn a_condition_of_cfg_select_can_need_the_build_script() {
    let lib = "cfg_select! { has_probe => { pub fn probe() {} } unix => { pub fn plain() {} } any(unix, has_more) => {} }\n";
    let files = [("src/lib.rs", lib), ("build.rs", "fn main() {}\n")];
    let (kept, undecided) = kept_and_undecided("2021", &files);
    assert_eq!(kept, ["plain"]);
    assert_eq!(undecided, ["has_probe"]);
}

const BY_VERSION: &str = r#"
#[rustversion::before(1.34)]
fn try_from_str() -> u8 { 0 }
#[rustversion::since(1.34)]
fn try_from_str() -> u16 { 0 }
#[rustversion::nightly]
fn on_nightly() {}
#[rustversion::not(nightly)]
fn on_others() {}
#[rustversion::attr(nightly, inline)]
fn on_all() {}
pub struct Host;
impl Host {
    #[rustversion::before(1.34)]
    fn method(&self) {}
    #[rustversion::any(stable, since(1.34))]
    fn method(&self) {}
}
"#;

/// Parses a package with these dependencies. Cargo keeps what the compiler said of itself in `target`.
fn built_with(
    version: Option<&str>,
    edition: &str,
    dependencies: &str,
    library: &str,
) -> syn_parser::ParserOutput {
    let manifest = format!("{HEAD}edition = \"{edition}\"\n[dependencies]\n{dependencies}\n");
    let mut files = vec![("Cargo.toml", manifest.as_str()), ("src/lib.rs", library)];
    let said = version.map(|version| {
        format!(
            r#"{{"outputs":{{"1":{{"stdout":"rustc {version} (0123 2020-07-11)\nhost: x86_64-unknown-linux-gnu\n"}}}}}}"#
        )
    });
    let said = said.iter().map(String::as_str);
    files.extend(said.map(|said| ("target/.rustc_info.json", said)));
    parsed_package(&files).1
}

fn undecided(output: &syn_parser::ParserOutput) -> Vec<&str> {
    let graph = output.merged_graph.as_ref().unwrap();
    graph.undecided_cfgs.iter().map(String::as_str).collect()
}

/// The attributes that are macros, whose output is not known.
fn attribute_macros(output: &syn_parser::ParserOutput) -> Vec<String> {
    let graph = output.merged_graph.as_ref().unwrap();
    let calls = graph.graph.macro_calls.iter();
    let calls = calls.filter(|call| call.place.attribute_on().is_some());
    calls.map(|call| call.path.join("::")).collect()
}

const VERSIONS: &str = "rustversion = \"1\"";

#[test]
fn the_compiler_of_the_last_build_decides_conditions_of_rustversion() {
    for edition in ["2015", "2021"] {
        let parse = |version, library| built_with(version, edition, VERSIONS, library);
        let stable = parse(Some("1.101.0"), BY_VERSION);
        let names = ["on_all", "on_others", "try_from_str"];
        assert_eq!(function_names(&stable), names, "{edition}");
        assert!(undecided(&stable).is_empty(), "{edition}");
        assert!(attribute_macros(&stable).is_empty(), "{edition}");
        let nightly = parse(Some("1.46.0-nightly"), BY_VERSION);
        let names = ["on_all", "on_nightly", "try_from_str"];
        assert_eq!(function_names(&nightly), names, "{edition}");

        // Both stay as they are written, and the graph says that nobody knows.
        let alone = "#[rustversion::nightly]\nfn on_nightly() {}\n#[rustversion::since(1.34)]\nfn since() {}\n";
        let unknown = parse(None, alone);
        let names = ["on_nightly", "since"];
        assert_eq!(function_names(&unknown), names, "{edition}");
        let names = ["rustversion::nightly", "rustversion::since(1.34)"];
        assert_eq!(undecided(&unknown), names, "{edition}");
        let names = ["rustversion::nightly", "rustversion::since"];
        assert_eq!(attribute_macros(&unknown), names, "{edition}");
        let refused = std::panic::catch_unwind(|| parse(None, BY_VERSION));
        let refused = refused
            .err()
            .and_then(|error| error.downcast::<String>().ok());
        let refused = refused.expect("two items have one ID");
        assert!(refused.contains("SharedId"), "{edition}: {refused}");
    }
}

/// Such an attribute leaves the item as it is written. One that nobody can decide is a macro.
#[test]
fn a_decided_condition_of_rustversion_is_no_unknown_attribute() {
    let library = r#"
/// Text
#[inline] #[rustversion::since(1.34)] #[odd] fn free() {}
pub struct Host;
#[rustversion::attr(nightly, inline)] impl Host { #[rustversion::since(1.34)] fn method(&self) {} }
macro_rules! make { ($name:ident) => { #[allow(unused)] #[rustversion::since(1.34)] fn $name() {} } }
make! { made }
"#;
    let known = [
        "allow Inert",
        "inline Inert",
        "odd Macro",
        "rustversion::attr Inert",
        "rustversion::since Inert",
        "rustversion::since Inert",
        "rustversion::since Inert",
    ];
    // A macro before `#[odd]` can take it away.
    let open = known.map(|line| match line {
        "odd Macro" => "odd Unknown".to_string(),
        _ if line.starts_with("rustversion") => line.replace("Inert", "Macro"),
        _ => line.to_string(),
    });
    let known = known.map(str::to_string);
    for edition in ["2015", "2021"] {
        for (version, expected) in [(Some("1.101.0"), &known), (None, &open)] {
            let mut output = built_with(version, edition, VERSIONS, library);
            let mut found = Vec::new();
            let graph = &mut output.merged_graph.as_mut().unwrap().graph;
            graph.for_each_attributes(|_, _, attributes| {
                let lines = attributes.iter().map(|attribute| {
                    let name = attribute.name.replace(' ', "");
                    format!("{name} {}", attribute.state.as_str())
                });
                found.extend(lines);
            });
            found.sort();
            assert_eq!(found, expected, "{edition} {version:?}");
        }
    }
}

/// `new` is there from 1.200 on, `old` before it.
#[test]
fn conditions_of_rustversion_are_found_by_their_import() {
    let library = r#"
extern crate rustversion;
mod by_name { use rustversion::{since, before as until};
    #[since(1.200)] fn name_new() {} #[until(1.200)] fn name_old() {} }
mod by_crate { use rustversion as rv;
    #[rv::since(1.200)] fn crate_new() {} #[rv::not(since(1.200))] fn crate_old() {} }
mod by_glob { use rustversion::*;
    #[since(1.200)] fn glob_new() {} #[before(1.200)] fn glob_old() {} }
mod by_two { use self::rv::since; use rustversion::{self as rv};
    #[since(1.200)] fn two_new() {} #[self::rv::before(1.200)] fn two_old() {} }
mod by_extern { extern crate rustversion as rv;
    #[rv::since(1.200)] fn extern_new() {} #[rv::before(1.200)] fn extern_old() {} }
mod with_colons {
    #[::rustversion::since(1.200)] fn colons_new() {} #[::rustversion::before(1.200)] fn colons_old() {} }
mod around { use rustversion::since; mod inner { #[since(1.200)] fn no_import() {} } }
"#;
    for edition in ["2015", "2021"] {
        let output = built_with(Some("1.101.0"), edition, VERSIONS, library);
        let names = [
            "colons_old",
            "crate_old",
            "extern_old",
            "glob_old",
            "name_old",
            "no_import",
            "two_old",
        ];
        assert_eq!(function_names(&output), names, "{edition}");
        assert_eq!(attribute_macros(&output), ["since"], "{edition}");
        assert!(undecided(&output).is_empty(), "{edition}");
    }
}

/// Such an attribute is a macro that ploke does not know, as before.
#[test]
fn another_macro_of_the_name_is_no_condition() {
    let library = r#"
mod by_module { mod rustversion {} #[rustversion::since(1.200)] fn module() {} }
mod by_use { use other::rustversion; #[rustversion::since(1.200)] fn used() {} }
mod by_alias { use other as rustversion; #[rustversion::since("x")] fn alias() {} }
mod by_name { use other::since; #[since(1.200)] fn name() {} }
mod by_none { #[since(1.200)] fn none() {} }
mod unknown { #[rustversion::unknown(1.200)] fn unknown() {} }
"#;
    let output = built_with(Some("1.101.0"), "2021", VERSIONS, library);
    let names = ["alias", "module", "name", "none", "unknown", "used"];
    assert_eq!(function_names(&output), names);
    assert_eq!(attribute_macros(&output).len(), 6);
    assert!(undecided(&output).is_empty());
}

/// rustc refuses `rustversion::since` where a glob brings another `rustversion` than the crate (E0659), so a glob does not
/// matter there. `self::rustversion` never means the crate, only what the module has, and that is not known here.
#[test]
fn self_leads_to_the_module_and_not_to_the_crate() {
    let library = r#"
mod other { pub mod rustversion {} }
mod by_glob { use crate::other::*; #[self::rustversion::since(1.200)] fn glob() {} }
mod by_use { use self::rustversion::since; use crate::other::*; #[since(1.200)] fn used() {} }
mod in_crate { use rustversion; #[self::rustversion::since(1.200)] fn known() {} }
"#;
    let output = built_with(Some("1.101.0"), "2021", VERSIONS, library);
    assert_eq!(function_names(&output), ["glob", "used"]);
    assert_eq!(
        attribute_macros(&output),
        ["self::rustversion::since", "since"]
    );
}

#[test]
fn the_manifest_says_what_is_called_rustversion() {
    let library =
        "#[rustversion::since(1.200)] fn first() {}\n#[rv::since(1.200)] fn second() {}\n";
    for (dependencies, names) in [
        (
            "rustversion = { package = \"other\", version = \"1\" }",
            &["first", "second"][..],
        ),
        (
            "rv = { package = \"rustversion\", version = \"1\" }",
            &["first"],
        ),
        ("rustversion = \"1\"", &["second"]),
        ("", &["first", "second"]),
    ] {
        let output = built_with(Some("1.101.0"), "2021", dependencies, library);
        assert_eq!(function_names(&output), names, "{dependencies}");
        assert_eq!(
            attribute_macros(&output).len(),
            names.len(),
            "{dependencies}"
        );
    }
}

#[test]
fn conditions_of_rustversion_count_in_and_on_macro_calls() {
    let library = r#"
macro_rules! make { ($old:ident $new:ident $all:ident) => {
    #[rustversion::since(1.200)] fn $new() {}
    #[rustversion::before(1.200)] fn $old() {}
    fn $all() {}
} }
make! { first_old first_new first }
#[rustversion::before(1.200)] make! { second_old second_new second }
#[rustversion::since(1.200)] make! { third_old third_new third }
macro_rules! short { ($old:ident $new:ident) => {
    #[since(1.200)] fn $new() {}
    #[rustversion::before(1.200)] fn $old() {}
} }
mod with_use { use rustversion::since; short! { fourth_old fourth_new } }
"#;
    for edition in ["2015", "2021"] {
        let output = built_with(Some("1.101.0"), edition, VERSIONS, library);
        let names = ["first", "first_old", "fourth_old", "second", "second_old"];
        assert_eq!(function_names(&output), names, "{edition}");
        assert!(attribute_macros(&output).is_empty(), "{edition}");
    }
}

/// `attr` adds attributes, or takes the word `const`, which is none: then the output stays unknown.
#[test]
fn attributes_are_added_for_a_version() {
    let library = r#"
#[rustversion::attr(before(1.200), cfg(windows))] fn on_windows() {}
#[rustversion::attr(since(1.200), cfg(windows))] fn unchanged() {}
#[rustversion::attr(since(1.200), const)] fn not_const() {}
#[rustversion::attr(before(1.200), const)] fn maybe_const() {}
"#;
    for edition in ["2015", "2021"] {
        let output = built_with(Some("1.101.0"), edition, VERSIONS, library);
        let names = ["maybe_const", "not_const", "unchanged"];
        assert_eq!(function_names(&output), names, "{edition}");
        assert_eq!(
            attribute_macros(&output),
            ["rustversion::attr"],
            "{edition}"
        );
    }
    let output = built_with(None, "2021", VERSIONS, library);
    assert_eq!(function_names(&output).len(), 4);
    assert_eq!(attribute_macros(&output).len(), 4);
}

/// ploke says that it cannot read the condition, and keeps the item.
#[test]
fn a_condition_that_cannot_be_read_is_undecided() {
    let library = "#[rustversion::any(edition(2024), nightly)] fn later() {}\n";
    let output = built_with(Some("1.101.0"), "2021", VERSIONS, library);
    assert_eq!(function_names(&output), ["later"]);
    assert_eq!(
        undecided(&output),
        ["rustversion::any(edition(2024),nightly)"]
    );
}

/// The release of the last build, and before the first one that of a `rust-toolchain` file, if it is exact.
#[test]
fn a_release_is_known_from_a_build_or_an_exact_pin() {
    let toml = |channel: &str| format!("[toolchain]\nchannel = \"{channel}\"\ncomponents = []\n");
    let old = "app/rust-toolchain";
    let new = "app/rust-toolchain.toml";
    let above = "rust-toolchain.toml";
    let built = r#"{"outputs":{"1":{"stdout":"rustc 1.99.0 (0123 2026-07-11)\n"}}}"#.to_string();
    let path = "[toolchain]\npath = \"/opt/rust\"\n".to_string();
    let host = "1.101.0-x86_64-unknown-linux-gnu";
    let cases: [(&[(&str, String)], Option<&str>); 14] = [
        (&[], None),
        (&[(old, "1.101.0\n".into())], Some("1.101.0")),
        (&[(old, toml("1.101.0"))], Some("1.101.0")),
        (&[(new, toml("1.101.0"))], Some("1.101.0")),
        (&[(new, toml(host))], Some("1.101.0")),
        (&[(above, toml("1.101.0"))], Some("1.101.0")),
        (&[(new, toml("stable"))], None),
        (&[(new, toml("1.101"))], None),
        (&[(new, toml("1.101.0-beta.3"))], None),
        (&[(new, toml("nightly-2026-12-01"))], None),
        (&[(new, path)], None),
        // The nearest file counts, and the old name before the new one.
        (&[(new, toml("stable")), (above, toml("1.101.0"))], None),
        (&[(old, "stable".into()), (new, toml("1.101.0"))], None),
        // What was built is what the code was checked with.
        (
            &[
                ("app/target/.rustc_info.json", built),
                (new, toml("1.101.0")),
            ],
            Some("1.99.0"),
        ),
    ];
    for (added, release) in cases {
        let folder = tempfile::tempdir().expect("a folder");
        let app = folder.path().join("app");
        let manifest = format!("{HEAD}edition = \"2021\"\n");
        let mut files = vec![
            ("app/Cargo.toml", manifest.as_str()),
            ("app/src/lib.rs", ""),
        ];
        files.extend(added.iter().map(|(file, text)| (*file, text.as_str())));
        for (file, text) in &files {
            let file = folder.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
            std::fs::write(file, text).expect("a file");
        }
        let parsed = syn_parser::try_run_phases_and_merge(&app).expect("the package parses");
        let graph = parsed.merged_graph.expect("a graph");
        let context = graph.crate_context.as_ref().expect("a context");
        assert_eq!(context.release.as_deref(), release, "{files:?}");
    }
}
