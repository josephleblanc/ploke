//! Brings the sources of a commit out of the checkout, and builds the driver against them.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Instant, SystemTime};

use cargo_metadata::{Artifact, Message, MetadataCommand, diagnostic::DiagnosticLevel};
use itertools::Itertools;
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use super::{PerfError, file_error, run};

/// Free disk, in bytes, below which no build is started.
pub const DISK_NEEDED: u64 = 4_000_000_000;

/// The environment of programs that are built to count. The compiler's runtime writes its counters
/// to a file at the end, which nobody reads. With one thread in ploke's parallel loops no count
/// is lost, as the counters of the compiler are not safe to share.
pub const COUNTING: [(&str, &str); 2] = [
    ("LLVM_PROFILE_FILE", "/dev/null"),
    ("RAYON_NUM_THREADS", "1"),
];

/// Drivers kept for later runs. Each is more than 100 MB.
const KEPT: usize = 12;

/// What a driver measures. Counting costs time, so a commit gets a driver for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Counts,
    Times,
}

impl Purpose {
    /// The folder with the sources and the build. Cargo builds again what changed since the last
    /// build there, so the two may not share one.
    fn folder(self) -> &'static str {
        match self {
            Self::Counts => "counts",
            Self::Times => "times",
        }
    }
}

/// The folder where everything is built and run.
pub struct Workshop {
    home: PathBuf,
    checkout: PathBuf,
    /// Cargo's folder of unpacked packages.
    pub registry: PathBuf,
    /// The version of Cozo in the checkout, for which the patch was made.
    cozo: String,
    /// What `rustc -vV` says.
    pub compiler: String,
    /// Held until the end, since all runs use the same folders.
    _lock: File,
}

/// The sources of a commit, unpacked.
#[derive(Clone)]
pub struct Source {
    pub name: String,
    /// The full hash, or `files` for the files as they are now.
    pub commit: String,
    /// Empty for the files as they are now, like the subject.
    pub date: String,
    pub subject: String,
    folder: PathBuf,
}

