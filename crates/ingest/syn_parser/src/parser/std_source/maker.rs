//! Makes the record of a standard library in a process of its own. That takes a gigabyte, which a process does not give back.
//!
//! The process runs the same program, since a record is only of use to the code that makes it: see `READER`. The program is
//! told with a first argument that is for nobody else, and its `main` hands that to [`make_if_asked`].

use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;

use super::toolchains::{Toolchain, Toolchains};
use super::{StdError, StdSource, StdVersion};
use crate::parser::{Lost, UnreadFile};
use crate::resolve::impls::{
    ARGUMENT as OF_PACKAGES, READER, StdRecord, make_as_told as make_packages,
};

/// The first argument of the process.
const ARGUMENT: &str = "make-std-record";

/// How many lines of an error the user sees. The log has all.
const SHOWN: usize = 20;

/// Lets a program make the records that are missing. Only the `main` of a program that starts with [`make_if_asked`] creates
/// one: any other would run all of itself again.
#[derive(Clone)]
pub struct StdMaker {
    program: PathBuf,
    toolchains: Toolchains,
    source: Option<PathBuf>,
    tell: Option<Arc<Tell>>,
}

type Tell = dyn Fn(&StdVersion) + Send + Sync;

impl fmt::Debug for StdMaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = f.debug_struct("StdMaker");
        shown
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

/// What a record is made from.
pub(super) struct Installed {
    toolchain: Toolchain,
    source: PathBuf,
}

impl StdMaker {
    /// The caller is this very program.
    pub fn of_this_program() -> std::io::Result<Self> {
        // On Linux the path of the program leads to another one after a new build, and this link never does.
        let program = match cfg!(target_os = "linux") {
            true => PathBuf::from("/proc/self/exe"),
            false => std::env::current_exe()?,
        };
        Ok(Self::of_program(program))
    }

    /// Another program that starts with [`make_if_asked`], for tests.
    pub fn of_program(program: PathBuf) -> Self {
        Self {
            program,
            toolchains: Toolchains::of_user(),
            source: None,
            tell: None,
        }
    }

    pub(super) fn program(&self) -> &Path {
        &self.program
    }

    /// Uses only the toolchains that rustup has in this folder.
    pub fn in_rustup(self, folder: PathBuf) -> Self {
        Self {
            toolchains: Toolchains::in_folder(folder),
            ..self
        }
    }

    /// Reads the source in this `library`, and not that of the toolchain.
    pub fn with_source(self, library: PathBuf) -> Self {
        Self {
            source: Some(library),
            ..self
        }
    }

    /// Calls `tell` before it makes a record.
    pub fn telling(self, tell: impl Fn(&StdVersion) + Send + Sync + 'static) -> Self {
        Self {
            tell: Some(Arc::new(tell)),
            ..self
        }
    }

    /// The source of `version`. If it is missing, the error says how to get it. Nothing is downloaded.
    pub(super) fn installed(&self, version: &StdVersion) -> Result<Installed, UnreadFile> {
        let StdVersion {
            release,
            commit,
            target,
        } = version;
        let unread = |path: PathBuf, error: String| UnreadFile {
            path,
            error,
            lost: Lost::StdTypes,
        };
        let source_of = |toolchain: &Toolchain| {
            let own = || toolchain.root.join("lib/rustlib/src/rust/library");
            self.source.clone().unwrap_or_else(own)
        };
        let has_source =
            |toolchain: &Toolchain| source_of(toolchain).join("std/src/lib.rs").is_file();
        let has_target = |toolchain: &Toolchain| {
            let libraries = toolchain.root.join("lib/rustlib").join(target);
            libraries.is_dir()
        };
        // They are the same release, so the first that has all that is needed is as good as the one of the build.
        let same = self.toolchains.find(version).into_iter().rev();
        let best = same.max_by_key(|one| (has_source(one), has_target(one)));
        let toolchain = best.ok_or_else(|| {
            let error = format!(
                "The last build of the project was with Rust {release} (commit {commit}), and that toolchain is not installed."
            );
            unread(self.toolchains.folder(), error)
        })?;
        let source = source_of(&toolchain);
        if has_source(&toolchain) {
            return Ok(Installed { toolchain, source });
        }
        let how = match &toolchain.name {
            Some(name) => {
                format!("Install it with `rustup component add rust-src --toolchain {name}`.")
            }
            None => {
                "It is the component `rust-src`, and comes from where `rustc` was installed from."
                    .to_string()
            }
        };
        let error =
            format!("The source of the standard library of Rust {release} is missing. {how}");
        Err(unread(source, error))
    }

