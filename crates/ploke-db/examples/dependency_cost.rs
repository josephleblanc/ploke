//! What it costs to store a workspace, and then every package that its `Cargo.lock` names.
//!
//! Usage: `dependency_cost <workspace folder> [--members | --direct | --rows]`, in a release build. One line for each package, and the
//! sums. With `--members`, the packages of the lock file are left out. With `--direct`, only those are read that the manifest
//! of a member names, and the names that lead to them are counted. `--rows` prints a number for each table that stands for the
//! rows in it after the members are stored, to compare two versions of ploke. A dependency is read as Cargo builds it: only its library.
//! Two versions of a package have the same IDs today, so each further version goes into a database of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ploke_db::Database;
use syn_parser::discovery::{TargetKind, TargetSelector, run_discovery_phase};
use syn_parser::{ParserOutput, parse_workspace, try_run_phases_and_merge_with_target};

#[derive(Default)]
struct Total {
    packages: usize,
    text: u64,
    parse: Duration,
    store: Duration,
    rows: usize,
}

impl Total {
    fn add(&mut self, name: &str, other: Total) {
        println!(
            "{name}\t{}\t{}\t{}\t{}",
            other.text,
            other.parse.as_millis(),
            other.store.as_millis(),
            other.rows
        );
        self.packages += 1;
        self.text += other.text;
        self.parse += other.parse;
        self.store += other.store;
        self.rows += other.rows;
    }

    fn print(&self, name: &str) {
        eprintln!(
            "{name}: {} packages, {} KB of text, parse {} ms, store {} ms, {} rows, in memory {} MB, most {} MB",
            self.packages,
            self.text / 1024,
            self.parse.as_millis(),
            self.store.as_millis(),
            self.rows,
            memory("VmRSS:"),
            memory("VmHWM:"),
        );
    }
}

fn memory(figure: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux");
    let line = status.lines().find(|line| line.starts_with(figure));
    let kilobytes = line.and_then(|line| line.split_whitespace().nth(1)?.parse::<u64>().ok());
    kilobytes.expect("a number") / 1024
}

fn store(db: &Database, mut parsed: ParserOutput, parse: Duration) -> Result<Total, String> {
    let graph = parsed.extract_merged_graph().ok_or("no graph")?;
    let files = graph
        .crate_context
        .iter()
        .flat_map(|context| &context.files);
    let text = files.filter_map(|file| std::fs::metadata(file).ok());
    let text = text.map(|file| file.len()).sum();
    let start = Instant::now();
    let change = db.store_crate(graph, &parsed.extract_module_trees());
    let change = change.map_err(|error| error.to_string())?;
    Ok(Total {
        packages: 1,
        text,
        parse,
        store: start.elapsed(),
        rows: change.rows,
    })
}

fn read_library(folder: &Path) -> Result<(ParserOutput, Duration), String> {
    let start = Instant::now();
    let root = folder.to_path_buf();
    let found = run_discovery_phase(None, std::slice::from_ref(&root));
    let found = found.map_err(|error| error.to_string())?;
    let context = found.get_crate_context(&root).ok_or("no package")?;
    let mut targets = context.targets.iter();
    let library = targets.find(|target| target.kind == TargetKind::Lib);
    let selector = TargetSelector {
        kind: TargetKind::Lib,
        name: library.ok_or("no library")?.name.clone(),
    };
    let parsed = try_run_phases_and_merge_with_target(folder, Some(&selector));
    Ok((parsed.map_err(|error| error.to_string())?, start.elapsed()))
}

/// Name and version of what comes from a registry.
fn locked(workspace: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(workspace.join("Cargo.lock")).expect("a lock file");
    let value = |package: &str, key: &str| {
        let mut lines = package.lines();
        let found = lines.find_map(|line| line.strip_prefix(key)?.strip_prefix(" = \""));
        found.map(|found| found.trim_end_matches('"').to_string())
    };
    let packages = text.split("[[package]]").skip(1);
    let packages = packages.filter(|package| value(package, "source").is_some());
    let packages = packages.filter_map(|p| Some((value(p, "name")?, value(p, "version")?)));
    packages.collect()
}

fn registries() -> Vec<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cargo")));
    let sources = home.expect("a home folder").join("registry/src");
    let sources = std::fs::read_dir(sources).expect("downloaded packages");
    sources.flatten().map(|source| source.path()).collect()
}

fn direct_folders(db: &Database) -> BTreeSet<PathBuf> {
    let script = "?[folder] := *dependency { source, folder @ 'NOW' }, source == 'Registry', !is_null(folder)";
    let rows = db.raw_query(script).expect("dependencies").rows;
    let folders = rows.iter().filter_map(|row| row[0].get_str());
    folders.map(PathBuf::from).collect()
}

