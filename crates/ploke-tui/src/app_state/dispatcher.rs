use std::str::FromStr;
use std::sync::Arc;

use crate::error::ErrorExt;
use crate::llm::{ModelId, ProviderKey};
use crate::rag::context::process_with_rag;
use crate::{EventBus, MessageUpdatedEvent, RagEvent, rag};
use ploke_core::embeddings::{
    EmbeddingModelId, EmbeddingProviderSlug, EmbeddingSet, EmbeddingShape,
};
use ploke_db::multi_embedding::db_ext::EmbeddingExt;
use ploke_embed::config::{OpenRouterConfig, TruncatePolicy};
use ploke_embed::indexer::{EmbeddingProcessor, EmbeddingSource, IndexStatus, IndexingStatus};
use ploke_embed::providers::openrouter::OpenRouterBackend;
use ploke_llm::embeddings::{EmbeddingInput, EmbeddingRequest, HasEmbeddings};
use ploke_llm::router_only::openrouter::OpenRouter;
use serde::Deserialize;
use tokio::sync::mpsc;
#[cfg(test)]
use tokio::sync::watch;
use tracing::{trace_span, warn};

use super::commands::{
    IndexCmd, IndexResolveError, LoadCmd, LoadResolveError, LoadValidationError, StateCommand,
    Validate, ValidationError, WorkspaceCmd, emit_validation_error, validate_workspace_cmd,
};
use super::core::AppState;
use super::events::SystemEvent;
use super::{IndexTarget, IndexTargetDir};
use super::{database, handlers};
use crate::AppEvent;
use crate::chat_history::MessageKind;
use crate::error::{EventCtx, Message, UiError};
use uuid::Uuid;

fn openrouter_embedding_config(model: &str, dims: usize) -> OpenRouterConfig {
    if model == "mistralai/codestral-embed-2505" {
        OpenRouterConfig {
            model: model.to_string(),
            dimensions: Some(dims),
            request_dimensions: None,
            snippet_batch_size: 100,
            max_in_flight: 2,
            requests_per_second: None,
            max_attempts: 5,
            initial_backoff_ms: 250,
            max_backoff_ms: 10000,
            input_type: Some("code-snippet".into()),
            provider_order: None,
            allow_fallbacks: None,
            timeout_secs: 30,
            truncate_policy: TruncatePolicy::Truncate,
        }
    } else {
        OpenRouterConfig {
            model: model.to_string(),
            dimensions: Some(dims),
            ..Default::default()
        }
    }
}

