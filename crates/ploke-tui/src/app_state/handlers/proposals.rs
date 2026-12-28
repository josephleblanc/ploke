use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::app_state::core::{CreateProposal, EditProposal};

fn default_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ploke")
        .join("proposals.json")
}

/// Reads a saved list. A file that cannot be read as one is kept under another name, because the next save
/// would replace it. This happens when a field of a proposal has changed since it was saved.
fn read_saved<T: serde::de::DeserializeOwned>(path: &Path) -> Option<Vec<T>> {
    let content = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&content) {
        Ok(list) => Some(list),
        Err(error) => {
            // An earlier one is kept too.
            let kept = std::iter::once(path.with_extension("unreadable.json"))
                .chain((2..).map(|n| path.with_extension(format!("unreadable-{n}.json"))))
                .find(|kept| !kept.exists())
                .expect("the numbers do not end");
            let moved = std::fs::rename(path, &kept);
            tracing::error!(
                "cannot read the proposals in {}: {error}. Moved to {}: {moved:?}",
                path.display(),
                kept.display()
            );
            None
        }
    }
}

pub async fn save_proposals(state: &Arc<AppState>) {
    let guard = state.proposals.read().await;
    let list: Vec<EditProposal> = guard.values().cloned().collect();
    drop(guard);
    let path = default_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = std::fs::write(path, json);
    }
}

pub async fn load_proposals(state: &Arc<AppState>) {
    let path = std::env::var("PLOKE_PROPOSALS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| default_path());
    if let Some(list) = read_saved::<EditProposal>(&path) {
        let mut map: HashMap<uuid::Uuid, EditProposal> = HashMap::new();
        for mut p in list.into_iter() {
            p.normalize_proposal_id();
            map.insert(p.proposal_id, p);
        }
        let mut guard = state.proposals.write().await;
        *guard = map;
    }
}

fn default_create_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("ploke")
        .join("create_proposals.json")
}

pub async fn save_create_proposals(state: &Arc<AppState>) {
    let guard = state.create_proposals.read().await;
    let list: Vec<CreateProposal> = guard.values().cloned().collect();
    drop(guard);
    let path = default_create_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = std::fs::write(path, json);
    }
}

pub async fn load_create_proposals(state: &Arc<AppState>) {
    let path = std::env::var("PLOKE_CREATE_PROPOSALS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| default_create_path());
    if let Some(list) = read_saved::<CreateProposal>(&path) {
        let mut map: HashMap<uuid::Uuid, CreateProposal> = HashMap::new();
        for p in list.into_iter() {
            map.insert(p.request_id, p);
        }
        let mut guard = state.create_proposals.write().await;
        *guard = map;
    }
}

pub async fn save_proposals_to_path(state: &Arc<AppState>, path: &Path) {
    let guard = state.proposals.read().await;
    let list: Vec<EditProposal> = guard.values().cloned().collect();
    drop(guard);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = std::fs::write(path, json);
    }
}

pub async fn load_proposals_from_path(state: &Arc<AppState>, path: &Path) {
    if let Some(list) = read_saved::<EditProposal>(path) {
        let mut map: HashMap<uuid::Uuid, EditProposal> = HashMap::new();
        for mut p in list.into_iter() {
            p.normalize_proposal_id();
            map.insert(p.proposal_id, p);
        }
        let mut guard = state.proposals.write().await;
        *guard = map;
    }
}
