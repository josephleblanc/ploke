//! The `cfg` names of one package of the standard library, as it was built for a target.
//!
//! What rustc and the package declare can be asked for. A declared name that is not set is false. Any other name is an
//! error: read as false, it could take an impl away without a sign.

use std::collections::{BTreeSet, HashMap};

use proc_macro2::TokenStream;
use syn::Token;
use syn::parse::{ParseStream, Parser as _};

use super::{StdError, md5::md5};

/// `debug_assertions` and the checks are set for the program that is built. The standard library that comes with the
/// toolchain was built without them.
const OF_PROGRAM: [&str; 4] = [
    "contract_checks",
    "debug_assertions",
    "overflow_checks",
    "ub_checks",
];

/// What the build script of `std` decides, as in its text for Rust 1.101. `true` if it is always set. The others are for
/// systems that are asked for by a variable, or that `std` does not support.
const OF_SCRIPT: [(&str, bool); 5] = [
    ("backtrace_in_libstd", true),
    ("netbsd10", false),
    ("no_global_oom_handling", false),
    ("restricted_std", false),
    ("vxworks_lt_25_09", false),
];

/// The systems for which [`OF_SCRIPT`] was read.
const SYSTEMS: [&str; 3] = ["linux", "macos", "windows"];

/// The build script of `libc` 0.2.191, as the MD5 of its text. What it does was read once. Another one can decide in
/// another way, so it is an error until it has been read too.
const LIBC_SCRIPT: [u8; 16] = LIBC_SUM.to_be_bytes();
const LIBC_SUM: u128 = 0x2ddd_fb77_fe5e_2c9f_8666_fd50_a54c_2db9;

/// What the script of `libc` declares beside its own names.
const OF_LIBC: [&str; 3] = [
    "cfg(target_os, values(\"switch\", \"aix\", \"ohos\", \"hurd\", \"rtems\", \"visionos\", \"nuttx\", \"cygwin\", \
     \"qurt\", \"qnx\", \"helenos\"))",
    "cfg(target_env, values(\"illumos\", \"wasi\", \"aix\", \"ohos\", \"nto71_iosock\"))",
    "cfg(target_arch, values(\"loongarch64\", \"mips32r6\", \"mips64r6\", \"csky\"))",
];

