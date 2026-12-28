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

/// How a folder standing where a disk would be mounted is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Each system has some of these, and the tests all of them.
#[allow(dead_code)]
enum RootKind {
    /// Only disks are mounted here, so a plain folder is one left behind on
    /// the system disk, and so is everything in it (`/Volumes` on macOS).
    DisksOnly,
    /// Disks are mounted here as they are plugged in, in a folder made for
    /// each (`/media/USER/NAME`). A folder that is there is used as it is;
    /// one that is not is not made on a plain folder standing in for a disk.
    Automount,
    /// Plain folders are made here as often as disks are mounted (`/mnt`):
    /// only a disk listed to be mounted there that is not, or nothing at all
    /// where the disk would be, counts as not connected.
    Mixed,
}

/// Where removable disks and network shares are mounted, and how many
/// folders down the mount point is: `/Volumes/NAME` on macOS, and
/// `/media/USER/NAME`, `/run/media/USER/NAME` or `/mnt/NAME` on Linux.
#[derive(Debug, Clone, Copy)]
struct MountRoot {
    dir: &'static str,
    depth: usize,
    kind: RootKind,
}

/// Where macOS mounts disks and shares.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MACOS_MOUNT_ROOTS: &[MountRoot] = &[MountRoot {
    dir: "/Volumes",
    depth: 1,
    kind: RootKind::DisksOnly,
}];

/// Where Linux mounts disks and shares.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const LINUX_MOUNT_ROOTS: &[MountRoot] = &[
    MountRoot {
        dir: "/run/media",
        depth: 2,
        kind: RootKind::Automount,
    },
    MountRoot {
        dir: "/media",
        depth: 2,
        kind: RootKind::Automount,
    },
    MountRoot {
        dir: "/mnt",
        depth: 1,
        kind: RootKind::Mixed,
    },
];

#[cfg(target_os = "macos")]
const MOUNT_ROOTS: &[MountRoot] = MACOS_MOUNT_ROOTS;
#[cfg(target_os = "linux")]
const MOUNT_ROOTS: &[MountRoot] = LINUX_MOUNT_ROOTS;
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const MOUNT_ROOTS: &[MountRoot] = &[];

/// What is known of the system's disks, so the rules can be tried on made-up ones.
struct Mounts<'a> {
    /// Whether something is at a path.
    there: &'a dyn Fn(&Path) -> bool,
    /// Whether a folder has a disk or share mounted on it.
    mounted: &'a dyn Fn(&Path) -> bool,
    /// Where disks are listed to be mounted when the system starts
    /// (`/etc/fstab` on Linux), mounted now or not.
    listed: &'a [PathBuf],
}

/// The mount point of the disk or share `path` is on, when that disk or
/// share is not connected: its folder is missing, or is a plain folder left
/// on the system disk. `None` when it is connected, or when `path` is not
/// somewhere disks are mounted. A folder on the system disk that the walk
/// up from `path` would reach instead is never the right place to measure
/// or to write.
pub fn missing_volume(path: &Path) -> Option<PathBuf> {
    let listed = listed_mount_points();
    missing_volume_in(
        path,
        MOUNT_ROOTS,
        &Mounts {
            there: &|path| fs::symlink_metadata(path).is_ok(),
            mounted: &is_mount_point,
            listed: &listed,
        },
    )
}

fn missing_volume_in(path: &Path, roots: &[MountRoot], mounts: &Mounts) -> Option<PathBuf> {
    let (root, point) = mount_point_in(path, roots)?;
    match root.kind {
        RootKind::DisksOnly => (!(mounts.mounted)(&point)).then_some(point),
        // A folder that is there is never "not connected" for where it is.
        RootKind::Automount => {
            (!(mounts.there)(path) && !(mounts.mounted)(&point)).then_some(point)
        }
        RootKind::Mixed => {
            // The deepest disk listed to be mounted at `path` or above it.
            // Looked at first: when it is not mounted, the folder it would
            // be mounted on is still there, empty, on the system disk, and
            // so may be `path` itself or a folder left inside it.
            let listed = mounts
                .listed
                .iter()
                .filter(|listed| path.starts_with(listed) && listed.starts_with(root.dir))
                .max_by_key(|listed| listed.components().count());
            match listed {
                Some(listed) if !(mounts.mounted)(listed) => Some(listed.clone()),
                _ if (mounts.there)(path) => None,
                _ => (!(mounts.there)(&point)).then_some(point),
            }
        }
    }
}

