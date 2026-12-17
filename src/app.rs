use std::path::PathBuf;

use crate::{format::io_message, paths::safe_join};

/// Shared application state: the `-d`/`--data` folder.
pub struct App {
    pub root: PathBuf,
}

impl App {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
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
        Ok(canonical)
    }
}
