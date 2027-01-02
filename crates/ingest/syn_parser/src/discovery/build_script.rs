//! What the build script of a package told Cargo when it last ran.
//!
//! ploke never runs a build script. Cargo keeps what one printed, and the files that it wrote, in the build
//! folder of the workspace. Three ways to get at that were compared:
//!
//! - `cargo check --message-format=json` names the output of each package, and rust-analyzer uses it. But it runs
//!   every script whose output is not fresh, so it is not for us.
//! - The newest folder with the name of the package. A build folder has many of them: that of ploke has six
//!   outputs for `rustix`, of two versions and with five sets of features. The folder names do not say which is
//!   which, so this can take a wrong one and nobody would see it.
//! - Cargo's own records beside the output, which is what is done here. An output names the build of the script
//!   that wrote it by a number. The record of that build has the features, and its list of files (`.d`) has the
//!   path of the script, so the version too.
//!
//! The records are not a public format. If one cannot be read, that is a [`ScriptGap`] and not a guess. The tests
//! run the Cargo that is installed, so a change of the format is seen there.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ploke_mbe::ComparedRustc;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::parser::std_source::StdVersion;
use crate::parser::visitor::ActiveCfg;
use crate::parser::{Lost, UnreadFile};
use crate::resolve::module_tree::PathNormalize as _;

/// The folder of the dev profile, the one that ploke reads packages for.
const PROFILE: &str = "debug";

/// What is known about the build script of a package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum BuildScript {
    Ran(ScriptRun),
    Gap(ScriptGap),
}

/// The saved result of a build script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScriptRun {
    pub settings: BTreeSet<Setting>,
    /// `cargo::rustc-env`
    pub variables: BTreeMap<String, String>,
    /// `OUT_DIR`
    pub out_dir: PathBuf,
    /// The file with what the script printed.
    pub output: PathBuf,
    pub doubt: Option<ScriptDoubt>,
    /// The settings that not all earlier builds with the same features gave.
    pub differing: BTreeSet<Setting>,
}

/// `cargo::rustc-cfg=name` or `cargo::rustc-cfg=name="value"`
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Setting {
    pub name: String,
    pub value: Option<String>,
}

/// Why a saved result may not be what the script would give now: because Cargo runs the script again. It is used
/// all the same: it is what the last build had, and without it every edit of the script would take the items away
/// until the next build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
pub enum ScriptDoubt {
    #[error("the build script has changed since it ran (`{}`)", .0.display())]
    ScriptChanged(PathBuf),
    #[error("a file that the build script reads has changed since it ran (`{}`)", .0.display())]
    InputChanged(PathBuf),
    #[error("the build script reads a variable that has another value than when it ran (`{0}`)")]
    EnvChanged(String),
    #[error("`{}` has a version that `Cargo.lock` does not name, so Cargo builds the package as another one", .0.display())]
    ManifestChanged(PathBuf),
    #[error("Cargo runs the build script of `{0}` again first, and this one reads what it gives")]
    DependencyChanged(String),
    #[error("what says whether the build script runs again cannot be read (`{}`)", .0.display())]
    Unread(PathBuf),
    #[error("what Cargo builds the build script with has changed since it ran ({0})")]
    BuiltWith(String),
    #[error("the build script gave other results in an earlier build with the same features")]
    Disagrees,
}

/// Why the result of a build script is not known, and what the user can do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[error("{cause}. To get it, run `{command}` in `{}`", folder.display())]
pub struct ScriptGap {
    pub cause: GapCause,
    pub command: String,
    pub folder: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
pub enum GapCause {
    #[error("no result of the build script is saved in `{}`", .0.display())]
    NotSaved(PathBuf),
    #[error(
        "the saved results of the build script are for other features ({}) than those that count here ({})",
        built.join("; "), wanted.join(", ")
    )]
    OtherFeatures {
        built: Vec<String>,
        wanted: Vec<String>,
    },
    #[error("the records of Cargo about the build script cannot be read: {0}")]
    Records(String),
    #[error("`{0}` in the settings of Cargo has a part that ploke cannot fill in")]
    BuildFolder(String),
}

impl GapCause {
    fn kind_str(&self) -> &'static str {
        match self {
            Self::NotSaved(_) => "NotSaved",
            Self::OtherFeatures { .. } => "OtherFeatures",
            Self::Records(_) => "Records",
            Self::BuildFolder(_) => "BuildFolder",
        }
    }
}

impl ScriptDoubt {
    /// Whether Cargo would make another unit for the script now, so that the result is not one of two answers:
    /// it is of a unit that nothing asks for. Only `BuiltWith` says that: it names what was other when the
    /// script was built. The other kinds are about a unit that stays and has to be built again, or that could not
    /// be read: stepping back from it to an older unit would take the result of a unit that Cargo may never
    /// build again. `ManifestChanged` is said of the package by `lock_doubt`, before any unit is chosen.
    fn is_other_unit(&self) -> bool {
        match self {
            Self::BuiltWith(_) => true,
            Self::ScriptChanged(_)
            | Self::InputChanged(_)
            | Self::EnvChanged(_)
            | Self::ManifestChanged(_)
            | Self::DependencyChanged(_)
            | Self::Unread(_)
            | Self::Disagrees => false,
        }
    }
}

impl BuildScript {
    pub fn run(&self) -> Option<&ScriptRun> {
        match self {
            Self::Ran(run) => Some(run),
            Self::Gap(_) => None,
        }
    }

    /// `Read`, or the kind of the doubt or the gap.
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Ran(run) => match run.doubt {
                None => "Read",
                Some(ScriptDoubt::ScriptChanged(_)) => "ScriptChanged",
                Some(ScriptDoubt::InputChanged(_)) => "InputChanged",
                Some(ScriptDoubt::EnvChanged(_)) => "EnvChanged",
                Some(ScriptDoubt::ManifestChanged(_)) => "ManifestChanged",
                Some(ScriptDoubt::DependencyChanged(_)) => "DependencyChanged",
                Some(ScriptDoubt::Unread(_)) => "Unread",
                Some(ScriptDoubt::BuiltWith(_)) => "BuiltWith",
                Some(ScriptDoubt::Disagrees) => "Disagrees",
            },
            Self::Gap(gap) => gap.cause.kind_str(),
        }
    }

    /// The kind of a gap, or of a doubt about which settings there are. Not of one about a variable alone: that is a value.
    pub fn open_kind(&self) -> Option<&'static str> {
        let is_open = match self {
            Self::Gap(_) => true,
            Self::Ran(run) => match run.doubt {
                None => false,
                Some(
                    ScriptDoubt::ScriptChanged(_)
                    | ScriptDoubt::InputChanged(_)
                    | ScriptDoubt::EnvChanged(_)
                    | ScriptDoubt::ManifestChanged(_)
                    | ScriptDoubt::DependencyChanged(_)
                    | ScriptDoubt::Unread(_)
                    | ScriptDoubt::BuiltWith(_),
                ) => true,
                Some(ScriptDoubt::Disagrees) => !run.differing.is_empty(),
            },
        };
        is_open.then(|| self.kind_str())
    }

    /// The doubt or the gap in words.
    pub fn problem(&self) -> Option<String> {
        match self {
            Self::Ran(run) => run.doubt.as_ref().map(ToString::to_string),
            Self::Gap(gap) => Some(gap.to_string()),
        }
    }

    /// The saved files that decide which items the package has.
    pub(crate) fn inputs(&self) -> Vec<PathBuf> {
        let Some(run) = self.run() else {
            return Vec::new();
        };
        let written = WalkDir::new(&run.out_dir).sort_by_file_name().into_iter();
        let written = written.flatten().map(|entry| entry.into_path());
        let sources = written.filter(|path| path.extension().is_some_and(|ext| ext == "rs"));
        std::iter::once(run.output.clone()).chain(sources).collect()
    }
}

