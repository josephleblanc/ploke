#![allow(clippy::needless_lifetimes)]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/* NOTE: Placeholder until we implement multi-crate parsing and hash the Cargo.toml of the target
crate, when we will have a real namespace uuid. */
use ploke_core::rag_types::{
    ApplyCodeEditResult, GetFileMetadataResult, RequestCodeContextArgs, RequestCodeContextResult,
};
use ploke_core::{
    ArcStr, EmbeddingData, FileData, ItemText, PROJECT_NAMESPACE_UUID, TrackingHash,
    WriteSnippetData,
};
use ploke_db::NodeType;
use ploke_db::one_text::OneText;
use ploke_error::{DomainError, InternalError};
use ploke_io::read::{FileHashData, read_and_compute_filehash};
use ploke_io::{Diff, NsWriteSnippetData, ReadStrategy};
use ploke_rag::{RetrievalStrategy, RrfConfig, TokenBudget};
use similar::{ChangeTag, TextDiff};
use tracing::debug;

use crate::tools::create_file::CreateFileCtx;
use crate::tools::{ToolError, ToolErrorCode, ToolName, ToolRetryContext, ToolUiPayload};
use crate::utils::path_scoping;
use crate::{
    app_state::{
        core::{
            BeforeAfter, CreateProposal, EditProposal, EditProposalStatus, PreviewMode,
            derive_edit_proposal_id,
        },
        handlers::chat,
    },
    chat_history::MessageKind,
};

use super::{
    editing::approve_edits,
    utils::{
        ApplyCodeEditRequest, Edit, LegacyApplyDirect, NodeKind, ToolCallParams,
        calc_top_k_for_budget,
    },
    *,
};

pub trait ToolInput<T>
where
    T: Send + Sync + Clone + Serialize + for<'a> Deserialize<'a>,
{
    fn request_id(&self) -> Uuid;
    fn parent_id(&self) -> Uuid;
    fn arguments(self) -> T;
    fn arguments_ref(&self) -> &T;
}
pub trait ToolOutput {}

fn has_duplicate_edit_proposal(
    reg: &std::collections::HashMap<Uuid, EditProposal>,
    call_id: &ArcStr,
) -> bool {
    reg.values().any(|proposal| proposal.call_id == *call_id)
}

fn file_has_mutating_settled_proposal(
    reg: &std::collections::HashMap<Uuid, EditProposal>,
    file_path: &Path,
) -> bool {
    reg.values().any(|proposal| {
        matches!(
            proposal.status,
            EditProposalStatus::Applied | EditProposalStatus::PartiallyApplied(_)
        ) && proposal.files.iter().any(|path| path == file_path)
    })
}

fn used_fuzzy_hunk_match(report: &mpatch::ApplyResult) -> bool {
    report.hunk_results.iter().any(|status| {
        matches!(
            status,
            mpatch::HunkApplyStatus::Applied {
                match_type: mpatch::MatchType::Fuzzy { .. },
                ..
            }
        )
    })
}

pub(crate) trait LlmTool<T, R, U>
where
    T: Send + Sync + Clone + Serialize + for<'sea> Deserialize<'sea> + ToolInput<U>,
    R: Send + Sync + Clone + Serialize + Deserialize<'static> + ToolOutput,
    U: Send + Sync + Clone + Serialize + for<'sec> Deserialize<'sec>,
{
    async fn call_tool(&self, tool_input: T) -> R;
}

