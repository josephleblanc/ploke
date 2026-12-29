//! That the fixtures have every variant of an enum.

use std::collections::BTreeSet;

/// The names of all variants, the reasons for those that no fixture has, and a function that names the variant of a
/// value. Its `match` has no wildcard, so that a new variant does not compile until it is listed here.
///
/// # Example
/// ```ignore
/// variants!(relation: SyntacticRelation { Contains, Sibling: "never made" });
/// ```
#[macro_export]
macro_rules! variants {
    ($name:ident: $enum:ident { $($variant:ident $(: $reason:literal)?),* $(,)? }) => {
        #[allow(non_upper_case_globals)]
        mod $name {
            use super::*;
            pub const LISTED: &[(&str, Option<&str>)] = &[
                $((stringify!($variant), $crate::variants!(@reason $($reason)?))),*
            ];
            pub fn name(value: &$enum) -> &'static str {
                match value {
                    $($enum::$variant { .. } => stringify!($variant)),*
                }
            }
        }
    };
    (@reason) => { None };
    (@reason $reason:literal) => { Some($reason) };
}

/// Every listed variant without a reason was seen, and none with one.
pub fn assert_seen(listed: &[(&str, Option<&str>)], seen: impl IntoIterator<Item = &'static str>) {
    let seen: BTreeSet<_> = seen.into_iter().collect();
    let missing = listed
        .iter()
        .filter(|(name, reason)| reason.is_none() && !seen.contains(name));
    let missing: Vec<_> = missing.map(|(name, _)| name).collect();
    assert!(missing.is_empty(), "in no fixture: {missing:?}");
    let known = listed
        .iter()
        .filter(|(name, reason)| reason.is_some() && seen.contains(name));
    let known: Vec<_> = known.collect();
    assert!(
        known.is_empty(),
        "now in a fixture, so the reason is out of date: {known:?}"
    );
}
