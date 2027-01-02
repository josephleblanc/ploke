//! Decides which items exist in the configuration being ingested.
//!
//! The configuration is one platform, the package's default features and the dev profile, which is
//! what `cargo build` uses. Items under `cfg(test)` are always kept as well (ADR-021).
//!
//! A build script can set further conditions. ploke does not run it, but reads what it printed when Cargo last
//! ran it, see [`BuildScript`]. If that is not there, those conditions count as unset, and
//! [`ActiveCfg::undecided`] names them. What they decide is a doubt: [`ActiveCfg::is_by_script`].

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use cargo_toml::Product;
use cfg_expr::targets::{TargetInfo, get_builtin_target_by_triple};
use cfg_expr::{Expression, Predicate, TargetPredicate};
use proc_macro2::{Group, Ident, LexError, TokenStream, TokenTree};
use serde::{Serialize, Serializer};

use crate::discovery::build_script::Given;
use crate::discovery::{
    BuildScript, Dependencies, DependencyMap as _, Features, ScriptDoubt, Setting, TargetKind,
    TargetSpec,
};
use crate::parser::BuildFeatures;
use crate::parser::expand::Builds;
use crate::parser::std_source::StdCfg;

use super::rustversion::Versions;

const BARE_ATOMIC: &str = "target_has_atomic";
const DEFAULT_TRIPLE: &str = "x86_64-unknown-linux-gnu";

/// Names that rustc, Cargo or their tools own, so a build script seldom sets them. But it can: Cargo passes each
/// `cargo::rustc-cfg` on to rustc (`build_base_args` in cargo/src/cargo/core/compiler/mod.rs), and rustc only refuses names
/// of its own (`explicit_builtin_cfgs_in_flags`), of which none is here.
const TOOL_FLAGS: &[&str] = &["clippy", "doc", "docsrs", "doctest", "miri", "rustfmt"];

/// Names that rustc sets by other flags or by itself and that only an unstable feature lets code ask for (`GATED_CFGS` in
/// rustc_feature/src/builtin_attrs.rs), as far as [`Predicate`] has no kind of its own for them.
const GATED_FLAGS: &[&str] = &[
    "contract_checks",
    "fmt_debug",
    "overflow_checks",
    "relocation_model",
    "sanitize",
    "sanitizer_cfi_generalize_pointers",
    "sanitizer_cfi_normalize_integers",
    "target_has_atomic_load_store",
    "target_has_reliable_f128",
    "target_has_reliable_f128_math",
    "target_has_reliable_f16",
    "target_has_reliable_f16_math",
    "target_has_reliable_f16b",
    "target_has_threads",
    "target_object_format",
    "target_thread_local",
    "ub_checks",
    "version",
];

#[derive(Debug, Clone, thiserror::Error)]
#[error("unknown target triple `{0}`")]
pub struct UnknownTriple(String);

/// Parses the text inside `#[cfg(...)]`.
pub(super) fn parse_condition(condition: &str) -> Result<Expression, String> {
    let condition = if condition.contains(BARE_ATOMIC) {
        let tokens: TokenStream = condition.parse().map_err(|e: LexError| e.to_string())?;
        Cow::Owned(unset_bare_atomic(tokens).to_string())
    } else {
        Cow::Borrowed(condition)
    };
    Expression::parse(&condition).map_err(|error| error.reason.to_string())
}

/// Replaces `target_has_atomic` without a value by `false`: stable rustc never sets it, and
/// `cfg_expr` rejects it.
fn unset_bare_atomic(tokens: TokenStream) -> TokenStream {
    let mut tokens = tokens.into_iter().peekable();
    let mut replaced = Vec::new();
    while let Some(token) = tokens.next() {
        let has_value = matches!(tokens.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '=');
        replaced.push(match token {
            TokenTree::Group(group) => {
                Group::new(group.delimiter(), unset_bare_atomic(group.stream())).into()
            }
            TokenTree::Ident(name) if name == BARE_ATOMIC && !has_value => {
                Ident::new("false", name.span()).into()
            }
            other => other,
        });
    }
    replaced.into_iter().collect()
}

/// The configuration that items are checked against.
#[derive(Debug, Clone, Serialize)]
pub struct ActiveCfg {
    /// Those of a normal build.
    features: HashSet<String>,
    /// Those of a test build. Others can ask for more there.
    #[serde(skip)]
    test_features: HashSet<String>,
    #[serde(serialize_with = "write_triple")]
    target: &'static TargetInfo,
    debug_assertions: bool,
    /// Whether a test build counts too. Nobody who depends on a package sees its tests.
    #[serde(skip)]
    has_tests: bool,
    script: ScriptSettings,
    /// Of a package of the standard library. It decides everything but features then.
    #[serde(skip)]
    std: Option<StdCfg>,
    /// `None` if the package does not use `rustversion`.
    #[serde(skip)]
    versions: Option<Versions>,
    /// Whether the normal build makes a library of macros. `None` if one of its other targets has a normal build too, which is
    /// not one of macros: a file does not say here to which target it belongs.
    #[serde(skip)]
    makes_macros: Option<bool>,
    /// What `--cfg` gives rustc for the package, as far as it is known.
    #[serde(skip)]
    given: Arc<[Expression]>,
    /// Whether that is all. Not if nobody has looked.
    #[serde(skip)]
    has_all_given: bool,
}

