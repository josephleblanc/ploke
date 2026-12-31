//! The record of the standard library, as the app makes it: with the program `ploke` itself, from a small toolchain in a
//! folder of the test. Nothing here depends on what is installed on the machine.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ploke_tui::app_state::{SystemState, scan_for_change_for_test};
use ploke_tui::event_bus::EventBus;
use ploke_tui::parser::is_crate_current;
use ploke_tui::utils::parse_errors::making_std;
use ploke_tui::{AppEvent, EventPriority};
use syn_parser::parser::std_source::{StdMaker, StdRecords, StdVersion, small};
use tokio::sync::broadcast::Receiver;

use super::search_after_indexing::Indexed;

const PLOKE: &str = env!("CARGO_BIN_EXE_ploke");
const SOURCE: &str = "pub fn first() -> Option<u8> { Some(1) }\n";
const READING: &str = "Reading the standard library of Rust 1.101.0";

/// A machine with one toolchain, and a package that was built with it.
struct Machine {
    folder: tempfile::TempDir,
    library: PathBuf,
    package: Indexed,
}

/// A ploke that runs, with what it tells the user.
struct Running {
    indexed: Indexed,
    events: [Receiver<AppEvent>; 2],
}

impl Machine {
    async fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let library = small::toolchain(folder.path(), "stable-small");
        let package = Indexed::with_files(&[("lib.rs", SOURCE)]).await;
        small::build(&package.root(), small::SAID);
        Self {
            folder,
            library,
            package,
        }
    }

    fn cache(&self) -> PathBuf {
        self.folder.path().join("cache")
    }

    fn record(&self) -> PathBuf {
        let version = StdVersion::of_text(small::SAID, None).expect("a version");
        version.file_in(&self.cache())
    }

    /// Starts ploke with an empty database.
    fn start(&self) -> Running {
        self.start_with(|bus| self.system(bus))
    }

    fn system(&self, bus: &Arc<EventBus>) -> SystemState {
        let bus = Arc::clone(bus);
        let maker = StdMaker::of_program(PLOKE.into())
            .in_rustup(self.folder.path().to_path_buf())
            .telling(move |version| bus.send(making_std(version)));
        SystemState::default().with_std(StdRecords::in_folder(self.cache()).made_by(maker))
    }

    fn start_with(&self, system: impl FnOnce(&Arc<EventBus>) -> SystemState) -> Running {
        let indexed = self.package.with_system(system);
        let events = [EventPriority::Background, EventPriority::Realtime];
        let events = events.map(|priority| indexed.event_bus.subscribe(priority));
        Running { indexed, events }
    }
}

impl Running {
    fn told(&mut self) -> Vec<String> {
        let mut told = Vec::new();
        for receiver in &mut self.events {
            while let Ok(event) = receiver.try_recv() {
                if let AppEvent::Error(error) = event {
                    told.push(error.message);
                }
            }
        }
        told
    }

    fn is_current(&self) -> bool {
        let state = &self.indexed.state;
        let current = is_crate_current(
            &state.db,
            state.system.known_packages(),
            &self.indexed.root(),
        );
        current.expect("an answer")
    }

    async fn scan(&self) {
        let (sender, _receiver) = tokio::sync::oneshot::channel();
        let scan = scan_for_change_for_test(&self.indexed.state, &self.indexed.event_bus, sender);
        scan.await.expect("a scan");
    }
}

