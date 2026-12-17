use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use tokio::{fs::File, io::AsyncWriteExt};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        BodyLimit,
        content::multipart::Multipart,
        error::{SeeOther, see_other},
        route,
    },
};

use crate::{
    app::App,
    format::{human_size, io_message},
    paths::valid_name,
    urls::flash_url,
};

static NEXT_UPLOAD: AtomicU64 = AtomicU64::new(0);

#[route(POST "/upload", with(BodyLimit::disable()))]
pub async fn upload(cx: &Cx, mut multipart: Multipart) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let mut path = String::new();

    match upload_fields(app, &mut multipart, &mut path).await {
        Ok((count, bytes)) => Ok(see_other(flash_url(
            &path,
            "msg",
            &format!("Uploaded {count} file(s) ({})", human_size(bytes)),
        ))),
        Err(message) => Ok(see_other(flash_url(&path, "err", &message))),
    }
}

async fn upload_fields(
    app: &App,
    multipart: &mut Multipart,
    path: &mut String,
) -> std::result::Result<(usize, u64), String> {
    let mut destination: Option<PathBuf> = None;
    let mut count = 0usize;
    let mut total = 0u64;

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
                    return Err(format!("invalid file name: {raw_name}"));
                };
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
                        count += 1;
                        total += bytes;
                    }
                    Err(error) => {
                        let _ = tokio::fs::remove_file(&temp).await;
                        return Err(error);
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

    if count == 0 {
        return Err("no files selected".to_string());
    }
    Ok((count, total))
}

fn clean_file_name(name: &str) -> Option<String> {
    valid_name(name).then(|| name.to_string())
}
