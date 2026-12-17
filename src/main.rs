use std::{
    io,
    path::{Component, Path as FsPath, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use futures_util::TryStreamExt;
use http_body::Frame;
use http_body_util::StreamBody;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use tokio::{
    fs::{File, read_dir},
    io::{AsyncReadExt, AsyncWriteExt},
};
use tokio_util::io::ReaderStream;
use topcoat::{
    Result,
    context::{Cx, context},
    router::{
        Body, BodyLimit, HeaderValue, Router,
        content::{Form, Json, multipart::Multipart},
        error::{SeeOther, not_found, see_other},
        header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE},
        page,
        response::Response,
        route,
    },
    view::{View, view},
};

/// Shared application state: the `-d`/`--data` folder.
struct App {
    root: PathBuf,
}

fn main() -> ExitCode {
    let config = match parse_args() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };

    let app = App { root: config.root };
    let router = Router::builder()
        .with(app)
        .page(home)
        .route(stylesheet)
        .route(javascript)
        .route(mkdir)
        .route(delete)
        .route(upload)
        .route(download)
        .route(transfer)
        .route(search)
        .route(folders)
        .route(create_folder)
        .build();

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    let result = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(&config.listen)
            .await
            .unwrap_or_else(|error| {
                eprintln!("error: cannot listen on {}: {error}", config.listen);
                std::process::exit(1);
            });
        topcoat::serve(listener, router).await
    });
    if let Err(error) = result {
        eprintln!("server error: {error}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

struct Config {
    root: PathBuf,
    listen: String,
}

fn parse_args() -> std::result::Result<Config, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut data: Option<PathBuf> = None;
    let mut listen = "127.0.0.1:3001".to_string();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "-d" | "--data" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(format!("{arg} requires a folder path"));
                };
                if data.is_some() {
                    return Err("only one -d/--data folder is allowed".to_string());
                }
                data = Some(PathBuf::from(value));
            }
            "-l" | "--listen" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(format!("{arg} requires an address like 127.0.0.1:3001"));
                };
                listen = value.clone();
            }
            "-h" | "--help" => {
                println!("filemanager [-d|--data FOLDER] [-l|--listen ADDR]");
                println!("  -d, --data FOLDER  folder to expose (default: current directory)");
                println!("  -l, --listen ADDR  listen address (default: 127.0.0.1:3001)");
                std::process::exit(0);
            }
            other => {
                if let Some(value) = other
                    .strip_prefix("--data=")
                    .or_else(|| other.strip_prefix("-d="))
                {
                    if data.is_some() {
                        return Err("only one -d/--data folder is allowed".to_string());
                    }
                    data = Some(PathBuf::from(value));
                } else if let Some(value) = other
                    .strip_prefix("--listen=")
                    .or_else(|| other.strip_prefix("-l="))
                {
                    listen = value.to_string();
                } else {
                    return Err(format!("unknown argument: {other}"));
                }
            }
        }
        index += 1;
    }

    let path = data.unwrap_or_else(|| PathBuf::from("."));
    let root = std::fs::canonicalize(&path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    Ok(Config { root, listen })
}

// -- Query/form payloads --

#[derive(Default, Deserialize)]
struct ListQuery {
    path: Option<String>,
    q: Option<String>,
    msg: Option<String>,
    err: Option<String>,
}

#[derive(Default, Deserialize)]
struct SearchQuery {
    path: Option<String>,
    q: Option<String>,
}

#[derive(Serialize)]
struct SearchResponse {
    entries: Vec<Entry>,
}

#[derive(Default, Deserialize)]
struct FolderQuery {
    path: Option<String>,
    q: Option<String>,
}

#[derive(Serialize)]
struct FolderItem {
    name: String,
    rel: String,
}

#[derive(Serialize)]
struct FolderResponse {
    entries: Vec<FolderItem>,
}

#[derive(Deserialize)]
struct NewFolderForm {
    path: String,
    name: String,
}

#[derive(Serialize)]
struct CreateFolderResponse {
    ok: bool,
    rel: String,
    message: String,
}

#[derive(Deserialize)]
struct DownloadQuery {
    path: String,
}

#[derive(Deserialize)]
struct MkdirForm {
    path: String,
    name: String,
}

#[derive(Deserialize)]
struct DeleteForm {
    paths: String,
}

#[derive(Deserialize)]
struct TransferForm {
    op: String,
    src_paths: String,
    dst_dir: Option<String>,
}

// -- URLs --

fn encoded(pairs: &[(&str, &str)]) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

fn list_url(path: &str) -> String {
    if path.is_empty() {
        "/".to_string()
    } else {
        format!("/?{}", encoded(&[("path", path)]))
    }
}

fn flash_url(path: &str, key: &str, message: &str) -> String {
    if path.is_empty() {
        format!("/?{}", encoded(&[(key, message)]))
    } else {
        format!("/?{}", encoded(&[("path", path), (key, message)]))
    }
}

fn download_url(path: &str) -> String {
    format!("/download?{}", encoded(&[("path", path)]))
}

// -- Path safety --

/// Joins a slash-separated relative path onto `base`, rejecting traversal.
fn safe_join(base: &FsPath, rel: &str) -> Option<PathBuf> {
    let mut out = base.to_path_buf();
    if rel.is_empty() {
        return Some(out);
    }
    for segment in rel.split('/') {
        if !valid_name(segment) {
            return None;
        }
        out.push(segment);
    }
    Some(out)
}

/// True for a single normal path component (no separators, `.` or `..`).
fn valid_name(name: &str) -> bool {
    let mut components = FsPath::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(component)), None) if component == name
    )
}

/// Resolves `rel` under the shared folder and verifies symlinks stay inside it.
async fn resolve_in_root(app: &App, rel: &str) -> std::result::Result<PathBuf, String> {
    let joined = safe_join(&app.root, rel).ok_or_else(|| "invalid path".to_string())?;
    let canonical = tokio::fs::canonicalize(&joined)
        .await
        .map_err(|error| io_message(&error))?;
    if !canonical.starts_with(&app.root) {
        return Err("path is outside the shared folder".to_string());
    }
    Ok(canonical)
}

// -- Formatting helpers --

fn io_message(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "not found".to_string(),
        io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        io::ErrorKind::AlreadyExists => "already exists".to_string(),
        _ => error.to_string(),
    }
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn human_age(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return "—".to_string();
    };
    let Ok(elapsed) = SystemTime::now().duration_since(time) else {
        return "now".to_string();
    };
    let seconds = elapsed.as_secs();
    if seconds < 60 {
        "just now".to_string()
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86400 {
        format!("{}h ago", seconds / 3600)
    } else {
        format!("{}d ago", seconds / 86400)
    }
}

// -- Views --

