use std::path::{Component, Path as FsPath, PathBuf};

/// Joins a slash-separated relative path onto `base`, rejecting traversal.
pub fn safe_join(base: &FsPath, rel: &str) -> Option<PathBuf> {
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

/// Names used for in-progress uploads and extractions, hidden from listings.
pub fn is_temp_name(name: &str) -> bool {
    name.starts_with(".fm-upload-") || name.starts_with(".fm-extract-")
}

/// True for a single normal path component (no separators, `.` or `..`).
pub fn valid_name(name: &str) -> bool {
    let mut components = FsPath::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(component)), None) if component == name
    )
}

pub fn join_rel(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

pub fn parent_of(rel: &str) -> &str {
    match rel.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

pub fn file_label(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Parses the JSON list of selected relative paths sent by the client.
pub fn parse_paths(json: &str) -> Result<Vec<String>, String> {
    let paths: Vec<String> =
        serde_json::from_str(json).map_err(|_| "invalid item selection".to_string())?;
    if paths.is_empty() {
        return Err("no items selected".to_string());
    }
    Ok(paths)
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
}
