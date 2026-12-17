use serde::Serialize;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{content::Json, route},
};

use crate::app::App;

#[derive(Serialize)]
struct ReindexResponse {
    ok: bool,
    message: String,
}

#[route(POST "/reindex")]
pub async fn reindex(cx: &Cx) -> Result<Json<ReindexResponse>> {
    let app = context::<App>(cx);
    let (ok, message) = match &app.state {
        Some(state) => match state.reindex() {
            Ok(()) => (true, "Index rebuild started".to_string()),
            Err(message) => (false, message),
        },
        None => (
            false,
            "Search index is disabled (start with --state)".to_string(),
        ),
    };
    Ok(Json(ReindexResponse { ok, message }))
}