/// A build script whose result is wanted, and for which build of its package.
pub(crate) struct Wanted<'a> {
    pub(crate) name: &'a str,
    pub(crate) version: &'a str,
    /// The folder of the package.
    pub(crate) root: &'a Path,
    /// `build.rs`
    pub(crate) script: &'a Path,
    pub(crate) features: BTreeSet<&'a str>,
    pub(crate) triple: &'a str,
}

impl Wanted<'_> {
    /// `workspace`: the folder with the `Cargo.lock` that the package is built with.
    pub(crate) fn find(&self, workspace: &Path) -> BuildScript {
        // `OUT_DIR` is absolute, wherever ploke was started.
        let workspace = &absolute(workspace);
        let mut settings = CargoSettings::of_process();
        let mut command = format!("cargo check -p {}@{}", self.name, self.version);
        let found = settings.folders(workspace).and_then(|folders| {
            let host = folders.host();
            if host.as_ref().is_some_and(|host| host != self.triple) {
                command += &format!(" --target {}", self.triple);
            }
            self.choose(workspace, &folders, host.as_deref(), &settings)
        });
        found.map_or_else(
            |cause| {
                BuildScript::Gap(ScriptGap {
                    cause,
                    command,
                    folder: workspace.to_path_buf(),
                })
            },
            BuildScript::Ran,
        )
    }

    fn choose(
        &self,
        workspace: &Path,
        folders: &Folders,
        host: Option<&str>,
        settings: &CargoSettings,
    ) -> Result<ScriptRun, GapCause> {
        let for_target = folders.build.join(self.triple).join(PROFILE);
        let for_host = folders.build.join(PROFILE);
        let mut units = units_in(&for_target, self.name);
        let host_units = units_in(&for_host, self.name);
        match host {
            Some(host) if host == self.triple => units.extend(host_units),
            None if !host_units.is_empty() => {
                let error = "`.rustc_info.json` does not name the platform";
                return Err(GapCause::Records(error.to_string()));
            }
            _ => {}
        }

        let script = real_path(self.script);
        let is_this = |build: &ScriptBuild| {
            let first = build.files.first();
            first.is_some_and(|file| real_path(&workspace.join(file)) == script)
        };
        let mut builds = HashMap::new();
        let mut compiles: HashMap<u64, &Unit> = HashMap::new();
        for unit in &units {
            if let Some(build) = unit.build().map_err(GapCause::Records)? {
                compiles.insert(build.number, unit);
                builds.insert(build.number, build);
            }
        }
        let mut runs = Vec::new();
        let mut is_unknown = false;
        for unit in units.iter().filter(|unit| unit.output.is_file()) {
            let numbers = unit.built_by().map_err(GapCause::Records)?;
            match numbers.iter().find_map(|number| builds.get(number)) {
                Some(build) if is_this(build) => runs.push((unit, build)),
                Some(_) => {}
                None => is_unknown = true,
            }
        }
        if runs.is_empty() {
            return Err(match is_unknown {
                true => GapCause::Records("an output does not say which script it is of".into()),
                false => GapCause::NotSaved(folders.build.clone()),
            });
        }

        let texts = |build: &ScriptBuild| -> Vec<String> {
            let files = build.files.iter().map(|file| workspace.join(file));
            files
                .filter_map(|file| std::fs::read_to_string(file).ok())
                .collect()
        };
        let fits = |build: &ScriptBuild| {
            let built = build.features.iter().map(String::as_str).collect();
            let mut differing = self.features.symmetric_difference(&built).peekable();
            if differing.peek().is_none() {
                return true;
            }
            let texts = texts(build);
            !differing.any(|feature| texts.iter().any(|text| reads_feature(text, feature)))
        };
        let (fitting, others): (Vec<_>, Vec<_>) =
            runs.into_iter().partition(|(_, build)| fits(build));
        let mut read = Vec::new();
        for (unit, _) in fitting {
            let run = unit.read().map_err(GapCause::Records)?;
            read.push((unit, run));
        }
        // After an update of rustc, the outputs for the last one stay. The newest is of the last build, unless
        // Cargo would not build its unit now: then the newest of the units that it would.
        read.sort_by_key(|(_, run)| run.when);
        if read.is_empty() {
            let built: BTreeSet<_> = others.iter().map(|(_, build)| &build.features).collect();
            let list = |features: &BTreeSet<String>| features.iter().cloned().collect::<Vec<_>>();
            return Err(GapCause::OtherFeatures {
                built: built.into_iter().map(|one| list(one).join(", ")).collect(),
                wanted: self.features.iter().map(ToString::to_string).collect(),
            });
        }
        let features = self
            .features
            .iter()
            .map(|feature| feature.to_string())
            .collect();
        let mut question =
            fresh::Question::new(workspace, folders, self.triple, host, settings, features);
        let manifest = self.root.join("Cargo.toml");
        let features: Vec<&str> = self.features.iter().copied().collect();
        // After a change of rustc, Cargo keeps the outputs of the last one. A result whose script was built
        // with another rustc than the newest result is of a unit that Cargo would not build now.
        let rustc_of = |unit: &Unit| -> Option<u64> {
            let compile = unit
                .built_by()
                .ok()?
                .into_iter()
                .find_map(|number| compiles.get(&number))?;
            let (record, _) = compile.record("build-script-").ok().flatten()?;
            Some(record.rustc)
        };
        let newest_rustc = read.last().and_then(|(unit, _)| rustc_of(unit));
        let doubt_of = |question: &mut fresh::Question, unit: &Unit| {
            fresh::Package::load(self.root, Some(&features))
                .map_or(Some(ScriptDoubt::Unread(manifest.clone())), |package| {
                    question.doubt(unit, &package)
                })
                .or_else(|| {
                    (newest_rustc.is_some() && rustc_of(unit) != newest_rustc).then(|| {
                        ScriptDoubt::BuiltWith("another rustc than the newest result".to_string())
                    })
                })
        };
        // The newest result of the units that Cargo would build now, or of all when it would build none.
        let chosen_at = read.iter().rposition(|(unit, _)| {
            doubt_of(&mut question, unit).is_none_or(|doubt| !doubt.is_other_unit())
        });
        let at = chosen_at.unwrap_or(read.len() - 1);
        read.truncate(at + 1);
        let (newest_unit, newest) = read.pop().expect("a result");
        let differing: BTreeSet<_> = read
            .iter()
            .flat_map(|(_, other)| {
                let (now, before) = (&newest.printed.settings, &other.printed.settings);
                now.symmetric_difference(before)
            })
            .cloned()
            .collect();
        let doubt = lock_doubt(workspace, self.name, self.version)
            .or_else(|| toolchain_doubt(self.root, &folders.target))
            .or_else(|| doubt_of(&mut question, newest_unit))
            .or_else(|| {
                // An earlier result that says something else is a doubt when nothing says why. The reason
                // can only be that Cargo would not build its unit now (`ScriptDoubt::is_other_unit`): a
                // result that is older than its inputs keeps its unit, and Cargo runs it again with the
                // settings of that unit, which may say something else than the newest result, built with
                // other settings. A result whose script was built before `Cargo.lock` was last written,
                // while the newest was built after, is of a resolution that Cargo has replaced.
                let resolved = changed_at(&workspace.join("Cargo.lock"));
                let built_before = |unit: &Unit| {
                    let compile = unit
                        .built_by()
                        .ok()?
                        .into_iter()
                        .find_map(|number| compiles.get(&number))?;
                    Some(fresh::made_at(compile)? < resolved?)
                };
                read.iter()
                    .any(|(unit, other)| {
                        if other.says_the_same(&newest) {
                            return false;
                        }
                        match doubt_of(&mut question, unit) {
                            Some(doubt) => !doubt.is_other_unit(),
                            None => {
                                built_before(unit) != Some(true)
                                    || built_before(newest_unit) != Some(false)
                            }
                        }
                    })
                    .then_some(ScriptDoubt::Disagrees)
            });
        Ok(ScriptRun {
            settings: newest.printed.settings,
            variables: newest.printed.variables,
            out_dir: newest.out_dir,
            output: newest.output,
            doubt,
            differing,
        })
    }
}

