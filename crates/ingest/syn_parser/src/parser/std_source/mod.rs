//! Reads the source of the standard library with ploke's own parser, as it was built for a target.
//!
//! It is Rust like any other, but for syntax ([`forms`]), `cfg` names ([`names`]), attributes ([`attributes`]) and
//! macros that only the nightly rustc has. Each of these is a closed list. What is in none of them is an error, so a
//! new version is refused and not read with something missing.

mod attributes;
mod forms;
mod gaps;
mod library;
pub(crate) mod md5;
mod names;
mod records;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use crate::ParserOutput;
use crate::discovery::{CrateContext, DiscoveryError, DiscoveryOutput, library_context};
use crate::error::SynParserError;
use crate::parser::expand::KnownPackages;
use crate::parser::graph::{GraphAccess as _, ParsedFiles};
use crate::parser::visitor::{AskedFeatures, all_features, analyze_files};
use crate::resolve::module_tree::PathNormalize as _;

pub(crate) use attributes::effect_of;
pub(crate) use forms::blank;
pub use forms::{Form, Mark};
pub(crate) use gaps::has_same_names;
pub use library::{LibraryFiles, Origin};
use names::CfgNames;
pub use records::{StdRecords, UsedStd};

/// Why the source of the standard library cannot be read.
#[derive(Debug, thiserror::Error)]
pub enum StdError {
    #[error("`{line}` declares no `cfg` name: {error}")]
    Declaration { line: String, error: String },
    #[error(
        "the build script declares `{0}`, and ploke does not know when it sets that on this system"
    )]
    BuildScript(String),
    #[error("`{path}`: {error}")]
    File { path: PathBuf, error: String },
    #[error("ploke cannot read all of it: {}", .0.join("\n"))]
    Open(Vec<String>),
    #[error("the compiled library does not tell its source files: {0}")]
    Library(String),
    #[error("rustc does not say what it builds with: {0}")]
    Compiler(String),
    #[error("the compiled library is not made from what was read: {}", .0.join("\n"))]
    OtherSource(Vec<String>),
    #[error(
        "the source of the standard library of Rust {release} is not in `{}`. It is the component `rust-src` of the toolchain",
        folder.display()
    )]
    NoSource { folder: PathBuf, release: String },
    #[error("the source is that of rustc {found}, and not of {expected}")]
    OtherVersion { expected: String, found: String },
    #[error("`{0}` is no package with a library")]
    NoLibrary(PathBuf),
    #[error(transparent)]
    Package(#[from] Box<DiscoveryError>),
    #[error(transparent)]
    Parse(#[from] Box<SynParserError>),
}

impl StdError {
    pub(crate) fn at(path: &Path, error: impl std::fmt::Display) -> Self {
        Self::File {
            path: path.to_path_buf(),
            error: error.to_string(),
        }
    }
}

/// The toolchain and target that a standard library belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StdVersion {
    /// `1.101.0`
    pub release: String,
    /// The commit of Rust's repository. A nightly rustc has the same release for weeks.
    pub commit: String,
    pub target: String,
}

impl StdVersion {
    /// Runs `rustc -vV`. Without a `target` it is the system that rustc runs on.
    pub fn ask(rustc: &Path, target: Option<&str>) -> Result<Self, StdError> {
        let done = Command::new(rustc).arg("-vV").stdin(Stdio::null()).output();
        let done = done.map_err(|error| StdError::Compiler(error.to_string()))?;
        Self::of_text(&String::from_utf8_lossy(&done.stdout), target)
    }

    /// `text`: what `rustc -vV` has printed. `target`: as in [`Self::ask`].
    pub fn of_text(text: &str, target: Option<&str>) -> Result<Self, StdError> {
        let error = |error: String| StdError::Compiler(error);
        let value = |name: &str| text.lines().find_map(|line| line.strip_prefix(name));
        // The parts become the name of a file. A rustc that is built by hand can have the commit `unknown`.
        let plain = |name: &str, value: Option<&str>| {
            let is_plain = |value: &&str| {
                let mut signs = value.chars();
                *value != "unknown"
                    && !value.is_empty()
                    && signs.all(|sign| sign.is_ascii_alphanumeric() || "-_.".contains(sign))
            };
            let plain = value.filter(is_plain).map(str::to_string);
            plain.ok_or_else(|| error(format!("{name} {value:?} in {text:?}")))
        };
        Ok(Self {
            release: plain("release", value("release: "))?,
            commit: plain("commit", value("commit-hash: "))?,
            target: plain("target", target.or_else(|| value("host: ")))?,
        })
    }
}

