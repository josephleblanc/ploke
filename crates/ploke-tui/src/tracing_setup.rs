use std::fmt as std_fmt;
use std::sync::OnceLock;
use std::time::Instant;

use chrono::Local;
use fmt::format::{FmtSpan, Writer};
use fmt::time::FormatTime;
use ploke_test_utils::workspace_root;

use tracing::Level;
use tracing_appender::non_blocking::WorkerGuard;

use tracing_subscriber::filter;
use tracing_subscriber::filter::FilterExt;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

/// A tracing target for items related to tracking messages in the conversation history, present
/// in:
///     - app_state/handlers/chat.rs
pub const CHAT_TARGET: &str = "chat_tracing_target";
/// Dedicated target for low-level message update lifecycle traces
pub const MESSAGE_UPDATE_TARGET: &str = "message-update";
/// Dedicated target for finish reason handling in the chat loop
pub const FINISH_REASON_TARGET: &str = "finish-reason";
/// Dedicated target for tool-call tracing (tool requests + interpreted params + results)
pub const TOOL_CALL_TARGET: &str = "tool-calls";
/// Dedicated target for token estimation vs usage diagnostics (opt-in)
pub const TOKENS_TARGET: &str = "tokens";
/// Dedicated target for raw serialized full chat responses.
pub const FULL_RESPONSE_TARGET: &str = "llm-full-response";

static TRACING_START: OnceLock<Instant> = OnceLock::new();

pub struct LoggingGuards {
    /// Guard for the main app log
    pub main: WorkerGuard,
    /// Guard for the embed pipeline log
    pub embed_pipeline: WorkerGuard,
    /// Guard for the API-only log
    pub api: WorkerGuard,
    /// Guard for the chat-only log
    pub chat: WorkerGuard,
    /// Guard for the message-update-only log
    pub message_update: WorkerGuard,
    /// Guard for the finish-reason-only log
    pub finish_reason: WorkerGuard,
    /// Guard for the tool-calls-only log
    pub tool_calls: WorkerGuard,
    /// Guard for token diagnostics log
    pub tokens: WorkerGuard,
}

