//! Writing a file so that it is either the old version or the new one, never
//! half of each, even if the computer loses power part-way.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Who may read a file written with [`write_atomic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// The system's usual permissions.
    Normal,
    /// Only the owner (it holds a key or password). Set from the moment the
    /// file is created, so the contents are never readable by others.
    Private,
    /// The same permissions as the file being replaced, if there is one.
    LikeExisting,
}

/// Replace `path` with `contents` atomically: write a uniquely named
/// temporary file beside it, flush it to disk, rename it over `path`, and
/// flush the folder so the rename itself survives a power cut.
pub fn write_atomic(path: &Path, contents: &[u8], access: Access) -> io::Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_owned(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&parent)?;
    let temp = temp_beside(path, &parent);
    let written = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            match access {
                Access::Private => {
                    options.mode(0o600);
                }
                Access::LikeExisting => {
                    if let Ok(existing) = fs::metadata(path) {
                        options.mode(existing.permissions().mode() & 0o7777);
                    }
                }
                Access::Normal => {}
            }
        }
        // Elsewhere a new file takes its permissions from its folder.
        #[cfg(not(unix))]
        let _ = access;
        let mut file = options.open(&temp)?;
        file.write_all(contents)?;
        sync_file(&file)?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_dir(&parent);
    Ok(())
}

/// Flush `file` to the disk it lives on, as firmly as that disk allows.
///
/// macOS has two strengths of flush. The full one, which `sync_all` asks for,
/// is refused outright by network shares (SMB answers "Operation not
/// supported", measured 2026-11-19), so there the ordinary flush is used: it
/// hands the data to the server, which is as far as this computer can see.
pub fn sync_file(file: &fs::File) -> io::Result<()> {
    match file.sync_all() {
        Err(error) if full_flush_unsupported(&error) => plain_sync(file),
        other => other,
    }
}

#[cfg(unix)]
fn full_flush_unsupported(error: &io::Error) -> bool {
    // The standard library files this code under no particular kind.
    error.kind() == io::ErrorKind::Unsupported
        || error.raw_os_error() == Some(rustix::io::Errno::NOTSUP.raw_os_error())
}

#[cfg(unix)]
fn plain_sync(file: &fs::File) -> io::Result<()> {
    rustix::fs::fsync(file).map_err(io::Error::from)
}

#[cfg(not(unix))]
fn full_flush_unsupported(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::Unsupported
}

#[cfg(not(unix))]
fn plain_sync(_file: &fs::File) -> io::Result<()> {
    Ok(())
}

/// Bytes free for this user on the disk holding `path`.
#[cfg(unix)]
pub fn free_bytes(path: &Path) -> Option<u64> {
    let stats = rustix::fs::statvfs(path).ok()?;
    Some(stats.f_bavail.saturating_mul(stats.f_frsize))
}

#[cfg(windows)]
pub fn free_bytes(path: &Path) -> Option<u64> {
    fs4::available_space(path).ok()
}

#[cfg(not(any(unix, windows)))]
pub fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Bytes free on the disk `dir` is on, or will be on once it is made: the
/// nearest folder above it that is there. `None` when its disk or share is
/// not connected, as the nearest folder is then on the system disk.
pub fn free_for(dir: &Path) -> Option<u64> {
    if missing_volume(dir).is_some() {
        return None;
    }
    dir.ancestors()
        .find(|dir| dir.is_dir())
        .and_then(free_bytes)
}

/// Where removable disks and network shares are mounted, and how many
/// folders down the mount point is: `/Volumes/NAME` on macOS, and
/// `/media/USER/NAME`, `/run/media/USER/NAME` or `/mnt/NAME` on Linux.
#[cfg(target_os = "macos")]
const MOUNT_ROOTS: &[(&str, usize)] = &[("/Volumes", 1)];
#[cfg(target_os = "linux")]
const MOUNT_ROOTS: &[(&str, usize)] = &[("/run/media", 2), ("/media", 2), ("/mnt", 1)];
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const MOUNT_ROOTS: &[(&str, usize)] = &[];

/// The mount point of the disk or share `path` is on, when that disk or
/// share is not connected: its folder is missing, or is a plain folder left
/// on the system disk. `None` when it is connected, or when `path` is not
/// somewhere disks are mounted. A folder on the system disk that the walk
/// up from `path` would reach instead is never the right place to measure
/// or to write.
pub fn missing_volume(path: &Path) -> Option<PathBuf> {
    missing_volume_in(path, MOUNT_ROOTS, &is_mount_point)
}

