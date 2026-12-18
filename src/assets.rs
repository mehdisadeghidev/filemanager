use topcoat::{
    Result,
    context::Cx,
    router::{HeaderName, HeaderValue, header::CONTENT_TYPE, route},
};

const STYLE: &str = include_str!("style.css");
const SCRIPT: &str = include_str!("app.js");
const FONT: &[u8] = include_bytes!("../assets/InterVariable.woff2");

#[route(GET "/style.css")]
pub async fn stylesheet(cx: &Cx) -> Result<([(HeaderName, HeaderValue); 1], &'static str)> {
    let _ = cx;
    Ok((
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("text/css; charset=utf-8"),
        )],
        STYLE,
    ))
}

#[route(GET "/app.js")]
pub async fn javascript(cx: &Cx) -> Result<([(HeaderName, HeaderValue); 1], &'static str)> {
    let _ = cx;
    Ok((
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("text/javascript; charset=utf-8"),
        )],
        SCRIPT,
    ))
}

#[route(GET "/InterVariable.woff2")]
pub async fn font(cx: &Cx) -> Result<([(HeaderName, HeaderValue); 1], &'static [u8])> {
    let _ = cx;
    Ok((
        [(CONTENT_TYPE, HeaderValue::from_static("font/woff2"))],
        FONT,
    ))
}