/// Values that the source asks for and rustc 1.101 has for none of its targets, so they never hold. `libnx`: in
/// `backtrace`.
const OF_NO_TARGET: [(&str, &str); 1] = [("target_env", "libnx")];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Values {
    Any,
    /// `None`: the name alone.
    These(BTreeSet<Option<String>>),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CfgNames {
    set: BTreeSet<(String, Option<String>)>,
    declared: HashMap<String, Values>,
}

impl CfgNames {
    /// `set`: what `rustc --print cfg` prints. `declared`: what `rustc --print check-cfg` prints.
    pub(super) fn of_compiler(set: &str, declared: &str) -> Result<Self, StdError> {
        let mut names = Self::default();
        for line in declared.lines() {
            names.declare(line)?;
        }
        for line in set.lines() {
            let (name, value) = match line.split_once('=') {
                Some((name, value)) => (name, Some(value.trim_matches('"').to_string())),
                None => (line, None),
            };
            if !OF_PROGRAM.contains(&name) {
                names.set.insert((name.to_string(), value));
            }
        }
        Ok(names)
    }

    /// Adds what a package declares in `[lints.rust.unexpected_cfgs]`: `cfg(name, values(..))`.
    pub(super) fn declare(&mut self, line: &str) -> Result<(), StdError> {
        let wrong = |error: syn::Error| StdError::Declaration {
            line: line.to_string(),
            error: error.to_string(),
        };
        let (names, values) = declaration.parse_str(line).map_err(wrong)?;
        for name in names {
            let known = self.declared.entry(name);
            let known = known.or_insert_with(|| Values::These(BTreeSet::new()));
            match (known, &values) {
                (Values::These(known), Values::These(values)) => {
                    known.extend(values.iter().cloned())
                }
                (known, _) => *known = Values::Any,
            }
        }
        Ok(())
    }

    /// Adds what the build script of a package declares, if this is known. `script`: its text.
    pub(super) fn declare_by_script(&mut self, script: &str) -> Result<(), StdError> {
        const DECLARES: &str = "rustc-check-cfg=cfg(";
        for part in script.split(DECLARES).skip(1) {
            let name = part.split([')', ',']).next().unwrap_or_default();
            let known = OF_SCRIPT.iter().find(|(known, _)| *known == name);
            let mut systems = SYSTEMS.iter();
            let is_known_system = systems.any(|system| self.is_set("target_os", Some(system)));
            let (Some((_, is_set)), true) = (known, is_known_system) else {
                return Err(StdError::BuildScript(name.to_string()));
            };
            self.declare(&format!("cfg({name})"))?;
            if *is_set {
                self.set.insert((name.to_string(), None));
            }
        }
        Ok(())
    }

    /// The same for `libc`, whose script makes the lines from an `enum`.
    pub(super) fn declare_by_libc(&mut self, script: &str) -> Result<(), StdError> {
        let has = |name: &str, values: &[&str]| {
            let mut values = values.iter();
            values.any(|value| self.is_set(name, Some(value)))
        };
        // With 32 bits, and with other C libraries, more names can be set.
        let is_read = md5(script.as_bytes()) == LIBC_SCRIPT
            && has("target_pointer_width", &["64"])
            && has("target_os", &SYSTEMS)
            && has("target_env", &["", "gnu", "msvc"]);
        if !is_read {
            return Err(StdError::BuildScript("libc".to_string()));
        }
        let is_linux = has("target_os", &["linux"]);
        let names = script.lines().filter_map(|line| {
            let line = line.trim().strip_prefix("Cfg::")?;
            line.split_once(" => \"")?.1.strip_suffix("\",")
        });
        for name in names {
            self.declare(&format!("cfg({name})"))?;
        }
        for line in OF_LIBC {
            self.declare(line)?;
        }
        if is_linux {
            self.set.insert(("linux_time_bits64".to_string(), None));
        }
        Ok(())
    }

    pub(super) fn declare_features<'a>(&mut self, names: impl Iterator<Item = &'a String>) {
        let known = self.declared.entry("feature".to_string());
        if let Values::These(known) = known.or_insert_with(|| Values::These(BTreeSet::new())) {
            known.extend(names.map(|name| Some(name.clone())));
        }
    }

    fn is_set(&self, name: &str, value: Option<&str>) -> bool {
        self.set
            .contains(&(name.to_string(), value.map(str::to_string)))
    }

    /// Whether `condition` holds, or the first name in it that nobody declares.
    pub(crate) fn holds(
        &self,
        condition: &str,
        has_feature: &dyn Fn(&str) -> bool,
    ) -> Result<bool, String> {
        let parse = |input: ParseStream| self.eval(input, has_feature);
        parse
            .parse_str(condition)
            .map_err(|error| error.to_string())
    }

    fn eval(&self, input: ParseStream, has_feature: &dyn Fn(&str) -> bool) -> syn::Result<bool> {
        if let Some(value) = input.parse::<Option<syn::LitBool>>()? {
            return Ok(value.value);
        }
        let name: syn::Ident = input.parse()?;
        if input.peek(syn::token::Paren) {
            let content;
            syn::parenthesized!(content in input);
            let mut parts = Vec::new();
            while !content.is_empty() {
                parts.push(self.eval(&content, has_feature)?);
                if !content.is_empty() {
                    content.parse::<Token![,]>()?;
                }
            }
            return match (name.to_string().as_str(), &parts[..]) {
                ("all", parts) => Ok(parts.iter().all(|holds| *holds)),
                ("any", parts) => Ok(parts.iter().any(|holds| *holds)),
                ("not", [holds]) => Ok(!holds),
                _ => Err(syn::Error::new(
                    name.span(),
                    format!("no condition: `{name}(..)`"),
                )),
            };
        }
        let value = match input.parse::<Option<Token![=]>>()? {
            Some(_) => Some(input.parse::<syn::LitStr>()?.value()),
            None => None,
        };
        let shown = match &value {
            Some(value) => format!("{name} = \"{value}\""),
            None => name.to_string(),
        };
        let name = name.to_string();
        // A test build is another crate. rustc does not declare the name.
        if name == "test" && value.is_none() {
            return Ok(false);
        }
        let is_declared = match self.declared.get(&name) {
            Some(Values::Any) => true,
            Some(Values::These(values)) => {
                let asked = (name.as_str(), value.as_deref().unwrap_or_default());
                values.contains(&value) || OF_NO_TARGET.contains(&asked)
            }
            None => false,
        };
        if !is_declared {
            let error = format!("neither rustc nor the package declares `{shown}`");
            return Err(input.error(error));
        }
        Ok(match (name.as_str(), &value) {
            ("feature", Some(value)) => has_feature(value),
            _ => self.set.contains(&(name, value)),
        })
    }
}

/// `cfg(a, b, values("x", none()))`
fn declaration(input: ParseStream) -> syn::Result<(Vec<String>, Values)> {
    let content;
    let word: syn::Ident = input.parse()?;
    if word != "cfg" {
        return Err(syn::Error::new(word.span(), "expected `cfg(..)`"));
    }
    syn::parenthesized!(content in input);
    let mut names = Vec::new();
    let mut values = Values::These([None].into());
    while !content.is_empty() {
        let name: syn::Ident = content.parse()?;
        if name == "values" && content.peek(syn::token::Paren) {
            let list;
            syn::parenthesized!(list in content);
            values = values_in(&list)?;
        } else {
            names.push(name.to_string());
        }
        if !content.is_empty() {
            content.parse::<Token![,]>()?;
        }
    }
    Ok((names, values))
}

