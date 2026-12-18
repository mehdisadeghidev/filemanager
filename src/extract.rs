use std::{
    ffi::OsString,
    io,
    path::Path,
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
};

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
    format::io_message,
    paths::{file_label, is_temp_name, join_rel},
    urls::flash_url,
};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

const ARCHIVE_EXTENSIONS: &[&str] = &[
    "zip", "rar", "7z", "tar", "tgz", "gz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "tzst",
    "lz4", "tlz4", "lz", "tlz", "lzma", "tlzma", "cab", "iso", "arj", "cpio", "deb", "rpm", "jar",
    "war", "apk", "xpi", "epub", "dmg", "wim", "msi", "xar", "z",
];

const ZIP_EXTENSIONS: &[&str] = &["zip", "jar", "war", "apk", "xpi", "epub"];

const TAR_EXTENSIONS: &[&str] = &[
    "tar", "tgz", "gz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "tzst", "lz4", "tlz4", "lz",
    "tlz", "lzma", "tlzma", "z",
];

/// True when the file name ends in a common archive or compressed-file extension.
pub fn is_archive_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    ARCHIVE_EXTENSIONS
        .iter()
        .any(|known| ext.eq_ignore_ascii_case(known))
}

#[derive(Deserialize)]
struct ExtractForm {
    path: String,
    dst_dir: Option<String>,
    password: Option<String>,
}

#[derive(Serialize)]
struct ExtractResponse {
    ok: bool,
    needs_password: bool,
    message: String,
    redirect: String,
}

#[route(POST "/extract")]
pub async fn extract(cx: &Cx, Form(form): Form<ExtractForm>) -> Result<Json<ExtractResponse>> {
    let app = context::<App>(cx);
    let dst_dir = form.dst_dir.unwrap_or_default();
    let password = form.password.unwrap_or_default();
    match extract_into(app, &form.path, &dst_dir, &password).await {
        Ok(message) => Ok(Json(ExtractResponse {
            ok: true,
            needs_password: false,
            redirect: flash_url(&dst_dir, "msg", &message),
            message,
        })),
        Err(failure) => Ok(Json(ExtractResponse {
            ok: false,
            needs_password: failure.needs_password,
            message: failure.message,
            redirect: String::new(),
        })),
    }
}

struct Failure {
    message: String,
    needs_password: bool,
}

impl Failure {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            needs_password: false,
        }
    }

    fn password(had_password: bool) -> Self {
        Self {
            message: if had_password {
                "Incorrect password".to_string()
            } else {
                "Password required".to_string()
            },
            needs_password: true,
        }
    }
}

async fn extract_into(
    app: &App,
    path: &str,
    dst_dir: &str,
    password: &str,
) -> std::result::Result<String, Failure> {
    if path.is_empty() {
        return Err(Failure::plain("cannot extract the shared folder"));
    }
    if app.contains_internal(path) {
        return Err(Failure::plain("cannot extract the search index"));
    }
    let archive = app.resolve(path).await.map_err(Failure::plain)?;
    let metadata = tokio::fs::metadata(&archive)
        .await
        .map_err(|error| Failure::plain(io_message(&error)))?;
    if !metadata.is_file() {
        return Err(Failure::plain("not a file"));
    }
    let destination = app.resolve(dst_dir).await.map_err(Failure::plain)?;
    let metadata = tokio::fs::metadata(&destination)
        .await
        .map_err(|error| Failure::plain(io_message(&error)))?;
    if !metadata.is_dir() {
        return Err(Failure::plain("destination is not a folder"));
    }

    let temp = create_temp_dir(&destination)
        .await
        .map_err(|error| Failure::plain(io_message(&error)))?;
    if let Err(failure) = extract_archive(&archive, &temp, password).await {
        let _ = tokio::fs::remove_dir_all(&temp).await;
        return Err(failure);
    }

    let mut names = Vec::new();
    let mut reader = match tokio::fs::read_dir(&temp).await {
        Ok(reader) => reader,
        Err(error) => {
            let _ = tokio::fs::remove_dir_all(&temp).await;
            return Err(Failure::plain(io_message(&error)));
        }
    };
    loop {
        match reader.next_entry().await {
            Ok(Some(entry)) => names.push(entry.file_name()),
            Ok(None) => break,
            Err(error) => {
                let _ = tokio::fs::remove_dir_all(&temp).await;
                return Err(Failure::plain(format!(
                    "cannot read extracted files: {}",
                    io_message(&error)
                )));
            }
        }
    }
    drop(reader);

    for name in &names {
        let name_text = name.to_string_lossy();
        let child_rel = join_rel(dst_dir, &name_text);
        if app.contains_internal(&child_rel) || is_temp_name(&name_text) {
            let _ = tokio::fs::remove_dir_all(&temp).await;
            return Err(Failure::plain(format!("reserved path: {name_text}")));
        }
        if tokio::fs::symlink_metadata(destination.join(name))
            .await
            .is_ok()
        {
            let _ = tokio::fs::remove_dir_all(&temp).await;
            return Err(Failure::plain(format!(
                "destination already contains {name_text}"
            )));
        }
    }

    for name in &names {
        let target = destination.join(name);
        let child_rel = join_rel(dst_dir, &name.to_string_lossy());
        if let Err(error) = tokio::fs::rename(temp.join(name), &target).await {
            let _ = tokio::fs::remove_dir_all(&temp).await;
            return Err(Failure::plain(format!(
                "could not move extracted files: {}",
                io_message(&error)
            )));
        }
        let is_dir = tokio::fs::symlink_metadata(&target)
            .await
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        if is_dir {
            app.index_add_tree(&child_rel).await;
        } else {
            app.index_upsert(&child_rel, false).await;
        }
    }
    let _ = tokio::fs::remove_dir(&temp).await;
    Ok(format!("Extracted {}", file_label(path)))
}

