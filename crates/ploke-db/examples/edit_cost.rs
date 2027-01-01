//! What it costs to store one edited member of a workspace, with the others that it needs or that see the change.
//!
//! Usage: `edit_cost <workspace folder> <file> <text> <new text> [<member>]`, in a release build. The file is edited, the member
//! stored, and both are undone. Without a member it is that of the file: `Cargo.lock` has none.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ploke_db::Database;
use syn_parser::{KnownPackages, parse_crate_with_packages, parse_workspace};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [root, file, from, to, member @ ..] = &args[..] else {
        panic!("edit_cost <workspace folder> <file> <text> <new text> [<member>]");
    };
    let root = Path::new(root).canonicalize().expect("a folder");
    let file = root.join(file);
    let start = Instant::now();
    let parsed = parse_workspace(&root, None).expect("the workspace parses");
    let db = Database::init_with_schema().expect("a database");
    db.store_workspace(parsed).expect("stored");
    println!(
        "all: {} ms, most {} MB",
        start.elapsed().as_millis(),
        most()
    );

    let before = std::fs::read_to_string(&file).expect("a file");
    assert_eq!(before.matches(&from[..]).count(), 1, "`{from}`");
    let own = || file.ancestors().find(|one| one.join("Cargo.toml").exists());
    let given = member.first().map(|member| root.join(member));
    let member = given.or_else(|| own().map(Path::to_path_buf));
    let member = &member.expect("a member");
    for text in [before.replace(&from[..], to), before] {
        std::fs::write(&file, text).expect("written");
        store(&db, member);
    }
}

fn store(db: &Database, member: &Path) {
    let known = KnownPackages::default();
    let read_in = RefCell::new(Vec::<(PathBuf, Duration)>::new());
    let read = |root: &Path| {
        let start = Instant::now();
        let parsed = parse_crate_with_packages(root, &known);
        let mut read_in = read_in.borrow_mut();
        read_in.push((root.to_path_buf(), start.elapsed()));
        parsed
    };
    let start = Instant::now();
    let stored = db.store_member(member, &known, &read).expect("stored");
    let time = start.elapsed();
    let read_in = read_in.into_inner();
    let parse: Duration = read_in.iter().map(|(_, time)| *time).sum();
    let rows = stored.packages.iter().map(|(root, change)| {
        let change = change.as_ref();
        change
            .unwrap_or_else(|error| panic!("{}: {error}", root.display()))
            .rows
    });
    println!(
        "{} ms, of these {} ms to read {} packages; {} packages stored, {} rows, most {} MB",
        time.as_millis(),
        parse.as_millis(),
        read_in.len(),
        stored.packages.len(),
        rows.sum::<usize>(),
        most(),
    );
}

/// The most memory that was used so far, in MB.
fn most() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux");
    let line = status.lines().find(|line| line.starts_with("VmHWM:"));
    let kilobytes = line.and_then(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok());
    kilobytes.expect("a number") / 1024
}
