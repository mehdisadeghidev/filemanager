use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use tokio::{
    fs::{File, OpenOptions},
    io::{AsyncSeekExt, AsyncWriteExt, SeekFrom},
};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        BodyLimit, StatusCode,
        content::{Form, Json, multipart::Multipart},
        error::see_other,
        header::ACCEPT,
        request::headers,
        response::{IntoResponse, Response},
        route,
    },
};

use crate::{
    app::App,
    format::{human_size, io_message},
    paths::{join_rel, valid_name},
    urls::flash_url,
};

static NEXT_UPLOAD: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize)]
struct UploadResponse {
    ok: bool,
    message: String,
    redirect: Option<String>,
}

struct UploadOutcome {
    count: usize,
    total: u64,
    errors: Vec<String>,
}

#[derive(Serialize)]
struct ChunkResponse {
    ok: bool,
    message: String,
}

#[derive(Deserialize)]
struct CancelForm {
    upload_id: String,
    path: String,
}

#[derive(Serialize)]
struct CancelResponse {
    ok: bool,
    message: String,
}

#[route(POST "/upload", with(BodyLimit::disable()))]
pub async fn upload(cx: &Cx, mut multipart: Multipart) -> Result<Response> {
    let app = context::<App>(cx);
    let mut path = String::new();

    let (ok, message, count) = match upload_fields(app, &mut multipart, &mut path).await {
        Ok(outcome) => {
            let size = human_size(outcome.total);
            let files = if outcome.count == 1 { "file" } else { "files" };
            if outcome.errors.is_empty() {
                (
                    true,
                    format!("Uploaded {} {files} ({size})", outcome.count),
                    outcome.count,
                )
            } else if outcome.count == 0 {
                let message = if outcome.errors.len() == 1 {
                    outcome.errors[0].clone()
                } else {
                    format!("failed {}: {}", outcome.errors.len(), outcome.errors[0])
                };
                (false, message, 0)
            } else {
                (
                    false,
                    format!(
                        "Uploaded {} {files} ({size}), failed {}: {}",
                        outcome.count,
                        outcome.errors.len(),
                        outcome.errors[0]
                    ),
                    outcome.count,
                )
            }
        }
        Err(message) => (false, message, 0),
    };

    if wants_json(cx) {
        let redirect = (count > 0).then(|| {
            let key = if ok { "msg" } else { "err" };
            flash_url(&path, key, &message)
        });
        let response = UploadResponse {
            ok,
            message,
            redirect,
        };
        let status = if ok {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        return (status, Json(response)).into_response(cx);
    }

    let target = if ok {
        flash_url(&path, "msg", &message)
    } else {
        flash_url(&path, "err", &message)
    };
    see_other(target).into_response(cx)
}

fn wants_json(cx: &Cx) -> bool {
    headers(cx)
        .get(ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("application/json"))
}

#[route(POST "/upload/chunk", with(BodyLimit::disable()))]
pub async fn upload_chunk(cx: &Cx, mut multipart: Multipart) -> Result<Response> {
    let app = context::<App>(cx);
    match chunk_fields(app, &mut multipart).await {
        Ok(()) => (
            StatusCode::OK,
            Json(ChunkResponse {
                ok: true,
                message: String::new(),
            }),
        )
            .into_response(cx),
        Err(message) => (
            StatusCode::BAD_REQUEST,
            Json(ChunkResponse { ok: false, message }),
        )
            .into_response(cx),
    }
}

async fn chunk_fields(app: &App, multipart: &mut Multipart) -> std::result::Result<(), String> {
    let mut upload_id = String::new();
    let mut path = String::new();
    let mut name = String::new();
    let mut index: Option<usize> = None;
    let mut offset: Option<u64> = None;
    let mut last = false;
    let mut wrote = false;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|error| error.to_string())?
    {
        match field.name() {
            Some("upload_id") => {
                upload_id = field.text().await.map_err(|error| error.to_string())?;
            }
            Some("path") => {
                path = field.text().await.map_err(|error| error.to_string())?;
            }
            Some("name") => {
                name = field.text().await.map_err(|error| error.to_string())?;
            }
            Some("index") => {
                index = Some(
                    field
                        .text()
                        .await
                        .map_err(|error| error.to_string())?
                        .parse()
                        .map_err(|_| "invalid file index".to_string())?,
                );
            }
            Some("offset") => {
                offset = Some(
                    field
                        .text()
                        .await
                        .map_err(|error| error.to_string())?
                        .parse()
                        .map_err(|_| "invalid upload offset".to_string())?,
                );
            }
            Some("last") => {
                last = field.text().await.map_err(|error| error.to_string())? == "1";
            }
            Some("chunk") => {
                if wrote {
                    return Err("duplicate upload chunk".to_string());
                }
                if !valid_upload_id(&upload_id) {
                    return Err("invalid upload id".to_string());
                }
                let index = index.ok_or_else(|| "missing file index".to_string())?;
                let offset = offset.ok_or_else(|| "missing upload offset".to_string())?;
                let name =
                    clean_file_name(&name).ok_or_else(|| format!("invalid file name: {name}"))?;
                let file_rel = join_rel(&path, &name);
                if app.is_internal_rel(&file_rel) {
                    return Err("reserved file name".to_string());
                }
                let dir = app.resolve(&path).await?;
                let metadata = tokio::fs::metadata(&dir)
                    .await
                    .map_err(|error| io_message(&error))?;
                if !metadata.is_dir() {
                    return Err("destination is not a folder".to_string());
                }
                let temp = dir.join(format!(".fm-upload-{upload_id}-{index}"));
                let mut handle = OpenOptions::new()
                    .create(true)
                    .read(true)
                    .write(true)
                    .truncate(false)
                    .open(&temp)
                    .await
                    .map_err(|error| io_message(&error))?;
                let current = handle
                    .metadata()
                    .await
                    .map_err(|error| io_message(&error))?
                    .len();
                if offset > current {
                    return Err("upload data is missing".to_string());
                }
                handle
                    .set_len(offset)
                    .await
                    .map_err(|error| io_message(&error))?;
                handle
                    .seek(SeekFrom::Start(offset))
                    .await
                    .map_err(|error| io_message(&error))?;

                let mut file = tokio::io::BufWriter::with_capacity(64 * 1024, handle);
                while let Some(chunk) = field.chunk().await.map_err(|error| error.to_string())? {
                    file.write_all(&chunk)
                        .await
                        .map_err(|error| io_message(&error))?;
                }
                file.flush().await.map_err(|error| io_message(&error))?;
                drop(file);
                if last {
                    tokio::fs::rename(&temp, dir.join(&name))
                        .await
                        .map_err(|error| io_message(&error))?;
                    app.index_upsert(&file_rel, false).await;
                }
                wrote = true;
            }
            _ => {
                while field
                    .chunk()
                    .await
                    .map_err(|error| error.to_string())?
                    .is_some()
                {}
            }
        }
    }

    if !wrote {
        return Err("missing upload data".to_string());
    }
    Ok(())
}

