//! What the code of derives names, and when it is not known.

use std::collections::BTreeSet;

use syn_parser::parser::nodes::{AnyNodeId, DerivedBy, DerivedCode, ItemSpan};
use syn_parser::resolve::type_resolution_v2::bodies::{NoCode, resolve_types_and_bodies};
use syn_parser::{GraphAccess, ParserOutput};

use super::body_macros::build_with;
use super::body_names::{is_unwritten, leads_of, parse_with, reports, starts_of};

/// What each derived method names, as `Lamp::clone: text kind leads`. The impl says of what type the method is.
fn uses(output: &ParserOutput, text: &str) -> Vec<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let starts = starts_of(output);
    let mut all = Vec::new();
    for report in reports(output) {
        let owner = AnyNodeId::from(report.owner);
        let mut impls = graph.impls().iter();
        let found = impls.find_map(|node| {
            let method = node
                .methods
                .iter()
                .find(|it| AnyNodeId::from(it.id) == owner)?;
            Some((method, node.derived_by?))
        });
        let Some((method, by)) = found else {
            continue;
        };
        assert_eq!(by, DerivedBy::Compiler(DerivedCode::Known));
        assert_eq!(method.body, None, "nobody wrote it");
        let ItemSpan::Made { call, start, .. } = method.span else {
            panic!("{:?} is not made", method.span);
        };
        let mut calls = graph.macro_calls().iter();
        let call = calls.find(|it| it.id == call).expect("the call");
        let made = call.made_text.as_deref().expect("a text");
        let made = &made[start as usize..];
        for one in report.uses.iter().filter(|one| !is_unwritten(one)) {
            let written = &made[one.place.start as usize..one.place.end as usize];
            let (kind, leads) = (one.kind.as_str(), leads_of(one, &starts, text));
            all.push(format!("{}: {written} {kind} {leads}", method.name));
        }
    }
    all
}

/// Why the code of derived methods is not known: `clone: OtherCompiler`.
fn gaps(output: &ParserOutput) -> BTreeSet<String> {
    let graph = output.merged_graph.as_ref().expect("a graph");
    let found = resolve_types_and_bodies(graph, &output.module_trees);
    let without = found.expect("bodies").1.without;
    let methods = graph.impls().iter().flat_map(|node| &node.methods);
    let methods = methods.filter_map(|method| {
        let own = AnyNodeId::from(method.id);
        let (_, why) = without.iter().find(|(id, _)| AnyNodeId::from(*id) == own)?;
        let NoCode::Derived(DerivedBy::Compiler(why)) = why else {
            panic!("{why:?}");
        };
        Some(format!("{}: {why:?}", method.name))
    });
    methods.collect()
}

const LAMPS: &str = "\
pub struct Glass(u8);
impl Clone for Glass { fn clone(&self) -> Glass { Glass(self.0) } }
#[derive(Clone)] pub struct Lamp { glass: Glass }
#[derive(PartialEq)] pub enum Way { In(u8), Out }
#[derive(Default)] pub struct Shelf<T> { lamps: Vec<T> }
mod clone { pub trait Clone {} }
";

/// In edition 2015 the paths of written code start in the package, and those of derives do not.
#[test]
fn the_code_of_a_derive_is_read_like_all_code() {
    let number =
        "eq: ::core::intrinsics::discriminant_value Call core::intrinsics::discriminant_value";
    // What `discriminant_value` gives is known only with `core`.
    let equal = "eq: == Operator ? type of another package";
    let default = "::core::default::Default::default Call any std::default::Default::default";
    let wanted = [
        "clone: Lamp Literal Struct@3",
        "clone: ::core::clone::Clone::clone Call any std::clone::Clone::clone",
        number,
        equal,
        number,
        "eq: Self::In Pattern Variant",
        "eq: Self::In Pattern Variant",
        "eq: == Operator std::cmp::PartialEq::eq",
        "default: Shelf Literal Struct@5",
        &format!("default: {default}"),
    ];
    for edition in ["2015", "2018", "2021", "2024"] {
        let output = parse_with(edition, LAMPS, build_with("1.101.0"));
        let mut found = uses(&output, LAMPS);
        found.sort();
        let mut wanted = wanted.to_vec();
        wanted.sort();
        assert_eq!(found, wanted, "{edition}");
        assert_eq!(gaps(&output), BTreeSet::new(), "{edition}");
    }
}

#[test]
fn only_the_known_compiler_gives_the_code() {
    let gap =
        BTreeSet::from(["clone", "default", "eq"].map(|name| format!("{name}: OtherCompiler")));
    let new = parse_with("2021", LAMPS, |_| {});
    assert_eq!(gaps(&new), gap, "nothing was built");
    let old = parse_with("2021", LAMPS, build_with("1.100.0"));
    assert_eq!(gaps(&old), gap);
    assert_eq!(uses(&old, LAMPS), Vec::<String>::new());
}

/// All that the code of `fmt` names is known, and still not what it runs.
#[test]
fn fmt_keeps_its_gap() {
    let text = "#[derive(Debug, Clone)] pub struct Lamp { size: u8 }\n";
    let output = parse_with("2021", text, build_with("1.101.0"));
    assert_eq!(
        gaps(&output),
        BTreeSet::from(["fmt: HandsOver".to_string()])
    );
}

/// `absent::Copied` can be the `Copy` of `std` under another name. Then `clone` is `*self`.
#[test]
fn a_derive_that_is_not_known_can_change_others() {
    let is_known = |text: &str| {
        let gaps = gaps(&parse_with("2021", text, build_with("1.101.0")));
        let other = BTreeSet::from(["clone: OtherDerive".to_string()]);
        assert!(gaps.is_empty() || gaps == other, "{gaps:?}");
        gaps.is_empty()
    };
    assert!(!is_known(
        "#[derive(Clone, derive_more::Copied)] pub struct Lamp { size: u8 }\n"
    ));
    assert!(!is_known(
        "#[derive(derive_more::Copied)] #[derive(Clone)] pub struct Lamp(u8);\n"
    ));
    // rustc has expanded `Clone` by then.
    assert!(is_known(
        "#[derive(Clone)] #[derive(derive_more::Copied)] pub struct Lamp(u8);\n"
    ));
    // `Copy` changes nothing here.
    assert!(is_known(
        "#[derive(Clone, derive_more::Copied)] pub struct Lamp<T>(T);\n"
    ));
    assert!(is_known(
        "#[derive(Default, derive_more::Copied)] pub struct Lamp(u8);\n"
    ));
    assert!(is_known(
        "#[derive(Clone, Copy, derive_more::Copied)] pub struct Lamp(u8);\n"
    ));
}
