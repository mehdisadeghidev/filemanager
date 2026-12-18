use std::{io, path::Path};

use tokio::{fs::File, io::AsyncReadExt};

use crate::{
    app::App,
    format::{human_age, human_size, io_message},
    paths::parent_of,
    urls::{download_url, list_url, raw_url},
};

/// Text previews read at most this many bytes; larger files show the start.
pub const PREVIEW_LIMIT: u64 = 1024 * 1024;

pub enum PreviewKind {
    Image,
    Pdf,
    Video,
    Audio,
    Text { content: String, truncated: bool },
    Unsupported,
}

pub struct Preview {
    pub rel: String,
    pub name: String,
    pub size: String,
    pub age: String,
    pub parent_url: String,
    pub raw_url: String,
    pub download_url: String,
    pub kind: PreviewKind,
    pub markdown: Option<String>,
}

impl Preview {
    pub fn can_open_raw(&self) -> bool {
        !matches!(&self.kind, PreviewKind::Unsupported)
    }
}

pub async fn load(app: &App, rel: &str) -> Result<Preview, String> {
    if app.is_internal_rel(rel) {
        return Err("not found".to_string());
    }
    let path = app.resolve(rel).await?;
    let metadata = tokio::fs::metadata(&path)
        .await
        .map_err(|error| io_message(&error))?;
    if !metadata.is_file() {
        return Err("not a file".to_string());
    }
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| rel.to_string());
    let kind = match media_kind(&path) {
        Some(kind) => kind,
        None => {
            let (bytes, truncated) = read_prefix(&path, PREVIEW_LIMIT)
                .await
                .map_err(|error| io_message(&error))?;
            match text_preview(&bytes, truncated) {
                Some((content, truncated)) => PreviewKind::Text { content, truncated },
                None => PreviewKind::Unsupported,
            }
        }
    };
    let markdown = match &kind {
        PreviewKind::Text { content, .. } if crate::markdown::is_markdown(&name) => {
            Some(crate::markdown::render(content, rel))
        }
        _ => None,
    };
    Ok(Preview {
        rel: rel.to_string(),
        name,
        size: human_size(metadata.len()),
        age: human_age(metadata.modified().ok()),
        parent_url: list_url(parent_of(rel)),
        raw_url: raw_url(rel),
        download_url: download_url(rel),
        kind,
        markdown,
    })
}

/// Maps extensions browsers render inline to preview kinds. Anything not
/// listed here is tried as UTF-8 text and otherwise reported unsupported.
fn media_kind(path: &Path) -> Option<PreviewKind> {
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "avif" | "ico" | "svg" | "apng" => {
            Some(PreviewKind::Image)
        }
        "pdf" => Some(PreviewKind::Pdf),
        "mp4" | "webm" | "ogv" | "m4v" => Some(PreviewKind::Video),
        "mp3" | "wav" | "ogg" | "oga" | "flac" | "m4a" | "aac" | "opus" | "weba" => {
            Some(PreviewKind::Audio)
        }
        _ => None,
    }
}

async fn read_prefix(path: &Path, limit: u64) -> io::Result<(Vec<u8>, bool)> {
    let file = File::open(path).await?;
    let mut reader = file.take(limit + 1);
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).await?;
    let truncated = bytes.len() as u64 > limit;
    if truncated {
        bytes.truncate(limit as usize);
    }
    Ok((bytes, truncated))
}

/// Returns `(text, truncated)` for reasonable UTF-8 text, `None` for binary.
fn text_preview(bytes: &[u8], truncated: bool) -> Option<(String, bool)> {
    if bytes.contains(&0) {
        return None;
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    if text
        .bytes()
        .any(|byte| byte < 0x20 && !matches!(byte, b'\n' | b'\r' | b'\t' | 0x0c))
    {
        return None;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    Some((text.to_string(), truncated))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_detection_rejects_binary_and_handles_truncation() {
        assert_eq!(
            text_preview(b"hello\nworld\n", false),
            Some(("hello\nworld\n".to_string(), false))
        );
        assert_eq!(text_preview(b"hello\0world", false), None);
        let mut cut = "caf\u{e9}".as_bytes().to_vec();
        cut.pop();
        assert_eq!(text_preview(&cut, true), Some(("caf".to_string(), true)));
        assert_eq!(text_preview(&cut, false), None);
        assert_eq!(
            text_preview(b"\xef\xbb\xbfhi", false),
            Some(("hi".to_string(), false))
        );
    }

    #[test]
    fn media_types_use_browser_previewable_extensions_only() {
        assert!(matches!(
            media_kind(Path::new("a.PNG")),
            Some(PreviewKind::Image)
        ));
        assert!(matches!(
            media_kind(Path::new("a.pdf")),
            Some(PreviewKind::Pdf)
        ));
        assert!(matches!(
            media_kind(Path::new("a.mp4")),
            Some(PreviewKind::Video)
        ));
        assert!(matches!(
            media_kind(Path::new("a.flac")),
            Some(PreviewKind::Audio)
        ));
        assert!(media_kind(Path::new("a.zip")).is_none());
        assert!(media_kind(Path::new("a.mkv")).is_none());
        assert!(media_kind(Path::new("a.html")).is_none());
    }
}
