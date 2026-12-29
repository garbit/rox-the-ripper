//! The only operating-system-specific code: finding MakeMKV, opening the tray
//! and spotting a rip MakeMKV carried on with after the app closed.

use std::path::{Path, PathBuf};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use tokio::process::Command;

#[cfg(windows)]
mod windows;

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

/// Locate `makemkvcon`: the explicit path if given, else the standard
/// install locations, else the `PATH`. A saved path that is a file this
/// system can run is used as it is, whatever it is called (a versioned
/// `makemkvcon-1.17.7`, or a wrapper script, saved before the name checks
/// of [`makemkvcon_in`] were made); anything else, such as MakeMKV.app, goes
/// through [`makemkvcon_in`]. A chosen path that cannot be used gives
/// nothing: another copy is never put in its place without the owner saying
/// so.
pub fn find_makemkvcon(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        if runnable(path) {
            return Some(path.to_owned());
        }
        return makemkvcon_in(path).ok();
    }
    makemkvcon_install_locations()
        .into_iter()
        .chain(search_path(makemkvcon_names()))
        .find(|p| runnable(p))
}

/// Why something chosen as MakeMKV cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChosenMakemkv {
    #[error("Nothing is at {} any more.", .0.display())]
    Missing(PathBuf),
    #[error("{}", not_makemkv_text())]
    NotMakemkv,
    #[error("The MakeMKV at {} can't be run. Install MakeMKV again, or choose another copy.", .0.display())]
    NotRunnable(PathBuf),
}

fn not_makemkv_text() -> &'static str {
    if cfg!(target_os = "macos") {
        "That isn't MakeMKV. Choose MakeMKV.app, or the makemkvcon program inside it."
    } else if cfg!(windows) {
        "That isn't MakeMKV. Choose makemkvcon64.exe in the folder MakeMKV is installed in."
    } else {
        "That isn't MakeMKV. Choose the makemkvcon program."
    }
}

/// The `makemkvcon` to use for `picked`: the program itself; MakeMKV.app,
/// or a folder MakeMKV is installed in, for the one inside; or MakeMKV's
/// own window program, for the `makemkvcon` beside it. Refused unless it
/// is a `makemkvcon` this system can run.
pub fn makemkvcon_in(picked: &Path) -> Result<PathBuf, ChosenMakemkv> {
    let named_so = |path: &Path, names: &[&str]| {
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| names.iter().any(|name| n.eq_ignore_ascii_case(name)))
    };
    let inside = |dir: &Path| {
        std::iter::once(dir.join("Contents/MacOS/makemkvcon"))
            .chain(makemkvcon_names().iter().map(|name| dir.join(name)))
            .find(|p| p.is_file())
    };
    let program = if picked.is_dir() {
        inside(picked).ok_or(ChosenMakemkv::NotMakemkv)?
    } else if !picked.exists() {
        return Err(ChosenMakemkv::Missing(picked.to_owned()));
    } else if named_so(picked, makemkvcon_names()) {
        picked.to_owned()
    } else if named_so(
        picked,
        &["MakeMKV", "makemkv", "makemkv.exe", "makemkv64.exe"],
    ) {
        // MakeMKV's window program: its command-line twin sits beside it.
        picked
            .parent()
            .and_then(inside)
            .ok_or(ChosenMakemkv::NotMakemkv)?
    } else {
        return Err(ChosenMakemkv::NotMakemkv);
    };
    if runnable(&program) {
        Ok(program)
    } else {
        Err(ChosenMakemkv::NotRunnable(program))
    }
}

/// Whether `path` is a file this system would run.
fn runnable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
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
    /// For example `smb://me@nas/media`. Never holds a password.
    pub url: String,
    pub mount_point: PathBuf,
}

/// Of `shares`, the one `path` is on: the most deeply mounted, when one share
/// is mounted inside another.
pub fn share_holding<'a>(shares: &'a [NetworkShare], path: &Path) -> Option<&'a NetworkShare> {
    shares
        .iter()
        .filter(|share| path.starts_with(&share.mount_point))
        .max_by_key(|share| share.mount_point.as_os_str().len())
}

/// Every network share connected right now. Blocking: it asks the system.
#[cfg(target_os = "macos")]
pub fn connected_shares() -> Vec<NetworkShare> {
    let Ok(output) = std::process::Command::new("/sbin/mount").output() else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(share_in_mount_line)
        .collect()
}

#[cfg(not(target_os = "macos"))]
pub fn connected_shares() -> Vec<NetworkShare> {
    Vec::new()
}

/// Read one line of macOS's `mount`, such as
/// `//me@nas/media on /Volumes/media (smbfs, nodev, nosuid, mounted by me)`.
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

/// How an attempt to bring a share back ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareOutcome {
    /// Connected where it was before.
    Connected,
    /// Its server did not answer; nothing was asked of the system.
    Unreachable,
    /// The server is there, but the share could not be put back in place:
    /// the system refused (a password it does not have, say), or the old
    /// mount is in the way. Trying again unasked would only repeat it.
    Refused,
}

