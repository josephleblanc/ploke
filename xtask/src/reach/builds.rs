//! The builds that the check answers for.

use std::env::consts::{ARCH, OS};

use super::source::Names;

/// What is the same in every build of the child, on this machine. All other flags can be on in one and off in another: nothing
/// pins the profile, so `debug_assertions` too. Features are in [`Names`], as the build of each package has its own.
const CHILD: Builds = Builds {
    values: &[("target_os", OS), ("target_arch", ARCH)],
    flags: &[("unix", cfg!(unix)), ("windows", cfg!(windows))],
};

struct Builds {
    values: &'static [(&'static str, &'static str)],
    flags: &'static [(&'static str, bool)],
}

/// Whether some build can have code under `cfg(..)` with this in it. One that is not read is one that can hold.
pub fn can_have(condition: &str, names: &Names) -> bool {
    syn::parse_str(condition).map_or(true, |meta| holds(&meta, names) != Some(false))
}

/// `None` if it is not the same in all builds, or not known.
pub fn holds(meta: &syn::Meta, names: &Names) -> Option<bool> {
    let inner = |list: &syn::MetaList| {
        let parser = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
        let all = list.parse_args_with(parser).ok()?;
        Some(
            all.iter()
                .map(|meta| holds(meta, names))
                .collect::<Vec<_>>(),
        )
    };
    match meta {
        syn::Meta::List(list) if list.path.is_ident("not") => match inner(list)?[..] {
            [one] => one.map(|one| !one),
            _ => None,
        },
        syn::Meta::List(list) if list.path.is_ident("all") => {
            let all = inner(list)?;
            match all.contains(&Some(false)) {
                true => Some(false),
                false => all.iter().all(|one| *one == Some(true)).then_some(true),
            }
        }
        syn::Meta::List(list) if list.path.is_ident("any") => {
            let all = inner(list)?;
            match all.contains(&Some(true)) {
                true => Some(true),
                false => all.iter().all(|one| *one == Some(false)).then_some(false),
            }
        }
        syn::Meta::List(_) => None,
        syn::Meta::NameValue(value) => {
            let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(text),
                ..
            }) = &value.value
            else {
                return None;
            };
            let text = text.value();
            if value.path.is_ident("feature") {
                return (!names.features.contains(&text)).then_some(false);
            }
            let mut values = CHILD.values.iter();
            let known = values.find(|(name, _)| value.path.is_ident(name))?;
            Some(known.1 == text)
        }
        syn::Meta::Path(path) => {
            let mut flags = CHILD.flags.iter();
            Some(flags.find(|(name, _)| path.is_ident(name))?.1)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// `Names` has the features of all packages together, so one that is on in some package can be off in the one with the
    /// condition, and the other way round. Nothing pins the profile.
    #[test]
    fn only_what_no_build_can_have_is_off_for_sure() {
        let names = Names {
            features: HashSet::from(["loud".to_string()]),
            ..Names::default()
        };
        let other_os = format!("not(target_os = \"{OS}\")");
        for condition in [
            "feature = \"nobody\"",
            "all(feature = \"loud\", feature = \"nobody\")",
            "any(windows, feature = \"nobody\")",
            "not(any(unix, debug_assertions))",
            &other_os,
        ] {
            assert!(!can_have(condition, &names), "{condition}");
        }
        for condition in [
            "feature = \"loud\"",
            "not(feature = \"loud\")",
            "not(feature = \"nobody\")",
            "any(feature = \"loud\", feature = \"nobody\")",
            "debug_assertions",
            "not(debug_assertions)",
            "all(unix, not(debug_assertions))",
            "panic = \"abort\"",
            "true",
        ] {
            assert!(can_have(condition, &names), "{condition}");
        }
    }
}
