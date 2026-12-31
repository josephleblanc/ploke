//! The discovery phase of the parsing process.
//!
//! This module is responsible for finding all `.rs` files in a given crate,
//! parsing the `Cargo.toml` file, and generating a `CrateContext` for each
//! crate. The `CrateContext` contains information about the crate, such as
//! its name, version, and a list of all its source files.
//!
//! ## Workflow Overview
//! 1. [`run_discovery_phase`] orchestrates manifest parsing, namespace derivation, and file crawling.
//! 2. [`locate_workspace_manifest`] and [`resolve_workspace_version`] resolve workspace-inherited metadata.
//! 3. [`CrateContext`] and [`DiscoveryOutput`] keep the resulting data immutable for Phase 2.
//!
//! These entry points are intentionally narrow so downstream phases can depend on strongly typed
//! structs instead of re-reading `Cargo.toml` or the filesystem.

use ploke_core::{CrateId, PROJECT_NAMESPACE_UUID, file_hash::InputsHash};
use serde::Deserialize;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

use super::build_script::{BuildScript, ScriptGap, absolute};
use crate::parser::UnreadFile;
use crate::parser::expand::{Builds, Dependency};
use crate::parser::std_source::{StdVersion, Used, UsedStd};
use crate::parser::visitor::ActiveCfg;

// PROJECT_NAMESPACE_UUID is now defined in ploke_core
// The old comment block explaining it remains relevant but the constant itself is moved.
// Define a stable PROJECT_NAMESPACE UUID.
// This UUID acts as a root namespace for deriving crate-specific namespaces.
// Its purpose is to ensure that the *same crate name + version* combination
// consistently produces the same CRATE_NAMESPACE UUID across different runs
// or environments, *assuming the tool's core namespacing logic remains the same*.
// If the tool's parsing or namespacing logic changes fundamentally in a way
// that should invalidate old IDs, this constant might need to be updated,
// effectively versioning the tool's namespace generation.
// For now, it provides stability relative to the analyzed crate's identity.
// Generated via `uuidgen`: f7f4a9a0-1b1a-4b0e-9c1a-1a1a1a1a1a1a
// NOTE: Known limitations:
// * No currently designed methods to track changes in `ploke-db`. Would be a big feature to
// implement, this is fine for the foreseeable future.
//  * Explore ideas on this at leisure, in case there is easy groundwork to lay.
// * Currently uses same namespace for all crates with no project.
//  * Fine for now. Evaluate potential for pros/cons of this approach another time.

/// Manifest type used by discovery and re-exported for tools (`cargo_toml::Manifest` after completion).
pub type CargoManifest = cargo_toml::Manifest;

/// Represents the `[features]` section. Keys are feature names, values are lists of enabled features/dependencies.
#[derive(Deserialize, Debug, Clone, Default, Serialize)]
pub struct Features(HashMap<String, Vec<String>>);

impl Features {
    /// Returns a reference to the list of features/dependencies enabled by the given feature name.
    pub fn get(&self, feature_name: &str) -> Option<&Vec<String>> {
        self.0.get(feature_name)
    }

    /// Returns `true` if the map contains the specified feature name.
    pub fn contains_key(&self, feature_name: &str) -> bool {
        self.0.contains_key(feature_name)
    }

    /// Returns an iterator over the feature names and their corresponding enabled items.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Vec<String>)> {
        self.0.iter()
    }

    /// Returns an iterator over the feature names.
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    /// Returns an iterator over the lists of enabled items for each feature.
    pub fn values(&self) -> impl Iterator<Item = &Vec<String>> {
        self.0.values()
    }
}

/// Represents a dependency specification, which can be a simple version string
/// or a more detailed table.
#[derive(Deserialize, Debug, Clone, Serialize)]
#[serde(untagged)] // Allows parsing either a string or a table
pub enum DependencySpec {
    /// A simple version string, e.g. `"1.0"`.
    Version(String),
    /// A more detailed dependency specification.
    Detailed {
        /// The name of the package, if the manifest gives the dependency another one.
        package: Option<String>,
        /// The version of the dependency.
        version: Option<String>,
        /// The path to the dependency.
        path: Option<String>,
        /// The git repository of the dependency.
        git: Option<String>,
        /// The git branch of the dependency.
        branch: Option<String>,
        /// The git tag of the dependency.
        tag: Option<String>,
        /// The git revision of the dependency.
        rev: Option<String>,
        /// The features to enable for the dependency.
        features: Option<Vec<String>>,
        /// Whether the dependency is optional.
        optional: Option<bool>,
        /// Whether to use the default features of the dependency.
        #[serde(rename = "default-features")]
        default_features: Option<bool>,
    },
}