/// The conditions that the build script of the package sets.
#[derive(Debug, Clone, Serialize)]
enum ScriptSettings {
    /// These, or none if there is no script.
    Known(BTreeSet<Setting>),
    /// What it said in an earlier build. It may say something else now: about these, or `None` for anything.
    Old {
        settings: BTreeSet<Setting>,
        differing: Option<BTreeSet<Setting>>,
    },
    Unknown,
}

/// The answer for what only the build script could set, if nobody knows what it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unknown {
    /// That of an earlier build, or else unset.
    Assumed,
    /// As [`Self::Assumed`] where there is an earlier build, and for a feature or a name of a tool, which a script seldom sets.
    /// Otherwise none.
    Named,
    /// None.
    Open,
}

impl ScriptSettings {
    fn new(script: &BuildScript) -> Self {
        let run = match script {
            BuildScript::Ran(run) => run,
            BuildScript::Gap(_) => return Self::Unknown,
        };
        let settings = run.settings.clone();
        match &run.doubt {
            None => Self::Known(settings),
            Some(ScriptDoubt::Disagrees) => Self::Old {
                settings,
                differing: Some(run.differing.clone()),
            },
            Some(
                ScriptDoubt::ScriptChanged(_)
                | ScriptDoubt::InputChanged(_)
                | ScriptDoubt::EnvChanged(_)
                | ScriptDoubt::ManifestChanged(_)
                | ScriptDoubt::DependencyChanged(_)
                | ScriptDoubt::Unread(_)
                | ScriptDoubt::BuiltWith(_),
            ) => Self::Old {
                settings,
                differing: None,
            },
        }
    }

    /// `is_rare`: see [`Unknown::Named`].
    fn has(
        &self,
        name: &str,
        value: Option<&str>,
        is_rare: bool,
        unknown: Unknown,
    ) -> Option<bool> {
        let is_it = |set: &Setting| set.name == name && set.value.as_deref() == value;
        match self {
            Self::Known(settings) => Some(settings.iter().any(is_it)),
            Self::Old {
                settings,
                differing,
            } => {
                let is_open = match differing {
                    Some(some) => some.iter().any(is_it),
                    None => true,
                };
                let is_open = is_open && unknown == Unknown::Open;
                (!is_open).then(|| settings.iter().any(is_it))
            }
            Self::Unknown => match unknown {
                Unknown::Assumed => Some(false),
                Unknown::Named => is_rare.then_some(false),
                Unknown::Open => None,
            },
        }
    }
}

fn write_triple<S: Serializer>(target: &TargetInfo, out: S) -> Result<S::Ok, S::Error> {
    target.triple.as_str().serialize(out)
}

impl ActiveCfg {
    /// All of it, the same for equal ones.
    pub(crate) fn key_text(&self) -> String {
        let Self {
            features,
            test_features,
            target,
            debug_assertions,
            has_tests,
            script,
            std,
            versions,
            makes_macros,
            given,
            has_all_given,
        } = self;
        let [features, test_features] =
            [features, test_features].map(|all| all.iter().collect::<BTreeSet<_>>());
        let target = target.triple.as_str();
        let is_std = std.is_some();
        format!(
            "{features:?}\n{test_features:?}\n{target} {debug_assertions} {has_tests} {is_std} {makes_macros:?}\n\
             {script:?}\n{versions:?}\n{given:?} {has_all_given}"
        )
    }

    pub(crate) fn write_shared<S: Serializer>(cfg: &Arc<Self>, out: S) -> Result<S::Ok, S::Error> {
        cfg.as_ref().serialize(out)
    }

    pub(crate) fn has_tests(&self) -> bool {
        self.has_tests
    }

    /// Whether the feature is on, in a normal or in a test build.
    pub fn has_feature(&self, name: &str, test: bool) -> bool {
        let features = match test {
            true => &self.test_features,
            false => &self.features,
        };
        features.contains(name)
    }

    /// The default features of a package, on the platform named by `$TARGET` or x86-64 Linux.
    pub(crate) fn of_package(
        features: &Features,
        dependencies: &Dependencies,
    ) -> Result<Self, UnknownTriple> {
        let triple = std::env::var("TARGET").unwrap_or_else(|_| DEFAULT_TRIPLE.to_string());
        let features = enabled_features(features, dependencies, &AskedFeatures::default());
        Ok(Self {
            test_features: features.clone(),
            features,
            target: target_info(&triple)?,
            debug_assertions: true,
            has_tests: true,
            script: ScriptSettings::Known(BTreeSet::new()),
            std: None,
            versions: None,
            makes_macros: Some(false),
            given: Arc::default(),
            has_all_given: false,
        })
    }

