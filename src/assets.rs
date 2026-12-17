use topcoat::{
    Result,
    context::Cx,
    router::{HeaderName, HeaderValue, header::CONTENT_TYPE, route},
};

const STYLE: &str = include_str!("style.css");
const SCRIPT: &str = include_str!("app.js");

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
