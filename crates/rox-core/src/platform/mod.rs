//! The only operating-system-specific code: finding MakeMKV, opening the tray
//! and spotting a rip MakeMKV carried on with after the app closed.

use std::path::{Path, PathBuf};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use tokio::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum EjectError {
    #[error("ejecting the tray is not implemented on this operating system yet")]
    Unsupported,
    #[error("could not run {tool}: {source}")]
    Spawn {
        tool: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("the drive refused to eject: {0}")]
    Refused(String),
}

/// File names `makemkvcon` goes by on this system.
fn makemkvcon_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["makemkvcon64.exe", "makemkvcon.exe"]
    } else {
        &["makemkvcon"]
    }
}

/// Standard install locations for `makemkvcon` on this system.
pub fn makemkvcon_install_locations() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if cfg!(target_os = "macos") {
        paths.push("/Applications/MakeMKV.app/Contents/MacOS/makemkvcon".into());
        if let Some(home) = std::env::var_os("HOME") {
            paths.push(
                PathBuf::from(home).join("Applications/MakeMKV.app/Contents/MacOS/makemkvcon"),
            );
        }
    } else if cfg!(windows) {
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(var) {
                for name in makemkvcon_names() {
                    paths.push(PathBuf::from(&base).join("MakeMKV").join(name));
                }
            }
        }
    } else {
        paths.push("/usr/bin/makemkvcon".into());
        paths.push("/usr/local/bin/makemkvcon".into());
    }
    paths
}

/// Locate `makemkvcon`: the explicit path if given, else the standard install
/// locations, else the `PATH`.
pub fn find_makemkvcon(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.is_file().then(|| path.to_owned());
    }
    makemkvcon_install_locations()
        .into_iter()
        .chain(search_path(makemkvcon_names()))
        .find(|p| p.is_file())
}

fn search_path(names: &[&str]) -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return Vec::new();
    };
    std::env::split_paths(&path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .collect()
}

/// A network share, as the address it is connected by and the folder it
/// shows up as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkShare {
    /// For example `smb://andy@nas/media`. Never holds a password.
    pub url: String,
    pub mount_point: PathBuf,
}

/// The connected network share `path` is on, if it is on one.
pub fn network_share_holding(path: &Path) -> Option<NetworkShare> {
    connected_shares()
        .into_iter()
        .filter(|share| path.starts_with(&share.mount_point))
        .max_by_key(|share| share.mount_point.as_os_str().len())
}

#[cfg(target_os = "macos")]
fn connected_shares() -> Vec<NetworkShare> {
    let Ok(output) = std::process::Command::new("/sbin/mount").output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(share_in_mount_line)
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn connected_shares() -> Vec<NetworkShare> {
    Vec::new()
}

/// Read one line of macOS's `mount`, such as
/// `//andy@nas/media on /Volumes/media (smbfs, nodev, nosuid, mounted by andy)`.
/// Only SMB and AFP shares, which can be connected again by address alone.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn share_in_mount_line(line: &str) -> Option<NetworkShare> {
    let (rest, options) = line.rsplit_once(" (")?;
    let scheme = match options.split([',', ')']).next()?.trim() {
        "smbfs" => "smb",
        "afpfs" => "afp",
        _ => return None,
    };
    let (source, mount_point) = rest.split_once(" on /")?;
    // A password is never listed, but make sure none is ever kept.
    let source = source.strip_prefix("//")?;
    let source = match source.split_once('@') {
        Some((user, host)) => format!("{}@{host}", user.split(':').next().unwrap_or(user)),
        None => source.to_owned(),
    };
    Some(NetworkShare {
        url: format!("{scheme}://{source}"),
        mount_point: PathBuf::from(format!("/{mount_point}")),
    })
}

/// Connect the share at `url` again, the way Finder's Connect to Server does:
/// with the password saved in the keychain, or by asking for it. True when
/// the system reports it connected. Gives up after a minute.
#[cfg(target_os = "macos")]
pub async fn connect_share(url: &str) -> bool {
    // The address goes inside an AppleScript string.
    let quoted = url.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!("mount volume \"{quoted}\"");
    let mut command = Command::new("/usr/bin/osascript");
    command
        .args(["-e", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let run = command.status();
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(60), run).await,
        Ok(Ok(status)) if status.success()
    )
}