/// The server and port in a share's address: `smb://me@nas/media` is
/// `("nas", 445)`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn share_server(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let port = match scheme {
        "smb" => 445,
        "afp" => 548,
        _ => return None,
    };
    let authority = rest.split('/').next()?;
    let host = authority.rsplit('@').next()?;
    let (host, port) = match host.rsplit_once(':') {
        Some((host, given)) if !host.contains(']') => (host, given.parse().ok()?),
        _ => (host, port),
    };
    (!host.is_empty()).then(|| (host.to_owned(), port))
}

/// True when the share's server accepts a connection within a few seconds.
/// Asks nothing of the user, unlike connecting the share itself.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
async fn share_server_answers(url: &str) -> bool {
    let Some((host, port)) = share_server(url) else {
        return false;
    };
    let connect = tokio::net::TcpStream::connect((host.as_str(), port));
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(4), connect).await,
        Ok(Ok(_))
    )
}

/// True when the folder can be listed. A share whose server has gone can
/// leave its folder behind, failing or hanging on every read; a hang counts
/// as unreadable.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
async fn folder_answers(dir: &Path) -> bool {
    let dir = dir.to_owned();
    let listing = tokio::task::spawn_blocking(move || std::fs::read_dir(&dir).is_ok());
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(10), listing).await,
        Ok(Ok(true))
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
async fn shares_now() -> Vec<NetworkShare> {
    tokio::task::spawn_blocking(connected_shares)
        .await
        .unwrap_or_default()
}

/// Bring `share` back where it was mounted.
///
/// With `ask` false nothing is put on screen unless the server is there to
/// answer: a server that is switched off is found out quietly first. (If it
/// answers but the keychain has no password for it, the system will still
/// ask; the caller should not repeat that unasked.) With `ask` true the
/// system is asked straight away, as a person pressing a button expects.
///
/// A mount that is still listed but no longer answers is taken down first,
/// and a share the system puts somewhere else (`/Volumes/media-1`, when
/// something is in the way) is taken down again and counted as refused, so
/// extra copies do not pile up.
#[cfg(target_os = "macos")]
pub async fn restore_share(share: &NetworkShare, ask: bool) -> ShareOutcome {
    let listed = shares_now()
        .await
        .into_iter()
        .any(|s| s.mount_point == share.mount_point);
    if listed {
        if folder_answers(&share.mount_point).await {
            // Already connected: whatever is wrong, connecting is not the cure.
            return ShareOutcome::Connected;
        }
        if !unmount(&share.mount_point, true).await {
            return ShareOutcome::Refused;
        }
    }
    if !ask && !share_server_answers(&share.url).await {
        return ShareOutcome::Unreachable;
    }
    if !connect_share(&share.url).await {
        return ShareOutcome::Refused;
    }
    let landed: Vec<NetworkShare> = shares_now()
        .await
        .into_iter()
        .filter(|s| s.url == share.url)
        .collect();
    if landed.iter().any(|s| s.mount_point == share.mount_point) {
        return ShareOutcome::Connected;
    }
    for stray in landed {
        unmount(&stray.mount_point, false).await;
    }
    ShareOutcome::Refused
}

#[cfg(not(target_os = "macos"))]
pub async fn restore_share(_share: &NetworkShare, _ask: bool) -> ShareOutcome {
    ShareOutcome::Refused
}

/// Take a share down. `force` is for one whose server has gone.
#[cfg(target_os = "macos")]
async fn unmount(mount_point: &Path, force: bool) -> bool {
    let mut command = Command::new("/usr/sbin/diskutil");
    command.arg("unmount");
    if force {
        command.arg("force");
    }
    command
        .arg(mount_point)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(30), command.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

/// Connect the share at `url` again, the way Finder's Connect to Server does:
/// with the password saved in the keychain, or by asking for it. True when
/// the system reports it connected. Gives up after a minute.
#[cfg(target_os = "macos")]
async fn connect_share(url: &str) -> bool {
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

impl Drop for KeepAwake {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        {
            let _ = self.caffeinate.kill();
            let _ = self.caffeinate.wait();
        }
    }
}

/// Open the drive tray, ejecting any disc.
///
/// `device` is the operating-system device of the drive when known (as
/// reported by MakeMKV); it is used to target the right drive or as a fallback.
pub async fn eject(device: Option<&str>) -> Result<(), EjectError> {
    eject_impl(device).await
}

/// Whether [`eject`] with no device named reaches every drive connected, a
/// drive reading a disc among them. On macOS `drutil` does.
pub const UNNAMED_EJECT_REACHES_EVERY_DRIVE: bool = cfg!(target_os = "macos");

#[cfg(target_os = "macos")]
async fn eject_impl(device: Option<&str>) -> Result<(), EjectError> {
    // Without a drive named, `drutil` acts on every drive connected: with
    // two, finishing one disc would ask the other drive, perhaps mid-rip, to
    // eject as well. So the drive is always named when it is known.
    let Some(device) = device else {
        return run("drutil", &["tray", "eject"]).await;
    };
    // MakeMKV reports the raw node (/dev/rdiskN); the system uses /dev/diskN.
    let device = device.replace("/dev/rdisk", "/dev/disk");
    let first = match drutil_number(&device).await {
        Some(number) => run("drutil", &["-drive", &number.to_string(), "tray", "eject"]).await,
        None => Err(EjectError::Refused(
            "drutil: the drive was not found".to_owned(),
        )),
    };
    match first {
        Ok(()) => Ok(()),
        Err(_) => run("diskutil", &["eject", &device]).await,
    }
}

/// The number `drutil` knows the drive holding the disc `device` by.
#[cfg(target_os = "macos")]
async fn drutil_number(device: &str) -> Option<usize> {
    let output = Command::new("drutil").arg("status").output().await.ok()?;
    drive_number_in(&String::from_utf8_lossy(&output.stdout), device)
}

/// From `drutil status`, which lists each drive in turn (numbered from 1)
/// under a `Vendor` heading, with `Name: /dev/diskN` when a disc is in it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn drive_number_in(status: &str, device: &str) -> Option<usize> {
    let mut number = 0;
    for line in status.lines() {
        if line.trim_start().starts_with("Vendor") {
            number += 1;
        }
        let named = line
            .split_once("Name:")
            .is_some_and(|(_, name)| name.trim() == device);
        if named && number > 0 {
            return Some(number);
        }
    }
    None
}