const STYLE: &str = r#"
:root { color-scheme: light dark; --bg: #f6f7f9; --panel: #fff; --text: #17191c; --muted: #6b7280; --border: #e3e5e8; --accent: #2563eb; --danger: #b91c1c; --ok: #166534; }
@media (prefers-color-scheme: dark) { :root { --bg: #111315; --panel: #191c1f; --text: #e7e9ec; --muted: #9aa1ab; --border: #2a2f35; --accent: #60a5fa; --danger: #f87171; --ok: #4ade80; } }
* { box-sizing: border-box; }
[hidden] { display: none !important; }
body { margin: 0; font: 14px/1.45 system-ui, -apple-system, "Segoe UI", sans-serif; background: var(--bg); color: var(--text); }
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
.wrap { max-width: 820px; margin: 0 auto; padding: 22px 16px 40px; }
.header { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; margin-bottom: 16px; }
.title { margin: 0; font-size: 20px; font-weight: 700; }
.top-menu { position: relative; margin-left: auto; }
.top-menu > summary { list-style: none; cursor: pointer; border: 1px solid var(--border); background: var(--panel); border-radius: 6px; padding: 6px 8px; user-select: none; display: inline-flex; align-items: center; }
.top-menu > summary::-webkit-details-marker { display: none; }
.top-menu > summary:hover { border-color: var(--accent); color: var(--accent); }
.top-menu .menu { position: absolute; right: 0; top: calc(100% + 5px); z-index: 10; min-width: 170px; padding: 4px; display: flex; flex-direction: column; background: var(--panel); border: 1px solid var(--border); border-radius: 8px; box-shadow: 0 8px 24px rgba(0,0,0,.18); }
.top-menu .menu button { text-align: left; background: none; border: 0; padding: 7px 10px; border-radius: 5px; color: var(--text); }
.top-menu .menu button:hover { background: var(--bg); color: var(--accent); }
.top { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 12px; }
.crumbs { display: flex; flex-wrap: wrap; gap: 6px; font-size: 15px; }
.crumbs span { color: var(--muted); }
.search input { width: 220px; max-width: 100%; font: inherit; padding: 6px 9px; border: 1px solid var(--border); border-radius: 6px; background: var(--panel); color: var(--text); }
.search input:focus { outline: none; border-color: var(--accent); }
button { font: inherit; cursor: pointer; border: 1px solid var(--border); background: var(--panel); color: var(--text); border-radius: 6px; padding: 6px 11px; }
button:hover { border-color: var(--accent); color: var(--accent); }
button.primary { background: var(--accent); border-color: var(--accent); color: #fff; }
button.primary:hover { opacity: .9; color: #fff; }
button.danger { color: var(--danger); border-color: var(--danger); }
button.danger:hover { background: var(--danger); color: #fff; }
table { width: 100%; border-collapse: separate; border-spacing: 0; background: var(--panel); border: 1px solid var(--border); border-radius: 8px; }
th, td { text-align: left; padding: 9px 12px; border-bottom: 1px solid var(--border); vertical-align: middle; }
th { font-size: 12px; text-transform: uppercase; letter-spacing: .04em; color: var(--muted); font-weight: 600; }
tbody tr.item:hover { background: var(--bg); }
tbody tr.item.selected { background: rgba(37,99,235,.14); box-shadow: inset 3px 0 0 var(--accent); }
tbody tr.item.selected:hover { background: rgba(37,99,235,.2); }
.selection-bar { position: fixed; bottom: 18px; left: 50%; transform: translateX(-50%); z-index: 25; display: flex; align-items: center; gap: 8px; background: var(--panel); border: 1px solid var(--border); border-radius: 999px; padding: 8px 12px; box-shadow: 0 8px 24px rgba(0,0,0,.18); }
.selection-bar span { font-size: 13px; color: var(--muted); margin-right: 4px; white-space: nowrap; }
.selection-bar button { padding: 5px 10px; }
tr:last-child td { border-bottom: 0; }
th:first-child { border-top-left-radius: 8px; }
th:last-child { border-top-right-radius: 8px; }
tr:last-child td:first-child { border-bottom-left-radius: 8px; }
tr:last-child td:last-child { border-bottom-right-radius: 8px; }
.size, .age { white-space: nowrap; color: var(--muted); }
.toasts { position: fixed; top: 16px; right: 16px; z-index: 40; display: grid; gap: 8px; max-width: min(90vw, 360px); }
.toast { padding: 10px 14px; border-radius: 8px; background: var(--panel); border: 1px solid var(--border); box-shadow: 0 8px 24px rgba(0,0,0,.18); font-size: 13px; overflow-wrap: anywhere; cursor: pointer; animation: toast-in .18s ease-out; transition: opacity .2s, transform .2s; }
.toast.ok { border-color: var(--ok); color: var(--ok); }
.toast.err { border-color: var(--danger); color: var(--danger); }
.toast.hide { opacity: 0; transform: translateY(-6px); }
@keyframes toast-in { from { opacity: 0; transform: translateY(-6px); } to { opacity: 1; transform: none; } }
.empty { padding: 26px 12px; text-align: center; color: var(--muted); }
.ctx { position: fixed; z-index: 20; min-width: 150px; padding: 4px; display: flex; flex-direction: column; background: var(--panel); border: 1px solid var(--border); border-radius: 8px; box-shadow: 0 8px 24px rgba(0,0,0,.18); }
.ctx button, .ctx a { text-align: left; background: none; border: 0; padding: 7px 10px; border-radius: 5px; color: var(--text); font: inherit; cursor: pointer; }
.ctx button:hover, .ctx a:hover { background: var(--bg); color: var(--accent); text-decoration: none; }
dialog { border: 1px solid var(--border); border-radius: 10px; background: var(--panel); color: var(--text); padding: 16px; width: min(92vw, 380px); }
dialog::backdrop { background: rgba(0,0,0,.35); }
dialog form { display: grid; gap: 9px; }
dialog h3 { margin: 0; font-size: 15px; }
dialog p { margin: 0; color: var(--muted); overflow-wrap: anywhere; }
dialog input, dialog select { width: 100%; font: inherit; padding: 7px 9px; border: 1px solid var(--border); border-radius: 6px; background: var(--bg); color: var(--text); }
.dialog-actions { display: flex; align-items: center; gap: 8px; margin-top: 4px; }
#picker-new-btn { margin-right: auto; }
.picker { display: grid; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; background: var(--bg); }
.picker-head { display: flex; align-items: center; gap: 6px; padding: 7px 9px; background: var(--panel); border-bottom: 1px solid var(--border); }
.picker-label { font-size: 11px; text-transform: uppercase; letter-spacing: .04em; color: var(--muted); }
.picker-current { flex: 1; min-width: 0; font-size: 12px; color: var(--text); overflow-wrap: anywhere; }
.picker-head button { font: inherit; font-size: 11px; padding: 2px 7px; border: 1px solid var(--border); border-radius: 5px; background: var(--bg); color: var(--text); cursor: pointer; }
.picker-head button:hover { color: var(--accent); }
.picker-search { padding: 7px 9px; border-bottom: 1px solid var(--border); }
.picker-list { display: flex; flex-direction: column; max-height: 200px; overflow-y: auto; }
.picker-list button { display: flex; align-items: center; text-align: left; border: 0; border-bottom: 1px solid var(--border); border-radius: 0; background: none; padding: 8px 10px; color: var(--text); cursor: pointer; }
.picker-list button::after { content: "\203a"; margin-left: auto; color: var(--muted); }
.picker-list button:last-child { border-bottom: 0; }
.picker-list button:hover { background: var(--panel); color: var(--accent); }
.picker-empty { margin: 0; padding: 10px; color: var(--muted); font-size: 13px; }
.picker-new { display: flex; gap: 6px; padding: 8px 9px; border-bottom: 1px solid var(--border); }
.picker-new input { flex: 1; width: auto; min-width: 0; }
.picker-new button { white-space: nowrap; }
.picker-error { margin: 0; padding: 8px 9px; color: var(--danger); font-size: 12px; }
.dropzone { position: fixed; inset: 0; z-index: 30; display: flex; align-items: center; justify-content: center; background: rgba(0,0,0,.45); pointer-events: none; }
.dropzone .box { color: #fff; font-size: 17px; font-weight: 600; padding: 22px 32px; border: 2px dashed rgba(255,255,255,.8); border-radius: 12px; background: rgba(0,0,0,.25); }
@media (max-width: 600px) { .hide-sm { display: none; } }
"#;

const APP_JS: &str = r#"
(() => {
  const ctx = document.getElementById("ctx");
  const wrap = document.querySelector(".wrap");
  const path = wrap.dataset.path;
  const newDlg = document.getElementById("new-folder-dialog");
  const transferDlg = document.getElementById("transfer-dialog");
  const deleteDlg = document.getElementById("delete-dialog");
  const uploadForm = document.getElementById("upload-form");
  const uploadInput = document.getElementById("upload-input");
  const dropzone = document.getElementById("dropzone");
  const topMenu = document.querySelector(".top-menu");
  const newBtn = ctx.querySelector('[data-act="new-folder"]');
  const uploadBtn = ctx.querySelector('[data-act="upload"]');
  const copyBtn = ctx.querySelector('[data-act="copy"]');
  const moveBtn = ctx.querySelector('[data-act="move"]');
  const downloadLink = ctx.querySelector('[data-act="download"]');
  const deleteBtn = ctx.querySelector('[data-act="delete"]');
  const selectionBar = document.getElementById("selection-bar");
  const selectionCount = document.getElementById("selection-count");
  const selected = new Set();
  let row = null;
  let pendingUploadPath = path;

  const itemRows = () => Array.from(document.querySelectorAll("tr.item"));
  const syncSelection = () => {
    itemRows().forEach((r) => r.classList.toggle("selected", selected.has(r.dataset.rel)));
    selectionCount.textContent = `${selected.size} selected`;
    selectionBar.hidden = selected.size === 0;
  };
  const clearSelection = () => { selected.clear(); syncSelection(); };
  const targetsFor = (r) => {
    if (!r) return [];
    if (selected.has(r.dataset.rel)) return itemRows().filter((x) => selected.has(x.dataset.rel));
    return [r];
  };
  const pathsOf = (targets) => targets.map((t) => t.dataset.rel);
  const labelOf = (targets) => targets.length === 1 ? targets[0].dataset.name : `${targets.length} items`;
  const folderSearch = document.getElementById("folder-search");
  const pickerCurrent = document.getElementById("picker-current");
  const pickerUp = document.getElementById("picker-up");
  const pickerHome = document.getElementById("picker-home");
  const pickerList = document.getElementById("picker-list");
  const pickerEmpty = document.getElementById("picker-empty");
  const pickerNewBtn = document.getElementById("picker-new-btn");
  const pickerNew = document.getElementById("picker-new");
  const pickerNewName = document.getElementById("picker-new-name");
  const pickerNewCreate = document.getElementById("picker-new-create");
  const pickerNewCancel = document.getElementById("picker-new-cancel");
  const pickerError = document.getElementById("picker-error");
  let browsePath = path;
  let pickerSeq = 0;
  let pickerAbort = null;

  const setBrowsePath = (next) => {
    browsePath = next;
    transferDlg.querySelector('[name="dst_dir"]').value = browsePath;
    pickerCurrent.textContent = browsePath ? `/${browsePath}` : "Home";
    pickerUp.hidden = !browsePath;
    pickerHome.hidden = !browsePath;
  };
  const renderFolders = (entries, searching) => {
    pickerList.textContent = "";
    pickerEmpty.hidden = entries.length > 0;
    pickerEmpty.textContent = searching ? "No matching folders" : "No folders here";
    for (const entry of entries) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = searching ? entry.rel : entry.name;
      button.dataset.folder = entry.rel;
      pickerList.append(button);
    }
  };
  const loadFolders = async (query) => {
    const seq = ++pickerSeq;
    if (pickerAbort) pickerAbort.abort();
    const controller = new AbortController();
    pickerAbort = controller;
    const endpoint = new URL("/folders", location.origin);
    if (query && query.trim()) endpoint.searchParams.set("q", query.trim());
    else endpoint.searchParams.set("path", browsePath);
    try {
      const response = await fetch(endpoint, { signal: controller.signal });
      if (!response.ok) throw new Error("request failed");
      const data = await response.json();
      if (seq !== pickerSeq) return;
      renderFolders(data.entries, !!(query && query.trim()));
    } catch (error) {
      if (seq === pickerSeq && error.name !== "AbortError") {
        pickerList.textContent = "";
        pickerEmpty.hidden = false;
        pickerEmpty.textContent = "Could not load folders";
      }
    }
  };
  const enterFolder = (rel) => {
    folderSearch.value = "";
    setBrowsePath(rel);
    loadFolders("");
  };
  const hideNewFolder = () => {
    pickerNew.hidden = true;
    pickerNewName.value = "";
    pickerError.hidden = true;
  };
  const createPickerFolder = async () => {
    const name = pickerNewName.value.trim();
    if (!name) {
      pickerError.textContent = "enter a folder name";
      pickerError.hidden = false;
      pickerNewName.focus();
      return;
    }
    pickerError.hidden = true;
    try {
      const response = await fetch("/folders", {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ path: browsePath, name }),
      });
      if (!response.ok) throw new Error("request failed");
      const data = await response.json();
      if (!data.ok) {
        pickerError.textContent = data.message;
        pickerError.hidden = false;
        return;
      }
      hideNewFolder();
      folderSearch.value = "";
      setBrowsePath(data.rel);
      loadFolders("");
    } catch (error) {
      pickerError.textContent = "could not create folder";
      pickerError.hidden = false;
    }
  };
  const openFolderPicker = () => {
    folderSearch.value = "";
    setBrowsePath(path);
    pickerList.textContent = "";
    pickerEmpty.hidden = true;
    hideNewFolder();
    loadFolders("");
  };
  pickerNewBtn.addEventListener("click", () => {
    pickerError.hidden = true;
    pickerNew.hidden = false;
    pickerNewName.value = "";
    pickerNewName.focus();
  });
  pickerNewCancel.addEventListener("click", hideNewFolder);
  pickerNewCreate.addEventListener("click", createPickerFolder);
  pickerNewName.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      createPickerFolder();
    } else if (e.key === "Escape") {
      e.preventDefault();
      hideNewFolder();
    }
  });
  pickerNewName.addEventListener("input", () => { pickerError.hidden = true; });
  pickerUp.addEventListener("click", () => {
    enterFolder(browsePath.split("/").slice(0, -1).join("/"));
  });
  pickerHome.addEventListener("click", () => enterFolder(""));
  pickerList.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-folder]");
    if (!btn) return;
    enterFolder(btn.dataset.folder);
  });
  folderSearch.addEventListener("input", () => loadFolders(folderSearch.value));

  const openTransfer = (act, targets) => {
    if (!targets.length) return;
    const form = transferDlg.querySelector("form");
    form.querySelector('[name="op"]').value = act;
    form.querySelector('[name="src_paths"]').value = JSON.stringify(pathsOf(targets));
    const label = act === "copy" ? "Copy" : "Move";
    transferDlg.querySelector("h3").textContent = label;
    transferDlg.querySelector(".item-name").textContent = labelOf(targets);
    transferDlg.querySelector('button[type="submit"]').textContent = `${label} here`;
    openFolderPicker();
    transferDlg.showModal();
  };
  const openDelete = (targets) => {
    if (!targets.length) return;
    const form = deleteDlg.querySelector("form");
    form.querySelector('[name="paths"]').value = JSON.stringify(pathsOf(targets));
    deleteDlg.querySelector(".item-name").textContent = labelOf(targets);
    deleteDlg.showModal();
  };

  const hide = () => { ctx.hidden = true; };
  const place = (x, y) => {
    ctx.hidden = false;
    ctx.style.left = "0px";
    ctx.style.top = "0px";
    const r = ctx.getBoundingClientRect();
    ctx.style.left = Math.max(6, Math.min(x, innerWidth - r.width - 8)) + "px";
    ctx.style.top = Math.max(6, Math.min(y, innerHeight - r.height - 8)) + "px";
  };

  const targetPath = () => (row && row.dataset.dir === "true" ? row.dataset.rel : path);

  const startUpload = (destPath) => {
    pendingUploadPath = destPath;
    uploadInput.value = "";
    uploadInput.click();
  };

  uploadInput.addEventListener("change", () => {
    if (!uploadInput.files.length) return;
    uploadForm.querySelector('[name="path"]').value = pendingUploadPath;
    uploadForm.submit();
  });

  const openNewFolder = (destPath) => {
    const name = newDlg.querySelector('[name="name"]');
    name.value = "";
    newDlg.querySelector('[name="path"]').value = destPath;
    newDlg.showModal();
    name.focus();
  };

  const searchInput = document.querySelector('form.search input[name="q"]');
  const tbody = document.querySelector("tbody");
  const listUrl = (rel) => rel ? `/?${new URLSearchParams({ path: rel })}` : "/";
  const downloadUrl = (rel) => `/download?${new URLSearchParams({ path: rel })}`;
  const renderResults = (data) => {
    tbody.textContent = "";
    if (!data.entries.length) {
      const tr = document.createElement("tr");
      const td = document.createElement("td");
      td.colSpan = 3;
      td.className = "empty";
      td.textContent = searchInput.value.trim() ? "No matches" : "This folder is empty";
      tr.append(td);
      tbody.append(tr);
    } else {
      for (const entry of data.entries) {
        const tr = document.createElement("tr");
        tr.className = "item";
        tr.dataset.rel = entry.rel;
        tr.dataset.name = entry.name;
        tr.dataset.dir = entry.is_dir ? "true" : "false";
        tr.dataset.download = entry.is_dir ? "" : downloadUrl(entry.rel);
        const nameTd = document.createElement("td");
        const link = document.createElement("a");
        link.href = entry.is_dir ? listUrl(entry.rel) : downloadUrl(entry.rel);
        const label = searchInput.value.trim() ? entry.rel : entry.name;
        link.textContent = label + (entry.is_dir ? "/" : "");
        nameTd.append(link);
        const sizeTd = document.createElement("td");
        sizeTd.className = "size";
        sizeTd.textContent = entry.size;
        const ageTd = document.createElement("td");
        ageTd.className = "age hide-sm";
        ageTd.textContent = entry.age;
        tr.append(nameTd, sizeTd, ageTd);
        tbody.append(tr);
      }
    }
    selected.clear();
    row = null;
    syncSelection();
    hide();
  };
  let searchSeq = 0;
  let searchAbort = null;
  const liveSearch = async () => {
    const q = searchInput.value;
    const seq = ++searchSeq;
    const pageUrl = new URL(location.href);
    if (path) pageUrl.searchParams.set("path", path);
    else pageUrl.searchParams.delete("path");
    if (q.trim()) pageUrl.searchParams.set("q", q);
    else pageUrl.searchParams.delete("q");
    history.replaceState(null, "", pageUrl);
    if (searchAbort) searchAbort.abort();
    const controller = new AbortController();
    searchAbort = controller;
    const endpoint = new URL("/search", location.origin);
    if (path) endpoint.searchParams.set("path", path);
    endpoint.searchParams.set("q", q);
    try {
      const response = await fetch(endpoint, { signal: controller.signal });
      if (!response.ok) return;
      const data = await response.json();
      if (seq !== searchSeq) return;
      renderResults(data);
    } catch (error) {
      if (error.name !== "AbortError") console.error(error);
    }
  };
  searchInput.addEventListener("input", liveSearch);
  document.querySelector("form.search").addEventListener("submit", (event) => {
    event.preventDefault();
    liveSearch();
  });

  document.addEventListener("contextmenu", (e) => {
    if (e.target.closest("input, select, textarea, dialog")) return;
    e.preventDefault();
    row = e.target.closest("tr.item");
    if (!row || !selected.has(row.dataset.rel)) {
      selected.clear();
      syncSelection();
    }
    const targets = targetsFor(row);
    const single = targets.length === 1 ? targets[0] : null;
    const isDir = !!single && single.dataset.dir === "true";
    const folderTarget = !row || isDir;
    uploadBtn.hidden = !folderTarget;
    newBtn.hidden = !folderTarget;
    copyBtn.hidden = targets.length === 0;
    moveBtn.hidden = targets.length === 0;
    downloadLink.hidden = !single || isDir;
    deleteBtn.hidden = targets.length === 0;
    place(e.clientX, e.clientY);
  });
  document.addEventListener("click", (e) => {
    const tr = e.target.closest("tr.item");
    if (tr && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      const rel = tr.dataset.rel;
      if (selected.has(rel)) selected.delete(rel);
      else selected.add(rel);
      syncSelection();
      hide();
      return;
    }
    if (!ctx.contains(e.target)) hide();
    if (topMenu.open && !topMenu.contains(e.target)) topMenu.open = false;
    if (selected.size && !e.target.closest(".selection-bar, .ctx, dialog, .top-menu")) clearSelection();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      hide();
      topMenu.open = false;
    }
  });
  window.addEventListener("resize", hide);

  ctx.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-act]");
    if (!btn) return;
    e.preventDefault();
    hide();
    const act = btn.dataset.act;
    if (act === "upload") {
      startUpload(targetPath());
    } else if (act === "new-folder") {
      openNewFolder(targetPath());
    } else if (act === "copy" || act === "move") {
      openTransfer(act, targetsFor(row));
    } else if (act === "download" && row) {
      window.location.href = row.dataset.download;
    } else if (act === "delete") {
      openDelete(targetsFor(row));
    }
  });

  selectionBar.addEventListener("click", (e) => {
    const btn = e.target.closest("[data-bulk]");
    if (!btn) return;
    const act = btn.dataset.bulk;
    if (act === "clear") { clearSelection(); return; }
    const targets = itemRows().filter((r) => selected.has(r.dataset.rel));
    if (act === "copy" || act === "move") openTransfer(act, targets);
    else if (act === "delete") openDelete(targets);
  });

  topMenu.querySelectorAll("[data-top]").forEach((btn) => {
    btn.addEventListener("click", () => {
      topMenu.open = false;
      const act = btn.dataset.top;
      if (act === "upload") startUpload(path);
      else if (act === "new-folder") openNewFolder(path);
    });
  });

  document.querySelectorAll("[data-close]").forEach((btn) => {
    btn.addEventListener("click", () => btn.closest("dialog").close());
  });

  document.querySelectorAll(".toast").forEach((toast) => {
    const dismiss = () => {
      toast.classList.add("hide");
      setTimeout(() => toast.remove(), 220);
    };
    toast.addEventListener("click", dismiss);
    setTimeout(dismiss, 4000);
  });

  const hasFiles = (e) => e.dataTransfer && Array.from(e.dataTransfer.types).includes("Files");
  let dragDepth = 0;
  window.addEventListener("dragenter", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth++;
    dropzone.hidden = false;
  });
  window.addEventListener("dragover", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  });
  window.addEventListener("dragleave", () => {
    if (dragDepth === 0) return;
    dragDepth--;
    if (dragDepth === 0) dropzone.hidden = true;
  });
  window.addEventListener("drop", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragDepth = 0;
    dropzone.hidden = true;
    const files = e.dataTransfer.files;
    if (!files || !files.length) return;
    uploadForm.querySelector('[name="path"]').value = path;
    uploadInput.files = files;
    uploadForm.submit();
  });
})();
"#;