/// The rustc that the source belongs to, as it answers for one target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiler {
    /// As in [`StdVersion`].
    pub release: String,
    /// `rustc --print cfg`, with `RUSTC_BOOTSTRAP=1` so that the unstable names are there too.
    pub set: String,
    /// `rustc --print check-cfg`: all names that it knows.
    pub declared: String,
}

impl Compiler {
    /// Runs `rustc`, which is that of `version` and builds nothing for this.
    pub fn ask(rustc: &Path, version: &StdVersion) -> Result<Self, StdError> {
        let print = |arguments: &[&str]| {
            let error = |error: String| StdError::Compiler(error);
            let mut command = Command::new(rustc);
            command.args(["--target", &version.target]).args(arguments);
            // Else it leaves out the names that a program cannot ask for, and `std` does.
            command.env("RUSTC_BOOTSTRAP", "1").stdin(Stdio::null());
            let done = command.output().map_err(|e| error(e.to_string()))?;
            match (done.status.success(), String::from_utf8(done.stdout)) {
                (true, Ok(text)) if !text.is_empty() => Ok(text),
                _ => Err(error(String::from_utf8_lossy(&done.stderr).into_owned())),
            }
        };
        Ok(Self {
            release: version.release.clone(),
            set: print(&["--print=cfg"])?,
            // It only prints them if it is told of one and has something to compile.
            declared: print(&[
                "-Zunstable-options",
                "--print=check-cfg",
                "--check-cfg=cfg()",
                "-",
            ])?,
        })
    }
}

/// What a package of the standard library is built with.
#[derive(Debug, Clone)]
pub(crate) struct StdCfg {
    names: Arc<CfgNames>,
    compiler: Arc<Compiler>,
    /// `library`, which has all of its packages.
    folder: Arc<Path>,
}

impl StdCfg {
    pub(crate) fn holds(
        &self,
        condition: &str,
        has_feature: &dyn Fn(&str) -> bool,
    ) -> Result<bool, String> {
        self.names.holds(condition, has_feature)
    }

    /// The release of Rust that the package is part of.
    pub(crate) fn release(&self) -> &str {
        &self.compiler.release
    }

    /// `core` takes in files of the packages beside it with `#[path]`.
    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    /// Another package that one of the standard library depends on.
    pub(crate) fn package(
        &self,
        root: &Path,
        asked: &AskedFeatures,
    ) -> Result<Option<CrateContext>, StdError> {
        package(root, asked, &self.compiler, &self.folder)
    }
}

/// `core`, `alloc` or `std`, as it was read.
pub struct StdPackage {
    pub output: ParserOutput,
    /// The files that it is made of, from the root of Rust's repository: `library/core/src/lib.rs`. For a package from
    /// crates.io: `hashbrown-0.17.1/src/lib.rs`.
    pub files: BTreeSet<String>,
    /// The commit of Rust's repository that the compiled library was made from. `None` for a package from crates.io.
    pub commit: Option<String>,
}

/// Packages from crates.io that `std` is made of, and that types of `std` have in their fields.
pub(crate) const LINKED: [&str; 2] = ["libc", "hashbrown"];

/// Where a package is, and how it was built.
struct Place {
    root: PathBuf,
    origin: Origin,
    features: AskedFeatures,
}

/// The source of the standard library.
#[derive(Debug, Clone)]
pub struct StdSource {
    /// `lib/rustlib/src/rust/library` of the toolchain, or a folder with the same content.
    pub folder: PathBuf,
    /// `lib/rustlib/<target>/lib` of the toolchain, with the compiled libraries that programs are linked with.
    pub libraries: PathBuf,
    pub compiler: Compiler,
}

