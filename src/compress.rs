use std::{ffi::OsString, path::Path, process::Stdio};

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        content::{Form, Json},
        route,
    },
};

use crate::{
    app::App,
    extract::find_tool,
    format::{human_size, io_message},
    paths::{file_label, is_temp_name, join_rel, parent_of, parse_paths, valid_name},
    urls::flash_url,
};

const FORMATS: &[&str] = &["zip", "7z", "tar", "tar.gz"];

#[derive(Deserialize)]
struct CompressForm {
    paths: String,
    dst_dir: Option<String>,
    format: String,
}

#[derive(Serialize)]
struct CompressResponse {
    ok: bool,
    message: String,
    redirect: String,
}

#[route(POST "/compress")]
pub async fn compress(cx: &Cx, Form(form): Form<CompressForm>) -> Result<Json<CompressResponse>> {
    let app = context::<App>(cx);
    let dst_dir = form.dst_dir.unwrap_or_default();
    let paths = match parse_paths(&form.paths) {
        Ok(paths) => paths,
        Err(message) => {
            return Ok(Json(CompressResponse {
                ok: false,
                message,
                redirect: String::new(),
            }));
        }
    };
    match compress_into(app, &paths, &dst_dir, &form.format).await {
        Ok(message) => Ok(Json(CompressResponse {
            ok: true,
            redirect: flash_url(&dst_dir, "msg", &message),
            message,
        })),
        Err(message) => Ok(Json(CompressResponse {
            ok: false,
            message,
            redirect: String::new(),
        })),
    }
}

async fn compress_into(
    app: &App,
    paths: &[String],
    dst_dir: &str,
    format: &str,
) -> std::result::Result<String, String> {
    if !FORMATS.contains(&format) {
        return Err(format!("unsupported archive format: {format}"));
    }
    let mut names = Vec::with_capacity(paths.len());
    let mut source_parent: Option<String> = None;
    for rel in paths {
        if rel.is_empty() {
            return Err("cannot compress the shared folder".to_string());
        }
        if app.contains_internal(rel) {
            return Err("cannot compress the search index".to_string());
        }
        let name = file_label(rel);
        if !valid_name(name) {
            return Err("invalid path".to_string());
        }
        app.resolve(rel).await?;
        let parent = parent_of(rel).to_string();
        if let Some(existing) = &source_parent {
            if existing != &parent {
                return Err("selected items must be in the same folder".to_string());
            }
        } else {
            source_parent = Some(parent);
        }
        names.push(name.to_string());
    }
    let source_rel = source_parent.unwrap_or_default();
    let source_dir = app.resolve(&source_rel).await?;
    let destination = app.resolve(dst_dir).await?;
    let metadata = tokio::fs::metadata(&destination)
        .await
        .map_err(|error| io_message(&error))?;
    if !metadata.is_dir() {
        return Err("destination is not a folder".to_string());
    }

    let base = archive_base(paths, dst_dir);
    let (target, target_rel) = unique_target(app, &destination, dst_dir, &base, format).await?;
    if let Err(message) = create_archive(format, &source_dir, &target, &names).await {
        let _ = tokio::fs::remove_file(&target).await;
        return Err(message);
    }
    let size = tokio::fs::metadata(&target)
        .await
        .map(|metadata| human_size(metadata.len()))
        .unwrap_or_else(|_| "unknown size".to_string());
    app.index_upsert(&target_rel, false).await;
    let count = paths.len();
    let item_word = if count == 1 { "item" } else { "items" };
    let name = file_label(&target_rel);
    Ok(format!("Compressed {count} {item_word} to {name} ({size})"))
}

