use std::{
    io,
    path::Path as FsPath,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;
use tokio::fs::read_dir;

use crate::{
    app::App,
    format::{human_age, human_size},
    paths::{is_temp_name, join_rel},
    state::walk_semaphore,
};

#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub rel: String,
    pub size: String,
    pub age: String,
    pub archive: bool,
    #[serde(skip)]
    pub size_bytes: Option<u64>,
    #[serde(skip)]
    pub modified_ms: Option<u64>,
}

pub const SEARCH_LIMIT: usize = 500;
pub(crate) const MIN_QUERY_CHARS: usize = 2;
const WALK_DIR_LIMIT: usize = 1_500;
const WALK_TIME_LIMIT: Duration = Duration::from_millis(700);

pub(crate) async fn list_entries(
    app: &App,
    dir: &FsPath,
    rel_path: &str,
) -> Result<(Vec<Entry>, bool), io::Error> {
    let mut entries = Vec::new();
    let mut reader = read_dir(dir).await?;
    while let Some(entry) = reader.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_temp_name(&name) {
            continue;
        }
        let rel = join_rel(rel_path, &name);
        if app.is_internal_rel(&rel) {
            continue;
        }
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        let is_dir = metadata.is_dir();
        let modified = metadata.modified().ok();
        entries.push(Entry {
            is_dir,
            size: if is_dir {
                "—".to_string()
            } else {
                human_size(metadata.len())
            },
            age: human_age(modified),
            archive: !is_dir && crate::extract::is_archive_name(&name),
            size_bytes: (!is_dir).then_some(metadata.len()),
            modified_ms: unix_ms(modified),
            rel,
            name,
        });
    }
    Ok((entries, false))
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Bounded recursive walk used when no SQLite state is configured. It is
/// time/directory capped, serialized, and never stats matched files.
pub(crate) async fn bounded_search(
    base: &FsPath,
    prefix: &str,
    needle: &str,
    dirs_only: bool,
) -> Result<(Vec<Entry>, bool), io::Error> {
    let permit = walk_semaphore().acquire().await.map_err(io::Error::other)?;
    let cancel = Arc::new(AtomicBool::new(false));
    let guard = CancelOnDrop(cancel.clone());
    let base = base.to_path_buf();
    let prefix = prefix.to_string();
    let needle = needle.to_string();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        bounded_search_blocking(&base, &prefix, &needle, dirs_only, &cancel)
    })
    .await
    .map_err(io::Error::other)?;
    drop(guard);
    result
}

struct WalkCtx<'a> {
    prefix: &'a str,
    needle: &'a str,
    needle_lower: &'a str,
    dirs_only: bool,
    start: Instant,
    cancel: &'a AtomicBool,
    stop: &'a AtomicBool,
    truncated: &'a AtomicBool,
}

fn scan_dir(
    ctx: &WalkCtx<'_>,
    dir: &FsPath,
    rel_dir: &str,
    entries: &mut Vec<Entry>,
    subdirs: &mut Vec<(std::path::PathBuf, String)>,
) {
    let Ok(reader) = std::fs::read_dir(dir) else {
        return;
    };
    let mut seen = 0usize;
    for item in reader {
        seen += 1;
        if seen.is_multiple_of(64) {
            if ctx.cancel.load(Ordering::Relaxed) {
                ctx.stop.store(true, Ordering::Relaxed);
                return;
            }
            if ctx.stop.load(Ordering::Relaxed) {
                return;
            }
            if ctx.start.elapsed() >= WALK_TIME_LIMIT {
                ctx.truncated.store(true, Ordering::Relaxed);
                ctx.stop.store(true, Ordering::Relaxed);
                return;
            }
        }
        let Ok(entry) = item else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if is_temp_name(&name) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let is_dir = file_type.is_dir();
        if ctx.dirs_only && !is_dir {
            continue;
        }
        let matched = contains_ignore_case(&name, ctx.needle, ctx.needle_lower);
        if !is_dir && !matched {
            continue;
        }
        let child_rel = join_rel(rel_dir, &name);
        if is_dir {
            subdirs.push((entry.path(), child_rel.clone()));
        }
        if !matched {
            continue;
        }
        let archive = !is_dir && crate::extract::is_archive_name(&name);
        entries.push(Entry {
            name: name.into_owned(),
            is_dir,
            rel: join_rel(ctx.prefix, &child_rel),
            size: "—".to_string(),
            age: "—".to_string(),
            archive,
            size_bytes: None,
            modified_ms: None,
        });

        if entries.len() >= SEARCH_LIMIT {
            ctx.truncated.store(true, Ordering::Relaxed);
            ctx.stop.store(true, Ordering::Relaxed);
            return;
        }
    }
}