pub fn init_tracing() -> LoggingGuards {
    // -------- Main app log (unchanged from your version) --------
    // Default to conservative levels to keep noise down; users can override with RUST_LOG.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("debug_dup=error,read_file=error"));

    let mut log_dir = workspace_root();
    log_dir.push("crates/ploke-tui/logs");
    std::fs::create_dir_all(&log_dir).expect("Failed to create logs directory");

    let level = Level::INFO;
    let targets = filter::Targets::new()
        .with_target("ploke_tui", level)
        .with_target("ploke_db", level)
        .with_target("ploke_embed", level)
        .with_target("embed-pipeline", level)
        .with_target("ploke_io", level)
        .with_target("ploke_transform", level)
        .with_target("ploke_rag", level)
        .with_target("chat-loop", Level::TRACE)
        .with_target("chat_http", level)
        .with_target(CHAT_TARGET, Level::TRACE)
        .with_target(MESSAGE_UPDATE_TARGET, Level::TRACE)
        .with_target("api_json", Level::TRACE)
        .with_target(FINISH_REASON_TARGET, Level::TRACE)
        .with_target(TOOL_CALL_TARGET, Level::TRACE)
        .with_target(TOKENS_TARGET, Level::TRACE)
        .with_target("cozo", Level::ERROR)
        .with_default(LevelFilter::WARN);

    // Use a per-run log file so each TUI session is isolated.
    let run_id = format!(
        "{}_{}",
        Local::now().format("%Y%m%d_%H%M%S"),
        std::process::id()
    );
    let file_appender = tracing_appender::rolling::never(&log_dir, format!("ploke_{run_id}.log"));
    let (non_blocking_file, main_guard) = tracing_appender::non_blocking(file_appender);

    let common_fmt = fmt::layer()
        .with_target(true)
        .with_level(true)
        .with_target(true)
        .with_file(true)
        .with_line_number(true)
        .with_timer(WallAndElapsedTimer)
        .with_thread_ids(false)
        // .with_span_events(FmtSpan::CLOSE)
        .with_ansi(false);

    let main_layer = common_fmt.with_writer(non_blocking_file);

    // -------- Embed pipeline log (embeddings + indexing requests) --------
    let embed_pipeline_appender =
        tracing_appender::rolling::never(&log_dir, format!("embed_pipeline_{run_id}.log"));
    let (embed_pipeline_non_blocking, embed_pipeline_guard) =
        tracing_appender::non_blocking(embed_pipeline_appender);
    let embed_pipeline_layer = fmt::layer()
        .with_target(true)
        .with_level(true)
        .with_file(true)
        .with_line_number(true)
        .with_timer(WallAndElapsedTimer)
        .with_thread_ids(false)
        .with_ansi(false)
        .with_writer(embed_pipeline_non_blocking);
    let only_embed_pipeline = filter::Targets::new().with_target("embed-pipeline", Level::TRACE);

    // -------- API-only pretty JSON log --------
    // Separate per-run file just for API responses
    let api_appender =
        tracing_appender::rolling::never(&log_dir, format!("api_responses_{run_id}.log"));
    let (api_non_blocking, api_guard) = tracing_appender::non_blocking(api_appender);

    // Keep this payload-only: readers expect the file to contain API bodies without log prefixes.
    let api_layer = fmt::layer()
        .with_writer(api_non_blocking)
        .with_ansi(false)
        .with_level(false)
        .with_target(false)
        .with_thread_ids(false)
        .with_thread_names(false)
        .with_file(false)
        .with_line_number(false)
        .without_time();

    // Filter so this layer only receives events you tag with target="api_json"
    let only_api_json = filter::Targets::new().with_target("api_json", Level::TRACE);

    // -------- Chat-only log (conversational context, separate from API payloads) --------
    let chat_appender = tracing_appender::rolling::never(&log_dir, format!("chat_{run_id}.log"));
    let (chat_non_blocking, chat_guard) = tracing_appender::non_blocking(chat_appender);
    let chat_layer = fmt::layer()
        .with_writer(chat_non_blocking)
        .with_ansi(false)
        .with_level(true)
        .with_target(true)
        .with_thread_ids(false)
        .with_thread_names(false)
        .with_file(false)
        .with_line_number(false)
        .with_timer(WallAndElapsedTimer);
    let only_chat = filter::Targets::new().with_target(CHAT_TARGET, Level::TRACE);

    // -------- Message update log (focus on message lifecycle updates) --------
    let message_update_appender =
        tracing_appender::rolling::never(&log_dir, format!("message_update_{run_id}.log"));
    let (message_update_non_blocking, message_update_guard) =
        tracing_appender::non_blocking(message_update_appender);
    let message_update_layer = fmt::layer()
        .with_writer(message_update_non_blocking)
        .with_ansi(false)
        .with_level(true)
        .with_target(true)
        .with_thread_ids(true)
        .with_thread_names(true)
        .with_timer(WallAndElapsedTimer);
    let only_message_updates =
        filter::Targets::new().with_target(MESSAGE_UPDATE_TARGET, Level::TRACE);

    // -------- Finish reason log (FinishReason handling in chat loop) --------
    let finish_reason_appender =
        tracing_appender::rolling::never(&log_dir, format!("finish_reason_{run_id}.log"));
    let (finish_reason_non_blocking, finish_reason_guard) =
        tracing_appender::non_blocking(finish_reason_appender);
    let finish_reason_layer = fmt::layer()
        .with_writer(finish_reason_non_blocking)
        .with_ansi(false)
        .with_level(true)
        .with_target(true)
        .with_thread_ids(false)
        .with_thread_names(false)
        .with_file(true)
        .with_line_number(true)
        .with_timer(WallAndElapsedTimer);
    let only_finish_reason = filter::Targets::new().with_target(FINISH_REASON_TARGET, Level::TRACE);

    // -------- Tool call log (tool requests + params + results) --------
    let tool_calls_appender =
        tracing_appender::rolling::never(&log_dir, format!("tool_calls_{run_id}.log"));
    let (tool_calls_non_blocking, tool_calls_guard) =
        tracing_appender::non_blocking(tool_calls_appender);
    let tool_calls_layer = fmt::layer()
        .with_writer(tool_calls_non_blocking)
        .with_ansi(false)
        .with_level(true)
        .with_target(true)
        .with_thread_ids(false)
        .with_thread_names(false)
        .with_file(false)
        .with_line_number(false)
        .with_timer(WallAndElapsedTimer);
    let only_tool_calls = filter::Targets::new().with_target(TOOL_CALL_TARGET, Level::TRACE);

    // -------- Token diagnostics log (estimate inputs, requests, usage) --------
    let tokens_appender =
        tracing_appender::rolling::never(&log_dir, format!("tokens_{run_id}.log"));
    let (tokens_non_blocking, tokens_guard) = tracing_appender::non_blocking(tokens_appender);
    let tokens_layer = fmt::layer()
        .with_writer(tokens_non_blocking)
        .with_ansi(false)
        .with_level(true)
        .with_target(true)
        .with_thread_ids(false)
        .with_thread_names(false)
        .with_file(false)
        .with_line_number(false)
        .with_timer(WallAndElapsedTimer);
    let only_tokens = filter::Targets::new().with_target(TOKENS_TARGET, Level::TRACE);

    let main_filter = targets.or(filter).and(filter::filter_fn(|metadata| {
        !matches!(metadata.target(), "api_json" | FULL_RESPONSE_TARGET)
    }));

    // A list of boxed layers, and not one `with` for each: that puts the type of all layers before it into each layer, several
    // times. With eight of them, names of functions were longer than 1 MB, and debug information made each program 700 MB larger.
    let layers = vec![
        main_layer.with_filter(main_filter).boxed(), // normal app logs -> ploke.log
        embed_pipeline_layer
            .with_filter(only_embed_pipeline)
            .boxed(),
        api_layer.with_filter(only_api_json).boxed(), // api_json events -> api_responses.log
        chat_layer.with_filter(only_chat).boxed(),    // chat events -> chat_*.log
        message_update_layer
            .with_filter(only_message_updates)
            .boxed(), // message update events -> message_update_*.log
        finish_reason_layer.with_filter(only_finish_reason).boxed(), // finish reason events -> finish_reason_*.log
        tool_calls_layer.with_filter(only_tool_calls).boxed(), // tool call events -> tool_calls_*.log
        tokens_layer.with_filter(only_tokens).boxed(),         // token diag events -> tokens_*.log
    ];
    let _ = tracing_subscriber::registry().with(layers).try_init();

    LoggingGuards {
        main: main_guard,
        embed_pipeline: embed_pipeline_guard,
        api: api_guard,
        chat: chat_guard,
        message_update: message_update_guard,
        finish_reason: finish_reason_guard,
        tool_calls: tool_calls_guard,
        tokens: tokens_guard,
    }
}