impl StdSource {
    /// That of the toolchain of `rustc`, which is of `version`. `folder` is its source if the toolchain has none. An error
    /// if it is nowhere: nothing is downloaded.
    pub fn of_toolchain(
        rustc: &Path,
        version: &StdVersion,
        folder: Option<PathBuf>,
    ) -> Result<Self, StdError> {
        let error = |error: String| StdError::Compiler(error);
        let mut command = Command::new(rustc);
        command.arg("--print=sysroot").stdin(Stdio::null());
        let done = command.output().map_err(|e| error(e.to_string()))?;
        let root = String::from_utf8(done.stdout).map_err(|e| error(e.to_string()))?;
        let root = PathBuf::from(root.trim());
        let folder = folder.unwrap_or_else(|| root.join("lib/rustlib/src/rust/library"));
        if !folder.join("std/src/lib.rs").is_file() {
            return Err(StdError::NoSource {
                folder,
                release: version.release.clone(),
            });
        }
        Ok(Self {
            folder,
            libraries: root.join("lib/rustlib").join(&version.target).join("lib"),
            compiler: Compiler::ask(rustc, version)?,
        })
    }

    /// The packages to read, in an order in which each uses only those before it.
    pub fn packages(&self) -> Result<Vec<&'static str>, StdError> {
        let used = self.used_by_std()?;
        let linked = LINKED.into_iter().filter(|name| used.contains_key(name));
        let packages = ["core", "alloc"].into_iter().chain(linked);
        Ok(packages.chain(["std"]).collect())
    }

    /// How `std` asks for each of [`LINKED`]: `[dependencies]`, and those for some targets. Whether it does so for this
    /// target is not asked: the compiled library has to be there.
    fn used_by_std(&self) -> Result<BTreeMap<&'static str, toml::Value>, StdError> {
        let root = self.folder.join("std");
        let manifest = manifest_in(&root)?;
        let targets = manifest.get("target").and_then(toml::Value::as_table);
        let targets = targets.into_iter().flat_map(toml::Table::values);
        let tables = targets.filter_map(|of| of.get("dependencies"));
        let tables: Vec<_> = manifest
            .get("dependencies")
            .into_iter()
            .chain(tables)
            .collect();
        let mut used = BTreeMap::new();
        for name in LINKED {
            let mut found = tables.iter().filter_map(|table| table.get(name));
            if let Some(one) = found.next() {
                if found.next().is_some() {
                    return Err(StdError::at(&root, format!("it asks twice for `{name}`")));
                }
                used.insert(name, one.clone());
            }
        }
        Ok(used)
    }

    fn place_of(&self, name: &str) -> Result<Place, StdError> {
        let these = |names: BTreeSet<String>, default| AskedFeatures::These { names, default };
        if !LINKED.contains(&name) {
            let features: &[&str] = match name {
                // As the ones that come with a toolchain are built.
                "std" => &["backtrace", "panic-unwind"],
                _ => &[],
            };
            let names = features.iter().map(|name| name.to_string()).collect();
            return Ok(Place {
                root: self.folder.join(name),
                origin: Origin::Rust,
                features: these(names, true),
            });
        }
        let used = self.used_by_std()?;
        let of = used.get(name);
        let features = of.and_then(|of| of.get("features")?.as_array());
        let features = features.into_iter().flatten();
        let names = features.filter_map(|name| Some(name.as_str()?.to_string()));
        let default = of.and_then(|of| of.get("default-features")?.as_bool());
        Ok(Place {
            root: self.vendored(name)?,
            origin: Origin::Registry,
            features: these(names.collect(), default.unwrap_or(true)),
        })
    }

    /// `vendor/<name>-<version>`.
    fn vendored(&self, name: &str) -> Result<PathBuf, StdError> {
        let vendor = self.folder.join("vendor");
        let entries = std::fs::read_dir(&vendor).map_err(|error| StdError::at(&vendor, error))?;
        let mut found = entries.flatten().map(|entry| entry.path()).filter(|path| {
            let folder = path.file_name().and_then(|folder| folder.to_str());
            let version = folder.and_then(|folder| folder.strip_prefix(name)?.strip_prefix('-'));
            version.is_some_and(|version| version.starts_with(|sign: char| sign.is_ascii_digit()))
        });
        match (found.next(), found.next()) {
            (Some(path), None) => Ok(path),
            _ => Err(StdError::at(
                &vendor,
                format!("it does not have one `{name}`"),
            )),
        }
    }

    /// One of [`Self::packages`]. An error if the compiled library was made from other files, or from more or fewer.
    pub fn read(&self, name: &str) -> Result<StdPackage, StdError> {
        let Place {
            root,
            origin,
            features,
        } = self.place_of(name)?;
        let compiler = Arc::new(self.compiler.clone());
        let context = package(&root, &features, &compiler, &self.folder.as_path().into())?;
        let context = context.ok_or_else(|| StdError::NoLibrary(root.clone()))?;
        let found = DiscoveryOutput {
            crate_contexts: [(root, context)].into(),
            workspace: None,
            warnings: Vec::new(),
        };
        let known = KnownPackages::default();
        let files = ParsedFiles::collect(analyze_files(&found, &known.scan()));
        let files = files.and_then(ParsedFiles::all_parsed).map_err(Box::new)?;
        let (folder, before) = match origin {
            Origin::Rust => (self.folder.normalize(), "library/"),
            Origin::Registry => (self.folder.join("vendor").normalize(), ""),
        };
        let included = files.iter().flat_map(|file| file.macro_calls());
        let included = included.filter_map(|call| Some(call.included.as_ref()?.path.clone()));
        let paths = files.iter().map(|file| file.file_path.clone());
        let names = paths.chain(included).map(|path| {
            let path = path.normalize();
            let path = path.strip_prefix(&folder).expect("others are not read");
            let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
            format!("{before}{}", parts.join("/"))
        });
        let names: BTreeSet<String> = names.collect();
        let commit = self.check_files(name, &names, origin)?;
        let output = crate::merge_parsed_files(files).map_err(Box::new)?;
        let graph = output.merged_graph.as_ref();
        gaps::check(graph.expect("the files are merged"))?;
        Ok(StdPackage {
            output,
            files: names,
            commit: (origin == Origin::Rust).then_some(commit),
        })
    }

    /// The commit of the compiled library, if it names these files, with their content, and no others.
    fn check_files(
        &self,
        name: &str,
        files: &BTreeSet<String>,
        origin: Origin,
    ) -> Result<String, StdError> {
        let error = |path: &Path, error: String| StdError::File {
            path: path.to_path_buf(),
            error,
        };
        let entries = std::fs::read_dir(&self.libraries);
        let entries = entries.map_err(|e| error(&self.libraries, e.to_string()))?;
        let start = format!("lib{name}-");
        let mut libraries = entries.flatten().map(|entry| entry.path()).filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| name.starts_with(&start) && name.ends_with(".rmeta"))
        });
        let (Some(library), None) = (libraries.next(), libraries.next()) else {
            let text = format!("it does not have one `{start}*.rmeta`");
            return Err(error(&self.libraries, text));
        };
        let bytes = std::fs::read(&library).map_err(|e| error(&library, e.to_string()))?;
        let LibraryFiles {
            commit,
            sums: known,
        } = LibraryFiles::of(&bytes, origin)?;
        let mut wrong = Vec::new();
        for file in files {
            let path = match origin {
                Origin::Rust => self.folder.join(file.trim_start_matches("library/")),
                Origin::Registry => self.folder.join("vendor").join(file),
            };
            let text = std::fs::read(&path).map_err(|e| error(&path, e.to_string()))?;
            match known.get(file) {
                Some(sum) if *sum == md5::md5(&text) => {}
                Some(_) => wrong.push(format!("`{file}` has another content")),
                None => wrong.push(format!("`{file}` is not in the library")),
            }
        }
        let missing = known.keys().filter(|file| !files.contains(*file));
        wrong.extend(missing.map(|file| format!("`{file}` was not read")));
        match wrong.is_empty() {
            true => Ok(commit),
            false => Err(StdError::OtherSource(wrong)),
        }
    }
}

