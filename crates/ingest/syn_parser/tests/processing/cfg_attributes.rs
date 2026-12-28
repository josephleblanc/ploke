//! Exploration of `cfg` attribute processing
//!
//! Testing Strategy:
//! - Use direct string parsing (no fixtures) for rapid iteration
//! - Validate both parsing AND semantic understanding of conditions
//! - Test edge cases in cfg predicate syntax
//!
//! Crates being explored:
//! - `parse_cfg`: Main parser for cfg conditions, provides:
//!   - Structured AST for cfg predicates
//!   - Logical operator support (any/all/not)
//!   - Feature flag and target configuration parsing
//!

mod test_cfg_expr {
    use parse_cfg;
    #[test]
    fn mock_string_basic() -> Result<(), parse_cfg::ParseError> {
        let cfg: parse_cfg::Cfg = r#"cfg(any(unix, feature = "extra"))"#.parse()?;
        assert_eq!(
            parse_cfg::Cfg::Any(vec![
                parse_cfg::Cfg::Is("unix".into()),
                parse_cfg::Cfg::Equal("feature".into(), "extra".into()),
            ]),
            cfg
        );

        let is_set = cfg.eval(|key, comparison| {
            if key == "feature" && comparison == "extra" {
                Some(comparison)
            } else {
                None
            }
        });
        assert!(is_set);

        let target = "powerpc64le-unknown-linux-gnu".parse()?;
        assert_eq!(
            parse_cfg::Target::Triple {
                arch: "powerpc64le".into(),
                vendor: "unknown".into(),
                os: "linux".into(),
                env: Some("gnu".into()),
            },
            target
        );

        // `Cfg` and `Target` types take an optional generic argument for the string type,
        // so you can parse slices without allocating `String`s, or parse into `Cow<str>`.
        let target = parse_cfg::Target::<&str>::parse_generic("powerpc64le-unknown-linux-gnu")?;
        assert_eq!(
            parse_cfg::Target::Triple {
                arch: "powerpc64le",
                vendor: "unknown",
                os: "linux",
                env: Some("gnu"),
            },
            target
        );

        Ok(())
    }

    #[test]
    #[ignore = "Phase 3: Test cfg-expr parsing and evaluation"]
    fn mock_string_logical_operators() {
        // Placeholder for Phase 3 tests
    }

    #[test]
    #[ignore = "Phase 3: Test cfg-expr parsing and evaluation"]
    fn mock_string_complex() {
        // Placeholder for Phase 3 tests
    }

    // #[cfg(feature = "feature_a")]
    //  mod a {
    //      #[cfg(feature = "feature_b")]
    //      fn func_feature_b() {}
    //      #[cfg(not(feature = "feature_a"))]
    //      fn func_feature_not_a() {}
    //  }
    #[test]
    #[ignore = "Phase 3: Test cfg-expr parsing and evaluation"]
    fn mock_string_basic_eval() {
        // Placeholder for Phase 3 tests
    }

    // Test duplicates under different cfgs:
    //
    //  mod a {
    //      #[cfg(feature = "feature_a")]
    //      fn func_feature_dup() {}
    //      #[cfg(not(feature = "feature_a"))]
    //      fn func_feature_dup() {}
    //  }
    #[test]
    #[ignore = "Phase 3: Test cfg-expr parsing and evaluation"]
    fn mock_string_complex_eval() {
        // Placeholder for Phase 3 tests
    }
}

#[test]
#[ignore = "Phase 3: Test cfg-expr parsing and evaluation"]
#[cfg(not(feature = "type_bearing_ids"))]
fn test_target_specific_conditions() {
    // Placeholder for Phase 3 tests
}

#[test]
#[ignore = "Phase 3: Test cfg-expr parsing and evaluation"]
#[cfg(not(feature = "type_bearing_ids"))]
fn test_cfg_attribute_roundtrip() {
    // Placeholder for Phase 3 tests
}

// As in rustc, a parameter that is not in the configuration does not exist.
#[test]
fn parameters_outside_the_configuration_do_not_exist() {
    use syn_parser::{GraphAccess, parser::nodes::TypeDefNode};

    let text = r#"
pub struct Only;
pub fn function(#[cfg(off)] _a: Gone, _b: Only) {}
pub struct Gen<#[cfg(off)] W, T>(pub T);
impl Only { pub fn method(&self, #[cfg(off)] _a: Gone) {} }
pub trait Call { fn call(&self, #[cfg(off)] _a: Gone); }
extern "C" { pub fn foreign(#[cfg(off)] a: Gone, b: i32) -> i32; }
"#;
    for edition in ["2015", "2021"] {
        let dir = tempfile::tempdir().expect("temporary folder");
        let manifest =
            format!("[package]\nname = \"params\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n");
        std::fs::create_dir(dir.path().join("src")).expect("folder");
        std::fs::write(dir.path().join("Cargo.toml"), manifest).expect("manifest");
        std::fs::write(dir.path().join("src/lib.rs"), text).expect("source file");
        let output = syn_parser::try_run_phases_and_merge(dir.path()).expect("the package parses");
        let graph = output.merged_graph.as_ref().expect("a graph");
        for function in graph.functions() {
            assert_eq!(function.parameters.len(), 1, "{} {edition}", function.name);
        }
        assert_eq!(graph.functions().len(), 2);
        let methods = graph.impls()[0]
            .methods
            .iter()
            .chain(&graph.traits()[0].methods);
        for method in methods {
            assert_eq!(method.parameters.len(), 1, "{} {edition}", method.name);
        }
        let mut types = graph.defined_types().iter();
        let generics = types.find_map(|node| match node {
            TypeDefNode::Struct(node) if node.name == "Gen" => Some(node.generic_params.len()),
            _ => None,
        });
        assert_eq!(generics, Some(1), "edition {edition}");
    }
}