/// The folder `depth` levels under one of `roots` that `path` is inside,
/// and that root.
fn mount_point_in(path: &Path, roots: &[MountRoot]) -> Option<(MountRoot, PathBuf)> {
    use std::path::Component;
    roots.iter().find_map(|&root| {
        let rest = path.strip_prefix(root.dir).ok()?;
        let names: Vec<_> = rest
            .components()
            .take(root.depth)
            .map(|part| match part {
                Component::Normal(name) => Some(name),
                _ => None,
            })
            .collect::<Option<_>>()?;
        (names.len() == root.depth).then(|| {
            let point = names.iter().fold(PathBuf::from(root.dir), |p, n| p.join(n));
            (root, point)
        })
    })
}

/// True for a folder disks are mounted inside, rather than one a disk is
/// mounted on: `/Volumes`, `/mnt`, `/media`, `/media/USER`, `/run/media`
/// or `/run/media/USER`. A folder made in one is not on any disk there.
pub fn holds_mount_points(dir: &Path) -> bool {
    holds_mount_points_in(dir, MOUNT_ROOTS)
}

fn holds_mount_points_in(dir: &Path, roots: &[MountRoot]) -> bool {
    roots.iter().any(|root| {
        dir.strip_prefix(root.dir)
            .is_ok_and(|rest| rest.components().count() < root.depth)
    })
}

/// How a folder is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// A folder is there.
    Folder,
    /// Something other than a folder is there.
    NotAFolder,
    /// Nothing is there yet.
    Absent,
    /// It is on a disk or share that is not connected, or that dropped while
    /// still mounted: the mount point it would be under.
    NotConnected(PathBuf),
}

/// Whether `path` is a folder, and if it is not, whether it simply isn't
/// there yet or is on a disk or share that isn't connected. A share that
/// dropped while still mounted fails to be looked at (it times out, or
/// says it isn't connected) rather than saying nothing is there.
pub fn reach(path: &Path) -> Reach {
    if let Some(volume) = missing_volume(path) {
        return Reach::NotConnected(volume);
    }
    reach_from(
        fs::metadata(path).map(|meta| meta.is_dir()),
        mount_point_in(path, MOUNT_ROOTS).map(|(_, point)| point),
    )
}

/// [`reach`], from looking at the path (whether it is a folder) and the
/// mount point of the disk or share it is on, if it is on one.
fn reach_from(looked: io::Result<bool>, volume: Option<PathBuf>) -> Reach {
    match looked {
        Ok(true) => Reach::Folder,
        Ok(false) => Reach::NotAFolder,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Reach::Absent
        }
        // Timed out, an input or output error, not connected, the host down,
        // or permission refused by a stale mount.
        Err(_) => match volume {
            Some(volume) => Reach::NotConnected(volume),
            None => Reach::Absent,
        },
    }
}

/// True when `dir` is a folder on a different disk from the folder above
/// it, or a link to a folder (macOS links the system disk's own name in
/// `/Volumes` to `/`).
#[cfg(all(unix, not(target_os = "linux")))]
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