    /// Writes the record of `version` into `folder`. If another process does so already, it waits for that.
    pub(super) fn make(
        &self,
        folder: &Path,
        version: &StdVersion,
        installed: Installed,
    ) -> Result<(), UnreadFile> {
        if let Some(tell) = &self.tell {
            tell(version);
        }
        let StdVersion {
            release,
            commit,
            target,
        } = version;
        let mut command = Command::new(&self.program);
        command.args([ARGUMENT, READER]);
        command.args([folder, &installed.toolchain.rustc, &installed.source]);
        command.args([release, commit, target]);
        command.stdin(Stdio::null()).stdout(Stdio::null());
        let failed = |error: String| UnreadFile {
            path: version.file_in(folder),
            error: format!(
                "The record of the standard library could not be made. ploke tries it again at its next start.\n{error}"
            ),
            lost: Lost::StdTypes,
        };
        let done = command.stderr(Stdio::piped()).output();
        let done = done.map_err(|error| failed(format!("{}: {error}", self.program.display())))?;
        if done.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&done.stderr);
        log::error!("no record of the standard library: {}\n{said}", done.status);
        Err(failed(match done.status.code() {
            Some(_) => first_lines(said.trim()),
            None => format!(
                "The process was stopped from outside ({}). It needs about 1.1 GB of memory",
                done.status
            ),
        }))
    }
}

fn first_lines(text: &str) -> String {
    let more = text.lines().count().saturating_sub(SHOWN);
    let mut lines: Vec<_> = text.lines().take(SHOWN).map(str::to_string).collect();
    if more > 0 {
        lines.push(format!("and {more} more lines, which are in the log"));
    }
    lines.join("\n")
}