pub async fn stage_semantic_edit_proposal(
    tool_call_params: ToolCallParams,
    edits: Vec<WriteSnippetData>,
) -> Option<Uuid> {
    let ToolCallParams {
        state,
        event_bus,
        request_id,
        parent_id,
        name,
        call_id,
        ..
    } = tool_call_params.clone();

    {
        let reg = state.proposals.read().await;
        if has_duplicate_edit_proposal(&reg, &call_id) {
            let msg = format!(
                "Duplicate {} request ignored for call_id {}",
                name.as_str(),
                call_id
            );
            tool_call_params.tool_call_failed(msg.clone());
            chat::add_msg_immediate(
                &state,
                &event_bus,
                Uuid::new_v4(),
                msg,
                MessageKind::SysInfo,
            )
            .await;
            return None;
        }
    }

    if edits.is_empty() {
        tool_call_params.tool_call_failed("No edits provided".to_string());
        return None;
    }

    let primary_root = state
        .with_system_read(|sys| sys.tool_path_context().map(|(p, _)| p.clone()))
        .await;
    let editing_cfg = { state.config.read().await.editing.clone() };
    let files_set: BTreeSet<PathBuf> = edits.iter().map(|edit| edit.file_path.clone()).collect();
    let mut per_file: Vec<BeforeAfter> = Vec::new();
    let mut unified_diff = String::new();
    let mut chat_preview_sections: Vec<String> = Vec::new();

    for path in &files_set {
        let (file_hash, namespace) = edits
            .iter()
            .find(|e| &e.file_path == path)
            .map(|e| (e.expected_file_hash, e.namespace))
            .expect("Mismatched path in file edit");
        let before = match state
            .io_handle
            .read_full_verified(path.clone(), file_hash, namespace)
            .await
        {
            Ok(Ok(s)) => s,
            Ok(Err(err)) => {
                let msg = format!(
                    "Cannot stage {} for {} because the file version could not be verified: {err}. Refresh or re-resolve the target before submitting another semantic edit.",
                    name.as_str(),
                    path.display()
                );
                tool_call_params.tool_call_failed_error(ToolError::new(
                    name,
                    ToolErrorCode::Io,
                    msg,
                ));
                return None;
            }
            Err(err) => {
                let msg = format!(
                    "Cannot stage {} for {} because the file could not be read for verification: {err}.",
                    name.as_str(),
                    path.display()
                );
                tool_call_params.tool_call_failed_error(ToolError::new(
                    name,
                    ToolErrorCode::Io,
                    msg,
                ));
                return None;
            }
        };
        tracing::debug!(?before);

        let mut bytes = before.clone().into_bytes();
        let mut file_edits: Vec<&WriteSnippetData> =
            edits.iter().filter(|e| &e.file_path == path).collect();
        file_edits.sort_by_key(|e| e.start_byte);
        file_edits.reverse();
        for e in file_edits {
            let start = e.start_byte.min(bytes.len());
            let end = e.end_byte.min(bytes.len());
            if start > end {
                continue;
            }
            let mut new_bytes = Vec::with_capacity(bytes.len() + e.replacement.len());
            new_bytes.extend_from_slice(&bytes[..start]);
            new_bytes.extend_from_slice(e.replacement.as_bytes());
            new_bytes.extend_from_slice(&bytes[end..]);
            bytes = new_bytes;
        }
        let after = String::from_utf8_lossy(&bytes).to_string();

        let display_path = if let Some(root) = primary_root.as_ref() {
            path.strip_prefix(root)
                .unwrap_or(path.as_path())
                .to_path_buf()
        } else {
            path.clone()
        };
        per_file.push(BeforeAfter {
            file_path: display_path.clone(),
            before: truncate_lines(&before, editing_cfg.max_preview_lines),
            after: truncate_lines(&after, editing_cfg.max_preview_lines),
        });
        chat_preview_sections.push(diff_chunk_with_context(
            &display_path,
            &before,
            &after,
            CHAT_PREVIEW_CONTEXT_LINES,
        ));
        if matches!(editing_cfg.preview_mode, PreviewMode::Diff) {
            let header_a = format!("a/{}", display_path.display());
            let header_b = format!("b/{}", display_path.display());
            let diff = TextDiff::from_lines(&before, &after)
                .unified_diff()
                .header(&header_a, &header_b)
                .to_string();
            unified_diff.push_str(&diff);
            if !unified_diff.ends_with('\n') {
                unified_diff.push('\n');
            }
        }
    }

    let files: Vec<PathBuf> = files_set.into_iter().collect();
    let display_files: Vec<String> = files
        .iter()
        .map(|p| {
            if let Some(root) = primary_root.as_ref() {
                p.strip_prefix(root)
                    .map(|rp| rp.display().to_string())
                    .unwrap_or_else(|_| p.display().to_string())
            } else {
                p.display().to_string()
            }
        })
        .collect();

    let preview_label = if matches!(editing_cfg.preview_mode, PreviewMode::Diff) {
        "diff"
    } else {
        "codeblock"
    };
    let chat_preview_snippet = if matches!(editing_cfg.preview_mode, PreviewMode::Diff) {
        let filtered = filter_unified_diff_with_context(&unified_diff, CHAT_PREVIEW_CONTEXT_LINES);
        truncate_lines(&filtered, editing_cfg.max_preview_lines)
    } else {
        truncate_lines(
            &chat_preview_sections.join("\n"),
            editing_cfg.max_preview_lines,
        )
    };

    let edit_len = edits.len();
    let proposal_id = derive_edit_proposal_id(request_id, &call_id);
    {
        let mut reg = state.proposals.write().await;
        reg.insert(
            proposal_id,
            EditProposal {
                proposal_id,
                request_id,
                parent_id,
                call_id: call_id.clone(),
                proposed_at_ms: chrono::Utc::now().timestamp_millis(),
                edits,
                edits_ns: Vec::new(),
                files: files.clone(),
                preview: if matches!(
                    editing_cfg.preview_mode,
                    crate::app_state::core::PreviewMode::Diff
                ) {
                    crate::app_state::core::DiffPreview::UnifiedDiff {
                        text: unified_diff.clone(),
                    }
                } else {
                    crate::app_state::core::DiffPreview::CodeBlocks {
                        per_file: per_file.clone(),
                    }
                },
                status: EditProposalStatus::Pending,
                is_semantic: true,
            },
        );
    }
    crate::app_state::handlers::proposals::save_proposals(&state).await;

    let summary = format!(
        r#"Staged code edits (proposal_id: {proposal_id}, request_id: {request_id}, call_id: {call_id:?}).
Files:
    {files}

Preview (mode={preview_label}, context={context_lines} lines, first {max_lines} lines):
{preview_snippet}

Approve:  edit approve {proposal_id}
Deny:     edit deny {proposal_id}{auto_confirm}"#,
        proposal_id = proposal_id,
        files = display_files.join("\n  "),
        preview_label = preview_label,
        context_lines = CHAT_PREVIEW_CONTEXT_LINES,
        max_lines = editing_cfg.max_preview_lines,
        preview_snippet = chat_preview_snippet,
        auto_confirm = if editing_cfg.auto_confirm_edits {
            "\n\nAuto-approval enabled: applying now..."
        } else {
            ""
        },
    );
    chat::add_msg_immediate_sysinfo_unpinned(&state, &event_bus, Uuid::new_v4(), summary).await;

    let result = ApplyCodeEditResult {
        ok: true,
        staged: edit_len,
        applied: 0,
        files: display_files.clone(),
        preview_mode: preview_label.to_string(),
        auto_confirmed: editing_cfg.auto_confirm_edits,
    };
    let ui_payload = ToolUiPayload::new(
        name,
        call_id.clone(),
        format!(
            "Staged {} edits across {} files",
            result.staged,
            result.files.len()
        ),
    )
    .with_proposal_id(proposal_id)
    .with_request_id(request_id)
    .with_field("status", "pending")
    .with_field("staged", result.staged.to_string())
    .with_field("applied", result.applied.to_string())
    .with_field("files", result.files.len().to_string())
    .with_field("preview_mode", result.preview_mode.as_str())
    .with_field("auto_confirmed", result.auto_confirmed.to_string());
    let content = match serde_json::to_string(&result) {
        Ok(s) => s,
        Err(e) => {
            let err = format!("Failed to serialize ApplyCodeEditResult: {}", e);
            tool_call_params.tool_call_failed(err);
            return None;
        }
    };
    let _ = event_bus
        .realtime_tx
        .send(AppEvent::System(SystemEvent::ToolCallCompleted {
            request_id,
            parent_id,
            call_id: call_id.clone(),
            content,
            ui_payload: Some(ui_payload),
        }));

    if editing_cfg.auto_confirm_edits {
        let state2 = Arc::clone(&state);
        let event_bus2 = Arc::clone(&event_bus);
        crate::panics::spawn_told("The approval of an edit", async move {
            approve_edits(&state2, &event_bus2, proposal_id).await;
        });
    }
    Some(proposal_id)
}