#[cfg(target_os = "linux")]
async fn eject_impl(device: Option<&str>) -> Result<(), EjectError> {
    match device {
        Some(device) => run("eject", &[device]).await,
        None => run("eject", &[]).await,
    }
}

#[cfg(windows)]
async fn eject_impl(device: Option<&str>) -> Result<(), EjectError> {
    let named = match device {
        Some(device) => Some(drive_letter(device).ok_or_else(|| {
            EjectError::Refused(format!("{device} is not the letter of a drive"))
        })?),
        None => None,
    };
    // The drive answers once its tray has moved, which takes seconds.
    let asked = tokio::task::spawn_blocking(move || match named {
        Some(letter) => windows::open_tray(letter),
        None => windows::open_only_tray(),
    });
    asked
        .await
        .unwrap_or_else(|stopped| Err(stopped.to_string()))
        .map_err(EjectError::Refused)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
async fn eject_impl(_device: Option<&str>) -> Result<(), EjectError> {
    Err(EjectError::Unsupported)
}

/// The letter in the name MakeMKV gives a Windows drive: `D:`, which is also
/// taken as `D:\` or `\\.\D:`.
#[cfg(any(windows, test))]
fn drive_letter(device: &str) -> Option<char> {
    let name = device.trim();
    let name = name.strip_prefix(r"\\.\").unwrap_or(name);
    let name = name.strip_suffix('\\').unwrap_or(name);
    let mut letters = name.chars();
    match (letters.next(), letters.next(), letters.next()) {
        (Some(letter), Some(':'), None) if letter.is_ascii_alphabetic() => {
            Some(letter.to_ascii_uppercase())
        }
        _ => None,
    }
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

/// What the operating system knows of the optical drives connected and the
/// discs it has finished loading, as a string that changes when either does.
/// Read from the system's own records without sending the drives anything.
/// `None` where this cannot be told.
///
/// Asking MakeMKV instead opens each drive and reads from it. Some drives
/// (an LG BU40N, for one) give up loading a disc that is asked about while
/// it spins up, and eject it.
#[cfg(target_os = "macos")]
pub async fn optical_view() -> Option<String> {
    let drives = ioreg_ids("IOSCSIPeripheralDeviceType05").await?;
    let discs = [
        ioreg_ids("IOCDMedia").await?,
        ioreg_ids("IODVDMedia").await?,
        ioreg_ids("IOBDMedia").await?,
    ];
    Some(format!("drives {drives}; discs {}", discs.join(" ")))
}

#[cfg(not(target_os = "macos"))]
pub async fn optical_view() -> Option<String> {
    None
}

/// The part of an [`optical_view`] that names the drives connected, whatever
/// discs are in them: it changes when a drive is plugged in or taken away.
pub fn drives_in_view(view: &str) -> &str {
    view.split_once("; discs")
        .map_or(view, |(drives, _)| drives)
}

/// The registry ids of the I/O registry entries of `class`, space-separated.
#[cfg(target_os = "macos")]
async fn ioreg_ids(class: &str) -> Option<String> {
    let output = Command::new("ioreg")
        .args(["-r", "-d1", "-w0", "-c", class])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(registry_ids(&String::from_utf8_lossy(&output.stdout)))
}

/// The `id 0x…` of each entry in `ioreg` output, leaving out the counts on
/// the same line that change from one look to the next.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn registry_ids(listing: &str) -> String {
    let ids: Vec<&str> = listing
        .lines()
        .filter(|line| line.trim_start().starts_with("+-o"))
        .filter_map(|line| {
            let rest = &line[line.find(", id ")? + 5..];
            Some(rest.split(',').next().unwrap_or(rest))
        })
        .collect();
    ids.join(" ")
}

/// An optical drive as the system's own records show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpticalDrive {
    /// The drive's registry id, which it keeps for as long as it stays
    /// connected, whatever discs come and go.
    pub id: String,
    /// The disc it has finished loading, if any.
    pub disc: Option<OpticalDisc>,
    /// The registry id of a disc it has begun to load that has no device
    /// node yet. The system's view counts the disc already, so a look that
    /// lands in between must not take the drive to be empty.
    pub loading: Option<String>,
}

/// A disc the system has finished loading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpticalDisc {
    /// The registry id of this loading of the disc: the same disc put in
    /// again gets a new one.
    pub id: String,
    /// Its raw device node, as MakeMKV names it (`/dev/rdiskN`).
    pub device: String,
}

