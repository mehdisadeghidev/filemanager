use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Storage {
    pub total_bytes: u64,
    pub used_bytes: u64,
}

impl Storage {
    pub fn percent(&self) -> u8 {
        if self.total_bytes == 0 {
            return 0;
        }
        let percent = self.used_bytes as u128 * 100 / self.total_bytes as u128;
        u8::try_from(percent.min(100)).unwrap_or(100)
    }
}

/// Disk usage for the folder, combining every mounted drive at or below it.
/// A folder inside one drive reports just that drive.
pub fn folder_usage(dir: &Path) -> Option<Storage> {
    let mounts = read_mounts();
    let paths = select_paths(dir, &mounts, is_distinct_mount);
    let usages = paths.into_iter().filter_map(|path| {
        let dev = std::fs::metadata(&path).ok()?.dev();
        Some((dev, statvfs_usage(&path)?))
    });
    sum_usages(usages)
}

fn select_paths(
    dir: &Path,
    mounts: &[PathBuf],
    distinct_mount: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = mounts
        .iter()
        .filter(|mount| mount.as_path() != dir && mount.starts_with(dir))
        .cloned()
        .collect();
    let own_mount = mounts
        .iter()
        .filter(|mount| dir.starts_with(mount))
        .max_by_key(|mount| mount.components().count());
    let include_own = paths.is_empty()
        || own_mount.is_some_and(|mount| {
            mount.as_path() != Path::new("/") && distinct_mount(mount.as_path())
        });
    if let Some(mount) = own_mount
        && include_own
    {
        paths.push(mount.clone());
    }
    if paths.is_empty() {
        paths.push(dir.to_path_buf());
    }
    paths
}

fn is_distinct_mount(mount: &Path) -> bool {
    let Some(parent) = mount.parent() else {
        return false;
    };
    match (std::fs::metadata(mount), std::fs::metadata(parent)) {
        (Ok(mount), Ok(parent)) => mount.dev() != parent.dev(),
        _ => false,
    }
}

fn sum_usages(usages: impl IntoIterator<Item = (u64, Storage)>) -> Option<Storage> {
    let mut seen = HashSet::new();
    let mut total = 0u128;
    let mut used = 0u128;
    for (dev, usage) in usages {
        if !seen.insert(dev) {
            continue;
        }
        total += usage.total_bytes as u128;
        used += usage.used_bytes as u128;
    }
    if total == 0 {
        return None;
    }
    let total = total.min(u64::MAX as u128) as u64;
    let used = used.min(total as u128) as u64;
    Some(Storage {
        total_bytes: total,
        used_bytes: used,
    })
}

fn read_mounts() -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string("/proc/self/mountinfo") else {
        return Vec::new();
    };
    parse_mountinfo(&text)
}

fn parse_mountinfo(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|line| line.split_ascii_whitespace().nth(4))
        .map(|mount| PathBuf::from(unescape_mount(mount)))
        .collect()
}

fn unescape_mount(input: &str) -> String {
    let mut out = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && let (Some(a), Some(b), Some(c)) = (
                octal(bytes[index + 1]),
                octal(bytes[index + 2]),
                octal(bytes[index + 3]),
            )
        {
            out.push((a << 6) | (b << 3) | c);
            index += 4;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn octal(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'7' => Some(byte - b'0'),
        _ => None,
    }
}

#[cfg(unix)]
fn statvfs_usage(path: &Path) -> Option<Storage> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let cpath = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut vfs = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(cpath.as_ptr(), vfs.as_mut_ptr()) } != 0 {
        return None;
    }
    let vfs = unsafe { vfs.assume_init() };
    let block = if vfs.f_frsize > 0 {
        vfs.f_frsize
    } else {
        vfs.f_bsize
    } as u128;
    let total = (vfs.f_blocks as u128).saturating_mul(block);
    let free = (vfs.f_bfree as u128).saturating_mul(block).min(total);
    let used = total.saturating_sub(free);
    Some(Storage {
        total_bytes: total.min(u64::MAX as u128) as u64,
        used_bytes: used.min(u64::MAX as u128) as u64,
    })
}

#[cfg(not(unix))]
fn statvfs_usage(_path: &Path) -> Option<Storage> {
    None
}

trait MetadataDev {
    fn dev(&self) -> u64;
}