    /// As a package of the standard library that comes with the toolchain.
    pub(in crate::parser) fn with_std(self, std: StdCfg) -> Self {
        Self {
            std: Some(std),
            ..self
        }
    }

    /// `Some` in a package of the standard library.
    pub(in crate::parser) fn std(&self) -> Option<&StdCfg> {
        self.std.as_ref()
    }

    /// Whether it is that of a package that another one depends on.
    pub(super) fn is_dependency(&self) -> bool {
        !self.has_tests
    }

    pub(crate) fn is_std(&self) -> bool {
        self.std.is_some()
    }

    /// Whether a table `[target.<key>.dependencies]` counts on that platform. `key` is a triple or `cfg(..)`. As in
    /// Cargo, features and build scripts do not matter here.
    pub(crate) fn has_table(key: &str) -> Result<bool, String> {
        let platform = Self::of_package(&Features::default(), &Dependencies::default());
        let platform = platform.map_err(|error| error.to_string())?;
        let Some(condition) = key
            .strip_prefix("cfg(")
            .and_then(|key| key.strip_suffix(')'))
        else {
            return Ok(key == platform.triple());
        };
        let condition = parse_condition(condition)?;
        Ok(platform.eval(&condition, false, Unknown::Assumed) == Some(true))
    }

    /// Those of a package that another one depends on, on the same platform.
    pub(crate) fn of_dependency(
        features: &Features,
        dependencies: &Dependencies,
        asked: &AskedFeatures,
    ) -> Result<Self, UnknownTriple> {
        let own = Self::of_package(features, dependencies)?;
        let features = enabled_features(features, dependencies, asked);
        Ok(Self {
            test_features: features.clone(),
            features,
            has_tests: false,
            ..own
        })
    }

    /// With its tests, as a member of the workspace has them.
    pub(crate) fn with_tests(self) -> Self {
        Self {
            has_tests: true,
            ..self
        }
    }

    /// With what `--cfg` gives rustc for the package. One that cannot be read can be any name.
    pub(crate) fn with_given(self, given: &Given) -> Self {
        let read: Vec<_> = given
            .cfgs
            .iter()
            .flat_map(|one| parse_condition(one))
            .collect();
        Self {
            has_all_given: given.is_all && read.len() == given.cfgs.len(),
            given: read.into(),
            ..self
        }
    }

    /// With the features that the build around the package turns on.
    pub(crate) fn in_build(self, features: BuildFeatures) -> Self {
        Self {
            features: features.normal.into_iter().collect(),
            test_features: features.tests.into_iter().collect(),
            ..self
        }
    }

    /// With these on too, if they are features, and all that they lead to.
    pub(crate) fn with_features(
        mut self,
        table: &Features,
        dependencies: &Dependencies,
        mut names: BTreeSet<String>,
    ) -> Self {
        let known: BTreeSet<_> = all_features(table, dependencies).collect();
        names.retain(|name| known.contains(name));
        let asked = AskedFeatures::These {
            names,
            default: false,
        };
        let more = enabled_features(table, dependencies, &asked);
        self.test_features.extend(more.iter().cloned());
        self.features.extend(more);
        self
    }

    /// `targets` are all that are read of the package. rustc sets `proc_macro` for a library of macros, but Cargo asks for
    /// another kind in its unit tests.
    pub(crate) fn with_targets(self, library: Option<&Product>, targets: &[TargetSpec]) -> Self {
        let is_macro = library.is_some_and(|library| {
            library.proc_macro || library.crate_type.iter().any(|kind| kind == "proc-macro")
        });
        let is_library = |target: &TargetSpec| target.kind == TargetKind::Lib;
        let only_tests = |target: &TargetSpec| target.kind == TargetKind::Test;
        let makes_macros = match is_macro {
            false => Some(false),
            true => targets
                .iter()
                .all(|target| is_library(target) || only_tests(target))
                .then_some(true),
        };
        Self {
            makes_macros,
            ..self
        }
    }

    /// With what the build script of the package sets.
    pub(crate) fn with_script(mut self, script: &BuildScript) -> Self {
        self.script = ScriptSettings::new(script);
        self
    }

    pub(crate) fn with_versions(self, versions: Versions) -> Self {
        let versions = Some(versions);
        Self { versions, ..self }
    }

    pub(crate) fn versions(&self) -> Option<&Versions> {
        self.versions.as_ref()
    }

    /// With what a stored unit does not say, from `other`, which is of the same package: the conditions that the build script
    /// sets, and whether the library is one of macros.
    pub fn with_script_of(mut self, other: &Self) -> Self {
        self.script = other.script.clone();
        self.makes_macros = other.makes_macros;
        self
    }

    pub(crate) fn features(&self) -> BTreeSet<&str> {
        self.features.iter().map(String::as_str).collect()
    }

    pub(crate) fn triple(&self) -> &str {
        self.target.triple.as_str()
    }

