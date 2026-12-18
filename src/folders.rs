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
    entries::{MIN_QUERY_CHARS, bounded_search},
    paths::{is_temp_name, join_rel},
};

#[derive(Default, Deserialize)]
struct FolderQuery {
    path: Option<String>,
    q: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct FolderItem {
    pub(crate) name: String,
    pub(crate) rel: String,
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
        list_folders(app, &dir, &rel).await?
    } else {
        search_folders(app, &q).await?
    };
    Ok(Json(FolderResponse { entries }))
}

async fn list_folders(app: &App, dir: &FsPath, prefix: &str) -> Result<Vec<FolderItem>, io::Error> {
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
        if is_temp_name(&name) {
            continue;
        }

        let rel = join_rel(prefix, &name);
        if app.is_internal_rel(&rel) {
            continue;
        }
        entries.push(FolderItem { rel, name });
    }
    entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.name.clone()));
    Ok(entries)
}

async fn search_folders(app: &App, needle: &str) -> Result<Vec<FolderItem>, io::Error> {
    if needle.chars().count() < MIN_QUERY_CHARS {
        return Ok(Vec::new());
    }
    if let Some(state) = app.state.clone() {
        let needle = needle.to_string();
        let rows = tokio::task::spawn_blocking(move || state.search_folders(&needle))
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        let mut entries: Vec<FolderItem> = rows
            .into_iter()
            .filter(|entry| !app.is_internal_rel(&entry.rel))
            .collect();
        entries.sort_by_cached_key(|entry| (entry.rel.to_lowercase(), entry.rel.clone()));
        return Ok(entries);
    }
    let (found, _) = bounded_search(&app.root, "", needle, true).await?;
    let mut entries: Vec<FolderItem> = found
        .into_iter()
        .map(|entry| FolderItem {
            name: entry.name,
            rel: entry.rel,
        })
        .collect();
    entries.sort_by_cached_key(|entry| (entry.rel.to_lowercase(), entry.rel.clone()));
    Ok(entries)
}