/// Each optical drive connected and the disc the system has finished loading
/// in it, read from the system's own records without sending the drives
/// anything. `None` where this cannot be told.
///
/// This is what lets a disc be started on without first asking MakeMKV to
/// list the drives, which opens every drive and takes about a minute while
/// another drive is ripping.
#[cfg(target_os = "macos")]
pub async fn optical_drives() -> Option<Vec<OpticalDrive>> {
    let output = Command::new("ioreg")
        .args(["-r", "-l", "-w0", "-c", "IOSCSIPeripheralDeviceType05"])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(drives_in_registry(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(not(target_os = "macos"))]
pub async fn optical_drives() -> Option<Vec<OpticalDrive>> {
    None
}

/// The drives in `ioreg -r -l -c IOSCSIPeripheralDeviceType05` output, which
/// draws each drive with everything hanging from it: the disc is the entry
/// of a media class beneath, with its `BSD Name` among the lines that follow.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn drives_in_registry(listing: &str) -> Vec<OpticalDrive> {
    const MEDIA: [&str; 3] = ["IOCDMedia", "IODVDMedia", "IOBDMedia"];
    // A disc being read off the lines after its entry: its id, node and
    // whether it is the whole disc (an audio CD's tracks are entries too).
    struct Reading {
        id: String,
        node: Option<String>,
        whole: bool,
    }
    fn close(reading: Option<Reading>, drives: &mut [OpticalDrive]) {
        let (Some(reading), Some(drive)) = (reading, drives.last_mut()) else {
            return;
        };
        if !reading.whole || drive.disc.is_some() {
            return;
        }
        match reading.node {
            Some(node) => {
                drive.disc = Some(OpticalDisc {
                    id: reading.id,
                    device: format!("/dev/r{node}"),
                });
            }
            None => {
                drive.loading.get_or_insert(reading.id);
            }
        }
    }

    let mut drives: Vec<OpticalDrive> = Vec::new();
    let mut reading: Option<Reading> = None;
    for line in listing.lines() {
        let drawn = line.trim_start_matches([' ', '|']);
        if let Some(entry) = drawn.strip_prefix("+-o ") {
            close(reading.take(), &mut drives);
            let Some((_, rest)) = entry.split_once("<class ") else {
                continue;
            };
            let Some((class, rest)) = rest.split_once(", id ") else {
                continue;
            };
            let id = rest
                .split([',', '>'])
                .next()
                .unwrap_or(rest)
                .trim()
                .to_owned();
            if class == "IOSCSIPeripheralDeviceType05" {
                drives.push(OpticalDrive {
                    id,
                    disc: None,
                    loading: None,
                });
            } else if MEDIA.contains(&class) {
                reading = Some(Reading {
                    id,
                    node: None,
                    whole: true,
                });
            }
        } else if let Some(reading) = &mut reading {
            let value = |name: &str| {
                let value = drawn.strip_prefix(name)?;
                Some(
                    value
                        .trim()
                        .trim_start_matches('=')
                        .trim()
                        .trim_matches('"'),
                )
            };
            if let Some(node) = value("\"BSD Name\"") {
                reading.node = Some(node.to_owned());
            } else if let Some(whole) = value("\"Whole\"") {
                reading.whole = whole == "Yes";
            }
        }
    }
    close(reading, &mut drives);
    drives
}

/// True when `a` and `b` name the same disc, one perhaps by its raw node
/// (`/dev/rdisk5`, as MakeMKV has it) and the other not (`/dev/disk5`).
pub fn same_disc_node(a: &str, b: &str) -> bool {
    let plain = |node: &str| node.replace("/dev/rdisk", "/dev/disk");
    plain(a) == plain(b)
}

/// What the system calls a disc, going by where it has mounted it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscLabel {
    /// Not mounted yet, so not named yet.
    NotMounted,
    /// Mounted, under a name that may not be what MakeMKV calls the disc.
    Doubtful,
    /// Its volume label, which is what MakeMKV calls it too.
    Named(String),
}

/// The volume label of the disc in `device` (as MakeMKV names it), which is
/// also what MakeMKV calls the disc: read from where the system has mounted
/// it, so nothing is asked of the drive.
pub async fn disc_label(device: &str) -> DiscLabel {
    label_impl(device).await
}

#[cfg(target_os = "macos")]
async fn label_impl(device: &str) -> DiscLabel {
    let Ok(output) = Command::new("mount").output().await else {
        return DiscLabel::NotMounted;
    };
    let device = device.replace("/dev/rdisk", "/dev/disk");
    label_in_mounts(
        &String::from_utf8_lossy(&output.stdout),
        &device,
        |folder| folder.exists(),
    )
}

#[cfg(not(target_os = "macos"))]
async fn label_impl(_device: &str) -> DiscLabel {
    DiscLabel::NotMounted
}