#[cfg(unix)]
impl MetadataDev for std::fs::Metadata {
    fn dev(&self) -> u64 {
        use std::os::unix::fs::MetadataExt;
        MetadataExt::dev(self)
    }
}

#[cfg(not(unix))]
impl MetadataDev for std::fs::Metadata {
    fn dev(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.len().hash(&mut hasher);
        hasher.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(value: &str) -> PathBuf {
        PathBuf::from(value)
    }

    fn sorted(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
        paths.sort();
        paths
    }

    fn select(dir: &Path, mounts: &[PathBuf]) -> Vec<PathBuf> {
        select_paths(dir, mounts, |mount| mount != Path::new("/"))
    }

    #[test]
    fn parse_mountinfo_unescapes_mount_points() {
        let text = "36 35 98:0 / /disk/My\\040Drive rw,noatime - ext4 /dev/sda1 rw\n\
                    37 35 8:1 / /disk/drive-b rw - ext4 /dev/sdb1 rw\n";
        assert_eq!(
            parse_mountinfo(text),
            vec![path("/disk/My Drive"), path("/disk/drive-b")]
        );
    }

    #[test]
    fn combines_mounts_under_current_folder_only() {
        let mounts = vec![
            path("/"),
            path("/disk/drive-a"),
            path("/disk/drive-b"),
            path("/disk2/other"),
        ];
        assert_eq!(
            sorted(select(&path("/disk"), &mounts)),
            vec![path("/disk/drive-a"), path("/disk/drive-b")]
        );
    }

    #[test]
    fn single_drive_folder_uses_that_drive() {
        let mounts = vec![path("/"), path("/disk/drive-a"), path("/disk/drive-b")];
        assert_eq!(
            select(&path("/disk/drive-a"), &mounts),
            vec![path("/disk/drive-a")]
        );
        assert_eq!(
            select(&path("/disk/drive-a/sub"), &mounts),
            vec![path("/disk/drive-a")]
        );
    }

    #[test]
    fn mount_point_folder_includes_itself_and_nested_mounts() {
        let mounts = vec![path("/"), path("/disk"), path("/disk/usb")];
        assert_eq!(
            sorted(select(&path("/disk"), &mounts)),
            vec![path("/disk"), path("/disk/usb")]
        );
    }

    #[test]
    fn bind_mounted_folder_is_not_counted_with_child_drives() {
        let mounts = vec![path("/"), path("/disk"), path("/disk/usb")];
        assert_eq!(
            select_paths(&path("/disk"), &mounts, |mount| {
                mount != Path::new("/disk")
            }),
            vec![path("/disk/usb")]
        );
    }

    #[test]
    fn nested_mount_inside_a_drive_combines_drive_and_mount() {
        let mounts = vec![
            path("/"),
            path("/disk/drive-a"),
            path("/disk/drive-a/sub/usb"),
        ];
        assert_eq!(
            sorted(select(&path("/disk/drive-a/sub"), &mounts)),
            vec![path("/disk/drive-a"), path("/disk/drive-a/sub/usb")]
        );
    }

    #[test]
    fn plain_folder_without_mounts_uses_its_filesystem() {
        let mounts = vec![path("/")];
        assert_eq!(select(&path("/disk"), &mounts), vec![path("/")]);
        assert_eq!(select(&path("/tmp"), &[]), vec![path("/tmp")]);
    }

    #[test]
    fn sums_storage_and_dedupes_devices() {
        let usage = |total_bytes, used_bytes| Storage {
            total_bytes,
            used_bytes,
        };
        let combined = sum_usages([
            (1, usage(1_000, 400)),
            (2, usage(3_000, 1_500)),
            (1, usage(1_000, 400)),
        ])
        .unwrap();
        assert_eq!(combined.total_bytes, 4_000);
        assert_eq!(combined.used_bytes, 1_900);
        assert_eq!(combined.percent(), 47);
        assert_eq!(sum_usages([(1, usage(0, 0))]), None);
    }

    #[test]
    fn folder_usage_reads_real_filesystem() {
        let usage = folder_usage(&std::env::temp_dir()).expect("filesystem usage");
        assert!(usage.total_bytes > 0);
        assert!(usage.used_bytes <= usage.total_bytes);
        assert!(usage.percent() <= 100);
    }
}
