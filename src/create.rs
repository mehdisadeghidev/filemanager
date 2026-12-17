use serde::{Deserialize, Serialize};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        content::{Form, Json},
        error::{SeeOther, see_other},
        route,
    },
};

use crate::{
    app::App,
    format::io_message,
    paths::{join_rel, valid_name},
    urls::flash_url,
};

#[derive(Deserialize)]
struct NewFolderForm {
    path: String,
    name: String,
}

#[derive(Serialize)]
struct CreateFolderResponse {
    ok: bool,
    rel: String,
    message: String,
}

#[derive(Deserialize)]
struct MkdirForm {
    path: String,
    name: String,
}

#[route(POST "/folders")]
pub async fn create(
    cx: &Cx,
    Form(form): Form<NewFolderForm>,
) -> Result<Json<CreateFolderResponse>> {
    let app = context::<App>(cx);
    match make_folder(app, &form.path, &form.name).await {
        Ok(rel) => Ok(Json(CreateFolderResponse {
            ok: true,
            rel,
            message: String::new(),
        })),
        Err(message) => Ok(Json(CreateFolderResponse {
            ok: false,
            rel: String::new(),
            message,
        })),
    }
}

#[route(POST "/mkdir")]
pub async fn mkdir(cx: &Cx, Form(form): Form<MkdirForm>) -> Result<SeeOther> {
    let app = context::<App>(cx);
    match make_folder(app, &form.path, &form.name).await {
        Ok(_) => Ok(see_other(flash_url(
            &form.path,
            "msg",
            &format!("Created folder {}", form.name.trim()),
        ))),
        Err(message) => Ok(see_other(flash_url(&form.path, "err", &message))),
    }
}

/// Creates `name` inside `path`, returning the new folder's relative path.
async fn make_folder(app: &App, path: &str, name: &str) -> std::result::Result<String, String> {
    let name = name.trim();
    if !valid_name(name) {
        return Err("invalid folder name".to_string());
    }
    let parent = app.resolve(path).await?;
    let metadata = tokio::fs::metadata(&parent)
        .await
        .map_err(|error| io_message(&error))?;
    if !metadata.is_dir() {
        return Err("destination is not a folder".to_string());
    }
    let rel = join_rel(path, name);
    if app.is_internal_rel(&rel) {
        return Err("reserved path".to_string());
    }
    let target = parent.join(name);
    if tokio::fs::try_exists(&target).await.unwrap_or(true) {
        return Err(format!("already exists: {name}"));
    }
    tokio::fs::create_dir(&target)
        .await
        .map_err(|error| io_message(&error))?;
    app.index_upsert(&rel, true).await;
    Ok(rel)
}
