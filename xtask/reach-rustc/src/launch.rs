//! The command line: makes a standard library with all its code, lets Cargo compile, and starts the judge.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use crate::compiler::{
    CAUSES, LIBRARY, LISTS, NEXT, OUT, PROGRAM, PROTECTED, RECORDS, ROLE, RUNS_NOW, STORES, SYSROOT,
};

const USAGE: &str = "Usage: reach-rustc <folder> --package <package> --bin <program> [--target-dir <folder>] [--unprotected] [--causes]
       reach-rustc --programs [name..]

  <folder>       a workspace. Its program is compiled as `cargo check` does, and judged
  --target-dir   where all of it is kept. `target/reach-rustc` in the workspace if it is left out
  --unprotected  as if `protected.txt` were empty
  --causes       counts for each end how many functions can reach it. Slow
  --programs     judges the small programs in `tests/rustc_reach`, whose answers rustc has given

It only reports. Its answers are in `<target-dir>/answers`: `report.txt`, and `pieces.txt` with one line for each function.";

pub struct Request {
    pub folder: PathBuf,
    pub package: String,
    pub bin: String,
    pub target_dir: PathBuf,
    /// The list of protected code, if it counts.
    pub protected: Option<PathBuf>,
    pub with_causes: bool,
}

/// The files of this repository.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the folder of ploke")
}

fn failed(what: impl std::fmt::Display) -> impl FnOnce(std::io::Error) -> String {
    move |error| format!("{what}: {error}")
}

fn said(command: &mut Command) -> Result<String, String> {
    let output = command
        .stderr(Stdio::inherit())
        .output()
        .map_err(failed(format!("{command:?}")))?;
    match output.status.success() {
        true => String::from_utf8(output.stdout).map_err(|error| error.to_string()),
        false => Err(format!("{command:?}: {}", output.status)),
    }
}

/// The toolchain that this program was built with. Another one has other insides.
pub struct Toolchain {
    sysroot: PathBuf,
    host: String,
}

impl Toolchain {
    pub fn find() -> Result<Self, String> {
        let own = root().join("xtask/reach-rustc");
        let sysroot = said(
            Command::new("rustc")
                .args(["--print", "sysroot"])
                .current_dir(&own),
        )?;
        let version = said(Command::new("rustc").arg("-vV").current_dir(&own))?;
        let host = version
            .lines()
            .find_map(|line| line.strip_prefix("host: "))
            .ok_or("rustc names no host")?;
        Ok(Self {
            sysroot: sysroot.trim().into(),
            host: host.into(),
        })
    }

    fn cargo(&self) -> Command {
        let mut cargo = Command::new(self.sysroot.join("bin/cargo"));
        // What is set outside must not choose other code or another compiler.
        for name in [
            "RUSTFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "RUSTC_BOOTSTRAP",
            "RUSTUP_TOOLCHAIN",
        ] {
            cargo.env_remove(name);
        }
        for (name, _) in std::env::vars().filter(|(name, _)| name.starts_with("REACH_")) {
            cargo.env_remove(name);
        }
        cargo
            .env("RUSTC", self.sysroot.join("bin/rustc"))
            .env("LD_LIBRARY_PATH", self.sysroot.join("lib"));
        cargo
    }