/// Makes records if this process was started for that, and says how the process has to end. Else `None`. For the first line of
/// `main`: what a program does otherwise, such as opening its log, is not for this process.
pub fn make_if_asked() -> Option<ExitCode> {
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next()?;
    let is_of_packages = first == OF_PACKAGES;
    if first != ARGUMENT && !is_of_packages {
        return None;
    }
    let arguments: Vec<_> = arguments.collect();
    let made = match is_of_packages {
        true => make_packages(&arguments).map_err(Box::from),
        false => make_as_told(&arguments).map(|()| Vec::new()),
    };
    Some(match made {
        Ok(missing) => {
            for line in missing {
                let _ = writeln!(std::io::stderr(), "{line}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            // Nobody listens any more if the other process has ended.
            let _ = writeln!(std::io::stderr(), "{error}");
            ExitCode::FAILURE
        }
    })
}

/// `arguments`: as [`StdMaker::make`] gives them.
fn make_as_told(arguments: &[OsString]) -> Result<(), Box<dyn Error>> {
    let [reader, folder, rustc, source, release, commit, target] = arguments else {
        return Err(format!("ploke starts itself with `{ARGUMENT}`. It is no command").into());
    };
    if reader != READER {
        return Err("the program on disk is another one than the one that runs, and would make a record that this one cannot use. It was built or installed again in between".into());
    }
    let text = |part: &OsString| part.to_string_lossy().into_owned();
    let version = StdVersion {
        release: text(release),
        commit: text(commit),
        target: text(target),
    };
    let read = || -> Result<StdSource, StdError> {
        StdSource::of_toolchain(Path::new(rustc), &version, Some(PathBuf::from(source)))
    };
    StdRecord::load_or_make(Path::new(folder), &version, read)?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::parser::std_source::{StdRecords, records::ToBeMade, small};

    struct Machine {
        folder: tempfile::TempDir,
        library: PathBuf,
        version: StdVersion,
    }

    impl Machine {
        fn new() -> Self {
            let folder = tempfile::tempdir().expect("a folder");
            let library = small::toolchain(folder.path(), "stable-small");
            let version = StdVersion::of_text(small::SAID, None).expect("a version");
            Self {
                folder,
                library,
                version,
            }
        }

        fn cache(&self) -> PathBuf {
            self.folder.path().join("cache")
        }

        /// The records, made by a program that adds a line to the file `runs` and then does this.
        fn records(&self, script: &str) -> StdRecords {
            let program = self.folder.path().join("program");
            let runs = self.folder.path().join("runs");
            let script = format!("#!/bin/sh\necho \"$1\" >> '{}'\n{script}\n", runs.display());
            std::fs::write(&program, script).expect("a file");
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&program, mode).expect("a program");
            let maker = StdMaker::of_program(program).in_rustup(self.folder.path().to_path_buf());
            StdRecords::in_folder(self.cache()).made_by(maker)
        }

        fn runs(&self) -> usize {
            let text = std::fs::read_to_string(self.folder.path().join("runs"));
            text.map_or(0, |text| text.lines().count())
        }

        fn told(&self, reader: &str) -> Result<(), String> {
            let rustc = self.folder.path().join("toolchains/stable-small/bin/rustc");
            let StdVersion {
                release,
                commit,
                target,
            } = &self.version;
            let cache = self.cache();
            let paths = [&cache, &rustc, &self.library].map(|path| path.clone().into_os_string());
            let mut arguments = vec![OsString::from(reader)];
            arguments.extend(paths);
            arguments.extend([release, commit, target].map(OsString::from));
            make_as_told(&arguments).map_err(|error| error.to_string())
        }

        /// The files in the cache without that for the lock.
        fn made(&self) -> Vec<String> {
            let entries = std::fs::read_dir(self.cache()).into_iter().flatten();
            let names = entries.map(|entry| entry.expect("a file").file_name());
            let names = names.map(|name| name.to_string_lossy().into_owned());
            names.filter(|name| name != "lock").collect()
        }
    }

    #[test]
    fn the_process_makes_what_it_is_told() {
        let machine = Machine::new();
        machine.told(READER).expect("a record");
        let file = machine.version.file_in(&machine.cache());
        let name = file.file_name().expect("a name").to_string_lossy();
        assert_eq!(machine.made(), [name]);
        let records = machine.records("exit 1");
        let used = records.get(&machine.version).expect("it is there");
        assert_eq!((used.version, machine.runs()), (machine.version.clone(), 0));
    }

    /// After a new build the program on disk can be another one.
    #[test]
    fn a_program_with_other_code_makes_nothing() {
        let machine = Machine::new();
        let error = machine
            .told("0123456789abcdef")
            .expect_err("another program");
        assert!(
            error.contains("is another one than the one that runs"),
            "{error}"
        );
        assert!(!machine.cache().exists());
    }

    #[test]
    fn source_that_ploke_cannot_read_gives_no_record() {
        let machine = Machine::new();
        let libraries = machine
            .library
            .join("../../../x86_64-unknown-linux-gnu/lib");
        let mut packages = small::PACKAGES;
        let core = format!("{}\npub fn odd() {{ let x = @@later 1; }}", packages[0].1);
        packages[0].1 = &core;
        small::write(&machine.library, &libraries, &packages);
        let error = machine.told(READER).expect_err("new syntax");
        assert!(error.contains("core/src/lib.rs"), "{error}");
        assert_eq!(machine.made(), [""; 0]);

        // Text that is not that of the compiled library
        let machine = Machine::new();
        let file = machine.library.join("core/src/lib.rs");
        std::fs::write(&file, small::PACKAGES[0].1.to_string() + "\n").expect("a file");
        let error = machine.told(READER).expect_err("changed source");
        assert!(
            error.contains("`library/core/src/lib.rs` has another content"),
            "{error}"
        );
        assert_eq!(machine.made(), [""; 0]);
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_named() {
        let machine = Machine::new();
        std::fs::write(machine.cache(), "a file").expect("a file");
        let error = machine.told(READER).expect_err("no folder");
        assert!(
            error.contains(&machine.cache().display().to_string()),
            "{error}"
        );
    }

    /// Nothing is started, and it is looked for again each time.
    #[test]
    fn missing_source_is_named_with_the_command() {
        let machine = Machine::new();
        let away = machine.folder.path().join("away");
        std::fs::rename(&machine.library, &away).expect("moved");
        let records = machine.records("exit 1");
        let version = Ok(machine.version.clone());
        for _ in 0..2 {
            let error = records.get(&machine.version).expect_err("no source");
            assert_eq!(
                error.error,
                "The source of the standard library of Rust 1.101.0 is missing. Install it with `rustup component add rust-src --toolchain stable-small`."
            );
            assert_eq!(
                (error.path, error.lost),
                (machine.library.clone(), Lost::StdTypes)
            );
            assert!(matches!(records.look_for(&version), Ok(None)));
        }
        assert_eq!(machine.runs(), 0);
        std::fs::rename(&away, &machine.library).expect("moved");
        assert!(matches!(records.look_for(&version), Err(ToBeMade)));
        assert_eq!(machine.runs(), 0);
    }

    /// rustup has a release that is pinned beside `stable`, although they are the same.
    #[test]
    fn the_source_of_any_toolchain_of_the_same_commit_will_do() {
        let machine = Machine::new();
        let rustup = machine.folder.path();
        // Before and after it by name
        let libraries = |name: &str| {
            let root = rustup.join("toolchains").join(name);
            root.join("lib/rustlib/x86_64-unknown-linux-gnu")
        };
        for name in ["1.101.0-small", "zz-small"] {
            let library = small::toolchain(rustup, name);
            std::fs::remove_dir_all(library).expect("removed");
        }
        let maker = StdMaker::of_program("none".into()).in_rustup(rustup.to_path_buf());
        let installed = maker.installed(&machine.version).expect("one has it");
        assert_eq!(installed.source, machine.library);
        assert_eq!(installed.toolchain.name.as_deref(), Some("stable-small"));

        // The source alone is not enough.
        let library = small::toolchain(rustup, "1.101.0-small");
        std::fs::remove_dir_all(libraries("stable-small")).expect("removed");
        let installed = maker.installed(&machine.version).expect("one has both");
        assert_eq!(installed.source, library);
    }

    #[test]
    fn a_toolchain_that_is_not_installed_is_named() {
        let machine = Machine::new();
        let version = StdVersion {
            commit: "abd".to_string(),
            ..machine.version.clone()
        };
        let error = machine
            .records("exit 1")
            .get(&version)
            .expect_err("another commit");
        assert_eq!(error.path, machine.folder.path().join("toolchains"));
        assert!(
            error.error.contains("Rust 1.101.0 (commit abd)"),
            "{}",
            error.error
        );
        assert_eq!(machine.runs(), 0);
    }

    /// The reason is kept, and a record is not tried for again. Otherwise each scan would take seconds.
    #[test]
    fn a_process_that_fails_is_started_once() {
        for (script, reason) in [
            ("echo 'no space left' >&2; exit 1", "\nno space left"),
            ("kill -9 $$", "(signal: 9"),
            ("exit 0", "is not there after it was made"),
        ] {
            let machine = Machine::new();
            let records = machine.records(script);
            let version = Ok(machine.version.clone());
            assert!(matches!(records.look_for(&version), Err(ToBeMade)));
            let first = records.get(&machine.version).expect_err("no record");
            assert!(first.error.contains(reason), "{}", first.error);
            assert_eq!(first.path, machine.version.file_in(&machine.cache()));
            assert_eq!(records.get(&machine.version).expect_err("no record"), first);
            assert!(matches!(records.look_for(&version), Ok(None)));
            assert_eq!(machine.runs(), 1, "{script}");

            // Another ploke has made it in the meantime.
            machine.told(READER).expect("a record");
            assert!(records.get(&machine.version).is_ok());
        }
    }

    #[test]
    fn a_long_error_is_cut_with_a_word_about_it() {
        let lines = |count: usize| {
            (0..count)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(first_lines(&lines(20)), lines(20));
        let cut = lines(20) + "\nand 3 more lines, which are in the log";
        assert_eq!(first_lines(&lines(23)), cut);
    }
}
