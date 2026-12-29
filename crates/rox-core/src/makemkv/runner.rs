//! Runs `makemkvcon` and turns its output into results.
//!
//! Only one `makemkvcon` may touch a drive at a time: a second process can
//! crash a running rip. Callers must serialize calls to this type.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::codes;
use super::config_file::{self, SelectionOverride};
use super::model::{DiscScan, Drive, DriveState, Message, ScanBuilder};
use super::robot::{RobotLine, parse_line};

/// Titles shorter than this are ignored. Scan and rip must use the same value,
/// because title ids are indexes among the titles that pass the filter.
pub const DEFAULT_MIN_LENGTH_SECS: u32 = 120;

const DRIVE_LIST_STALL: Duration = Duration::from_secs(60);
const SCAN_STALL: Duration = Duration::from_secs(300);
const RIP_STALL: Duration = Duration::from_secs(600);
/// How long MakeMKV may say nothing while it works out a disc's keys. That
/// step is silent and has taken eight minutes on a healthy drive.
const DECRYPT_STALL: Duration = Duration::from_secs(30 * 60);
/// How long a copy may go without moving on before the window says so
/// (see [`ProgressEvent::NoProgress`]). Far short of [`RIP_STALL`]: a
/// scratched disc can keep MakeMKV retrying the same spot for that long.
pub const NO_PROGRESS: Duration = Duration::from_secs(2 * 60);

/// What went wrong with `makemkvcon`, each in a complete sentence that can
/// be shown as it is. What MakeMKV itself said, where it is not part of the
/// sentence, is kept apart (see [`Error::detail`]).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("MakeMKV could not be found at {0}.")]
    NotFound(PathBuf),
    #[error("MakeMKV could not be started.")]
    Spawn(#[source] std::io::Error),
    #[error("The app lost touch with MakeMKV while it was working.")]
    Io(#[source] std::io::Error),
    /// The folder MakeMKV was to copy into, inside the staging folder, could
    /// not be made or looked in: the system's own words are the source.
    #[error("The staging folder could not be read or written.")]
    Folder(#[source] std::io::Error),
    /// MakeMKV's settings file could not be changed to pick the tracks.
    #[error("MakeMKV's settings could not be changed to pick the tracks to copy.")]
    Settings(#[source] std::io::Error),
    #[error("MakeMKV's trial has run out. Give MakeMKV a key, or install the current version.")]
    EvaluationExpired,
    #[error("MakeMKV's key has expired. Give MakeMKV a new key.")]
    KeyExpired,
    #[error("This copy of MakeMKV is too old. Install the current version.")]
    VersionTooOld,
    #[error("MakeMKV could not read this disc. It may be dirty, scratched or upside down.{}", said(.0.as_deref()))]
    OpenFailed(Option<String>),
    #[error(
        "The drive would not unlock this disc. This is often the drive itself getting stuck: take the disc out, unplug the drive, plug it back in and try again. If it still fails every time, the disc may be from a different region than the drive is set to."
    )]
    DiscLocked,
    #[error(
        "Another program is using the drive (another copy of RoxTheRipper, or MakeMKV itself). Close it and try again."
    )]
    DriveBusy,
    /// `detail` is the last thing MakeMKV said about it.
    #[error("{}", rip_failed_text(*.saved, *.failed))]
    RipFailed {
        saved: u32,
        failed: u32,
        detail: Option<String>,
    },
    /// The second part is what MakeMKV was doing and last said, if anything.
    #[error("MakeMKV made no progress for {}, so it was stopped.", how_long(*.0))]
    Stalled(Duration, Option<String>),
    #[error("The copy was stopped.")]
    Cancelled,
    /// What MakeMKV replied, if anything.
    #[error("MakeMKV did not accept the key.{}", said(.0.as_deref()))]
    Registration(Option<String>),
}

impl Error {
    /// What MakeMKV or the system said about it, as written, where the
    /// sentence does not already say it: for the curious, and for a bug
    /// report.
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Spawn(error) | Self::Io(error) | Self::Folder(error) | Self::Settings(error) => {
                Some(error.to_string())
            }
            Self::RipFailed { detail, .. } | Self::Stalled(_, detail) => detail.clone(),
            _ => None,
        }
    }

    /// The sentence with [`Error::detail`] after it, for a log or a
    /// terminal, where nothing else shows the detail.
    pub fn in_full(&self) -> String {
        with_detail(&self.to_string(), self.detail().as_deref())
    }
}

/// `sentence`, then `detail` in brackets if there is any: what MakeMKV or
/// the system said, as written, for a log, a terminal or a notice.
pub fn with_detail(sentence: &str, detail: Option<&str>) -> String {
    match detail.map(str::trim).filter(|d| !d.is_empty()) {
        Some(detail) => format!("{sentence} ({})", detail.trim_end_matches('.')),
        None => sentence.to_owned(),
    }
}

/// `" MakeMKV said: …."` for what MakeMKV said, or nothing.
fn said(text: Option<&str>) -> String {
    match text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(text) => format!(" MakeMKV said: {}.", text.trim_end_matches('.')),
        None => String::new(),
    }
}

/// A failed copy in words, from MakeMKV's count of titles saved and failed.
fn rip_failed_text(saved: u32, failed: u32) -> String {
    let titles = |n: u32| {
        if n == 1 {
            "1 title".to_owned()
        } else {
            format!("{n} titles")
        }
    };
    if saved == 0 {
        if failed > 1 {
            format!("MakeMKV could not copy any of the {failed} titles.")
        } else {
            "MakeMKV could not copy this title.".to_owned()
        }
    } else {
        format!(
            "MakeMKV copied {} but could not copy {}.",
            titles(saved),
            if failed == 0 {
                "the rest".to_owned()
            } else {
                titles(failed)
            }
        )
    }
}

/// `"10 minutes"`, `"1 minute"` or `"45 seconds"`.
fn how_long(duration: Duration) -> String {
    let secs = duration.as_secs();
    let (n, unit) = if secs >= 60 && secs.is_multiple_of(60) {
        (secs / 60, "minute")
    } else {
        (secs, "second")
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

/// What to read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A drive by MakeMKV's index, as listed by [`MakeMkv::list_drives`].
    Disc(u32),
    /// A drive by operating-system device name.
    Device(String),
    /// An ISO image.
    Iso(PathBuf),
    /// A folder holding a disc's files (for example a `VIDEO_TS` backup).
    Folder(PathBuf),
}

impl Source {
    fn to_arg(&self) -> OsString {
        let mut arg = OsString::new();
        match self {
            Self::Disc(index) => arg.push(format!("disc:{index}")),
            Self::Device(name) => arg.push(format!("dev:{name}")),
            Self::Iso(path) => {
                arg.push("iso:");
                arg.push(path);
            }
            Self::Folder(path) => {
                arg.push("file:");
                arg.push(path);
            }
        }
        arg
    }
}

/// Which titles to rip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleSelection {
    /// Every title that passes the minimum-length filter.
    All,
    /// One title by the id reported in the scan.
    One(u32),
}

/// Progress reported while scanning or ripping.
#[derive(Debug, Clone, PartialEq)]
pub enum ProgressEvent {
    /// Fractions from 0.0 to 1.0 for the current sub-task and the whole job.
    Progress {
        current: f32,
        total: f32,
    },
    CurrentTask(String),
    /// A new overall phase began. `code` identifies it in any language (see
    /// [`codes::SAVING_TO_MKV`]); a rip passes through several, and the
    /// overall fraction in [`ProgressEvent::Progress`] restarts with each.
    TotalTask {
        code: u32,
        name: String,
    },
    Message(Message),
    /// MakeMKV said again, while copying, that the disc could not be read
    /// properly (see [`codes::says_hard_to_read`]). Each one is counted in
    /// [`RipSummary::read_errors`] too.
    ReadError,
    /// While copying, nothing has moved on for this long, though MakeMKV
    /// may still be saying things (retrying a scratched spot, say). `None`
    /// once it moves on again. Never said while MakeMKV opens or unlocks a
    /// disc, which is silent for minutes on a healthy one.
    NoProgress(Option<Duration>),
}