#[cfg(not(target_os = "macos"))]
pub async fn connect_share(_url: &str) -> bool {
    false
}

/// Keeps the computer from going to sleep for as long as it is held. Sleep
/// part-way through a rip leaves a USB drive in a state MakeMKV may not
/// recover from. The screen may still turn off, and closing a laptop's lid
/// still puts it to sleep.
#[derive(Debug)]
pub struct KeepAwake {
    #[cfg(target_os = "macos")]
    caffeinate: std::process::Child,
}

impl KeepAwake {
    /// `None` where this isn't supported, or `caffeinate` couldn't start.
    #[cfg(target_os = "macos")]
    pub fn start() -> Option<Self> {
        // -i: no idle sleep; -s: no system sleep while on mains power; -w:
        // give up if this app ends without saying so (it crashed).
        std::process::Command::new("/usr/bin/caffeinate")
            .args(["-i", "-s", "-w", &std::process::id().to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()
            .map(|caffeinate| Self { caffeinate })
    }

    #[cfg(not(target_os = "macos"))]
    pub fn start() -> Option<Self> {
        None
    }
}

#[cfg(target_os = "macos")]
impl Drop for KeepAwake {
    fn drop(&mut self) {
        let _ = self.caffeinate.kill();
        let _ = self.caffeinate.wait();
    }
}

/// Open the drive tray, ejecting any disc.
///
/// `device` is the operating-system device of the drive when known (as
/// reported by MakeMKV); it is used to target the right drive or as a fallback.
pub async fn eject(device: Option<&str>) -> Result<(), EjectError> {
    eject_impl(device).await
}

#[cfg(target_os = "macos")]
async fn eject_impl(device: Option<&str>) -> Result<(), EjectError> {
    let first = run("drutil", &["tray", "eject"]).await;
    let Some(device) = device else {
        return first;
    };
    match first {
        Ok(()) => Ok(()),
        // MakeMKV reports the raw node (/dev/rdiskN); diskutil wants /dev/diskN.
        Err(_) => {
            run(
                "diskutil",
                &["eject", &device.replace("/dev/rdisk", "/dev/disk")],
            )
            .await
        }
    }
}

#[cfg(target_os = "linux")]
async fn eject_impl(device: Option<&str>) -> Result<(), EjectError> {
    match device {
        Some(device) => run("eject", &[device]).await,
        None => run("eject", &[]).await,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
async fn eject_impl(_device: Option<&str>) -> Result<(), EjectError> {
    Err(EjectError::Unsupported)
}

/// A mark that stays the same for as long as one disc sits in the drive
/// `device` (as reported by MakeMKV), read without waking the drive. `None`
/// when no disc is there, or where this cannot be told that cheaply.
///
/// On macOS the disc's device node appears when a disc goes in and goes when
/// it comes out, so the time it appeared marks that insertion.
#[cfg(target_os = "macos")]
pub fn disc_mark(device: &str) -> Option<String> {
    let appeared = std::fs::metadata(device).ok()?.modified().ok()?;
    let since = appeared.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{device}@{}", since.as_nanos()))
}

/// Elsewhere the node stays whether or not a disc is in the drive.
#[cfg(not(target_os = "macos"))]
pub fn disc_mark(_device: &str) -> Option<String> {
    None
}

/// Where the disc in the drive `device` (as reported by MakeMKV) is mounted,
/// so its files can be read. `None` when it is not mounted, as when Linux
/// has not been set up to mount discs by itself.
pub async fn disc_mount_point(device: &str) -> Option<PathBuf> {
    mount_point_impl(device).await
}

#[cfg(target_os = "macos")]
async fn mount_point_impl(device: &str) -> Option<PathBuf> {
    let output = Command::new("mount").output().await.ok()?;
    // MakeMKV reports the raw node (/dev/rdiskN); the mount table has /dev/diskN.
    let device = device.replace("/dev/rdisk", "/dev/disk");
    find_mount(&String::from_utf8_lossy(&output.stdout), &device)
}

#[cfg(target_os = "linux")]
async fn mount_point_impl(device: &str) -> Option<PathBuf> {
    let table = tokio::fs::read_to_string("/proc/self/mounts").await.ok()?;
    // A symlink such as /dev/cdrom names the same drive as /dev/sr0.
    let real = std::fs::canonicalize(device)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| device.to_owned());
    table.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let (source, target) = (fields.next()?, fields.next()?);
        (source == device || source == real).then(|| PathBuf::from(unescape_mount_path(target)))
    })
}

/// MakeMKV names a Windows drive by its letter (`D:`).
#[cfg(windows)]
async fn mount_point_impl(device: &str) -> Option<PathBuf> {
    let letter = device.trim().trim_end_matches('\\');
    let is_letter = letter.len() == 2
        && letter.ends_with(':')
        && letter
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic());
    is_letter.then(|| PathBuf::from(format!("{letter}\\")))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
async fn mount_point_impl(_device: &str) -> Option<PathBuf> {
    None
}

/// Find `device` in macOS's `mount` output, whose lines read
/// `/dev/disk5 on /Volumes/NAME (udf, local, read-only)`.
#[cfg(any(target_os = "macos", test))]
fn find_mount(table: &str, device: &str) -> Option<PathBuf> {
    table.lines().find_map(|line| {
        let (source, rest) = line.split_once(" on ")?;
        // A volume name may itself hold " (", so cut at the last one.
        let (target, _) = rest.rsplit_once(" (")?;
        (source == device).then(|| PathBuf::from(target))
    })
}

/// `/proc/mounts` writes spaces and some other characters as octal escapes.
#[cfg(any(target_os = "linux", test))]
fn unescape_mount_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && let Some(digits) = bytes.get(i + 1..i + 4)
            && let Ok(digits) = std::str::from_utf8(digits)
            && let Ok(code) = u8::from_str_radix(digits, 8)
        {
            out.push(code);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// True while a `makemkvcon` is writing into `dir`: one left running when the
/// app closed in the middle of a rip. Found by the folder in its arguments.
pub async fn makemkv_writing_into(dir: &Path) -> bool {
    writing_into_impl(dir).await
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn writing_into_impl(dir: &Path) -> bool {
    let Ok(output) = Command::new("ps")
        .args(["-A", "-ww", "-o", "args="])
        .output()
        .await
    else {
        return false;
    };
    // Each title is ripped into its own folder inside the job's: `<dir>/t00`.
    let inside = format!("{}/", dir.display());
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| runs_makemkvcon(line) && line.contains(&inside))
}

/// True when a process's command line starts MakeMKV's own program, rather
/// than merely mentioning it (as `grep makemkvcon` would).
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn runs_makemkvcon(command_line: &str) -> bool {
    // The program's path may hold spaces; its options start with " -".
    let program = command_line
        .split_once(" -")
        .map_or(command_line, |(program, _)| program)
        .trim_end();
    program.ends_with("/makemkvcon") || program == "makemkvcon"
}

// Not yet on Windows: the leftover rip is then judged as soon as the app opens.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
async fn writing_into_impl(_dir: &Path) -> bool {
    false
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
async fn run(tool: &'static str, args: &[&str]) -> Result<(), EjectError> {
    let output = Command::new(tool)
        .args(args)
        .output()
        .await
        .map_err(|source| EjectError::Spawn { tool, source })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = [stderr.trim(), stdout.trim()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("no details given")
        .to_owned();
    Err(EjectError::Refused(format!("{tool}: {detail}")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_network_share_is_read_from_the_mount_list() {
        let share = super::share_in_mount_line(
            "//andy@nas/media on /Volumes/media (smbfs, nodev, nosuid, mounted by andy)",
        )
        .unwrap();
        assert_eq!(share.url, "smb://andy@nas/media");
        assert_eq!(share.mount_point, std::path::Path::new("/Volumes/media"));

        // A name with a space: the address keeps its escape, the folder does not.
        let share = super::share_in_mount_line(
            "//guest:@nas.local/My%20Films on /Volumes/My Films (afpfs, nodev, nosuid)",
        )
        .unwrap();
        assert_eq!(share.url, "afp://guest@nas.local/My%20Films");
        assert_eq!(share.mount_point, std::path::Path::new("/Volumes/My Films"));

        for local in [
            "/dev/disk3s3s1 on / (apfs, sealed, local, read-only, journaled)",
            "/dev/disk4 on /Volumes/FOUR_LIONS (udf, local, nodev, nosuid, read-only, noowners)",
            "map auto_home on /System/Volumes/Data/home (autofs, automounted, nobrowse)",
        ] {
            assert_eq!(super::share_in_mount_line(local), None, "{local}");
        }
    }

    /// Connect a real share and read it back:
    /// `ROX_TEST_SHARE_URL=smb://me@nas/media cargo test -p rox-core a_real_share -- --ignored`
    #[tokio::test]
    #[ignore = "needs a reachable network share named by ROX_TEST_SHARE_URL"]
    async fn a_real_share_is_connected_and_recognised() {
        let url = std::env::var("ROX_TEST_SHARE_URL").expect("ROX_TEST_SHARE_URL");
        assert!(super::connect_share(&url).await, "the system refused {url}");
        let shares = super::connected_shares();
        assert!(shares.iter().any(|s| s.url == url), "{shares:?}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keeping_awake_holds_caffeinate_until_let_go() {
        let awake = super::KeepAwake::start().expect("caffeinate starts");
        let pid = awake.caffeinate.id();
        let running = |pid: u32| {
            std::process::Command::new("/bin/kill")
                .args(["-0", &pid.to_string()])
                .status()
                .is_ok_and(|s| s.success())
        };
        assert!(running(pid));
        drop(awake);
        assert!(!running(pid), "caffeinate ends with it");
    }

    #[test]
    fn disc_is_found_in_the_macos_mount_table() {
        use super::find_mount;
        let table = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
                     /dev/disk5 on /Volumes/BLACK ADDER (II) (udf, local, nodev, read-only)\n\
                     /dev/disk50 on /Volumes/OTHER (udf, local)\n";
        assert_eq!(
            find_mount(table, "/dev/disk5"),
            Some(std::path::PathBuf::from("/Volumes/BLACK ADDER (II)"))
        );
        assert_eq!(find_mount(table, "/dev/disk6"), None);
    }

    #[test]
    fn linux_mount_paths_are_unescaped() {
        use super::unescape_mount_path;
        assert_eq!(
            unescape_mount_path("/media/me/MY\\040DISC"),
            "/media/me/MY DISC"
        );
        assert_eq!(unescape_mount_path("/media/odd\\"), "/media/odd\\");
        assert_eq!(unescape_mount_path("/média/x"), "/média/x");
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn only_makemkvcon_itself_counts_as_a_leftover_rip() {
        use super::runs_makemkvcon;
        assert!(runs_makemkvcon(
            "/Applications/MakeMKV.app/Contents/MacOS/makemkvcon --robot --progress=-same \
             mkv disc:0 0 /Users/me/Staging/1-film/t00"
        ));
        assert!(runs_makemkvcon(
            "/opt/My Tools/makemkvcon -r mkv disc:0 0 /tmp/1-film/t00"
        ));
        assert!(!runs_makemkvcon("grep makemkvcon /tmp/1-film/"));
        assert!(!runs_makemkvcon("zsh -c ps -A | grep makemkvcon"));
        assert!(!runs_makemkvcon("/usr/bin/makemkvcon-helper --x"));
    }

    use super::*;

    #[test]
    fn explicit_path_must_exist() {
        assert_eq!(
            find_makemkvcon(Some(Path::new("/nonexistent/makemkvcon"))),
            None
        );
        let me = std::env::current_exe().unwrap();
        assert_eq!(find_makemkvcon(Some(&me)), Some(me));
    }

    #[test]
    fn install_locations_are_listed_for_this_system() {
        assert!(!makemkvcon_install_locations().is_empty());
    }
}