    /// The features that this package turns on in one that it depends on, by the entries `name/feature` of its
    /// own features.
    pub(crate) fn passed_on<'a>(
        &self,
        table: &'a Features,
        dependency: &str,
    ) -> impl Iterator<Item = &'a str> {
        let enabled = table
            .iter()
            .filter(|(name, _)| self.has_feature(name, false) || self.has_feature(name, true));
        let entries = enabled.flat_map(|(_, entries)| entries);
        entries.filter_map(move |entry| {
            let (name, feature) = entry.split_once('/')?;
            (name.trim_end_matches('?') == dependency).then_some(feature)
        })
    }

    /// The features, platform and profile of a stored compilation unit. What a build script sets is not in the
    /// key, see [`Self::with_script_of`].
    pub fn from_compilation_unit_key(
        key: &crate::compilation_unit::CompilationUnitKey,
    ) -> Result<Self, UnknownTriple> {
        let features: HashSet<_> = key.normalized_features().into_iter().collect();
        Ok(Self {
            test_features: features.clone(),
            features,
            target: target_info(&key.target_triple)?,
            debug_assertions: key.profile != "release",
            has_tests: true,
            script: ScriptSettings::Known(BTreeSet::new()),
            std: None,
            versions: None,
            makes_macros: Some(false),
            given: Arc::default(),
            has_all_given: false,
        })
    }

    /// Whether an item with these `cfg` conditions exists, either in a normal or in a test build. For a dependency,
    /// only a normal one counts.
    ///
    /// # Panics
    /// If a condition is malformed. `supported_syntax` rejects those before items are visited.
    pub fn includes<S: AsRef<str>>(&self, conditions: &[S]) -> bool {
        self.includes_when(conditions, false)
            || (self.has_tests && self.includes_when(conditions, true))
    }

    /// Whether an item with these `cfg` conditions exists in a normal build.
    ///
    /// # Panics
    /// If a condition is malformed. `supported_syntax` rejects those before items are visited.
    pub fn includes_without_tests<S: AsRef<str>>(&self, conditions: &[S]) -> bool {
        self.includes_when(conditions, false)
    }

    /// Whether no build has an item with these `cfg` conditions, whatever the build script, the profile and the flags for
    /// rustc say: only the platform and the features are sure. Other names are where it is known what the script said and what
    /// `--cfg` gives ([`Self::with_given`]). With `for_others`, the builds are those for others that use
    /// the package. They never get its tests, but their own tests can ask for more features. Of a condition that cannot be read
    /// nobody can say it.
    ///
    /// # Panics
    /// As [`Self::includes`], in a package of the standard library.
    pub(crate) fn is_never<S: AsRef<str>>(&self, conditions: &[S], for_others: bool) -> bool {
        if self.std.is_some() {
            return !self.includes_without_tests(conditions);
        }
        let is_false = |text: &S, in_tests: bool| {
            let Ok(condition) = parse_condition(text.as_ref()) else {
                return false;
            };
            let holds = condition.eval(|predicate| match predicate {
                _ if self.is_given(predicate) => Some(true),
                Predicate::Test if for_others => Some(false),
                // Others get the library, also for their tests.
                Predicate::ProcMacro if for_others => self.holds(predicate, false, Unknown::Open),
                other if self.is_sure(other) => self.holds(other, in_tests, Unknown::Open),
                _ => None,
            });
            holds == Some(false)
        };
        let builds = [false, true].into_iter();
        let mut builds = builds.filter(|in_tests| !in_tests || for_others || self.has_tests);
        builds.all(|in_tests| conditions.iter().any(|text| is_false(text, in_tests)))
    }

    /// Whether a flag for rustc is known to set it. That can be a feature or a name of the platform too.
    fn is_given(&self, predicate: &Predicate<'_>) -> bool {
        self.given
            .iter()
            .any(|one| one.predicates().any(|one| one == *predicate))
    }

    /// Whether the answer for this name is the same with every profile and every `-C` for rustc, and with every `--cfg` that is
    /// possible.
    fn is_sure(&self, predicate: &Predicate<'_>) -> bool {
        // What is not set is sure only if it is known what else can set it.
        let is_sure = |name: &str, value| match self.script.has(name, value, false, Unknown::Open) {
            Some(true) => true,
            Some(false) => self.has_all_given && !GATED_FLAGS.contains(&name),
            None => false,
        };
        match predicate {
            Predicate::Target(TargetPredicate::Panic(_)) => false,
            Predicate::Target(_)
            | Predicate::Test
            | Predicate::Feature(_)
            | Predicate::ProcMacro => true,
            Predicate::DebugAssertions | Predicate::TargetFeature(_) => false,
            Predicate::Flag("true" | "false") => true,
            Predicate::Flag(name) => is_sure(name, None),
            Predicate::KeyValue { key, val } => is_sure(key, Some(*val)),
        }
    }

    /// Whether some other profile, flag or answer of the build script could have an item with these `cfg` conditions, which
    /// the assumed build does not have.
    pub(crate) fn is_in_doubt<S: AsRef<str>>(&self, conditions: &[S]) -> bool {
        self.is_by_script(conditions)
            || !(self.includes(conditions) || self.is_never(conditions, false))
    }

    /// The builds that have an item with these `cfg` conditions.
    ///
    /// # Panics
    /// As [`Self::includes`].
    pub(crate) fn builds<S: AsRef<str>>(&self, conditions: &[S]) -> Builds {
        Builds {
            normal: self.includes_when(conditions, false),
            test: self.has_tests && self.includes_when(conditions, true),
        }
    }

    /// Those of all things without a condition.
    pub(crate) fn all_builds(&self) -> Builds {
        self.builds::<&str>(&[])
    }

    /// The same as [`Self::builds`] for others that use the package: they never get its tests, but their own tests can ask for
    /// more features.
    ///
    /// # Panics
    /// As [`Self::includes`].
    pub(crate) fn builds_for_others<S: AsRef<str>>(&self, conditions: &[S]) -> Builds {
        if self.std.is_some() {
            return self.builds(conditions);
        }
        let holds = |text: &S, in_tests: bool| {
            let condition = parse_condition(text.as_ref()).expect("checked by `supported_syntax`");
            let holds = condition.eval(|predicate| match predicate {
                Predicate::Test => Some(false),
                Predicate::ProcMacro => self.holds(predicate, false, Unknown::Assumed),
                other => self.holds(other, in_tests, Unknown::Assumed),
            });
            holds == Some(true)
        };
        Builds {
            normal: conditions.iter().all(|text| holds(text, false)),
            test: self.has_tests && conditions.iter().all(|text| holds(text, true)),
        }
    }

    fn includes_when<S: AsRef<str>>(&self, conditions: &[S], test: bool) -> bool {
        conditions.iter().all(|text| {
            let holds = self.decide(text.as_ref(), test);
            holds.expect("checked by `supported_syntax`").0
        })
    }

    /// Reads the text inside `#[cfg(...)]`. `None` for the standard library, where every condition is decided.
    pub(super) fn read(&self, condition: &str) -> Result<Option<Expression>, String> {
        match &self.std {
            Some(_) => self.decide(condition, false).map(|_| None),
            None => parse_condition(condition).map(Some),
        }
    }

    /// Whether `condition` holds in a normal or a test build, with the names as in [`Self::undecided`].
    pub(in crate::parser) fn decide(
        &self,
        condition: &str,
        test: bool,
    ) -> Result<(bool, Vec<String>), String> {
        if let Some(std) = &self.std {
            let holds = std.holds(condition, &|feature| self.features.contains(feature))?;
            return Ok((holds, Vec::new()));
        }
        let condition = parse_condition(condition)?;
        let holds = self.eval(&condition, test, Unknown::Assumed) == Some(true);
        Ok((holds, self.undecided(&condition)))
    }

    /// Whether only the build script could decide these conditions, and nobody knows what it says. What they stand on can be
    /// there or not, also if it is in the graph. Not if they are false whatever it says.
    pub(crate) fn is_by_script<S: AsRef<str>>(&self, conditions: &[S]) -> bool {
        if self.std.is_some() || self.is_settled() {
            return false;
        }
        let read = |condition: &S| parse_condition(condition.as_ref()).ok();
        let conditions: Vec<_> = conditions.iter().filter_map(read).collect();
        [false, true].into_iter().any(|test| {
            let holds = |condition| self.eval(condition, test, Unknown::Open);
            let holds: Vec<_> = conditions.iter().map(holds).collect();
            !holds.contains(&Some(false)) && holds.contains(&None)
        })
    }

    /// Whether there can be a condition that only the build script could decide.
    pub(super) fn has_open_settings(&self) -> bool {
        match &self.script {
            ScriptSettings::Known(_) => false,
            ScriptSettings::Old { differing, .. } => {
                differing.as_ref().is_none_or(|some| !some.is_empty())
            }
            ScriptSettings::Unknown => true,
        }
    }

    /// Whether every condition has an answer. Then nothing is by the script.
    pub(crate) fn is_settled(&self) -> bool {
        matches!(self.script, ScriptSettings::Known(_)) && self.makes_macros.is_some()
    }

    /// The names in `condition` that only the build script could decide, if the result needs them. Without those of
    /// [`Unknown::Named`].
    pub(super) fn undecided(&self, condition: &Expression) -> Vec<String> {
        let decided = [false, true]
            .into_iter()
            .all(|test| self.eval(condition, test, Unknown::Named).is_some());
        if decided {
            return Vec::new();
        }
        condition
            .predicates()
            .filter(|predicate| self.holds(predicate, false, Unknown::Named).is_none())
            .map(|predicate| match predicate {
                Predicate::KeyValue { key, val } => format!("{key} = \"{val}\""),
                Predicate::Flag(name) => name.to_string(),
                Predicate::ProcMacro => "proc_macro".to_string(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn eval(&self, condition: &Expression, test: bool, unknown: Unknown) -> Option<bool> {
        condition.eval(|predicate| self.holds(predicate, test, unknown))
    }

    /// Whether one name or `key = "value"` pair is set. `unknown`: for a name that only the build script could set.
    fn holds(&self, predicate: &Predicate<'_>, test: bool, unknown: Unknown) -> Option<bool> {
        let by_script = |name: &str, value: Option<&str>, is_rare| {
            self.script.has(name, value, is_rare, unknown)
        };
        match predicate {
            Predicate::Target(target) => Some(target.matches(self.target)),
            Predicate::Test => Some(test),
            Predicate::DebugAssertions => Some(self.debug_assertions),
            Predicate::Feature(name) if self.has_feature(name, test) => Some(true),
            // A script can turn on a feature too.
            Predicate::Feature(name) => by_script("feature", Some(*name), true),
            Predicate::TargetFeature(name) => Some(self.baseline_features().contains(name)),
            Predicate::Flag("true") => Some(true),
            Predicate::Flag("false") => Some(false),
            Predicate::Flag(name) => by_script(name, None, TOOL_FLAGS.contains(name)),
            Predicate::ProcMacro => match self.makes_macros {
                Some(is_macro) => Some(is_macro && !test),
                None => (unknown == Unknown::Assumed).then_some(false),
            },
            Predicate::KeyValue { key, val } => by_script(key, Some(*val), false),
        }
    }

    /// CPU features that rustc turns on for the platform without being asked.
    fn baseline_features(&self) -> &'static [&'static str] {
        match self.target.arch.as_str() {
            "x86_64" => &["fxsr", "sse", "sse2"],
            "aarch64" => &["neon"],
            _ => &[],
        }
    }
}

fn target_info(triple: &str) -> Result<&'static TargetInfo, UnknownTriple> {
    get_builtin_target_by_triple(triple).ok_or_else(|| UnknownTriple(triple.to_string()))
}

/// The features that someone asks a package for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum AskedFeatures {
    /// These, and `default` if it is not turned off.
    These {
        names: BTreeSet<String>,
        default: bool,
    },
    All,
}