/// Result of a completed rip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RipSummary {
    pub saved: u32,
    pub failed: u32,
    /// Whether the requested track selection rule was in force. False when no
    /// rule was asked for, or when this system's MakeMKV settings cannot be
    /// written yet (every track is kept in that case).
    pub selection_applied: bool,
    /// MKV files present in the output folder afterwards, sorted by name.
    pub files: Vec<PathBuf>,
    /// How many times MakeMKV said, while copying, that the disc could not
    /// be read properly (see [`codes::says_hard_to_read`]). The copy still
    /// finished; the files may be damaged where it happened.
    pub read_errors: u32,
}

/// How long `makemkvcon` may take to exit once it has closed its output.
const EXIT_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(30)
};

/// How long registering a key may take before `makemkvcon` is given up on.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(60);

/// Taken while a rip's `makemkvcon` starts up (see [`MakeMkv::rip`]).
static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The `makemkvcon` processes this program started and has not yet waited
/// for. Any other one running belongs to someone else.
static OURS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Forgets a process in [`OURS`] when it has ended.
struct Ours(Option<u32>);

impl Ours {
    fn new(pid: Option<u32>) -> Self {
        if let Some(pid) = pid {
            OURS.lock().unwrap_or_else(|e| e.into_inner()).push(pid);
        }
        Self(pid)
    }
}

impl Drop for Ours {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            OURS.lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|p| *p != pid);
        }
    }
}

/// MakeMKV's processes: the command-line tool and the app (`MakeMKV` on
/// macOS, `makemkv` on Linux).
const MAKEMKV_PROCESSES: [&str; 3] = ["makemkvcon", "MakeMKV", "makemkv"];

/// Whether a copy of MakeMKV this program did not start is running, and so
/// may be holding the drive.
async fn someone_else_has_makemkv() -> bool {
    #[cfg(unix)]
    {
        let mut pids = Vec::new();
        for name in MAKEMKV_PROCESSES {
            let output = Command::new("pgrep")
                .arg("-x")
                .arg(name)
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output();
            if let Ok(Ok(output)) = timeout(Duration::from_secs(5), output).await {
                pids.extend(
                    String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .filter_map(|l| l.trim().parse::<u32>().ok()),
                );
            }
        }
        let ours = OURS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        pids.iter().any(|pid| !ours.contains(pid))
    }
    #[cfg(not(unix))]
    {
        let _ = MAKEMKV_PROCESSES;
        false
    }
}

/// How long a drive is left alone before a disc it would not open is tried
/// again.
const OPEN_AGAIN_AFTER: Duration = if cfg!(test) {
    Duration::from_millis(30)
} else {
    Duration::from_secs(8)
};

/// True for a failure to open the disc at all, which a second go can cure.
fn worth_opening_again(error: &Error) -> bool {
    matches!(error, Error::OpenFailed(_) | Error::DiscLocked)
}

/// Leave the drive alone for a moment, unless the rip is stopped meanwhile.
async fn wait_to_open_again(cancel: &CancellationToken) -> Result<(), Error> {
    tokio::select! {
        () = cancel.cancelled() => Err(Error::Cancelled),
        () = tokio::time::sleep(OPEN_AGAIN_AFTER) => Ok(()),
    }
}

/// The error for what MakeMKV last said before failing to open a disc. A
/// drive that refuses to read scrambled sectors has failed the disc's unlock
/// handshake. Seen on a drive that worked again once unplugged, with discs
/// of its own region; a region mismatch does it too. Said in plain words.
fn open_error(detail: Option<String>) -> Error {
    let locked = detail.as_deref().is_some_and(|d| {
        d.to_ascii_uppercase()
            .contains("SCRAMBLED SECTOR WITHOUT AUTHENTICATION")
    });
    if locked {
        Error::DiscLocked
    } else {
        Error::OpenFailed(detail)
    }
}

/// Handle on a `makemkvcon` executable.
#[derive(Debug, Clone)]
pub struct MakeMkv {
    exe: PathBuf,
    min_length_secs: u32,
    /// MakeMKV's own settings file, through which track selection is set.
    settings_file: Option<PathBuf>,
    /// Whether the mounted disc's own files may be read (for its
    /// fingerprint). Off in tests, whose drives are not real.
    read_disc_files: bool,
    /// Raised when MakeMKV says its key has expired, whether or not the run
    /// then worked. MakeMKV says so once only, so the owner must not miss it.
    key_expired: Option<Arc<AtomicBool>>,
    /// See [`NO_PROGRESS`].
    no_progress_after: Duration,
}

impl MakeMkv {
    /// The error for a disc MakeMKV could not open, naming the likely cause.
    /// With a made-up drive (tests), a real MakeMKV running on this computer
    /// has nothing to do with it and is not looked for.
    async fn open_failed(&self, detail: Option<String>) -> Error {
        if self.read_disc_files && someone_else_has_makemkv().await {
            Error::DriveBusy
        } else {
            open_error(detail)
        }
    }

    pub fn new(exe: impl Into<PathBuf>) -> Self {
        Self {
            exe: exe.into(),
            min_length_secs: DEFAULT_MIN_LENGTH_SECS,
            settings_file: config_file::default_path(),
            read_disc_files: true,
            key_expired: None,
            no_progress_after: NO_PROGRESS,
        }
    }

    /// Say a copy has made no progress after `after` rather than after
    /// [`NO_PROGRESS`] (for tests).
    #[must_use]
    pub fn with_no_progress_after(mut self, after: Duration) -> Self {
        self.no_progress_after = after;
        self
    }

