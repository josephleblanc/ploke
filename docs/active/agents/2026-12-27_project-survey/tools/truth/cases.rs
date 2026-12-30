//! Writes each case of cases.txt to a folder, runs what the app runs (find, parse, merge, store) and prints every stored
//! row as JSON, one line per table. The same file is built in each version of ploke.
//! truth_cases <cases.txt> <out file> [prefix of the case names]
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;

use cozo::{DataValue, Db, MemStorage, ScriptMutability};
use ploke_transform::{schema::create_schema_all, transform::transform_parsed_graph};

static OUT: Mutex<Option<std::fs::File>> = Mutex::new(None);

fn emit(case: &str, kind: &str, text: &str) {
    let mut out = OUT.lock().unwrap();
    writeln!(out.as_mut().unwrap(), "@@{case}\t{kind}\t{}", text.replace('\n', "\\n").replace('\t', " ")).unwrap();
}

fn run(case: &str, dir: &Path) {
    let clean = |text: String| text.replace(&dir.display().to_string(), "$DIR");
    let mut output = match syn_parser::try_run_phases_and_merge(dir) {
        Ok(output) => output,
        Err(error) => {
            emit(case, "PARSE_ERR", &clean(format!("{error}")));
            emit(case, "PARSE_ERR_DBG", &clean(format!("{error:?}")));
            return;
        }
    };
    let graph = output.extract_merged_graph().expect("merged graph");
    let trees = output.extract_module_trees();
    emit(case, "macro_calls", &clean(format!("{:?}", graph.graph.macro_calls)));
    emit(case, "foreign_types", &clean(format!("{:?}", graph.graph.foreign_types)));
    emit(case, "G:impls", &clean(format!("{:?}", graph.graph.impls)));
    emit(case, "G:traits", &clean(format!("{:?}", graph.graph.traits)));
    emit(case, "G:functions", &clean(format!("{:?}", graph.graph.functions)));
    emit(case, "crate_context", &clean(format!("{:?}", graph.crate_context)));
    match syn_parser::resolve::type_resolution_v2::resolve_types_of_trees(&graph, &trees) {
        Ok(reports) => {
            for report in &reports {
                for unresolved in &report.unresolved {
                    emit(case, "UNRES", &format!("{:?}", unresolved));
                }
            }
        }
        Err(error) => emit(case, "RESOLVE_ERR", &clean(format!("{error}"))),
    }
    for tree in &trees {
        for import in tree.unresolved_imports() {
            emit(case, "UNRES_IMPORT", &format!("{:?}", import));
        }
    }
    let db = Db::new(MemStorage::default()).unwrap();
    db.initialize().unwrap();
    create_schema_all(&db).unwrap();
    match transform_parsed_graph(&db, graph, &trees) {
        Ok(change) => {
            // `removed`, `files` and `rows` are noise; whatever else a side has is printed.
            emit(case, "CHANGE", &clean(format!("{change:?}")));
        }
        Err(error) => {
            emit(case, "STORE_ERR", &clean(format!("{error}")));
            return;
        }
    }
    let query = |script: &str| {
        db.run_script(script, BTreeMap::new(), ScriptMutability::Immutable)
            .unwrap_or_else(|error| panic!("{script}: {error}"))
    };
    for relation in query("::relations").rows {
        let name = relation[0].get_str().unwrap().to_string();
        if name.contains(':') || name.starts_with("compilation_unit") {
            continue;
        }
        let columns: Vec<String> = query(&format!("::columns {name}"))
            .rows
            .iter()
            .map(|row| row[0].get_str().unwrap().to_string())
            .collect();
        let timed = columns.iter().any(|column| column == "at");
        let named: Vec<_> = columns.into_iter().filter(|column| column != "at").collect();
        let list = named.join(", ");
        let now = if timed { " @ 'NOW'" } else { "" };
        let rows = query(&format!("?[{list}] := *{name}{{ {list}{now} }}"));
        if rows.rows.is_empty() {
            continue;
        }
        emit(case, &format!("T:{name}"), &clean(rows.into_json().to_string()));
    }
    if case.starts_with("p05neg") {
        let ids = query("?[kind, name, id] := *trait{ id, name @ 'NOW' }, kind = 'trait'\n?[kind, name, id] := *struct{ id, name @ 'NOW' }, kind = 'struct'\n?[kind, name, id] := *impl{ id, self_type @ 'NOW' }, *type_relation{ source_id: self_type, target_id @ 'NOW' }, *struct{ id: target_id, name @ 'NOW' }, kind = 'impl for'").rows;
        let name_of = |id: uuid::Uuid| ids.iter().find(|row| row[2] == DataValue::Uuid(cozo::UuidWrapper(id))).map(|row| format!("{:?} {:?}", row[0], row[1]));
        let database = ploke_db::Database::new(db.clone());
        for row in ids.iter().filter(|row| row[0].get_str() != Some("impl for")) {
            let DataValue::Uuid(id) = &row[2] else { panic!() };
            let found = database.expand_type_context(ploke_db::TypeContextSeed::Target(id.0), Default::default()).unwrap();
            for hit in found { emit(case, "CTX", &format!("seed {:?} {:?} -> {:?} {:?}", row[0], row[1], hit.relation, name_of(hit.node_id))); }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let only = args.get(2).cloned().unwrap_or_default();
    let mark = std::env::var("TRUTH_MARK").unwrap_or_default();
    let file = std::fs::OpenOptions::new().create(true).append(true).open(&args[1]).unwrap();
    *OUT.lock().unwrap() = Some(file);
    let cases = format!("\n{}", std::fs::read_to_string(&args[0]).unwrap());
    std::panic::set_hook(Box::new(|info| eprintln!("PANIC {info}")));
    for case in cases.split("\n#### ").skip(1) {
        let (head, body) = case.split_once('\n').unwrap();
        let (name, editions) = head.split_once('|').unwrap();
        if !name.trim().starts_with(&only) {
            continue;
        }
        for edition in editions.split_whitespace() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("pkg");
            std::fs::create_dir_all(dir.join("src")).unwrap();
            std::fs::write(
                dir.join("Cargo.toml"),
                format!("[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"{edition}\"\n"),
            )
            .unwrap();
            for file in format!("\n{body}").split("\n==== ").skip(1) {
                let (path, text) = file.split_once('\n').unwrap();
                let path = dir.join(path.trim());
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                if text.starts_with("!DIR") {
                    let _ = std::fs::remove_file(&path);
                    std::fs::create_dir_all(&path).unwrap();
                } else if text.starts_with("!NONUTF8") {
                    std::fs::write(&path, b"[package]\nname = \"\xff\xfe\"\n").unwrap();
                } else if text.starts_with("!NONE") {
                    let _ = std::fs::remove_file(&path);
                } else {
                    std::fs::write(&path, text.replace("$EDITION", edition)).unwrap();
                }
            }
            let id = format!("{}{mark}@{edition}", name.trim());
            let outcome = std::panic::catch_unwind(|| run(&id, &dir));
            if let Err(error) = outcome {
                let text = error.downcast_ref::<String>().cloned().or_else(|| {
                    error.downcast_ref::<&str>().map(|text| text.to_string())
                });
                emit(&id, "PANIC", &format!("{text:?}"));
            }
            emit(&id, "END", "");
        }
    }
    if only.is_empty() {
        two_with_one_id();
    }
}

/// Two different items with one ID, put into the graph by hand: an error, or a silent loss?
fn two_with_one_id() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    let manifest = "[package]\nname = \"two\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    std::fs::write(tmp.path().join("Cargo.toml"), manifest).unwrap();
    std::fs::write(tmp.path().join("src/lib.rs"), "pub fn first() {}\npub fn second() {}\n").unwrap();
    let mut output = syn_parser::try_run_phases_and_merge(tmp.path()).unwrap();
    let mut graph = output.extract_merged_graph().unwrap();
    let trees = output.extract_module_trees();
    let mut copy = graph.graph.functions[1].clone();
    copy.name = "impostor".into();
    graph.graph.functions.push(copy);
    let db = Db::new(MemStorage::default()).unwrap();
    db.initialize().unwrap();
    create_schema_all(&db).unwrap();
    let outcome = match transform_parsed_graph(&db, graph, &trees) {
        Ok(_) => "stored".to_string(),
        Err(error) => format!("ERROR {error}"),
    };
    emit("t16twokeys@2021", "TWO", &outcome);
    emit("t16twokeys@2021", "END", "");
}