#[route(GET "/style.css")]
async fn stylesheet(
    cx: &Cx,
) -> Result<(
    [(topcoat::router::HeaderName, HeaderValue); 1],
    &'static str,
)> {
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
async fn javascript(
    cx: &Cx,
) -> Result<(
    [(topcoat::router::HeaderName, HeaderValue); 1],
    &'static str,
)> {
    let _ = cx;
    Ok((
        [(
            CONTENT_TYPE,
            HeaderValue::from_static("text/javascript; charset=utf-8"),
        )],
        APP_JS,
    ))
}

#[derive(Serialize)]
struct Entry {
    name: String,
    is_dir: bool,
    rel: String,
    size: String,
    age: String,
}

const SEARCH_LIMIT: usize = 500;

async fn list_entries(
    dir: &FsPath,
    rel_path: &str,
) -> std::result::Result<(Vec<Entry>, bool), io::Error> {
    let mut entries = Vec::new();
    let mut reader = read_dir(dir).await?;
    while let Some(entry) = reader.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".fm-upload-") {
            continue;
        }
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        let rel = if rel_path.is_empty() {
            name.clone()
        } else {
            format!("{rel_path}/{name}")
        };
        entries.push(Entry {
            is_dir: metadata.is_dir(),
            size: if metadata.is_dir() {
                "—".to_string()
            } else {
                human_size(metadata.len())
            },
            age: human_age(metadata.modified().ok()),
            name,
            rel,
        });
    }
    Ok((entries, false))
}