const CHAT_PREVIEW_CONTEXT_LINES: usize = 2;

fn truncate_lines(text: &str, max_lines: usize) -> String {
    let mut out = String::new();
    for (i, line) in text.lines().enumerate() {
        if i >= max_lines {
            out.push_str("... [truncated]");
            break;
        }
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
}

fn filter_unified_diff_with_context(text: &str, context_lines: usize) -> String {
    if context_lines == 0 {
        return text.to_string();
    }

    let lines: Vec<&str> = text.lines().collect();
    let mut keep = vec![false; lines.len()];

    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("diff --git")
            || line.starts_with("---")
            || line.starts_with("+++")
            || line.starts_with("@@")
        {
            keep[i] = true;
            continue;
        }

        let is_add = line.starts_with('+') && !line.starts_with("+++");
        let is_del = line.starts_with('-') && !line.starts_with("---");
        if is_add || is_del {
            let start = i.saturating_sub(context_lines);
            let end = (i + context_lines).min(lines.len().saturating_sub(1));
            for j in start..=end {
                keep[j] = true;
            }
        }
    }

    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if keep[i] {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn diff_chunk_with_context(
    path: &PathBuf,
    before: &str,
    after: &str,
    context_lines: usize,
) -> String {
    let diff = TextDiff::from_lines(before, after);
    let mut out = String::new();
    out.push_str(&format!("--- {}\n", path.display()));

    let mut changes: Vec<(ChangeTag, &str)> = Vec::new();
    for change in diff.iter_all_changes() {
        changes.push((change.tag(), change.value()));
    }

    let mut keep = vec![false; changes.len()];
    for (i, (tag, _)) in changes.iter().enumerate() {
        if *tag == ChangeTag::Equal {
            continue;
        }
        let start = i.saturating_sub(context_lines);
        let end = (i + context_lines).min(changes.len().saturating_sub(1));
        for j in start..=end {
            keep[j] = true;
        }
    }

    for (i, (tag, value)) in changes.iter().enumerate() {
        if !keep[i] {
            continue;
        }

        let prefix = match tag {
            ChangeTag::Delete => '-',
            ChangeTag::Insert => '+',
            ChangeTag::Equal => ' ',
        };

        out.push(prefix);
        out.push(' ');
        out.push_str(value.strip_suffix('\n').unwrap_or(value));
        out.push('\n');
    }
    out
}

fn owner_error(err: ploke_db::DbError) -> ToolError {
    let err = format!("DB owner lookup failed: {err}");
    ToolError::new(ToolName::ApplyCodeEdit, ToolErrorCode::Internal, err)
}

fn owner_names(state: &AppState, items: &[OneText]) -> Result<String, ToolError> {
    let owners = items
        .iter()
        .map(|item| ploke_db::helpers::assoc_owner(&state.db, item.text().id()));
    let owners: BTreeSet<String> = owners.collect::<Result<_, _>>().map_err(owner_error)?;
    Ok(owners.into_iter().collect::<Vec<_>>().join(", "))
}

/// Leaves out associated items of other types than the one `target` names.
fn keep_named_owner(
    state: &AppState,
    target: &SemanticCanonTarget,
    nodes: Vec<OneText>,
) -> Result<Vec<OneText>, ToolError> {
    let Some(owner) = target.owner_name() else {
        return Ok(nodes);
    };
    ploke_db::helpers::keep_items_of(&state.db, nodes, owner).map_err(owner_error)
}

#[derive(Debug, Clone)]
enum SemanticCanonTarget {
    Primary {
        module_path: Vec<String>,
        item_name: String,
    },
    Associated {
        module_path: Vec<String>,
        owner_name: String,
        item_name: String,
    },
}

impl SemanticCanonTarget {
    fn module_path(&self) -> &[String] {
        match self {
            Self::Primary { module_path, .. } | Self::Associated { module_path, .. } => module_path,
        }
    }

    fn item_name(&self) -> &str {
        match self {
            Self::Primary { item_name, .. } | Self::Associated { item_name, .. } => item_name,
        }
    }

    fn owner_name(&self) -> Option<&str> {
        match self {
            Self::Primary { .. } => None,
            Self::Associated { owner_name, .. } => Some(owner_name),
        }
    }
}

fn split_canon_for_semantic_target(
    canon: &str,
    node_type: NodeType,
) -> Result<SemanticCanonTarget, String> {
    let canon_trim = canon.trim();
    if canon_trim.is_empty() {
        return Err("Invalid 'canon': empty".to_string());
    }

    let mut segs = canon_trim
        .split("::")
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if segs.first().copied() != Some("crate") {
        segs.insert(0, "crate");
    }

    match node_type {
        kind if kind.is_assoc() => {
            if segs.len() < 3 {
                let kind = kind.relation_str();
                return Err(format!(
                    "Invalid 'canon': {kind} targets must look like crate::module::Type::{kind}"
                ));
            }
            let item_name = segs.last().expect("checked len").to_string();
            let owner_name = segs[segs.len() - 2].to_string();
            let module_path = segs[..segs.len() - 2]
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>();
            if owner_name.is_empty() {
                return Err("Invalid 'canon': missing owner type".to_string());
            }
            if item_name.is_empty() {
                return Err("Invalid 'canon': missing item name".to_string());
            }
            Ok(SemanticCanonTarget::Associated {
                module_path,
                owner_name,
                item_name,
            })
        }
        _ => {
            if segs.len() < 2 {
                return Err("Invalid 'canon': missing item name".to_string());
            }
            let item_name = segs.last().expect("checked len").to_string();
            let module_path = segs[..segs.len() - 1]
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>();
            if item_name.is_empty() {
                return Err("Invalid 'canon': missing item name".to_string());
            }
            Ok(SemanticCanonTarget::Primary {
                module_path,
                item_name,
            })
        }
    }
}

/// The kind that an item of this kind has in an impl or a trait.
fn assoc_counterpart(kind: NodeType) -> Option<NodeType> {
    match kind {
        NodeType::Function => Some(NodeType::Method),
        NodeType::Const => Some(NodeType::AssocConst),
        NodeType::TypeAlias => Some(NodeType::AssocType),
        _ => None,
    }
}

fn assoc_kind_hint(
    tool: ToolName,
    [requested, suggested]: [NodeType; 2],
    canon: &str,
    file_path: &PathBuf,
    module_path: &[String],
    owner_name: Option<&str>,
    item_name: &str,
) -> ToolError {
    let (requested, suggested) = (requested.relation_str(), suggested.relation_str());
    let retry_context = ToolRetryContext::new()
        .field("requested_node_type", requested)
        .field("suggested_node_type", suggested)
        .field("file_path", file_path.display().to_string())
        .field("canon", canon)
        .field("module_path", module_path.to_vec())
        .field("owner_name", owner_name)
        .field("item_name", item_name)
        .field(
            "reason",
            format!("unique {suggested} target exists at the same coordinates"),
        );

    ToolError::new(
        tool,
        ToolErrorCode::WrongType,
        format!(
            "No matching {requested} target found for canon={} in file={}; the same coordinates resolve uniquely as a {suggested} target.",
            canon,
            file_path.display()
        ),
    )
    .field("node_type")
    .expected(suggested)
    .received(requested)
    .retry_hint(format!(
        "Retry with node_type={suggested} for this canonical path."
    ))
    .retry_context(retry_context)
}

fn ambiguous_target_error(
    tool: ToolName,
    kind: NodeType,
    canon: &str,
    file_path: &PathBuf,
    module_path: &[String],
    owner_name: Option<&str>,
    item_name: &str,
    candidate_count: usize,
) -> ToolError {
    let kind = kind.relation_str();
    let retry_context = ToolRetryContext::new()
        .field("requested_node_type", kind)
        .field("file_path", file_path.display().to_string())
        .field("canon", canon)
        .field("module_path", module_path.to_vec())
        .field("owner_name", owner_name)
        .field("item_name", item_name)
        .field("candidate_count", candidate_count)
        .field(
            "reason",
            format!("multiple {kind} targets matched after corrected {kind} parsing"),
        );

    ToolError::new(
        tool,
        ToolErrorCode::InvalidFormat,
        format!(
            "Ambiguous {kind} target for canon={} in file={}; {} candidates matched after {kind} parsing.",
            canon,
            file_path.display(),
            candidate_count
        ),
    )
    .field("canon")
    .retry_hint("Disambiguate the owner type or use a more specific canonical path.")
    .retry_context(retry_context)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GetContextInput {
    pub request_id: Uuid,
    pub parent_id: Uuid,
    pub call_id: ArcStr,

    pub arguments: serde_json::Value,
}

impl ToolInput<serde_json::Value> for GetContextInput {
    fn request_id(&self) -> Uuid {
        self.request_id
    }

    fn parent_id(&self) -> Uuid {
        self.parent_id
    }

    fn arguments(self) -> serde_json::Value {
        self.arguments
    }

    fn arguments_ref(&self) -> &serde_json::Value {
        &self.arguments
    }
}

pub async fn apply_code_edit_tool(tool_call_params: ToolCallParams) -> Option<Uuid> {
    let ToolCallParams {
        state,
        event_bus,
        typed_req,
        ..
    } = tool_call_params.clone();
    if let Some(parse_failure) = state
        .with_system_read(|sys| sys.last_parse_failure().cloned())
        .await
    {
        tool_call_params.tool_call_failed(parse_failure.message.clone());
        return None;
    }
    if typed_req.edits.is_empty() {
        tool_call_params.tool_call_failed("No edits provided".to_string());
        chat::add_msg_immediate(
            &state,
            &event_bus,
            Uuid::new_v4(),
            "apply_code_edit: No edits provided".to_string(),
            MessageKind::SysInfo,
        )
        .await;
        return None;
    }

    let edits = match resolve_code_edit_request(&state, &typed_req).await {
        Ok(edits) => edits,
        Err(err) => {
            tool_call_params.tool_call_failed_error(err);
            return None;
        }
    };

    stage_semantic_edit_proposal(tool_call_params, edits).await
}

/// The error for an item that cannot be looked up. An item that a macro made is no fault of the database.
fn resolve_failed(tool: ToolName, what: &str, error: ploke_db::DbError) -> ToolError {
    match error {
        ploke_db::DbError::MadeByMacro { .. } => {
            ToolError::new(tool, ToolErrorCode::WrongType, error.to_string()).retry_hint(
                "Call code_item_edges for this item: `macros.made_by` says which parts of it are written in the call, and where the macro is.",
            )
        }
        error => ToolError::new(tool, ToolErrorCode::Internal, format!("{what}: {error}")),
    }
}

/// Resolve `apply_code_edit` semantic/splice requests into concrete byte-span
/// writes without staging proposals, emitting events, or applying edits.
pub async fn resolve_code_edit_request(
    state: &AppState,
    request: &ApplyCodeEditRequest,
) -> Result<Vec<WriteSnippetData>, ToolError> {
    let tool = ToolName::ApplyCodeEdit;
    if request.edits.is_empty() {
        return Err(ToolError::new(
            tool,
            ToolErrorCode::InvalidFormat,
            "No edits provided",
        ));
    }

    let tool_paths = state
        .with_system_read(|sys| {
            sys.write_path_context()
                .map(|(p, pol, scope)| (p, pol, scope))
        })
        .await;
    let resolve_path = |path: &str| -> Result<(PathBuf, bool), ToolError> {
        let p = PathBuf::from(path);
        let file_was_relative = !p.is_absolute();
        let abs_path = match &tool_paths {
            Some((primary, policy, scope)) => {
                path_scoping::resolve_write_path(p.as_path(), primary, policy, scope.as_ref())
                    .map_err(|err| {
                        ToolError::new(
                            tool,
                            ToolErrorCode::InvalidFormat,
                            format!("invalid path: {err}"),
                        )
                    })?
            }
            None => {
                if p.is_absolute() {
                    p
                } else {
                    std::env::current_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                        .join(p)
                }
            }
        };
        Ok((abs_path, file_was_relative))
    };

    let mut edits: Vec<WriteSnippetData> = Vec::with_capacity(request.edits.len());
    for edit in request.edits.iter() {
        match edit {
            Edit::Splice {
                file_path,
                expected_file_hash,
                start_byte,
                end_byte,
                replacement,
                namespace,
            } => {
                let (abs_path, _) = resolve_path(file_path)?;
                let ws = WriteSnippetData {
                    id: uuid::Uuid::new_v4(),
                    name: abs_path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| abs_path.display().to_string()),
                    file_path: abs_path.clone(),
                    expected_file_hash: *expected_file_hash,
                    start_byte: *start_byte as usize,
                    end_byte: *end_byte as usize,
                    replacement: replacement.clone(),
                    namespace: *namespace,
                };
                edits.push(ws);
            }
            Edit::Canonical {
                file,
                canon,
                node_type,
                code,
            } => {
                if !NodeType::primary_and_assoc_nodes().contains(node_type) {
                    let err = format!(
                        "Unsupported node type '{}': only primary_and_assoc_nodes() are supported for code editing",
                        node_type.relation_str()
                    );
                    return Err(ToolError::new(tool, ToolErrorCode::WrongType, err));
                }
                let (abs_path, file_was_relative) = resolve_path(file)?;
                let canon_trim = canon.trim();
                let semantic_target = split_canon_for_semantic_target(canon_trim, *node_type)
                    .map_err(|msg| ToolError::new(tool, ToolErrorCode::InvalidFormat, msg))?;
                let mod_path_owned = semantic_target.module_path().to_vec();
                let item_name = semantic_target.item_name();
                // One that a macro made is only an error if it is the one that `canon` means.
                let mut nodes = match ploke_db::helpers::find_item_texts(
                    &state.db,
                    node_type.relation_str(),
                    Some(&abs_path),
                    &mod_path_owned,
                    item_name,
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        return Err(resolve_failed(tool, "DB resolve failed", e));
                    }
                };
                nodes = keep_named_owner(state, &semantic_target, nodes)?;
                if nodes.is_empty() {
                    // Fallback: relaxed resolver (module-only) with post-filtering by normalized file path
                    let cands = match ploke_db::helpers::find_item_texts(
                        &state.db,
                        node_type.relation_str(),
                        None,
                        &mod_path_owned,
                        item_name,
                    ) {
                        Ok(v) => v,
                        Err(e) => {
                            return Err(resolve_failed(tool, "DB relaxed resolve failed", e));
                        }
                    };
                    let same_name: Vec<OneText> = cands
                        .into_iter()
                        .filter(|ed| {
                            let ed = ed.text();
                            if ed.file_path() == abs_path {
                                true
                            } else if file_was_relative {
                                ed.file_path().to_string_lossy().ends_with(file)
                            } else {
                                false
                            }
                        })
                        .collect();
                    let filtered = keep_named_owner(state, &semantic_target, same_name.clone())?;
                    if filtered.is_empty() {
                        if let Some(assoc) = assoc_counterpart(*node_type) {
                            let method_target =
                                match split_canon_for_semantic_target(canon_trim, assoc) {
                                    Ok(target) => target,
                                    Err(e) => {
                                        return Err(ToolError::new(
                                            tool,
                                            ToolErrorCode::InvalidFormat,
                                            e,
                                        ));
                                    }
                                };
                            let method_nodes = match ploke_db::helpers::find_item_texts(
                                &state.db,
                                assoc.relation_str(),
                                Some(&abs_path),
                                method_target.module_path(),
                                method_target.item_name(),
                            ) {
                                Ok(v) => v,
                                Err(e) => {
                                    let what = "DB probe for associated items failed";
                                    return Err(resolve_failed(tool, what, e));
                                }
                            };
                            let method_nodes =
                                keep_named_owner(state, &method_target, method_nodes)?;
                            if method_nodes.len() == 1 {
                                return Err(assoc_kind_hint(
                                    tool,
                                    [*node_type, assoc],
                                    canon,
                                    &abs_path,
                                    method_target.module_path(),
                                    method_target.owner_name(),
                                    method_target.item_name(),
                                ));
                            } else if method_nodes.len() > 1 {
                                return Err(ambiguous_target_error(
                                    tool,
                                    assoc,
                                    canon,
                                    &abs_path,
                                    method_target.module_path(),
                                    method_target.owner_name(),
                                    method_target.item_name(),
                                    method_nodes.len(),
                                ));
                            }
                        }
                        let mut err = format!(
                            "No matching node found (strict+fallback) for canon={} in file={}",
                            canon,
                            abs_path.display(),
                        );
                        if semantic_target.owner_name().is_some() && !same_name.is_empty() {
                            let owners = owner_names(state, &same_name)?;
                            err.push_str(&format!(
                                "; types with a {} `{item_name}`: {owners}",
                                node_type.relation_str()
                            ));
                        }
                        return Err(ToolError::new(tool, ToolErrorCode::InvalidFormat, err));
                    }
                    if filtered.len() > 1 {
                        let cfiles: Vec<String> = filtered
                            .iter()
                            .map(|ed| ed.text().file_path().display().to_string())
                            .collect();
                        let err = format!(
                            "Ambiguous node resolution ({} candidates after fallback) for canon={} in file={}; candidates files={:?}",
                            filtered.len(),
                            canon,
                            abs_path.display(),
                            cfiles
                        );
                        return Err(ToolError::new(tool, ToolErrorCode::InvalidFormat, err));
                    }
                    nodes = filtered;
                }
                if nodes.len() > 1 {
                    return Err(ambiguous_target_error(
                        tool,
                        *node_type,
                        canon,
                        &abs_path,
                        semantic_target.module_path(),
                        semantic_target.owner_name(),
                        semantic_target.item_name(),
                        nodes.len(),
                    ));
                }
                let ed = ploke_db::helpers::place_in_file(nodes.remove(0).into_text())
                    .map_err(|e| resolve_failed(tool, "DB resolve failed", e))?;
                let ws = WriteSnippetData {
                    id: uuid::Uuid::new_v4(),
                    name: canon.clone(),
                    file_path: ed.file_path.clone(),
                    expected_file_hash: ed.file_hash,
                    start_byte: ed.start_byte,
                    end_byte: ed.end_byte,
                    replacement: code.clone(),
                    namespace: ed.namespace,
                };
                edits.push(ws);
            }
            Edit::Patch { .. } => {
                tracing::trace!("Patch found in resolve_code_edit_request call");
            }
        }
    }

    Ok(edits)
}

pub async fn apply_ns_code_edit_tool(
    tool_call_params: ToolCallParams,
) -> Result<Uuid, ploke_error::Error> {
    let ToolCallParams {
        state,
        event_bus,
        request_id,
        parent_id,
        name,
        typed_req,
        call_id,
    } = tool_call_params.clone();
    let editing_cfg = { state.config.read().await.editing.clone() };
    let edits: Vec<WriteSnippetData> = Vec::with_capacity(typed_req.edits.len());
    {
        let reg = state.proposals.read().await;
        if has_duplicate_edit_proposal(&reg, &call_id) {
            let msg = format!(
                "Duplicate {} request ignored for call_id {}",
                name.as_str(),
                call_id
            );
            chat::add_msg_immediate(
                &state,
                &event_bus,
                Uuid::new_v4(),
                msg,
                MessageKind::SysInfo,
            )
            .await;
            return Err(ploke_error::Error::Domain(DomainError::Ui {
                message: "Duplicate non-semantic patch request".to_string(),
            }));
        }
    }
    let mut patches: Vec<(String, String, String)> = typed_req
        .edits
        .into_iter()
        .filter_map(|ed| match ed {
            Edit::Patch {
                file,
                diff,
                reasoning,
            } => Some((file, diff, reasoning)),
            _ => None,
        })
        .collect();
    if patches.is_empty() {
        return Err(ploke_error::Error::Domain(DomainError::Ui {
            message: "No patches provided".to_string(),
        }));
    }

    let (primary_root, policy, scope) = state
        .with_system_read(|sys| {
            sys.write_path_context()
                .map(|(p, pol, scope)| (p, pol, scope))
        })
        .await
        .ok_or_else(|| {
            ploke_error::Error::Domain(DomainError::Ui {
                message:
                    "No workspace is loaded; load a workspace before using non_semantic_patch."
                        .to_string(),
            })
        })?;

    let mut per_file: Vec<BeforeAfter> = Vec::with_capacity(patches.len());
    let mut unified_diff = String::new();
    let mut edits_ns: Vec<NsWriteSnippetData> = Vec::with_capacity(patches.len());
    let mut files: Vec<PathBuf> = Vec::with_capacity(patches.len());
    let mut display_files: Vec<String> = Vec::with_capacity(patches.len());
    let mut chat_preview_sections: Vec<String> = Vec::with_capacity(patches.len());
    let mut seen_files: BTreeSet<PathBuf> = BTreeSet::new();

    for (file, diff, _reasoning) in patches.drain(..) {
        use mpatch::ApplyOptions;
        let state_cfg = state.config.read().await;
        let apply_options = ApplyOptions::from(state_cfg.editing.patch_cfg);

        let requested_path = PathBuf::from(file.as_str());
        let abs_path = path_scoping::resolve_write_path(
            requested_path.as_path(),
            &primary_root,
            &policy,
            scope.as_ref(),
        )
        .map_err(|err| {
            ploke_error::Error::Domain(DomainError::Io {
                message: format!(
                    "invalid path: {err}. Paths must be absolute or workspace-root-relative."
                ),
            })
        })?;
        if !seen_files.insert(abs_path.clone()) {
            let msg = format!(
                "multiple non_semantic_patch entries targeted '{}'; combine them into one unified diff per file",
                abs_path.display()
            );
            return Err(ploke_error::Error::Domain(DomainError::Io { message: msg }));
        }

        let request = ploke_io::ReadFileRequest {
            file_path: abs_path.clone(),
            range: None,
            max_bytes: None,
            strategy: ReadStrategy::Plain,
        };

        let read_resp = state.io_handle.read_file(request).await.map_err(|err| {
            ploke_error::Error::Internal(InternalError::CompilerError(format!(
                "io channel error: {err}"
            )))
        })??;

        let ploke_io::ReadFileResponse {
            exists,
            file_path,
            byte_len,
            content: maybe_content,
            truncated: io_truncated,
            file_hash,
        } = read_resp;
        let content = maybe_content.ok_or_else(|| {
            let msg = format!(
                "failed to unwrap content for file {:?}",
                file_path.to_string_lossy()
            );
            ploke_error::Error::Internal(ploke_error::InternalError::NotImplemented(msg))
        })?;

        // let (content, slice_truncated) = match content {
        //     Some(src) => {
        //         let (sliced, truncated) = slice_content_lines(src, start_line, end_line);
        //         (Some(sliced), truncated)
        //     }
        //     None => (None, false),
        // };

        debug!(?abs_path);

        // Pick a namespace. If you really don’t have one yet, re-use your placeholder.
        let namespace = PROJECT_NAMESPACE_UUID;

        tracing::info!(
            target: "ns-patch",
            request_id = %request_id,
            call_id = %call_id,
            file = %abs_path.display(),
            exists,
            byte_len,
            io_truncated,
            expected_file_hash = ?file_hash,
            diff_bytes = diff.len(),
            fuzz_factor = apply_options.fuzz_factor,
            dry_run = apply_options.dry_run,
            "ns_patch staging file"
        );

        tracing::info!(
            target: "ns-patch",
            request_id = %request_id,
            call_id = %call_id,
            file = %abs_path.display(),
            patch_api = "try_apply_patch_to_content",
            "ns_patch: before try_apply_patch_to_content"
        );
        let touched_by_settled_proposal = {
            let reg = state.proposals.read().await;
            file_has_mutating_settled_proposal(&reg, &abs_path)
        };
        let apply_patch_result =
            ploke_io::try_apply_ns_diff_to_content(&diff, &content, state_cfg.editing.patch_cfg)
                .map_err(|e| {
                    let msg = format!("failed to patch {}: {}", abs_path.display(), e);
                    tracing::error!(
                        target: "ns-patch",
                        request_id = %request_id,
                        call_id = %call_id,
                        file = %abs_path.display(),
                        patch_api = "try_apply_patch_to_content",
                        error = %e,
                        "ns_patch staging rejected patch"
                    );
                    ploke_error::Error::Domain(DomainError::Io { message: msg })
                })?;
        if touched_by_settled_proposal && used_fuzzy_hunk_match(&apply_patch_result.report) {
            let msg = format!(
                "failed to patch {}: patch matched only fuzzily after an earlier settled proposal touched the same file; refresh the file and submit a diff against the current content",
                abs_path.display()
            );
            tracing::error!(
                target: "ns-patch",
                request_id = %request_id,
                call_id = %call_id,
                file = %abs_path.display(),
                "ns_patch staging rejected stale same-file patch"
            );
            return Err(ploke_error::Error::Domain(DomainError::Io { message: msg }));
        }
        tracing::info!(
            target: "ns-patch",
            request_id = %request_id,
            call_id = %call_id,
            file = %abs_path.display(),
            before_len = content.len(),
            after_len = apply_patch_result.new_content.len(),
            changed = apply_patch_result.new_content != content,
            "ns_patch staging preview computed"
        );
        let display_path = abs_path
            .strip_prefix(&primary_root)
            .unwrap_or(abs_path.as_path())
            .to_path_buf();
        let before_after = BeforeAfter {
            file_path: display_path.clone(),
            before: content,
            after: apply_patch_result.new_content,
        };
        let options = editing_cfg.patch_cfg;
        let large_file_policy = editing_cfg.large_file_policy;
        let file_path_for_registry = file_path.clone();
        let sn_write_data = NsWriteSnippetData {
            id: request_id,
            file_path,
            expected_file_hash: file_hash,
            namespace,
            diff: Diff::from(diff),
            options,
            large_file_policy,
        };
        if matches!(editing_cfg.preview_mode, PreviewMode::Diff) {
            unified_diff.push_str(sn_write_data.diff.as_ref());
            if !unified_diff.ends_with('\n') {
                unified_diff.push('\n');
            }
        }
        chat_preview_sections.push(diff_chunk_with_context(
            &display_path,
            &before_after.before,
            &before_after.after,
            CHAT_PREVIEW_CONTEXT_LINES,
        ));
        edits_ns.push(sn_write_data);
        files.push(file_path_for_registry);
        display_files.push(display_path.display().to_string());
        per_file.push(before_after);
    }

    let preview_label = if matches!(editing_cfg.preview_mode, PreviewMode::Diff) {
        "diff"
    } else {
        "codeblock"
    };
    let max_lines = editing_cfg.max_preview_lines;
    let chat_preview_snippet = if matches!(editing_cfg.preview_mode, PreviewMode::Diff) {
        let filtered = filter_unified_diff_with_context(&unified_diff, CHAT_PREVIEW_CONTEXT_LINES);
        truncate_lines(&filtered, max_lines)
    } else {
        truncate_lines(&chat_preview_sections.join("\n"), max_lines)
    };

    tracing::info!(
        target: "ns-patch",
        request_id = %request_id,
        call_id = %call_id,
        file_count = files.len(),
        files = ?display_files,
        preview_mode = preview_label,
        unified_diff_bytes = unified_diff.len(),
        preview_chars = chat_preview_snippet.len(),
        "ns_patch staging proposal"
    );
    let proposal_id = derive_edit_proposal_id(request_id, &call_id);
    let mut reg = state.proposals.write().await;
    reg.insert(
        proposal_id,
        EditProposal {
            proposal_id,
            request_id,
            parent_id,
            call_id: call_id.clone(),
            proposed_at_ms: chrono::Utc::now().timestamp_millis(),
            edits,
            edits_ns,
            files: files.clone(),
            preview: if matches!(
                editing_cfg.preview_mode,
                crate::app_state::core::PreviewMode::Diff
            ) {
                crate::app_state::core::DiffPreview::UnifiedDiff {
                    text: unified_diff.clone(),
                }
            } else {
                crate::app_state::core::DiffPreview::CodeBlocks {
                    per_file: per_file.clone(),
                }
            },
            status: EditProposalStatus::Pending,
            is_semantic: false,
        },
    );
    drop(reg);

    tracing::info!(
        target: "ns-patch",
        request_id = %request_id,
        call_id = %call_id,
        file_count = files.len(),
        "ns_patch persisting staged proposal"
    );
    crate::app_state::handlers::proposals::save_proposals(&state).await;

    let summary = format!(
        r#"Staged code edits (proposal_id: {proposal_id}, request_id: {request_id}, call_id: {call_id:?}).
Files:
    {files}

Preview (mode={preview_label}, context={context_lines} lines, first {max_lines} lines):
{preview_snippet}

Approve:  edit approve {proposal_id}
Deny:     edit deny {proposal_id}{auto_confirm}"#,
        proposal_id = proposal_id,
        files = display_files.join("\n  "),
        preview_label = preview_label,
        context_lines = CHAT_PREVIEW_CONTEXT_LINES,
        max_lines = max_lines,
        preview_snippet = chat_preview_snippet,
        auto_confirm = if editing_cfg.auto_confirm_edits {
            "\n\nAuto-approval enabled: applying now..."
        } else {
            ""
        },
    );
    tracing::info!(
        target: "ns-patch",
        request_id = %request_id,
        call_id = %call_id,
        file_count = files.len(),
        auto_confirm = editing_cfg.auto_confirm_edits,
        "ns_patch publishing staged proposal summary"
    );
    chat::add_msg_immediate_sysinfo_unpinned(&state, &event_bus, Uuid::new_v4(), summary).await;
    tracing::info!(
        target: "ns-patch",
        request_id = %request_id,
        call_id = %call_id,
        "ns_patch staging complete"
    );
    Ok(proposal_id)
}