    /// Compiles `std` from the source of this toolchain, with the code of each function in it. The one that comes with Rust has only
    /// that of generic and small ones.
    fn library(&self, folder: &Path) -> Result<PathBuf, String> {
        let own = std::env::current_exe().map_err(failed("this program"))?;
        let made = folder.join("sysroot");
        let libraries = made.join("lib/rustlib").join(&self.host).join("lib");
        // Another version of this program can read more.
        let stamp = made.join("made-by");
        let of = std::fs::metadata(&own)
            .and_then(|data| data.modified())
            .map_err(failed("this program"))?;
        let of = format!("{} {of:?}", self.sysroot.display());
        if std::fs::read_to_string(&stamp).is_ok_and(|text| text == of) {
            return Ok(made);
        }
        eprintln!("Reading the standard library");
        let source = self.sysroot.join("lib/rustlib/src/rust/library");
        let target = folder.join("library");
        let _ = std::fs::remove_dir_all(&target);
        let _ = std::fs::remove_dir_all(&made);
        let mut cargo = self.cargo();
        // The features and flags of the library that is shipped (`config.toml` of a release). Overflow checks are off there.
        cargo
            .args(["check", "--release", "--offline", "--locked", "--quiet", "--target", &self.host])
            .args(["--features", "panic-unwind backtrace"])
            .arg("--manifest-path")
            .arg(source.join("sysroot/Cargo.toml"))
            // Its own `.cargo/config.toml` there takes the packages from the folder beside it, so nothing is loaded.
            .current_dir(&source)
            .env("CARGO_TARGET_DIR", &target)
            .env("RUSTC_WRAPPER", &own)
            .env("RUSTC_BOOTSTRAP", "1")
            .env("RUSTFLAGS", "-Zforce-unstable-if-unmarked -Cdebug-assertions=off -Coverflow-checks=off --cap-lints=allow")
            .env(ROLE, "compile");
        said(&mut cargo)?;
        std::fs::create_dir_all(&libraries).map_err(failed(libraries.display()))?;
        let built = target.join(&self.host).join("release");
        let mut count = 0;
        for file in files(&built)? {
            if file.extension().is_some_and(|end| end == "rmeta") {
                std::fs::copy(&file, libraries.join(file.file_name().expect("a file")))
                    .map_err(failed(file.display()))?;
                count += 1;
            }
        }
        if count == 0 {
            return Err("the standard library came out empty".into());
        }
        std::fs::write(&stamp, of).map_err(failed(stamp.display()))?;
        Ok(made)
    }
}

fn files(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(failed(folder.display()))? {
        let path = entry.map_err(failed(folder.display()))?.path();
        match path.is_dir() {
            true => all.extend(files(&path)?),
            false => all.push(path),
        }
    }
    Ok(all)
}

/// Where Cargo keeps what it loads from a registry or from Git.
fn stores() -> Result<String, String> {
    let home = match (std::env::var_os("CARGO_HOME"), std::env::var_os("HOME")) {
        (Some(home), _) => PathBuf::from(home),
        (None, Some(home)) => PathBuf::from(home).join(".cargo"),
        (None, None) => return Err("neither CARGO_HOME nor HOME is set".into()),
    };
    Ok(["registry/src", "git/checkouts"]
        .map(|folder| home.join(folder).display().to_string())
        .join("\n"))
}