async fn search_entries(
    base: &FsPath,
    prefix: &str,
    needle: &str,
) -> std::result::Result<(Vec<Entry>, bool), io::Error> {
    let needle_lower = needle.to_lowercase();
    let mut entries = Vec::new();
    let mut stack = vec![(base.to_path_buf(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let Ok(mut reader) = read_dir(&dir).await else {
            continue;
        };
        loop {
            let entry = match reader.next_entry().await {
                Ok(Some(entry)) => entry,
                _ => break,
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".fm-upload-") {
                continue;
            }
            let Ok(file_type) = entry.file_type().await else {
                continue;
            };
            let matched = contains_ignore_case(&name, needle, &needle_lower);
            let child_rel = if file_type.is_dir() || matched {
                Some(join_rel(&rel_dir, &name))
            } else {
                None
            };
            if file_type.is_dir() {
                stack.push((entry.path(), child_rel.clone().unwrap_or_default()));
            }
            if !matched {
                continue;
            }
            let Ok(metadata) = entry.metadata().await else {
                continue;
            };
            let is_dir = metadata.is_dir();
            entries.push(Entry {
                name: name.into_owned(),
                is_dir,
                rel: join_rel(prefix, child_rel.as_deref().unwrap_or_default()),
                size: if is_dir {
                    "—".to_string()
                } else {
                    human_size(metadata.len())
                },
                age: human_age(metadata.modified().ok()),
            });
            if entries.len() >= SEARCH_LIMIT {
                return Ok((entries, true));
            }
        }
    }
    Ok((entries, false))
}

fn join_rel(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

async fn query_entries(
    dir: &FsPath,
    prefix: &str,
    q: &str,
) -> std::result::Result<(Vec<Entry>, bool), io::Error> {
    if q.is_empty() {
        list_entries(dir, prefix).await
    } else {
        search_entries(dir, prefix, q).await
    }
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by_cached_key(|a| (!a.is_dir, a.name.to_lowercase(), a.name.clone()));
}

fn contains_ignore_case(haystack: &str, needle: &str, needle_lower: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.is_ascii() {
        haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
    } else {
        haystack.to_lowercase().contains(needle_lower)
    }
}

struct Crumb {
    label: String,
    url: String,
}

#[page("/")]
async fn home(cx: &Cx, query: Option<Form<ListQuery>>) -> Result<impl View> {
    let app = context::<App>(cx);
    let query = query.map(|Form(query)| query).unwrap_or_default();
    let rel_path = query.path.unwrap_or_default();

    let dir = resolve_in_root(app, &rel_path)
        .await
        .map_err(|_| not_found())?;
    let metadata = tokio::fs::metadata(&dir).await.map_err(|_| not_found())?;
    if !metadata.is_dir() {
        return Err(not_found().into());
    }

    let q = query.q.unwrap_or_default().trim().to_string();
    let searching = !q.is_empty();
    let (mut entries, _) = query_entries(&dir, &rel_path, &q).await?;
    sort_entries(&mut entries);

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

    let empty = entries.is_empty();
    let ok = query.msg;
    let err = query.err;

    Ok(view! {
        <!DOCTYPE html>
        <html lang="en">
        <head>
            <meta charset="utf-8">
            <meta name="viewport" content="width=device-width, initial-scale=1">
            <title>"Files"</title>
            <link rel="stylesheet" href="/style.css">
        </head>
        <body>
            <div class="wrap" data-path=(rel_path.clone())>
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
                        </div>
                    </details>
                </header>
                if ok.is_some() || err.is_some() {
                    <div class="toasts">
                        if let Some(message) = ok {
                            <div class="toast ok" role="status">(message)</div>
                        }
                        if let Some(message) = err {
                            <div class="toast err" role="alert">(message)</div>
                        }
                    </div>
                }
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
                        <input type="hidden" name="path" value=(rel_path.clone())>
                        <input type="search" name="q" value=(q.clone()) placeholder="Search…" aria-label="Search files">
                    </form>
                </div>
                <form id="upload-form" hidden="" action="/upload" method="post" enctype="multipart/form-data">
                    <input type="hidden" name="path" value=(rel_path.clone())>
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
    })
}

// -- Live search --

#[route(GET "/search")]
async fn search(cx: &Cx, query: Option<Form<SearchQuery>>) -> Result<Json<SearchResponse>> {
    let app = context::<App>(cx);
    let query = query.map(|Form(query)| query).unwrap_or_default();
    let rel_path = query.path.unwrap_or_default();
    let dir = resolve_in_root(app, &rel_path)
        .await
        .map_err(|_| not_found())?;
    let metadata = tokio::fs::metadata(&dir).await.map_err(|_| not_found())?;
    if !metadata.is_dir() {
        return Err(not_found().into());
    }
    let q = query.q.unwrap_or_default().trim().to_string();
    let (mut entries, _) = query_entries(&dir, &rel_path, &q).await?;
    sort_entries(&mut entries);
    Ok(Json(SearchResponse { entries }))
}

// -- Folder picker --

#[route(GET "/folders")]
async fn folders(cx: &Cx, query: Option<Form<FolderQuery>>) -> Result<Json<FolderResponse>> {
    let app = context::<App>(cx);
    let query = query.map(|Form(query)| query).unwrap_or_default();
    let q = query.q.unwrap_or_default().trim().to_string();
    let entries = if q.is_empty() {
        let rel = query.path.unwrap_or_default();
        let dir = resolve_in_root(app, &rel).await.map_err(|_| not_found())?;
        let metadata = tokio::fs::metadata(&dir).await.map_err(|_| not_found())?;
        if !metadata.is_dir() {
            return Err(not_found().into());
        }
        list_folders(&dir, &rel).await?
    } else {
        search_folders(app, &q).await?
    };
    Ok(Json(FolderResponse { entries }))
}

#[route(POST "/folders")]
async fn create_folder(
    cx: &Cx,
    Form(form): Form<NewFolderForm>,
) -> Result<Json<CreateFolderResponse>> {
    let app = context::<App>(cx);
    let name = form.name.trim().to_string();
    let outcome = async {
        if !valid_name(&name) {
            return Err("invalid folder name".to_string());
        }
        let parent = resolve_in_root(app, &form.path).await?;
        let metadata = tokio::fs::metadata(&parent)
            .await
            .map_err(|error| io_message(&error))?;
        if !metadata.is_dir() {
            return Err("destination is not a folder".to_string());
        }
        let target = parent.join(&name);
        if tokio::fs::try_exists(&target).await.unwrap_or(true) {
            return Err(format!("already exists: {name}"));
        }
        tokio::fs::create_dir(&target)
            .await
            .map_err(|error| io_message(&error))?;
        Ok(join_rel(&form.path, &name))
    }
    .await;
    match outcome {
        Ok(rel) => Ok(Json(CreateFolderResponse {
            ok: true,
            rel,
            message: String::new(),
        })),
        Err(message) => Ok(Json(CreateFolderResponse {
            ok: false,
            rel: String::new(),
            message,
        })),
    }
}

async fn list_folders(
    dir: &FsPath,
    prefix: &str,
) -> std::result::Result<Vec<FolderItem>, io::Error> {
    let mut entries = Vec::new();
    let mut reader = read_dir(dir).await?;
    while let Some(entry) = reader.next_entry().await? {
        let Ok(file_type) = entry.file_type().await else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".fm-upload-") {
            continue;
        }
        let rel = join_rel(prefix, &name);
        entries.push(FolderItem { name, rel });
    }
    entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.name.clone()));
    Ok(entries)
}