fn archive_base(paths: &[String], dst_dir: &str) -> String {
    let raw = if paths.len() == 1 {
        let name = file_label(&paths[0]);
        Path::new(name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(name)
            .to_string()
    } else if dst_dir.is_empty() {
        "archive".to_string()
    } else {
        file_label(dst_dir).to_string()
    };
    let base = raw.trim();
    if base.is_empty() || base.starts_with(".fm-") || !valid_name(base) {
        "archive".to_string()
    } else {
        base.to_string()
    }
}

async fn unique_target(
    app: &App,
    destination: &Path,
    dst_dir: &str,
    base: &str,
    extension: &str,
) -> std::result::Result<(std::path::PathBuf, String), String> {
    for counter in 1..=9999u32 {
        let name = if counter == 1 {
            format!("{base}.{extension}")
        } else {
            format!("{base} ({counter}).{extension}")
        };
        let rel = join_rel(dst_dir, &name);
        if app.is_internal_rel(&rel) || is_temp_name(&name) {
            continue;
        }
        let target = destination.join(&name);
        if tokio::fs::symlink_metadata(&target).await.is_err() {
            return Ok((target, rel));
        }
    }
    Err("could not choose an archive name".to_string())
}

async fn create_archive(
    format: &str,
    source_dir: &Path,
    target: &Path,
    names: &[String],
) -> std::result::Result<(), String> {
    let archive_arg = OsString::from(target.as_os_str());
    let name_args = || names.iter().map(OsString::from);
    match format {
        "7z" => {
            let tool = find_tool(&["7zz", "7z", "7za"])
                .ok_or_else(|| "no compressor available for 7z (install 7zip)".to_string())?;
            let mut args = vec![
                OsString::from("a"),
                OsString::from("-t7z"),
                OsString::from("-y"),
                OsString::from("-bso0"),
                OsString::from("-bsp0"),
                OsString::from("--"),
                archive_arg,
            ];
            args.extend(name_args());
            run_compressor(&tool, &args, source_dir, true, target).await
        }
        "zip" => {
            if let Some(tool) = find_tool(&["7zz", "7z", "7za"]) {
                let mut args = vec![
                    OsString::from("a"),
                    OsString::from("-tzip"),
                    OsString::from("-y"),
                    OsString::from("-bso0"),
                    OsString::from("-bsp0"),
                    OsString::from("--"),
                    archive_arg,
                ];
                args.extend(name_args());
                return run_compressor(&tool, &args, source_dir, true, target).await;
            }
            let tool = find_tool(&["zip"]).ok_or_else(|| {
                "no compressor available for zip (install 7zip or zip)".to_string()
            })?;
            let mut args = vec![
                OsString::from("-q"),
                OsString::from("-r"),
                archive_arg,
                OsString::from("--"),
            ];
            args.extend(name_args());
            run_compressor(&tool, &args, source_dir, false, target).await
        }
        "tar" | "tar.gz" => {
            let tool = find_tool(&["bsdtar", "tar"]).ok_or_else(|| {
                "no compressor available for tar (install 7zip or tar)".to_string()
            })?;
            let mut args = vec![
                OsString::from(if format == "tar.gz" { "-czf" } else { "-cf" }),
                archive_arg,
                OsString::from("--"),
            ];
            args.extend(name_args());
            run_compressor(&tool, &args, source_dir, false, target).await
        }
        _ => Err(format!("unsupported archive format: {format}")),
    }
}

async fn run_compressor(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    allow_warning: bool,
    target: &Path,
) -> std::result::Result<(), String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|error| {
            format!(
                "could not run {}: {}",
                file_label(&program.to_string_lossy()),
                io_message(&error)
            )
        })?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    let ok = output.status.success() || (allow_warning && output.status.code() == Some(1));
    if ok && tokio::fs::symlink_metadata(target).await.is_ok() {
        return Ok(());
    }
    Err(format!("compression failed: {}", summarize(&text)))
}

fn summarize(text: &str) -> String {
    let mut parts = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.is_empty() {
            parts.push(line);
            if parts.len() == 2 {
                break;
            }
        }
    }
    let joined = if parts.is_empty() {
        "compressor returned an error".to_string()
    } else {
        parts.join("; ")
    };
    joined
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "filemanager-compress-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn compresses_into_unique_tar_alongside_files() {
        let root = temp_root("tar");
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/b.txt"), "world").unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let app = App::new(root.clone(), None);

        let message = compress_into(&app, &["a.txt".to_string()], "", "tar")
            .await
            .unwrap_or_else(|error| panic!("compress failed: {error}"));
        assert!(message.contains("a.tar"));
        assert!(root.join("a.tar").is_file());

        let message = compress_into(&app, &["a.txt".to_string()], "", "tar")
            .await
            .unwrap_or_else(|error| panic!("second compress failed: {error}"));
        assert!(message.contains("a (2).tar"));
        assert!(root.join("a (2).tar").is_file());

        let message = compress_into(&app, &["a.txt".to_string(), "sub".to_string()], "", "tar")
            .await
            .unwrap_or_else(|error| panic!("multi compress failed: {error}"));
        assert!(message.contains("archive.tar"));
        assert!(root.join("archive.tar").is_file());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn rejects_invalid_format_and_mixed_parents() {
        let root = temp_root("invalid");
        std::fs::create_dir_all(root.join("x")).unwrap();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::write(root.join("x/b.txt"), "b").unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let app = App::new(root.clone(), None);

        let error = compress_into(&app, &["a.txt".to_string()], "", "rar")
            .await
            .expect_err("unsupported format must fail");
        assert!(error.contains("unsupported archive format"));

        let error = compress_into(
            &app,
            &["a.txt".to_string(), "x/b.txt".to_string()],
            "",
            "tar",
        )
        .await
        .expect_err("mixed parents must fail");
        assert!(error.contains("same folder"));

        let error = compress_into(&app, &["../outside".to_string()], "", "tar")
            .await
            .expect_err("traversal must fail");
        assert!(error.contains("invalid path"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn compresses_zip_when_a_tool_is_available() {
        if find_tool(&["7zz", "7z", "7za", "zip"]).is_none() {
            return;
        }
        let root = temp_root("zip");
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let app = App::new(root.clone(), None);

        let message = compress_into(&app, &["a.txt".to_string()], "", "zip")
            .await
            .unwrap_or_else(|error| panic!("zip compress failed: {error}"));
        assert!(message.contains("a.zip"));
        assert!(root.join("a.zip").is_file());

        // Verify the archive is valid by extracting it back.
        if find_tool(&["7zz", "7z", "7za", "unzip"]).is_some() {
            std::fs::create_dir_all(root.join("out")).unwrap();
            crate::extract::extract_into_for_test(&app, "a.zip", "out")
                .await
                .unwrap_or_else(|error| panic!("extract verification failed: {error}"));
            assert_eq!(
                std::fs::read_to_string(root.join("out/a.txt")).unwrap(),
                "hello"
            );
        }

        std::fs::remove_dir_all(&root).unwrap();
    }
}