/// Those of our packages that run while the program is compiled, from Cargo's own account: build scripts, macros, and libraries that these use.
/// They have all rights of the one who compiles, before anything can be judged. With `--target`, what gets into the program lies in a
/// folder with the name of the platform, and all else is for now.
fn run_now(told: &str, of_program: &Path) -> Result<Vec<String>, String> {
    let part = |text: &str, before: &str, after: char| {
        Some(text.split_once(before)?.1.split_once(after)?.0.to_string())
    };
    let of_program = format!("{:?}", of_program.join("").display().to_string());
    let of_program = of_program.trim_end_matches('"');
    let mut found = Vec::new();
    // Not line by line: a macro can write there too, and join its text with that of Cargo.
    for one in told.split("{\"reason\":\"compiler-artifact\"").skip(1) {
        let parts = (|| {
            let kind = part(one, "\"kind\":[", ']')?;
            Some((
                part(one, "\"package_id\":\"", '"')?,
                kind,
                part(one, "\"name\":\"", '"')?,
                part(one, "\"filenames\":[", ']')?,
            ))
        })();
        let (package, kind, name, files) =
            parts.ok_or("Cargo reports in a form that is not known here")?;
        if package.starts_with("path+file:") && !files.starts_with(of_program) {
            found.push(match kind.contains("custom-build") {
                true => format!(
                    "build script of {}",
                    package.rsplit(['/', '#']).nth(1).unwrap_or(&package)
                ),
                false => format!(
                    "{} {name}",
                    if kind.contains("proc-macro") {
                        "macros of"
                    } else {
                        "used by those:"
                    }
                ),
            });
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// Compiles and judges. The answers are in the folder that comes back.
pub fn check(toolchain: &Toolchain, asked: &Request, is_quiet: bool) -> Result<PathBuf, String> {
    let own = std::env::current_exe().map_err(failed("this program"))?;
    let folder = asked
        .folder
        .canonicalize()
        .map_err(failed(asked.folder.display()))?;
    std::fs::create_dir_all(&asked.target_dir).map_err(failed(asked.target_dir.display()))?;
    let target_dir = asked
        .target_dir
        .canonicalize()
        .map_err(failed(asked.target_dir.display()))?;
    let sysroot = match std::env::var(SYSROOT) {
        Ok(made) => PathBuf::from(made),
        Err(_) => toolchain.library(&target_dir)?,
    };
    let stores = stores()?;
    let records = target_dir.join("records");
    let out = target_dir.join("answers");
    let _ = std::fs::remove_dir_all(&out);
    let command = records.join(format!("{}.command", asked.bin.replace('-', "_")));
    let mut cargo = toolchain.cargo();
    cargo
        .args([
            "check",
            "--offline",
            "--target",
            &toolchain.host,
            "--package",
            &asked.package,
            "--bin",
            &asked.bin,
        ])
        .arg("--message-format=json-render-diagnostics")
        .args(if is_quiet { &["--quiet"][..] } else { &[] })
        .current_dir(&folder)
        .env("CARGO_TARGET_DIR", target_dir.join("build"))
        .env("RUSTC_WRAPPER", &own)
        .env(ROLE, "compile")
        .env(SYSROOT, &sysroot)
        .env(RECORDS, &records)
        .env(STORES, &stores);
    let told = said(&mut cargo)?;
    let run_now = run_now(&told, &target_dir.join("build").join(&toolchain.host))?;

    let stored = std::fs::read_to_string(&command).map_err(failed(command.display()))?;
    let mut parts = stored.split(NEXT);
    let at = parts.next().ok_or("an empty command")?;
    let count: usize = parts
        .next()
        .and_then(|count| count.parse().ok())
        .ok_or("a broken command")?;
    let mut judge = Command::new(&own);
    judge
        .args(parts.by_ref().take(count))
        .current_dir(at)
        .env_clear();
    for (name, value) in parts
        .filter_map(|one| one.split_once('='))
        .filter(|(name, _)| !name.ends_with("MAKEFLAGS"))
    {
        judge.env(name, value);
    }
    let lists = root().join("xtask/reach");
    judge
        .env(ROLE, "judge")
        .env(RECORDS, &records)
        .env(OUT, &out)
        .env(LISTS, lists)
        .env(LIBRARY, &sysroot)
        .env(STORES, &stores);
    judge
        .env(PROGRAM, &asked.bin)
        .env(RUNS_NOW, run_now.join("\n"));
    if let Some(list) = &asked.protected {
        judge.env(PROTECTED, list);
    }
    if asked.with_causes {
        judge.env(CAUSES, "1");
    }
    if is_quiet {
        judge.args(["--cap-lints", "allow"]);
    }
    let output = judge
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(failed("the judge"))?;
    if !output.status.success() {
        return Err(format!(
            "the judge gave no answer ({})\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(out)
}

pub fn run(args: Vec<String>) -> Result<ExitCode, String> {
    let toolchain = Toolchain::find()?;
    if args.first().is_some_and(|arg| arg == "--programs") {
        return crate::programs::run(&toolchain, &args[1..]);
    }
    let (mut folder, mut package, mut bin, mut target_dir) = (None, None, None, None);
    let (mut protected, mut with_causes) = (Some(root().join("xtask/reach/protected.txt")), false);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut next = || args.next().ok_or(USAGE);
        match &arg[..] {
            "--package" => package = Some(next()?),
            "--bin" => bin = Some(next()?),
            "--target-dir" => target_dir = Some(PathBuf::from(next()?)),
            "--unprotected" => protected = None,
            "--causes" => with_causes = true,
            _ if arg.starts_with('-') || folder.is_some() => return Err(USAGE.into()),
            _ => folder = Some(PathBuf::from(arg)),
        }
    }
    let (Some(folder), Some(package)) = (folder, package) else {
        return Err(USAGE.into());
    };
    let target_dir = target_dir.unwrap_or_else(|| folder.join("target/reach-rustc"));
    let bin = bin.unwrap_or_else(|| package.clone());
    let out = check(
        &toolchain,
        &Request {
            folder,
            package,
            bin,
            target_dir,
            protected,
            with_causes,
        },
        false,
    )?;
    let report = std::fs::read_to_string(out.join("report.txt")).map_err(failed(out.display()))?;
    println!("{}", report.lines().take(40).collect::<Vec<_>>().join("\n"));
    println!("\nAll of it: {}", out.display());
    Ok(ExitCode::SUCCESS)
}