mod fresh;

/// `Cargo.lock` names the version of every package of the workspace. One in the manifest that is not there means
/// that Cargo builds the package as another one, with its build script again (`compute_metadata` of
/// `src/compiler/build_runner/mod.rs` has the version in it).
fn lock_doubt(workspace: &Path, name: &str, version: &str) -> Option<ScriptDoubt> {
    let lock = fresh::workspace_root(workspace).join("Cargo.lock");
    let unread = || Some(ScriptDoubt::Unread(lock.clone()));
    let Ok(text) = std::fs::read_to_string(&lock) else {
        return unread();
    };
    let Ok(parsed) = toml::from_str::<toml::Value>(&text) else {
        return unread();
    };
    let Some(packages) = parsed.get("package").and_then(toml::Value::as_array) else {
        return unread();
    };
    let mut versions = Vec::new();
    for package in packages {
        let Some((package_name, package_version)) = package
            .get("name")
            .and_then(toml::Value::as_str)
            .zip(package.get("version").and_then(toml::Value::as_str))
        else {
            return unread();
        };
        if package_name == name {
            versions.push(package_version);
        }
    }
    // A package with a result and no line in `Cargo.lock` was built from a lock that is not this one.
    Some(if versions.is_empty() {
        ScriptDoubt::ManifestChanged(lock)
    } else if versions.contains(&version) {
        return None;
    } else {
        ScriptDoubt::ManifestChanged(lock)
    })
}

/// The toolchain of the next build in `root` is not that of the last build (`rustc -vV` in `.rustc_info.json`):
/// then every unit is another one (`hash_rustc_version` of `src/compiler/build_runner/compilation_files.rs`), and
/// the script runs again. Rustup chooses the toolchain in this order (`rustup` docs, "Toolchain overrides"):
/// `RUSTUP_TOOLCHAIN`, a directory override of rustup (`[overrides]` in `settings.toml` of its home), the nearest
/// `rust-toolchain.toml` or `rust-toolchain` in `root` or above it, and its default toolchain. What cannot be
/// read, or has a form that is not read here, is a doubt.
fn toolchain_doubt(root: &Path, target: &Path) -> Option<ScriptDoubt> {
    let info = target.join(RUSTC_INFO);
    let unread = |file: &Path| Some(ScriptDoubt::Unread(file.to_path_buf()));
    let Some(said) = Folders {
        build: target.join(PROFILE),
        target: target.to_path_buf(),
    }
    .compiler() else {
        return unread(&info);
    };
    let Some(built) = line_of(&said, "release: ") else {
        return unread(&info);
    };
    let Some(host) = line_of(&said, "host: ") else {
        return unread(&info);
    };
    let rustup = Rustup::of_process(&host);
    let chosen = || -> Result<Option<(String, String)>, ScriptDoubt> {
        if let Some(channel) = rustup.variable() {
            return Ok(Some((
                channel,
                "`RUSTUP_TOOLCHAIN` names {channel}".to_string(),
            )));
        }
        if let Some(channel) = rustup.override_for(root)? {
            return Ok(Some((
                channel,
                "a directory override of rustup names {channel}".to_string(),
            )));
        }
        if let Some((channel, file)) = toolchain_file(root)? {
            return Ok(Some((
                channel,
                format!("`{}` names {{channel}}", file.display()),
            )));
        }
        Ok(rustup.default_toolchain()?.map(|channel| {
            (
                channel,
                "the default toolchain of rustup names {channel}".to_string(),
            )
        }))
    };
    let (channel, said_by) = match chosen() {
        Ok(Some(chosen)) => chosen,
        Ok(None) => return None,
        Err(doubt) => return Some(doubt),
    };
    let version = rustup.version(&channel);
    let same = version
        .as_deref()
        .is_some_and(|version| is_version(&built, version));
    (!same).then(|| {
        let now = match &version {
            Some(version) if version == &channel => String::new(),
            Some(version) => format!(" (now {version})"),
            None => " (a compiler that ploke cannot name)".to_string(),
        };
        ScriptDoubt::BuiltWith(format!(
            "{said_by}, and the last build was with {built}{now}",
            said_by = said_by.replace("{channel}", &channel)
        ))
    })
}