#[route(POST "/upload/cancel")]
pub async fn cancel_upload(cx: &Cx, Form(form): Form<CancelForm>) -> Result<Json<CancelResponse>> {
    let app = context::<App>(cx);
    if !valid_upload_id(&form.upload_id) {
        return Ok(Json(CancelResponse {
            ok: false,
            message: "invalid upload id".to_string(),
        }));
    }
    let dir = match app.resolve(&form.path).await {
        Ok(dir) => dir,
        Err(message) => {
            return Ok(Json(CancelResponse { ok: false, message }));
        }
    };
    let prefix = format!(".fm-upload-{}-", form.upload_id);
    let mut removed = 0usize;
    let mut reader = match tokio::fs::read_dir(&dir).await {
        Ok(reader) => reader,
        Err(error) => {
            return Ok(Json(CancelResponse {
                ok: false,
                message: io_message(&error),
            }));
        }
    };
    while let Ok(Some(entry)) = reader.next_entry().await {
        if entry.file_name().to_string_lossy().starts_with(&prefix)
            && tokio::fs::remove_file(entry.path()).await.is_ok()
        {
            removed += 1;
        }
    }
    Ok(Json(CancelResponse {
        ok: true,
        message: format!("removed {removed} temporary file(s)"),
    }))
}

fn valid_upload_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