async fn search_folders(
    app: &App,
    needle: &str,
) -> std::result::Result<Vec<FolderItem>, io::Error> {
    let needle_lower = needle.to_lowercase();
    let mut entries = Vec::new();
    let mut stack = vec![(app.root.clone(), String::new())];
    while let Some((dir, rel_dir)) = stack.pop() {
        let Ok(mut reader) = read_dir(&dir).await else {
            continue;
        };
        loop {
            let entry = match reader.next_entry().await {
                Ok(Some(entry)) => entry,
                _ => break,
            };
            let Ok(file_type) = entry.file_type().await else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".fm-upload-") {
                continue;
            }
            let rel = join_rel(&rel_dir, &name);
            if contains_ignore_case(&name, needle, &needle_lower) {
                entries.push(FolderItem {
                    name: name.into_owned(),
                    rel: rel.clone(),
                });
                if entries.len() >= SEARCH_LIMIT {
                    entries
                        .sort_by_cached_key(|entry| (entry.rel.to_lowercase(), entry.rel.clone()));
                    return Ok(entries);
                }
            }
            stack.push((entry.path(), rel));
        }
    }
    entries.sort_by_cached_key(|entry| (entry.rel.to_lowercase(), entry.rel.clone()));
    Ok(entries)
}

// -- New folder --