/// What `rust-toolchain.toml` or `rust-toolchain` names for `folder` and all below it: the nearest, and in it the
/// new name before the old one. `Err` when a file cannot be read or has another form.
fn toolchain_file(folder: &Path) -> Result<Option<(String, PathBuf)>, ScriptDoubt> {
    for place in folder.ancestors() {
        for name in ["rust-toolchain.toml", "rust-toolchain"] {
            let file = place.join(name);
            if !file.is_file() {
                continue;
            }
            let unread = || ScriptDoubt::Unread(file.clone());
            let text = std::fs::read_to_string(&file).map_err(|_| unread())?;
            let channel = match name {
                "rust-toolchain.toml" => {
                    #[derive(Deserialize)]
                    struct Toolchain {
                        channel: Option<String>,
                    }
                    #[derive(Deserialize)]
                    struct File {
                        toolchain: Option<Toolchain>,
                    }
                    let parsed: File = toml::from_str(&text).map_err(|_| unread())?;
                    parsed.toolchain.and_then(|toolchain| toolchain.channel)
                }
                _ => Some(text.trim().to_string()),
            };
            let Some(channel) = channel.filter(|channel| !channel.is_empty()) else {
                return Err(ScriptDoubt::Unread(file));
            };
            return Ok(Some((channel, file)));
        }
    }
    Ok(None)
}

/// Whether `built` is the version that `channel` names: `1.101` names every `1.101.x`.
fn is_version(built: &str, channel: &str) -> bool {
    let parts = |version: &str| {
        version
            .split('.')
            .map(str::parse::<u32>)
            .collect::<Vec<_>>()
    };
    let (built, channel) = (parts(built), parts(channel));
    let given = channel.iter().take_while(|part| part.is_ok()).count();
    given > 0
        && given <= built.len()
        && built
            .iter()
            .zip(&channel)
            .take(given)
            .all(|(a, b)| a.is_ok() && a == b)
}

/// What rustup has: the toolchain that the variables of the process name, its directory overrides, its default
/// toolchain, and the versions of the toolchains it installed. Nothing of it when rustup is not there.
struct Rustup {
    home: Option<PathBuf>,
    host: String,
}

impl Rustup {
    fn of_process(host: &str) -> Self {
        let home = std::env::var_os("RUSTUP_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".rustup")));
        Self {
            home,
            host: host.to_string(),
        }
    }

    /// The channel that `RUSTUP_TOOLCHAIN` names, without the host: `1.101.0` in `1.101.0-x86_64-unknown-linux-gnu`.
    fn variable(&self) -> Option<String> {
        let value = std::env::var_os("RUSTUP_TOOLCHAIN")?;
        let value = value.to_string_lossy();
        let value = value
            .strip_suffix(&format!("-{}", self.host))
            .unwrap_or(&value);
        (!value.is_empty()).then(|| value.to_string())
    }

    /// What `[overrides]` in `settings.toml` names for `folder` or the nearest folder above it.
    fn override_for(&self, folder: &Path) -> Result<Option<String>, ScriptDoubt> {
        let settings = self.home.as_ref().map(|home| home.join("settings.toml"));
        let Some(settings) = settings.filter(|settings| settings.is_file()) else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(&settings)
            .map_err(|_| ScriptDoubt::Unread(settings.clone()))?;
        let parsed: toml::Value =
            toml::from_str(&text).map_err(|_| ScriptDoubt::Unread(settings.clone()))?;
        let Some(overrides) = parsed.get("overrides").and_then(toml::Value::as_table) else {
            return Ok(None);
        };
        let folder = real_path(folder);
        let found = overrides
            .iter()
            .filter_map(|(path, channel)| Some((real_path(Path::new(path)), channel.as_str()?)))
            .filter(|(path, _)| folder.starts_with(path))
            .max_by_key(|(path, _)| path.components().count());
        Ok(found.map(|(_, channel)| channel.to_string()))
    }

    /// The toolchain that rustup uses when nothing else names one.
    fn default_toolchain(&self) -> Result<Option<String>, ScriptDoubt> {
        let settings = self.home.as_ref().map(|home| home.join("settings.toml"));
        let Some(settings) = settings.filter(|settings| settings.is_file()) else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(&settings)
            .map_err(|_| ScriptDoubt::Unread(settings.clone()))?;
        let parsed: toml::Value =
            toml::from_str(&text).map_err(|_| ScriptDoubt::Unread(settings.clone()))?;
        let channel = parsed
            .get("default_toolchain")
            .and_then(toml::Value::as_str)
            .map(|channel| {
                channel
                    .strip_suffix(&format!("-{}", self.host))
                    .unwrap_or(channel)
            });
        Ok(channel.map(ToString::to_string))
    }

    /// The version of a channel: a number, or what rustup installed under that name (`multirust-channel-manifest.toml`
    /// in the folder of the toolchain). `None` when it cannot be named.
    fn version(&self, channel: &str) -> Option<String> {
        if !channel.is_empty() && channel.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return Some(channel.to_string());
        }
        let manifest = self
            .home
            .as_ref()?
            .join("toolchains")
            .join(format!("{channel}-{}", self.host))
            .join("lib/rustlib/multirust-channel-manifest.toml");
        let text = std::fs::read_to_string(manifest).ok()?;
        let parsed: toml::Value = toml::from_str(&text).ok()?;
        let version = parsed.get("pkg")?.get("rust")?.get("version")?.as_str()?;
        version.split(' ').next().map(ToString::to_string)
    }
}

pub(crate) fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn real_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.normalize())
}

fn changed_at(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).ok()?.modified().ok()
}

/// Whether a build script with this text can find out if a feature is turned on: by its variable, or by its
/// name in a `cfg`. A text that puts the name of the variable together, or lists all features, can ask for any.
///
/// Not seen: a crate that the script calls and that asks by itself.
fn reads_feature(text: &str, feature: &str) -> bool {
    const PREFIX: &str = "CARGO_FEATURE_";
    let variable = feature.to_uppercase().replace('-', "_");
    let is_part = |c: char| c == '_' || c.is_ascii_alphanumeric();
    let mut asked = text.match_indices(PREFIX).map(|(at, _)| {
        let rest = &text[at + PREFIX.len()..];
        &rest[..rest.find(|c| !is_part(c)).unwrap_or(rest.len())]
    });
    asked.any(|name| name.is_empty() || name.ends_with('_') || name == variable)
        || text.contains(&format!("\"{feature}\""))
        || text.contains("CARGO_CFG_FEATURE")
}

/// What a build script printed for Cargo.
#[derive(Debug, Default)]
struct Printed {
    settings: BTreeSet<Setting>,
    variables: BTreeMap<String, String>,
}

impl Printed {
    fn read(text: &str) -> Self {
        let mut printed = Self::default();
        for line in text.lines() {
            // `cargo:` is the form from before Rust 1.77.
            let line = line
                .strip_prefix("cargo::")
                .or_else(|| line.strip_prefix("cargo:"));
            let Some((key, value)) = line.and_then(|line| line.split_once('=')) else {
                continue;
            };
            let value = value.trim_end();
            match key {
                "rustc-cfg" => {
                    printed.settings.insert(Setting::read(value));
                }
                "rustc-env" => {
                    if let Some((name, value)) = value.split_once('=') {
                        let (name, value) = (name.to_string(), value.to_string());
                        printed.variables.insert(name, value);
                    }
                }
                _ => {}
            }
        }
        printed
    }
}

