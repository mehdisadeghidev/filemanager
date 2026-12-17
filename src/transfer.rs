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
    copy::{cleanup, copy_any},
    format::io_message,
    paths::{file_label, join_rel, parent_of, parse_paths},
    urls::flash_url,
};

#[derive(Deserialize)]
struct TransferForm {
    op: String,
    src_paths: String,
    dst_dir: Option<String>,
}

#[route(POST "/transfer")]
pub async fn transfer(cx: &Cx, Form(form): Form<TransferForm>) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let dst_dir = form.dst_dir.clone().unwrap_or_default();
    let paths = match parse_paths(&form.src_paths) {
        Ok(paths) => paths,
        Err(message) => return Ok(see_other(flash_url("", "err", &message))),
    };
    let moving = match form.op.as_str() {
        "copy" => false,
        "move" => true,
        other => {
            return Ok(see_other(flash_url(
                "",
                "err",
                &format!("unknown action: {other}"),
            )));
        }
    };
    let parent = parent_of(&paths[0]).to_string();
    let mut done = 0usize;
    let mut errors = Vec::new();
    for rel in &paths {
        match perform_transfer(app, moving, rel, &dst_dir).await {
            Ok(()) => done += 1,
            Err(message) => errors.push(format!("{}: {message}", file_label(rel))),
        }
    }
    let action = if moving { "Moved" } else { "Copied" };
    if errors.is_empty() {
        let text = if paths.len() == 1 {
            format!("{action} {}", file_label(&paths[0]))
        } else {
            format!("{action} {done} items")
        };
        Ok(see_other(flash_url(&parent, "msg", &text)))
    } else {
        let text = if done > 0 {
            format!("{action} {done}, failed {}: {}", errors.len(), errors[0])
        } else {
            errors[0].clone()
        };
        Ok(see_other(flash_url(&parent, "err", &text)))
    }
}

async fn perform_transfer(
    app: &App,
    moving: bool,
    src_path: &str,
    dst_dir: &str,
) -> std::result::Result<(), String> {
    if src_path.is_empty() {
        return Err("cannot transfer the shared folder".to_string());
    }
    if app.contains_internal(src_path) {
        return Err("cannot transfer the search index".to_string());
    }
    let source = app.resolve(src_path).await?;
    let source_meta = tokio::fs::metadata(&source)
        .await
        .map_err(|error| io_message(&error))?;
    let Some(name) = source.file_name().map(|name| name.to_owned()) else {
        return Err("source has no name".to_string());
    };

    let destination_dir = app.resolve(dst_dir).await?;
    let destination_meta = tokio::fs::metadata(&destination_dir)
        .await
        .map_err(|error| io_message(&error))?;
    if !destination_meta.is_dir() {
        return Err("destination is not a folder".to_string());
    }
    let destination = destination_dir.join(&name);
    if destination == source || (source_meta.is_dir() && destination.starts_with(&source)) {
        return Err("cannot place a folder inside itself".to_string());
    }
    let dest_rel = join_rel(dst_dir, &name.to_string_lossy());
    if app.is_internal_rel(&dest_rel) {
        return Err("cannot overwrite the search index".to_string());
    }
    if tokio::fs::try_exists(&destination).await.unwrap_or(true) {
        return Err(format!(
            "destination already exists: {}",
            file_label(&destination.to_string_lossy())
        ));
    }

    if moving {
        match tokio::fs::rename(&source, &destination).await {
            Ok(()) => {
                app.index_rename(src_path, &dest_rel, source_meta.is_dir())
                    .await;
            }
            Err(error) if error.raw_os_error() == Some(18) => {
                // EXDEV: different filesystem/mount, fall back to copy + remove.
                if let Err(error) = copy_any(&source, &destination, source_meta.is_dir()).await {
                    cleanup(&destination, source_meta.is_dir()).await;
                    return Err(io_message(&error));
                }
                if source_meta.is_dir() {
                    tokio::fs::remove_dir_all(&source)
                        .await
                        .map_err(|error| io_message(&error))?;
                    app.index_add_tree(&dest_rel).await;
                } else {
                    tokio::fs::remove_file(&source)
                        .await
                        .map_err(|error| io_message(&error))?;
                    app.index_upsert(&dest_rel, false).await;
                }
                app.index_remove(src_path).await;
            }
            Err(error) => return Err(io_message(&error)),
        }
        Ok(())
    } else {
        if let Err(error) = copy_any(&source, &destination, source_meta.is_dir()).await {
            cleanup(&destination, source_meta.is_dir()).await;
            return Err(io_message(&error));
        }
        if source_meta.is_dir() {
            app.index_add_tree(&dest_rel).await;
        } else {
            app.index_upsert(&dest_rel, false).await;
        }
        Ok(())
    }
}