async fn upload_fields(
    app: &App,
    multipart: &mut Multipart,
    path: &mut String,
) -> std::result::Result<UploadOutcome, String> {
    let mut destination: Option<PathBuf> = None;
    let mut count = 0usize;
    let mut total = 0u64;
    let mut errors = Vec::new();

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|error| error.to_string())?
    {
        match field.name() {
            Some("path") => {
                *path = field.text().await.map_err(|error| error.to_string())?;
            }
            Some("files") => {
                let Some(raw_name) = field.file_name().map(str::to_owned) else {
                    continue;
                };
                if raw_name.is_empty() {
                    continue;
                }
                if destination.is_none() {
                    let dir = app.resolve(path).await?;
                    if !tokio::fs::metadata(&dir)
                        .await
                        .map_err(|error| io_message(&error))?
                        .is_dir()
                    {
                        return Err("destination is not a folder".to_string());
                    }
                    destination = Some(dir);
                }
                let Some(name) = clean_file_name(&raw_name) else {
                    errors.push(format!("{raw_name}: invalid file name"));
                    continue;
                };
                let rel = join_rel(path, &name);
                if app.is_internal_rel(&rel) {
                    errors.push(format!("{name}: reserved file name"));
                    continue;
                }
                let dir = destination.as_ref().expect("destination resolved");
                let temp = dir.join(format!(
                    ".fm-upload-{}-{}",
                    std::process::id(),
                    NEXT_UPLOAD.fetch_add(1, Ordering::Relaxed)
                ));

                let written: std::result::Result<u64, String> = async {
                    let handle = File::create(&temp)
                        .await
                        .map_err(|error| io_message(&error))?;
                    let mut file = tokio::io::BufWriter::with_capacity(64 * 1024, handle);
                    let mut bytes = 0u64;
                    while let Some(chunk) =
                        field.chunk().await.map_err(|error| error.to_string())?
                    {
                        file.write_all(&chunk)
                            .await
                            .map_err(|error| io_message(&error))?;
                        bytes += chunk.len() as u64;
                    }
                    file.flush().await.map_err(|error| io_message(&error))?;
                    drop(file);
                    tokio::fs::rename(&temp, dir.join(&name))
                        .await
                        .map_err(|error| io_message(&error))?;
                    Ok(bytes)
                }
                .await;

                match written {
                    Ok(bytes) => {
                        app.index_upsert(&rel, false).await;
                        count += 1;
                        total += bytes;
                    }
                    Err(error) => {
                        let _ = tokio::fs::remove_file(&temp).await;
                        errors.push(format!("{name}: {error}"));
                    }
                }
            }
            _ => {
                while field
                    .chunk()
                    .await
                    .map_err(|error| error.to_string())?
                    .is_some()
                {}
            }
        }
    }

    if count == 0 && errors.is_empty() {
        return Err("no files selected".to_string());
    }
    Ok(UploadOutcome {
        count,
        total,
        errors,
    })
}

fn clean_file_name(name: &str) -> Option<String> {
    valid_name(name).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_ids_are_simple_path_components() {
        assert!(valid_upload_id("1b4e28ba-2fa1-11d2-883f-0016d3cca427"));
        assert!(valid_upload_id("fallback_123-abc"));
        assert!(!valid_upload_id(""));
        assert!(!valid_upload_id("../escape"));
        assert!(!valid_upload_id("a/b"));
        assert!(!valid_upload_id(&"x".repeat(129)));
    }
}
