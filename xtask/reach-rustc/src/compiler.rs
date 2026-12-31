//! The two roles in which this program is a compiler.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rustc_driver::{Callbacks, Compilation, catch_with_exit_code, compiler_entrypoint};
use rustc_interface::{Config, interface::Compiler};
use rustc_middle::ty::TyCtxt;

use crate::judge::{Asked, judge as judge_program};
use crate::record;

pub const ROLE: &str = "REACH_ROLE";
pub const RECORDS: &str = "REACH_RECORDS";
pub const SYSROOT: &str = "REACH_SYSROOT";
/// Folders where Cargo keeps what it loads, one in each line.
pub const STORES: &str = "REACH_STORES";
pub const LISTS: &str = "REACH_LISTS";
pub const LIBRARY: &str = "REACH_LIBRARY";
pub const OUT: &str = "REACH_OUT";
pub const PROGRAM: &str = "REACH_PROGRAM";
pub const PROTECTED: &str = "REACH_PROTECTED";
/// What of our packages runs while the program is compiled, one in each line.
pub const RUNS_NOW: &str = "REACH_RUNS_NOW";
pub const CAUSES: &str = "REACH_CAUSES";
/// Between the parts of a stored command.
pub const NEXT: char = '\u{0}';

fn variable(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| {
        arg == name
            || arg
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with('='))
    })?;
    args[at]
        .split_once('=')
        .map(|(_, value)| value)
        .or_else(|| args.get(at + 1).map(String::as_str))
}

struct Compile {
    /// Its bodies are written out in full, so that the judge can read them.
    is_read: bool,
    record: Option<PathBuf>,
}

impl Callbacks for Compile {
    fn config(&mut self, config: &mut Config) {
        if self.is_read {
            read_all(config);
        }
    }

    fn after_analysis<'tcx>(&mut self, _: &Compiler, tcx: TyCtxt<'tcx>) -> Compilation {
        if let Some(folder) = &self.record
            && let Err(error) = record::write(tcx, folder)
        {
            tcx.dcx().fatal(format!(
                "reach-rustc cannot write the record of its `unsafe`: {error}"
            ));
        }
        Compilation::Continue
    }
}

/// Set here and not as `-Z` flags: with `RUSTC_BOOTSTRAP` build scripts would find a compiler with unstable features and choose other
/// code than in the real build.
fn read_all(config: &mut Config) {
    config.opts.unstable_opts.always_encode_mir = true;
    // rustc may leave out no call.
    config.opts.unstable_opts.mir_opt_level = Some(0);
    config.opts.unstable_opts.inline_mir = Some(false);
}

/// Cargo starts `reach-rustc rustc ..` for each package.
pub fn compile() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let is_question = value(&args, "--crate-name").is_none_or(|name| name == "___");
    // With `--target`, Cargo names the platform only for what gets into the program. Build scripts and macros run now, with the normal
    // library, and are not part of it.
    let is_part = !is_question && value(&args, "--target").is_some();
    let is_library_itself = std::env::var(SYSROOT).is_err();
    let mut compile = Compile {
        is_read: is_part || !is_question && is_library_itself,
        record: None,
    };
    if is_part && let Ok(sysroot) = std::env::var(SYSROOT) {
        args.extend(["--sysroot".into(), sysroot]);
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        if !variable(STORES)
            .lines()
            .any(|store| Path::new(&folder).starts_with(store))
        {
            compile.record = Some(variable(RECORDS).into());
            if value(&args, "--crate-type") == Some("bin") {
                let file = Path::new(&variable(RECORDS)).join(format!(
                    "{}.command",
                    value(&args, "--crate-name").unwrap_or_default()
                ));
                let own = std::env::vars().filter(|(name, _)| !name.starts_with("REACH_"));
                let folder = std::env::current_dir()
                    .expect("a folder")
                    .display()
                    .to_string();
                let mut parts = vec![folder, args.len().to_string()];
                parts.extend(args.iter().cloned());
                parts.extend(own.map(|(name, value)| format!("{name}={value}")));
                std::fs::create_dir_all(variable(RECORDS)).expect("the folder of the records");
                std::fs::write(file, parts.join(&NEXT.to_string()))
                    .expect("the command of the program");
            }
        }
    }
    catch_with_exit_code(|| compiler_entrypoint(&args, &mut compile))
}

struct Judge {
    is_done: bool,
}

impl Callbacks for Judge {
    fn config(&mut self, config: &mut Config) {
        read_all(config);
        // No answer of an earlier run is used.
        config.opts.incremental = None;
    }

    fn after_analysis<'tcx>(&mut self, _: &Compiler, tcx: TyCtxt<'tcx>) -> Compilation {
        let [lists, records, library, out] =
            [LISTS, RECORDS, LIBRARY, OUT].map(|name| PathBuf::from(variable(name)));
        let stores: Vec<_> = variable(STORES).lines().map(PathBuf::from).collect();
        let protected = std::env::var_os(PROTECTED).map(PathBuf::from);
        let runs_now = variable(RUNS_NOW);
        let asked = Asked {
            runs_now: runs_now.lines().collect(),
            lists: &lists,
            records: &records,
            library: &library,
            stores: &stores,
            out: &out,
            protected: protected.as_deref(),
            with_causes: std::env::var(CAUSES).is_ok(),
        };
        match judge_program(tcx, &asked) {
            Ok(()) => self.is_done = true,
            Err(error) => eprintln!("error: {error}"),
        }
        Compilation::Stop
    }
}

/// Compiles the program once more, with the command that Cargo used, and judges it in place of writing it.
pub fn judge() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut judge = Judge { is_done: false };
    let code = catch_with_exit_code(|| compiler_entrypoint(&args, &mut judge));
    // An error on the way is never a "clear".
    match judge.is_done {
        true => code,
        false => ExitCode::FAILURE,
    }
}
