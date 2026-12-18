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
    paths::parent_of,
    preview,
    urls::list_url,
    view::{self, Crumb, Listing},
};

#[derive(Default, Deserialize)]
pub struct ListQuery {
    path: Option<String>,
    q: Option<String>,
    msg: Option<String>,
    err: Option<String>,
    preview: Option<String>,
}

#[page("/")]
pub async fn home(cx: &Cx, query: Option<Form<ListQuery>>) -> Result<impl View> {
    let app = context::<App>(cx);
    let ListQuery {
        path,
        q,
        msg,
        err,
        preview,
    } = query.map(|Form(query)| query).unwrap_or_default();
    let preview_rel = preview.filter(|rel| !rel.is_empty());
    let rel_path = preview_rel
        .as_deref()
        .map(parent_of)
        .map(str::to_string)
        .unwrap_or_else(|| path.unwrap_or_default());

    let dir = app.resolve(&rel_path).await.map_err(|_| not_found())?;
    let metadata = tokio::fs::metadata(&dir).await.map_err(|_| not_found())?;
    if !metadata.is_dir() {
        return Err(not_found().into());
    }

    let preview = match preview_rel.as_deref() {
        Some(rel) => Some(preview::load(app, rel).await.map_err(|_| not_found())?),
        None => None,
    };
    let q = if preview.is_some() {
        String::new()
    } else {
        q.unwrap_or_default().trim().to_string()
    };
    let (mut entries, _) = if preview.is_some() {
        (Vec::new(), false)
    } else {
        query_entries(app, &dir, &rel_path, &q).await?
    };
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
            ok: msg,
            err,
            index_enabled: app.state.is_some(),
            storage,
            preview,
        },
    ))
}