impl std::fmt::Display for Setting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.value {
            Some(value) => write!(f, "{} = \"{value}\"", self.name),
            None => f.write_str(&self.name),
        }
    }
}

impl Setting {
    /// The argument of `--cfg`.
    fn read(text: &str) -> Self {
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => (name, Some(value.trim().trim_matches('"').to_string())),
            None => (text, None),
        };
        let name = name.trim().to_string();
        Self { name, value }
    }
}

/// An output with what is needed to choose between several.
struct SavedRun {
    printed: Printed,
    out_dir: PathBuf,
    output: PathBuf,
    /// Cargo gives the output the time when the script started.
    when: SystemTime,
}

impl SavedRun {
    /// Whether the rest of the build gets the same from both. The folder is always another one.
    fn says_the_same(&self, other: &Self) -> bool {
        let variables = |run: &Self| -> BTreeMap<String, String> {
            let folder = run.out_dir.to_string_lossy();
            let variables = run.printed.variables.iter();
            variables
                .map(|(name, value)| (name.clone(), value.replace(&*folder, "")))
                .collect()
        };
        self.printed.settings == other.printed.settings && variables(self) == variables(other)
    }
}

/// The build of a build script.
struct ScriptBuild {
    number: u64,
    features: BTreeSet<String>,
    /// The script, then its modules. From the folder of the workspace, if they are inside of it.
    files: Vec<PathBuf>,
}

/// One thing that Cargo has built or run for a package.
#[derive(Clone)]
struct Unit {
    /// The folder with the records.
    records: PathBuf,
    /// The folder with the list of files, if this is the build of a script.
    files: PathBuf,
    /// What the script printed, if this is a run of one.
    output: PathBuf,
    out_dir: PathBuf,
    /// The path that `out_dir` had then. The build folder can have been moved.
    first_out_dir: PathBuf,
}

/// All units of the packages with this name.
fn units_in(profile: &Path, name: &str) -> Vec<Unit> {
    let folders = |folder: PathBuf| std::fs::read_dir(folder).into_iter().flatten().flatten();
    // `build/<name>/<number>/`, with all that belongs to a unit
    let units = folders(profile.join("build").join(name)).map(|unit| {
        let unit = unit.path();
        Unit {
            records: unit.join("fingerprint"),
            files: unit.join("out"),
            output: unit.join("run/stdout"),
            out_dir: unit.join("out"),
            first_out_dir: unit.join("run/root-output"),
        }
    });
    // Before 2026: `.fingerprint/<name>-<number>/` and `build/<name>-<number>/`
    let older = folders(profile.join(".fingerprint")).filter_map(|unit| {
        let folder = unit.file_name();
        let number = folder.to_str()?.strip_prefix(name)?.strip_prefix('-')?;
        let is_number = number.len() == 16 && number.bytes().all(|byte| byte.is_ascii_hexdigit());
        let build = is_number.then(|| profile.join("build").join(&folder))?;
        Some(Unit {
            records: unit.path(),
            output: build.join("output"),
            out_dir: build.join("out"),
            first_out_dir: build.join("root-output"),
            files: build,
        })
    });
    units.chain(older).collect()
}

/// A record of Cargo, as far as it is needed here.
#[derive(Deserialize)]
struct Record {
    /// The hash of the rustc that built it (`hash_rustc_version`).
    #[serde(default)]
    rustc: u64,
    /// A list in the form of `{:?}`, which is one of JSON too.
    features: String,
    /// What this was built with: the package, the name, whether it is public, and the number.
    deps: Vec<(u64, String, bool, u64)>,
    /// The rule that Cargo saved for the unit (`LocalFingerprint` of `src/compiler/fingerprint/mod.rs`).
    /// A Cargo before the one that saved it has an empty list.
    #[serde(default)]
    local: Vec<Local>,
    /// Sorted list of all the features that the package declares, as `{:?}`.
    #[serde(default)]
    declared_features: String,
    /// `RUSTFLAGS` or the `rustflags` of the settings, as they were given to rustc.
    #[serde(default)]
    rustflags: Vec<String>,
}

/// What makes a unit stale for Cargo. The paths that are not read are left out.
#[derive(Deserialize)]
enum Local {
    /// `<seconds>.<nanoseconds>s (<file>)`: a script that named no input, and the newest file of its package then.
    /// Or the version, for a package from the registry or from Git.
    Precalculated(String),
    /// The sources of the build of the script, in the `dep-*` file.
    CheckDepInfo {},
    /// What the script named with `rerun-if-changed`, from the folder of the package.
    RerunIfChanged { paths: Vec<PathBuf> },
    /// What the script named with `rerun-if-env-changed`, and the value of that run.
    RerunIfEnvChanged { var: String, val: Option<String> },
}

fn read_text(file: &Path) -> Result<String, String> {
    std::fs::read_to_string(file).map_err(|error| format!("`{}`: {error}", file.display()))
}

impl Unit {
    /// The record whose name starts like this, and its file.
    fn record(&self, start: &str) -> Result<Option<(Record, PathBuf)>, String> {
        let files = std::fs::read_dir(&self.records).into_iter().flatten();
        let mut files = files.flatten().map(|file| file.path());
        let file = files.find(|file| {
            let name = file.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| name.starts_with(start) && name.ends_with(".json"))
        });
        let Some(file) = file else {
            return Ok(None);
        };
        let record = serde_json::from_str(&read_text(&file)?);
        let record = record.map_err(|error| format!("`{}`: {error}", file.display()))?;
        Ok(Some((record, file)))
    }

    /// The flags for rustc of each record. The run of a script has none.
    fn flags(&self) -> Result<Vec<Vec<String>>, String> {
        let mut found = Vec::new();
        for file in std::fs::read_dir(&self.records).into_iter().flatten() {
            let file = file.map_err(|error| error.to_string())?.path();
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            if name.ends_with(".json") && !name.starts_with("run-build-script-") {
                let record: Record = serde_json::from_str(&read_text(&file)?)
                    .map_err(|error| format!("`{}`: {error}", file.display()))?;
                found.push(record.rustflags);
            }
        }
        Ok(found)
    }

    /// `None` if this is not the build of a build script.
    fn build(&self) -> Result<Option<ScriptBuild>, String> {
        let Some((record, file)) = self.record("build-script-")? else {
            return Ok(None);
        };
        let number = file.with_extension("");
        let text = read_text(&number)?;
        // Its bytes, the lowest one first
        let number = u64::from_str_radix(text.trim(), 16)
            .map_err(|error| format!("`{}`: {error}", number.display()))?
            .swap_bytes();
        let features = serde_json::from_str(&record.features)
            .map_err(|error| format!("`{}`: {error}", file.display()))?;
        let lists = std::fs::read_dir(&self.files).into_iter().flatten();
        let mut lists = lists.flatten().map(|list| list.path());
        let list = lists.find(|list| list.extension().is_some_and(|ext| ext == "d"));
        // The build has failed or was stopped.
        let Some(list) = list else {
            return Ok(None);
        };
        Ok(Some(ScriptBuild {
            number,
            features,
            files: files_of(&read_text(&list)?),
        }))
    }

    /// The numbers of what a run of a script was built with. One is the build of the script.
    fn built_by(&self) -> Result<Vec<u64>, String> {
        let record = self.record("run-build-script-")?;
        let deps = record.map(|(record, _)| record.deps).unwrap_or_default();
        Ok(deps.into_iter().map(|(.., number)| number).collect())
    }

    fn read(&self) -> Result<SavedRun, String> {
        let mut text = read_text(&self.output)?;
        let now = self.out_dir.to_string_lossy();
        if let Ok(then) = std::fs::read_to_string(&self.first_out_dir)
            && !then.is_empty()
            && then != now
        {
            text = text.replace(&then, &now);
        }
        let when = std::fs::metadata(&self.output).and_then(|data| data.modified());
        Ok(SavedRun {
            printed: Printed::read(&text),
            out_dir: self.out_dir.clone(),
            output: self.output.clone(),
            when: when.map_err(|error| format!("`{}`: {error}", self.output.display()))?,
        })
    }
}