impl DependencySpec {
    /// Returns `true` if the dependency spec is [`Detailed`].
    ///
    /// [`Detailed`]: DependencySpec::Detailed
    #[must_use]
    pub fn is_detailed(&self) -> bool {
        matches!(self, Self::Detailed { .. })
    }

    /// Returns `true` if the dependency spec is [`Version`].
    ///
    /// [`Version`]: DependencySpec::Version
    #[must_use]
    pub fn is_version(&self) -> bool {
        matches!(self, Self::Version(..))
    }

    /// Returns the version string if this is a version spec.
    pub fn as_version(&self) -> Option<&String> {
        if let Self::Version(v) = self {
            Some(v)
        } else {
            None
        }
    }

    /// Tries to convert the dependency spec into a version string.
    pub fn try_into_version(self) -> Result<String, Box<Self>> {
        if let Self::Version(v) = self {
            Ok(v)
        } else {
            // Box the error variant to reduce the size of the Result's error type
            Err(Box::new(self))
        }
    }

    /// What this asks for, in either form: `"1.0"` or `{ version = "1.0" }`.
    pub(crate) fn requirement(&self) -> Option<&str> {
        self.as_version().map(String::as_str).or(self.version())
    }

    // --- Convenience Getters for Detailed variant ---

    /// Returns the name of the package, if the manifest gives it another one here.
    pub fn package(&self) -> Option<&str> {
        match self {
            DependencySpec::Detailed { package, .. } => package.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns the version string if this is a detailed spec.
    pub fn version(&self) -> Option<&str> {
        match self {
            DependencySpec::Detailed { version, .. } => version.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns the path string if this is a detailed spec.
    pub fn path(&self) -> Option<&str> {
        match self {
            DependencySpec::Detailed { path, .. } => path.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns the git URL string if this is a detailed spec.
    pub fn git(&self) -> Option<&str> {
        match self {
            DependencySpec::Detailed { git, .. } => git.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns the branch name string if this is a detailed spec.
    pub fn branch(&self) -> Option<&str> {
        match self {
            DependencySpec::Detailed { branch, .. } => branch.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns the tag string if this is a detailed spec.
    pub fn tag(&self) -> Option<&str> {
        match self {
            DependencySpec::Detailed { tag, .. } => tag.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns the revision string if this is a detailed spec.
    pub fn rev(&self) -> Option<&str> {
        match self {
            DependencySpec::Detailed { rev, .. } => rev.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns the list of features if this is a detailed spec.
    pub fn features(&self) -> Option<&[String]> {
        match self {
            DependencySpec::Detailed { features, .. } => features.as_deref(),
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns whether the dependency is optional if this is a detailed spec.
    pub fn is_optional(&self) -> Option<bool> {
        match self {
            DependencySpec::Detailed { optional, .. } => *optional,
            DependencySpec::Version(_) => None,
        }
    }

    /// Returns whether default features are enabled if this is a detailed spec.
    pub fn has_default_features(&self) -> Option<bool> {
        match self {
            DependencySpec::Detailed {
                default_features, ..
            } => *default_features,
            DependencySpec::Version(_) => None,
        }
    }
}

/// Represents the `[dependencies]` section.
#[derive(Deserialize, Debug, Clone, Default, Serialize)]
pub struct Dependencies(pub HashMap<String, DependencySpec>); // Made inner map public for direct access if needed

/// A trait for accessing dependency information.
pub trait DependencyMap {
    // Associated type for the inner map (optional, but can be useful)
    // type InnerMap = HashMap<String, DependencySpec>;

    // TODO: Turn these tests back on once the migration to typed ids is complete.
    /// Returns a reference to the inner map of dependencies.
    fn inner_map(&self) -> &HashMap<String, DependencySpec>;
    /// Returns a reference to the dependency specification for the given crate name, if it exists.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{Dependencies, DependencyMap, DependencySpec};
    /// use std::collections::HashMap;
    ///
    /// let mut map = HashMap::new();
    /// map.insert("serde".to_string(), DependencySpec::Version("1.0".to_string()));
    /// let deps = Dependencies(map);
    ///
    /// // Walk the spec to pluck a version number similar to how later pipeline stages inspect manifests.
    /// let spec = deps.get("serde").unwrap();
    /// assert_eq!(spec.as_version(), Some(&"1.0".to_string()));
    /// ```
    fn get(&self, crate_name: &str) -> Option<&DependencySpec> {
        self.inner_map().get(crate_name)
    }

    /// Returns `true` if the dependencies map contains the specified crate name.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{Dependencies, DependencyMap, DependencySpec};
    /// use std::collections::HashMap;
    ///
    /// let deps = Dependencies(HashMap::from([(
    ///     "serde".to_string(),
    ///     DependencySpec::Detailed {
    ///         package: None,
    ///         version: Some("1.0".to_string()),
    ///         path: None,
    ///         git: Some("https://github.com/serde-rs/serde".to_string()),
    ///         branch: Some("main".to_string()),
    ///         tag: None,
    ///         rev: None,
    ///         features: None,
    ///         optional: Some(false),
    ///         default_features: Some(true),
    ///     },
    /// )]));
    ///
    /// assert!(deps.contains_crate("serde"));
    /// assert!(!deps.contains_crate("tokio"));
    /// ```
    fn contains_crate(&self, crate_name: &str) -> bool {
        self.inner_map().contains_key(crate_name)
    }

    /// Returns an iterator over the dependency names (crate names).
    /// This is equivalent to iterating over the keys of the underlying map.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{Dependencies, DependencyMap, DependencySpec};
    /// use std::collections::HashMap;
    ///
    /// let deps = Dependencies(HashMap::from([
    ///     ("serde".to_string(), DependencySpec::Version("1.0".to_string())),
    ///     (
    ///         "tokio".to_string(),
    ///         DependencySpec::Detailed {
    ///             package: None,
    ///             version: Some("1.37".to_string()),
    ///             path: None,
    ///             git: None,
    ///             branch: None,
    ///             tag: None,
    ///             rev: None,
    ///             features: Some(vec!["rt".into(), "macros".into()]),
    ///             optional: None,
    ///             default_features: Some(false),
    ///         },
    ///     ),
    /// ]));
    ///
    /// let mut crate_names: Vec<_> = deps.names().map(|name| name.as_str()).collect();
    /// crate_names.sort();
    /// assert_eq!(crate_names, ["serde", "tokio"]);
    /// ```
    fn names(&self) -> impl Iterator<Item = &String> {
        self.inner_map().keys()
    }

    /// Returns an iterator over the dependency specifications.
    /// This is equivalent to iterating over the values of the underlying map.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{Dependencies, DependencyMap, DependencySpec};
    /// use std::collections::HashMap;
    ///
    /// let deps = Dependencies(HashMap::from([
    ///     (
    ///         "serde".to_string(),
    ///         DependencySpec::Detailed {
    ///             package: None,
    ///             version: Some("1.0".to_string()),
    ///             path: None,
    ///             git: Some("https://github.com/serde-rs/serde".to_string()),
    ///             branch: None,
    ///             tag: None,
    ///             rev: None,
    ///             features: Some(vec!["derive".into()]),
    ///             optional: Some(false),
    ///             default_features: Some(true),
    ///         },
    ///     ),
    ///     (
    ///         "tokio".to_string(),
    ///         DependencySpec::Detailed {
    ///             package: None,
    ///             version: Some("1.37".to_string()),
    ///             path: None,
    ///             git: None,
    ///             branch: None,
    ///             tag: None,
    ///             rev: None,
    ///             features: Some(vec!["macros".into()]),
    ///             optional: None,
    ///             default_features: Some(false),
    ///         },
    ///     ),
    /// ]));
    ///
    /// // Filter for dependencies that opt into additional features, similar to how we inspect manifests later.
    /// let crates_with_features = deps
    ///     .specs()
    ///     .filter(|spec| spec.features().map_or(false, |f| !f.is_empty()))
    ///     .count();
    /// assert_eq!(crates_with_features, 2);
    /// ```
    fn specs(&self) -> impl Iterator<Item = &DependencySpec> {
        self.inner_map().values()
    }

    /// Returns an iterator over the (crate name, dependency specification) pairs.
    /// This is equivalent to iterating over the items of the underlying map.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{Dependencies, DependencyMap, DependencySpec};
    /// use std::collections::HashMap;
    ///
    /// let deps = Dependencies(HashMap::from([
    ///     (
    ///         "serde".to_string(),
    ///         DependencySpec::Version("1.0".to_string()),
    ///     ),
    ///     (
    ///         "local-crate".to_string(),
    ///         DependencySpec::Detailed {
    ///             version: None,
    ///             package: None,
    ///             path: Some("../local-crate".to_string()),
    ///             git: None,
    ///             branch: None,
    ///             tag: None,
    ///             rev: None,
    ///             features: None,
    ///             optional: None,
    ///             default_features: None,
    ///         },
    ///     ),
    /// ]));
    ///
    /// // Partition dependencies by type (path vs registry) similar to discovery call sites.
    /// let (path_deps, registry_deps): (Vec<_>, Vec<_>) =
    ///     deps.iter().partition(|(_, spec)| spec.path().is_some());
    ///
    /// assert_eq!(path_deps[0].0.as_str(), "local-crate");
    /// assert_eq!(registry_deps[0].0.as_str(), "serde");
    /// ```
    fn iter(&self) -> impl Iterator<Item = (&String, &DependencySpec)> {
        self.inner_map().iter()
    }

    /// Returns the number of dependencies listed.
    fn len(&self) -> usize {
        self.inner_map().len()
    }

    /// Returns `true` if there are no dependencies listed.
    fn is_empty(&self) -> bool {
        self.inner_map().is_empty()
    }

    // --- Potential Future Additions (Consider if needed) ---

    // /// Returns an iterator over dependencies specified by a local path.
    /// Returns an iterator over dependencies specified by a local path.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{Dependencies, DependencyMap, DependencySpec};
    /// use std::collections::HashMap;
    ///
    /// let deps = Dependencies(HashMap::from([
    ///     (
    ///         "workspace-helper".to_string(),
    ///         DependencySpec::Detailed {
    ///             version: None,
    ///             package: None,
    ///             path: Some("../helper".to_string()),
    ///             git: None,
    ///             branch: None,
    ///             tag: None,
    ///             rev: None,
    ///             features: None,
    ///             optional: Some(true),
    ///             default_features: None,
    ///         },
    ///     ),
    ///     (
    ///         "serde".to_string(),
    ///         DependencySpec::Version("1.0".to_string()),
    ///     ),
    /// ]));
    ///
    /// let path_deps: Vec<_> = deps.path_dependencies().collect();
    /// assert_eq!(path_deps, [(&"workspace-helper".to_string(), "../helper")]);
    /// ```
    fn path_dependencies(&self) -> impl Iterator<Item = (&String, &str)> {
        self.inner_map()
            .iter()
            .filter_map(|(name, spec)| spec.path().map(|p| (name, p)))
    }

    // /// Returns an iterator over dependencies specified by a git repository.
    /// Returns an iterator over dependencies specified by a git repository.
    ///
    /// # Example
    /// ```
    /// use syn_parser::discovery::{Dependencies, DependencyMap, DependencySpec};
    /// use std::collections::HashMap;
    ///
    /// let deps = Dependencies(HashMap::from([
    ///     (
    ///         "serde".to_string(),
    ///         DependencySpec::Detailed {
    ///             package: None,
    ///             version: Some("1.0".to_string()),
    ///             path: None,
    ///             git: Some("https://github.com/serde-rs/serde".to_string()),
    ///             branch: Some("main".to_string()),
    ///             tag: None,
    ///             rev: None,
    ///             features: None,
    ///             optional: None,
    ///             default_features: Some(true),
    ///         },
    ///     ),
    ///     (
    ///         "tokio".to_string(),
    ///         DependencySpec::Version("1.37".to_string()),
    ///     ),
    /// ]));
    ///
    /// let git_deps: Vec<_> = deps.git_dependencies().collect();
    /// assert_eq!(
    ///     git_deps,
    ///     [(&"serde".to_string(), "https://github.com/serde-rs/serde")]
    /// );
    /// ```
    fn git_dependencies(&self) -> impl Iterator<Item = (&String, &str)> {
        self.inner_map()
            .iter()
            .filter_map(|(name, spec)| spec.git().map(|g| (name, g)))
    }
}

// Allow iterating directly over the Dependencies struct
impl<'a> IntoIterator for &'a Dependencies {
    type Item = (&'a String, &'a DependencySpec);
    type IntoIter = std::collections::hash_map::Iter<'a, String, DependencySpec>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

// Allow getting the inner map if direct HashMap methods are needed
impl AsRef<HashMap<String, DependencySpec>> for Dependencies {
    fn as_ref(&self) -> &HashMap<String, DependencySpec> {
        &self.0
    }
}
// Allow getting the inner map if direct HashMap methods are needed
impl AsRef<HashMap<String, DependencySpec>> for DevDependencies {
    fn as_ref(&self) -> &HashMap<String, DependencySpec> {
        &self.0
    }
}

// 2. Implement the Trait for Dependencies
impl DependencyMap for Dependencies {
    fn inner_map(&self) -> &HashMap<String, DependencySpec> {
        &self.0 // Access the inner HashMap
    }
    // Default implementations from the trait are automatically inherited
}

// 3. Implement the Trait for DevDependencies
impl DependencyMap for DevDependencies {
    fn inner_map(&self) -> &HashMap<String, DependencySpec> {
        &self.0 // Access the inner HashMap
    }
    // Default implementations from the trait are automatically inherited
}

/// Represents the `[dev-dependencies]` section.
#[derive(Deserialize, Debug, Clone, Default, Serialize)]
#[serde(rename = "dev-dependencies")] // Match the TOML key
pub struct DevDependencies(HashMap<String, DependencySpec>);

/// Cargo target kind surfaced by discovery.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize, Serialize)]
pub enum TargetKind {
    Lib,
    Bin,
    Test,
    Example,
    Bench,
}

impl TargetKind {
    /// Whether the target is part of what the package offers, not of how it is tested or shown.
    pub fn is_product(&self) -> bool {
        matches!(self, Self::Lib | Self::Bin)
    }
}

/// As in the messages of Cargo: `bin`.
impl std::fmt::Display for TargetKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Lib => "lib",
            Self::Bin => "bin",
            Self::Test => "test",
            Self::Example => "example",
            Self::Bench => "bench",
        })
    }
}

/// A discovered target root emitted for a crate.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct TargetSpec {
    pub kind: TargetKind,
    pub name: String,
    pub root: PathBuf,
    /// Of its own table in the manifest, or else of the package.
    pub edition: cargo_toml::Edition,
}

/// Optional selector to focus discovery output on one target.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct TargetSelector {
    pub kind: TargetKind,
    pub name: String,
}

/// Context information gathered for a single crate during discovery.
///
/// This struct automatically implements `Send + Sync` because all its members
/// (`String`, `Uuid`, `PathBuf`, `Vec<PathBuf>`) are `Send + Sync`.
#[derive(Debug, Clone, Serialize)]
pub struct CrateContext {
    /// The unique identifier for this crate, derived from its root path.
    /// This is a path-based UUID that identifies the crate instance.
    pub id: CrateId,
    /// The simple name of the crate (e.g., "syn_parser").
    pub name: String,
    /// The resolved version string for the crate (e.g., "0.1.0").
    pub version: String,
    /// The UUID namespace derived for this specific crate using
    /// `Uuid::new_v5(&PROJECT_NAMESPACE_UUID, ...)`.
    pub namespace: Uuid,
    /// The absolute path to the crate's root directory (containing Cargo.toml).
    pub root_path: PathBuf,
    /// List of all `.rs` files found within the crate's source directories. In a parsed graph also those that
    /// `mod` lines name elsewhere. `MacroCall::included` has the files of `include!`.
    pub files: Vec<PathBuf>,
    /// Enumerated Cargo target roots discovered for this crate.
    pub targets: Vec<TargetSpec>,
    /// Targets whose root file is also that of one in `targets`. They are not read.
    #[serde(skip)]
    pub same_root: Vec<TargetSpec>,
    /// Parsed features from Cargo.toml.
    #[allow(unused_variables, reason = "Useful later for resolving features")]
    pub features: Features,
    /// Parsed dependencies from Cargo.toml.
    #[allow(unused_variables, reason = "Useful later for resolving dependencies")]
    pub dependencies: Dependencies,
    /// Parsed dev-dependencies from Cargo.toml.
    #[allow(
        unused_variables,
        reason = "Useful later for resolving dev dependencies"
    )]
    pub dev_dependencies: DevDependencies,
    /// The names in the source for the dependencies whose library is not called like the package: `md5` for `md-5`.
    /// Discovery has those with a `path`, parsing adds the others.
    pub library_names: BTreeMap<String, String>,
    /// The keys in the tables of dependencies that count on this platform: of the normal ones, and of those for tests.
    #[serde(skip)]
    pub tables: [Counted; 2],
    /// The packages that `Cargo.lock` gives for the dependencies, and where they are. `None` before the files are parsed.
    #[serde(skip)]
    pub packages: Option<Vec<Dependency>>,
    /// Files that say which packages the build has and could not be read. Parsing finds them.
    #[serde(skip)]
    pub unread_files: Vec<UnreadFile>,
    /// Each feature with whether the build of the workspace turns it on, where known. An optional dependency that is a
    /// feature is among them only if it can be on. `None` before the files are parsed.
    #[serde(skip)]
    pub features_in_build: Option<BTreeMap<String, Option<bool>>>,
    /// The release of Rust that the workspace is for, such as `1.101.0`. `None` if there was no build and no file pins one.
    #[serde(skip)]
    pub release: Option<String>,
    /// The standard library of that build, with its target. The error says why nothing names it.
    #[serde(skip)]
    pub std_version: Result<StdVersion, UnreadFile>,
    /// What the source of that standard library says, and that of the other packages.
    #[serde(skip)]
    pub used: Used,
    /// Location of workspace, if present.
    #[serde(skip)]
    pub workspace_path: Option<PathBuf>,
    /// The edition of the package, inherited from the workspace if the manifest says so.
    pub edition: cargo_toml::Edition,
    /// The configuration that decides which items exist.
    #[serde(serialize_with = "ActiveCfg::write_shared")]
    pub cfg: Arc<ActiveCfg>,
    /// `None` if the package has none.
    pub build_script: Option<BuildScript>,
    /// Hash of the files this crate is parsed from, taken before parsing them. `None` if this did not come
    /// from discovery or a file could not be read: then nothing is known about whether they changed.
    #[serde(skip)]
    pub inputs_hash: Option<InputsHash>,
}

/// Keys in tables of a manifest. The same one can be in both lists, through two tables.
#[derive(Debug, Clone, Default)]
pub struct Counted {
    optional: BTreeSet<String>,
    needed: BTreeSet<String>,
}

impl Counted {
    pub(crate) fn add(&mut self, table: &cargo_toml::DepsSet) {
        for (name, dependency) in table {
            let list = match dependency.optional() {
                true => &mut self.optional,
                false => &mut self.needed,
            };
            list.insert(name.clone());
        }
    }
}

impl CrateContext {
    /// The builds that have the dependency with this key. An optional one is there if a feature turns it on, one for a
    /// platform only on that, and one of `[dev-dependencies]` only for tests, examples and benchmarks.
    ///
    /// Asked each time and not kept, as [`Self::cfg`] is another one if a package is read with all its features.
    pub(crate) fn builds_with(&self, key: &str) -> Builds {
        let [normal, tests] = &self.tables;
        let has = |test: bool| {
            normal.needed.contains(key)
                || (normal.optional.contains(key)
                    && (self.cfg).turns_on(&self.features, &self.dependencies, key, test))
        };
        Builds {
            normal: has(false),
            test: has(true) || (self.cfg.has_tests() && tests.needed.contains(key)),
        }
    }

    /// How the source names the dependency that has this key in the manifest.
    pub fn name_in_source(&self, key: &str) -> String {
        let library = self.library_names.get(key).cloned();
        library.unwrap_or_else(|| key.replace('-', "_"))
    }

    /// What is stored depends on the record, so a crate has to be parsed again if there is one now, or another one.
    pub(crate) fn read_with(&mut self, std: Option<UsedStd>) {
        self.inputs_hash = Self::with_std(self.inputs_hash, std.as_ref());
        self.used = Used {
            std,
            ..Used::default()
        };
    }

    /// The hash of all that was read for the package: [`Self::inputs_hash`], and what is known of outside packages.
    pub fn used_hash(&self) -> Option<InputsHash> {
        let keys = self.used.keys.as_ref();
        self.inputs_hash
            .map(|hash| keys.map_or(hash, |keys| hash.with(keys)))
    }

    /// `hash` as it is without a record, so that nothing changes for who has none.
    pub(crate) fn with_std(hash: Option<InputsHash>, std: Option<&UsedStd>) -> Option<InputsHash> {
        match std {
            Some(std) => hash.map(|hash| hash.with(&std.version.label())),
            None => hash,
        }
    }

    /// Adds files that discovery does not list.
    pub(crate) fn read_also(&mut self, files: impl IntoIterator<Item = PathBuf>) {
        let mut files: Vec<_> = files.into_iter().collect();
        files.retain(|file| self.files.binary_search(file).is_err());
        self.inputs_hash = self.inputs_hash_with(files.iter().map(PathBuf::as_path));
        self.files.extend(files);
        self.files.sort();
        self.files.dedup();
    }

    /// The hash of all that was read, if `parsed` are the files of an earlier parse, or a part of them. `None` if one of
    /// them is gone.
    pub fn inputs_hash_with<'a>(
        &self,
        parsed: impl IntoIterator<Item = &'a Path>,
    ) -> Option<InputsHash> {
        let listed: BTreeSet<&Path> = self.files.iter().map(PathBuf::as_path).collect();
        let others = parsed.into_iter().filter(|file| !listed.contains(file));
        let others: BTreeSet<&Path> = others.collect();
        match others.is_empty() {
            true => self.inputs_hash,
            false => self.inputs_hash?.with_files(others).ok(),
        }
    }

    /// The hash of the files that discovery has found, as they are now, and of the manifest.
    pub(crate) fn inputs_hash_now(&self) -> Option<InputsHash> {
        let manifest = self.root_path.join("Cargo.toml");
        let files = self.files.iter().map(PathBuf::as_path);
        InputsHash::of_files(files.chain([&*manifest])).ok()
    }

    /// What `env!` gives in the package, as far as it is known. `None` if nothing says that there is such a
    /// variable.
    pub(crate) fn variable(&self, name: &str) -> Result<Option<String>, &ScriptGap> {
        if name == "CARGO_MANIFEST_DIR" {
            return Ok(Some(absolute(&self.root_path).display().to_string()));
        }
        match &self.build_script {
            None => Ok(None),
            Some(BuildScript::Gap(gap)) => Err(gap),
            Some(BuildScript::Ran(run)) if name == "OUT_DIR" => {
                Ok(Some(run.out_dir.display().to_string()))
            }
            Some(BuildScript::Ran(run)) => Ok(run.variables.get(name).cloned()),
        }
    }

    /// The root files of the library and the programs.
    pub fn product_roots(&self) -> impl Iterator<Item = &Path> {
        let products = self
            .targets
            .iter()
            .filter(|target| target.kind.is_product());
        products.map(|target| target.root.as_path())
    }

    /// The edition of the target with this root file.
    pub fn edition_of(&self, root: &Path) -> cargo_toml::Edition {
        let mut targets = self.targets.iter();
        let target = targets.find(|target| target.root == root);
        target.map_or(self.edition, |target| target.edition)
    }

    /// Returns the features of the crate.
    pub fn features(&self) -> &Features {
        &self.features
    }

    /// Returns the dependencies of the crate.
    pub fn dependencies(&self) -> &Dependencies {
        &self.dependencies
    }

    /// Returns the dev-dependencies of the crate.
    pub fn dev_dependencies(&self) -> &DevDependencies {
        &self.dev_dependencies
    }
    /// Returns `true` if the crate is a binary crate.
    pub fn is_bin(&self) -> bool {
        self.files.iter().any(|fp| fp.ends_with("main.rs"))
    }
    /// Returns `true` if the crate is a library crate.
    pub fn is_lib(&self) -> bool {
        self.files.iter().any(|fp| fp.ends_with("lib.rs"))
    }
    /// Returns the root file of the crate.
    pub fn root_file(&self) -> Option<&Path> {
        self.files
            .iter()
            .filter(|fp| fp.ends_with("main.rs") || fp.ends_with("lib.rs"))
            .map(|fp| fp.as_path())
            .next()
    }
}

pub(crate) fn features_from_cargo_toml(features: cargo_toml::FeatureSet) -> Features {
    Features(features.into_iter().collect())
}

pub(crate) fn dependencies_from_cargo_toml(deps: cargo_toml::DepsSet) -> Dependencies {
    Dependencies(
        deps.iter()
            .map(|(k, v)| (k.clone(), dependency_spec_from_cargo(v)))
            .collect(),
    )
}

pub(crate) fn dev_dependencies_from_cargo_toml(deps: cargo_toml::DepsSet) -> DevDependencies {
    DevDependencies(
        deps.iter()
            .map(|(k, v)| (k.clone(), dependency_spec_from_cargo(v)))
            .collect(),
    )
}

fn dependency_spec_from_cargo(dep: &cargo_toml::Dependency) -> DependencySpec {
    match dep {
        cargo_toml::Dependency::Simple(version) => DependencySpec::Version(version.clone()),
        cargo_toml::Dependency::Detailed(d) => DependencySpec::Detailed {
            package: d.package.clone(),
            version: d.version.clone(),
            path: d.path.clone(),
            git: d.git.clone(),
            branch: d.branch.clone(),
            tag: d.tag.clone(),
            rev: d.rev.clone(),
            features: if d.features.is_empty() {
                None
            } else {
                Some(d.features.clone())
            },
            optional: Some(d.optional),
            default_features: Some(d.default_features),
        },
        cargo_toml::Dependency::Inherited(i) => DependencySpec::Detailed {
            package: None,
            version: None,
            path: None,
            git: None,
            branch: None,
            tag: None,
            rev: None,
            features: if i.features.is_empty() {
                None
            } else {
                Some(i.features.clone())
            },
            optional: Some(i.optional),
            default_features: None,
        },
    }
}

/// Derives a deterministic UUID v5 namespace for a specific crate.
///
/// This function is intended to run single-threaded as part of the discovery setup.
///
/// # Arguments
/// * `name` - The name of the crate.
///
/// # Returns
/// A `Uuid` representing the namespace for this crate, derived from
/// the `PROJECT_NAMESPACE_UUID`.
pub fn derive_crate_namespace(name: &str, _version: &str) -> Uuid {
    // Combine crate name within the project namespace for stable UUIDs across version changes.
    Uuid::new_v5(&PROJECT_NAMESPACE_UUID, name.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::DiscoveryError;

    #[test]
    fn test_derive_crate_namespace_consistency() {
        let ns1 = derive_crate_namespace("my-crate", "1.0.0");
        let ns2 = derive_crate_namespace("my-crate", "1.0.0");
        assert_eq!(
            ns1, ns2,
            "Namespace should be consistent for the same input"
        );
    }

    #[test]
    fn test_derive_crate_namespace_uniqueness() {
        let ns1 = derive_crate_namespace("my-crate", "1.0.0");
        let ns2 = derive_crate_namespace("my-crate", "1.0.1");
        let ns3 = derive_crate_namespace("other-crate", "1.0.0");
        assert_eq!(
            ns1, ns2,
            "Different versions should produce the same namespace"
        );
        assert_ne!(
            ns1, ns3,
            "Different crate names should produce different namespaces"
        );
    }

    #[test]
    fn test_discovery_error_conversion() {
        use std::io;
        let io_error = io::Error::new(io::ErrorKind::NotFound, "file not found");
        let discovery_err = DiscoveryError::manifest_read(
            crate::discovery::ManifestCtx {
                kind: crate::discovery::ManifestKind::Crate,
                manifest_path: PathBuf::from("/test/path"),
                crate_path: None,
                content: None,
            },
            io_error,
        );

        let ploke_err: ploke_error::Error = discovery_err.into();
        assert!(matches!(ploke_err, ploke_error::Error::Fatal(_)));
    }

    #[test]
    fn test_lib_target_default_path() {
        // [lib] without explicit path: Cargo completion yields "src/lib.rs" (requires on-disk layout).
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).expect("mkdir src");
        std::fs::write(root.join("src/lib.rs"), "").expect("write lib.rs");
        std::fs::write(
            root.join("Cargo.toml"),
            r#"[package]
name = "test-proc-macro"
version = "0.1.0"
edition = "2021"

[lib]
proc-macro = true
"#,
        )
        .expect("write Cargo.toml");

        let manifest =
            CargoManifest::from_path(root.join("Cargo.toml")).expect("Manifest::from_path");
        let lib = manifest.lib.expect("Should have lib section");
        assert_eq!(
            lib.path.as_deref(),
            Some("src/lib.rs"),
            "Default path should be src/lib.rs"
        );
    }

    #[test]
    fn test_lib_target_explicit_path() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).expect("mkdir src");
        std::fs::write(root.join("src/my_lib.rs"), "").expect("write my_lib.rs");
        std::fs::write(
            root.join("Cargo.toml"),
            r#"[package]
name = "test-crate"
version = "0.1.0"
edition = "2021"

[lib]
path = "src/my_lib.rs"
"#,
        )
        .expect("write Cargo.toml");

        let manifest =
            CargoManifest::from_path(root.join("Cargo.toml")).expect("Manifest::from_path");
        let lib = manifest.lib.expect("Should have lib section");
        assert_eq!(lib.path.as_deref(), Some("src/my_lib.rs"));
    }
}
