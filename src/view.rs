use topcoat::{
    context::Cx,
    view::{View, view},
};

use crate::{
    entries::Entry,
    urls::{download_url, list_url},
};

pub struct Crumb {
    pub label: String,
    pub url: String,
}

pub struct Listing {
    pub path: String,
    pub crumbs: Vec<Crumb>,
    pub entries: Vec<Entry>,
    pub query: String,
    pub ok: Option<String>,
    pub err: Option<String>,
    pub index_enabled: bool,
}

pub fn page(cx: &Cx, listing: Listing) -> impl View {
    let Listing {
        path,
        crumbs,
        entries,
        query,
        ok,
        err,
        index_enabled,
    } = listing;
    let searching = !query.is_empty();
    let empty = entries.is_empty();

    view! {
        <!DOCTYPE html>
        <html lang="en">
        <head>
            <meta charset="utf-8">
            <meta name="viewport" content="width=device-width, initial-scale=1">
            <title>"Files"</title>
            <link rel="stylesheet" href="/style.css">
        </head>
        <body>
            <div class="wrap" data-path=(path.clone())>
                <header class="header">
                    <h1 class="title">"Files"</h1>
                    <details class="top-menu">
                        <summary aria-label="Actions" title="Actions">
                            <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
                                <circle cx="8" cy="3" r="1.5"></circle>
                                <circle cx="8" cy="8" r="1.5"></circle>
                                <circle cx="8" cy="13" r="1.5"></circle>
                            </svg>
                        </summary>
                        <div class="menu">
                            <button type="button" data-top="upload">"Upload files…"</button>
                            <button type="button" data-top="new-folder">"New folder…"</button>
                            if index_enabled {
                                <button type="button" data-top="reindex">"Rebuild index"</button>
                            }
                        </div>
                    </details>
                </header>
                <div class="toasts" id="toasts" aria-live="polite">
                    if let Some(message) = ok {
                        <div class="toast ok" role="status">(message)</div>
                    }
                    if let Some(message) = err {
                        <div class="toast err" role="alert">(message)</div>
                    }
                </div>
                <div class="top">
                    <div class="crumbs">
                        for (index, crumb) in crumbs.iter().enumerate() {
                            if index > 0 {
                                <span>"/"</span>
                            }
                            <a href=(crumb.url.clone())>(crumb.label.clone())</a>
                        }
                    </div>
                    <form class="search" action="/" method="get">
                        <input type="hidden" name="path" value=(path.clone())>
                        <input type="search" name="q" value=(query.clone()) placeholder="Search…" aria-label="Search files">
                    </form>
                </div>
                <form id="upload-form" hidden="" action="/upload" method="post" enctype="multipart/form-data">
                    <input type="hidden" name="path" value=(path.clone())>
                    <input id="upload-input" type="file" name="files" multiple="">
                </form>
                <table>
                    <thead>
                        <tr>
                            <th>"Name"</th>
                            <th>"Size"</th>
                            <th class="hide-sm">"Modified"</th>
                        </tr>
                    </thead>
                    <tbody>
                        if empty {
                            <tr><td colspan="3" class="empty">
                                if searching {
                                    "No matches"
                                } else {
                                    "This folder is empty"
                                }
                            </td></tr>
                        }
                        for entry in entries {
                            let label = if searching { entry.rel.clone() } else { entry.name.clone() };
                            <tr
                                class="item"
                                data-rel=(entry.rel.clone())
                                data-name=(entry.name.clone())
                                data-dir=(if entry.is_dir { "true" } else { "false" })
                                data-download=(if entry.is_dir { String::new() } else { download_url(&entry.rel) })
                            >
                                <td>
                                    if entry.is_dir {
                                        <a href=(list_url(&entry.rel))>(label.clone()) "/"</a>
                                    } else {
                                        <a href=(download_url(&entry.rel))>(label.clone())</a>
                                    }
                                </td>
                                <td class="size">(entry.size.clone())</td>
                                <td class="age hide-sm">(entry.age.clone())</td>
                            </tr>
                        }
                    </tbody>
                </table>
            </div>
            <div id="selection-bar" class="selection-bar" hidden="">
                <span id="selection-count"></span>
                <button type="button" data-bulk="copy">"Copy"</button>
                <button type="button" data-bulk="move">"Move"</button>
                <button type="button" class="danger" data-bulk="delete">"Delete"</button>
                <button type="button" data-bulk="clear">"Clear"</button>
            </div>
            <div id="ctx" class="ctx" hidden="">
                <button type="button" data-act="upload">"Upload files…"</button>
                <button type="button" data-act="new-folder">"New folder…"</button>
                <button type="button" data-act="copy">"Copy…"</button>
                <button type="button" data-act="move">"Move…"</button>
                <a href="#" data-act="download">"Download"</a>
                <button type="button" data-act="delete">"Delete"</button>
            </div>
            <div id="dropzone" class="dropzone" hidden="">
                <div class="box">"Drop files to upload to this folder"</div>
            </div>
            <dialog id="new-folder-dialog">
                <form action="/mkdir" method="post">
                    <h3>"New folder"</h3>
                    <input type="hidden" name="path" value="">
                    <label for="folder-name">"Name"</label>
                    <input id="folder-name" type="text" name="name" required="" autocomplete="off">
                    <div class="dialog-actions">
                        <button type="button" data-close="">"Cancel"</button>
                        <button type="submit" class="primary">"Create"</button>
                    </div>
                </form>
            </dialog>
            <dialog id="transfer-dialog">
                <form action="/transfer" method="post">
                    <h3>"Copy"</h3>
                    <p class="item-name"></p>
                    <input type="hidden" name="op" value="copy">
                    <input type="hidden" name="src_paths" value="">
                    <input type="hidden" name="dst_dir" value="">
                    <div class="picker">
                        <div class="picker-head">
                            <span class="picker-label">"Destination"</span>
                            <span class="picker-current" id="picker-current"></span>
                            <button type="button" id="picker-up">"Up"</button>
                            <button type="button" id="picker-home">"Home"</button>
                        </div>
                        <div class="picker-search">
                            <input id="folder-search" type="search" placeholder="Search all folders…" aria-label="Search all folders" autocomplete="off">
                        </div>
                        <div class="picker-new" id="picker-new" hidden="">
                            <input id="picker-new-name" type="text" placeholder="New folder name" autocomplete="off">
                            <button type="button" id="picker-new-create" class="primary">"Create"</button>
                            <button type="button" id="picker-new-cancel">"Cancel"</button>
                        </div>
                        <div class="picker-list" id="picker-list"></div>
                        <p class="picker-empty" id="picker-empty" hidden="">"No folders"</p>
                        <p class="picker-error" id="picker-error" hidden=""></p>
                    </div>
                    <div class="dialog-actions">
                        <button type="button" id="picker-new-btn">"New folder"</button>
                        <button type="button" data-close="">"Cancel"</button>
                        <button type="submit" class="primary">"Copy here"</button>
                    </div>
                </form>
            </dialog>
            <dialog id="delete-dialog">
                <form action="/delete" method="post">
                    <h3>"Delete"</h3>
                    <p class="item-name"></p>
                    <p>"This cannot be undone."</p>
                    <input type="hidden" name="paths" value="">
                    <div class="dialog-actions">
                        <button type="button" data-close="">"Cancel"</button>
                        <button type="submit" class="danger">"Delete"</button>
                    </div>
                </form>
            </dialog>
            <script src="/app.js" defer=""></script>
        </body>
        </html>
    }
}