fn package(
    root: &Path,
    asked: &AskedFeatures,
    compiler: &Arc<Compiler>,
    folder: &Arc<Path>,
) -> Result<Option<CrateContext>, StdError> {
    let context = library_context(root, asked, root).map_err(Box::new)?;
    let Some(mut context) = context else {
        return Ok(None);
    };
    let mut names = CfgNames::of_compiler(&compiler.set, &compiler.declared)?;
    let manifest = manifest_in(root)?;
    for line in declared_in(&manifest) {
        names.declare(line)?;
    }
    names.declare_features(all_features(&context.features, &context.dependencies));
    if context.build_script.take().is_some() {
        let path = root.join("build.rs");
        let text = std::fs::read_to_string(&path).map_err(|error| StdError::at(&path, error))?;
        match context.name.as_str() {
            "libc" => names.declare_by_libc(&text)?,
            _ => names.declare_by_script(&text)?,
        }
    }
    let cfg = StdCfg {
        names: Arc::new(names),
        compiler: compiler.clone(),
        folder: folder.clone(),
    };
    context.cfg = Arc::new(context.cfg.as_ref().clone().with_std(cfg));
    Ok(Some(context))
}

fn manifest_in(root: &Path) -> Result<toml::Table, StdError> {
    let path = root.join("Cargo.toml");
    let manifest = std::fs::read_to_string(&path).map_err(|error| StdError::at(&path, error))?;
    toml::from_str(&manifest).map_err(|error| StdError::at(&path, error))
}