impl Default for AskedFeatures {
    /// Nothing in particular, as when the package is built by itself.
    fn default() -> Self {
        let names = BTreeSet::new();
        Self::These {
            names,
            default: true,
        }
    }
}

/// The features Cargo enables: those that are asked for and all that they lead to.
fn enabled_features(
    table: &Features,
    dependencies: &Dependencies,
    asked: &AskedFeatures,
) -> HashSet<String> {
    let mut enabled = HashSet::new();
    let mut queue: Vec<&str> = Vec::new();
    match asked {
        AskedFeatures::These { names, default } => {
            queue.extend(names.iter().map(String::as_str));
            if *default && table.contains_key("default") {
                queue.push("default");
            }
        }
        AskedFeatures::All => queue.extend(all_features(table, dependencies).map(String::as_str)),
    }
    while let Some(name) = queue.pop() {
        if !enabled.insert(name.to_string()) {
            continue;
        }
        for entry in table.get(name).into_iter().flatten() {
            match entry.split_once('/') {
                // `dep:name` and `name?/feature` do not enable a feature of this package.
                _ if entry.starts_with("dep:") => {}
                Some((dependency, _)) if dependency.ends_with('?') => {}
                // `name/feature` also enables an optional dependency, and the feature named after it.
                Some((dependency, _)) if has_implicit_feature(table, dependencies, dependency) => {
                    queue.push(dependency)
                }
                Some(_) => {}
                None => queue.push(entry),
            }
        }
    }
    enabled
}