fn missing_volume_in(
    path: &Path,
    roots: &[(&str, usize)],
    mounted: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let point = mount_point_in(path, roots)?;
    (!mounted(&point)).then_some(point)
}

/// The folder `depth` levels under one of `roots` that `path` is inside.
fn mount_point_in(path: &Path, roots: &[(&str, usize)]) -> Option<PathBuf> {
    use std::path::Component;
    roots.iter().find_map(|&(root, depth)| {
        let rest = path.strip_prefix(root).ok()?;
        let names: Vec<_> = rest
            .components()
            .take(depth)
            .map(|part| match part {
                Component::Normal(name) => Some(name),
                _ => None,
            })
            .collect::<Option<_>>()?;
        (names.len() == depth).then(|| names.iter().fold(PathBuf::from(root), |p, n| p.join(n)))
    })
}

/// True when `dir` is a folder on a different disk from the folder above
/// it, or a link to a folder (macOS links the system disk's own name in
/// `/Volumes` to `/`).
#[cfg(unix)]
fn is_mount_point(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(own) = fs::symlink_metadata(dir) else {
        return false;
    };
    if own.file_type().is_symlink() {
        return dir.is_dir();
    }
    if !own.is_dir() {
        return false;
    }
    match dir.parent().map(fs::metadata) {
        Some(Ok(above)) => above.dev() != own.dev(),
        _ => true,
    }
}

#[cfg(not(unix))]
fn is_mount_point(dir: &Path) -> bool {
    dir.is_dir()
}

/// A name for the temporary file no other writer (another thread, or the
/// command-line tool saving at the same moment) will pick.
fn temp_beside(path: &Path, parent: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(".{name}.{}-{unique}.tmp", std::process::id()))
}

/// Make a rename in `dir` durable. Not possible (or needed) everywhere, so
/// failures are ignored.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_file_and_leaves_nothing_else() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("jobs.json");
        write_atomic(&path, b"one", Access::Normal).unwrap();
        write_atomic(&path, b"two", Access::Normal).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert_eq!(names.len(), 1, "no temporary file is left behind");
    }

    const ROOTS: &[(&str, usize)] = &[("/Volumes", 1), ("/media", 2)];

    #[test]
    fn finds_the_mount_point_a_folder_would_be_on() {
        let at = |path: &str| mount_point_in(Path::new(path), ROOTS);
        assert_eq!(at("/Volumes/NAS/Films"), Some("/Volumes/NAS".into()));
        assert_eq!(at("/Volumes/NAS"), Some("/Volumes/NAS".into()));
        assert_eq!(at("/media/me/USB/TV"), Some("/media/me/USB".into()));
        assert_eq!(at("/media/me"), None, "not deep enough to be a disk");
        assert_eq!(at("/Volumes"), None);
        assert_eq!(at("/Users/me/Movies"), None);
        assert_eq!(at("/Volumesque/Films"), None);
    }

    #[test]
    fn a_disk_that_is_not_mounted_is_missing() {
        let mounted = |dir: &Path| dir == Path::new("/Volumes/NAS");
        let missing = |path: &str| missing_volume_in(Path::new(path), ROOTS, &mounted);
        assert_eq!(missing("/Volumes/NAS/Films"), None);
        assert_eq!(missing("/Volumes/USB/Staging"), Some("/Volumes/USB".into()));
        assert_eq!(missing("/Users/me/Staging"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_left_where_a_disk_was_is_not_a_mount_point() {
        let dir = tempfile::TempDir::new().unwrap();
        let left = dir.path().join("USB");
        assert!(!is_mount_point(&left), "not there at all");
        fs::create_dir(&left).unwrap();
        assert!(!is_mount_point(&left), "a plain folder on the same disk");
        // The system's devices are a file system of their own.
        assert!(is_mount_point(Path::new("/dev")));
    }

    #[test]
    fn free_space_is_measured_on_the_nearest_folder_there() {
        let dir = tempfile::TempDir::new().unwrap();
        assert!(free_for(&dir.path().join("not/made/yet")).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_never_readable_by_others() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("settings.json");
        write_atomic(&path, b"{}", Access::Private).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_keeps_its_permissions_when_asked() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("settings.conf");
        fs::write(&path, "x").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&path, b"y", Access::LikeExisting).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
