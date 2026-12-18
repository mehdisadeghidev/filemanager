use futures_util::TryStreamExt;
use http_body::Frame;
use http_body_util::StreamBody;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use tokio::{fs::File, io::AsyncReadExt};
use tokio_util::io::ReaderStream;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, HeaderValue,
        content::Form,
        error::not_found,
        header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE},
        response::Response,
        route,
    },
};

use crate::app::App;

const DISPOSITION_ENCODE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

#[derive(Deserialize)]
struct DownloadQuery {
    path: String,
}

#[route(GET "/download")]
pub async fn download(cx: &Cx, Form(query): Form<DownloadQuery>) -> Result<Response> {
    serve(cx, query, true).await
}

#[route(GET "/raw")]
pub async fn raw(cx: &Cx, Form(query): Form<DownloadQuery>) -> Result<Response> {
    serve(cx, query, false).await
}

async fn serve(cx: &Cx, query: DownloadQuery, attachment: bool) -> Result<Response> {
    let app = context::<App>(cx);
    if app.is_internal_rel(&query.path) {
        return Err(not_found().into());
    }
    let file_path = app.resolve(&query.path).await.map_err(|_| not_found())?;

    let metadata = tokio::fs::metadata(&file_path)
        .await
        .map_err(|_| not_found())?;
    if !metadata.is_file() {
        return Err(not_found().into());
    }
    let file = File::open(&file_path).await.map_err(|_| not_found())?;
    let metadata = file.metadata().await.map_err(|_| not_found())?;
    let length = metadata.len();

    let name = file_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "download".to_string());
    let disposition = format!(
        "{}; filename=\"{}\"; filename*=UTF-8''{}",
        if attachment { "attachment" } else { "inline" },
        header_name_fallback(&name),
        utf8_percent_encode(&name, DISPOSITION_ENCODE)
    );

    let stream = ReaderStream::with_capacity(file.take(length), 64 * 1024)
        .map_ok(Frame::<topcoat::router::request::Bytes>::data);
    let mut response = Response::new(Body::new(StreamBody::new(stream)));
    let headers = response.headers_mut();
    let mime = mime_guess::from_path(&file_path)
        .first_raw()
        .unwrap_or("application/octet-stream");
    let content_type = if mime.starts_with("text/")
        || matches!(
            mime,
            "application/json" | "application/javascript" | "application/xml"
        ) {
        format!("{mime}; charset=utf-8")
    } else {
        mime.to_string()
    };
    let content_type = HeaderValue::from_str(&content_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    headers.insert(CONTENT_TYPE, content_type);
    headers.insert(CONTENT_LENGTH, HeaderValue::from(length));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(CONTENT_DISPOSITION, value);
    }
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        topcoat::router::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if !attachment
        && matches!(
            mime,
            "text/html"
                | "application/xhtml+xml"
                | "image/svg+xml"
                | "text/xml"
                | "application/xml"
        )
    {
        headers.insert(
            topcoat::router::HeaderName::from_static("content-security-policy"),
            HeaderValue::from_static("sandbox"),
        );
    }
    Ok(response)
}

fn header_name_fallback(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' && c != '\\' && c != ';' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "download".to_string()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_header_name_is_ascii_safe() {
        assert_eq!(header_name_fallback("a\"b.txt"), "a_b.txt");
        assert_eq!(header_name_fallback("caf\u{e9}.txt"), "caf_.txt");
        assert_eq!(header_name_fallback(""), "download");
    }
}