fn values_in(list: ParseStream) -> syn::Result<Values> {
    let mut values = BTreeSet::new();
    while !list.is_empty() {
        if list.peek(syn::LitStr) {
            values.insert(Some(list.parse::<syn::LitStr>()?.value()));
        } else {
            let word: syn::Ident = list.parse()?;
            let inside;
            syn::parenthesized!(inside in list);
            inside.parse::<syn::parse::Nothing>()?;
            match word.to_string().as_str() {
                "any" => {
                    list.parse::<TokenStream>()?;
                    return Ok(Values::Any);
                }
                "none" => values.insert(None),
                _ => return Err(syn::Error::new(word.span(), "expected `any()` or `none()`")),
            };
        }
        if !list.is_empty() {
            list.parse::<Token![,]>()?;
        }
    }
    Ok(Values::These(values))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: &str = "debug_assertions\nub_checks\nunix\ntarget_os=\"linux\"\ntarget_has_atomic\ntarget_has_atomic=\"8\"\ntarget_thread_local\n";
    const DECLARED: &str = "cfg(debug_assertions, values(none()))\ncfg(ub_checks, values(none()))\ncfg(unix, values(none()))\ncfg(windows, values(none()))\n\
        cfg(target_os, values(\"linux\", \"xous\"))\ncfg(target_env, values(\"gnu\"))\ncfg(target_has_atomic, values(none(), \"8\", \"128\"))\ncfg(target_thread_local, values(none()))\n";

    fn names() -> CfgNames {
        CfgNames::of_compiler(SET, DECLARED).expect("reads")
    }

    #[test]
    fn what_is_declared_and_not_set_is_false() {
        let mut names = names();
        names.declare("cfg(no_rc)").expect("reads");
        names.declare("cfg(feature, values(any()))").expect("reads");
        for (condition, expected) in [
            ("unix", true),
            ("windows", false),
            ("true", true),
            ("target_has_atomic", true),
            ("target_has_atomic = \"8\"", true),
            ("target_has_atomic = \"128\"", false),
            ("all(unix, not(windows), target_thread_local)", true),
            ("any(windows, no_rc)", false),
            ("any()", false),
            ("all()", true),
            ("test", false),
            ("target_env = \"libnx\"", false),
            // The program has them, the library that comes with the toolchain has not.
            ("debug_assertions", false),
            ("ub_checks", false),
            ("feature = \"on\"", true),
            ("feature = \"off\"", false),
        ] {
            let holds = names.holds(condition, &|name| name == "on");
            assert_eq!(holds, Ok(expected), "{condition}");
        }
    }

    #[test]
    fn a_name_that_nobody_declares_is_an_error() {
        let mut names = names();
        names.declare_features(["std".to_string()].iter());
        for condition in [
            "frozen",
            "any(unix, frozen)",
            "not(frozen)",
            "target_os = \"new\"",
            "target_env = \"new\"",
            "unix = \"a\"",
            "target_os",
            "feature = \"other\"",
        ] {
            let error = names.holds(condition, &|_| false).unwrap_err();
            assert!(error.contains("declares `"), "{condition}: {error}");
        }
        for condition in ["maybe(unix)", "not(unix, windows)", "unix windows", ""] {
            assert!(names.holds(condition, &|_| false).is_err(), "{condition}");
        }
    }

    #[test]
    fn a_build_script_can_only_declare_what_is_known() {
        let mut known = names();
        let script = "println!(\"cargo:rustc-check-cfg=cfg(netbsd10)\"); println!(\"cargo::rustc-check-cfg=cfg(backtrace_in_libstd)\");";
        known.declare_by_script(script).expect("known");
        assert_eq!(known.holds("backtrace_in_libstd", &|_| false), Ok(true));
        assert_eq!(known.holds("netbsd10", &|_| false), Ok(false));
        let other = "println!(\"cargo:rustc-check-cfg=cfg(netbsd11)\");";
        let error = names().declare_by_script(other).unwrap_err();
        assert!(matches!(error, StdError::BuildScript(name) if name == "netbsd11"));
        let mut elsewhere = CfgNames::of_compiler("target_os=\"xous\"\n", DECLARED).expect("reads");
        assert!(elsewhere.declare_by_script(script).is_err());
        // Nobody has read this one.
        assert!(names().declare_by_libc("fn main() {}").is_err());
    }
}