    /// Raise `flag` whenever MakeMKV reports that its key has expired.
    #[must_use]
    pub fn with_key_expiry_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.key_expired = Some(flag);
        self
    }

    /// Pass on what a finished run said about MakeMKV's key.
    fn note_key(&self, log: &MessageLog) {
        if let Some(flag) = &self.key_expired
            && log.has(codes::KEY_EXPIRED)
        {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// Allow or forbid reading the mounted disc's own files.
    #[must_use]
    pub fn with_disc_files(mut self, read: bool) -> Self {
        self.read_disc_files = read;
        self
    }

    pub fn reads_disc_files(&self) -> bool {
        self.read_disc_files
    }

    /// Use a different MakeMKV settings file (for tests).
    #[must_use]
    pub fn with_settings_file(mut self, path: Option<PathBuf>) -> Self {
        self.settings_file = path;
        self
    }

    #[must_use]
    pub fn with_min_length(mut self, secs: u32) -> Self {
        self.min_length_secs = secs;
        self
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    pub fn min_length_secs(&self) -> u32 {
        self.min_length_secs
    }

    /// List optical drives and what is in them.
    ///
    /// Uses `info disc:9999`: MakeMKV prints every drive and then fails to open
    /// the non-existent disc, which is expected and ignored.
    pub async fn list_drives(&self) -> Result<Vec<Drive>, Error> {
        let mut drives = Vec::new();
        let mut log = MessageLog::default();
        let args = vec!["--cache=1".into(), "info".into(), "disc:9999".into()];
        self.run(
            args,
            DRIVE_LIST_STALL,
            &CancellationToken::new(),
            |line, _| {
                drives.extend(Drive::from_line(&line));
                log.push(&line);
            },
        )
        .await?;
        self.note_key(&log);
        log.check_usable()?;
        drives.retain(|d| d.state != DriveState::NoDrive);
        Ok(drives)
    }

    /// Read a disc's table of contents. This takes around a minute on a DVD,
    /// so progress is reported through `on_event`.
    pub async fn scan(
        &self,
        source: &Source,
        cancel: &CancellationToken,
        mut on_event: impl FnMut(ProgressEvent),
    ) -> Result<DiscScan, Error> {
        match self.scan_once(source, cancel, &mut on_event).await {
            // MakeMKV has just dropped its expired key and asks to be started
            // again. Without the key it may read this disc perfectly well.
            Err(Error::KeyExpired) => self.scan_once(source, cancel, &mut on_event).await,
            // A drive now and then fails to open a disc it opens a moment
            // later: one more go before saying so.
            Err(error) if matches!(source, Source::Disc(_)) && worth_opening_again(&error) => {
                eprintln!("rox: {} Trying the disc once more.", error.in_full());
                wait_to_open_again(cancel).await?;
                self.scan_once(source, cancel, &mut on_event).await
            }
            result => result,
        }
    }

    async fn scan_once(
        &self,
        source: &Source,
        cancel: &CancellationToken,
        on_event: &mut impl FnMut(ProgressEvent),
    ) -> Result<DiscScan, Error> {
        let mut builder = ScanBuilder::default();
        let mut log = MessageLog::default();
        let args = vec![
            "--progress=-same".into(),
            self.min_length_arg(),
            "info".into(),
            source.to_arg(),
        ];
        let mut raw_log = Vec::new();
        self.run(args, SCAN_STALL, cancel, |line, raw| {
            raw_log.push(raw.trim_end().to_owned());
            builder.push(&line);
            log.push(&line);
            forward(line, on_event);
        })
        .await?;
        self.note_key(&log);
        log.check_usable()?;
        let mut scan = builder.finish(self.min_length_secs);
        scan.log = raw_log;
        if scan.titles.is_empty() {
            if let Some(refusal) = log.refusal() {
                return Err(refusal);
            }
            if log.has(codes::OPEN_FAILED) {
                return Err(self.open_failed(log.open_failure_detail()).await);
            }
        }
        Ok(scan)
    }

    /// Rip titles into `out_dir`, which is created if needed and should be empty.
    ///
    /// `selection_rule` chooses which audio and subtitle tracks are kept (see
    /// [`super::selection`]); `None` leaves MakeMKV's own setting in force.
    pub async fn rip(
        &self,
        source: &Source,
        selection: TitleSelection,
        out_dir: &Path,
        selection_rule: Option<&str>,
        cancel: &CancellationToken,
        mut on_event: impl FnMut(ProgressEvent),
    ) -> Result<RipSummary, Error> {
        match self
            .rip_once(
                source,
                selection,
                out_dir,
                selection_rule,
                cancel,
                &mut on_event,
            )
            .await
        {
            // As for a scan: one more go at a disc the drive would not open.
            // Every rip opens the disc afresh, so one that scanned a minute
            // ago can still fail here. Nothing has been written yet.
            Err(error) if matches!(source, Source::Disc(_)) && worth_opening_again(&error) => {
                eprintln!("rox: {} Trying the disc once more.", error.in_full());
                wait_to_open_again(cancel).await?;
                match self
                    .rip_once(
                        source,
                        selection,
                        out_dir,
                        selection_rule,
                        cancel,
                        &mut on_event,
                    )
                    .await
                {
                    // The second go said nothing of why; the first may have.
                    Err(Error::OpenFailed(None)) if matches!(error, Error::OpenFailed(Some(_))) => {
                        Err(error)
                    }
                    result => result,
                }
            }
            result => result,
        }
    }

    async fn rip_once(
        &self,
        source: &Source,
        selection: TitleSelection,
        out_dir: &Path,
        selection_rule: Option<&str>,
        cancel: &CancellationToken,
        on_event: &mut impl FnMut(ProgressEvent),
    ) -> Result<RipSummary, Error> {
        tokio::fs::create_dir_all(out_dir)
            .await
            .map_err(Error::Folder)?;

        // One rip starts at a time, so each `makemkvcon` reads its own track
        // rule: released once it prints anything, by which time it has read
        // its settings.
        let mut starting = Some(STARTING.lock().await);
        // Held until the rip ends, then MakeMKV's previous setting is restored.
        let track_override = match (selection_rule, &self.settings_file) {
            (Some(rule), Some(path)) => {
                Some(SelectionOverride::apply(path, rule).map_err(Error::Settings)?)
            }
            _ => None,
        };

        let title_arg: OsString = match selection {
            TitleSelection::All => "all".into(),
            TitleSelection::One(id) => id.to_string().into(),
        };
        let args = vec![
            "--progress=-same".into(),
            self.min_length_arg(),
            "mkv".into(),
            source.to_arg(),
            title_arg,
            out_dir.as_os_str().to_owned(),
        ];

        let mut log = MessageLog::default();
        // Trouble reading only counts once the copy has begun: opening a
        // disc sets off harmless read errors of its own.
        let mut saving = false;
        let mut read_errors = 0;
        let limits = Limits {
            no_progress: Some(self.no_progress_after),
            ..Limits::new(RIP_STALL)
        };
        self.run_with(args, limits, cancel, |seen| {
            let line = match seen {
                Seen::Line(line, _) => line,
                Seen::NoProgress(after) => return on_event(ProgressEvent::NoProgress(after)),
            };
            starting.take();
            match &line {
                RobotLine::TotalTask { code, .. } => saving = *code == codes::SAVING_TO_MKV,
                RobotLine::Message { code, .. } if saving && codes::says_hard_to_read(*code) => {
                    read_errors += 1;
                    on_event(ProgressEvent::ReadError);
                }
                _ => {}
            }
            log.push(&line);
            forward(line, on_event);
        })
        .await?;
        self.note_key(&log);

        let (saved, failed) = match log.rip_result() {
            Err(Error::OpenFailed(detail)) => return Err(self.open_failed(detail).await),
            result => result?,
        };
        Ok(RipSummary {
            saved,
            failed,
            selection_applied: track_override.is_some(),
            files: mkv_files(out_dir).await?,
            read_errors,
        })
    }

    /// Copy the whole disc in `drive`, decrypted, into `out_dir`, which is
    /// emptied first. Returns the folder to read it from afterwards (a DVD's
    /// `VIDEO_TS`).
    ///
    /// MakeMKV works out a disc's keys every time it opens the disc, which
    /// on some discs takes ten minutes; scanning and ripping from a backup
    /// pays that once instead of twice.
    pub async fn backup(
        &self,
        drive: u32,
        out_dir: &Path,
        cancel: &CancellationToken,
        mut on_event: impl FnMut(ProgressEvent),
    ) -> Result<PathBuf, Error> {
        match self
            .backup_once(drive, out_dir, cancel, &mut on_event)
            .await
        {
            // As for a scan: one more go at a disc the drive would not open.
            Err(error) if worth_opening_again(&error) => {
                eprintln!("rox: {} Trying the disc once more.", error.in_full());
                wait_to_open_again(cancel).await?;
                self.backup_once(drive, out_dir, cancel, &mut on_event)
                    .await
            }
            result => result,
        }
    }

    async fn backup_once(
        &self,
        drive: u32,
        out_dir: &Path,
        cancel: &CancellationToken,
        on_event: &mut impl FnMut(ProgressEvent),
    ) -> Result<PathBuf, Error> {
        // MakeMKV refuses a folder that already holds a backup.
        match tokio::fs::remove_dir_all(out_dir).await {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::Folder(e)),
            _ => {}
        }
        tokio::fs::create_dir_all(out_dir)
            .await
            .map_err(Error::Folder)?;
        let args = vec![
            "--progress=-same".into(),
            "backup".into(),
            "--decrypt".into(),
            Source::Disc(drive).to_arg(),
            out_dir.as_os_str().to_owned(),
        ];
        let mut log = MessageLog::default();
        self.run(args, RIP_STALL, cancel, |line, _| {
            log.push(&line);
            forward(line, on_event);
        })
        .await?;
        self.note_key(&log);
        match log.backup_result() {
            Err(Error::OpenFailed(detail)) => return Err(self.open_failed(detail).await),
            result => result?,
        }
        let video_ts = out_dir.join("VIDEO_TS");
        Ok(if video_ts.is_dir() {
            video_ts
        } else {
            out_dir.to_owned()
        })
    }

    /// Register MakeMKV with `key`. Succeeds only if MakeMKV then holds the
    /// key in its settings file; MakeMKV's own reply is the error otherwise.
    pub async fn register(&self, key: &str) -> Result<(), Error> {
        let key = key.trim().trim_matches(['"', '\'']);
        // A `makemkvcon` that hangs must not hold the caller for ever.
        let run = Command::new(&self.exe)
            .arg("reg")
            .arg(key)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = timeout(REGISTER_TIMEOUT, run)
            .await
            .map_err(|_| Error::Stalled(REGISTER_TIMEOUT, None))?
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    Error::NotFound(self.exe.clone())
                } else {
                    Error::Spawn(e)
                }
            })?;
        let saved = self
            .settings_file
            .as_deref()
            .and_then(|path| config_file::get(path, "app_Key").ok().flatten());
        if saved.as_deref() == Some(key) {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stdout);
        let said = said.lines().map(str::trim).find(|l| !l.is_empty());
        Err(Error::Registration(said.map(str::to_owned)))
    }

    fn min_length_arg(&self) -> OsString {
        format!("--minlength={}", self.min_length_secs).into()
    }

    /// Run `makemkvcon --robot <args>`, feeding each output line to `on_line`,
    /// parsed and as written.
    ///
    /// The process is killed if `cancel` fires or if it prints nothing for
    /// `stall` (a damaged disc can leave MakeMKV retrying indefinitely).
    /// While it works out a disc's keys it is given [`DECRYPT_STALL`].
    async fn run(
        &self,
        args: Vec<OsString>,
        stall: Duration,
        cancel: &CancellationToken,
        mut on_line: impl FnMut(RobotLine, &str),
    ) -> Result<(), Error> {
        self.run_with(args, Limits::new(stall), cancel, |seen| {
            if let Seen::Line(line, raw) = seen {
                on_line(line, raw);
            }
        })
        .await
    }

    /// As [`Self::run`], within `limits`, and also telling `on_seen` when a
    /// copy stops and starts moving on (see [`Limits::no_progress`]).
    async fn run_with(
        &self,
        args: Vec<OsString>,
        limits: Limits,
        cancel: &CancellationToken,
        mut on_seen: impl FnMut(Seen<'_>),
    ) -> Result<(), Error> {
        let Limits {
            stall,
            decrypting: decrypt_stall,
            no_progress,
        } = limits;
        let mut command = Command::new(&self.exe);
        command
            .arg("--robot")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW

        let mut child = command.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::NotFound(self.exe.clone())
            } else {
                Error::Spawn(e)
            }
        })?;
        let _ours = Ours::new(child.id());
        let stdout = child.stdout.take().expect("stdout was requested as piped");
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        // Only a line unlike the last one counts as a sign of life: a
        // `makemkvcon` stuck on a drive (after the computer slept, say) can
        // keep printing the same progress for ever.
        let mut last = Vec::new();
        let mut deadline = tokio::time::Instant::now() + stall;
        // What MakeMKV was at, kept to explain a stall.
        let mut doing = Doing::default();
        // When the copy last moved on, and whether it has been said that it
        // hasn't for a while. A message is not moving on: a drive stuck on
        // a scratch says a different thing about it every few seconds.
        let mut moved_at = tokio::time::Instant::now();
        let mut said_stuck = false;

        loop {
            // `buf` is cleared only once a whole line has been dealt with:
            // when the no-progress timer wins the `select!`, the part of a
            // line `read_until` has already read is kept in `buf`, and the
            // next `read_until` carries on from it.
            let watching = no_progress.is_some() && !said_stuck && doing.watched();
            let stuck_at = moved_at + no_progress.unwrap_or_default();
            tokio::select! {
                () = cancel.cancelled() => {
                    let _ = child.kill().await;
                    return Err(Error::Cancelled);
                }
                () = tokio::time::sleep_until(stuck_at), if watching => {
                    said_stuck = true;
                    on_seen(Seen::NoProgress(no_progress));
                }
                read = tokio::time::timeout_at(deadline, reader.read_until(b'\n', &mut buf)) => match read {
                    Err(_) => {
                        let _ = child.kill().await;
                        return Err(Error::Stalled(doing.allowance(stall, decrypt_stall), doing.describe()));
                    }
                    Ok(Err(e)) => return Err(Error::Io(e)),
                    Ok(Ok(0)) => break,
                    Ok(Ok(_)) => {
                        let fresh = buf != last;
                        if fresh {
                            last.clone_from(&buf);
                        }
                        let raw = String::from_utf8_lossy(&buf);
                        let line = parse_line(&raw);
                        doing.note(&line);
                        if fresh {
                            deadline = tokio::time::Instant::now()
                                + doing.allowance(stall, decrypt_stall);
                            if !matches!(line, RobotLine::Message { .. }) {
                                moved_at = tokio::time::Instant::now();
                            }
                        }
                        // Moving on again, or now at a step that is allowed
                        // to be quiet.
                        let moving = moved_at.elapsed() < no_progress.unwrap_or_default();
                        if said_stuck && (moving || !doing.watched()) {
                            said_stuck = false;
                            on_seen(Seen::NoProgress(None));
                        }
                        on_seen(Seen::Line(line, &raw));
                        buf.clear();
                    }
                },
            }
        }
        // The exit status is not trusted: MakeMKV's result is in its messages.
        // It has said all it will; one that then does not exit is not
        // waited for, and is stopped so it lets go of the drive.
        if timeout(EXIT_WAIT, child.wait()).await.is_err() {
            let _ = child.kill().await;
        }
        Ok(())
    }
}

