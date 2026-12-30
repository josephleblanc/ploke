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

/// Cargo keeps what the compiler said of itself in `target`.
#[test]
fn the_compiler_of_the_last_build_decides_conditions_of_rustversion() {
    for edition in ["2015", "2021"] {
        let manifest =
            format!("{HEAD}edition = \"{edition}\"\n[dependencies]\nrustversion = \"1\"\n");
        let parse = |version: Option<&str>, library: &str| {
            let said = version.map(|version| {
                format!(
                    r#"{{"outputs":{{"1":{{"stdout":"rustc {version} (0123 2020-07-11)\nhost: x86_64-unknown-linux-gnu\n"}}}}}}"#
                )
            });
            let mut files = vec![("Cargo.toml", manifest.as_str()), ("src/lib.rs", library)];
            files.extend(
                said.iter()
                    .map(|said| ("target/.rustc_info.json", said.as_str())),
            );
            parsed_package(&files).1
        };
        let undecided = |output: &syn_parser::ParserOutput| -> Vec<String> {
            let graph = output.merged_graph.as_ref().unwrap();
            graph.undecided_cfgs.iter().cloned().collect()
        };

        let stable = parse(Some("1.101.0"), BY_VERSION);
        assert_eq!(
            function_names(&stable),
            ["on_all", "on_others", "try_from_str"]
        );
        assert!(undecided(&stable).is_empty(), "{edition}");
        let nightly = parse(Some("1.46.0-nightly"), BY_VERSION);
        assert_eq!(
            function_names(&nightly),
            ["on_all", "on_nightly", "try_from_str"]
        );

        // Both stay as they are written, and the graph says that nobody knows.
        let alone = "#[rustversion::nightly]\nfn on_nightly() {}\n#[rustversion::since(1.34)]\nfn since() {}\n";
        let unknown = parse(None, alone);
        assert_eq!(
            function_names(&unknown),
            ["on_nightly", "since"],
            "{edition}"
        );
        let names = ["rustversion::nightly", "rustversion::since(1.34)"];
        assert_eq!(undecided(&unknown), names, "{edition}");
        let refused = std::panic::catch_unwind(|| parse(None, BY_VERSION));
        let refused = refused
            .err()
            .and_then(|error| error.downcast::<String>().ok());
        let refused = refused.expect("two items have one ID");
        assert!(refused.contains("SharedId"), "{edition}: {refused}");
    }
}