pub fn init_tracing_tests(level: Level) -> WorkerGuard {
    let env_filter = format!(
        "{},ploke_db=error,cozo=error,tokenizer=error,candle_transformers=error,hyper_util=error",
        level
    );
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(&env_filter)); // Default to 'info' level

    // File appender with custom timestamp format
    let log_dir = "test-logs";
    std::fs::create_dir_all(log_dir).expect("Failed to create logs directory");
    let file_appender = tracing_appender::rolling::hourly(log_dir, "ploke.log");
    let (non_blocking_file, file_guard) = tracing_appender::non_blocking(file_appender);

    // Common log format builder
    let fmt_layer = fmt::layer()
        .with_target(true)
        .with_level(true)
        .with_thread_ids(true)
        .with_timer(WallAndElapsedTimer)
        .with_span_events(FmtSpan::CLOSE); // Capture span durations

    let file_subscriber = fmt_layer
        .with_writer(non_blocking_file)
        // .pretty()
        .with_ansi(false);

    // Also log to stderr so test failures print captured diagnostics without requiring manual file inspection.
    let console_subscriber = fmt::layer()
        .with_target(true)
        .with_level(true)
        .with_timer(WallAndElapsedTimer)
        .with_line_number(true)
        .with_thread_ids(true)
        .with_span_events(FmtSpan::CLOSE)
        .with_ansi(true);

    // Use try_init to avoid panicking if a global subscriber is already set (e.g., across tests)
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(file_subscriber)
        .with(console_subscriber.with_writer(std::io::stderr))
        .try_init();

    file_guard
}

#[derive(Clone, Copy, Debug)]
struct WallAndElapsedTimer;

impl FormatTime for WallAndElapsedTimer {
    fn format_time(&self, writer: &mut Writer<'_>) -> std_fmt::Result {
        write!(
            writer,
            "{} elapsed_ms={}",
            Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z"),
            tracing_start().elapsed().as_millis()
        )
    }
}

fn tracing_start() -> &'static Instant {
    TRACING_START.get_or_init(Instant::now)
}
