use std::{path::PathBuf, sync::Arc};

use crate::{format::io_message, paths::safe_join, state::State};

/// Shared application state: the `-d`/`--data` folder and optional search index.
pub struct App {
    pub root: PathBuf,
    pub state: Option<Arc<State>>,
    internal: Vec<String>,
}

impl App {
    pub fn new(root: PathBuf, state: Option<Arc<State>>) -> Self {
        let internal = state
            .as_ref()
            .map(|state| state.internal_paths().to_vec())
            .unwrap_or_default();
        Self {
            root,
            state,
            internal,
        }
    }

    /// Resolves `rel` under the shared folder and verifies symlinks stay inside it.
    pub async fn resolve(&self, rel: &str) -> Result<PathBuf, String> {
        let joined = safe_join(&self.root, rel).ok_or_else(|| "invalid path".to_string())?;
        let canonical = tokio::fs::canonicalize(&joined)
            .await
            .map_err(|error| io_message(&error))?;
        if !canonical.starts_with(&self.root) {
            return Err("path is outside the shared folder".to_string());
        }
        if self
            .internal
            .iter()
            .any(|path| self.root.join(path) == canonical)
        {
            return Err("path is reserved".to_string());
        }
        Ok(canonical)
    }

    pub fn is_internal_rel(&self, rel: &str) -> bool {
        self.internal.iter().any(|path| path == rel)
    }

    pub fn contains_internal(&self, rel: &str) -> bool {
        self.internal.iter().any(|path| {
            path == rel
                || if rel.is_empty() {
                    true
                } else {
                    path.strip_prefix(rel)
                        .is_some_and(|rest| rest.starts_with('/'))
                }
        })
    }

    pub async fn index_upsert(&self, rel: &str, is_dir: bool) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let rel = rel.to_string();
        report(tokio::task::spawn_blocking(move || state.upsert_entry(&rel, is_dir)).await);
    }

    pub async fn index_remove(&self, rel: &str) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let rel = rel.to_string();
        report(tokio::task::spawn_blocking(move || state.remove_subtree(&rel)).await);
    }

    pub async fn index_rename(&self, from: &str, to: &str, is_dir: bool) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let from = from.to_string();
        let to = to.to_string();
        report(tokio::task::spawn_blocking(move || state.rename_subtree(&from, &to, is_dir)).await);
    }

    pub async fn index_add_tree(&self, rel: &str) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let rel = rel.to_string();
        report(tokio::task::spawn_blocking(move || state.upsert_tree(&rel)).await);
    }
}

fn report(result: Result<Result<(), String>, tokio::task::JoinError>) {
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => eprintln!("state index update failed: {error}"),
        Err(error) => eprintln!("state index task failed: {error}"),
    }
}