#[route(POST "/mkdir")]
async fn mkdir(cx: &Cx, Form(form): Form<MkdirForm>) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let name = form.name.trim();
    let outcome = async {
        if !valid_name(name) {
            return Err("invalid folder name".to_string());
        }
        let parent = resolve_in_root(app, &form.path).await?;
        let metadata = tokio::fs::metadata(&parent)
            .await
            .map_err(|error| io_message(&error))?;
        if !metadata.is_dir() {
            return Err("destination is not a folder".to_string());
        }
        let target = parent.join(name);
        if tokio::fs::try_exists(&target).await.unwrap_or(true) {
            return Err(format!("already exists: {name}"));
        }
        tokio::fs::create_dir(&target)
            .await
            .map_err(|error| io_message(&error))?;
        Ok(())
    }
    .await;
    match outcome {
        Ok(()) => Ok(see_other(flash_url(
            &form.path,
            "msg",
            &format!("Created folder {name}"),
        ))),
        Err(message) => Ok(see_other(flash_url(&form.path, "err", &message))),
    }
}

// -- Delete --

#[route(POST "/delete")]
async fn delete(cx: &Cx, Form(form): Form<DeleteForm>) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let paths = match parse_paths(&form.paths) {
        Ok(paths) => paths,
        Err(message) => return Ok(see_other(flash_url("", "err", &message))),
    };
    let parent = parent_of(&paths[0]).to_string();
    let mut deleted = 0usize;
    let mut errors = Vec::new();
    for rel in &paths {
        match delete_one(app, rel).await {
            Ok(()) => deleted += 1,
            Err(message) => errors.push(format!("{}: {message}", file_label(rel))),
        }
    }
    if errors.is_empty() {
        let text = if paths.len() == 1 {
            format!("Deleted {}", file_label(&paths[0]))
        } else {
            format!("Deleted {deleted} items")
        };
        Ok(see_other(flash_url(&parent, "msg", &text)))
    } else {
        let text = if deleted > 0 {
            format!("Deleted {deleted}, failed {}: {}", errors.len(), errors[0])
        } else {
            errors[0].clone()
        };
        Ok(see_other(flash_url(&parent, "err", &text)))
    }
}

