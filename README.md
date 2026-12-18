<div align="center">

# File Manager

A fast, minimal, single-folder web file manager built with Rust and Topcoat.

[![Build and Publish](https://github.com/mehdisadeghidev/filemanager/actions/workflows/build.yml/badge.svg)](https://github.com/mehdisadeghidev/filemanager/actions/workflows/build.yml)
[![Rust](https://img.shields.io/badge/Rust-1.100%2B-DEA584?logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Topcoat](https://img.shields.io/badge/UI-Topcoat%200.12-6E56CF)](https://github.com/tokio-rs/topcoat)
[![Container](https://img.shields.io/badge/GHCR-filemanager-2496ED?logo=docker&logoColor=white)](https://github.com/mehdisadeghidev/filemanager/pkgs/container/filemanager)

</div>

File Manager exposes one folder through a clean browser UI: browse, search,
upload, download, copy, move, rename, create folders, and delete. No login or
external assets. The whole application is a single Rust binary serving server-rendered
HTML with a small amount of embedded vanilla JavaScript, plus an optional
SQLite search index.

<div align="center">
  <img src="docs/screenshot.png" alt="File Manager listing a folder with sortable columns, disk usage, and search" width="820">
</div>

## Features

- **Single data folder** — pass `-d` / `--data`; every path is resolved inside
  that folder and traversal attempts are rejected.
- **Search** — without `--state`, live search uses a debounced, sequential
  breadth-first walk (time and directory limits) so shallow matches surface
  first without thrashing large drives. With `--state`, searches read a
  persistent SQLite path index. Results are capped at 500 matches and queries
  shorter than two characters are ignored.
- **Uploads** — use the actions menu, right-click a folder or empty space, or
  drop files anywhere on the page to upload into the current folder.
  Multiple files are supported with live progress, pause/resume, and cancel in
  the progress toast. Files upload in resumable chunks, so pausing keeps the
  bytes already transferred.
- **Streaming downloads** — files are streamed with `Content-Length` and the
  correct MIME type.
- **File preview** — click a file to replace the table with a GitHub-style
  preview box: images, PDFs, audio, video, and UTF-8 text/code (with line
  numbers) render inline, while other binary files show a clear "not supported"
  state. Markdown files have a Preview/Raw toggle in the header to switch
  between rendered Markdown and raw text in the same preview layout. The header
  provides back, open-in-new-tab, and download actions.
- **Copy, move, and rename** — bulk copy/move for files and folders, including
  across filesystems (falls back to copy + delete), plus single-item rename.
  The destination modal has folder browsing, `Up` / `Home`, search across all
  folders, and inline folder creation.
- **Archive extraction** — right-click a ZIP, RAR, 7z, TAR, or other compressed
  file and choose **Extract…**. Pick a destination with the same folder browser
  (or create a new folder there), and enter a password if the archive needs one.
  The container image includes `7zip`, `unzip`, and `libarchive-tools`; on a
  bare host, install `7zip` for widest format coverage (ZIP and RAR fall back to
  `unzip` and `unrar`).
- **Sortable columns** — click Name, Size, or Modified to sort ascending,
  descending, or restore the default order.
- **Compress** — right-click any file, folder, or selection and choose
  **Compress** → `ZIP`, `7z`, `TAR`, or `TAR.GZ` to create an archive alongside
  the items. The selection bar has the same format dropdown. Existing names
  are never overwritten: `name (2).zip` and so on are used.
- **Multi-select** — Cmd-click on macOS, Ctrl-click elsewhere, or drag a
  selection box across rows to add multiple items; the selection bar offers
  Copy, Move, Compress, Delete, and Clear.
- **Context menu** — right-click a folder or background for Upload / New
  folder; right-click an item for Copy / Move / Rename / Extract / Compress /
  Download / Delete.
- **Folders and files** — create folders, delete items with confirmation, and
  navigate with Home-rooted breadcrumbs.
- **Polished UI** — toast notifications, light/dark color schemes, a compact
  centered layout, and no frontend build step.
- **Low overhead** — async I/O, streaming transfers, no sessions, and an
  optional persistent search index that is built once and updated in place.

## Run

Requires Rust 1.100 or newer (edition 2024).

```sh
cargo build --release
./target/release/filemanager --data /srv/files --listen 127.0.0.1:3001
```

Open <http://127.0.0.1:3001>.

Without flags, the current directory is exposed on `127.0.0.1:3001`.

| Flag | Default | Description |
| --- | --- | --- |
| `-d`, `--data FOLDER` | current directory | Folder to expose. Only one folder is allowed. Also accepts `-d=FOLDER` / `--data=FOLDER`. |
| `-l`, `--listen ADDR` | `127.0.0.1:3001` | Listen address. Also accepts `-l=ADDR` / `--listen=ADDR`. |
| `-s`, `--state FILE` | disabled | SQLite search index file. Also accepts `-s=FILE` / `--state=FILE`. When omitted, search uses only the bounded walk. |
| `-h`, `--help` | | Print usage. |

### Search index (`--state`)

When `--state FILE` is set, the first start scans the data folder once in the
background (one sequential walker, batched SQLite transactions, names/paths
only, no file-content reads or per-file stats) and reuses that database on
later restarts instead of scanning again. Uploads, folder creation, deletes,
copies, moves, and renames update the index immediately. If the data folder
stored in the database changes, the index is rebuilt for the new root. External filesystem
changes are not watched: use the **Rebuild index** action in the top menu (or
delete the state file and restart) to trigger a full background rebuild.

The state file may be placed outside the data folder. If it is inside the data
folder, the database and its `-wal`/`-shm`/`-journal` files are hidden from
listings/search and blocked from downloads, uploads, transfers, and deletes.
Search results come from the index without statting files, so their Size and
Modified columns show `—`. For the least HDD contention, place `--state` on a
separate SSD when available.

## Docker

Images are published to
[`ghcr.io/mehdisadeghidev/filemanager`](https://github.com/mehdisadeghidev/filemanager/pkgs/container/filemanager)
by the manually triggered **Build and Publish** workflow.

```sh
docker run -d --name filemanager \
  -p 3001:3001 \
  -e PUID=1000 -e PGID=1000 \
  -v /srv/files:/data \
  ghcr.io/mehdisadeghidev/filemanager
```

The container defaults to `--data /data --listen 0.0.0.0:3001`, so the SQLite
search index is disabled and search uses the bounded walk. To enable the
index, pass `--state /state.sqlite` in a custom command. `/state.sqlite` is a
symlink to `/var/lib/filemanager/state.sqlite`, which is a writable volume so
SQLite's sidecar files work and the index can persist; any other `-s` /
`--state` path works too.

`PUID` and `PGID` default to `65532:65532`:

- The entrypoint validates that both are numeric.
- It creates the data directory if needed and changes the data root to
  `PUID:PGID` (non-recursively, to avoid scanning large libraries on startup).
- It starts the server through `su-exec` as `PUID:PGID`, so files and folders
  created by the app inherit that ownership.
- Custom container commands using `-d` / `--data` or `-s` / `--state` are
  parsed and the custom data/state paths are chowned as well.
- Starting the container with an explicit Docker `user:` skips the entrypoint's
  chown step; mount permissions must already match that user.

### Docker Compose

```yaml
services:
  filemanager:
    image: ghcr.io/mehdisadeghidev/filemanager
    ports:
      - "3001:3001"
    environment:
      PUID: 1000
      PGID: 1000
    volumes:
      - ./files:/data
      - ./state:/var/lib/filemanager
    # Optional: enable the search index. Remove to use the bounded walk only.
    command: ["--data", "/data", "--listen", "0.0.0.0:3001", "--state", "/state.sqlite"]
    restart: unless-stopped
```

## Using the UI

- Click a folder to open it, or a file to preview it inline. Use the preview
  header to go back, open the raw file in a new tab, or download it.
- **Search** filters the current folder recursively as you type (debounced).
  Clearing the search returns to the normal listing. In indexed mode it reads
  the SQLite state; otherwise it returns bounded partial results.
- **Multi-select** with Cmd-click (macOS), Ctrl-click (other systems), or
  drag a selection box from anywhere across file rows, then use Copy, Move,
  Compress, or Delete from the floating selection bar.
- **Compress** from the context menu or the selection bar format dropdown to
  create a `ZIP`, `7z`, `TAR`, or `TAR.GZ` archive in the current folder (or
  alongside the right-clicked item when searching).
- **Right-click** an item to copy, move, rename, extract, compress, download,
  or delete it. Right-click a folder or empty background to upload files or
  create a folder there.
- **Drop files** anywhere on the page to upload them to the current folder.
- **Drag an item** by its name onto a folder row to move it there (multi-selection moves together).
- In the **Copy / Move** dialog, browse folders, use `Up` / `Home`, search all
  folders, or click **New folder** to create a destination folder in place.

All operations are confined to the configured data folder. The UI shows results
as toast notifications.

## HTTP endpoints

The browser UI uses these embedded endpoints:

| Method | Path | Purpose |
| --- | --- | --- |
| `GET` | `/` | HTML folder listing (`path`, optional `q`, `preview` file) |
| `GET` | `/search` | JSON search under `path` (`q`); indexed when `--state` is set |
| `GET` | `/folders` | JSON immediate subfolders (`path`) or indexed/bounded folder search (`q`) |
| `POST` | `/folders` | Create folder at `path` with `name`; returns JSON |
| `POST` | `/reindex` | Start a full search-index rebuild in the background; returns JSON (`ok: false` when disabled or already running) |
| `POST` | `/mkdir` | Create folder from the HTML form; redirects with toast |
| `POST` | `/upload` | Multipart upload into `path` (`files` fields); redirects, or returns JSON when `Accept: application/json` |
| `POST` | `/upload/chunk` | Append a resumable upload chunk (`upload_id`, `path`, `name`, `index`, `offset`, `last`, `chunk`) |
| `POST` | `/upload/cancel` | Remove temporary chunks for `upload_id` under `path` |
| `GET` | `/download` | Stream file at `path` as an attachment |
| `GET` | `/raw` | Stream file at `path` inline for preview |
| `POST` | `/transfer` | Copy or move `src_paths` into `dst_dir` (`op=copy\|move`) |
| `POST` | `/extract` | Extract the archive at `path` into `dst_dir` (`password` optional); returns JSON |
| `POST` | `/compress` | Compress `paths` into `dst_dir` using `format` (`zip\|7z\|tar\|tar.gz`); returns JSON |
| `POST` | `/rename` | Rename the item at `path` to `name`; redirects with toast |
| `POST` | `/delete` | Delete `paths` |
| `GET` | `/app.js`, `/style.css` | Embedded client assets |

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Build the container locally:

```sh
docker build -f .deploy/Dockerfile -t filemanager .
```

CI lives in `.github/workflows/build.yml` and only runs on manual
`workflow_dispatch`. It runs formatting, clippy, and tests, then builds and
pushes the image tagged `latest` and a short commit SHA.