/// The label of the disc `device` going by macOS's `mount` output: the name
/// of the folder it is mounted at. A second volume of the same name is
/// mounted as `NAME 1`, so a number after a space is dropped when the plain
/// name is another disc's. Doubtful when the name cannot be trusted to be
/// MakeMKV's too: the plain name taken by something else (a share, or a
/// folder left behind), when `NAME 1` may be either; or a folder outside
/// `/Volumes`. MakeMKV is asked then. `exists` says whether a folder is
/// there.
#[cfg(any(target_os = "macos", test))]
fn label_in_mounts(table: &str, device: &str, exists: impl Fn(&Path) -> bool) -> DiscLabel {
    let Some(mounted) = find_mount(table, device) else {
        return DiscLabel::NotMounted;
    };
    let name = mounted
        .strip_prefix("/Volumes")
        .ok()
        .and_then(Path::to_str)
        .filter(|name| !name.is_empty() && !name.contains('/'));
    let Some(name) = name else {
        return DiscLabel::Doubtful;
    };
    let numbered = name
        .rsplit_once(' ')
        .filter(|(_, number)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
    let Some((plain, _)) = numbered else {
        return DiscLabel::Named(name.to_owned());
    };
    let folder = Path::new("/Volumes").join(plain);
    let holder = table.lines().find_map(|line| {
        let (source, rest) = line.split_once(" on ")?;
        let (target, options) = rest.rsplit_once(" (")?;
        (Path::new(target) == folder).then_some((source, options))
    });
    match holder {
        // Another disc of that name: this one was numbered for it.
        Some((source, options)) if source != device && on_a_disc(source, options) => {
            DiscLabel::Named(plain.to_owned())
        }
        Some(_) => DiscLabel::Doubtful,
        None if exists(&folder) => DiscLabel::Doubtful,
        // Nothing has the plain name, so the number is the disc's own.
        None => DiscLabel::Named(name.to_owned()),
    }
}

/// Whether a `mount` line's source and options are a whole disc's, mounted
/// with a disc's own file system, rather than a share's or a partition's.
#[cfg(any(target_os = "macos", test))]
fn on_a_disc(source: &str, options: &str) -> bool {
    let whole = source
        .strip_prefix("/dev/disk")
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()));
    let kind = options.split([',', ')']).next().unwrap_or("").trim();
    whole && matches!(kind, "udf" | "cd9660" | "cddafs")
}

/// Whether a disc is in the drive `device` (as MakeMKV names it), where that
/// can be told without waking the drive; `None` where it cannot. On macOS the
/// disc's device node is there exactly while the disc is.
#[cfg(target_os = "macos")]
pub fn disc_present(device: &str) -> Option<bool> {
    Some(Path::new(device).exists())
}

#[cfg(not(target_os = "macos"))]
pub fn disc_present(_device: &str) -> Option<bool> {
    None
}

