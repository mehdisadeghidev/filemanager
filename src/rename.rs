use std::{io, os::unix::fs::MetadataExt};

use serde::Deserialize;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        content::Form,
        error::{SeeOther, see_other},
        route,
    },
};

use crate::{
    app::App,
    format::io_message,
    paths::{file_label, join_rel, parent_of, valid_name},
    urls::flash_url,
};

#[derive(Deserialize)]
struct RenameForm {
    path: String,
    name: String,
}

#[route(POST "/rename")]
pub async fn rename(cx: &Cx, Form(form): Form<RenameForm>) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let parent = parent_of(&form.path).to_string();
    match rename_one(app, &form.path, &form.name).await {
        Ok(rel) => Ok(see_other(flash_url(
            &parent,
            "msg",
            &format!("Renamed {} to {}", file_label(&form.path), file_label(&rel)),
        ))),
        Err(message) => Ok(see_other(flash_url(&parent, "err", &message))),
    }
}

/// Renames one entry inside its current folder, returning the new relative path.
async fn rename_one(app: &App, rel: &str, name: &str) -> std::result::Result<String, String> {
    let name = name.trim();
    if rel.is_empty() {
        return Err("cannot rename the shared folder".to_string());
    }
    if !valid_name(name) {
        return Err("invalid name".to_string());
    }
    if app.contains_internal(rel) {
        return Err("cannot rename the search index".to_string());
    }
    let parent_rel = parent_of(rel);
    let parent = app.resolve(parent_rel).await?;
    let source = parent.join(file_label(rel));
    let source_meta = tokio::fs::symlink_metadata(&source)
        .await
        .map_err(|error| io_message(&error))?;
    let new_rel = join_rel(parent_rel, name);
    if app.is_internal_rel(&new_rel) {
        return Err("reserved path".to_string());
    }
    let destination = parent.join(name);
    if destination == source {
        return Err("name unchanged".to_string());
    }
    match tokio::fs::symlink_metadata(&destination).await {
        Ok(dest_meta) => {
            // Case-only renames are valid on case-insensitive filesystems such
            // as ntfs-3g, where the destination resolves to the same entry.
            let same_entry =
                source_meta.dev() == dest_meta.dev() && source_meta.ino() == dest_meta.ino();
            let case_only = file_label(rel).to_lowercase() == name.to_lowercase();
            if !same_entry || !case_only {
                return Err(format!("already exists: {name}"));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_message(&error)),
    }
    tokio::fs::rename(&source, &destination)
        .await
        .map_err(|error| io_message(&error))?;
    app.index_rename(rel, &new_rel, source_meta.is_dir()).await;
    Ok(new_rel)
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;

    #[tokio::test]
    async fn renames_files_and_folders_without_overwriting() {
        let base = std::env::temp_dir().join(format!(
            "filemanager-rename-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        tokio::fs::create_dir_all(base.join("old-dir"))
            .await
            .unwrap();
        tokio::fs::write(base.join("old.txt"), b"x").await.unwrap();
        tokio::fs::write(base.join("taken.txt"), b"y")
            .await
            .unwrap();
        let app = App::new(base.clone(), None);

        assert_eq!(
            rename_one(&app, "old.txt", "new.txt").await.unwrap(),
            "new.txt"
        );
        assert_eq!(
            rename_one(&app, "old-dir", "new-dir").await.unwrap(),
            "new-dir"
        );
        assert!(base.join("new.txt").exists());
        assert!(base.join("new-dir").is_dir());
        assert!(rename_one(&app, "new.txt", "taken.txt").await.is_err());
        assert!(rename_one(&app, "new.txt", "a/b").await.is_err());
        assert!(base.join("new.txt").exists());

        tokio::fs::remove_dir_all(&base).await.unwrap();
    }
}
