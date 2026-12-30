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