/// The files in the first line of a list that rustc wrote: `target: file file`, with `\ ` for a space.
fn files_of(list: &str) -> Vec<PathBuf> {
    let line = list.lines().next().unwrap_or_default();
    let Some((_, files)) = line.split_once(": ") else {
        return Vec::new();
    };
    let files = files.replace("\\ ", "\0");
    let files = files.split_whitespace().map(|file| file.replace('\0', " "));
    files.map(PathBuf::from).collect()
}

/// Where Cargo keeps what it builds.
struct Folders {
    /// `build.build-dir`, which is `build.target-dir` if it is not set.
    build: PathBuf,
    target: PathBuf,
}

impl Folders {
    /// The platform of the compiler. Without `--target`, everything is built for it.
    fn host(&self) -> Option<String> {
        line_of(&self.compiler()?, "host: ")
    }

    /// What `rustc -vV` printed when Cargo last asked it.
    fn compiler(&self) -> Option<String> {
        #[derive(Deserialize)]
        struct Info {
            outputs: HashMap<String, Output>,
        }
        #[derive(Deserialize)]
        struct Output {
            stdout: String,
        }
        [&self.build, &self.target].into_iter().find_map(|folder| {
            let text = std::fs::read_to_string(folder.join(RUSTC_INFO)).ok()?;
            let info: Info = serde_json::from_str(&text).ok()?;
            let mut outputs = info.outputs.into_values().map(|output| output.stdout);
            outputs.find(|text| line_of(text, "rustc ").is_some())
        })
    }
}

/// The rest of the line that starts with `start`.
fn line_of(text: &str, start: &str) -> Option<String> {
    let rest = text.lines().find_map(|line| line.strip_prefix(start));
    rest.map(str::to_string)
}

/// What Cargo keeps in the folder of a build of the answers of rustc.
const RUSTC_INFO: &str = ".rustc_info.json";

/// What `rustc -vV` printed for the last build in `workspace`.
fn said_by_compiler(workspace: &Path) -> Option<String> {
    let folders = CargoSettings::of_process().folders(&absolute(workspace));
    folders.ok()?.compiler()
}

/// The folder of the builds in `workspace`. `None` if the settings of Cargo cannot be read.
pub(crate) fn target_folder(workspace: &Path) -> Option<PathBuf> {
    let folders = CargoSettings::of_process().folders(&absolute(workspace));
    Some(folders.ok()?.target)
}

/// The standard library of the last build in `workspace`, if that was for `target`. The error says why nothing names it.
pub(crate) fn standard_of(workspace: &Path, target: &str) -> Result<StdVersion, UnreadFile> {
    let unread = |path: PathBuf, error: String| UnreadFile {
        path,
        error,
        lost: Lost::StdTypes,
    };
    let folders = CargoSettings::of_process().folders(&absolute(workspace));
    let folders = folders.map_err(|error| unread(workspace.to_path_buf(), error.to_string()))?;
    let file = folders.build.join(RUSTC_INFO);
    let said = folders.compiler().ok_or_else(|| {
        let error = "Nothing says with which Rust this project is built. Any build of it does, such as `cargo check`.";
        unread(file.clone(), error.to_string())
    })?;
    // A rustc that somebody has built by hand can have no commit.
    StdVersion::of_text(&said, Some(target)).map_err(|error| {
        unread(
            file,
            format!("The last build does not name its Rust: {error}"),
        )
    })
}

/// What `--cfg` gives rustc for a package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Given {
    /// Each as it stands after the word: `here`, `kind="a"`.
    pub(crate) cfgs: Vec<String>,
    /// `false` if there can be more.
    pub(crate) is_all: bool,
}

impl Given {
    /// By the flags of Cargo as they are now, and of each build of the package that is still there: nobody knows which of them
    /// comes next. All are known if there is such a build and no flag names a file with more.
    pub(crate) fn find(workspace: &Path, name: &str, triple: &str) -> Self {
        let workspace = &absolute(workspace);
        let mut settings = CargoSettings::of_process();
        let Ok(folders) = settings.folders(workspace) else {
            return Self::default();
        };
        let host = folders.host();
        let host = host.as_deref().unwrap_or(triple);
        let for_host = settings.host_rustflags(host, fresh::cross_built(&folders.target));
        // If they cannot be named, they are those of the target or the ones of `[host]`.
        let for_host = for_host.unwrap_or_else(|_| settings.flags_for(&settings.flags.host, host));
        let now = [settings.target_rustflags(triple), for_host];
        let places = [folders.build.join(triple), folders.build.clone()];
        let units = places
            .iter()
            .flat_map(|folder| units_in(&folder.join(PROFILE), name));
        let built: Result<Vec<_>, _> = units.map(|unit| unit.flags()).collect();
        let mut given = Self {
            cfgs: Vec::new(),
            is_all: built.as_ref().is_ok_and(|built| !built.concat().is_empty()),
        };
        let built = built.unwrap_or_default().into_iter().flatten();
        now.into_iter()
            .chain(built)
            .for_each(|flags| given.add(flags));
        given
    }

    fn add(&mut self, flags: Vec<String>) {
        let mut flags = flags.into_iter();
        while let Some(flag) = flags.next() {
            match flag.strip_prefix("--cfg") {
                Some("") => match flags.next() {
                    Some(cfg) => self.cfgs.push(cfg),
                    None => self.is_all = false,
                },
                Some(rest) if rest.starts_with('=') => self.cfgs.push(rest[1..].to_string()),
                _ if flag.starts_with('@') => self.is_all = false,
                _ => {}
            }
        }
    }
}

/// What `rustc --version` printed for the last build in `workspace`, without the `rustc` in front.
pub(crate) fn compiler_of(workspace: &Path) -> Option<String> {
    line_of(&said_by_compiler(workspace)?, "rustc ")
}

