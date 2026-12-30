//! Stores packages one by one, and writes what search has of each: all items with their texts, the list of items without
//! a vector, and what the keyword index finds for the words in the names, with the scores.
//! keyrows <out folder> <first> <count>, for `rows.sh`
use ploke_core::{ItemText, RetrievalScope};
use ploke_db::{Database, bm25_index::Bm25Indexer};
use ploke_transform::transform::transform_parsed_graph;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use syn_parser::resolve::type_resolution_v2::resolve_types_of_trees;
use uuid::Uuid;

fn texts<'a>(nodes: &'a [ItemText]) -> HashMap<Uuid, String> {
    let mut files: HashMap<&'a Path, String> = HashMap::new();
    let text = |node: &'a ItemText| match node {
        ItemText::InFile(item) => {
            let file = files.entry(&item.file_path);
            let file = file.or_insert_with(|| std::fs::read_to_string(&item.file_path).unwrap());
            (item.id, file[item.start_byte..item.end_byte].to_string())
        }
        ItemText::Made(item) => (item.id, item.text.clone()),
        ItemText::Docs(item) => (item.id, item.text.clone()),
    };
    nodes.iter().map(text).collect()
}
fn dump(dir: &Path, out: &mut String) -> Result<String, String> {
    let mut output = syn_parser::try_run_phases_and_merge(dir).map_err(|e| format!("PARSE {e}"))?;
    let graph = output.extract_merged_graph().ok_or("NOGRAPH")?;
    let trees = output.extract_module_trees();
    resolve_types_of_trees(&graph, &trees).map_err(|e| format!("TYPES {e}"))?;
    let db = Database::init_with_schema().map_err(|e| format!("SCHEMA {e}"))?;
    transform_parsed_graph(&db, graph, &trees).map_err(|e| format!("STORE {e}"))?;
    ploke_db::create_index_primary(&db).map_err(|e| format!("VECTORS {e}"))?;
    let nodes = db
        .get_all_snippet_nodes()
        .map_err(|e| format!("NODES {e}"))?;
    let index = Bm25Indexer::rebuild_from_db(&db, &texts(&nodes));
    let index = index.map_err(|e| format!("INDEX {e}"))?;
    for node in &nodes {
        let _ = writeln!(out, "{node:?}");
    }
    let pending = db.list_pending().map_err(|e| format!("PENDING {e}"))?;
    // Which batch has an item may change, and not what is read of it
    let mut read = Vec::new();
    for batch in pending.chunks(32) {
        let parts = db.read_pending(batch).map_err(|e| format!("READ {e}"))?;
        for part in parts {
            let ty = part.ty;
            read.extend(part.into_items().map(|item| format!("{ty:?} {item:?}")));
        }
    }
    read.extend(pending.iter().map(|item| format!("{item:?}")));
    read.sort();
    for line in &read {
        let _ = writeln!(out, "{line}");
    }
    let names = nodes.iter().map(|node| node.name());
    let words = names.flat_map(|name| name.split(|c: char| !c.is_alphanumeric()));
    let words: BTreeSet<_> = words.collect();
    for word in words.iter().step_by(1 + words.len() / 200) {
        let found = index.search(word, usize::MAX, RetrievalScope::LoadedWorkspace);
        let found = found.into_iter();
        let mut found: Vec<_> = found.map(|doc| (doc.id, doc.score.to_bits())).collect();
        found.sort();
        let _ = writeln!(out, "{word}: {found:?}");
    }
    let mean = index.compute_avgdl_from_staged();
    let _ = writeln!(out, "mean {}", mean.to_bits());
    Ok(format!(
        "nodes={} pending={} docs={}",
        nodes.len(),
        pending.len(),
        index.doc_count()
    ))
}
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(&args[0]);
    std::fs::create_dir_all(&out).unwrap();
    let sources = PathBuf::from(std::env::var("HOME").unwrap()).join(".cargo/registry/src");
    let reg = std::fs::read_dir(sources)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut names: Vec<String> = match args.len() {
        3 => std::fs::read_dir(&reg)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
        _ => args[3..].to_vec(),
    };
    names.sort();
    let (first, count): (usize, usize) = (args[1].parse().unwrap(), args[2].parse().unwrap());
    std::panic::set_hook(Box::new(|i| {
        let t = format!("{i}");
        eprintln!("PANIC {}", t.replace('\n', " "));
    }));
    for name in names
        .into_iter()
        .skip(first)
        .step_by(args.get(3).map_or(1, |_| 1))
        .take(count)
    {
        let file = out.join(format!("{name}.gz"));
        let done = out.join(format!("{name}.st"));
        if done.exists() {
            continue;
        }
        // Written first, so that an abort leaves a trace.
        std::fs::write(&done, "ABORT").unwrap();
        let dir = if Path::new(&name).is_absolute() {
            PathBuf::from(&name)
        } else {
            reg.join(&name)
        };
        let start = std::time::Instant::now();
        let thread = std::thread::Builder::new()
            .stack_size(512 << 20)
            .spawn(move || {
                let mut text = String::new();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    dump(&dir, &mut text)
                }));
                let r = match r {
                    Ok(r) => r,
                    Err(p) => Err(format!(
                        "PANIC {}",
                        p.downcast_ref::<String>()
                            .cloned()
                            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                            .unwrap_or_default()
                    )),
                };
                (r, text)
            })
            .unwrap();
        let (r, text) = thread.join().unwrap();
        let ms = start.elapsed().as_millis();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        let hash = hasher.finish();
        if std::env::var("DUMP").is_ok() {
            std::fs::write(&file, &text).unwrap();
        }
        let line = match r {
            Ok(s) => format!("OK\t{hash:016x}\t{s}\t{ms}"),
            Err(e) => format!(
                "ERR\t{hash:016x}\t{}\t{ms}",
                e.replace(['\n', '\t'], " ")
                    .chars()
                    .take(3000)
                    .collect::<String>()
            ),
        };
        std::fs::write(&done, line).unwrap();
    }
}
