use serde::{Deserialize, Serialize};
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        content::{Form, Json},
        error::not_found,
        route,
    },
};

use crate::{
    app::App,
    entries::{Entry, query_entries, sort_entries},
};

#[derive(Default, Deserialize)]
struct SearchQuery {
    path: Option<String>,
    q: Option<String>,
}

#[derive(Serialize)]
struct SearchResponse {
    entries: Vec<Entry>,
}

#[route(GET "/search")]
pub async fn search(cx: &Cx, query: Option<Form<SearchQuery>>) -> Result<Json<SearchResponse>> {
    let app = context::<App>(cx);
    let query = query.map(|Form(query)| query).unwrap_or_default();
    let rel_path = query.path.unwrap_or_default();
    let dir = app.resolve(&rel_path).await.map_err(|_| not_found())?;
    let metadata = tokio::fs::metadata(&dir).await.map_err(|_| not_found())?;
    if !metadata.is_dir() {
        return Err(not_found().into());
    }
    let q = query.q.unwrap_or_default().trim().to_string();
    let (mut entries, _) = query_entries(app, &dir, &rel_path, &q).await?;
    sort_entries(&mut entries);
    Ok(Json(SearchResponse { entries }))
}