fn print_links(when: &str, db: &Database) {
    let script = "how[id, how] := *outside_link { source_id: id @ 'NOW' }, how = 'linked'
        how[id, how] := *outside_gap { source_id: id, cause: how @ 'NOW' }
        of_member[id] := *workspace_metadata { members @ 'NOW' }, *crate_context { id: crate, root_path @ 'NOW' },
            root_path in members, *crate_ids { namespace: crate, relation, ids }, relation == 'outside_name', id in ids
        named[id, kind] := of_member[id], *outside_name { source_id: id, kind @ 'NOW' }
        ?[kind, how, count(id)] := named[id, kind], how[id, how]";
    for row in db.raw_query(script).expect("links").rows {
        eprintln!("{when} {:?} {:?} {:?}", row[0], row[1], row[2]);
    }
}

/// The rows of each table.
fn print_tables(db: &Database) {
    let mut counts = Vec::new();
    for table in db.iter_relations().expect("tables") {
        let columns = db.raw_query(&format!("::columns {table}"));
        let columns = columns.expect("columns").rows;
        let keys = columns.iter().filter(|row| row[1].get_bool() == Some(true));
        let keys: Vec<_> = keys.filter_map(|row| row[0].get_str()).collect();
        let script = format!(
            "?[count({})] := *{table} {{ {} }}",
            keys[0],
            keys.join(", ")
        );
        let count = db.raw_query(&script).expect("count").rows[0][0].get_int();
        counts.push((count.expect("a number"), table));
    }
    counts.sort_unstable_by(|a, b| b.cmp(a));
    for (count, table) in counts.iter().take(25) {
        eprintln!("rows {table} {count}");
    }
}

/// For each table how many rows it has, and a hash of them without their times.
fn print_rows(db: &Database) {
    for table in db.iter_relations().expect("tables") {
        let columns = db
            .raw_query(&format!("::columns {table}"))
            .expect("columns");
        let names = columns.rows.iter().filter_map(|row| row[0].get_str());
        let names: Vec<_> = names.filter(|name| *name != "at").collect();
        let is_timed = names.len() < columns.rows.len();
        let now = if is_timed { " @ 'NOW'" } else { "" };
        let names = names.join(", ");
        let rows = db.raw_query(&format!("?[{names}] := *{table} {{ {names}{now} }}"));
        let rows = rows.expect("rows").rows;
        let mut hash = std::hash::DefaultHasher::new();
        for row in &rows {
            format!("{row:?}").hash(&mut hash);
        }
        println!("rows {table} {} {:016x}", rows.len(), hash.finish());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let workspace = PathBuf::from(args.first().expect("a workspace folder"));
    let workspace = std::fs::canonicalize(workspace).expect("a folder");
    let db = Database::init_with_schema().expect("a database");
    eprintln!("empty database: {} MB", memory("VmRSS:"));

    let mut members = Total::default();
    let start = Instant::now();
    match parse_workspace(&workspace, None) {
        Ok(parsed) => {
            let parse = start.elapsed();
            let start = Instant::now();
            let changes = db.store_workspace(parsed).expect("stored");
            let all = Total {
                parse,
                store: start.elapsed(),
                rows: changes.iter().map(|change| change.rows).sum(),
                ..Total::default()
            };
            members.add("members", all);
            members.packages = changes.len();
        }
        Err(_) => {
            let (parsed, time) = read_library(&workspace).expect("a package");
            members.add("package", store(&db, parsed, time).expect("stored"));
        }
    }
    members.print("members");
    if args.iter().any(|arg| arg == "--rows") {
        print_rows(&db);
        return;
    }
    if args.iter().any(|arg| arg == "--members") {
        return;
    }

    if args.iter().any(|arg| arg == "--direct") {
        print_links("before", &db);
        let folders = direct_folders(&db);
        // Dependencies before members, so that each member is linked once.
        let db = Database::init_with_schema().expect("a database");
        let mut direct = Total::default();
        for folder in folders {
            let name = folder.file_name().expect("a name").to_string_lossy();
            let stored = read_library(&folder);
            match stored.and_then(|(parsed, time)| store(&db, parsed, time)) {
                Ok(total) => direct.add(&name, total),
                Err(error) => eprintln!("{name}: {error}"),
            }
        }
        direct.print("direct dependencies");
        let parsed = parse_workspace(&workspace, None).expect("members");
        let start = Instant::now();
        db.store_workspace(parsed).expect("stored");
        eprintln!(
            "members after them: store {} ms",
            start.elapsed().as_millis()
        );
        print_links("after", &db);
        print_tables(&db);
        return;
    }

    let mut further = Vec::new();
    let mut versions: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependencies = Total::default();
    let registries = registries();
    for (name, version) in locked(&workspace) {
        let folder = format!("{name}-{version}");
        let mut folders = registries.iter().map(|registry| registry.join(&folder));
        let Some(path) = folders.find(|path| path.is_dir()) else {
            eprintln!("{folder}: not on disk");
            continue;
        };
        let known = versions.entry(name).or_default();
        let db = match *known {
            0 => &db,
            number => {
                while further.len() < number {
                    further.push(Database::init_with_schema().expect("a database"));
                }
                &further[number - 1]
            }
        };
        *known += 1;
        let stored = read_library(&path).and_then(|(parsed, time)| store(db, parsed, time));
        match stored {
            Ok(total) => dependencies.add(&folder, total),
            Err(error) => eprintln!("{folder}: {error}"),
        }
    }
    dependencies.print("dependencies");
    print_tables(&db);
}
