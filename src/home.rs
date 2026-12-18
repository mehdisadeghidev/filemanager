use serde::Deserialize;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{content::Form, error::not_found, page},
    view::View,
};

use crate::{
    app::App,
    disk,
    entries::{query_entries, sort_entries},
    urls::list_url,
    view::{self, Crumb, Listing},
};

#[derive(Default, Deserialize)]
pub struct ListQuery {
    path: Option<String>,
    q: Option<String>,
    msg: Option<String>,
    err: Option<String>,
}

#[page("/")]
pub async fn home(cx: &Cx, query: Option<Form<ListQuery>>) -> Result<impl View> {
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
    let storage = disk::folder_usage(&dir);

    let mut crumbs = vec![Crumb {
        label: "Home".to_string(),
        url: list_url(""),
    }];
    let mut accumulated = String::new();
    for segment in rel_path.split('/').filter(|segment| !segment.is_empty()) {
        if !accumulated.is_empty() {
            accumulated.push('/');
        }
        accumulated.push_str(segment);
        crumbs.push(Crumb {
            label: segment.to_string(),
            url: list_url(&accumulated),
        });
    }

    Ok(view::page(
        cx,
        Listing {
            path: rel_path,
            crumbs,
            entries,
            query: q,
            ok: query.msg,
            err: query.err,
            index_enabled: app.state.is_some(),
            storage,
        },
    ))
}