async fn create_temp_dir(parent: &Path) -> io::Result<std::path::PathBuf> {
    loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".fm-extract-{}-{id}", std::process::id()));
        match tokio::fs::create_dir(&path).await {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

struct ToolOutput {
    success: bool,
    code: Option<i32>,
    text: String,
}

async fn extract_archive(archive: &Path, dest: &Path, password: &str) -> Result<(), Failure> {
    let extension = archive_extension(archive);
    let had_password = !password.is_empty();

    if let Some(tool) = find_tool(&["7zz", "7z", "7za"]) {
        let mut args = vec![
            OsString::from("x"),
            OsString::from("-y"),
            OsString::from("-bd"),
            OsString::from("-bso0"),
            OsString::from("-bsp0"),
        ];
        let mut output_dir = OsString::from("-o");
        output_dir.push(dest.as_os_str());
        args.push(output_dir);
        if had_password {
            let mut option = OsString::from("-p");
            option.push(password);
            args.push(option);
        }
        args.push(archive.as_os_str().to_owned());
        let output = run_tool(&tool, &args).await?;
        return finish(output, had_password, true, false);
    }

    if is_zip_extension(&extension) {
        if let Some(tool) = find_tool(&["unzip"]) {
            let mut args = vec![
                OsString::from("-o"),
                OsString::from("-q"),
                OsString::from("-d"),
                dest.as_os_str().to_owned(),
            ];
            if had_password {
                args.push(OsString::from("-P"));
                args.push(OsString::from(password));
            }
            args.push(archive.as_os_str().to_owned());
            let output = run_tool(&tool, &args).await?;
            return finish(output, had_password, false, true);
        }
        return Err(Failure::plain(
            "no extractor available (install 7zip or unzip)",
        ));
    }

    if extension == "rar" {
        if let Some(tool) = find_tool(&["unrar"]) {
            let mut args = vec![OsString::from("x"), OsString::from("-o+")];
            if had_password {
                let mut option = OsString::from("-p");
                option.push(password);
                args.push(option);
            } else {
                args.push(OsString::from("-p-"));
            }
            args.push(archive.as_os_str().to_owned());
            let mut dest_arg = dest.as_os_str().to_owned();
            dest_arg.push("/");
            args.push(dest_arg);
            let output = run_tool(&tool, &args).await?;
            return finish(output, had_password, false, false);
        }
        return Err(Failure::plain(
            "no extractor available for RAR archives (install 7zip or unrar)",
        ));
    }

    if TAR_EXTENSIONS.contains(&extension.as_str()) {
        if let Some(tool) = find_tool(&["bsdtar", "tar"]) {
            let args = vec![
                OsString::from("-xf"),
                archive.as_os_str().to_owned(),
                OsString::from("-C"),
                dest.as_os_str().to_owned(),
            ];
            let output = run_tool(&tool, &args).await?;
            return finish(output, had_password, false, false);
        }
        return Err(Failure::plain(
            "no extractor available for this archive (install 7zip or tar)",
        ));
    }

    Err(Failure::plain(
        "no extractor available for this archive (install 7zip)",
    ))
}

fn archive_extension(path: &Path) -> String {
    path.extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn is_zip_extension(extension: &str) -> bool {
    ZIP_EXTENSIONS.contains(&extension)
}

async fn run_tool(program: &Path, args: &[OsString]) -> Result<ToolOutput, Failure> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|error| {
            Failure::plain(format!(
                "could not run {}: {}",
                file_label(&program.to_string_lossy()),
                io_message(&error)
            ))
        })?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(ToolOutput {
        success: output.status.success(),
        code: output.status.code(),
        text,
    })
}