/// The central command dispatcher for AppState.
///
/// # Validation Contract
///
/// All `StateCommand` handlers MUST validate preconditions before acting.
/// This is where authoritative business logic validation happens because:
/// 1. AppState has full access to `SystemStatus` (not just `try_read`)
/// 2. Validation failures can emit proper `AppEvent::System(SystemEvent::Error)`
/// 3. App (UI thread) must not block on state checks
///
/// **Example:** `SaveDb` must check `has_loaded_crates()` and emit an error
/// event if no workspace is loaded, rather than silently failing or panicking.
///
/// See `execute` in `app/commands/exec.rs` for the forwarding side of this contract.
pub async fn state_manager(
    state: Arc<AppState>,
    mut cmd_rx: mpsc::Receiver<StateCommand>,
    event_bus: Arc<EventBus>,
    context_tx: mpsc::Sender<RagEvent>,
) {
    let add_msg_shortcut = |msg: &str| {
        handlers::chat::add_msg_immediate(
            &state,
            &event_bus,
            Uuid::new_v4(),
            msg.to_string(),
            MessageKind::SysInfo,
        )
    };

    while let Some(cmd) = cmd_rx.recv().await {
        let span = trace_span!("processing", cmd = %cmd.discriminant());
        let _enter = span.enter();
        let name = cmd.discriminant();

        match cmd {
            StateCommand::UpdateMessage { id, update } => {
                handlers::chat::update_message(&state, &event_bus, id, update).await;
            }
            StateCommand::DeleteMessage { id } => {
                handlers::chat::delete_message(&state, &event_bus, id).await;
            }
            StateCommand::DeleteNode { id } => {
                {
                    let mut guard = state.chat.0.write().await;
                    let _ = guard.delete_node(id);
                }
                // No explicit message; UI will redraw on next tick
            }
            StateCommand::AddUserMessage {
                content,
                completion_tx,
                new_user_msg_id,
            } => {
                handlers::chat::add_user_message(
                    &state,
                    &event_bus,
                    new_user_msg_id,
                    content,
                    completion_tx,
                )
                .await;
            }
            StateCommand::AddMessage {
                parent_id,
                child_id,
                content,
                kind,
                target: _,
            } => {
                handlers::chat::add_message(&state, &event_bus, parent_id, child_id, content, kind)
                    .await;
            }
            StateCommand::AddMessageImmediate {
                msg,
                kind,
                new_msg_id,
            } => {
                handlers::chat::add_msg_immediate(&state, &event_bus, new_msg_id, msg, kind).await;
            }
            StateCommand::AddMessageAtTail {
                msg,
                kind,
                new_msg_id,
            } => {
                handlers::chat::add_msg_immediate_at_tail(
                    &state, &event_bus, new_msg_id, msg, kind,
                )
                .await;
            }
            StateCommand::AddMessageTool {
                msg,
                kind,
                new_msg_id,
                tool_call_id,
                tool_payload,
            } => {
                handlers::chat::add_tool_msg_immediate(
                    &state,
                    &event_bus,
                    new_msg_id,
                    msg,
                    tool_call_id,
                    tool_payload,
                )
                .await;
            }
            StateCommand::NavigateList { direction } => {
                handlers::chat::navigate_list(&state, &event_bus, direction).await;
            }
            StateCommand::CreateAssistantMessage {
                new_assistant_msg_id,
                parent_id,
                responder,
            } => {
                handlers::chat::create_assistant_message(
                    &state,
                    &event_bus,
                    parent_id,
                    responder,
                    new_assistant_msg_id,
                )
                .await;
            }

            StateCommand::Index(cmd) => {
                if let Err(e) = handle_index_cmd(&state, &event_bus, cmd).await {
                    emit_index_resolve_error(&state, &event_bus, e).await;
                }
            }

            StateCommand::Load(cmd) => {
                handle_load_cmd(&state, &event_bus, cmd).await;
            }

            StateCommand::IndexTarget {
                target,
                needs_parse,
            } => {
                spawn_index_target(&state, &event_bus, target, needs_parse);
            }

            StateCommand::IndexTargetDir {
                target_dir,
                needs_parse,
            } => {
                spawn_index_workspace(&state, &event_bus, target_dir, needs_parse);
            }
            StateCommand::PauseIndexing => handlers::indexing::pause(&state, &event_bus).await,
            StateCommand::ResumeIndexing => handlers::indexing::resume(&state, &event_bus).await,
            StateCommand::CancelIndexing => handlers::indexing::cancel(&state, &event_bus).await,

            StateCommand::SaveState => {
                handlers::session::save_state(&state, &event_bus).await;
            }

            StateCommand::UpdateDatabase => {
                handlers::db::update_database(&state, &event_bus).await;
            }
            StateCommand::RecordIndexCompleted => {
                state
                    .with_system_txn(|txn| {
                        let loaded_ids = txn.loaded_crate_ids();
                        if loaded_ids.is_empty() {
                            tracing::warn!("Indexing completed but no crates are loaded");
                        }
                        for crate_id in loaded_ids {
                            let version = txn.record_index_complete(crate_id);
                            tracing::debug!(
                                "Indexing complete; crate_id={:?} version={}",
                                crate_id,
                                version
                            );
                        }
                    })
                    .await;
            }

            StateCommand::EmbedMessage {
                new_msg_id,
                completion_rx,
                scan_rx,
            } => {
                process_with_rag(&state, &event_bus, scan_rx, new_msg_id, completion_rx).await;
                // handlers::embedding::handle_embed_message(&state, &context_tx, new_msg_id, completion_rx, scan_rx).await;
            }
            // StateCommand::ProcessWithRag { user_query, strategy, budget } => {
            // }
            StateCommand::SwitchModel { alias_or_id } => {
                handlers::model::switch_model(&state, &event_bus, alias_or_id).await;
            }

            StateCommand::SetEditingPreviewMode { mode } => {
                {
                    let mut cfg = state.config.write().await;
                    cfg.editing.preview_mode = mode;
                }
                let mode_label = match mode {
                    crate::app_state::core::PreviewMode::CodeBlock => "codeblock",
                    crate::app_state::core::PreviewMode::Diff => "diff",
                };
                handlers::chat::add_msg_immediate(
                    &state,
                    &event_bus,
                    Uuid::new_v4(),
                    format!("Edit preview mode set to {}", mode_label),
                    MessageKind::SysInfo,
                )
                .await;
            }
            StateCommand::SetEditingMaxPreviewLines { lines } => {
                {
                    let mut cfg = state.config.write().await;
                    cfg.editing.max_preview_lines = lines;
                }
                handlers::chat::add_msg_immediate(
                    &state,
                    &event_bus,
                    Uuid::new_v4(),
                    format!("Edit preview lines set to {}", lines),
                    MessageKind::SysInfo,
                )
                .await;
            }
            StateCommand::SetEditingAutoConfirm { enabled } => {
                {
                    let mut cfg = state.config.write().await;
                    cfg.editing.auto_confirm_edits = enabled;
                }
                handlers::chat::add_msg_immediate(
                    &state,
                    &event_bus,
                    Uuid::new_v4(),
                    if enabled {
                        "Auto-approval of edits enabled".to_string()
                    } else {
                        "Auto-approval of edits disabled".to_string()
                    },
                    MessageKind::SysInfo,
                )
                .await;
            }

            StateCommand::WriteQuery {
                query_name: _,
                query_content,
            } => {
                handlers::db::write_query(&state, query_content).await;
            }
            StateCommand::ReadQuery {
                query_name,
                file_name,
            } => {
                handlers::db::read_query(&event_bus, query_name, file_name).await;
            }
            StateCommand::SaveDb => {
                let _ = database::save_db(&state, &event_bus).await;
            }
            StateCommand::BatchPromptSearch {
                prompt_file,
                out_file,
                max_hits,
                threshold,
            } => {
                handlers::db::batch_prompt_search(
                    &state,
                    prompt_file,
                    out_file,
                    max_hits,
                    threshold,
                    &event_bus,
                )
                .await;
            }
            StateCommand::LoadDb { workspace_ref } => {
                handlers::db::load_db(&state, &event_bus, workspace_ref).await;
            }
            StateCommand::LoadWorkspaceCrates {
                workspace_ref,
                crate_ref,
            } => {
                handlers::db::load_workspace_crates(&state, &event_bus, workspace_ref, crate_ref)
                    .await;
            }
            StateCommand::WorkspaceStatus => {
                handlers::db::workspace_status(&state, &event_bus).await;
            }
            StateCommand::WorkspaceUpdate => {
                handlers::db::workspace_update(&state, &event_bus).await;
            }
            StateCommand::WorkspaceRemove { crate_ref } => {
                handlers::db::workspace_remove(&state, &event_bus, crate_ref).await;
            }
            StateCommand::ScanForChange { scan_tx } => {
                handlers::db::scan_for_change(&state, &event_bus, scan_tx).await;
            }
            StateCommand::ScanPathsForChange { paths, scan_tx } => {
                handlers::db::scan_paths_for_change(&state, &event_bus, paths, scan_tx).await;
            }

            // NEW: Grouped workspace commands with validation
            StateCommand::Workspace(cmd) => match validate_workspace_cmd(&cmd, &state).await {
                Ok(()) => handle_workspace_cmd(&state, &event_bus, cmd).await,
                Err(error) => {
                    warn!("Workspace command validation failed: {error}");
                    emit_validation_error(&event_bus, error);
                }
            },

            StateCommand::Bm25Rebuild => rag::search::bm25_rebuild(&state, &event_bus).await,
            StateCommand::Bm25Search { query, top_k } => {
                rag::search::bm25_search(&state, &event_bus, query, top_k).await
            }
            StateCommand::HybridSearch { query, top_k } => {
                rag::search::hybrid_search(&state, &event_bus, query, top_k).await
            }
            StateCommand::RagBm25Status => rag::search::bm25_status(&state, &event_bus).await,
            StateCommand::RagBm25Save { path } => {
                rag::search::bm25_save(&state, &event_bus, path).await
            }
            StateCommand::RagBm25Load { path } => {
                rag::search::bm25_load(&state, &event_bus, path).await
            }
            StateCommand::RagSparseSearch {
                req_id,
                query,
                top_k,
                strict,
            } => rag::search::sparse_search(&state, &event_bus, req_id, query, top_k, strict).await,
            StateCommand::RagDenseSearch {
                req_id,
                query,
                top_k,
            } => rag::search::dense_search(&state, &event_bus, req_id, query, top_k).await,
            StateCommand::ApproveEdits { proposal_id } => {
                rag::editing::approve_edits(&state, &event_bus, proposal_id).await;
            }
            StateCommand::DenyEdits {
                proposal_id,
                reason,
            } => {
                rag::editing::deny_edits(&state, &event_bus, proposal_id, reason).await;
            }
            StateCommand::ApprovePendingEdits => {
                rag::editing::approve_pending_edits(&state, &event_bus).await;
            }
            StateCommand::DenyPendingEdits => {
                rag::editing::deny_pending_edits(&state, &event_bus).await;
            }
            StateCommand::ApproveCreations { request_id } => {
                rag::editing::approve_creations(&state, &event_bus, request_id).await;
            }
            StateCommand::DenyCreations { request_id } => {
                rag::editing::deny_creations(&state, &event_bus, request_id).await;
            }
            StateCommand::SelectModelProvider {
                model_id_string,
                provider_key,
            } => {
                // Check registry for model, then
                // Update registry prefs and active runtime selection to match user's choice.
                let mut cfg = state.config.write().await;
                let reg = &mut cfg.model_registry;
                let model_id = match ModelId::from_str(&model_id_string) {
                    Ok(m) => m,
                    Err(e) => {
                        let msg = format!(
                            "Invalid model id: {}, expected `{{auther}}/{{model}}:{{variant}}` where `:{{variant}}` is optional",
                            model_id_string
                        );
                        add_msg_shortcut(&msg).await;
                        continue;
                    }
                };

                reg.select_model_provider(&model_id, provider_key.as_ref());

                let msg = if let Some(provider) = provider_key {
                    // otherwise selected model without provider, which is fine.
                    format!(
                        "Switched active model to {} via provider {}",
                        model_id,
                        provider.slug.as_str()
                    )
                } else {
                    format!(
                        "Switched active model to {} with auto provider selection",
                        model_id
                    )
                };

                // Inform the user and update the UI via events

                // Set active runtime model to the chosen id (includes optional variant)
                cfg.active_model = model_id.clone();
                handlers::chat::add_msg_immediate(
                    &state,
                    &event_bus,
                    Uuid::new_v4(),
                    msg,
                    MessageKind::SysInfo,
                )
                .await;

                event_bus.send(crate::AppEvent::System(SystemEvent::ModelSwitched(
                    model_id,
                )));
            }
            StateCommand::DecrementChatTtl {
                included_message_ids,
            } => {
                let mut chat_history = state.chat.write().await;
                chat_history.decrement_ttl(&included_message_ids);
            }
            StateCommand::SelectEmbeddingModel { model_id, provider } => {
                // TODO:multi-router 2025-12-15
                // Add handling of different routers, match on selected state.router once we add a
                // `router` field to `AppState`
                let client = reqwest::Client::new();
                let embedding_input = EmbeddingInput::Single("test for dims".to_string());
                let req = EmbeddingRequest::<OpenRouter> {
                    model: model_id.clone(),
                    input: embedding_input,
                    ..Default::default()
                };
                let dims =
                    match <OpenRouter as HasEmbeddings>::fetch_validate_dims(&client, &req).await {
                        Ok(d) => d,
                        Err(e) => {
                            e.emit_warning();
                            add_msg_shortcut(&e.to_string()).await;
                            continue;
                        }
                    };
                let old_set_string =
                    match state.db.with_active_set(|old_set| format!("{:?}", old_set)) {
                        Ok(s) => s,
                        Err(e) => {
                            e.emit_error();
                            continue;
                        }
                    };
                let emb_provider = EmbeddingProviderSlug::new_from_str(provider.as_ref());
                let m = model_id.to_string();
                let emb_model_id = EmbeddingModelId::new_from_str(&m);
                let shape = EmbeddingShape::new_dims_default(dims as u32);
                let embedding_set = EmbeddingSet::new(emb_provider, emb_model_id.clone(), shape);
                // Rebuild or reuse embedder based on provider selection.
                let new_embedder = if provider.as_ref().contains("openrouter") {
                    let or_cfg = openrouter_embedding_config(&m, dims as usize);
                    match OpenRouterBackend::new(&or_cfg) {
                        Ok(backend) => Arc::new(EmbeddingProcessor::new(
                            EmbeddingSource::OpenRouter(backend),
                        )),
                        Err(e) => {
                            let err_msg = format!(
                                "Failed to build OpenRouter embedder for {m} ({dims} dims): {e}"
                            );
                            add_msg_shortcut(&err_msg).await;
                            e.emit_error();
                            continue;
                        }
                    }
                } else {
                    match state.embedder.current_processor() {
                        Ok(proc_arc) => proc_arc,
                        Err(e) => {
                            let err_msg = format!(
                                "Failed to read current embedder while switching to {emb_model_id:?}: {e}"
                            );
                            add_msg_shortcut(&err_msg).await;
                            continue;
                        }
                    }
                };

                // WARN if indexing is currently running; hot-swap during runs is risky.
                if matches!(
                    *state.indexing_state.read().await,
                    Some(IndexingStatus {
                        status: IndexStatus::Running,
                        ..
                    })
                ) {
                    warn!(
                        "Embedding set changed while indexing is Running; vectors may mix providers unless rerun."
                    );
                }

                match state
                    .embedder
                    .activate(&state.db, embedding_set, Arc::clone(&new_embedder))
                {
                    Ok(()) => {
                        // Ensure the vector relation exists for the new set before any search/index calls.
                        if let Ok(active_set) = state.embedder.current_active_set() {
                            // Best-effort; errors logged to help diagnose missing relations.
                            if let Err(e) =
                                state.db.ensure_embedding_set_relation().and_then(|_| {
                                    state
                                        .db
                                        .ensure_vector_embedding_relation(&active_set)
                                        .map_err(ploke_error::Error::from)
                                })
                            {
                                warn!(
                                    "Failed to ensure embedding relations for {:?}: {}",
                                    active_set, e
                                );
                            }
                        }
                        let msg = format!(
                            "Database active_embedding_set from previous value {old_set_string} to new value {emb_model_id:?}"
                        );
                        add_msg_shortcut(&msg).await;
                    }
                    Err(e) => {
                        let err_msg = format!(
                            "Runtime error setting active_embedding_set from {old_set_string} to {emb_model_id:?}: {e}"
                        );
                        add_msg_shortcut(&err_msg).await;
                        e.emit_error();
                    }
                };
            }
            StateCommand::UpdateContextTokens { tokens } => {
                let mut chat_guard = state.chat.0.write().await;
                chat_guard.set_current_context_tokens(tokens);
                event_bus.send(MessageUpdatedEvent::new(chat_guard.current).into());
            }
            StateCommand::SetPwd { new_pwd } => {
                // Transaction pattern: compile-time guarantee that lock is not held across await
                let outcome = state
                    .with_system_txn(|txn| {
                        txn.set_pwd(new_pwd);
                    })
                    .await;

                // Dispatch post-commit effects after lock is released
                for effect in outcome.effects {
                    match effect {
                        super::PostCommit::EmitPwdChanged(pwd) => {
                            event_bus.send(crate::AppEvent::System(SystemEvent::PwdChanged(pwd)));
                        }
                    }
                }
            }

            // Nothing handles these yet, which the user is told. Named one by one, so that a command without an arm does
            // not compile.
            StateCommand::ClearHistory { .. }
            | StateCommand::PruneHistory { .. }
            | StateCommand::NewSession
            | StateCommand::SwitchSession { .. }
            | StateCommand::LoadState
            | StateCommand::GenerateLlmResponse { .. }
            | StateCommand::CancelGeneration { .. }
            | StateCommand::NavigateBranch { .. }
            | StateCommand::RagAssembleContext { .. }
            | StateCommand::ProcessWithRag { .. } => {
                emit_validation_error(
                    &event_bus,
                    ValidationError::NotImplemented { command: name },
                );
            }
            #[cfg(test)]
            StateCommand::TestTodo { .. } => {
                emit_validation_error(
                    &event_bus,
                    ValidationError::NotImplemented { command: name },
                );
            }
        };
    }
}