/// How long a `makemkvcon` run may go without saying or doing anything new.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Saying nothing new for this long ends the run as stuck.
    stall: Duration,
    /// The same, while it works out a disc's keys or has said a step is slow.
    decrypting: Duration,
    /// Saving files without moving on for this long is said (see
    /// [`ProgressEvent::NoProgress`]), though the run goes on. `None` says
    /// nothing of it.
    no_progress: Option<Duration>,
}

impl Limits {
    fn new(stall: Duration) -> Self {
        Self {
            stall,
            decrypting: DECRYPT_STALL.max(stall),
            no_progress: None,
        }
    }
}

/// What a `makemkvcon` run has to tell.
enum Seen<'a> {
    /// A line it printed, parsed and as written.
    Line(RobotLine, &'a str),
    /// See [`ProgressEvent::NoProgress`].
    NoProgress(Option<Duration>),
}

/// The latest of what `makemkvcon` has reported about its work.
#[derive(Default)]
struct Doing {
    task: Option<String>,
    task_code: Option<u32>,
    step: Option<String>,
    step_code: Option<u32>,
    progress: Option<(u32, u32)>,
    said: Option<String>,
    /// MakeMKV has said that this step will take a long time.
    asked_for_patience: bool,
}

impl Doing {
    fn note(&mut self, line: &RobotLine) {
        match line {
            RobotLine::TotalTask { code, name, .. } => {
                self.task = Some(name.clone());
                self.task_code = Some(*code);
            }
            RobotLine::CurrentTask { code, name, .. } => {
                // What it asked patience for ends with the step it was in.
                if self.step_code != Some(*code) {
                    self.asked_for_patience = false;
                }
                self.step = Some(name.clone());
                self.step_code = Some(*code);
            }
            RobotLine::Progress { current, max, .. } => self.progress = Some((*current, *max)),
            RobotLine::Message { code, text, .. } => {
                self.asked_for_patience |= *code == codes::LONG_SCAN_AHEAD;
                self.said = Some(text.clone());
            }
            _ => {}
        }
    }

    /// How long MakeMKV may now go without saying anything new: longer
    /// while it works out a disc's keys, or once it has said the step is slow.
    fn allowance(&self, usual: Duration, decrypting: Duration) -> Duration {
        if self.patient() { decrypting } else { usual }
    }

    /// At a step that is given [`Limits::decrypting`]: one that can be
    /// silent for many minutes and still be fine.
    fn patient(&self) -> bool {
        self.step_code == Some(codes::DECRYPTING_DATA) || self.asked_for_patience
    }