/// `check-cfg` in `[lints.rust.unexpected_cfgs]`.
fn declared_in(manifest: &toml::Table) -> impl Iterator<Item = &str> {
    let names = ["rust", "unexpected_cfgs", "check-cfg"].iter();
    let lines = names.fold(manifest.get("lints"), |value, name| value?.get(name));
    let lines = lines.and_then(toml::Value::as_array).into_iter().flatten();
    lines.filter_map(toml::Value::as_str)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::parser::code::Expanded;

    /// A standard library of one file for each package, and those that rustc has built from it. `std` asks the packages
    /// from crates.io for the feature `small`, and `libc` only for some systems.
    pub(crate) fn small(packages: &[(&str, &str)]) -> (tempfile::TempDir, StdSource) {
        let folder = tempfile::tempdir().expect("a folder");
        let linked = packages.iter().map(|(name, _)| *name);
        let linked: Vec<_> = linked.filter(|name| LINKED.contains(name)).collect();
        // `core` under another name, for the packages from crates.io
        let library = folder.path().join("library");
        let other = library.join("rustc-std-workspace-core");
        std::fs::create_dir_all(&other).expect("a folder");
        for (path, text) in [
            (
                library.join("Cargo.toml"),
                "[workspace]\nmembers = []\n[patch.crates-io]\n\
                rustc-std-workspace-core = { path = 'rustc-std-workspace-core' }",
            ),
            (
                library.join("Cargo.lock"),
                "version = 4\n[[package]]\nname = \"libc\"\nversion = \"0.0.0\"\n\
                source = \"registry+https://github.com/rust-lang/crates.io-index\"\n\
                dependencies = [\"rustc-std-workspace-core\"]\n\
                [[package]]\nname = \"rustc-std-workspace-core\"\nversion = \"1.99.0\"",
            ),
            (
                other.join("Cargo.toml"),
                "[package]\nname = \"rustc-std-workspace-core\"\nversion = \"1.99.0\"\nedition = \"2024\"\n\
                [lib]\npath = \"lib.rs\"\n[dependencies]\ncore = { path = \"../core\" }",
            ),
            (other.join("lib.rs"), "#![no_core]\npub use core::*;"),
        ] {
            std::fs::write(path, text).expect("a file");
        }
        for (package, text) in packages {
            let (root, name, used) = match *package {
                name if LINKED.contains(&name) => {
                    let used = "[dependencies.rayon]\nversion = \"1\"\noptional = true\n\
                        [dependencies.rustc-std-workspace-core]\nversion = \"1\"";
                    (
                        "/cargo/registry/0f",
                        format!("{name}-0.0.1"),
                        used.to_string(),
                    )
                }
                "std" => {
                    let used = linked.iter().map(|name| {
                        let table = match *name {
                            "libc" => "target.'cfg(unix)'.dependencies",
                            _ => "dependencies",
                        };
                        format!(
                            "[{table}.{name}]\nversion = \"0.0.1\"\ndefault-features = false\nfeatures = [\"small\"]\n"
                        )
                    });
                    ("/rustc/abc", "library/std".to_string(), used.collect())
                }
                name => ("/rustc/abc", format!("library/{name}"), String::new()),
            };
            let source = folder.path().join("library");
            let source = match name.strip_prefix("library/") {
                Some(name) => source.join(name),
                None => source.join("vendor").join(&name),
            };
            std::fs::create_dir_all(source.join("src")).expect("a folder");
            std::fs::write(source.join("src/lib.rs"), text).expect("a file");
            let manifest = format!(
                "[package]\nname = \"{package}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
                [features]\nsmall = []\n[lints.rust.unexpected_cfgs]\nlevel = \"warn\"\ncheck-cfg = ['cfg(no_rc)']\n{used}"
            );
            std::fs::write(source.join("Cargo.toml"), manifest).expect("a file");
            let name = format!("{name}/src/lib.rs");
            let library = library::entry(root, &name, 0, md5::md5(text.as_bytes()));
            let place = folder.path().join(format!("lib{package}-0f.rmeta"));
            std::fs::write(place, library).expect("a file");
        }
        let source = StdSource {
            folder: folder.path().join("library"),
            libraries: folder.path().to_path_buf(),
            compiler: Compiler {
                release: ploke_mbe::STANDARD_RELEASE.to_string(),
                set: "unix\ntarget_os=\"linux\"\n".to_string(),
                declared: "cfg(unix, windows, values(none()))\ncfg(target_os, values(\"linux\"))"
                    .to_string(),
            },
        };
        (folder, source)
    }

    /// What `assert!` becomes is known for one release. A macro of the package itself has its rules in the source.
    #[test]
    fn macros_of_the_compiler_are_those_of_the_release() {
        let core = "#[rustc_builtin_macro]\n#[macro_export]\nmacro_rules! assert { ($cond:expr $(,)?) => {{}}; }\n\
            macro_rules! twice { ($e:expr) => { $e + $e }; }\n\
            pub fn sum(x: u8) -> u8 { assert!(x > 1); twice!(x) }";
        let (_folder, mut source) = small(&[("core", core)]);
        let mut expanded = |release: &str| {
            source.compiler.release = release.to_string();
            let package = source
                .read("core")
                .unwrap_or_else(|error| panic!("{error}"));
            let graph = package.output.merged_graph.expect("a graph");
            let codes = graph.graph.codes.iter();
            let calls = codes.flat_map(|code| code.macro_calls.iter());
            let calls = calls.map(|(_, call)| !matches!(call.made, Expanded::Not(_)));
            calls.collect::<Vec<_>>()
        };
        // `assert!`, `twice!`, and the `panic!` that `assert!` makes
        assert_eq!(expanded(ploke_mbe::STANDARD_RELEASE), [true, true, true]);
        assert_eq!(expanded("1.100.0"), [false, true]);
    }

    fn read(text: &str) -> Result<StdPackage, StdError> {
        let (_folder, source) = small(&[("core", text)]);
        source.read("core")
    }

    #[test]
    fn what_only_the_nightly_rustc_has_is_read() {
        let package = read(
            "#![no_core]
            pub const trait Tr { final fn last(&self) {} }
            pub mod inner {
                pub(crate) macro both { ($a:ty, $b:ty $(,)?) => { impl crate::Tr for $a {} impl crate::Tr for $b {} } }
                #[rustc_builtin_macro] pub macro Clone($item:item) {}
            }
            use inner::{Clone, both};
            macro one($a:ty) { const impl Tr for $a {} }
            struct A; struct B; struct C;
            both!(A, B);
            one! { C }
            #[derive_const(Clone)] struct D;
            #[cfg(any(windows, no_rc))] impl Tr for u8 {}
            #[cfg(not(feature = \"small\"))] impl<T: [const] Tr> Tr for [T] {}
            #[rustc_intrinsic] pub const fn abort() -> u8;
            const _: () = { assert!(true); };
            pub trait Both = Tr + Clone;",
        );
        let package = package.unwrap_or_else(|error| panic!("{error}"));
        let graph = package.output.merged_graph.expect("the files are merged");
        let impls = graph.graph.impls.iter();
        let mut impls: Vec<_> = impls.map(|one| one.trait_type.is_some()).collect();
        impls.dedup();
        assert_eq!((graph.graph.impls.len(), impls), (5, vec![true]));
        assert!(graph.graph.functions.iter().any(|one| one.name == "abort"));
    }

    #[test]
    fn what_is_in_no_list_stops_the_reader() {
        for (text, expected) in [
            ("#[rustc_new] struct A;", "unknown attribute"),
            ("#[cfg(frozen)] struct A;", "`frozen`"),
            (
                "#[cfg(target_os = \"new\")] struct A;",
                "`target_os = \"new\"`",
            ),
            ("#[cfg(feature = \"new\")] struct A;", "`feature = \"new\"`"),
            ("new_macro! { struct A; }", "new_macro!"),
            ("pub new trait A {}", "expected"),
            ("fn without_body();", "unsupported item"),
            ("#[derive(New)] struct A;", "New"),
        ] {
            let error = read(text).err().unwrap_or_else(|| panic!("{text}"));
            let error = error.to_string();
            assert!(error.contains(expected), "{text}: {error}");
        }
    }

    #[test]
    fn another_source_than_that_of_the_library_is_an_error() {
        let folder = tempfile::tempdir().expect("a folder");
        let write = |name: &str, bytes: &[u8]| {
            let path = folder.path().join(name);
            std::fs::create_dir_all(path.parent().expect("in the folder")).expect("a folder");
            std::fs::write(path, bytes).expect("a file");
        };
        let texts = [
            ("library/x/src/a.rs", "struct A;"),
            ("library/x/src/b.rs", ""),
        ];
        let mut library = Vec::new();
        for (name, text) in texts {
            write(name, text.as_bytes());
            library.extend(library::entry(
                "/rustc/abc",
                name,
                0,
                md5::md5(text.as_bytes()),
            ));
        }
        write("libx-0f.rmeta", &library);
        let source = StdSource {
            folder: folder.path().join("library"),
            libraries: folder.path().to_path_buf(),
            compiler: Compiler {
                release: String::new(),
                set: String::new(),
                declared: String::new(),
            },
        };
        let wrong = |files: &[&str]| {
            let files = files.iter().map(|file| file.to_string()).collect();
            match source.check_files("x", &files, Origin::Rust) {
                Ok(commit) => {
                    assert_eq!(commit, "abc");
                    Vec::new()
                }
                Err(StdError::OtherSource(wrong)) => wrong,
                Err(error) => panic!("{error}"),
            }
        };
        let both = texts.map(|(name, _)| name);
        assert!(wrong(&both).is_empty());
        assert_eq!(wrong(&both[..1]), ["`library/x/src/b.rs` was not read"]);
        write("library/x/src/c.rs", b"");
        let three = [both[0], both[1], "library/x/src/c.rs"];
        assert_eq!(
            wrong(&three),
            ["`library/x/src/c.rs` is not in the library"]
        );
        write("library/x/src/a.rs", b"struct B;");
        assert_eq!(wrong(&both), ["`library/x/src/a.rs` has another content"]);
        assert!(
            source
                .check_files("y", &BTreeSet::new(), Origin::Rust)
                .is_err()
        );
    }

    /// The source of the installed rustc. `PLOKE_RUST_LIBRARY` is its `library`, if that is not in the toolchain.
    pub(crate) fn whole() -> StdSource {
        let rustc = Path::new("rustc");
        let version = StdVersion::ask(rustc, None).expect("rustc answers");
        let folder = std::env::var_os("PLOKE_RUST_LIBRARY").map(PathBuf::from);
        StdSource::of_toolchain(rustc, &version, folder).expect("the source")
    }

    #[test]
    #[ignore = "needs the component `rust-src` of the toolchain"]
    fn the_whole_source_is_read_and_is_that_of_the_libraries() {
        let source = whole();
        for (name, item) in [
            ("core", "Iterator"),
            ("alloc", "ToOwned"),
            ("std", "ToSocketAddrs"),
        ] {
            let package = source
                .read(name)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            let graph = package.output.merged_graph.expect("the files are merged");
            assert!(
                graph.graph.traits.iter().any(|tr| tr.name == item),
                "{name}"
            );
        }
    }
}