impl Workshop {
    pub fn open() -> Result<Self, PerfError> {
        let checkout = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("xtask is a folder of the checkout")
            .to_path_buf();
        let user = std::env::home_dir().ok_or_else(|| PerfError::Format {
            path: "$HOME".into(),
            message: "not set".to_string(),
        })?;
        let home = user.join(".cache/ploke-perf");
        fs::create_dir_all(&home).map_err(file_error(&home))?;
        let home = home.canonicalize().map_err(file_error(&home))?;
        let lock_path = home.join("lock");
        let lock = File::create(&lock_path).map_err(file_error(&lock_path))?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => PerfError::Busy(lock_path),
            TryLockError::Error(source) => file_error(&lock_path)(source),
        })?;

        let manifest = checkout.join("Cargo.toml");
        let compiler = run(Command::new("rustc").arg("-vV"))?.stdout;
        let compiler = String::from_utf8_lossy(&compiler).into_owned();
        let host = compiler
            .lines()
            .find_map(|line| line.strip_prefix("host: "));
        let host = host.ok_or_else(|| PerfError::Format {
            path: "rustc -vV".into(),
            message: compiler.clone(),
        })?;
        // Packages for other platforms need not be in the cache.
        let options = ["--offline", "--locked", "--filter-platform", host];
        let metadata = MetadataCommand::new()
            .manifest_path(&manifest)
            .other_options(options.map(String::from))
            .exec()
            .map_err(|error| PerfError::Program {
                command: "cargo metadata".to_string(),
                message: error.to_string(),
            })?;
        let cozo = metadata.packages.iter().find(|p| p.name.as_str() == "cozo");
        let cozo = cozo.expect("xtask itself depends on Cozo");
        let registry = cozo.manifest_path.ancestors().nth(2);
        let registry = registry.expect("a package is in a folder of the registry");
        Ok(Self {
            registry: registry.into(),
            cozo: cozo.version.to_string(),
            compiler,
            home,
            checkout,
            _lock: lock,
        })
    }

    /// The sources of the named commits, from `archive` where it has them, else from git here.
    pub fn sources(
        &self,
        names: &[String],
        archive: Option<&Path>,
    ) -> Result<Vec<Source>, PerfError> {
        let folder = self.home.join("commits");
        empty(&folder)?;
        let mut known = BTreeMap::new();
        if let Some(archive) = archive {
            known = unpack(archive, &folder.join("given"))?;
        }
        let missing = names.iter().filter(|name| !known.contains_key(*name));
        let missing: Vec<&String> = missing.unique().collect();
        if !missing.is_empty() {
            for name in missing.iter().filter(|name| *name != &".") {
                self.expect_commit(name)?;
            }
            let archive = folder.join("found.tar.xz");
            let script = self.checkout.join("xtask/perf/export.sh");
            run(Command::new(script).arg(&archive).args(&missing))?;
            known.extend(unpack(&archive, &folder.join("found"))?);
        }
        Ok(names.iter().map(|name| known[name].clone()).collect())
    }

    fn expect_commit(&self, name: &str) -> Result<(), PerfError> {
        let commit = format!("{name}^{{commit}}");
        let git = ["rev-parse", "--verify", "--end-of-options", &commit];
        match run(Command::new("git").current_dir(&self.checkout).args(git)) {
            Err(PerfError::Program { message, .. }) => Err(PerfError::UnknownCommit {
                name: name.to_string(),
                message,
            }),
            other => other.map(drop),
        }
    }

    /// The patch, the sources of the driver and the compiler. Counts are only comparable with the
    /// same ones.
    pub fn tool_hash(&self) -> Result<String, PerfError> {
        let perf = self.checkout.join("xtask/perf");
        let mut hash = Sha256::new();
        hash.update(tree_hash(&perf.join("driver"))?);
        hash.update(read(&perf.join("cozo-counts.patch"))?);
        hash.update(&self.compiler);
        Ok(format!("{:x}", hash.finalize()))
    }

    /// The driver for these sources. Kept from an earlier run if nothing it is made of changed.
    pub fn driver(&self, source: &Source, purpose: Purpose) -> Result<PathBuf, PerfError> {
        let mut key = Sha256::new();
        key.update(tree_hash(&source.folder)?);
        key.update(self.tool_hash()?);
        key.update(purpose.folder());
        let bin = self.home.join("bin");
        fs::create_dir_all(&bin).map_err(file_error(&bin))?;
        let kept = bin.join(format!("{:x}", key.finalize()));
        if kept.is_file() {
            // The time says when it was last used.
            let file = File::open(&kept).and_then(|file| file.set_modified(SystemTime::now()));
            file.map_err(file_error(&kept))?;
            return Ok(kept);
        }
        forget_oldest(&bin, KEPT - 1)?;

        let free = self.free_disk()?;
        if free < DISK_NEEDED {
            return Err(PerfError::DiskFull { free });
        }
        println!("building the driver for {} ({purpose:?})", source.name);
        let home = self.home.join(purpose.folder());
        fs::create_dir_all(&home).map_err(file_error(&home))?;
        let start = Instant::now();
        // What changed is known only against sources that were built. Without that, start over.
        let unbuilt = home.join("unbuilt");
        if unbuilt.exists() {
            for folder in ["src", "cozo", "driver"] {
                empty(&home.join(folder))?;
            }
        }
        write(&unbuilt, b"")?;
        let changed = self.lay_out(source, &home)?;
        let program = self.compile(source, &changed, &home, purpose)?;
        fs::remove_file(&unbuilt).map_err(file_error(&unbuilt))?;
        if purpose == Purpose::Counts {
            // A driver whose counters are wrong is not kept, so it is never measured with.
            let mut check = Command::new(&program);
            check.arg("check").env_clear().envs(COUNTING);
            let check = run(&mut check)?;
            print!("{}", String::from_utf8_lossy(&check.stdout));
        }
        let unfinished = kept.with_extension("new");
        fs::copy(&program, &unfinished).map_err(file_error(&program))?;
        fs::rename(&unfinished, &kept).map_err(file_error(&unfinished))?;
        println!(
            "built in {} s, {:.1} GB of disk used\n",
            start.elapsed().as_secs(),
            (free as f64 - self.free_disk()? as f64) / 1e9
        );
        Ok(kept)
    }

    /// Puts the commit in `src`, the patched Cozo in `cozo` and the package of the driver in
    /// `driver`. Returns the files of all three whose content is new.
    fn lay_out(&self, source: &Source, home: &Path) -> Result<BTreeSet<PathBuf>, PerfError> {
        let lock = self.expect_cozo(source)?;
        let mut changed = copy_changes(&source.folder, &home.join("src"))?;

        let original = self.registry.join(format!("cozo-{}", self.cozo));
        let patched = home.join("cozo-patched");
        empty(&patched)?;
        copy_changes(&original, &patched)?;
        run(Command::new("patch")
            .args(["--strip=1", "--fuzz=0", "--batch", "--input"])
            .arg(self.checkout.join("xtask/perf/cozo-counts.patch"))
            .current_dir(&patched))?;
        changed.extend(copy_changes(&patched, &home.join("cozo"))?);

        let template = self.checkout.join("xtask/perf/driver");
        let package = home.join("driver");
        changed.extend(copy_changes(&template.join("src"), &package.join("src"))?);
        let commit = table(&source.folder.join("Cargo.toml"))?;
        let mut manifest = table(&template.join("Cargo.toml"))?;
        if let Some(profile) = commit.get("profile") {
            manifest.insert("profile".to_string(), profile.clone());
        }
        let patches = |manifest: &toml::Table| {
            let registry = manifest.get("patch")?.get("crates-io")?;
            registry.as_table().cloned()
        };
        let mut all = patches(&commit).unwrap_or_default();
        all.extend(patches(&manifest).expect("the driver patches Cozo"));
        let all = toml::Table::from_iter([("crates-io".to_string(), all.into())]);
        manifest.insert("patch".to_string(), all.into());
        write(&package.join("Cargo.toml"), manifest.to_string().as_bytes())?;
        write(&package.join("Cargo.lock"), &lock)?;
        Ok(changed)
    }

    /// The lock file of the commit, if it has the Cozo that the patch is for.
    fn expect_cozo(&self, source: &Source) -> Result<Vec<u8>, PerfError> {
        let path = source.folder.join("Cargo.lock");
        let lock = table(&path)?;
        let packages = lock.get("package").and_then(|list| list.as_array());
        let cozo = packages.into_iter().flatten().find_map(|package| {
            let name = package.get("name")?.as_str()?;
            (name == "cozo").then(|| package.get("version")?.as_str())?
        });
        let locked = cozo.ok_or_else(|| PerfError::Format {
            path: path.clone(),
            message: "no version of Cozo".to_string(),
        })?;
        if locked != self.cozo {
            return Err(PerfError::CozoVersion {
                name: source.name.clone(),
                locked: locked.to_string(),
                patched: self.cozo.clone(),
            });
        }
        read(&path)
    }

    fn compile(
        &self,
        source: &Source,
        changed: &BTreeSet<PathBuf>,
        home: &Path,
        purpose: Purpose,
    ) -> Result<PathBuf, PerfError> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        // The folder decides which `.cargo/config.toml` holds: the user's, not the checkout's.
        let mut build = Command::new(cargo);
        build
            .args(["build", "--release", "--offline", "--message-format=json"])
            .current_dir(home.join("driver"))
            .env("CARGO_TARGET_DIR", home.join("build"));
        if purpose == Purpose::Counts {
            let flags = "build.rustflags=['-Cinstrument-coverage']";
            build.args(["--features=counting", "--config", flags]);
            // Build scripts and macros are instrumented too, and would write files.
            build.env("LLVM_PROFILE_FILE", "/dev/null");
        }
        let output = build.output().map_err(file_error(Path::new("cargo")))?;
        let mut errors = String::new();
        let mut program = None;
        for message in Message::parse_stream(&output.stdout[..]) {
            match message.map_err(file_error(Path::new("the messages of cargo")))? {
                Message::CompilerMessage(m) if m.message.level == DiagnosticLevel::Error => {
                    errors += &m.message.rendered.unwrap_or(m.message.message);
                }
                Message::CompilerArtifact(artifact) => {
                    // The packages of the registry never change.
                    if artifact.fresh && artifact.manifest_path.starts_with(home) {
                        expect_unchanged(&artifact, changed)?;
                    }
                    program = artifact.executable.or(program);
                }
                _ => {}
            }
        }
        if !output.status.success() {
            let written = String::from_utf8_lossy(&output.stderr);
            let last = written.lines().rev().take(20).collect_vec();
            errors += &last.into_iter().rev().join("\n");
            return Err(PerfError::CannotMeasure {
                name: source.name.clone(),
                message: errors,
            });
        }
        let program = program.ok_or_else(|| PerfError::Format {
            path: "the messages of cargo".into(),
            message: "no program was built".to_string(),
        })?;
        Ok(program.into())
    }

    fn free_disk(&self) -> Result<u64, PerfError> {
        let df = ["--output=avail", "--block-size=1"];
        let output = run(Command::new("df").args(df).arg(&self.home))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let free = text
            .lines()
            .nth(1)
            .and_then(|line| line.trim().parse().ok());
        free.ok_or(PerfError::Format {
            path: "df".into(),
            message: text,
        })
    }

    /// Where the package is put for a run. The paths are equally long, as they may show in the
    /// counts.
    pub fn run_folder(&self, place: usize) -> PathBuf {
        self.home.join(format!("run/{place:03}"))
    }
}