fn parse_paths(json: &str) -> std::result::Result<Vec<String>, String> {
    let paths: Vec<String> =
        serde_json::from_str(json).map_err(|_| "invalid item selection".to_string())?;
    if paths.is_empty() {
        return Err("no items selected".to_string());
    }
    Ok(paths)
}

async fn delete_one(app: &App, rel: &str) -> std::result::Result<(), String> {
    if rel.is_empty() {
        return Err("cannot delete the shared folder".to_string());
    }
    let target = resolve_in_root(app, rel).await?;
    let metadata = tokio::fs::metadata(&target)
        .await
        .map_err(|error| io_message(&error))?;
    if metadata.is_dir() {
        tokio::fs::remove_dir_all(&target)
            .await
            .map_err(|error| io_message(&error))?;
    } else {
        tokio::fs::remove_file(&target)
            .await
            .map_err(|error| io_message(&error))?;
    }
    Ok(())
}

// -- Upload --

static NEXT_UPLOAD: AtomicU64 = AtomicU64::new(0);
const DISPOSITION_ENCODE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
    .remove(b'.')
    .remove(b'-')
    .remove(b'_')
    .remove(b'~');

#[route(POST "/upload", with(BodyLimit::disable()))]
async fn upload(cx: &Cx, mut multipart: Multipart) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let mut path = String::new();

    let outcome = upload_fields(app, &mut multipart, &mut path).await;
    match outcome {
        Ok((count, bytes)) => Ok(see_other(flash_url(
            &path,
            "msg",
            &format!("Uploaded {count} file(s) ({})", human_size(bytes)),
        ))),
        Err(message) => Ok(see_other(flash_url(&path, "err", &message))),
    }
}

async fn upload_fields(
    app: &App,
    multipart: &mut Multipart,
    path: &mut String,
) -> std::result::Result<(usize, u64), String> {
    let mut destination: Option<PathBuf> = None;
    let mut count = 0usize;
    let mut total = 0u64;

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|error| error.to_string())?
    {
        match field.name() {
            Some("path") => {
                *path = field.text().await.map_err(|error| error.to_string())?;
            }
            Some("files") => {
                let Some(raw_name) = field.file_name().map(str::to_owned) else {
                    continue;
                };
                if raw_name.is_empty() {
                    continue;
                }
                if destination.is_none() {
                    let dir = resolve_in_root(app, path).await?;
                    if !tokio::fs::metadata(&dir)
                        .await
                        .map_err(|error| io_message(&error))?
                        .is_dir()
                    {
                        return Err("destination is not a folder".to_string());
                    }
                    destination = Some(dir);
                }
                let Some(name) = clean_file_name(&raw_name) else {
                    return Err(format!("invalid file name: {raw_name}"));
                };
                let dir = destination.as_ref().expect("destination resolved");
                let temp = dir.join(format!(
                    ".fm-upload-{}-{}",
                    std::process::id(),
                    NEXT_UPLOAD.fetch_add(1, Ordering::Relaxed)
                ));

                let written: std::result::Result<u64, String> = async {
                    let handle = File::create(&temp)
                        .await
                        .map_err(|error| io_message(&error))?;
                    let mut file = tokio::io::BufWriter::with_capacity(64 * 1024, handle);
                    let mut bytes = 0u64;
                    while let Some(chunk) =
                        field.chunk().await.map_err(|error| error.to_string())?
                    {
                        file.write_all(&chunk)
                            .await
                            .map_err(|error| io_message(&error))?;
                        bytes += chunk.len() as u64;
                    }
                    file.flush().await.map_err(|error| io_message(&error))?;
                    drop(file);
                    tokio::fs::rename(&temp, dir.join(&name))
                        .await
                        .map_err(|error| io_message(&error))?;
                    Ok(bytes)
                }
                .await;

                match written {
                    Ok(bytes) => {
                        count += 1;
                        total += bytes;
                    }
                    Err(error) => {
                        let _ = tokio::fs::remove_file(&temp).await;
                        return Err(error);
                    }
                }
            }
            _ => {
                while field
                    .chunk()
                    .await
                    .map_err(|error| error.to_string())?
                    .is_some()
                {}
            }
        }
    }

    if count == 0 {
        return Err("no files selected".to_string());
    }
    Ok((count, total))
}

fn clean_file_name(name: &str) -> Option<String> {
    valid_name(name).then(|| name.to_string())
}

// -- Download --

#[route(GET "/download")]
async fn download(cx: &Cx, Form(query): Form<DownloadQuery>) -> Result<Response> {
    let app = context::<App>(cx);
    let file_path = resolve_in_root(app, &query.path)
        .await
        .map_err(|_| not_found())?;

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
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        header_name_fallback(&name),
        utf8_percent_encode(&name, DISPOSITION_ENCODE)
    );

    let stream = ReaderStream::with_capacity(file.take(length), 64 * 1024)
        .map_ok(Frame::<topcoat::router::request::Bytes>::data);
    let mut response = Response::new(Body::new(StreamBody::new(stream)));
    let headers = response.headers_mut();
    let content_type = mime_guess::from_path(&file_path)
        .first_raw()
        .and_then(|mime| HeaderValue::from_str(mime).ok())
        .unwrap_or_else(|| HeaderValue::from_static("application/octet-stream"));
    headers.insert(CONTENT_TYPE, content_type);
    headers.insert(CONTENT_LENGTH, HeaderValue::from(length));
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(CONTENT_DISPOSITION, value);
    }
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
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

// -- Copy / move --