fn spawn_index_workspace(
    state: &Arc<AppState>,
    event_bus: &Arc<EventBus>,
    target_dir: Option<IndexTargetDir>,
    needs_parse: bool,
) {
    let state = Arc::clone(state);
    let event_bus = Arc::clone(event_bus);
    tokio::spawn(async move {
        handlers::indexing::index_workspace(&state, &event_bus, target_dir, needs_parse).await;
    });
}

fn spawn_index_target(
    state: &Arc<AppState>,
    event_bus: &Arc<EventBus>,
    target: Option<IndexTarget>,
    needs_parse: bool,
) {
    let state = Arc::clone(state);
    let event_bus = Arc::clone(event_bus);
    tokio::spawn(async move {
        handlers::indexing::index_target(&state, &event_bus, target, needs_parse).await;
    });
}

async fn handle_index_cmd(
    state: &Arc<AppState>,
    event_bus: &Arc<EventBus>,
    cmd: IndexCmd,
) -> Result<(), IndexResolveError> {
    let resolution = cmd.resolve(state).await?;
    if let Some(focus_root) = resolution.focus_root.clone() {
        state
            .with_system_txn(|txn| {
                txn.set_focus_from_root(focus_root);
            })
            .await;
    }
    spawn_index_workspace(
        state,
        event_bus,
        Some(resolution.target_dir),
        resolution.needs_parse,
    );
    Ok(())
}