/// True while the screen is locked. macOS then refuses to let go of a disc,
/// so the tray will not open until it is unlocked.
#[cfg(target_os = "macos")]
pub async fn screen_locked() -> bool {
    let Ok(output) = Command::new("ioreg")
        .args(["-n", "Root", "-d1", "-w0"])
        .output()
        .await
    else {
        return false;
    };
    says_locked(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(not(target_os = "macos"))]
pub async fn screen_locked() -> bool {
    false
}

/// From the registry's root entry, which carries `"IOConsoleLocked" = Yes`
/// while the screen is locked.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn says_locked(root: &str) -> bool {
    root.lines().any(|line| {
        line.split_once("\"IOConsoleLocked\"")
            .is_some_and(|(_, value)| value.trim().trim_start_matches('=').trim() == "Yes")
    })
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
    drive_letter(device).map(|letter| PathBuf::from(format!("{letter}:\\")))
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

/// Help for tests elsewhere that need a MakeMKV to point at.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};

    /// A file in `dir` that passes for `makemkvcon` on this system.
    pub(crate) fn runnable_makemkvcon(dir: &Path) -> PathBuf {
        let path = dir.join(super::makemkvcon_names()[0]);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod choosing_makemkv {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};

        use super::super::{ChosenMakemkv, find_makemkvcon, makemkvcon_in};

        fn program(path: &Path, mode: u32) -> PathBuf {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "#!/bin/sh\n").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
            path.to_owned()
        }

        #[test]
        fn makemkv_app_is_taken_as_the_makemkvcon_inside_it() {
            let dir = tempfile::TempDir::new().unwrap();
            let app = dir.path().join("Apps/MakeMKV.app");
            let inside = program(&app.join("Contents/MacOS/makemkvcon"), 0o755);
            let window = program(&app.join("Contents/MacOS/MakeMKV"), 0o755);

            assert_eq!(makemkvcon_in(&app), Ok(inside.clone()));
            assert_eq!(makemkvcon_in(&inside), Ok(inside.clone()));
            assert_eq!(makemkvcon_in(&window), Ok(inside.clone()));
            // A path saved by hand as the app works the same.
            assert_eq!(find_makemkvcon(Some(&app)), Some(inside));
        }

        #[test]
        fn a_file_that_is_not_a_makemkvcon_this_system_can_run_is_refused() {
            let dir = tempfile::TempDir::new().unwrap();
            let unrunnable = program(&dir.path().join("a/makemkvcon"), 0o644);
            let other = program(&dir.path().join("b/vlc"), 0o755);
            let empty_app = dir.path().join("Other.app");
            fs::create_dir_all(&empty_app).unwrap();
            let gone = dir.path().join("c/makemkvcon");

            assert_eq!(
                makemkvcon_in(&unrunnable),
                Err(ChosenMakemkv::NotRunnable(unrunnable.clone()))
            );
            assert_eq!(makemkvcon_in(&other), Err(ChosenMakemkv::NotMakemkv));
            assert_eq!(makemkvcon_in(&empty_app), Err(ChosenMakemkv::NotMakemkv));
            assert_eq!(
                makemkvcon_in(&gone),
                Err(ChosenMakemkv::Missing(gone.clone()))
            );
            // A runnable file saved earlier is used whatever it is called:
            // only the Locate… picker checks the name.
            assert_eq!(find_makemkvcon(Some(&other)), Some(other.clone()));
            // A chosen copy that stopped working is not swapped for another.
            assert_eq!(find_makemkvcon(Some(&unrunnable)), None);
            assert_eq!(find_makemkvcon(Some(&gone)), None);
            for error in [
                ChosenMakemkv::NotRunnable(unrunnable),
                ChosenMakemkv::NotMakemkv,
                ChosenMakemkv::Missing(gone),
            ] {
                let text = error.to_string();
                assert!(
                    text.starts_with(char::is_uppercase) && text.ends_with('.'),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn the_drive_holding_a_disc_is_found_in_drutils_list() {
        let status = " Vendor   Product           Rev \n ASUS     SDRW-08U9M-U      A114\n\n           Type: No Media Inserted\n Vendor   Product           Rev \n HL-DT-ST BD-RE BU40N       1.05\n\n           Type: DVD-ROM              Name: /dev/disk5\n       Sessions: 1                  Tracks: 1 \n";
        assert_eq!(super::drive_number_in(status, "/dev/disk5"), Some(2));
        assert_eq!(super::drive_number_in(status, "/dev/disk4"), None);
    }

    #[test]
    fn a_network_share_is_read_from_the_mount_list() {
        let share = super::share_in_mount_line(
            "//me@nas-server/media on /Volumes/media (smbfs, nodev, nosuid, mounted by me)",
        )
        .unwrap();
        assert_eq!(share.url, "smb://me@nas-server/media");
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

    #[test]
    fn a_shares_server_is_read_from_its_address() {
        let server = |url| super::share_server(url);
        assert_eq!(
            server("smb://me@nas-server/media"),
            Some(("nas-server".into(), 445))
        );
        assert_eq!(
            server("afp://nas.local/My%20Films"),
            Some(("nas.local".into(), 548))
        );
        assert_eq!(
            server("smb://me@nas:4455/media"),
            Some(("nas".into(), 4455))
        );
        assert_eq!(server("nfs://nas/media"), None);
        assert_eq!(server("smb:///media"), None);
    }

    #[test]
    fn a_folder_is_on_the_most_deeply_mounted_share() {
        let share = |url: &str, at: &str| super::NetworkShare {
            url: url.to_owned(),
            mount_point: at.into(),
        };
        let shares = [
            share("smb://nas/media", "/Volumes/media"),
            share("smb://nas/films", "/Volumes/media/films"),
        ];
        let on = |path: &str| {
            super::share_holding(&shares, std::path::Path::new(path)).map(|s| s.url.as_str())
        };
        assert_eq!(on("/Volumes/media/films/Alien"), Some("smb://nas/films"));
        assert_eq!(on("/Volumes/media/tv"), Some("smb://nas/media"));
        assert_eq!(on("/Volumes/mediaplayer"), None);
        assert_eq!(on("/Users/me/Movies"), None);
    }

    /// Connect a real share and read it back:
    /// `ROX_TEST_SHARE_URL=smb://me@nas/media cargo test -p rox-core a_real_share -- --ignored`
    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "needs a reachable network share named by ROX_TEST_SHARE_URL"]
    async fn a_real_share_is_connected_and_recognised() {
        let url = std::env::var("ROX_TEST_SHARE_URL").expect("ROX_TEST_SHARE_URL");
        assert!(
            super::share_server_answers(&url).await,
            "no answer from {url}"
        );
        assert!(super::connect_share(&url).await, "the system refused {url}");
        let shares = super::connected_shares();
        let share = shares.iter().find(|s| s.url == url).expect("listed");
        // Already in place, so there is nothing to do and nothing is disturbed.
        assert_eq!(
            super::restore_share(share, false).await,
            super::ShareOutcome::Connected
        );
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
    fn a_windows_drive_is_known_by_its_letter() {
        assert_eq!(drive_letter("D:"), Some('D'));
        assert_eq!(drive_letter("e:"), Some('E'));
        assert_eq!(drive_letter(r"D:\"), Some('D'));
        assert_eq!(drive_letter(r"\\.\F:"), Some('F'));
        assert_eq!(drive_letter(" G: "), Some('G'));
        // Anything else is not a drive, least of all a folder on one.
        for not_a_drive in [
            "",
            "D",
            ":",
            "DD:",
            "1:",
            r"D:\Films",
            r"\\.\PhysicalDrive0",
            r"\\server\share",
            "/dev/sr0",
            "É:",
        ] {
            assert_eq!(drive_letter(not_a_drive), None, "{not_a_drive:?}");
        }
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
    fn registry_ids_ignore_the_counts_that_change() {
        let at = |busy: u32, retain: u32| {
            format!(
                "+-o HL-DT-ST BD-RE BU40N Media  <class IODVDMedia, id 0x100267f50, \
                 registered, matched, active, busy {busy} (79 ms), retain {retain}>\n  \
                 {{\n    \"Ejectable\" = Yes\n  }}\n"
            )
        };
        assert_eq!(registry_ids(&at(0, 11)), "0x100267f50");
        assert_eq!(registry_ids(&at(1, 14)), registry_ids(&at(0, 11)));
        assert_eq!(registry_ids(""), "");
    }

    /// As `ioreg -r -l -w0 -c IOSCSIPeripheralDeviceType05` printed it with
    /// a Blu-ray in one drive and a DVD in the other, cut down to the lines
    /// that matter and a few that must be passed over.
    const TWO_DRIVES: &str = r#"+-o IOSCSIPeripheralDeviceType05  <class IOSCSIPeripheralDeviceType05, id 0x10034ff61, registered, matched, active, busy 0 (1021 ms), retain 9>
  | {
  |   "IOClass" = "IOSCSIPeripheralDeviceType05"
  | }
  |
  +-o IOBDServices  <class IOBDServices, id 0x10034ff64, registered, matched, active, busy 0 (1017 ms), retain 12>
    | {
    |   "Device Characteristics" = {"Product Name"="BD-RE BU40N","Vendor Name"="HL-DT-ST"}
    | }
    |
    +-o IOBDBlockStorageDriver  <class IOBDBlockStorageDriver, id 0x10034ff66, registered, matched, active, busy 0 (5 ms), retain 7>
    | | {
    | |   "IOClass" = "IOBDBlockStorageDriver"
    | | }
    | |
    | +-o HL-DT-ST BD-RE BU40N Media  <class IOBDMedia, id 0x10034ffea, registered, matched, active, busy 0 (5 ms), retain 12>
    |   | {
    |   |   "Content" = ""
    |   |   "Whole" = Yes
    |   |   "Leaf" = Yes
    |   |   "BSD Name" = "disk6"
    |   |   "Type" = "BD-ROM"
    |   | }
    |   |
    |   +-o IOBDMediaBSDClient  <class IOBDMediaBSDClient, id 0x10034ffeb, registered, matched, active, busy 0 (0 ms), retain 6>
    |       {
    |         "BSD Name" = "not-this"
    |       }
    |
    +-o SCSITaskUserClient  <class SCSITaskUserClient, id 0x10034ff6b, !registered, !matched, active, busy 0, retain 6>
        {
        }

+-o IOSCSIPeripheralDeviceType05  <class IOSCSIPeripheralDeviceType05, id 0x10034ff29, registered, matched, active, busy 0 (1050 ms), retain 9>
  +-o IODVDServices  <class IODVDServices, id 0x10034ff41, registered, matched, active, busy 0 (1046 ms), retain 12>
    +-o IODVDBlockStorageDriver  <class IODVDBlockStorageDriver, id 0x10034ff43, registered, matched, active, busy 0 (4 ms), retain 7>
    | +-o ASUS SDRW-08U9M-U Media  <class IODVDMedia, id 0x100350b70, registered, matched, active, busy 0 (4 ms), retain 12>
    |   |   "Whole" = Yes
    |   |   "BSD Name" = "disk5"
    |   +-o IODVDMediaBSDClient  <class IODVDMediaBSDClient, id 0x100350b71, registered, matched, active, busy 0 (0 ms), retain 6>
"#;

    #[test]
    fn the_registry_says_which_disc_is_in_which_drive() {
        let disc = |id: &str, device: &str| {
            Some(OpticalDisc {
                id: id.to_owned(),
                device: device.to_owned(),
            })
        };
        assert_eq!(
            drives_in_registry(TWO_DRIVES),
            [
                OpticalDrive {
                    id: "0x10034ff61".to_owned(),
                    disc: disc("0x10034ffea", "/dev/rdisk6"),
                    loading: None,
                },
                OpticalDrive {
                    id: "0x10034ff29".to_owned(),
                    disc: disc("0x100350b70", "/dev/rdisk5"),
                    loading: None,
                },
            ]
        );

        // A drive with its tray open has nothing beneath its driver.
        let (first, second) = TWO_DRIVES.split_at(TWO_DRIVES.find("\n+-o IOSCSI").unwrap());
        let empty: String = second
            .lines()
            .filter(|line| !line.contains("Media") && !line.contains('"'))
            .map(|line| format!("{line}\n"))
            .collect();
        let drives = drives_in_registry(&format!("{first}{empty}"));
        assert_eq!(drives.len(), 2);
        assert!(drives[0].disc.is_some());
        assert_eq!(drives[1].id, "0x10034ff29");
        assert_eq!(drives[1].disc, None);
        assert_eq!(drives[1].loading, None);
        assert_eq!(drives_in_registry(""), []);
    }

    #[test]
    fn a_disc_with_no_node_yet_is_still_loading() {
        // The media entry is attached before it is given its `BSD Name`.
        let listing: String = TWO_DRIVES
            .lines()
            .filter(|line| !line.contains("\"disk5\""))
            .map(|line| format!("{line}\n"))
            .collect();
        let drives = drives_in_registry(&listing);
        assert_eq!(drives[1].disc, None);
        assert_eq!(drives[1].loading.as_deref(), Some("0x100350b70"));
        // The drive with its disc named is not loading anything.
        assert!(drives[0].disc.is_some());
        assert_eq!(drives[0].loading, None);
    }

    #[test]
    fn an_audio_cd_is_the_whole_disc_and_not_one_of_its_tracks() {
        let listing = "\
+-o IOSCSIPeripheralDeviceType05  <class IOSCSIPeripheralDeviceType05, id 0x1, registered>
  +-o IOCDBlockStorageDriver  <class IOCDBlockStorageDriver, id 0x2, registered>
    +-o Some Drive Media  <class IOCDMedia, id 0x3, registered>
      |   \"Whole\" = Yes
      |   \"BSD Name\" = \"disk7\"
      +-o Untitled 1  <class IOCDMedia, id 0x4, registered>
          \"Whole\" = No
          \"BSD Name\" = \"disk7s1\"
";
        let drives = drives_in_registry(listing);
        assert_eq!(drives.len(), 1);
        assert_eq!(
            drives[0].disc,
            Some(OpticalDisc {
                id: "0x3".to_owned(),
                device: "/dev/rdisk7".to_owned(),
            })
        );
    }

    #[test]
    fn a_disc_is_called_what_it_is_mounted_as() {
        let table = "\
/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)
/dev/disk6 on /Volumes/ALIEN_WW (udf, local, nodev, nosuid, read-only, noowners)
/dev/disk5 on /Volumes/DVD_VIDEO 1 (udf, local, nodev, nosuid, read-only, noowners)
/dev/disk7 on /Volumes/DVD_VIDEO (udf, local, nodev, nosuid, read-only, noowners)
/dev/disk8 on /Volumes/SEASON 2 (udf, local, nodev, nosuid, read-only, noowners)
//user@nas/media on /Volumes/media (smbfs, nodev, nosuid, mounted by user)
";
        let label = |device| label_in_mounts(table, device, |_| false);
        let named = |name: &str| DiscLabel::Named(name.to_owned());
        assert_eq!(label("/dev/disk6"), named("ALIEN_WW"));
        assert_eq!(label("/dev/disk7"), named("DVD_VIDEO"));
        // The second disc of that name was mounted with a number after it.
        assert_eq!(label("/dev/disk5"), named("DVD_VIDEO"));
        // A number that is part of the name stays.
        assert_eq!(label("/dev/disk8"), named("SEASON 2"));
        assert_eq!(label("/dev/disk9"), DiscLabel::NotMounted);
        // Mounted, but not at a disc's own folder.
        assert_eq!(label("/dev/disk3s1s1"), DiscLabel::Doubtful);
    }

    #[test]
    fn a_numbered_name_is_not_trusted_unless_another_disc_has_the_plain_one() {
        let table = "\
/dev/disk5 on /Volumes/ALIEN 3 (udf, local, nodev, nosuid, read-only, noowners)
/dev/disk6 on /Volumes/ALIEN (1979) (udf, local, nodev, nosuid, read-only, noowners)
/dev/disk7 on /Volumes/DVD_VIDEO 1 (udf, local, nodev, nosuid, read-only, noowners)
/dev/disk8 on /Volumes/MEDIA 2 (udf, local, nodev, nosuid, read-only, noowners)
//user@nas/media on /Volumes/MEDIA (smbfs, nodev, nosuid, mounted by user)
";
        let nothing_left = |_: &Path| false;
        let named = |name: &str| DiscLabel::Named(name.to_owned());
        // A neighbour whose name only starts the same is no reason.
        assert_eq!(
            label_in_mounts(table, "/dev/disk5", nothing_left),
            named("ALIEN 3")
        );
        // A folder left behind under the plain name, not a disc: the disc
        // may be called either, so MakeMKV is asked.
        let left_behind = |folder: &Path| folder == Path::new("/Volumes/DVD_VIDEO");
        assert_eq!(
            label_in_mounts(table, "/dev/disk7", left_behind),
            DiscLabel::Doubtful
        );
        assert_eq!(
            label_in_mounts(table, "/dev/disk7", nothing_left),
            named("DVD_VIDEO 1")
        );
        // A share holding the plain name is not a disc either.
        assert_eq!(
            label_in_mounts(table, "/dev/disk8", nothing_left),
            DiscLabel::Doubtful
        );
    }

    #[test]
    fn nodes_are_the_same_disc_raw_or_not() {
        assert!(same_disc_node("/dev/rdisk5", "/dev/disk5"));
        assert!(same_disc_node("/dev/rdisk5", "/dev/rdisk5"));
        assert!(!same_disc_node("/dev/rdisk5", "/dev/disk6"));
        assert!(!same_disc_node("/dev/rdisk5", "/dev/disk55"));
    }

    #[test]
    fn a_locked_screen_is_read_from_the_registry_root() {
        let root = |value: &str| {
            format!(
                "+-o Root  <class IORegistryEntry, id 0x100000100, retain 34>\n    {{\n      \"IOKitBuildVersion\" = \"Darwin\"\n      \"IOConsoleLocked\" = {value}\n    }}\n"
            )
        };
        assert!(says_locked(&root("Yes")));
        assert!(!says_locked(&root("No")));
        assert!(!says_locked("+-o Root  <class IORegistryEntry>\n"));
    }

    #[test]
    fn explicit_path_must_exist() {
        assert_eq!(
            find_makemkvcon(Some(Path::new("/nonexistent/makemkvcon"))),
            None
        );
        let dir = tempfile::TempDir::new().unwrap();
        let program = super::testing::runnable_makemkvcon(dir.path());
        assert_eq!(find_makemkvcon(Some(&program)), Some(program));
    }
}
