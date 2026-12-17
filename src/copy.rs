use std::{io, path::Path as FsPath};

use tokio::fs::read_dir;

pub async fn copy_any(source: &FsPath, destination: &FsPath, is_dir: bool) -> io::Result<()> {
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

pub async fn cleanup(path: &FsPath, is_dir: bool) {
    if is_dir {
        let _ = tokio::fs::remove_dir_all(path).await;
    } else {
        let _ = tokio::fs::remove_file(path).await;
    }
}