#[route(POST "/transfer")]
async fn transfer(cx: &Cx, Form(form): Form<TransferForm>) -> Result<SeeOther> {
    let app = context::<App>(cx);
    let dst_dir = form.dst_dir.clone().unwrap_or_default();
    let paths = match parse_paths(&form.src_paths) {
        Ok(paths) => paths,
        Err(message) => return Ok(see_other(flash_url("", "err", &message))),
    };
    let moving = match form.op.as_str() {
        "copy" => false,
        "move" => true,
        other => {
            return Ok(see_other(flash_url(
                "",
                "err",
                &format!("unknown action: {other}"),
            )));
        }
    };
    let parent = parent_of(&paths[0]).to_string();
    let mut done = 0usize;
    let mut errors = Vec::new();
    for rel in &paths {
        match perform_transfer(app, moving, rel, &dst_dir).await {
            Ok(()) => done += 1,
            Err(message) => errors.push(format!("{}: {message}", file_label(rel))),
        }
    }
    let action = if moving { "Moved" } else { "Copied" };
    if errors.is_empty() {
        let text = if paths.len() == 1 {
            format!("{action} {}", file_label(&paths[0]))
        } else {
            format!("{action} {done} items")
        };
        Ok(see_other(flash_url(&parent, "msg", &text)))
    } else {
        let text = if done > 0 {
            format!("{action} {done}, failed {}: {}", errors.len(), errors[0])
        } else {
            errors[0].clone()
        };
        Ok(see_other(flash_url(&parent, "err", &text)))
    }
}

fn parent_of(rel: &str) -> &str {
    match rel.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

fn file_label(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

async fn perform_transfer(
    app: &App,
    moving: bool,
    src_path: &str,
    dst_dir: &str,
) -> std::result::Result<(), String> {
    if src_path.is_empty() {
        return Err("cannot transfer the shared folder".to_string());
    }
    let source = resolve_in_root(app, src_path).await?;
    let source_meta = tokio::fs::metadata(&source)
        .await
        .map_err(|error| io_message(&error))?;
    let Some(name) = source.file_name().map(|name| name.to_owned()) else {
        return Err("source has no name".to_string());
    };

    let destination_dir = resolve_in_root(app, dst_dir).await?;
    let destination_meta = tokio::fs::metadata(&destination_dir)
        .await
        .map_err(|error| io_message(&error))?;
    if !destination_meta.is_dir() {
        return Err("destination is not a folder".to_string());
    }
    let destination = destination_dir.join(&name);
    if destination == source || (source_meta.is_dir() && destination.starts_with(&source)) {
        return Err("cannot place a folder inside itself".to_string());
    }
    if tokio::fs::try_exists(&destination).await.unwrap_or(true) {
        return Err(format!(
            "destination already exists: {}",
            file_label(&destination.to_string_lossy())
        ));
    }

    if moving {
        match tokio::fs::rename(&source, &destination).await {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(18) => {
                // EXDEV: different filesystem/mount, fall back to copy + remove.
                if let Err(error) = copy_any(&source, &destination, source_meta.is_dir()).await {
                    cleanup(&destination, source_meta.is_dir()).await;
                    return Err(io_message(&error));
                }
                if source_meta.is_dir() {
                    tokio::fs::remove_dir_all(&source)
                        .await
                        .map_err(|error| io_message(&error))?;
                } else {
                    tokio::fs::remove_file(&source)
                        .await
                        .map_err(|error| io_message(&error))?;
                }
            }
            Err(error) => return Err(io_message(&error)),
        }
        Ok(())
    } else {
        if let Err(error) = copy_any(&source, &destination, source_meta.is_dir()).await {
            cleanup(&destination, source_meta.is_dir()).await;
            return Err(io_message(&error));
        }
        Ok(())
    }
}

async fn copy_any(source: &FsPath, destination: &FsPath, is_dir: bool) -> io::Result<()> {
    if !is_dir {
        tokio::fs::copy(source, destination).await?;
        return Ok(());
    }
    let mut stack = vec![(source.to_path_buf(), destination.to_path_buf())];
    while let Some((src, dst)) = stack.pop() {
        let metadata = tokio::fs::symlink_metadata(&src).await?;
        if metadata.is_dir() {
            tokio::fs::create_dir_all(&dst).await?;
            let mut reader = read_dir(&src).await?;
            while let Some(entry) = reader.next_entry().await? {
                let file_type = entry.file_type().await?;
                if file_type.is_dir() || file_type.is_file() {
                    stack.push((entry.path(), dst.join(entry.file_name())));
                }
            }
        } else if metadata.is_file() {
            tokio::fs::copy(&src, &dst).await?;
        }
    }
    Ok(())
}

async fn cleanup(path: &FsPath, is_dir: bool) {
    if is_dir {
        let _ = tokio::fs::remove_dir_all(path).await;
    } else {
        let _ = tokio::fs::remove_file(path).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_rejects_traversal_and_absolute_paths() {
        let base = FsPath::new("/data");
        assert_eq!(safe_join(base, ""), Some(PathBuf::from("/data")));
        assert_eq!(
            safe_join(base, "a/b.txt"),
            Some(PathBuf::from("/data/a/b.txt"))
        );
        assert_eq!(safe_join(base, ".."), None);
        assert_eq!(safe_join(base, "a/../../etc"), None);
        assert_eq!(safe_join(base, "/etc"), None);
        assert_eq!(safe_join(base, "a//b"), None);
        assert_eq!(safe_join(base, "./a"), None);
    }

    #[test]
    fn valid_name_accepts_plain_names_only() {
        assert!(valid_name("report.pdf"));
        assert!(valid_name("caf\u{e9}.txt"));
        assert!(!valid_name(""));
        assert!(!valid_name("."));
        assert!(!valid_name(".."));
        assert!(!valid_name("a/b"));
    }

    #[test]
    fn human_size_formats_units() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[test]
    fn download_header_name_is_ascii_safe() {
        assert_eq!(header_name_fallback("a\"b.txt"), "a_b.txt");
        assert_eq!(header_name_fallback("caf\u{e9}.txt"), "caf_.txt");
        assert_eq!(header_name_fallback(""), "download");
    }

    #[test]
    fn case_insensitive_match_handles_ascii_and_unicode() {
        assert!(contains_ignore_case("Report.TXT", "txt", "txt"));
        assert!(contains_ignore_case("caf\u{e9}", "CAF\u{c9}", "caf\u{e9}"));
        assert!(!contains_ignore_case("report.txt", "pdf", "pdf"));
    }

    #[tokio::test]
    async fn search_finds_nested_matches_with_root_relative_paths() {
        let base = std::env::temp_dir().join(format!(
            "filemanager-search-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        tokio::fs::create_dir_all(base.join("Sub/Deep"))
            .await
            .unwrap();
        tokio::fs::write(base.join("Alpha.TXT"), b"a")
            .await
            .unwrap();
        tokio::fs::write(base.join("Sub/Deep/target.txt"), b"b")
            .await
            .unwrap();

        let (entries, truncated) = search_entries(&base, "", "txt").await.unwrap();
        let mut rels: Vec<&str> = entries.iter().map(|entry| entry.rel.as_str()).collect();
        rels.sort();
        assert_eq!(rels, vec!["Alpha.TXT", "Sub/Deep/target.txt"]);
        assert!(!truncated);

        let (entries, _) = search_entries(&base.join("Sub"), "Sub", "txt")
            .await
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel, "Sub/Deep/target.txt");

        tokio::fs::remove_dir_all(&base).await.unwrap();
    }
}
