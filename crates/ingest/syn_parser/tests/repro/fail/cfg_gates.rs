//! What is left of
//! [KL-003](../../../../../../docs/design/known_limitations/KL-003-cfg-disjoint-duplicate-inline-mod.md):
//! items for test builds and for normal builds are both kept, so a module declared once for each
//! has two definitions at one path.

use syn_parser::try_run_phases_and_merge;

use crate::repro::validate_fixture;

#[test]
fn one_module_for_tests_and_one_for_normal_builds() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest =
        "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n";
    std::fs::write(tmp.path().join("Cargo.toml"), manifest).unwrap();
    std::fs::create_dir(tmp.path().join("src")).unwrap();
    std::fs::write(
        tmp.path().join("src/lib.rs"),
        "#[cfg(test)]\nmod clock {}\n#[cfg(not(test))]\nmod clock {}\n",
    )
    .unwrap();
    validate_fixture(tmp.path());

    let Err(error) = try_run_phases_and_merge(tmp.path()) else {
        panic!("two definitions of `crate::clock` should be an error");
    };
    let message = error.to_string();
    assert!(
        message.contains("Duplicate definition path 'crate::clock'"),
        "got: {message}"
    );
}