    /// Whether going without moving on now is worth saying: only while the
    /// files are being saved, and not at a step allowed to be slow.
    fn watched(&self) -> bool {
        self.task_code == Some(codes::SAVING_TO_MKV) && !self.patient()
    }

    /// For example: `during "Scanning CD-ROM devices", step "Opening
    /// DVD disc" at 42%; MakeMKV last said "..."`.
    fn describe(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(task) = &self.task {
            parts.push(format!("during \"{task}\""));
        }
        if let Some(step) = &self.step {
            let at = match self.progress {
                Some((current, max)) if max > 0 => {
                    format!(" at {}%", u64::from(current) * 100 / u64::from(max))
                }
                _ => String::new(),
            };
            parts.push(format!("step \"{step}\"{at}"));
        }
        let mut text = parts.join(", ");
        if let Some(said) = &self.said {
            if !text.is_empty() {
                text.push_str("; ");
            }
            text.push_str(&format!("MakeMKV last said \"{}\"", said.trim()));
        }
        (!text.is_empty()).then_some(text)
    }
}

/// Turn a robot line into a progress event, if it is one.
fn forward(line: RobotLine, on_event: &mut impl FnMut(ProgressEvent)) {
    match line {
        RobotLine::Progress {
            current,
            total,
            max,
        } if max > 0 => on_event(ProgressEvent::Progress {
            current: fraction(current, max),
            total: fraction(total, max),
        }),
        RobotLine::CurrentTask { name, .. } => on_event(ProgressEvent::CurrentTask(name)),
        RobotLine::TotalTask { code, name, .. } => {
            on_event(ProgressEvent::TotalTask { code, name });
        }
        RobotLine::Message { .. } => {
            if let Some(message) = Message::from_line(&line) {
                on_event(ProgressEvent::Message(message));
            }
        }
        _ => {}
    }
}

fn fraction(value: u32, max: u32) -> f32 {
    (value as f32 / max as f32).clamp(0.0, 1.0)
}