/// Bounded breadth-first walk used when no SQLite state is configured. It is
/// time/directory capped, serialized against other searches, and never stats
/// matched files. Sequential on purpose: HDD/ntfs-3g seeks thrash under
/// parallel scans.
fn bounded_search_blocking(
    base: &FsPath,
    prefix: &str,
    needle: &str,
    dirs_only: bool,
    cancel: &AtomicBool,
) -> Result<(Vec<Entry>, bool), io::Error> {
    let needle_lower = needle.to_lowercase();
    let start = Instant::now();
    let stop = AtomicBool::new(false);
    let truncated = AtomicBool::new(false);
    let ctx = WalkCtx {
        prefix,
        needle,
        needle_lower: &needle_lower,
        dirs_only,
        start,
        cancel,
        stop: &stop,
        truncated: &truncated,
    };
    let mut entries = Vec::new();
    let mut frontier = vec![(base.to_path_buf(), String::new())];
    let mut dirs = 0usize;

    while !frontier.is_empty() {
        if cancel.load(Ordering::Relaxed) {
            truncated.store(true, Ordering::Relaxed);
            break;
        }
        if stop.load(Ordering::Relaxed) || start.elapsed() >= WALK_TIME_LIMIT {
            truncated.store(true, Ordering::Relaxed);
            break;
        }
        let remaining = WALK_DIR_LIMIT.saturating_sub(dirs);
        if frontier.len() > remaining {
            frontier.truncate(remaining);
            truncated.store(true, Ordering::Relaxed);
        }
        if frontier.is_empty() {
            break;
        }
        dirs += frontier.len();

        let mut next = Vec::new();
        for (dir, rel_dir) in &frontier {
            let mut subdirs = Vec::new();
            scan_dir(&ctx, dir, rel_dir, &mut entries, &mut subdirs);
            next.append(&mut subdirs);
            if stop.load(Ordering::Relaxed) || cancel.load(Ordering::Relaxed) {
                break;
            }
        }

        if entries.len() > SEARCH_LIMIT {
            entries.truncate(SEARCH_LIMIT);
            truncated.store(true, Ordering::Relaxed);
        }
        if stop.load(Ordering::Relaxed)
            || truncated.load(Ordering::Relaxed)
            || cancel.load(Ordering::Relaxed)
            || start.elapsed() >= WALK_TIME_LIMIT
        {
            truncated.store(true, Ordering::Relaxed);
            break;
        }
        frontier = next;
    }
    Ok((entries, truncated.load(Ordering::Relaxed)))
}

async fn search_entries(
    base: &FsPath,
    prefix: &str,
    needle: &str,
) -> Result<(Vec<Entry>, bool), io::Error> {
    bounded_search(base, prefix, needle, false).await
}

pub async fn query_entries(
    app: &App,
    dir: &FsPath,
    prefix: &str,
    q: &str,
) -> Result<(Vec<Entry>, bool), io::Error> {
    if q.is_empty() {
        return list_entries(app, dir, prefix).await;
    }
    if q.chars().count() < MIN_QUERY_CHARS {
        return Ok((Vec::new(), false));
    }
    if let Some(state) = app.state.clone() {
        let prefix = prefix.to_string();
        let needle = q.to_string();
        let (entries, truncated) =
            tokio::task::spawn_blocking(move || state.search_entries(&prefix, &needle))
                .await
                .map_err(io::Error::other)?
                .map_err(io::Error::other)?;
        return Ok((entries, truncated));
    }
    search_entries(dir, prefix, q).await
}

pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by_cached_key(|a| (!a.is_dir, a.name.to_lowercase(), a.name.clone()));
}

fn unix_ms(time: Option<SystemTime>) -> Option<u64> {
    let duration = time?.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(duration.as_millis()).ok()
}

pub fn contains_ignore_case(haystack: &str, needle: &str, needle_lower: &str) -> bool {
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

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;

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

    #[tokio::test]
    async fn walk_finds_matches_across_sibling_directories() {
        let base = std::env::temp_dir().join(format!(
            "filemanager-sibling-search-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        for index in 0..12 {
            let dir = base.join(format!("dir{index}"));
            tokio::fs::create_dir_all(&dir).await.unwrap();
            tokio::fs::write(dir.join(format!("hit{index}.txt")), b"x")
                .await
                .unwrap();
        }

        let (entries, truncated) = search_entries(&base, "", "hit").await.unwrap();
        let mut rels: Vec<&str> = entries.iter().map(|entry| entry.rel.as_str()).collect();
        rels.sort();
        assert_eq!(rels.len(), 12);
        assert!(rels.contains(&"dir0/hit0.txt"));
        assert!(rels.contains(&"dir11/hit11.txt"));
        assert!(!truncated);

        tokio::fs::remove_dir_all(&base).await.unwrap();
    }
}
