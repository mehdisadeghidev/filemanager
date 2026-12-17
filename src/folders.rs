use std::{io, path::Path as FsPath};

use serde::{Deserialize, Serialize};
use tokio::fs::read_dir;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        content::{Form, Json},
        error::not_found,
        route,
    },
};

use crate::{
    app::App,
    entries::{SEARCH_LIMIT, contains_ignore_case},
    paths::join_rel,
};

#[derive(Default, Deserialize)]
struct FolderQuery {
    path: Option<String>,
    q: Option<String>,
}

#[derive(Serialize)]
struct FolderItem {
    name: String,
    rel: String,
}

#[derive(Serialize)]
struct FolderResponse {
    entries: Vec<FolderItem>,
}

#[route(GET "/folders")]
pub async fn browse(cx: &Cx, query: Option<Form<FolderQuery>>) -> Result<Json<FolderResponse>> {
    let app = context::<App>(cx);
    let query = query.map(|Form(query)| query).unwrap_or_default();
    let q = query.q.unwrap_or_default().trim().to_string();
    let entries = if q.is_empty() {
        let rel = query.path.unwrap_or_default();
        let dir = app.resolve(&rel).await.map_err(|_| not_found())?;
        let metadata = tokio::fs::metadata(&dir).await.map_err(|_| not_found())?;
        if !metadata.is_dir() {
            return Err(not_found().into());
        }
        list_folders(&dir, &rel).await?
    } else {
        search_folders(app, &q).await?
    };
    Ok(Json(FolderResponse { entries }))
}

async fn list_folders(dir: &FsPath, prefix: &str) -> Result<Vec<FolderItem>, io::Error> {
    let mut entries = Vec::new();
    let mut reader = read_dir(dir).await?;
    while let Some(entry) = reader.next_entry().await? {
        let Ok(file_type) = entry.file_type().await else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".fm-upload-") {
            continue;
        }
        entries.push(FolderItem {
            rel: join_rel(prefix, &name),
            name,
        });
    }
    entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.name.clone()));
    Ok(entries)
}

async fn search_folders(app: &App, needle: &str) -> Result<Vec<FolderItem>, io::Error> {
    let needle_lower = needle.to_lowercase();
    let mut entries = Vec::new();
    let mut stack = vec![(app.root.clone(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let Ok(mut reader) = read_dir(&dir).await else {
            continue;
        };
        loop {
            let entry = match reader.next_entry().await {
                Ok(Some(entry)) => entry,
                _ => break,
            };
            let Ok(file_type) = entry.file_type().await else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".fm-upload-") {
                continue;
            }
            let rel = join_rel(&rel_dir, &name);
            if contains_ignore_case(&name, needle, &needle_lower) {
                entries.push(FolderItem {
                    name: name.into_owned(),
                    rel: rel.clone(),
                });
                if entries.len() >= SEARCH_LIMIT {
                    entries
                        .sort_by_cached_key(|entry| (entry.rel.to_lowercase(), entry.rel.clone()));
                    return Ok(entries);
                }
            }
            stack.push((entry.path(), rel));
        }
    }
    entries.sort_by_cached_key(|entry| (entry.rel.to_lowercase(), entry.rel.clone()));
    Ok(entries)
}