/// Deletes the drivers that were not used for the longest time, so that `count` are left.
fn forget_oldest(bin: &Path, count: usize) -> Result<(), PerfError> {
    let failed = || file_error(bin);
    let mut drivers = Vec::new();
    for entry in fs::read_dir(bin).map_err(failed())? {
        let entry = entry.map_err(failed())?;
        let used = entry.metadata().and_then(|data| data.modified());
        drivers.push((used.map_err(failed())?, entry.path()));
    }
    drivers.sort_unstable();
    let surplus = drivers.len().saturating_sub(count);
    for (_, driver) in &drivers[..surplus] {
        fs::remove_file(driver).map_err(file_error(driver))?;
    }
    Ok(())
}

/// Fails if cargo reused a build although a source file it was made from is new. The compiler
/// lists those files in a `.d` file beside its result, in the form of a makefile.
fn expect_unchanged(artifact: &Artifact, changed: &BTreeSet<PathBuf>) -> Result<(), PerfError> {
    for built in &artifact.filenames {
        let name = built.file_stem().expect("a file has a name");
        let list = built.with_file_name(format!("{}.d", name.strip_prefix("lib").unwrap_or(name)));
        let list = list.as_std_path();
        let text = fs::read_to_string(list).map_err(file_error(list))?;
        let text = text.replace("\\ ", "\0");
        let rules = text.lines().filter(|line| !line.starts_with('#'));
        let sources = rules.filter_map(|line| line.split_once(": "));
        for source in sources.flat_map(|(_, sources)| sources.split(' ')) {
            let file = PathBuf::from(source.replace('\0', " "));
            // The path may contain `..`. A file that is gone has made cargo build again.
            let file = file.canonicalize().map_err(file_error(&file))?;
            if changed.contains(&file) {
                return Err(PerfError::StaleBuild {
                    package: artifact.package_id.to_string(),
                    file,
                });
            }
        }
    }
    Ok(())
}

