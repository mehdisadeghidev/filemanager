use std::{
    io,
    path::Path as FsPath,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use tokio::fs::read_dir;

use crate::{
    app::App,
    format::{human_age, human_size},
    paths::join_rel,
    state::walk_semaphore,
};

#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub rel: String,
    pub size: String,
    pub age: String,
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
        if name.starts_with(".fm-upload-") {
            continue;
        }
        let rel = join_rel(rel_path, &name);
        if app.is_internal_rel(&rel) {
            continue;
        }
        let Ok(metadata) = entry.metadata().await else {
            continue;
        };
        entries.push(Entry {
            is_dir: metadata.is_dir(),
            size: if metadata.is_dir() {
                "—".to_string()
            } else {
                human_size(metadata.len())
            },
            age: human_age(metadata.modified().ok()),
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

fn bounded_search_blocking(
    base: &FsPath,
    prefix: &str,
    needle: &str,
    dirs_only: bool,
    cancel: &AtomicBool,
) -> Result<(Vec<Entry>, bool), io::Error> {
    let needle_lower = needle.to_lowercase();
    let start = Instant::now();
    let mut entries = Vec::new();
    let mut stack = vec![(base.to_path_buf(), String::new())];
    let mut dirs = 0usize;
    let mut seen = 0usize;
    while let Some((dir, rel_dir)) = stack.pop() {
        if cancel.load(Ordering::Relaxed)
            || dirs >= WALK_DIR_LIMIT
            || start.elapsed() >= WALK_TIME_LIMIT
        {
            return Ok((entries, true));
        }
        dirs += 1;
        let Ok(reader) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in reader {
            seen += 1;
            if seen.is_multiple_of(64)
                && (cancel.load(Ordering::Relaxed) || start.elapsed() >= WALK_TIME_LIMIT)
            {
                return Ok((entries, true));
            }
            let Ok(entry) = item else {
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".fm-upload-") {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            let is_dir = file_type.is_dir();
            if dirs_only && !is_dir {
                continue;
            }
            let matched = contains_ignore_case(&name, needle, &needle_lower);
            if !is_dir && !matched {
                continue;
            }
            let child_rel = join_rel(&rel_dir, &name);
            if is_dir {
                stack.push((entry.path(), child_rel.clone()));
            }
            if !matched {
                continue;
            }
            entries.push(Entry {
                name: name.into_owned(),
                is_dir,
                rel: join_rel(prefix, &child_rel),
                size: "—".to_string(),
                age: "—".to_string(),
            });
            if entries.len() >= SEARCH_LIMIT {
                return Ok((entries, true));
            }
        }
    }
    Ok((entries, false))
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
}
