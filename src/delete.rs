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
    paths::{file_label, parent_of, parse_paths},
    urls::flash_url,
};

#[derive(Deserialize)]
struct DeleteForm {
    paths: String,
}

#[route(POST "/delete")]
pub async fn delete(cx: &Cx, Form(form): Form<DeleteForm>) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let paths = match parse_paths(&form.paths) {
        Ok(paths) => paths,
        Err(message) => return Ok(see_other(flash_url("", "err", &message))),
    };
    let parent = parent_of(&paths[0]).to_string();
    let mut deleted = 0usize;
    let mut errors = Vec::new();
    for rel in &paths {
        match delete_one(app, rel).await {
            Ok(()) => deleted += 1,
            Err(message) => errors.push(format!("{}: {message}", file_label(rel))),
        }
    }
    if errors.is_empty() {
        let text = if paths.len() == 1 {
            format!("Deleted {}", file_label(&paths[0]))
        } else {
            format!("Deleted {deleted} items")
        };
        Ok(see_other(flash_url(&parent, "msg", &text)))
    } else {
        let text = if deleted > 0 {
            format!("Deleted {deleted}, failed {}: {}", errors.len(), errors[0])
        } else {
            errors[0].clone()
        };
        Ok(see_other(flash_url(&parent, "err", &text)))
    }
}

async fn delete_one(app: &App, rel: &str) -> std::result::Result<(), String> {
    if rel.is_empty() {
        return Err("cannot delete the shared folder".to_string());
    }
    if app.contains_internal(rel) {
        return Err("cannot delete the search index".to_string());
    }
    let target = app.resolve(rel).await?;
    let metadata = tokio::fs::metadata(&target)
        .await
        .map_err(|error| io_message(&error))?;
    if metadata.is_dir() {
        tokio::fs::remove_dir_all(&target)
            .await
            .map_err(|error| io_message(&error))?;
    } else {
        tokio::fs::remove_file(&target)
            .await
            .map_err(|error| io_message(&error))?;
    }
    app.index_remove(rel).await;
    Ok(())
}