/// True when `dir` is listed as mounted in `/proc/self/mountinfo`, or, if
/// that cannot be read, is on a different disk from the folder above it.
#[cfg(target_os = "linux")]
fn is_mount_point(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    if let Ok(table) = fs::read_to_string("/proc/self/mountinfo") {
        let dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
        return mounted_in_mountinfo(&table, &dir);
    }
    match (fs::metadata(dir), dir.parent().map(fs::metadata)) {
        (Ok(own), Some(Ok(above))) => own.is_dir() && above.dev() != own.dev(),
        (Ok(own), _) => own.is_dir(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn is_mount_point(dir: &Path) -> bool {
    dir.is_dir()
}

/// Where `/etc/fstab` says disks are mounted.
#[cfg(target_os = "linux")]
fn listed_mount_points() -> Vec<PathBuf> {
    fs::read_to_string("/etc/fstab")
        .map(|table| listed_in_fstab(&table))
        .unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
fn listed_mount_points() -> Vec<PathBuf> {
    Vec::new()
}

/// The mount points an `/etc/fstab` lists (not `swap` and the like, which
/// are not paths).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn listed_in_fstab(table: &str) -> Vec<PathBuf> {
    mount_points_in(table, 1)
        .filter(|point| point.is_absolute())
        .collect()
}

/// True when `/proc/self/mountinfo`'s `table` has something mounted on `dir`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn mounted_in_mountinfo(table: &str, dir: &Path) -> bool {
    // Its fifth column is the mount point.
    mount_points_in(table, 4).any(|point| point == dir)
}

/// The paths in column `column` (from 0) of a mount table such as
/// `/etc/fstab` or `/proc/self/mountinfo`, with spaces and the like
/// written as `\040` read back.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn mount_points_in(table: &str, column: usize) -> impl Iterator<Item = PathBuf> + '_ {
    table
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(move |line| line.split_whitespace().nth(column))
        .map(|field| PathBuf::from(unescape_octal(field)))
}

/// `\040` and the like, as mount tables write characters that would split
/// a line, read back as the characters.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn unescape_octal(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes
            .get(i + 1..i + 4)
            .filter(|digits| bytes[i] == b'\\' && digits.iter().all(|d| (b'0'..=b'7').contains(d)));
        match octal {
            Some(digits) => {
                let value = digits.iter().fold(0u32, |n, d| n * 8 + u32::from(d - b'0'));
                out.push(u8::try_from(value).unwrap_or(b'?'));
                i += 4;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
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

    const ROOTS: &[MountRoot] = &[
        MountRoot {
            dir: "/Volumes",
            depth: 1,
            kind: RootKind::DisksOnly,
        },
        MountRoot {
            dir: "/media",
            depth: 2,
            kind: RootKind::Automount,
        },
        MountRoot {
            dir: "/mnt",
            depth: 1,
            kind: RootKind::Mixed,
        },
    ];

    /// A made-up system: these paths are there, and these are mounted.
    fn missing_on(
        path: &str,
        there: &[&str],
        mounted: &[&str],
        listed: &[&str],
    ) -> Option<PathBuf> {
        let listed: Vec<PathBuf> = listed.iter().map(PathBuf::from).collect();
        // Everything above a path that is there is there too.
        let there_fn = |p: &Path| there.iter().any(|t| Path::new(t).starts_with(p));
        let mounted_fn = |p: &Path| mounted.iter().any(|m| Path::new(m) == p);
        missing_volume_in(
            Path::new(path),
            ROOTS,
            &Mounts {
                there: &there_fn,
                mounted: &mounted_fn,
                listed: &listed,
            },
        )
    }

    #[test]
    fn finds_the_mount_point_a_folder_would_be_on() {
        let at = |path: &str| mount_point_in(Path::new(path), ROOTS).map(|(_, point)| point);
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
        let missing =
            |path: &str| missing_on(path, &["/Volumes/NAS/Films"], &["/Volumes/NAS"], &[]);
        assert_eq!(missing("/Volumes/NAS/Films"), None);
        assert_eq!(missing("/Volumes/USB/Staging"), Some("/Volumes/USB".into()));
        assert_eq!(missing("/Users/me/Staging"), None);
    }

    #[test]
    fn a_plain_folder_in_volumes_is_left_behind_even_with_folders_in_it() {
        let there = ["/Volumes/USB/Staging"];
        assert_eq!(
            missing_on("/Volumes/USB/Staging", &there, &[], &[]),
            Some("/Volumes/USB".into())
        );
    }

    #[test]
    fn a_plain_folder_under_mnt_is_a_folder_like_any_other() {
        // `/mnt/storage` made by hand, on the system disk.
        let there = ["/mnt/storage", "/mnt/nas/films"];
        assert_eq!(missing_on("/mnt/storage", &there, &[], &[]), None);
        assert_eq!(
            missing_on("/mnt/storage/films", &there, &[], &[]),
            None,
            "to be made"
        );
        // `/mnt/nas` is a plain folder, with the films folder in it.
        assert_eq!(missing_on("/mnt/nas/films", &there, &[], &[]), None);
        // Nothing at all where the disk would be.
        assert_eq!(
            missing_on("/mnt/usb/films", &there, &[], &[]),
            Some("/mnt/usb".into())
        );
    }

    #[test]
    fn a_share_mounted_deeper_under_mnt_is_found_by_its_listing() {
        let there = ["/mnt/nas/share"];
        let listed = ["/", "/mnt/nas/share"];
        // Mounted: the films folder on it is connected, or to be made there.
        let mounted = ["/mnt/nas/share"];
        assert_eq!(
            missing_on(
                "/mnt/nas/share/films",
                &["/mnt/nas/share/films"],
                &mounted,
                &listed
            ),
            None
        );
        assert_eq!(
            missing_on("/mnt/nas/share/films", &there, &mounted, &listed),
            None
        );
        // Not mounted: only its empty folder is there, which is not the share.
        assert_eq!(
            missing_on("/mnt/nas/share/films", &there, &[], &listed),
            Some("/mnt/nas/share".into())
        );
    }

    #[test]
    fn a_listed_disk_under_mnt_that_is_not_mounted_is_not_connected_though_its_folder_is_there() {
        // The films folder is the share's mount point itself: `/mnt/nas`.
        let listed = ["/", "/mnt/nas", "/mnt/scratch"];
        let there = ["/mnt/nas", "/mnt/scratch/rox"];
        assert_eq!(
            missing_on("/mnt/nas", &there, &[], &listed),
            Some("/mnt/nas".into())
        );
        // Staging in a folder left inside the empty mount folder.
        assert_eq!(
            missing_on("/mnt/scratch/rox", &there, &[], &listed),
            Some("/mnt/scratch".into())
        );
        // Mounted, they are folders like any other.
        let mounted = ["/mnt/nas", "/mnt/scratch"];
        assert_eq!(missing_on("/mnt/nas", &there, &mounted, &listed), None);
        assert_eq!(
            missing_on("/mnt/scratch/rox", &there, &mounted, &listed),
            None
        );
        // A plain folder under /mnt that isn't listed stays a folder.
        assert_eq!(
            missing_on("/mnt/storage", &["/mnt/storage"], &[], &listed),
            None
        );
    }

    /// A made-up Linux system, read from its `/etc/fstab` and
    /// `/proc/self/mountinfo` as the real one is.
    #[cfg(unix)]
    fn missing_on_linux(
        path: &str,
        there: &[&str],
        fstab: &str,
        mountinfo: &str,
    ) -> Option<PathBuf> {
        let listed = listed_in_fstab(fstab);
        let there_fn = |p: &Path| there.iter().any(|t| Path::new(t).starts_with(p));
        let mounted_fn = |p: &Path| mounted_in_mountinfo(mountinfo, p);
        missing_volume_in(
            Path::new(path),
            LINUX_MOUNT_ROOTS,
            &Mounts {
                there: &there_fn,
                mounted: &mounted_fn,
                listed: &listed,
            },
        )
    }

    #[cfg(unix)]
    const FSTAB: &str = "\
# <file system> <mount point> <type> <options> <dump> <pass>
UUID=1111 / ext4 errors=remount-ro 0 1
UUID=2222 none swap sw 0 0
//nas/films /mnt/nas cifs credentials=/root/.nas,_netdev,nofail 0 0
UUID=3333 /mnt/scratch ext4 defaults,nofail 0 2
//nas/tv /mnt/My\\040TV cifs _netdev,nofail 0 0
";

    #[cfg(unix)]
    const MOUNTINFO_ROOT_ONLY: &str = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw,errors=remount-ro
23 22 0:5 / /proc rw,nosuid,nodev,noexec,relatime shared:12 - proc proc rw
";

    #[cfg(unix)]
    const MOUNTINFO_ALL: &str = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw,errors=remount-ro
23 22 0:5 / /proc rw,nosuid,nodev,noexec,relatime shared:12 - proc proc rw
41 22 0:40 / /mnt/nas rw,relatime shared:30 - cifs //nas/films rw,vers=3.1.1
42 22 8:17 / /mnt/scratch rw,relatime shared:31 - ext4 /dev/sdb1 rw
43 22 0:41 / /mnt/My\\040TV rw,relatime shared:32 - cifs //nas/tv rw,vers=3.1.1
";

    // Linux paths: on Windows "/mnt/nas" is not an absolute path.
    #[test]
    #[cfg(unix)]
    fn linux_reads_which_listed_disks_are_mounted_from_its_tables() {
        let there = ["/mnt/nas", "/mnt/scratch/rox", "/mnt/My TV", "/mnt/storage"];
        let missing =
            |path: &str, mountinfo: &str| missing_on_linux(path, &there, FSTAB, mountinfo);
        // Nothing but the system disk is mounted: the empty mount folders
        // are not the films, staging or TV folders.
        assert_eq!(
            missing("/mnt/nas", MOUNTINFO_ROOT_ONLY),
            Some("/mnt/nas".into())
        );
        assert_eq!(
            missing("/mnt/nas/Films", MOUNTINFO_ROOT_ONLY),
            Some("/mnt/nas".into())
        );
        assert_eq!(
            missing("/mnt/scratch/rox", MOUNTINFO_ROOT_ONLY),
            Some("/mnt/scratch".into())
        );
        assert_eq!(
            missing("/mnt/My TV", MOUNTINFO_ROOT_ONLY),
            Some("/mnt/My TV".into())
        );
        // A folder made by hand under /mnt is one like any other.
        assert_eq!(missing("/mnt/storage", MOUNTINFO_ROOT_ONLY), None);
        assert_eq!(missing("/mnt/storage/films", MOUNTINFO_ROOT_ONLY), None);
        // Everything mounted.
        for path in [
            "/mnt/nas",
            "/mnt/nas/Films",
            "/mnt/scratch/rox",
            "/mnt/My TV",
        ] {
            assert_eq!(missing(path, MOUNTINFO_ALL), None, "{path}");
        }
        // Under /media a folder that is there is used as it is.
        assert_eq!(
            missing_on_linux(
                "/media/me/USB/Films",
                &["/media/me/USB/Films"],
                FSTAB,
                MOUNTINFO_ROOT_ONLY
            ),
            None
        );
        assert_eq!(
            missing_on_linux("/run/media/me/USB/Films", &[], FSTAB, MOUNTINFO_ROOT_ONLY),
            Some("/run/media/me/USB".into())
        );
    }

    // Linux paths: on Windows "/mnt/nas" is not an absolute path.
    #[test]
    #[cfg(unix)]
    fn fstab_lists_only_paths() {
        assert_eq!(
            listed_in_fstab(FSTAB),
            [
                PathBuf::from("/"),
                PathBuf::from("/mnt/nas"),
                PathBuf::from("/mnt/scratch"),
                PathBuf::from("/mnt/My TV"),
            ]
        );
        assert!(mounted_in_mountinfo(MOUNTINFO_ALL, Path::new("/mnt/My TV")));
        assert!(!mounted_in_mountinfo(MOUNTINFO_ALL, Path::new("/mnt")));
        assert!(!mounted_in_mountinfo(
            MOUNTINFO_ROOT_ONLY,
            Path::new("/mnt/nas")
        ));
    }

    #[test]
    fn a_folder_that_is_there_under_media_is_used_as_it_is() {
        let there = ["/media/me/USB/Films"];
        assert_eq!(missing_on("/media/me/USB/Films", &there, &[], &[]), None);
        // Not made on a folder standing in for a disk that isn't plugged in.
        assert_eq!(
            missing_on("/media/me/USB/TV", &there, &[], &[]),
            Some("/media/me/USB".into())
        );
        assert_eq!(
            missing_on("/media/me/USB/TV", &there, &["/media/me/USB"], &[]),
            None
        );
    }

    #[test]
    fn folders_that_hold_mount_points_are_told_apart() {
        let holds = |dir: &str| holds_mount_points_in(Path::new(dir), ROOTS);
        assert!(holds("/Volumes"));
        assert!(holds("/mnt"));
        assert!(holds("/media"));
        assert!(holds("/media/me"));
        assert!(!holds("/Volumes/Movies"));
        assert!(!holds("/media/me/USB"));
        assert!(!holds("/Users/me"));
    }

    #[test]
    fn a_share_that_dropped_while_mounted_is_not_connected() {
        use io::ErrorKind;
        let nas = || Some(PathBuf::from("/Volumes/NAS"));
        let failed = |kind: ErrorKind| Err(io::Error::from(kind));
        assert_eq!(reach_from(Ok(true), nas()), Reach::Folder);
        assert_eq!(reach_from(Ok(false), nas()), Reach::NotAFolder);
        assert_eq!(
            reach_from(failed(ErrorKind::NotFound), nas()),
            Reach::Absent
        );
        for kind in [
            ErrorKind::TimedOut,
            ErrorKind::NotConnected,
            ErrorKind::HostUnreachable,
            ErrorKind::PermissionDenied,
            ErrorKind::Other,
        ] {
            assert_eq!(
                reach_from(failed(kind), nas()),
                Reach::NotConnected("/Volumes/NAS".into()),
                "{kind:?}"
            );
        }
        // EIO, as a dropped SMB share gives.
        assert_eq!(
            reach_from(Err(io::Error::from_raw_os_error(5)), nas()),
            Reach::NotConnected("/Volumes/NAS".into())
        );
        // On the system disk, a folder that can't be looked at is not a share.
        assert_eq!(
            reach_from(failed(ErrorKind::PermissionDenied), None),
            Reach::Absent
        );
    }

    #[test]
    fn mount_tables_are_read_with_their_escapes() {
        let fstab = "# a comment\nUUID=1 / ext4 defaults 0 1\n//nas/films /mnt/nas/My\\040Films cifs _netdev 0 0\n";
        let points: Vec<PathBuf> = mount_points_in(fstab, 1).collect();
        assert_eq!(
            points,
            [PathBuf::from("/"), PathBuf::from("/mnt/nas/My Films")]
        );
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