impl ActiveCfg {
    /// Whether a normal build has the optional dependency `key`, or one for tests. As in Cargo, only a feature brings it.
    pub(crate) fn turns_on(
        &self,
        table: &Features,
        dependencies: &Dependencies,
        key: &str,
        test: bool,
    ) -> bool {
        let is_on = |name: &str| self.has_feature(name, test);
        if has_implicit_feature(table, dependencies, key) && is_on(key) {
            return true;
        }
        let enabled = table.iter().filter(|(name, _)| is_on(name));
        let mut entries = enabled.flat_map(|(_, entries)| entries);
        // `key?/feature` brings nothing.
        entries.any(|entry| match entry.split_once('/') {
            Some((name, _)) => name == key,
            None => entry.strip_prefix("dep:") == Some(key),
        })
    }
}

/// Those in the table, and the optional dependencies that are features.
pub(crate) fn all_features<'a>(
    table: &'a Features,
    dependencies: &'a Dependencies,
) -> impl Iterator<Item = &'a String> {
    let optional = dependencies.names();
    let optional = optional.filter(|name| has_implicit_feature(table, dependencies, name));
    table.keys().chain(optional)
}

/// An optional dependency is also a feature, unless the feature table refers to it with `dep:`.
fn has_implicit_feature(table: &Features, dependencies: &Dependencies, dependency: &str) -> bool {
    let optional = dependencies
        .get(dependency)
        .and_then(|spec| spec.is_optional())
        .unwrap_or(false);
    let explicit = format!("dep:{dependency}");
    optional && !table.values().flatten().any(|e| *e == explicit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::run_discovery_phase;

    /// Reads `manifest` the way ingestion does, so features come from real Cargo syntax.
    fn active(manifest: &str, build_script: bool) -> ActiveCfg {
        let package = tempfile::tempdir().unwrap();
        std::fs::create_dir(package.path().join("src")).unwrap();
        std::fs::write(package.path().join("src/lib.rs"), "").unwrap();
        if build_script {
            std::fs::write(package.path().join("build.rs"), "fn main() {}").unwrap();
        }
        let head = "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
        std::fs::write(
            package.path().join("Cargo.toml"),
            format!("{head}{manifest}"),
        )
        .unwrap();
        let found = run_discovery_phase(None, &[package.path().to_path_buf()]).unwrap();
        let context = found.crate_contexts.values().next().unwrap();
        ActiveCfg::clone(&context.cfg)
    }

    // Seen with rustc and Cargo 1.101.0: it is on for the library and off for its unit tests.
    #[test]
    fn a_library_of_macros_has_a_condition_of_its_own() {
        let builds = |manifest: &str, condition: &str| {
            let cfg = active(manifest, false);
            let builds = cfg.builds(&[condition]);
            (builds.normal, builds.test, cfg.is_by_script(&[condition]))
        };
        for library in ["proc-macro = true", "crate-type = [\"proc-macro\"]"] {
            let library = format!("[lib]\n{library}\n");
            assert_eq!(builds(&library, "proc_macro"), (true, false, false));
            assert_eq!(builds(&library, "not(proc_macro)"), (false, true, false));
            // The program is no library of macros, and the file could be one of its own.
            let program = format!("{library}[[bin]]\nname = \"run\"\npath = \"src/run.rs\"\n");
            assert!(builds(&program, "proc_macro").2);
        }
        assert_eq!(builds("", "proc_macro"), (false, false, false));
        assert_eq!(builds("", "not(proc_macro)"), (true, true, false));
    }

    /// A package whose text asks its build script gets no record while nobody knows what the script says.
    #[test]
    fn a_text_asks_the_script_by_each_form_of_a_condition() {
        use crate::parser::visitor::cfg_attr::asks_script;
        let (unknown, none) = (active("", true), active("", false));
        for (text, expected) in [
            ("#[cfg(loud)] fn a() {}", true),
            ("#[cfg_attr(loud, path = \"b.rs\")] mod a;", true),
            ("#[cfg_attr(loud, inline)] fn a() {}", false),
            ("cfg_select! { loud => { fn a() {} } _ => {} }", true),
            (
                "fn a() { core::cfg_select! { not(loud) => {} _ => { b() } } }",
                true,
            ),
            ("include!(concat!(env!(\"OUT_DIR\"), \"/a.rs\"));", true),
            ("include!(\"a.rs\");", false),
            ("macro_rules! m { () => { #[cfg(loud)] fn a() {} } }", true),
            ("#[cfg(any(windows, unix))] fn a() {}", false),
        ] {
            assert_eq!(asks_script(text, &unknown), expected, "{text}");
            let without = expected && text.starts_with("include!");
            assert_eq!(asks_script(text, &none), without, "no script: {text}");
        }
    }

    #[test]
    fn an_unknown_target_is_named_with_where_it_comes_from() {
        let Err(unknown) = target_info("no-such-target") else {
            panic!("found a target of that name");
        };
        let error = ploke_error::Error::from(crate::discovery::DiscoveryError::from(unknown));
        let shown = error.to_string();
        assert!(
            shown.contains("unknown target triple `no-such-target`") && shown.contains("`TARGET`"),
            "{shown}"
        );
    }

    /// Every expected answer is what `rustc --print cfg` gives for x86-64 Linux.
    #[test]
    fn platform_conditions_match_rustc() {
        let active = active("", false);
        for kept in [
            "unix",
            "target_family = \"unix\"",
            "target_arch = \"x86_64\"",
            "target_pointer_width = \"64\"",
            "target_endian = \"little\"",
            "target_env = \"gnu\"",
            "target_vendor = \"unknown\"",
            "target_has_atomic = \"ptr\"",
            "target_feature = \"sse2\"",
            "panic = \"unwind\"",
            "debug_assertions",
            "any(unix, windows)",
            "not(target_arch = \"wasm32\")",
            "not(never_set)",
            "not(any(target_has_atomic, windows))",
            "all()",
        ] {
            assert!(active.includes(&[kept]), "{kept}");
        }
        for dropped in [
            "windows",
            "not(unix)",
            "target_pointer_width = \"32\"",
            "target_feature = \"avx2\"",
            "all(target_os = \"linux\", target_arch = \"wasm32\")",
            "never_set",
            "docsrs",
            "target_has_atomic",
            "any()",
        ] {
            assert!(!active.includes(&[dropped]), "{dropped}");
        }
    }

    #[test]
    fn test_items_are_kept_only_where_a_test_build_has_them() {
        let active = active("", false);
        assert!(active.includes(&["test"]));
        assert!(active.includes(&["not(test)"]));
        assert!(active.includes(&["all(test, unix)"]));
        assert!(!active.includes(&["all(test, windows)"]));
        assert!(!active.includes(&["test", "not(test)"]));
        assert!(!active.includes(&["test", "windows"]));
    }

    /// `cargo rustc -- -C debug-assertions=off`, `-C panic=abort`, `-C target-cpu=native` and `--cfg own` change these.
    #[test]
    fn what_a_profile_or_a_flag_changes_is_in_doubt() {
        let active = active("[features]\nextra = []\n", false);
        for text in [
            "not(debug_assertions)",
            "panic = \"abort\"",
            "target_feature = \"avx2\"",
            "own",
            "own = \"a\"",
            "docsrs",
            "all(unix, not(debug_assertions))",
            "any(windows, own)",
        ] {
            assert!(active.is_in_doubt(&[text]), "{text}");
            assert!(!active.is_never(&[text], false), "{text}");
        }
        for text in [
            "windows",
            "feature = \"extra\"",
            "all(windows, own)",
            "all(not(debug_assertions), feature = \"extra\")",
            "false",
        ] {
            assert!(!active.is_in_doubt(&[text]), "{text}");
            assert!(active.is_never(&[text], false), "{text}");
        }
        assert!(!active.is_in_doubt(&["debug_assertions"]));
        assert!(!active.is_in_doubt(&["test"]));
        assert!(active.is_never(&["all(test, not(debug_assertions))"], true));
    }

    /// A name is off for sure only if the script and the flags are both known. A flag can turn on a feature as well.
    #[test]
    fn a_name_that_neither_the_script_nor_a_flag_sets_is_off() {
        let manifest = "[features]\nextra = []\nmore = []\n";
        let given = |cfgs: &[&str]| Given {
            cfgs: cfgs.iter().map(ToString::to_string).collect(),
            is_all: true,
        };
        let known = active(manifest, false).with_given(&given(&[
            "here",
            "kind=\"a\"",
            "feature=\"extra\"",
        ]));
        for text in [
            "here",
            "kind = \"a\"",
            "feature = \"extra\"",
            "all(unix, here)",
        ] {
            assert!(!known.is_never(&[text], false), "{text}");
            assert!(known.is_never(&[format!("not({text})")], false), "{text}");
        }
        for text in [
            "own",
            "kind = \"b\"",
            "kind",
            "feature = \"more\"",
            "docsrs",
        ] {
            assert!(known.is_never(&[text], false), "{text}");
        }
        // What rustc sets by itself, or a profile
        for text in [
            "overflow_checks",
            "sanitize = \"address\"",
            "not(debug_assertions)",
            "panic = \"abort\"",
        ] {
            assert!(!known.is_never(&[text], false), "{text}");
        }
        let unread = active(manifest, false).with_given(&given(&["a b"]));
        let no_script = active(manifest, true).with_given(&given(&[]));
        for open in [unread, no_script] {
            assert!(!open.is_never(&["own"], false));
        }
    }

    #[test]
    fn only_default_features_are_enabled() {
        let active = active(
            "[features]\ndefault = [\"std\", \"json/std\", \"dep:log\", \"rand?/std\"]\n\
             std = [\"alloc\"]\nalloc = []\nfull = [\"extra\"]\nextra = []\n\
             [dependencies]\njson = { version = \"1\", optional = true }\n\
             log = { version = \"1\", optional = true }\nrand = { version = \"1\", optional = true }\n",
            false,
        );
        for (feature, enabled) in [
            ("default", true),
            ("std", true),
            ("alloc", true),
            ("json", true),
            ("full", false),
            ("extra", false),
            ("log", false),
            ("rand", false),
        ] {
            let condition = format!("feature = \"{feature}\"");
            assert_eq!(active.includes(&[condition]), enabled, "{feature}");
        }
    }

    #[test]
    fn conditions_a_build_script_may_set_are_named() {
        let undecided =
            |active: &ActiveCfg, text| active.undecided(&parse_condition(text).unwrap());

        let with_script = active("", true);
        assert_eq!(undecided(&with_script, "has_foo"), ["has_foo"]);
        assert_eq!(undecided(&with_script, "abi = \"v2\""), ["abi = \"v2\""]);
        assert!(!with_script.includes(&["has_foo"]));
        for settled in [
            "unix",
            "docsrs",
            "any(unix, has_foo)",
            "all(windows, has_foo)",
        ] {
            assert!(undecided(&with_script, settled).is_empty(), "{settled}");
        }

        assert!(undecided(&active("", false), "has_foo").is_empty());
    }
}