fn finish(
    output: ToolOutput,
    had_password: bool,
    allow_warning: bool,
    unzip: bool,
) -> Result<(), Failure> {
    // 7-Zip prompts on stdin when no password was given; with stdin nulled that
    // aborts with exit 255 ("Break signaled") instead of a password message.
    let prompt_aborted = allow_warning && !had_password && output.code == Some(255);
    let password_error = looks_like_password_error(&output.text)
        || (unzip && output.code == Some(82))
        || prompt_aborted;
    if password_error {
        return Err(Failure::password(had_password));
    }
    if output.success || (allow_warning && output.code == Some(1)) {
        return Ok(());
    }
    Err(Failure::plain(format!(
        "extraction failed: {}",
        summarize(&output.text)
    )))
}

fn looks_like_password_error(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "wrong password",
        "incorrect password",
        "password is incorrect",
        "unable to get password",
        "enter password",
        "password required",
        "need password",
        "encrypted",
        "passphrase",
    ]
    .iter()
    .any(|pattern| text.contains(pattern))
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
        "extractor returned an error".to_string()
    } else {
        parts.join("; ")
    };
    joined
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

pub(crate) fn find_tool(names: &[&str]) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    for name in names {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
pub(crate) async fn extract_into_for_test(
    app: &App,
    path: &str,
    dst_dir: &str,
) -> std::result::Result<String, String> {
    extract_into(app, path, dst_dir, "")
        .await
        .map_err(|failure| failure.message)
}

#[cfg(test)]
mod tests {
    use std::{process::Command as StdCommand, time::SystemTime};

    use super::*;

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "filemanager-extract-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_tar(root: &Path) -> bool {
        let source = root.join("source");
        std::fs::create_dir_all(source.join("sub")).unwrap();
        std::fs::write(source.join("a.txt"), "hello").unwrap();
        std::fs::write(source.join("sub/b.txt"), "world").unwrap();
        StdCommand::new("tar")
            .args(["-cf"])
            .arg(root.join("bundle.tar"))
            .arg("-C")
            .arg(&source)
            .args(["a.txt", "sub"])
            .status()
            .is_ok_and(|status| status.success())
    }

    #[test]
    fn archive_names_match_extensions_case_insensitively() {
        assert!(is_archive_name("photos.zip"));
        assert!(is_archive_name("backup.TAR.GZ"));
        assert!(is_archive_name("files.rar"));
        assert!(is_archive_name("data.7z"));
        assert!(!is_archive_name("notes.txt"));
        assert!(!is_archive_name("zip"));
        assert!(!is_archive_name(".zip"));
        assert!(!is_archive_name("folder.zip/"));
    }

    #[tokio::test]
    async fn extracts_tar_into_chosen_folder_and_rejects_conflicts() {
        let root = temp_root("tar");
        if !make_tar(&root) {
            return;
        }
        std::fs::create_dir_all(root.join("out")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let app = App::new(root.clone(), None);

        let message = extract_into(&app, "bundle.tar", "out", "")
            .await
            .unwrap_or_else(|failure| panic!("extract failed: {}", failure.message));
        assert_eq!(message, "Extracted bundle.tar");
        assert_eq!(
            std::fs::read_to_string(root.join("out/a.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("out/sub/b.txt")).unwrap(),
            "world"
        );

        let failure = extract_into(&app, "bundle.tar", "out", "")
            .await
            .expect_err("second extraction should conflict");
        assert!(!failure.needs_password);
        assert!(failure.message.contains("already contains"));
        let leftovers: Vec<_> = std::fs::read_dir(root.join("out"))
            .unwrap()
            .flatten()
            .filter(|entry| is_temp_name(&entry.file_name().to_string_lossy()))
            .collect();
        assert!(leftovers.is_empty(), "temporary folder left behind");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn password_errors_are_reported_for_zip_archives() {
        let root = temp_root("zip");
        let source = root.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("a.txt"), "secret").unwrap();
        let archive = root.join("secret.zip");
        let Ok(status) = StdCommand::new("zip")
            .current_dir(&source)
            .args(["-q", "-P", "hunter2"])
            .arg(&archive)
            .arg("a.txt")
            .status()
        else {
            let _ = std::fs::remove_dir_all(&root);
            return;
        };
        if !status.success() {
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        std::fs::create_dir_all(root.join("out")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let app = App::new(root.clone(), None);

        let failure = extract_into(&app, "secret.zip", "out", "")
            .await
            .expect_err("missing password should fail");
        assert!(failure.needs_password);
        assert_eq!(failure.message, "Password required");

        let failure = extract_into(&app, "secret.zip", "out", "wrong")
            .await
            .expect_err("wrong password should fail");
        assert!(failure.needs_password);
        assert_eq!(failure.message, "Incorrect password");
        assert!(!root.join("out/a.txt").exists());

        extract_into(&app, "secret.zip", "out", "hunter2")
            .await
            .unwrap_or_else(|failure| panic!("extract failed: {}", failure.message));
        assert_eq!(
            std::fs::read_to_string(root.join("out/a.txt")).unwrap(),
            "secret"
        );

        std::fs::remove_dir_all(&root).unwrap();
    }
}
