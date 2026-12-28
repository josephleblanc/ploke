//! Compares the items counted as waiting for an embedding with those the indexer can fetch, and times
//! building the keyword index with code. To run: copy to crates/ploke-tui/examples/, then
//! `cargo run -p ploke-tui --example pending_reach -- <package dir>...`
use ploke_db::multi_embedding::db_ext::EmbeddingExt;
use ploke_db::{Database, NodeType, bm25_index::bm25_service};
use ploke_embed::{
    indexer::{EmbeddingProcessor, read_all_snippets},
    runtime::EmbeddingRuntime,
};
use ploke_rag::{RagConfig, RagService};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

#[tokio::main]
async fn main() {
    for arg in std::env::args().skip(1) {
        let path = Path::new(&arg);
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Ok(files) = syn_parser::try_run_phases_and_resolve(path) else {
            println!("{name} parse_err");
            continue;
        };
        let Ok(mut out) = syn_parser::merge_parsed_files(files) else {
            println!("{name} merge_err");
            continue;
        };
        let graph = out.extract_merged_graph().unwrap();
        let trees = out.extract_module_trees();
        let db = Database::init_with_schema().unwrap();
        if let Err(e) = ploke_transform::transform::transform_parsed_graph(&db, graph, &trees) {
            println!("{name} store_err {e}");
            continue;
        }
        let db = Arc::new(db);
        let set = db.with_active_set(|set| set.clone()).unwrap();
        db.ensure_embedding_set_relation().unwrap();
        db.put_embedding_set(&set).unwrap();
        db.ensure_vector_embedding_relation(&set).unwrap();
        let pending = db.count_unembedded_nonfiles().unwrap();
        let mut unreachable = Vec::new();
        let mut fetched = 0;
        for ty in NodeType::primary_and_assoc_nodes() {
            let got = db
                .get_rel_with_cursor(ty, 1_000_000, uuid::Uuid::nil())
                .unwrap()
                .v
                .len();
            let all = db
                .raw_query(&format!(
                    "?[count(id)] := *{}{{id @ 'NOW'}}",
                    ty.relation_str()
                ))
                .unwrap();
            let all = all.rows.first().and_then(|r| r[0].get_int()).unwrap_or(0);
            fetched += got;
            if ty != NodeType::Module && all != got as i64 {
                unreachable.push(format!("{}:{got}/{all}", ty.relation_str()));
            }
        }
        let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
            Arc::clone(&db.active_embedding_set),
            EmbeddingProcessor::new_mock(),
        ));
        let io = ploke_io::IoManagerHandle::new();
        let start = Instant::now();
        let snippets = read_all_snippets(&db, &io).await.unwrap();
        let read = start.elapsed().as_millis();
        let total = db.get_common_nodes().unwrap().rows.len();
        let found = snippets.len();
        drop(snippets);
        let bm25 = bm25_service::start_default(Arc::clone(&db)).unwrap();
        let rag = RagService::new_full(Arc::clone(&db), embedder, io, RagConfig::default(), bm25)
            .unwrap();
        let start = Instant::now();
        rag.bm25_rebuild().await.unwrap();
        while !matches!(
            rag.bm25_status().await,
            Ok(bm25_service::Bm25Status::Ready { .. })
        ) {
            if start.elapsed() > Duration::from_secs(60) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let same = if fetched == pending {
            "same"
        } else {
            "DIFFERENT"
        };
        println!(
            "{name} {same} pending={pending} fetched={fetched} {unreachable:?} code={found}/{total} read_ms={read} rebuild_ms={}",
            start.elapsed().as_millis()
        );
    }
}