async fn handle_load_cmd(state: &Arc<AppState>, event_bus: &Arc<EventBus>, cmd: LoadCmd) {
    let LoadCmd { kind, force, .. } = &cmd;
    tracing::debug!(?kind, force, "Handling load command boundary");

    let resolution = match cmd.resolve(state).await {
        Ok(resolution) => resolution,
        Err(error) => {
            emit_load_resolve_error(state, event_bus, error).await;
            return;
        }
    };

    if let Err(error) = cmd.validate(state, &resolution).await {
        emit_load_validation_error(state, event_bus, error).await;
        return;
    }

    if resolution.replaces_loaded_state {
        emit_load_replace_notice(state, event_bus, &resolution.workspace_ref).await;
    }
    handlers::db::load_db(state, event_bus, resolution.workspace_ref).await;
}

fn load_replace_notice(workspace_ref: &str) -> String {
    format!(
        "Loading snapshot '{workspace_ref}' replaces current in-memory state. Consider using `/save db` first. Similar command: `/load crates <workspace-name-or-id> <crate-name-or-exact-root>` adds one crate to the current loaded workspace."
    )
}

async fn emit_load_replace_notice(
    state: &Arc<AppState>,
    event_bus: &Arc<EventBus>,
    workspace_ref: &str,
) {
    handlers::chat::add_msg_immediate(
        state,
        event_bus,
        Uuid::new_v4(),
        load_replace_notice(workspace_ref),
        MessageKind::SysInfo,
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::load_replace_notice;

    #[test]
    fn load_replace_notice_mentions_replacement_and_options() {
        let msg = load_replace_notice("my_ws");
        assert!(msg.contains("Loading snapshot 'my_ws'"));
        assert!(msg.contains("/save db"));
        assert!(msg.contains("/load crates"));
    }
}

async fn emit_load_validation_error(
    state: &Arc<AppState>,
    event_bus: &Arc<EventBus>,
    error: LoadValidationError,
) {
    let message = error.to_string();
    let recovery = error.recovery_suggestion();
    tracing::error!("Load command failed: {}", message);
    UiError::new_from_message(Message::user_new(message))
        .with_recovery(recovery)
        .format_recovery(|recovery, message| format!("{message}\nConsider using: {recovery}"))
        .send_ui(EventCtx::new_user_facing(event_bus, state))
        .await;
}

async fn emit_load_resolve_error(
    state: &Arc<AppState>,
    event_bus: &Arc<EventBus>,
    error: LoadResolveError,
) {
    let message = error.user_message();
    let recovery = error.recovery_suggestion();
    tracing::error!("Load command failed: {}", message);
    UiError::new_from_message(Message::user_new(message))
        .with_recovery(recovery)
        .format_recovery(|recovery, message| format!("{message}\nConsider using: {recovery}"))
        .send_ui(EventCtx::new_user_facing(event_bus, state))
        .await;
}

async fn emit_index_resolve_error(
    state: &Arc<AppState>,
    event_bus: &Arc<EventBus>,
    error: IndexResolveError,
) {
    // Keep the error direct and the recovery hint indirect.
    let message = error.user_message();
    let recovery = error.recovery_suggestion();
    tracing::error!("Index command failed: {}", message);
    UiError::new_from_message(Message::user_new(message))
        .with_recovery(recovery)
        .format_recovery(|recovery, message| format!("{message}\nConsider using: {recovery}"))
        .send_ui(EventCtx::new_user_facing(event_bus, state))
        .await;
}

/// Handles validated workspace commands.
///
/// This function assumes validation has already been performed by the caller.
/// Each command variant is dispatched to the appropriate handler module.
async fn handle_workspace_cmd(state: &Arc<AppState>, event_bus: &Arc<EventBus>, cmd: WorkspaceCmd) {
    match cmd {
        WorkspaceCmd::SaveDb => database::save_db(state, event_bus).await,
        WorkspaceCmd::LoadDb { workspace_ref } => {
            handlers::db::load_db(state, event_bus, workspace_ref).await
        }
        WorkspaceCmd::LoadWorkspaceCrates {
            workspace_ref,
            crate_ref,
        } => handlers::db::load_workspace_crates(state, event_bus, workspace_ref, crate_ref).await,
        WorkspaceCmd::WorkspaceStatus => handlers::db::workspace_status(state, event_bus).await,
        WorkspaceCmd::WorkspaceUpdate => handlers::db::workspace_update(state, event_bus).await,
        WorkspaceCmd::WorkspaceRemove { crate_ref } => {
            handlers::db::workspace_remove(state, event_bus, crate_ref).await
        }
        WorkspaceCmd::ScanForChange { scan_tx } => {
            handlers::db::scan_for_change(state, event_bus, scan_tx).await
        }
        WorkspaceCmd::SetPwd { new_pwd } => {
            let outcome = state
                .with_system_txn(|txn| {
                    txn.set_pwd(new_pwd);
                })
                .await;

            // Dispatch post-commit effects after lock is released
            for effect in outcome.effects {
                match effect {
                    super::PostCommit::EmitPwdChanged(pwd) => {
                        event_bus.send(crate::AppEvent::System(SystemEvent::PwdChanged(pwd)));
                    }
                }
            }
        }
    }
}