#[tokio::test]
async fn a_missing_record_is_made_once() {
    let machine = Machine::new().await;
    let mut first = machine.start();
    first.indexed.index(true).await;
    let told = first.told();
    assert_eq!(told.len(), 1, "{told:#?}");
    assert!(told[0].starts_with(READING), "{}", told[0]);
    assert!(first.is_current());
    let bytes = std::fs::read(machine.record()).expect("the record");

    // The second start finds it, also without the source.
    std::fs::remove_dir_all(&machine.library).expect("removed");
    let mut second = machine.start();
    second.indexed.index(true).await;
    assert_eq!(second.told(), [""; 0]);
    assert!(second.is_current());
    assert_eq!(std::fs::read(machine.record()).expect("the record"), bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_that_start_at_once_use_one_record() {
    let machine = Machine::new().await;
    let (first, second) = (machine.start(), machine.start());
    tokio::join!(first.indexed.index(true), second.indexed.index(true));
    assert!(first.is_current() && second.is_current());
    let files = std::fs::read_dir(machine.cache()).expect("the cache");
    let files = files.map(|file| file.expect("a file").path());
    let mut files: Vec<_> = files.collect();
    files.sort();
    assert_eq!(files, [machine.record(), machine.cache().join("lock")]);
}

/// The user is told once how to get the source. When it is there, the next scan makes the record and reads the package again,
/// though none of its files has changed.
#[tokio::test]
async fn missing_source_is_told_once_and_found_when_it_comes() {
    let machine = Machine::new().await;
    let away = machine.folder.path().join("away");
    std::fs::rename(&machine.library, &away).expect("moved");
    let mut ploke = machine.start();
    ploke.indexed.index(true).await;
    let told = ploke.told();
    assert_eq!(told.len(), 1, "{told:#?}");
    let command = "`rustup component add rust-src --toolchain stable-small`";
    // The screen shows 220 characters of it.
    let shown: String = told[0].chars().take(200).collect();
    assert!(shown.contains(command), "{}", told[0]);
    assert!(told[0].contains("more calls stay open"), "{}", told[0]);
    assert!(ploke.is_current());
    assert!(!machine.cache().exists());

    let changed = SOURCE.replace("first", "second");
    std::fs::write(&ploke.indexed.source_file, changed).expect("write");
    assert!(!ploke.is_current());
    ploke.scan().await;
    assert!(ploke.is_current());
    assert_eq!(ploke.told(), [""; 0]);

    std::fs::rename(&away, &machine.library).expect("moved");
    // The check says that something is to be done, and does not do it.
    assert!(!ploke.is_current());
    assert!(!machine.cache().exists());
    ploke.scan().await;
    assert!(ploke.is_current());
    assert!(machine.record().is_file());
    let told = ploke.told();
    assert_eq!(told.len(), 1, "{told:#?}");
    assert!(told[0].starts_with(READING), "{}", told[0]);
}

/// Each change of the record makes what was stored with the old one out of date.
#[tokio::test]
async fn a_package_is_read_again_when_its_record_goes() {
    let machine = Machine::new().await;
    machine.start().indexed.index(true).await;
    let good = std::fs::read(machine.record()).expect("the record");

    std::fs::write(machine.record(), "damaged").expect("write");
    let mut ploke = machine.start();
    ploke.indexed.index(true).await;
    let told = ploke.told();
    assert_eq!(told.len(), 1, "{told:#?}");
    let path = machine.record().display().to_string();
    assert!(
        told[0].contains(&path) && told[0].contains("Delete it, and ploke makes it again"),
        "{}",
        told[0]
    );
    // It is left as it is, and not each scan reads the package for that.
    assert!(ploke.is_current());
    assert_eq!(std::fs::read(machine.record()).expect("a file"), b"damaged");

    std::fs::remove_file(machine.record()).expect("removed");
    assert!(!ploke.is_current());
    ploke.scan().await;
    assert!(ploke.is_current());
    assert_eq!(std::fs::read(machine.record()).expect("the record"), good);

    // Another toolchain, which is not installed.
    let other = small::SAID.replace("commit-hash: abc", "commit-hash: abd");
    small::build(&ploke.indexed.root(), &other);
    assert!(!ploke.is_current());
}

/// `ploke` with the hidden argument is that process and nothing else, whoever starts it.
#[test]
fn the_program_makes_nothing_for_other_code() {
    let folder = tempfile::tempdir().expect("a folder");
    let library = small::toolchain(folder.path(), "stable-small");
    let cache = folder.path().join("cache");
    let rustc = folder.path().join("toolchains/stable-small/bin/rustc");
    let run = |arguments: &[&Path]| {
        let mut ploke = Command::new(PLOKE);
        let ploke = ploke.arg("make-std-record").args(arguments);
        let done = ploke.output().expect("it starts");
        assert!(!done.status.success());
        assert!(done.stdout.is_empty());
        String::from_utf8(done.stderr).expect("text")
    };
    assert!(run(&[]).contains("It is no command"));
    let version = ["1.101.0", "abc", "x86_64-unknown-linux-gnu"].map(Path::new);
    let paths = [Path::new("0123456789abcdef"), &cache, &rustc, &library];
    let said = run(&[&paths[..], &version].concat());
    assert!(
        said.contains("is another one than the one that runs"),
        "{said}"
    );
    assert!(!cache.exists());
}

/// Whether ploke knows that `light` calls the method `shine`.
fn knows_the_call(ploke: &Running) -> bool {
    let script = "?[owner] := *body_user { target_id, owner_id: owner @ 'NOW' }, \
        *method { id: target_id, name: 'shine' @ 'NOW' }, *function { id: owner, name: 'light' @ 'NOW' }";
    let db = &ploke.indexed.state.db;
    !db.raw_query(script).expect("an answer").rows.is_empty()
}

/// The call leads to a method of the package itself, but only the signature in the other package says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_package_beside_is_read_after_the_index() {
    let machine = Machine::new().await;
    let beside = machine.folder.path().join("beside");
    let packages = machine.folder.path().join("packages");
    std::fs::create_dir_all(beside.join("src")).expect("a folder");
    let manifest = |name: &str, more: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}")
    };
    std::fs::write(beside.join("Cargo.toml"), manifest("beside", "")).expect("a file");
    let library = beside.join("src/lib.rs");
    std::fs::write(&library, "pub fn pass<T>(it: T) -> T { it }").expect("a file");
    let needs = format!("[dependencies]\nbeside = {{ path = {beside:?} }}\n");
    let root = machine.package.root();
    std::fs::write(root.join("Cargo.toml"), manifest("lamps", &needs)).expect("a file");
    let source = "pub struct Lamp; impl Lamp { pub fn shine(&self) {} }\n\
        pub fn light() { beside::pass(Lamp).shine() }";
    std::fs::write(&machine.package.source_file, source).expect("a file");
    let start = || machine.start_with(|bus| machine.system(bus).with_packages(packages.clone()));
    let files = || {
        let files = std::fs::read_dir(&packages).into_iter().flatten();
        let names = files.map(|file| file.expect("a file").file_name());
        names.filter(|name| name != "lock").count()
    };

    let first = start();
    first.indexed.index(true).await;
    assert_eq!(files(), 1);
    assert!(knows_the_call(&first));
    assert!(first.is_current());

    // Another program with an empty database has all of it at once.
    let second = start();
    second.indexed.index(true).await;
    assert_eq!(files(), 1);
    assert!(knows_the_call(&second));
    assert!(second.is_current());

    // The type is another one now, and no file of `lamps` has changed.
    std::fs::write(&library, "pub fn pass<T>(it: T) -> Option<T> { Some(it) }").expect("a file");
    assert!(!second.is_current());
    second.scan().await;
    assert!(!knows_the_call(&second));
    for _ in 0..600 {
        if files() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(files(), 2);
    assert!(!second.is_current());
    second.scan().await;
    assert!(second.is_current());
    assert!(!knows_the_call(&second));

    // As it was: the first file fits again.
    std::fs::write(&library, "pub fn pass<T>(it: T) -> T { it }").expect("a file");
    second.scan().await;
    assert!(knows_the_call(&second));
    assert_eq!(files(), 2);
}
