//! Tests the counters against known numbers, and that the actions refuse a wrong scan.
//!
//! It runs with every new driver, before anything is measured with it.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::hint::black_box;
use std::io;
use std::path::Path;

use cozo::{DbInstance, MemStorage, ScriptMutability, Storage, StoreTx, TransactionPayload};
use ploke_db::Database;

use crate::Meter;
use crate::app::{App, AppError};
use crate::counts::{CountError, Counts, Window};
use crate::parts::{self, Part};

#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("{what}: {counted} counted, {known} known")]
    Wrong {
        what: &'static str,
        known: u64,
        counted: u64,
    },
    #[error("{0} was not noticed")]
    Unnoticed(&'static str),
    #[error(transparent)]
    Count(#[from] CountError),
    #[error(transparent)]
    App(#[from] AppError),
    #[error(transparent)]
    Parts(#[from] parts::Overlap),
    #[error(transparent)]
    File(#[from] io::Error),
    #[error("Cozo: {0}")]
    Cozo(String),
}

pub async fn run() -> Result<(), CheckError> {
    let folder = tempfile::tempdir()?;
    let folder = folder.path().canonicalize()?;
    println!("{:<58} {:>7} {:>7}", "check", "known", "counted");
    databases(&folder)?;
    storage(&folder)?;
    scans(&folder)?;
    heap(&folder)?;
    steps(&folder)?;
    parts()?;
    files(&folder)?;
    actions(&folder).await
}

fn expect(what: &'static str, known: u64, counted: u64) -> Result<(), CheckError> {
    println!("{what:<58} {known:>7} {counted:>7}");
    if known != counted {
        return Err(CheckError::Wrong {
            what,
            known,
            counted,
        });
    }
    Ok(())
}

fn refused(what: &'static str, refused: bool) -> Result<(), CheckError> {
    if !refused {
        return Err(CheckError::Unnoticed(what));
    }
    println!("{what:<58} {:>15}", "refused");
    Ok(())
}

fn cozo(error: impl std::fmt::Display) -> CheckError {
    CheckError::Cozo(error.to_string())
}

fn count(
    folder: &Path,
    work: impl FnOnce() -> Result<(), CheckError>,
) -> Result<Counts, CheckError> {
    let window = Window::open(folder)?;
    work()?;
    Ok(window.close()?)
}

fn databases(folder: &Path) -> Result<(), CheckError> {
    let counts = count(folder, || {
        for _ in 0..3 {
            DbInstance::new("mem", "", "").map_err(cozo)?;
        }
        Ok(())
    })?;
    expect("databases: 3 opened", 3, counts.databases)?;
    let counts = count(folder, || {
        Database::init_with_schema().map_err(cozo)?;
        Ok(())
    })?;
    expect("databases: 1 opened by ploke", 1, counts.databases)?;

    let db = DbInstance::new("mem", "", "").map_err(cozo)?;
    run_script(&db, ":create numbers {id: Int}")?;
    let counts = count(folder, || {
        (0..5).try_for_each(|_| run_script(&db, "?[a] <- [[1]]"))
    })?;
    expect("scripts: 5 run", 5, counts.scripts)?;
    let counts = count(folder, || {
        let transaction = db.multi_transaction(true);
        for _ in 0..2 {
            let query = ("?[a] <- [[1]]".to_string(), BTreeMap::new());
            let query = TransactionPayload::Query(query);
            transaction.sender.send(query).map_err(cozo)?;
            transaction.receiver.recv().map_err(cozo)?.map_err(cozo)?;
        }
        let commit = TransactionPayload::Commit;
        transaction.sender.send(commit).map_err(cozo)?;
        transaction.receiver.recv().map_err(cozo)?.map_err(cozo)?;
        Ok(())
    })?;
    expect("scripts: 2 in one transaction", 2, counts.scripts)?;
    let counts = count(folder, || {
        let table = db.export_relations(["numbers"].into_iter()).map_err(cozo)?;
        db.import_relations(table).map_err(cozo)
    })?;
    expect("bulk imports: 1", 1, counts.imports)?;
    expect("scripts: 0 in an export and an import", 0, counts.scripts)
}

/// The storage itself, where no row of an index or of the catalogue is read besides.
fn storage(folder: &Path) -> Result<(), CheckError> {
    let store = MemStorage::default();
    let key = |id: u8| vec![id];
    let counts = count(folder, || {
        let mut write = store.transact(true).map_err(cozo)?;
        for id in 0..10 {
            write.put(&key(id), b"value").map_err(cozo)?;
        }
        write.commit().map_err(cozo)
    })?;
    expect("rows written: 10 put", 10, counts.written)?;
    expect("rows visited: 0 by putting", 0, counts.visited)?;
    let counts = count(folder, || {
        let mut write = store.transact(true).map_err(cozo)?;
        for id in 0..4 {
            write.del(&key(id)).map_err(cozo)?;
        }
        write.commit().map_err(cozo)
    })?;
    expect("rows written: 4 deleted", 4, counts.written)?;
    let counts = count(folder, || {
        let read = store.transact(false).map_err(cozo)?;
        for id in 0..3 {
            read.get(&key(id), false).map_err(cozo)?;
            read.exists(&key(id), false).map_err(cozo)?;
        }
        Ok(())
    })?;
    expect("rows visited: 3 looked up and 3 tested", 6, counts.visited)?;
    let counts = count(folder, || {
        let read = store.transact(false).map_err(cozo)?;
        read.range_scan(&key(0), &key(10)).for_each(drop);
        read.range_count(&key(0), &key(10)).map_err(cozo)?;
        read.total_scan().for_each(drop);
        Ok(())
    })?;
    expect("rows visited: 3 scans of 6", 18, counts.visited)?;
    let counts = count(folder, || {
        let mut write = store.transact(true).map_err(cozo)?;
        for id in 10..13 {
            write.put(&key(id), b"value").map_err(cozo)?;
        }
        write.range_scan(&key(0), &key(20)).for_each(drop);
        Ok(())
    })?;
    expect(
        "rows visited: 6 stored and 3 not yet committed",
        9,
        counts.visited,
    )?;
    expect("rows written: 0 without a commit", 0, counts.written)
}

/// The scans that only a script reaches. A script also reads the catalogue, so what the same
/// script costs on an empty table is taken off.
fn scans(folder: &Path) -> Result<(), CheckError> {
    let script = |rows: u64, query: &str| -> Result<Counts, CheckError> {
        let db = DbInstance::new("mem", "", "").map_err(cozo)?;
        run_script(&db, ":create plain {id: Int}")?;
        run_script(&db, ":create versions {id: Int, at: Validity => v: Int}")?;
        run_script(&db, ":create copy {id: Int}")?;
        for id in 0..rows {
            run_script(&db, &format!("?[id] <- [[{id}]] :put plain {{id}}"))?;
            for at in 1..=3 {
                let row = format!("[[{id}, [{at}, true], {at}]]");
                let put = format!("?[id, at, v] <- {row} :put versions {{id, at => v}}");
                run_script(&db, &put)?;
            }
        }
        count(folder, || run_script(&db, query))
    };
    let visited = |query: &str| -> Result<u64, CheckError> {
        Ok(script(20, query)?.visited - script(0, query)?.visited)
    };
    let all = "?[id] := *plain{id}";
    expect("rows visited: a script reads 20", 20, visited(all)?)?;
    let newest = "?[id] := *versions{id @ 3}";
    expect(
        "rows visited: 20 with old versions behind",
        20,
        visited(newest)?,
    )?;
    // The scan steps on the newest version, and seeks from there to the wanted one.
    let oldest = "?[id] := *versions{id @ 1}";
    expect(
        "rows visited: 20 with 2 newer versions before",
        40,
        visited(oldest)?,
    )?;
    let copy = |from: &str| format!("?[id] := *{from} :put copy {{id}}");
    let plain = copy("plain{id}");
    expect("rows visited: 20 while writing", 20, visited(&plain)?)?;
    let versions = copy("versions{id @ 1}");
    expect(
        "rows visited: 20 versions while writing",
        40,
        visited(&versions)?,
    )?;
    let (full, empty) = (script(20, &plain)?, script(0, &plain)?);
    let written = full.written - empty.written;
    expect("rows written: a script copies 20", 20, written)
}

fn run_script(db: &DbInstance, script: &str) -> Result<(), CheckError> {
    let mutable = ScriptMutability::Mutable;
    db.run_script(script, BTreeMap::new(), mutable)
        .map(drop)
        .map_err(cozo)
}

fn heap(folder: &Path) -> Result<(), CheckError> {
    let counts = count(folder, || {
        for _ in 0..10 {
            black_box(Vec::<u8>::with_capacity(1000));
        }
        Ok(())
    })?;
    expect("allocations: 10", 10, counts.allocations)?;
    expect(
        "bytes allocated: 10 times 1000",
        10_000,
        counts.allocated_bytes,
    )?;
    let mut block = black_box(Vec::<u8>::with_capacity(1000));
    let counts = count(folder, || {
        block.reserve_exact(3000);
        Ok(())
    })?;
    expect("allocations: 1 block grown", 1, counts.allocations)?;
    expect(
        "bytes allocated: grown to 3000",
        3000,
        counts.allocated_bytes,
    )?;
    let counts = count(folder, || Ok(()))?;
    expect("allocations: none by counting", 0, counts.allocations)?;

    let used = |blocks: usize, kept: usize| -> Result<Counts, CheckError> {
        let mut held = Vec::with_capacity(blocks);
        count(folder, || {
            held.extend((0..blocks).map(|_| black_box(Vec::<u8>::with_capacity(1000))));
            held.truncate(kept);
            Ok(())
        })
    };
    let (some, none) = (used(8, 3)?, used(0, 0)?);
    // The list that holds them was made before.
    let list = 8 * size_of::<Vec<u8>>() as u64;
    let peak = some.peak_bytes - none.peak_bytes - list;
    expect("heap: 8 times 1000 at once", 8000, peak)?;
    let live = some.live_bytes - none.live_bytes - list;
    expect("heap: 3 times 1000 kept", 3000, live)
}

/// How many counters the compiler puts into a loop is its own affair, but each pass costs the same.
fn steps(folder: &Path) -> Result<(), CheckError> {
    let passes = |passes: u64| -> Result<u64, CheckError> {
        let counts = count(folder, || {
            for pass in 0..passes {
                black_box(pass);
            }
            Ok(())
        })?;
        Ok(counts.steps)
    };
    let (one, two, three) = (passes(1000)?, passes(2000)?, passes(3000)?);
    let each = (two - one) / 1000;
    if each == 0 {
        return Err(CheckError::Unnoticed("a loop"));
    }
    expect("steps: 1000 more passes of a loop", 1000 * each, two - one)?;
    expect("steps: 1000 more passes again", 1000 * each, three - two)
}

/// Work inside the spans that ploke opens counts to their parts.
fn parts() -> Result<(), CheckError> {
    parts::listen();
    let work = |blocks: usize| {
        (0..blocks).for_each(|_| drop(black_box(Vec::<u8>::with_capacity(1_000_000))));
    };
    parts::start(Window::spent);
    work(1);
    tracing::info_span!("try_run_phases_and_merge_with_target").in_scope(|| {
        tracing::info_span!("analyze_files_parallel").in_scope(|| work(2));
        tracing::info_span!("merge_targets").in_scope(|| work(3));
        tracing::info_span!("another").in_scope(|| work(4));
    });
    work(1);
    tracing::info_span!("Indexer::run").in_scope(|| work(6));
    let spent = parts::stop()?;
    let blocks = |part| {
        spent
            .get(&part)
            .map_or(0, |s| s.allocated_bytes / 1_000_000)
    };
    expect("parts: 1 before the parse", 1, blocks(Part::Check))?;
    expect("parts: 2 in parsing", 2, blocks(Part::Parse))?;
    expect("parts: 3 in merging", 3, blocks(Part::Merge))?;
    expect("parts: 5 in what follows", 5, blocks(Part::Store))?;
    expect("parts: 6 in the search index", 6, blocks(Part::SearchIndex))?;

    parts::start(Window::spent);
    tracing::info_span!("try_run_phases_and_merge_with_target").in_scope(|| ());
    tracing::info_span!("merge_targets").in_scope(|| {
        std::thread::scope(|scope| {
            let parse = || tracing::info_span!("analyze_files_parallel").in_scope(|| ());
            scope.spawn(parse);
        });
    });
    refused("two parts at the same time", parts::stop().is_err())
}

fn files(folder: &Path) -> Result<(), CheckError> {
    let inner = folder.join("inner");
    fs::create_dir(&inner)?;
    let (once, often) = (folder.join("once"), inner.join("often"));
    fs::write(&once, [b'x'; 1000])?;
    fs::write(&often, [b'x'; 1000])?;
    let opens =
        |counts: &Counts, name: &str| counts.opens.get(Path::new(name)).copied().unwrap_or(0);

    let counts = count(folder, || {
        fs::read(&once)?;
        for _ in 0..3 {
            fs::read(&often)?;
        }
        // A missing file is not opened.
        let _ = File::open(folder.join("missing"));
        Ok(())
    })?;
    expect("files opened: 2", 2, counts.opens.len() as u64)?;
    expect(
        "files opened: one of them 3 times",
        3,
        opens(&counts, "inner/often"),
    )?;
    expect("bytes read: 4 times 1000", 4000, counts.bytes_read)?;
    let counts = count(folder, || {
        let _both = (File::open(&often)?, File::open(&often)?);
        Ok(())
    })?;
    expect(
        "files opened: 2 times at once",
        2,
        opens(&counts, "inner/often"),
    )?;
    let counts = count(folder, || {
        std::thread::scope(|scope| {
            let read = || (0..1000).try_for_each(|_| File::open(&often).map(drop));
            let threads = [(); 4].map(|()| scope.spawn(read));
            threads.into_iter().try_for_each(|t| t.join().unwrap())
        })?;
        Ok(())
    })?;
    expect(
        "files opened: 4 threads, 1000 times each",
        4000,
        opens(&counts, "inner/often"),
    )?;

    let direct = count(folder, || {
        let name = std::ffi::CString::new(once.to_str().unwrap()).unwrap();
        let file = unsafe { libc::syscall(libc::SYS_openat, libc::AT_FDCWD, name.as_ptr(), 0) };
        if file < 0 {
            return Err(io::Error::last_os_error().into());
        }
        unsafe { libc::close(file as i32) };
        Ok(())
    });
    let direct = matches!(
        direct,
        Err(CheckError::Count(CountError::OpenedAround { .. }))
    );
    refused("a file opened around the standard library", direct)
}

async fn actions(folder: &Path) -> Result<(), CheckError> {
    let package = folder.join("lamps");
    let (lib, other) = (package.join("src/lib.rs"), package.join("src/other.rs"));
    fs::create_dir_all(package.join("src"))?;
    let manifest = "[package]\nname = \"lamps\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    fs::write(package.join("Cargo.toml"), manifest)?;
    fs::write(&lib, "mod other;\npub fn glow() -> u8 {\n    1\n}\n")?;
    fs::write(&other, "pub fn dim() -> u8 {\n    1\n}\n")?;
    let app = App::new(&package, true)?;
    app.index().await?;

    let edited = [lib.clone()];
    let scan = |result| matches!(result, Err(AppError::Scan { .. }));
    refused("a rescan without an edit", scan(app.rescan(&edited).await))?;
    fs::write(&lib, "mod other;\npub fn glow() -> u8 {\n    2\n}\n")?;
    fs::write(&other, "pub fn dim() -> u8 {\n    2\n}\n")?;
    refused(
        "a rescan that finds a second edited file",
        scan(app.rescan(&edited).await),
    )
}