/// The release of Rust that `workspace` is for, such as `1.101.0`: that of the last build. Before the first one, that of a
/// `rust-toolchain` file, if this names an exact release.
pub(crate) fn release_of(workspace: &Path) -> Option<String> {
    match compiler_of(workspace) {
        Some(compiler) => compiler.split(' ').next().map(str::to_string),
        None => pinned_release(&absolute(workspace)),
    }
}

/// What the first `rust-toolchain` file in `folder` or above it asks for. `None` for `stable`, `1.101` and a beta, which can be
/// another release tomorrow, and for a toolchain in a folder.
fn pinned_release(folder: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct ToolchainFile {
        toolchain: Toolchain,
    }
    #[derive(Deserialize)]
    struct Toolchain {
        channel: Option<String>,
    }
    // rustup prefers the old name if both are in one folder.
    let names = ["rust-toolchain", "rust-toolchain.toml"];
    let mut files = folder
        .ancestors()
        .flat_map(|folder| names.map(|name| folder.join(name)));
    let text = std::fs::read_to_string(files.find(|file| file.is_file())?).ok()?;
    // The old form has only the name in it.
    let channel = match toml::from_str::<ToolchainFile>(&text) {
        Ok(file) => file.toolchain.channel?,
        Err(_) => text.trim().to_string(),
    };
    // `1.101.0`, or `1.101.0-x86_64-unknown-linux-gnu`.
    let (release, rest) = channel.split_once('-').unwrap_or((&channel, ""));
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let is_exact = release.split('.').count() == 3 && release.split('.').all(is_number);
    (is_exact && !rest.starts_with("beta")).then(|| release.to_string())
}

/// [`release_of`] this workspace, if it is the one whose macros and derives `ploke_mbe` knows. Those of another one can make
/// something else.
pub(crate) fn known_rustc(workspace: &Path) -> Option<ComparedRustc> {
    ComparedRustc::find(&release_of(workspace)?)
}

/// `$CARGO_HOME`, or `.cargo` in the home folder.
pub(crate) fn cargo_home() -> Option<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")))
}

/// The settings that say where Cargo builds, and which flags rustc gets.
struct CargoSettings {
    home: Option<PathBuf>,
    /// `CARGO_TARGET_DIR`
    target: Option<OsString>,
    /// `CARGO_BUILD_BUILD_DIR`
    build: Option<OsString>,
    /// The `[env]` table of the settings, after the rule of `GlobalContext::env_config`: a variable of the
    /// process counts before one of a file that does not say `force`. A variable of Cargo comes from here
    /// before the process (`GlobalContext::getenv`).
    env: BTreeMap<String, String>,
    flags: FlagSettings,
}

/// What the files of the settings say about the flags of rustc, of every file, the nearest first. Cargo joins the
/// arrays of the files in that order.
#[derive(Default)]
struct FlagSettings {
    /// `[build] rustflags`
    build: Vec<String>,
    /// `[target.<key>.rustflags]`, `key` a triple or `cfg(..)`, in the order of the file.
    target: Vec<(String, Vec<String>)>,
    /// `[host.<key>.rustflags]`, which needs `-Zhost-config`.
    host: Vec<(String, Vec<String>)>,
    /// Whether a file has a `[host]` table: then units of the host take flags from there and from nowhere else
    /// (`host_artifact_uses_only_host_config`).
    host_table: bool,
    /// `[build] target`: `--target` is given.
    target_setting: Option<String>,
}

/// A list of flags in the settings: one string, split at spaces, or an array (`StringList` of Cargo).
struct StringList(Vec<String>);

impl<'de> Deserialize<'de> for StringList {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        match toml::Value::deserialize(deserializer)? {
            toml::Value::String(text) => Ok(Self(
                text.split_whitespace().map(ToString::to_string).collect(),
            )),
            toml::Value::Array(items) => items
                .into_iter()
                .map(|item| {
                    item.as_str()
                        .map(ToString::to_string)
                        .ok_or_else(|| D::Error::custom("a flag is not a string"))
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Self),
            _ => Err(D::Error::custom(
                "rustflags is neither a string nor an array",
            )),
        }
    }
}

/// `.cargo/config.toml`
#[derive(Default, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    build: ConfigOfBuild,
    #[serde(default)]
    env: BTreeMap<String, toml::Value>,
    #[serde(default)]
    target: BTreeMap<String, ConfigOfTarget>,
    #[serde(default)]
    host: Option<BTreeMap<String, ConfigOfTarget>>,
}

#[derive(Default, Deserialize)]
struct ConfigOfTarget {
    #[serde(default)]
    rustflags: Option<StringList>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct ConfigOfBuild {
    target_dir: Option<String>,
    build_dir: Option<String>,
    target: Option<String>,
    rustflags: Option<StringList>,
}

/// Where Cargo looks for its settings, the nearest place first. The first file of a place counts if both are there.
pub(crate) fn config_files(
    workspace: &Path,
    home: Option<&Path>,
) -> impl Iterator<Item = [PathBuf; 2]> {
    let places = workspace.ancestors().map(|folder| folder.join(".cargo"));
    let places = places.chain(home.map(Path::to_path_buf));
    places.map(|place| ["config", "config.toml"].map(|name| place.join(name)))
}

impl CargoSettings {
    fn of_process() -> Self {
        let variable = |name| std::env::var_os(name).filter(|value| !value.is_empty());
        Self {
            home: cargo_home(),
            target: variable("CARGO_TARGET_DIR").or_else(|| variable("CARGO_BUILD_TARGET_DIR")),
            build: variable("CARGO_BUILD_BUILD_DIR"),
            env: BTreeMap::new(),
            flags: FlagSettings::default(),
        }
    }

    /// A variable of Cargo: `[env]` of the settings first, then the process (`GlobalContext::getenv`).
    fn getenv(&self, name: &str) -> Option<OsString> {
        self.env
            .get(name)
            .map(|value| OsString::from(value.as_str()))
            .or_else(|| std::env::var_os(name))
            .filter(|value| !value.is_empty())
    }

