use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params, params_from_iter};
use tokio::sync::Semaphore;

use crate::{
    entries::{Entry, SEARCH_LIMIT},
    folders::FolderItem,
    paths::{file_label, is_temp_name, join_rel},
};

const SCHEMA_VERSION: i64 = 1;
const BATCH_SIZE: usize = 4_096;

const DROP_INDEX_SQL: &str = r#"
DROP TRIGGER IF EXISTS entries_ai;
DROP TRIGGER IF EXISTS entries_ad;
DROP TRIGGER IF EXISTS entries_au;
DROP TABLE IF EXISTS entries_fts;
DROP TABLE IF EXISTS entries;
DROP TABLE IF EXISTS scan_pending;
"#;

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS entries (
    id INTEGER PRIMARY KEY,
    rel TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    name_lower TEXT NOT NULL,
    is_dir INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS entries_name_lower ON entries(name_lower);
CREATE VIRTUAL TABLE IF NOT EXISTS entries_fts USING fts5(
    name_lower,
    content='entries',
    content_rowid='id',
    tokenize='trigram'
);
CREATE TRIGGER IF NOT EXISTS entries_ai AFTER INSERT ON entries BEGIN
    INSERT INTO entries_fts(rowid, name_lower) VALUES (new.id, new.name_lower);
END;
CREATE TRIGGER IF NOT EXISTS entries_ad AFTER DELETE ON entries BEGIN
    INSERT INTO entries_fts(entries_fts, rowid, name_lower)
    VALUES ('delete', old.id, old.name_lower);
END;
CREATE TRIGGER IF NOT EXISTS entries_au AFTER UPDATE OF name_lower ON entries BEGIN
    INSERT INTO entries_fts(entries_fts, rowid, name_lower)
    VALUES ('delete', old.id, old.name_lower);
    INSERT INTO entries_fts(rowid, name_lower) VALUES (new.id, new.name_lower);
END;
CREATE TABLE IF NOT EXISTS scan_pending (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    rel TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

struct IndexedRow {
    name: String,
    is_dir: bool,
    rel: String,
}

struct RelRange {
    start: String,
    end: Option<String>,
}

pub struct State {
    root: PathBuf,
    read: Mutex<Connection>,
    write: Mutex<Connection>,
    internal: Vec<String>,
    scanning: AtomicBool,
}

impl State {
    pub fn open(path: &Path, root: &Path) -> Result<Arc<Self>, String> {
        let path = std::path::absolute(path)
            .map_err(|error| format!("cannot resolve state path {}: {error}", path.display()))?;
        let parent = path
            .parent()
            .ok_or_else(|| format!("invalid state path {}", path.display()))?;
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        let parent = fs::canonicalize(parent)
            .map_err(|error| format!("cannot resolve {}: {error}", parent.display()))?;
        let file_name = path
            .file_name()
            .ok_or_else(|| format!("invalid state path {}", path.display()))?;
        let requested_path = parent.join(file_name);
        let mut db_path = requested_path.clone();
        if db_path.exists() {
            db_path = fs::canonicalize(&db_path)
                .map_err(|error| format!("cannot resolve {}: {error}", db_path.display()))?;
            if db_path.is_dir() {
                return Err(format!("{} is a directory", db_path.display()));
            }
        }

        let write = Connection::open(&db_path).map_err(|error| {
            format!("cannot open state database {}: {error}", db_path.display())
        })?;
        configure_write(&write).map_err(|error| {
            format!(
                "cannot configure state database {}: {error}",
                db_path.display()
            )
        })?;
        let needs_scan = init_schema(&write, root, &db_path)
            .map_err(|error| format!("cannot use state database {}: {error}", db_path.display()))?;
        // A dangling symlink is resolved (and its target created) by SQLite, so
        // re-resolve after opening to hide both the requested and actual files.
        let actual_path = fs::canonicalize(&requested_path).unwrap_or_else(|_| db_path.clone());
        let mut internal = internal_paths(root, &actual_path);
        internal.extend(internal_paths(root, &requested_path));
        internal.sort();
        internal.dedup();
        let read = Connection::open_with_flags(&actual_path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|error| {
                format!(
                    "cannot open state database {}: {error}",
                    actual_path.display()
                )
            })?;
        read.busy_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?;
        read.execute_batch("PRAGMA query_only = ON; PRAGMA cache_size = -32768;")
            .map_err(|error| error.to_string())?;

        let state = Arc::new(Self {
            root: root.to_path_buf(),
            read: Mutex::new(read),
            write: Mutex::new(write),
            internal,
            scanning: AtomicBool::new(false),
        });
        if needs_scan {
            state.spawn_scan(false)?;
        }
        Ok(state)
    }

    pub fn internal_paths(&self) -> &[String] {
        &self.internal
    }

    /// Starts a full background rebuild, picking up external filesystem changes.
    pub fn reindex(self: &Arc<Self>) -> Result<(), String> {
        self.spawn_scan(true)
    }

    fn spawn_scan(self: &Arc<Self>, reset: bool) -> Result<(), String> {
        if self
            .scanning
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("Index rebuild already in progress".to_string());
        }
        let worker = Arc::clone(self);
        let spawned = thread::Builder::new()
            .name("filemanager-index".to_string())
            .spawn(move || {
                let result = if reset {
                    worker.rebuild_scan()
                } else {
                    worker.scan()
                };
                worker.scanning.store(false, Ordering::Release);
                if let Err(error) = result {
                    eprintln!("state index scan failed: {error}");
                }
            });
        if let Err(error) = spawned {
            self.scanning.store(false, Ordering::Release);
            return Err(format!("cannot start index scanner: {error}"));
        }
        Ok(())
    }

    fn rebuild_scan(&self) -> Result<(), String> {
        {
            let mut conn = self.lock_write();
            let tx = conn.transaction().map_err(|error| error.to_string())?;
            tx.execute_batch(DROP_INDEX_SQL)
                .map_err(|error| error.to_string())?;
            tx.execute_batch(SCHEMA_SQL)
                .map_err(|error| error.to_string())?;
            let root_text = self.root.to_string_lossy().into_owned();
            set_meta_conn(&tx, "root", &root_text)?;
            set_meta_conn(&tx, "scan_complete", "0")?;
            tx.execute("INSERT OR IGNORE INTO scan_pending(rel) VALUES ('')", [])
                .map_err(|error| error.to_string())?;
            tx.commit().map_err(|error| error.to_string())?;
        }
        self.scan()
    }

    fn is_internal(&self, rel: &str) -> bool {
        self.internal.iter().any(|path| path == rel)
    }

    fn lock_read(&self) -> MutexGuard<'_, Connection> {
        self.read.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn lock_write(&self) -> MutexGuard<'_, Connection> {
        self.write.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn search_entries(&self, prefix: &str, needle: &str) -> Result<(Vec<Entry>, bool), String> {
        let (rows, truncated) = self.query_rows(prefix, needle, false)?;
        let entries = rows
            .into_iter()
            .map(|row| Entry {
                archive: !row.is_dir && crate::extract::is_archive_name(&row.name),
                name: row.name,
                is_dir: row.is_dir,
                rel: row.rel,
                size: "—".to_string(),
                age: "—".to_string(),
                size_bytes: None,
                modified_ms: None,
            })
            .collect();
        Ok((entries, truncated))
    }

    pub fn search_folders(&self, needle: &str) -> Result<Vec<FolderItem>, String> {
        let (rows, _) = self.query_rows("", needle, true)?;
        let mut entries: Vec<FolderItem> = rows
            .into_iter()
            .map(|row| FolderItem {
                name: row.name,
                rel: row.rel,
            })
            .collect();
        entries.sort_by_cached_key(|entry| (entry.rel.to_lowercase(), entry.rel.clone()));
        Ok(entries)
    }

    fn query_rows(
        &self,
        prefix: &str,
        needle: &str,
        dirs_only: bool,
    ) -> Result<(Vec<IndexedRow>, bool), String> {
        let needle_lower = needle.to_lowercase();
        let scope = subtree_range(prefix);
        let limit = (SEARCH_LIMIT + 1) as i64;
        let conn = self.lock_read();
        let mut sql = String::new();
        let mut bind: Vec<rusqlite::types::Value> = Vec::new();

        if needle_lower.chars().count() < 3 {
            let upper = prefix_upper(&needle_lower);
            sql.push_str(
                "SELECT name, is_dir, rel FROM (\
                 SELECT name, is_dir, rel, name_lower FROM entries \
                 WHERE name_lower >= ?",
            );
            bind.push(needle_lower.clone().into());
            if let Some(upper) = upper {
                sql.push_str(" AND name_lower < ?");
                bind.push(upper.into());
            }
            push_scope(&mut sql, &scope, &mut bind, "");
        } else {
            let phrase = fts_phrase(&needle_lower);
            sql.push_str(
                "SELECT name, is_dir, rel FROM (\
                 SELECT e.name AS name, e.is_dir AS is_dir, e.rel AS rel, \
                        e.name_lower AS name_lower \
                 FROM entries_fts JOIN entries e ON e.id = entries_fts.rowid \
                 WHERE entries_fts MATCH ?",
            );
            bind.push(phrase.into());
            push_scope(&mut sql, &scope, &mut bind, "e.");
        }
        if dirs_only {
            if sql.contains(" MATCH ?") {
                sql.push_str(" AND e.is_dir = 1");
            } else {
                sql.push_str(" AND is_dir = 1");
            }
        }
        sql.push_str(" LIMIT ?) ORDER BY is_dir DESC, name_lower ASC, name ASC");
        bind.push(limit.into());

        let mut stmt = conn.prepare(&sql).map_err(|error| error.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(bind), |row| {
                Ok(IndexedRow {
                    name: row.get(0)?,
                    is_dir: row.get::<_, i64>(1)? != 0,
                    rel: row.get(2)?,
                })
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let truncated = rows.len() > SEARCH_LIMIT;
        let rows = rows
            .into_iter()
            .take(SEARCH_LIMIT)
            .filter(|row| !self.is_internal(&row.rel))
            .collect();
        Ok((rows, truncated))
    }

    pub fn upsert_entry(&self, rel: &str, is_dir: bool) -> Result<(), String> {
        if self.skip_update(rel) {
            return Ok(());
        }
        let name = file_label(rel);
        let mut conn = self.lock_write();
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        upsert_in_tx(&tx, rel, name, is_dir)?;
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn remove_subtree(&self, rel: &str) -> Result<(), String> {
        if rel.is_empty() {
            return Ok(());
        }
        let range = descendants(rel);
        let mut conn = self.lock_write();
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        match &range.end {
            Some(end) => tx
                .execute(
                    "DELETE FROM entries WHERE rel = ?1 OR (rel >= ?2 AND rel < ?3)",
                    params![rel, range.start, end],
                )
                .map_err(|error| error.to_string())?,
            None => tx
                .execute(
                    "DELETE FROM entries WHERE rel = ?1 OR rel >= ?2",
                    params![rel, range.start],
                )
                .map_err(|error| error.to_string())?,
        };
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn rename_subtree(&self, from: &str, to: &str, is_dir: bool) -> Result<(), String> {
        if from == to || from.is_empty() {
            return Ok(());
        }
        let range = descendants(from);
        let mut conn = self.lock_write();
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        match &range.end {
            Some(end) => tx
                .execute(
                    "UPDATE entries SET rel = CASE \
                        WHEN rel = ?1 THEN ?2 \
                        ELSE ?2 || substr(rel, length(?1) + 1) END \
                     WHERE rel = ?1 OR (rel >= ?3 AND rel < ?4)",
                    params![from, to, range.start, end],
                )
                .map_err(|error| error.to_string())?,
            None => tx
                .execute(
                    "UPDATE entries SET rel = CASE \
                        WHEN rel = ?1 THEN ?2 \
                        ELSE ?2 || substr(rel, length(?1) + 1) END \
                     WHERE rel = ?1 OR rel >= ?3",
                    params![from, to, range.start],
                )
                .map_err(|error| error.to_string())?,
        };
        upsert_in_tx(&tx, to, file_label(to), is_dir)?;
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn upsert_tree(&self, rel_prefix: &str) -> Result<(), String> {
        if rel_prefix.is_empty() {
            return Ok(());
        }
        self.upsert_entry(rel_prefix, true)?;
        let mut stack = vec![rel_prefix.to_string()];
        let mut batch: Vec<(String, String, bool)> = Vec::with_capacity(BATCH_SIZE);
        while let Some(rel_dir) = stack.pop() {
            let dir = if rel_dir.is_empty() {
                self.root.clone()
            } else {
                self.root.join(&rel_dir)
            };
            let Ok(reader) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in reader.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_temp_name(&name) {
                    continue;
                }
                let child_rel = join_rel(&rel_dir, &name);
                if self.is_internal(&child_rel) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let is_dir = file_type.is_dir();
                if is_dir {
                    stack.push(child_rel.clone());
                }
                batch.push((child_rel, name, is_dir));
                if batch.len() >= BATCH_SIZE {
                    self.flush_entries(&mut batch)?;
                }
            }
        }
        self.flush_entries(&mut batch)
    }

    fn skip_update(&self, rel: &str) -> bool {
        if rel.is_empty() || self.is_internal(rel) {
            return true;
        }
        is_temp_name(file_label(rel))
    }

    fn flush_entries(&self, batch: &mut Vec<(String, String, bool)>) -> Result<(), String> {
        if batch.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock_write();
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        for (rel, name, is_dir) in batch.drain(..) {
            upsert_in_tx(&tx, &rel, &name, is_dir)?;
        }
        tx.commit().map_err(|error| error.to_string())
    }

    fn scan(&self) -> Result<(), String> {
        loop {
            let current: Option<String> = {
                let conn = self.lock_read();
                conn.query_row(
                    "SELECT rel FROM scan_pending ORDER BY id DESC LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| error.to_string())?
            };
            let Some(rel_dir) = current else {
                self.set_meta("scan_complete", "1")?;
                return Ok(());
            };
            let dir = if rel_dir.is_empty() {
                self.root.clone()
            } else {
                self.root.join(&rel_dir)
            };
            let reader = match fs::read_dir(&dir) {
                Ok(reader) => reader,
                Err(_) => {
                    self.delete_pending(&rel_dir)?;
                    continue;
                }
            };
            let mut entries: Vec<(String, String, bool)> = Vec::with_capacity(BATCH_SIZE);
            let mut pending: Vec<String> = Vec::new();
            for entry in reader.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_temp_name(&name) {
                    continue;
                }
                let child_rel = join_rel(&rel_dir, &name);
                if self.is_internal(&child_rel) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                let is_dir = file_type.is_dir();
                if is_dir {
                    pending.push(child_rel.clone());
                }
                entries.push((child_rel, name, is_dir));
                if entries.len() >= BATCH_SIZE {
                    self.flush_scan_batch(&mut entries, &mut pending)?;
                }
            }
            self.flush_scan_batch(&mut entries, &mut pending)?;
            self.delete_pending(&rel_dir)?;
        }
    }

    fn flush_scan_batch(
        &self,
        entries: &mut Vec<(String, String, bool)>,
        pending: &mut Vec<String>,
    ) -> Result<(), String> {
        if entries.is_empty() && pending.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock_write();
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        for (rel, name, is_dir) in entries.drain(..) {
            upsert_in_tx(&tx, &rel, &name, is_dir)?;
        }
        for rel in pending.drain(..) {
            tx.execute("INSERT OR IGNORE INTO scan_pending(rel) VALUES (?1)", [rel])
                .map_err(|error| error.to_string())?;
        }
        tx.commit().map_err(|error| error.to_string())
    }

    fn delete_pending(&self, rel: &str) -> Result<(), String> {
        let conn = self.lock_write();
        conn.execute("DELETE FROM scan_pending WHERE rel = ?1", [rel])
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.lock_write();
        conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// Shared limiter for non-indexed walks so multiple keystrokes cannot run
/// concurrent scans over the same disk.
static WALK_SEMAPHORE: Semaphore = Semaphore::const_new(1);

pub fn walk_semaphore() -> &'static Semaphore {
    &WALK_SEMAPHORE
}

fn configure_write(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA cache_size = -65536;")?;
    if conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        })
        .is_ok()
    {
        // WAL: readers continue while a batch is committed.
    } else {
        // State paths whose parent directory is not writable (for example a
        // bind-mounted file in /) cannot create -wal/-shm files.
        let _ = conn.query_row("PRAGMA journal_mode = MEMORY", [], |row| {
            row.get::<_, String>(0)
        });
    }
    conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA journal_size_limit = 67108864;")?;
    Ok(())
}

fn init_schema(conn: &Connection, root: &Path, db_path: &Path) -> Result<bool, String> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if version == 0 {
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master \
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if tables > 0 {
            return Err(format!(
                "{} is not a filemanager state database",
                db_path.display()
            ));
        }
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|error| error.to_string())?;
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))
            .map_err(|error| error.to_string())?;
    } else if version != SCHEMA_VERSION {
        return Err(format!(
            "unsupported state database version {version} in {}",
            db_path.display()
        ));
    } else {
        let has_entries: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'entries'",
                [],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if has_entries == 0 {
            return Err(format!(
                "{} is not a filemanager state database",
                db_path.display()
            ));
        }
    }

    let root_text = root.to_string_lossy().into_owned();
    let stored: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key = 'root'", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|error| error.to_string())?;
    if stored.as_deref() != Some(root_text.as_str()) {
        reset_index(conn)?;
        set_meta_conn(conn, "root", &root_text)?;
        set_meta_conn(conn, "scan_complete", "0")?;
        conn.execute("INSERT OR IGNORE INTO scan_pending(rel) VALUES ('')", [])
            .map_err(|error| error.to_string())?;
        return Ok(true);
    }

    let complete: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'scan_complete'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    if complete.as_deref() == Some("1") {
        return Ok(false);
    }
    let pending: i64 = conn
        .query_row("SELECT count(*) FROM scan_pending", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if pending == 0 {
        set_meta_conn(conn, "scan_complete", "1")?;
        return Ok(false);
    }
    Ok(true)
}

fn reset_index(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(DROP_INDEX_SQL)
        .map_err(|error| error.to_string())?;
    conn.execute_batch(SCHEMA_SQL)
        .map_err(|error| error.to_string())
}

fn set_meta_conn(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

fn upsert_in_tx(
    tx: &rusqlite::Transaction<'_>,
    rel: &str,
    name: &str,
    is_dir: bool,
) -> Result<(), String> {
    tx.execute(
        "INSERT INTO entries(rel, name, name_lower, is_dir) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(rel) DO UPDATE SET \
             name = excluded.name, \
             name_lower = excluded.name_lower, \
             is_dir = excluded.is_dir",
        params![rel, name, name.to_lowercase(), if is_dir { 1 } else { 0 }],
    )
    .map_err(|error| error.to_string())?;
    Ok(())
}

fn internal_paths(root: &Path, db_path: &Path) -> Vec<String> {
    let Ok(relative) = db_path.strip_prefix(root) else {
        return Vec::new();
    };
    let rel = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if rel.is_empty() {
        return Vec::new();
    }
    vec![
        rel.clone(),
        format!("{rel}-wal"),
        format!("{rel}-shm"),
        format!("{rel}-journal"),
    ]
}

fn push_scope(
    sql: &mut String,
    scope: &Option<RelRange>,
    bind: &mut Vec<rusqlite::types::Value>,
    prefix: &str,
) {
    let Some(scope) = scope else {
        return;
    };
    sql.push_str(&format!(" AND {prefix}rel >= ?"));
    bind.push(scope.start.clone().into());
    if let Some(end) = &scope.end {
        sql.push_str(&format!(" AND {prefix}rel < ?"));
        bind.push(end.clone().into());
    }
}

fn subtree_range(prefix: &str) -> Option<RelRange> {
    if prefix.is_empty() {
        return None;
    }
    let start = format!("{prefix}/");
    let end = prefix_upper(&start);
    Some(RelRange { start, end })
}

fn descendants(rel: &str) -> RelRange {
    let start = format!("{rel}/");
    let end = prefix_upper(&start);
    RelRange { start, end }
}

fn prefix_upper(prefix: &str) -> Option<String> {
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        if let Some(next) = char::from_u32(last as u32 + 1) {
            chars.push(next);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

fn fts_phrase(needle: &str) -> String {
    format!("\"{}\"", needle.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicU64, Ordering},
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let unique = format!(
            "filemanager-{tag}-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    fn wait_ready(state: &State) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let ready: Option<String> = state
                .lock_read()
                .query_row(
                    "SELECT value FROM meta WHERE key = 'scan_complete'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .unwrap();
            if ready.as_deref() == Some("1") && !state.scanning.load(Ordering::Acquire) {
                return;
            }
            assert!(Instant::now() < deadline, "index scan timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn reindex_picks_up_external_changes() {
        let root = temp_dir("reindex");
        let state_path = temp_dir("reindex-state").join("state.sqlite");
        fs::write(root.join("initial.txt"), b"a").unwrap();

        let state = State::open(&state_path, &root).unwrap();
        wait_ready(&state);

        fs::write(root.join("external.txt"), b"b").unwrap();
        let (entries, _) = state.search_entries("", "external").unwrap();
        assert!(entries.is_empty());

        state.reindex().unwrap();
        wait_ready(&state);
        let (entries, _) = state.search_entries("", "external").unwrap();
        assert_eq!(entries.len(), 1);

        fs::remove_file(root.join("external.txt")).unwrap();
        state.reindex().unwrap();
        wait_ready(&state);
        let (entries, _) = state.search_entries("", "external").unwrap();
        assert!(entries.is_empty());
        let (entries, _) = state.search_entries("", "initial").unwrap();
        assert_eq!(entries.len(), 1);

        drop(state);
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(state_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn index_search_scope_updates_and_reuse() {
        let root = temp_dir("root");
        let state_path = temp_dir("state").join("state.sqlite");
        fs::create_dir_all(root.join("Sub/Deep")).unwrap();
        fs::write(root.join("Alpha.TXT"), b"a").unwrap();
        fs::write(root.join("Sub/Deep/target.txt"), b"b").unwrap();
        fs::write(root.join("caf\u{e9}.txt"), b"c").unwrap();

        let state = State::open(&state_path, &root).unwrap();
        wait_ready(&state);

        let (entries, truncated) = state.search_entries("", "txt").unwrap();
        let mut rels: Vec<&str> = entries.iter().map(|entry| entry.rel.as_str()).collect();
        rels.sort();
        assert_eq!(
            rels,
            vec!["Alpha.TXT", "Sub/Deep/target.txt", "caf\u{e9}.txt"]
        );
        assert!(!truncated);

        let (entries, _) = state.search_entries("Sub", "txt").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel, "Sub/Deep/target.txt");

        let (entries, _) = state.search_entries("", "CAF\u{c9}").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel, "caf\u{e9}.txt");

        let (entries, _) = state.search_entries("", "al").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel, "Alpha.TXT");

        state.upsert_entry("Sub/Deep/new.bin", false).unwrap();
        let (entries, _) = state.search_entries("", "new").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel, "Sub/Deep/new.bin");

        state.rename_subtree("Sub", "Moved", true).unwrap();
        let (entries, _) = state.search_entries("", "target").unwrap();
        assert_eq!(entries[0].rel, "Moved/Deep/target.txt");
        let (entries, _) = state.search_entries("", "new").unwrap();
        assert_eq!(entries[0].rel, "Moved/Deep/new.bin");

        state.remove_subtree("Moved").unwrap();
        let (entries, _) = state.search_entries("", "txt").unwrap();
        let mut rels: Vec<&str> = entries.iter().map(|entry| entry.rel.as_str()).collect();
        rels.sort();
        assert_eq!(rels, vec!["Alpha.TXT", "caf\u{e9}.txt"]);

        drop(state);

        fs::write(root.join("after.txt"), b"d").unwrap();
        let reopened = State::open(&state_path, &root).unwrap();
        wait_ready(&reopened);
        let (entries, _) = reopened.search_entries("", "after").unwrap();
        assert!(entries.is_empty());
        let (entries, _) = reopened.search_entries("", "Alpha").unwrap();
        assert_eq!(entries.len(), 1);

        drop(reopened);
        fs::remove_dir_all(&root).unwrap();
        fs::remove_dir_all(state_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn state_path_inside_root_is_hidden() {
        let root = temp_dir("internal");
        let state_path = root.join("state.sqlite");
        let state = State::open(&state_path, &root).unwrap();
        wait_ready(&state);
        assert!(state.internal_paths().iter().any(|p| p == "state.sqlite"));
        state.remove_subtree("state.sqlite").unwrap();
        assert!(state_path.exists());
        drop(state);
        fs::remove_dir_all(&root).unwrap();
    }
}
