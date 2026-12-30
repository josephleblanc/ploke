//! What answers about links between packages cost in a workspace: time and tokens, a token as 4 characters.
//!
//! Usage: `link_answers <workspace folder> <kind> <file> <module path> <name>..`, any number of items. With `searches` in
//! the place of the items, ten keyword searches, without and with related items of other packages.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ploke_core::{ArcStr, RetrievalScope};
use ploke_db::Database;
use ploke_db::bm25_index::bm25_service::{self, Bm25Cmd};
use ploke_embed::indexer::EmbeddingProcessor;
use ploke_embed::runtime::EmbeddingRuntime;
use ploke_io::IoManagerHandle;
use ploke_rag::{RagConfig, RagService, RetrievalStrategy, TokenBudget};
use ploke_tui::app_state::handlers::indexing::index_workspace;
use ploke_tui::app_state::{
    AppState, ChatState, ConfigState, IndexTargetDir, RuntimeConfig, SystemState,
};
use ploke_tui::chat_history::ChatHistory;
use ploke_tui::event_bus::{EventBus, EventBusCaps};
use ploke_tui::tools::get_code_edges::{CodeItemEdges, NodeEdgeInfo};
use ploke_tui::tools::{Ctx, Tool};
use tokio::sync::mpsc::Sender;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

const SEARCHES: [&str; 10] = [
    "Database raw_query",
    "embedding set of the active model",
    "retrieval scope of a search",
    "tool call completed event",
    "read a file and check its hash",
    "node id of a function",
    "parse the workspace manifest",
    "context plan snapshot",
    "transform error",
    "item text of a macro call",
];

fn search_service(
    db: &Arc<Database>,
    embedder: &Arc<EmbeddingRuntime>,
    bm25: &Sender<Bm25Cmd>,
    include_outside: bool,
) -> RagService {
    let bm25 = bm25.clone();
    let mut config = RagConfig::default();
    config.type_context.options.include_outside = include_outside;
    let io = IoManagerHandle::new();
    RagService::new_full(Arc::clone(db), Arc::clone(embedder), io, config, bm25)
        .expect("search service")
}

fn app() -> Arc<AppState> {
    let db = Arc::new(Database::init_with_schema().expect("empty database"));
    let embedder = Arc::new(EmbeddingRuntime::from_shared_set(
        Arc::clone(&db.active_embedding_set),
        EmbeddingProcessor::new_mock(),
    ));
    let bm25 = bm25_service::start(Arc::clone(&db), 0.0).expect("keyword index");
    let rag = search_service(&db, &embedder, &bm25, true);
    Arc::new(AppState {
        chat: ChatState::new(ChatHistory::new()),
        config: ConfigState::new(RuntimeConfig::default()),
        system: SystemState::default(),
        indexing_state: RwLock::new(None),
        indexer_task: None,
        indexing_control: Arc::new(Mutex::new(None)),
        db,
        embedder,
        io_handle: IoManagerHandle::new(),
        proposals: RwLock::new(HashMap::new()),
        create_proposals: RwLock::new(HashMap::new()),
        rag: Some(Arc::new(rag)),
        budget: TokenBudget::default(),
    })
}

fn milliseconds(time: Duration) -> f64 {
    time.as_micros() as f64 / 1000.0
}

async fn ask(state: &Arc<AppState>, item: &[String]) {
    let [kind, file, module, name] = item else {
        panic!("an item has four parts: {item:?}")
    };
    let arguments = serde_json::json!({
        "item_name": name, "file_path": file, "node_kind": kind, "module_path": module,
    })
    .to_string();
    let mut best = Duration::MAX;
    let mut content = String::new();
    for _ in 0..5 {
        let params = CodeItemEdges::deserialize_params(&arguments).expect("arguments");
        let ctx = Ctx {
            state: Arc::clone(state),
            event_bus: Arc::new(EventBus::new(EventBusCaps::default())),
            request_id: Uuid::new_v4(),
            parent_id: Uuid::new_v4(),
            call_id: ArcStr::from("cost"),
        };
        let start = Instant::now();
        let result = CodeItemEdges::execute(params, ctx)
            .await
            .expect("an answer");
        best = best.min(start.elapsed());
        content = result.content;
    }
    let answer: NodeEdgeInfo = serde_json::from_str(&content).expect("a result");
    let links = serde_json::to_string(&answer.links).expect("text");
    let id = answer.node_info.id;
    let time = |work: &dyn Fn()| {
        let times = (0..10).map(|_| {
            let start = Instant::now();
            work();
            start.elapsed()
        });
        milliseconds(times.min().expect("ten times"))
    };
    let users = time(&|| drop(ploke_db::package_links::users_of(&state.db, id).expect("users")));
    let uses = time(&|| drop(ploke_db::package_links::uses_of(&state.db, id).expect("uses")));
    use ploke_db::{helpers, macro_calls, neighbors};
    let path: Vec<_> = module.split("::").map(str::to_string).collect();
    let full = std::fs::canonicalize(file).expect("a file");
    println!(
        "lookup {:.1} edges {:.1} neighbors {:.1} made_by {:.1} gaps_in {:.1} ms",
        time(&|| drop(
            helpers::find_item_texts(&state.db, kind, Some(&full), &path, name).expect("an item")
        )),
        time(&|| drop(
            helpers::graph_resolve_edges(&state.db, kind, &full, &path, name).expect("edges")
        )),
        time(&|| drop(neighbors::neighbors(&state.db, id).expect("neighbors"))),
        time(&|| drop(macro_calls::made_by(&state.db, id).expect("a call"))),
        time(&|| drop(macro_calls::gaps_in(&state.db, id).expect("gaps"))),
    );
    println!(
        "{kind} {name}: whole answer {} tokens in {:.1} ms; links {} tokens; users_of {users:.2} ms, uses_of {uses:.2} ms\n{links}\n",
        content.len() / 4,
        milliseconds(best),
        links.len() / 4,
    );
}

