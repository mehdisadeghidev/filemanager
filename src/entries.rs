use std::{io, path::Path as FsPath};

use serde::Serialize;
use tokio::fs::read_dir;

use crate::{
    format::{human_age, human_size},
    paths::join_rel,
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

async fn list_entries(dir: &FsPath, rel_path: &str) -> Result<(Vec<Entry>, bool), io::Error> {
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
        entries.push(Entry {
            is_dir: metadata.is_dir(),
            size: if metadata.is_dir() {
                "—".to_string()
            } else {
                human_size(metadata.len())
            },
            age: human_age(metadata.modified().ok()),
            rel: join_rel(rel_path, &name),
            name,
        });
    }
    Ok((entries, false))
}

async fn search_entries(
    base: &FsPath,
    prefix: &str,
    needle: &str,
) -> Result<(Vec<Entry>, bool), io::Error> {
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
            let child_rel = (file_type.is_dir() || matched).then(|| join_rel(&rel_dir, &name));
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

pub async fn query_entries(
    dir: &FsPath,
    prefix: &str,
    q: &str,
) -> Result<(Vec<Entry>, bool), io::Error> {
    if q.is_empty() {
        list_entries(dir, prefix).await
    } else {
        search_entries(dir, prefix, q).await
    }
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