/// Unpacks what `export.sh` wrote. Returns the commit of each name.
fn unpack(archive: &Path, folder: &Path) -> Result<BTreeMap<String, Source>, PerfError> {
    empty(folder)?;
    run(Command::new("tar")
        .args(["--extract", "--xz", "--file"])
        .arg(archive)
        .arg("--directory")
        .arg(folder))?;
    let path = folder.join("names");
    let names = fs::read_to_string(&path).map_err(file_error(&path))?;
    let names = names.lines().map(|line| {
        let [commit, name, date, subject] = line.splitn(4, '\t').collect_vec()[..] else {
            return Err(PerfError::Format {
                path: path.clone(),
                message: format!("no commit, name, date and subject in {line:?}"),
            });
        };
        let source = Source {
            name: name.to_string(),
            commit: commit.to_string(),
            date: date.to_string(),
            subject: subject.to_string(),
            folder: folder.join(commit),
        };
        Ok((name.to_string(), source))
    });
    names.collect()
}

/// Makes `to` equal to `from`. A file that has the same content already is not touched, so that
/// cargo rebuilds what changed and nothing else. Returns the paths of the files it wrote.
pub fn copy_changes(from: &Path, to: &Path) -> Result<BTreeSet<PathBuf>, PerfError> {
    fs::create_dir_all(to).map_err(file_error(to))?;
    let wanted = files(from)?;
    for extra in files(to)?.difference(&wanted) {
        let extra = to.join(extra);
        fs::remove_file(&extra).map_err(file_error(&extra))?;
    }
    let mut written = BTreeSet::new();
    for file in wanted {
        let content = read(&from.join(&file))?;
        let target = to.join(&file);
        if !target.is_file() || read(&target)? != content {
            write(&target, &content)?;
            written.insert(target);
        }
    }
    Ok(written)
}

/// A hash of the names and contents of all files in a folder.
pub fn tree_hash(folder: &Path) -> Result<String, PerfError> {
    let mut hash = Sha256::new();
    for file in files(folder)? {
        let content = read(&folder.join(&file))?;
        hash.update(file.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(content.len().to_le_bytes());
        hash.update(content);
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// The files in a folder and the folders inside it, relative to it.
fn files(folder: &Path) -> Result<BTreeSet<PathBuf>, PerfError> {
    let mut files = BTreeSet::new();
    for entry in WalkDir::new(folder) {
        let entry = entry.map_err(|error| PerfError::File {
            path: folder.to_path_buf(),
            source: error.into(),
        })?;
        if !entry.file_type().is_dir() {
            let file = entry.path().strip_prefix(folder);
            files.insert(file.expect("found inside the folder").to_path_buf());
        }
    }
    Ok(files)
}

fn empty(folder: &Path) -> Result<(), PerfError> {
    if folder.exists() {
        fs::remove_dir_all(folder).map_err(file_error(folder))?;
    }
    fs::create_dir_all(folder).map_err(file_error(folder))
}

fn table(path: &Path) -> Result<toml::Table, PerfError> {
    let text = fs::read_to_string(path).map_err(file_error(path))?;
    text.parse().map_err(|error| PerfError::Format {
        path: path.to_path_buf(),
        message: format!("{error}"),
    })
}

fn read(path: &Path) -> Result<Vec<u8>, PerfError> {
    fs::read(path).map_err(file_error(path))
}

fn write(path: &Path, content: &[u8]) -> Result<(), PerfError> {
    let folder = path.parent().expect("a file is in a folder");
    fs::create_dir_all(folder).map_err(file_error(folder))?;
    fs::write(path, content).map_err(file_error(path))
}