    /// The flags that Cargo gives rustc for a unit of the host, as they are now (`extra_args` of
    /// `src/core/compiler/build_context/target_info.rs`): a script and what it is built with are units of the
    /// host. Without `--target`, the host is the target, and the flags come from `CARGO_ENCODED_RUSTFLAGS` or
    /// `RUSTFLAGS`, else from `[target.<triple>]` and `[target.'cfg(..)']` with `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`,
    /// else from `[build] rustflags` with `CARGO_BUILD_RUSTFLAGS`. With `--target`, or with a `[host]` table,
    /// units of the host get `[host.*]` only. `Err` says why the flags cannot be named.
    fn target_rustflags(&self, triple: &str) -> Vec<String> {
        let spaces = |value: OsString| {
            value
                .to_string_lossy()
                .split(' ')
                .map(str::trim)
                .filter(|flag| !flag.is_empty())
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        };
        if let Some(encoded) = self.getenv("CARGO_ENCODED_RUSTFLAGS") {
            return encoded
                .to_string_lossy()
                .split('\x1f')
                .filter(|flag| !flag.is_empty())
                .map(ToString::to_string)
                .collect();
        }
        if let Some(flags) = self.getenv("RUSTFLAGS") {
            return spaces(flags);
        }
        let name = format!("CARGO_TARGET_{triple}_RUSTFLAGS")
            .to_uppercase()
            .replace('-', "_");
        if let Some(flags) = self.getenv(&name) {
            return spaces(flags);
        }
        let target = self.flags_for(&self.flags.target, triple);
        if !target.is_empty() {
            return target;
        }
        if let Some(flags) = self.getenv("CARGO_BUILD_RUSTFLAGS") {
            return spaces(flags);
        }
        self.flags.build.clone()
    }

    fn host_rustflags(&self, triple: &str, cross_built: bool) -> Result<Vec<String>, String> {
        let host = self.flags_for(&self.flags.host, triple);
        let with_target = self.flags.target_setting.clone().or_else(|| {
            self.getenv("CARGO_BUILD_TARGET")
                .map(|value| value.to_string_lossy().into_owned())
        });
        if self.flags.host_table || with_target.is_some() {
            return Ok(host);
        }
        // Whether the last builds gave `--target` is not written down: a folder of a target says that some did.
        // When both ways give the same flags, the question is moot.
        let full = self.target_rustflags(triple);
        if cross_built && full != host {
            return Err(format!(
                "rustc gets {} for a unit of the host without `--target` and {} with it, and a build with `--target` is in `target/`",
                fresh::list(&full),
                fresh::list(&host)
            ));
        }
        Ok(full)
    }

    /// The flags of `[target.<triple>]` first, then those of the `[target.'cfg(..)']` tables that count for the
    /// triple (`rustflags_from_target`), in the order of the files.
    fn flags_for(&self, tables: &[(String, Vec<String>)], triple: &str) -> Vec<String> {
        let of_triple = tables.iter().filter(|(key, _)| key == triple);
        let of_cfg = tables.iter().filter(|(key, _)| {
            key.starts_with("cfg(") && ActiveCfg::has_table(key).unwrap_or(true)
        });
        of_triple
            .chain(of_cfg)
            .flat_map(|(_, flags)| flags.iter().cloned())
            .collect()
    }

    /// Variables come before files, and a file nearer to the workspace before one further up.
    fn folders(&mut self, workspace: &Path) -> Result<Folders, GapCause> {
        let mut target = self.target.as_ref().map(|path| workspace.join(path));
        let mut build = self.build.as_ref().map(|path| workspace.join(path));
        let mut env = BTreeMap::new();
        let mut per_file = Vec::new();
        for files in config_files(workspace, self.home.as_deref()) {
            let Some(file) = files.into_iter().find(|file| file.is_file()) else {
                continue;
            };
            let place = file.parent().unwrap_or(&file);
            let text = read_text(&file).map_err(GapCause::Records)?;
            let config: ConfigFile = toml::from_str(&text)
                .map_err(|error| GapCause::Records(format!("`{}`: {error}", file.display())))?;
            // Paths start at the folder that has `.cargo`.
            let base = place.parent().unwrap_or(place);
            let path = |path: Option<String>| path.map(|path| base.join(path));
            target = target.or_else(|| path(config.build.target_dir));
            build = build.or_else(|| path(config.build.build_dir));
            let mut flags = FlagSettings {
                target_setting: config.build.target,
                ..FlagSettings::default()
            };
            flags
                .build
                .extend(config.build.rustflags.into_iter().flat_map(|list| list.0));
            flags.target.extend(
                config
                    .target
                    .into_iter()
                    .filter_map(|(key, table)| table.rustflags.map(|flags| (key, flags.0))),
            );
            if let Some(host) = config.host {
                flags.host_table = true;
                flags.host.extend(
                    host.into_iter()
                        .filter_map(|(key, table)| table.rustflags.map(|flags| (key, flags.0))),
                );
            }
            per_file.push(flags);
            for (key, value) in config.env {
                // `{ value = "...", force = true, relative = true }` or the value alone. As in Cargo, which
                // stops at a value that is not a string: a build is not possible then.
                let is_set = |name| value.get(name).and_then(toml::Value::as_bool) == Some(true);
                let text = match &value {
                    toml::Value::String(text) => Some(text.as_str()),
                    toml::Value::Table(_) => value.get("value").and_then(toml::Value::as_str),
                    _ => None,
                };
                let Some(text) = text else {
                    return Err(GapCause::Records(format!(
                        "`{}`: `[env] {key}` is not a string",
                        file.display()
                    )));
                };
                let text = match is_set("relative") {
                    true => base.join(text).to_string_lossy().into_owned(),
                    false => text.to_string(),
                };
                // A file nearer to the workspace comes first, and counts.
                env.entry(key).or_insert((text, is_set("force")));
            }
        }
        // As `GlobalContext::env_config` of Cargo: a variable of the process counts before one of a file that does not say `force`.
        env.retain(|key, (_, is_forced)| *is_forced || std::env::var_os(key).is_none());
        self.env = env
            .into_iter()
            .map(|(key, (text, _))| (key, text))
            .collect();
        // Cargo joins the arrays of the files, the one furthest away first; a value that is not an array is
        // that of the file nearest to the workspace.
        let flags = &mut self.flags;
        *flags = FlagSettings::default();
        flags.target_setting = per_file.iter().find_map(|file| file.target_setting.clone());
        for file in per_file.iter().rev() {
            flags.build.extend(file.build.iter().cloned());
            flags.target.extend(file.target.iter().cloned());
            flags.host.extend(file.host.iter().cloned());
            flags.host_table |= file.host_table;
        }
        let target = target.unwrap_or_else(|| workspace.join("target"));
        let build = match build {
            Some(build) => self.filled_in(&build, workspace)?,
            None => target.clone(),
        };
        Ok(Folders { build, target })
    }

    /// `build.build-dir` can have names of other folders in it.
    fn filled_in(&self, path: &Path, workspace: &Path) -> Result<PathBuf, GapCause> {
        let text = path.to_string_lossy();
        // `base.join("{workspace-root}/x")` has the base in front.
        let start = text.find('{').filter(|_| text.contains("/{"));
        let mut filled = start.map_or(&*text, |start| &text[start..]).to_string();
        filled = filled.replace("{workspace-root}", &workspace.to_string_lossy());
        if let Some(home) = &self.home {
            filled = filled.replace("{cargo-cache-home}", &home.to_string_lossy());
        }
        match filled.contains('{') {
            true => Err(GapCause::BuildFolder(text.into_owned())),
            false => Ok(PathBuf::from(filled)),
        }
    }
}