async fn mkv_files(dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut files = Vec::new();
    let mut entries = tokio::fs::read_dir(dir).await.map_err(Error::Folder)?;
    while let Some(entry) = entries.next_entry().await.map_err(Error::Folder)? {
        let path = entry.path();
        let is_mkv = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mkv"));
        if is_mkv && entry.file_type().await.map_err(Error::Folder)?.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// Messages that say nothing about why a disc could not be opened: the
/// failure itself, "MakeMKV started", "drive opened in OS access mode", and
/// news of a MakeMKV update.
const OPEN_FAILURE_NOISE: [u32; 5] = [
    codes::OPEN_FAILED,
    1005,
    2010,
    codes::UPDATE_NOTICES[0],
    codes::UPDATE_NOTICES[1],
];

/// Collects `MSG` lines and decides what they mean.
#[derive(Debug, Default)]
pub(crate) struct MessageLog {
    messages: Vec<Message>,
}

impl MessageLog {
    pub(crate) fn push(&mut self, line: &RobotLine) {
        self.messages.extend(Message::from_line(line));
    }

    fn has(&self, code: u32) -> bool {
        self.messages.iter().any(|m| m.code == code)
    }

    fn last(&self, code: u32) -> Option<&Message> {
        self.messages.iter().rev().find(|m| m.code == code)
    }

    /// What MakeMKV said last before giving up on opening a disc, if it said
    /// more than its usual start-up lines.
    fn open_failure_detail(&self) -> Option<String> {
        self.messages
            .iter()
            .rev()
            .find(|m| !OPEN_FAILURE_NOISE.contains(&m.code))
            .map(|m| m.text.trim().trim_end_matches('.').to_owned())
            .filter(|t| !t.is_empty())
    }

    /// Fail if MakeMKV said it cannot be used at all.
    ///
    /// A trial that has ended is not that: MakeMKV still does without a key
    /// whatever it does for nothing. See [`Self::refusal`].
    pub(crate) fn check_usable(&self) -> Result<(), Error> {
        if self.has(codes::VERSION_TOO_OLD) {
            // A key keeps an old version going, so a key that has just
            // expired is the news, and a new one the quickest cure.
            return Err(if self.has(codes::KEY_EXPIRED) {
                Error::KeyExpired
            } else {
                Error::VersionTooOld
            });
        }
        Ok(())
    }

    /// For a run that did not do what was asked: the reason, when that is
    /// MakeMKV's key or trial running out.
    pub(crate) fn refusal(&self) -> Option<Error> {
        if self.has(codes::KEY_EXPIRED) {
            return Some(Error::KeyExpired);
        }
        // The reminder that the trial is over comes with runs that work, too;
        // it explains a failure only when MakeMKV would not open the disc.
        let refused = self.has(codes::SHAREWARE_UNAVAILABLE)
            || (self.has(codes::EVALUATION_ENDED) && self.has(codes::OPEN_FAILED));
        refused.then_some(Error::EvaluationExpired)
    }

    /// Outcome of a `mkv` run as `(saved, failed)`.
    /// Whether a `backup` run finished, judged from its messages.
    pub(crate) fn backup_result(&self) -> Result<(), Error> {
        self.check_usable()?;
        let said = |codes: [u32; 2]| codes.iter().any(|&code| self.has(code));
        // A copy that failed MakeMKV's own check is not trusted.
        let spoilt = said(codes::BACKUP_FAILED) || said(codes::BACKUP_HASH_FAILED);
        if said(codes::BACKUP_DONE) && !spoilt {
            return Ok(());
        }
        if let Some(refusal) = self.refusal() {
            return Err(refusal);
        }
        if self.has(codes::OPEN_FAILED) {
            return Err(Error::OpenFailed(self.open_failure_detail()));
        }
        let detail = codes::BACKUP_HASH_FAILED
            .iter()
            .chain(codes::BACKUP_FAILED.iter())
            .find_map(|&code| self.last(code))
            .or(self.messages.last())
            .map(|m| m.text.clone());
        Err(Error::RipFailed {
            saved: 0,
            failed: 1,
            detail,
        })
    }

    pub(crate) fn rip_result(&self) -> Result<(u32, u32), Error> {
        self.check_usable()?;

        let param = |m: &Message, i: usize| -> u32 {
            m.params
                .get(i)
                .and_then(|p| p.trim().parse().ok())
                .unwrap_or(0)
        };
        let counts = if let Some(m) = self.last(codes::COPY_COMPLETE_WITH_FAILURES) {
            Some((param(m, 0), param(m, 1)))
        } else {
            self.last(codes::COPY_COMPLETE).map(|m| (param(m, 0), 0))
        };
        let complete = matches!(counts, Some((saved, 0)) if saved > 0);
        if !complete && let Some(refusal) = self.refusal() {
            return Err(refusal);
        }

        match counts {
            Some((saved, failed)) if saved > 0 && failed == 0 => Ok((saved, failed)),
            Some((saved, failed)) => Err(Error::RipFailed {
                saved,
                failed,
                detail: self.last(codes::TITLE_SAVE_FAILED).map(|m| m.text.clone()),
            }),
            None if self.has(codes::OPEN_FAILED) => {
                Err(Error::OpenFailed(self.open_failure_detail()))
            }
            None => Err(Error::RipFailed {
                saved: 0,
                failed: 0,
                detail: self
                    .last(codes::TITLE_SAVE_FAILED)
                    .or(self.messages.last())
                    .map(|m| m.text.clone()),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_makemkv_says_is_slow_is_given_longer_until_it_ends() {
        let (usual, long) = (Duration::from_secs(300), Duration::from_secs(1800));
        let mut doing = Doing::default();
        doing.note(&parse_line("PRGC:3118,0,\"Processing titles\""));
        assert_eq!(doing.allowance(usual, long), usual);
        doing.note(&parse_line(
            "MSG:3024,0,2,\"Complex multiplex encountered\",\"Complex multiplex encountered\",\"26\",\"28493\"",
        ));
        assert_eq!(doing.allowance(usual, long), long);
        // The same step named again changes nothing; the next step does.
        doing.note(&parse_line("PRGC:3118,0,\"Processing titles\""));
        assert_eq!(doing.allowance(usual, long), long);
        doing.note(&parse_line("PRGC:3119,0,\"Decrypting data\""));
        assert_eq!(doing.allowance(usual, long), usual);
    }

    fn log(lines: &[&str]) -> MessageLog {
        let mut log = MessageLog::default();
        for line in lines {
            log.push(&parse_line(line));
        }
        log
    }

    #[test]
    fn every_error_is_a_complete_sentence() {
        let io = || std::io::Error::other("broken pipe");
        let said = Some("Failed to save title 1 to file /tmp/t01.mkv".to_owned());
        let errors = [
            Error::NotFound("/Applications/MakeMKV.app".into()),
            Error::Spawn(io()),
            Error::Io(io()),
            Error::EvaluationExpired,
            Error::KeyExpired,
            Error::VersionTooOld,
            Error::OpenFailed(None),
            Error::OpenFailed(Some("Failed to open disc.".into())),
            Error::DiscLocked,
            Error::DriveBusy,
            Error::RipFailed {
                saved: 0,
                failed: 1,
                detail: said.clone(),
            },
            Error::RipFailed {
                saved: 0,
                failed: 0,
                detail: None,
            },
            Error::RipFailed {
                saved: 2,
                failed: 1,
                detail: None,
            },
            Error::RipFailed {
                saved: 0,
                failed: 3,
                detail: None,
            },
            Error::Stalled(Duration::from_secs(600), Some("during \"Saving\"".into())),
            Error::Stalled(Duration::from_secs(60), None),
            Error::Stalled(Duration::from_millis(1800), None),
            Error::Cancelled,
            Error::Registration(None),
            Error::Registration(Some("Key is invalid".into())),
            Error::Folder(io()),
            Error::Settings(io()),
        ];
        for error in &errors {
            let text = error.to_string();
            assert!(text.starts_with(char::is_uppercase), "{text}");
            assert!(text.ends_with('.') && !text.ends_with(".."), "{text}");
            assert!(!text.contains('\u{2014}'), "{text}");
            assert!(!text.contains("makemkvcon"), "{text}");
            // What MakeMKV said is kept apart, not lost.
            if let Some(detail) = error.detail() {
                assert!(!text.contains(&detail), "{text}");
            }
        }
        assert_eq!(errors[10].to_string(), "MakeMKV could not copy this title.");
        assert_eq!(errors[10].detail(), said);
        assert_eq!(
            errors[12].to_string(),
            "MakeMKV copied 2 titles but could not copy 1 title."
        );
        assert_eq!(
            errors[14].to_string(),
            "MakeMKV made no progress for 10 minutes, so it was stopped."
        );
        assert_eq!(errors[14].detail().as_deref(), Some("during \"Saving\""));
        assert_eq!(
            errors[7].to_string(),
            "MakeMKV could not read this disc. It may be dirty, scratched or upside down. MakeMKV said: Failed to open disc."
        );
        assert_eq!(errors[2].detail().as_deref(), Some("broken pipe"));
        // A staging folder that can't be written to is not put down to
        // MakeMKV, and the system's words are kept.
        assert_eq!(
            errors[20].to_string(),
            "The staging folder could not be read or written."
        );
        assert_eq!(errors[20].detail().as_deref(), Some("broken pipe"));
        // Logs and the terminal get both.
        assert_eq!(
            errors[14].in_full(),
            "MakeMKV made no progress for 10 minutes, so it was stopped. (during \"Saving\")"
        );
        assert_eq!(errors[9].in_full(), errors[9].to_string());
    }

    #[test]
    fn source_arguments() {
        assert_eq!(Source::Disc(0).to_arg(), "disc:0");
        assert_eq!(
            Source::Device("/dev/rdisk5".into()).to_arg(),
            "dev:/dev/rdisk5"
        );
        assert_eq!(
            Source::Iso("/tmp/a b.iso".into()).to_arg(),
            "iso:/tmp/a b.iso"
        );
        assert_eq!(
            Source::Folder("/tmp/VIDEO_TS".into()).to_arg(),
            "file:/tmp/VIDEO_TS"
        );
    }

    #[test]
    fn partial_failure_is_an_error() {
        let log = log(&[
            r#"MSG:5003,0,2,"Failed to save title 1 to file /tmp/out/title_t01.mkv","Failed to save title %1 to file %2","1","/tmp/out/title_t01.mkv""#,
            r#"MSG:5037,260,2,"Copy complete. 1 titles saved, 1 failed.","Copy complete. %1 titles saved, %2 failed.","1","1""#,
        ]);
        match log.rip_result() {
            Err(Error::RipFailed {
                saved: 1,
                failed: 1,
                detail: Some(detail),
            }) => assert!(detail.contains("title 1")),
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[cfg(unix)]
    fn fake_makemkvcon(dir: &Path, body: &str) -> MakeMkv {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("makemkvcon");
        std::fs::write(
            &script,
            format!("#!/bin/sh\n[ \"$1\" = warm-up ] && exit 0\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // macOS checks a program the first time it is run, which takes
        // seconds when many tests each start a new one at once. Get that
        // over with here, before a test starts timing the script.
        let _ = std::process::Command::new(&script).arg("warm-up").status();
        MakeMkv::new(script).with_settings_file(None)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_rip_the_drive_would_not_open_is_tried_once_more() {
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("out");
        // Fails to open the disc the first time it is run, then rips it.
        let body = format!(
            r#"if [ ! -e "{0}/tried" ]; then
  touch "{0}/tried"
  echo 'MSG:5010,0,0,"Failed to open disc","Failed to open disc"'
  exit 1
fi
touch "{1}/title_t00.mkv"
echo 'MSG:5036,0,1,"Copy complete. 1 titles saved.","Copy complete. %1 titles saved.","1"'"#,
            dir.path().display(),
            out.display()
        );
        let makemkv = fake_makemkvcon(dir.path(), &body).with_disc_files(false);

        let summary = makemkv
            .rip(
                &Source::Disc(0),
                TitleSelection::One(0),
                &out,
                None,
                &CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap();

        assert_eq!(summary.saved, 1);
        assert_eq!(summary.files, [out.join("title_t00.mkv")]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_that_cannot_be_made_is_blamed_on_staging_and_makemkv_never_runs() {
        let dir = tempfile::TempDir::new().unwrap();
        // A file where the folder to copy into should go.
        let blocked = dir.path().join("staging");
        std::fs::write(&blocked, "").unwrap();
        let body = format!(r#"touch "{}/ran""#, dir.path().display());
        let makemkv = fake_makemkvcon(dir.path(), &body).with_disc_files(false);

        let result = makemkv
            .rip(
                &Source::Disc(0),
                TitleSelection::One(0),
                &blocked.join("job"),
                None,
                &CancellationToken::new(),
                |_| {},
            )
            .await;

        let Err(error @ Error::Folder(_)) = result else {
            panic!("{result:?}");
        };
        assert!(!error.to_string().contains("MakeMKV"), "{error}");
        assert!(error.detail().is_some());
        assert!(!dir.path().join("ran").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn read_errors_count_only_once_the_copy_is_under_way() {
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("out");
        let read_error = r#"MSG:2003,0,3,"Error 'Scsi error - MEDIUM ERROR:L-EC UNCORRECTABLE ERROR' occurred while reading '/VIDEO_TS/VTS_01_1.VOB' at offset '1048576'","Error '%1' occurred while reading '%2' at offset '%3'","Scsi error","/VIDEO_TS/VTS_01_1.VOB","1048576""#;
        // One while the disc is opened, which is normal; two while saving.
        let body = format!(
            "cat <<'EOF'\nPRGT:5018,0,\"Scanning CD-ROM devices\"\n{read_error}\nPRGT:5024,0,\"Saving to MKV file\"\n{read_error}\n{read_error}\nMSG:5036,0,1,\"Copy complete. 1 titles saved.\",\"Copy complete. %1 titles saved.\",\"1\"\nEOF\ntouch \"{}/title_t00.mkv\"",
            out.display()
        );
        let makemkv = fake_makemkvcon(dir.path(), &body);

        let summary = makemkv
            .rip(
                &Source::Disc(0),
                TitleSelection::One(0),
                &out,
                None,
                &CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap();

        assert_eq!(summary.saved, 1);
        assert_eq!(summary.read_errors, 2);
    }

    /// The events of a rip by a fake `makemkvcon` running `body`, said to
    /// have made no progress after 400 ms.
    #[cfg(unix)]
    async fn rip_events(body: &str) -> Vec<ProgressEvent> {
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("out");
        let body = format!(
            "{body}\necho 'MSG:5036,0,1,\"Copy complete. 1 titles saved.\",\"Copy complete. %1 titles saved.\",\"1\"'\ntouch \"{}/title_t00.mkv\"",
            out.display()
        );
        let makemkv = fake_makemkvcon(dir.path(), &body)
            .with_disc_files(false)
            .with_no_progress_after(Duration::from_millis(400));
        let mut events = Vec::new();
        makemkv
            .rip(
                &Source::Disc(0),
                TitleSelection::One(0),
                &out,
                None,
                &CancellationToken::new(),
                |event| events.push(event),
            )
            .await
            .unwrap();
        events
    }

    #[cfg(unix)]
    fn said_no_progress(events: &[ProgressEvent]) -> Vec<Option<Duration>> {
        events
            .iter()
            .filter_map(|event| match event {
                ProgressEvent::NoProgress(after) => Some(*after),
                _ => None,
            })
            .collect()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_copy_stuck_on_a_scratch_is_said_while_makemkv_keeps_talking() {
        // Saving, then frozen at 10% while the drive retries: MakeMKV says a
        // different thing about it every 50 ms, so it is never silent long
        // enough to count as stalled. Then it moves on again.
        let body = r#"echo 'PRGT:5024,0,"Saving to MKV file"'
echo 'PRGV:6553,6553,65536'
i=0
while [ $i -lt 24 ]; do
  echo "MSG:2003,0,3,\"Error 'Scsi error - MEDIUM ERROR' occurred while reading '/VIDEO_TS/VTS_01_1.VOB' at offset '$i'\",\"x\",\"y\",\"z\",\"$i\""
  i=$((i+1)); sleep 0.05
done
echo 'PRGV:13107,13107,65536'"#;

        let events = rip_events(body).await;

        let read_errors = events
            .iter()
            .filter(|e| matches!(e, ProgressEvent::ReadError))
            .count();
        assert_eq!(read_errors, 24);
        assert_eq!(
            said_no_progress(&events),
            [Some(Duration::from_millis(400)), None],
            "said once it was stuck, and once it moved on"
        );
        // The count was told as it went, before the copy moved on.
        let first_said = events
            .iter()
            .position(|e| matches!(e, ProgressEvent::NoProgress(Some(_))))
            .unwrap();
        assert!(
            events[..first_said]
                .iter()
                .any(|e| matches!(e, ProgressEvent::ReadError))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_line_cut_in_two_by_the_no_progress_mark_is_read_whole() {
        // Half a read error, then quiet past the 400 ms mark, then the rest
        // of it: the half read before the mark is not lost.
        let body = r#"echo 'PRGT:5024,0,"Saving to MKV file"'
echo 'PRGV:6553,6553,65536'
printf 'MSG:2003,0,3,"Error '"'"'Scsi error - MEDIUM ERROR'"'"' occurred while reading '
sleep 0.7
echo "'/VIDEO_TS/VTS_01_1.VOB' at offset '1'\",\"x\",\"y\",\"z\",\"1\""
echo 'PRGV:13107,13107,65536'"#;

        let events = rip_events(body).await;

        let read_errors = events
            .iter()
            .filter(|e| matches!(e, ProgressEvent::ReadError))
            .count();
        assert_eq!(read_errors, 1, "{events:?}");
        assert_eq!(
            said_no_progress(&events),
            [Some(Duration::from_millis(400)), None],
            "{events:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn no_progress_is_never_said_while_a_disc_is_opened_or_unlocked() {
        // Quiet while opening the disc, and while unlocking it during the
        // save, each for longer than the mark's 400 ms.
        let body = r#"echo 'PRGT:5018,0,"Scanning CD-ROM devices"'
sleep 0.9
echo 'PRGT:5024,0,"Saving to MKV file"'
echo 'PRGC:3104,0,"Decrypting data"'
sleep 0.9
echo 'PRGC:5017,0,"Saving title 1"'
echo 'PRGV:65536,65536,65536'"#;

        let events = rip_events(body).await;

        assert_eq!(said_no_progress(&events), [], "{events:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_makemkv_that_will_not_exit_is_not_waited_for() {
        let dir = tempfile::TempDir::new().unwrap();
        // Says it is done, closes its output, and hangs about.
        let makemkv = fake_makemkvcon(
            dir.path(),
            "echo 'MSG:5036,0,1,\"Copy complete.\",\"\",\"1\"'\nexec >&-\nexec sleep 30",
        );
        let mut lines = 0;
        let cancel = CancellationToken::new();
        let run = makemkv.run(
            vec!["mkv".into()],
            Duration::from_secs(20),
            &cancel,
            |_, _| lines += 1,
        );

        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("returned without waiting for it to exit")
            .unwrap();
        assert_eq!(lines, 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn makemkv_repeating_itself_counts_as_stuck() {
        let dir = tempfile::TempDir::new().unwrap();
        let makemkv = fake_makemkvcon(
            dir.path(),
            r#"echo 'PRGT:5018,0,"Scanning CD-ROM devices"'; echo 'PRGC:3404,0,"Opening DVD disc"'; while true; do echo 'PRGV:16384,200,65536'; sleep 0.02; done"#,
        );
        let result = makemkv
            .run(
                Vec::new(),
                Duration::from_millis(1500),
                &CancellationToken::new(),
                |_, _| {},
            )
            .await;
        let Err(error @ Error::Stalled(..)) = result else {
            panic!("{result:?}");
        };
        let text = error.detail().unwrap_or_default();
        assert!(
            text.contains(r#"during "Scanning CD-ROM devices", step "Opening DVD disc" at 25%"#),
            "{text}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn makemkv_making_progress_is_left_to_finish() {
        let dir = tempfile::TempDir::new().unwrap();
        let makemkv = fake_makemkvcon(
            dir.path(),
            r#"i=0; while [ $i -lt 40 ]; do echo "PRGV:$i,$i,65536"; i=$((i+1)); sleep 0.02; done"#,
        );
        let result = makemkv
            .run(
                Vec::new(),
                Duration::from_millis(1500),
                &CancellationToken::new(),
                |_, _| {},
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn a_backup_counts_as_done_only_when_makemkv_says_so_cleanly() {
        let done = r#"MSG:5070,0,0,"Backup done","Backup done""#;
        let hash = r#"MSG:5079,0,1,"Backup done but hash check failed for 3 files","x","3""#;
        let failed = r#"MSG:5080,0,0,"Backup failed.","Backup failed.""#;
        assert!(log(&[done]).backup_result().is_ok());
        assert!(
            log(&["MSG:5081,0,0,\"Backup done.\",\"x\""])
                .backup_result()
                .is_ok()
        );
        let Err(Error::RipFailed { detail, .. }) = log(&[done, hash]).backup_result() else {
            panic!("a failed check is not a backup");
        };
        assert!(detail.unwrap().contains("hash check"));
        assert!(log(&[failed]).backup_result().is_err());
        assert!(log(&[]).backup_result().is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_disc_is_backed_up_into_a_fresh_folder() {
        let dir = tempfile::TempDir::new().unwrap();
        let script = r#"for a in "$@"; do last="$a"; done
ls "$last" > "$last/../seen"; mkdir -p "$last/VIDEO_TS"
echo 'MSG:5070,0,0,"Backup done","Backup done"'"#;
        let makemkv = fake_makemkvcon(dir.path(), script);
        let out = dir.path().join("backup");
        // Left from an earlier attempt: MakeMKV would refuse the folder.
        std::fs::create_dir_all(out.join("VIDEO_TS")).unwrap();
        std::fs::write(out.join("old.txt"), "x").unwrap();

        let folder = makemkv
            .backup(0, &out, &CancellationToken::new(), |_| {})
            .await
            .unwrap();

        assert_eq!(folder, out.join("VIDEO_TS"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("seen")).unwrap(),
            ""
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn makemkv_is_given_longer_to_work_out_a_discs_keys() {
        let dir = tempfile::TempDir::new().unwrap();
        // Silent for longer than the usual allowance, as on a real disc.
        let quiet = r#"echo 'PRGC:3104,0,"Decrypting data"'; sleep 2.5; echo 'TCOUNT:1'"#;
        let makemkv = fake_makemkvcon(dir.path(), quiet);
        // Generous enough for the script to start on a busy computer.
        let usual = Duration::from_millis(1500);
        let run = |decrypting| {
            let makemkv = makemkv.clone();
            async move {
                let limits = Limits {
                    decrypting,
                    ..Limits::new(usual)
                };
                makemkv
                    .run_with(Vec::new(), limits, &CancellationToken::new(), |_| {})
                    .await
            }
        };
        assert!(run(Duration::from_secs(20)).await.is_ok());
        // It is not waited for without end, though.
        let Err(Error::Stalled(after, Some(doing))) = run(Duration::from_millis(1800)).await else {
            panic!("expected a stall");
        };
        assert_eq!(after, Duration::from_millis(1800));
        assert!(doing.contains("Decrypting data"), "{doing}");
    }

    #[test]
    fn a_drive_that_will_not_unlock_a_disc_is_said_in_plain_words() {
        let refused = "Error 'Scsi error - ILLEGAL REQUEST:READ OF SCRAMBLED SECTOR WITHOUT AUTHENTICATION' occurred while reading 'DVD+R-DL ASUS' at offset '1048576'";
        let error = open_error(Some(refused.to_owned()));
        assert!(matches!(error, Error::DiscLocked));
        assert!(error.to_string().contains("unplug the drive"));

        // Anything else keeps MakeMKV's own words.
        let other = open_error(Some("Error 'Scsi error - NOT READY'".to_owned()));
        assert!(matches!(other, Error::OpenFailed(Some(_))));
        assert!(matches!(open_error(None), Error::OpenFailed(None)));
    }

    #[test]
    fn open_failure_says_what_makemkv_said_before_it() {
        let log = log(&[
            r#"MSG:1005,0,1,"MakeMKV v2.0.0 started","%1 started","MakeMKV v2.0.0""#,
            r#"MSG:2003,0,3,"Error 'Scsi error - NOT READY' occurred while reading","x","y""#,
            r#"MSG:2010,0,1,"Optical drive opened in OS access mode.","x","y""#,
            r#"MSG:5010,0,0,"Failed to open disc","Failed to open disc""#,
        ]);
        let Err(Error::OpenFailed(Some(detail))) = log.rip_result() else {
            panic!("expected the earlier message as the detail");
        };
        assert_eq!(
            detail,
            "Error 'Scsi error - NOT READY' occurred while reading"
        );
    }

    #[test]
    fn news_of_an_update_is_not_why_a_disc_would_not_open() {
        let log = log(&[
            r#"MSG:1005,0,1,"MakeMKV v2.0.0 started","%1 started","MakeMKV v2.0.0""#,
            r#"MSG:5075,0,2,"The new version 2.1.0 is available for download at http://www.makemkv.com/download/","x","2.1.0","y""#,
            r#"MSG:5010,0,0,"Failed to open disc","Failed to open disc""#,
        ]);
        let Err(error @ Error::OpenFailed(None)) = log.rip_result() else {
            panic!("expected no reason to be given");
        };
        assert!(error.to_string().ends_with("scratched or upside down."));
    }

    #[test]
    fn our_own_makemkv_is_not_someone_else() {
        let ours = Ours::new(Some(u32::MAX));
        assert!(OURS.lock().unwrap().contains(&u32::MAX));
        drop(ours);
        assert!(!OURS.lock().unwrap().contains(&u32::MAX));
    }

    #[test]
    fn an_ended_trial_does_not_undo_a_copy_that_worked() {
        for code in [codes::EVALUATION_ENDED, codes::SHAREWARE_UNAVAILABLE] {
            let line = format!(r#"MSG:{code},0,0,"Evaluation period has expired","x""#);
            let log = log(&[
                &line,
                r#"MSG:5036,260,1,"Copy complete. 1 titles saved.","x","1""#,
            ]);
            assert!(log.check_usable().is_ok());
            assert_eq!(log.rip_result().unwrap(), (1, 0));
        }
    }

    #[test]
    fn an_ended_trial_explains_a_disc_makemkv_would_not_open() {
        let open_failed = r#"MSG:5010,0,0,"Failed to open disc","Failed to open disc""#;
        let reminder = r#"MSG:5052,0,0,"Evaluation period has expired.","x""#;
        let refused = r#"MSG:5055,0,0,"Evaluation period has expired, shareware functionality unavailable.","x""#;

        assert!(matches!(
            log(&[reminder, open_failed]).rip_result(),
            Err(Error::EvaluationExpired)
        ));
        assert!(matches!(
            log(&[refused]).rip_result(),
            Err(Error::EvaluationExpired)
        ));
        // The reminder alone says nothing about why a copy fell short.
        assert!(matches!(
            log(&[
                reminder,
                r#"MSG:5037,0,2,"Copy complete. 1 titles saved, 1 failed.","x","1","1""#
            ])
            .rip_result(),
            Err(Error::RipFailed { .. })
        ));
        assert!(log(&[reminder]).refusal().is_none());
    }

    #[test]
    fn an_expired_key_is_named_as_the_reason() {
        let expired = r#"MSG:5073,0,0,"Your temporary key has expired and was removed. Please restart the application.","x""#;
        // On its own it stops nothing: MakeMKV may well carry on without a key.
        assert!(log(&[expired]).check_usable().is_ok());
        assert!(matches!(
            log(&[expired]).rip_result(),
            Err(Error::KeyExpired)
        ));
        assert_eq!(
            log(&[
                expired,
                r#"MSG:5036,260,1,"Copy complete. 1 titles saved.","x","1""#
            ])
            .rip_result()
            .unwrap(),
            (1, 0)
        );
        // Without its key an old version stops working: the key is the news.
        let too_old = r#"MSG:5021,0,0,"This application version is too old","x""#;
        assert!(matches!(
            log(&[expired, too_old]).check_usable(),
            Err(Error::KeyExpired)
        ));
    }

    #[test]
    fn version_too_old() {
        let log = log(&[r#"MSG:5021,0,0,"This application version is too old","x""#]);
        assert!(matches!(log.check_usable(), Err(Error::VersionTooOld)));
    }

    #[test]
    fn no_completion_message_is_a_failure() {
        let log = log(&[r#"MSG:1005,0,1,"MakeMKV started","%1 started","MakeMKV""#]);
        assert!(matches!(
            log.rip_result(),
            Err(Error::RipFailed {
                saved: 0,
                failed: 0,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn missing_executable_is_reported() {
        let mkv = MakeMkv::new("/nonexistent/makemkvcon");
        assert!(matches!(mkv.list_drives().await, Err(Error::NotFound(_))));
    }

    #[test]
    fn progress_fraction_is_clamped() {
        assert_eq!(fraction(0, 65536), 0.0);
        assert_eq!(fraction(32768, 65536), 0.5);
        assert_eq!(fraction(70000, 65536), 1.0);
    }
}