/// Parts, tokens and time of each search, and what the links between packages bring.
async fn search(state: &Arc<AppState>) {
    let bm25 = bm25_service::start(Arc::clone(&state.db), 0.0).expect("keyword index");
    let services = [false, true]
        .map(|include_outside| search_service(&state.db, &state.embedder, &bm25, include_outside));
    for service in &services {
        service.bm25_rebuild().await.expect("a rebuild");
        service
            .bm25_status_with_timeout(Duration::from_secs(60))
            .await
            .expect("keyword index");
    }
    let roots: BTreeMap<_, _> = state
        .db
        .list_crate_context_rows()
        .expect("crates")
        .into_iter()
        .map(|found| (found.root_path, found.name))
        .collect();
    let package = |file: &str| {
        let found = roots
            .iter()
            .rev()
            .find(|(root, _)| Path::new(file).starts_with(root));
        found.map_or("?", |(_, name)| name.as_str())
    };
    // As in the app
    let budget = TokenBudget {
        max_total: 8196,
        per_part_max: 256,
        ..TokenBudget::default()
    };
    let mut sums = [[0.0; 3]; 2];
    for query in SEARCHES {
        let mut shown = Vec::new();
        for (service, sum) in services.iter().zip(&mut sums) {
            let mut best = Duration::MAX;
            let mut found = None;
            for _ in 0..5 {
                let start = Instant::now();
                let strategy = RetrievalStrategy::Sparse { strict: Some(true) };
                let context = service.get_context(
                    query,
                    15,
                    &budget,
                    &strategy,
                    RetrievalScope::LoadedWorkspace,
                );
                found = Some(context.await.expect("a context"));
                best = best.min(start.elapsed());
            }
            let parts = found.expect("a context").parts;
            let tokens: usize = parts.iter().map(|part| part.text.len() / 4).sum();
            *sum = [
                sum[0] + parts.len() as f64,
                sum[1] + tokens as f64,
                sum[2] + milliseconds(best),
            ];
            println!(
                "{query}: {} parts, {tokens} tokens, {:.1} ms",
                parts.len(),
                milliseconds(best)
            );
            let names = parts.iter().map(|part| {
                let how = part.type_context.as_ref().map_or("hit".to_string(), |how| {
                    format!("{:?} {}", how.relation, how.distance)
                });
                (
                    part.id,
                    format!(
                        "{} {} ({how})",
                        package(part.file_path.as_ref()),
                        part.canon_path.as_ref()
                    ),
                )
            });
            shown.push(names.collect::<BTreeMap<_, _>>());
        }
        let ids = |at: usize| shown[at].keys().copied().collect::<BTreeSet<_>>();
        for (sign, from, to) in [("-", 0, 1), ("+", 1, 0)] {
            for id in ids(from).difference(&ids(to)) {
                println!("  {sign} {}", shown[from][id]);
            }
        }
    }
    for sum in sums {
        let [parts, tokens, time] = sum.map(|sum| sum / SEARCHES.len() as f64);
        println!("mean: {parts} parts, {tokens} tokens, {time:.1} ms");
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, items @ ..] = &args[..] else {
        panic!(
            "usage: link_answers <workspace folder> searches | <kind> <file> <module path> <name>.."
        );
    };
    let root = std::fs::canonicalize(folder).expect("a folder");
    let state = app();
    let bus = Arc::new(EventBus::new(EventBusCaps::default()));
    index_workspace(&state, &bus, Some(IndexTargetDir::new(root)), true).await;
    match items {
        [only] if only == "searches" => search(&state).await,
        items => {
            for item in items.chunks(4) {
                ask(&state, item).await;
            }
        }
    }
}
