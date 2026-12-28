//! Measures how often keyword search returns an item together with something that contains it.
//! To run: copy to crates/ploke-tui/examples/, then `cargo run -p ploke-tui --example overlap -- <absolute package dir>`
use ploke_core::RetrievalScope;
use ploke_db::{Database, bm25_index::bm25_service};
use ploke_embed::{indexer::EmbeddingProcessor, runtime::EmbeddingRuntime};
use ploke_rag::{RagConfig, RagService};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::Arc,
    time::Duration,
};

#[tokio::main]
async fn main() {
    let arg = std::env::args().nth(1).unwrap();
    let path = Path::new(&arg);
    let files = syn_parser::try_run_phases_and_resolve(path).unwrap();
    let mut out = syn_parser::merge_parsed_files(files).unwrap();
    let graph = out.extract_merged_graph().unwrap();
    let trees = out.extract_module_trees();
    let db = Database::init_with_schema().unwrap();
    ploke_transform::transform::transform_parsed_graph(&db, graph, &trees).unwrap();
    let db = Arc::new(db);
    let mut kinds: HashMap<uuid::Uuid, &'static str> = HashMap::new();
    for ty in ploke_db::NodeType::primary_and_assoc_nodes() {
        for row in db
            .raw_query(&format!("?[id] := *{}{{id @ 'NOW'}}", ty.relation_str()))
            .unwrap()
            .rows
        {
            kinds.insert(ploke_db::to_uuid(&row[0]).unwrap(), ty.relation_str());
        }
    }
    let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let bm25 = bm25_service::start_default(Arc::clone(&db)).unwrap();
    let rag = RagService::new_full(
        Arc::clone(&db),
        embedder,
        ploke_io::IoManagerHandle::new(),
        RagConfig::default(),
        bm25,
    )
    .unwrap();
    rag.bm25_rebuild().await.unwrap();
    while !matches!(
        rag.bm25_status().await,
        Ok(bm25_service::Bm25Status::Ready { .. })
    ) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // One query per 1 in 7 functions and methods: its name split into words.
    let nodes = db.get_all_snippet_nodes().unwrap();
    let mut queries: Vec<String> = nodes
        .iter()
        .filter(|n| matches!(kinds[&n.id], "function" | "method"))
        .map(|n| n.name.replace('_', " "))
        .filter(|q| q.contains(' '))
        .collect();
    queries.sort();
    queries.dedup();
    let queries: Vec<String> = queries.into_iter().step_by(7).collect();
    let (mut hits, mut nested, mut with_nested, mut bytes, mut repeated, mut same_text) =
        (0, 0, 0, 0, 0, 0);
    let mut pairs: BTreeMap<String, usize> = BTreeMap::new();
    for q in &queries {
        let found = rag
            .search_bm25_strict(q, 10, RetrievalScope::LoadedWorkspace)
            .await
            .unwrap_or_default();
        let got = db
            .get_snippet_nodes_ordered(found.iter().map(|(id, _)| *id).collect())
            .unwrap();
        hits += got.len();
        let before = nested;
        for (i, a) in got.iter().enumerate() {
            bytes += a.end_byte - a.start_byte;
            if let Some(b) = got.iter().find(|b| {
                b.id != a.id
                    && b.file_path == a.file_path
                    && b.start_byte <= a.start_byte
                    && a.end_byte <= b.end_byte
                    && kinds[&b.id] != kinds[&a.id]
            }) {
                nested += 1;
                repeated += a.end_byte - a.start_byte;
                *pairs
                    .entry(format!("{} in {}", kinds[&a.id], kinds[&b.id]))
                    .or_default() += 1;
            }
            if got[..i]
                .iter()
                .any(|b| b.node_tracking_hash == a.node_tracking_hash)
            {
                same_text += 1;
            }
        }
        if nested > before {
            with_nested += 1;
        }
    }
    println!(
        "{} queries={} hits={hits} nested={nested} queries_with_nested={with_nested} repeated_bytes={repeated}/{bytes} same_text={same_text} {pairs:?}",
        path.file_name().unwrap().to_string_lossy(),
        queries.len()
    );
}
