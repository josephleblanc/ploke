use std::sync::OnceLock;

use tokio::sync::Mutex as TokioMutex;

/// Shared lock for integration tests that mutate process-global config and registry env.
pub(crate) fn workspace_registry_env_lock() -> &'static TokioMutex<()> {
    static LOCK: OnceLock<TokioMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| TokioMutex::new(()))
}

#[path = "integration/approvals_overlay_keys.rs"]
mod approvals_overlay_keys;

#[path = "integration/approvals_overlay_render.rs"]
mod approvals_overlay_render;

#[path = "integration/code_neighbors.rs"]
mod code_neighbors;

#[path = "integration/command_feedback_policy.rs"]
mod command_feedback_policy;

#[path = "integration/command_quit.rs"]
mod command_quit;

#[path = "integration/command_stress_loom.rs"]
mod command_stress_loom;

#[path = "integration/command_stress_proptest.rs"]
mod command_stress_proptest;

#[path = "integration/command_stress_tokio.rs"]
mod command_stress_tokio;

#[path = "integration/command_verbosity_profile.rs"]
mod command_verbosity_profile;

#[path = "integration/commands_parser_m1.rs"]
mod commands_parser_m1;

#[path = "integration/config_overlay_footer.rs"]
mod config_overlay_footer;

#[path = "integration/config_overlay_message_verbosity.rs"]
mod config_overlay_message_verbosity;

#[path = "integration/editor_command.rs"]
mod editor_command;

#[path = "integration/eval_embedding_selection_live.rs"]
mod eval_embedding_selection_live;

#[path = "integration/docs_in_search.rs"]
mod docs_in_search;
#[path = "integration/every_item_shown.rs"]
mod every_item_shown;

#[path = "integration/file_changed_outside.rs"]
mod file_changed_outside;
#[path = "integration/links_in_tools.rs"]
mod links_in_tools;
#[path = "integration/shared_files.rs"]
mod shared_files;

#[path = "integration/macros_in_tools.rs"]
mod macros_in_tools;
#[path = "integration/rescan_equals_index.rs"]
mod rescan_equals_index;

#[path = "integration/get_code_edges_regression.rs"]
mod get_code_edges_regression;

#[cfg(feature = "live_api_tests")]
#[path = "integration/google_ns_patch_live.rs"]
mod google_ns_patch_live;

#[path = "integration/index_workspace_targets.rs"]
mod index_workspace_targets;

#[path = "integration/indexing_freeze_app_loop.rs"]
mod indexing_freeze_app_loop;

#[path = "integration/indexing_freeze_repro.rs"]
mod indexing_freeze_repro;

#[path = "integration/indexing_non_blocking.rs"]
mod indexing_non_blocking;

#[path = "integration/input_keymap.rs"]
mod input_keymap;

#[path = "integration/input_keymap_command.rs"]
mod input_keymap_command;

#[path = "integration/input_keymap_insert.rs"]
mod input_keymap_insert;

#[path = "integration/input_keymap_normal.rs"]
mod input_keymap_normal;

#[path = "integration/load_db_crate_focus.rs"]
mod load_db_crate_focus;
#[path = "integration/made_items.rs"]
mod made_items;
#[path = "integration/parts_together.rs"]
mod parts_together;

#[path = "integration/load_workspace.rs"]
mod load_workspace;

#[path = "integration/no_workspace_fallback.rs"]
mod no_workspace_fallback;

#[path = "integration/method_semantic_edit_regression.rs"]
mod method_semantic_edit_regression;

#[path = "integration/observability_lifecycle.rs"]
mod observability_lifecycle;

#[path = "integration/overlay_fixture_tests.rs"]
mod overlay_fixture_tests;

#[path = "integration/overlay_intents.rs"]
mod overlay_intents;

#[path = "integration/overlay_manager_smoke.rs"]
mod overlay_manager_smoke;

#[path = "integration/post_apply_rescan.rs"]
mod post_apply_rescan;

#[path = "integration/prop_conversation_scroll.rs"]
mod prop_conversation_scroll;

#[path = "integration/prop_input_view.rs"]
mod prop_input_view;

#[path = "integration/prop_message_update.rs"]
mod prop_message_update;

#[path = "integration/proposals_persistence.rs"]
mod proposals_persistence;

#[path = "integration/search_after_edit.rs"]
mod search_after_edit;

#[path = "integration/search_after_indexing.rs"]
mod search_after_indexing;

#[path = "integration/tokens_estimate_accuracy.rs"]
mod tokens_estimate_accuracy;

#[path = "integration/tool_call_event_ordering.rs"]
mod tool_call_event_ordering;

#[path = "integration/indexing_control.rs"]
mod indexing_control;

#[path = "integration/tool_io_roundtrip.rs"]
mod tool_io_roundtrip;

#[path = "integration/tool_ui_payload.rs"]
mod tool_ui_payload;

#[path = "integration/tool_ui_payload_fixture.rs"]
mod tool_ui_payload_fixture;

#[path = "integration/tool_node_kind_schema.rs"]
mod tool_node_kind_schema;

#[path = "integration/ns_patch_completion_regression.rs"]
mod ns_patch_completion_regression;

#[path = "integration/tool_workspace_path_scoping.rs"]
mod tool_workspace_path_scoping;

#[path = "integration/ui_model_browser_snapshot.rs"]
mod ui_model_browser_snapshot;

#[path = "integration/workspace_status_update.rs"]
mod workspace_status_update;

#[path = "integration/workspace_subset_remove.rs"]
mod workspace_subset_remove;

#[cfg(unix)]
#[path = "integration/record_of_std.rs"]
mod record_of_std;
