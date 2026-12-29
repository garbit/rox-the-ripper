//! The drive loop, the per-disc pipeline and the filing queue.
//!
//! Two things run side by side. The drive loop is the only code that starts
//! `makemkvcon`, so two copies never touch the drive at once. The filing queue
//! moves finished rips into the library, so a slow copy to a network share
//! never holds up the next disc.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::{Notify, broadcast};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::from_discdb;
use super::model::{
    Activity, Blocker, CopyFacts, DiscItemKind, DiscItemState, DriveInfo, DriveStatus, Event,
    IfFilmFiled, InTheWay, Job, JobKind, JobState, JoinOffer, MovieChoice, Notice, NoticeKind,
    OnTheBox, Progress, ReviewReason, RippedTitle, Snapshot, Stage, Status, SubtitleSearch,
    SubtitleStep, season_note,
};
use super::pipeline::{
    self, DiscReader, FileProbe, FilingPlan, FromBackup, HeldFilm, Library, Pipeline,
    PipelineError, PipelineEvent, Prepared, Ripped, SCAN_LOG_FILE, Tray, check_running_time,
};
use super::store;
use crate::classify::{DiscKind, DropReason, MIN_FEATURE_SECS, TitleFacts, classify};
use crate::fsutil::{Access, write_atomic};
use crate::identify::SeriesCandidate;
use crate::identify::dialogue::Spoken;
use crate::identify::discdb::{DiscDatabase, DiscDb};
use crate::identify::opensubtitles::{Allowance, DialogueError, DialogueSource, OpenSubtitles};
use crate::identify::tv_set::{SetDisc, place};
use crate::identify::{
    EpisodeTitle, Metadata, MetadataError, MovieDetails, MovieEvidence, MovieSummary, Season,
    SeriesDetails, SeriesSummary, Tmdb, TvDoubt, TvEvidence, TvIdentification, TvMetadata,
    WholeDisc, best_label, carries_on_from_library, identify_movie, identify_tv,
};
use crate::library::catalogue::parse_name;
use crate::library::join;
use crate::library::refile::RefileReport;
use crate::library::{
    Halt, LIBRARY_MARKER, MoveError, MoveOutcome, MovieName, SeriesName, already_filed,
    check_library_root, filed_episodes, find_episode_code, last_filed_episode, mark_library_root,
    move_into_library_via, partial_copy, partial_copy_for,
};
use crate::makemkv::{self, Drive, DriveState, MakeMkv, ProgressEvent, codes, config_file};
use crate::media::read_text::{SpokenError, spoken_lines};
use crate::outbound;
use crate::platform::{self, DiscLabel, EjectError, OpticalDrive};
use crate::settings::{Settings, SettingsError};

/// At most this many progress updates a second reach the user interface.
const PROGRESS_GAP: Duration = Duration::from_millis(200);
/// Speed is measured over this much of the most recent copying, so a slow
/// start or a pause between titles stops counting once it is past.
const SPEED_WINDOW: Duration = Duration::from_secs(60);
/// Copying watched for less than this gives no speed yet.
const SPEED_MIN_SPAN: Duration = Duration::from_secs(10);
/// A drive whose read has just been cut short (a stalled scan, a cancelled
/// rip) can refuse to open for a good few seconds, so keep asking.
const EJECT_ATTEMPTS: u32 = 15;
/// How many looks, half an eject retry apart, a disc is given to leave the
/// drive once an eject has been accepted.
const EJECT_CHECKS: u32 = 8;
/// How many times an eject may be accepted with the disc staying put.
const EJECT_UNMOVED: u32 = 3;
/// At most this many subtitle files are fetched to work out one disc. The
/// service allows far fewer a day; this only stops a long series being
/// asked for whole.
const DIALOGUE_FETCHES: usize = 40;

/// The parts of the outside world the engine needs, so tests can stand in for
/// TMDB and the drive tray.
pub trait Host: Send + Sync + 'static {
    type Meta: Metadata + TvMetadata;
    type Discs: DiscDatabase;

    fn metadata(&self, settings: &Settings) -> Result<Self::Meta, MetadataError>;

    /// TheDiscDB, when the settings turn its lookup on.
    fn discdb(&self, settings: &Settings) -> Option<Self::Discs>;

    /// Where published episode subtitles come from: OpenSubtitles, when the
    /// settings hold a key for it.
    fn dialogue(&self, settings: &Settings) -> Option<impl DialogueSource> {
        settings
            .opensubtitles_api_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            // A client that cannot be built is the same as no key.
            .and_then(|key| OpenSubtitles::new(key).ok())
            .map(|client| {
                client.with_account(
                    settings
                        .opensubtitles_username
                        .as_deref()
                        .unwrap_or_default(),
                    settings
                        .opensubtitles_password
                        .as_deref()
                        .unwrap_or_default(),
                )
            })
    }

    /// What is said near the start of a ripped title, read off its subtitle
    /// pictures. `language` is a tag such as `en-GB`.
    fn spoken(
        &self,
        file: &Path,
        language: &str,
    ) -> impl Future<Output = Result<Vec<String>, SpokenError>> + Send {
        spoken_lines(file.to_owned(), language.to_owned())
    }

    /// Open the drive tray.
    fn eject(&self, device: Option<&str>) -> impl Future<Output = Result<(), EjectError>> + Send;

    /// True while a `makemkvcon` left over from before the app last closed is
    /// still writing into `dir`.
    fn rip_running_into(&self, dir: &Path) -> impl Future<Output = bool> + Send {
        platform::makemkv_writing_into(dir)
    }

    /// The mount point of the disk or share `dir` is on, when that is not
    /// connected; `None` when it is, or when `dir` is not on one (see
    /// [`crate::fsutil::missing_volume`]).
    fn missing_volume(&self, dir: &Path) -> impl Future<Output = Option<PathBuf>> + Send {
        let dir = dir.to_owned();
        async move {
            tokio::task::spawn_blocking(move || crate::fsutil::missing_volume(&dir))
                .await
                .ok()
                .flatten()
        }
    }

    /// A mark that stays the same while one disc sits in the drive `device`,
    /// read without waking the drive; `None` when there is no disc or no
    /// cheap way to tell.
    fn disc_mark(&self, device: &str) -> Option<String> {
        platform::disc_mark(device)
    }

    /// TheDiscDB's fingerprint of the disc mounted from `device`, which
    /// tells one disc from another with the same label. Read from the list
    /// of the disc's files, so it is quick. `None` when it is not mounted.
    fn disc_fingerprint(
        &self,
        device: Option<&str>,
    ) -> impl Future<Output = Option<String>> + Send {
        pipeline::disc_fingerprint(device)
    }

    /// The system's own view of the optical drives and loaded discs, which
    /// changes when either does, read without sending the drives anything;
    /// `None` when there is no such view. While it stays the same and no
    /// disc was found, MakeMKV is not asked to look again.
    fn optical_view(&self) -> impl Future<Output = Option<String>> + Send {
        std::future::ready(None)
    }

    /// Each optical drive and the disc the system has finished loading in
    /// it, read without sending the drives anything; `None` when that cannot
    /// be told. With it, a disc put in a drive MakeMKV has already listed is
    /// started on at once, without MakeMKV being asked to list the drives
    /// again: a listing opens every drive, and takes about a minute while
    /// another drive is ripping.
    fn optical_drives(&self) -> impl Future<Output = Option<Vec<OpticalDrive>>> + Send {
        std::future::ready(None)
    }

    /// The label of the disc the system has mounted from `device`, which is
    /// what MakeMKV calls the disc too, where that can be trusted.
    fn disc_label(&self, device: &str) -> impl Future<Output = DiscLabel> + Send {
        let _ = device;
        std::future::ready(DiscLabel::NotMounted)
    }

    /// Whether a disc is in `device`, where that can be told without waking
    /// the drive; `None` where it cannot.
    fn disc_present(&self, device: &str) -> Option<bool> {
        let _ = device;
        None
    }

    /// True while the screen is locked and the system will not let a disc
    /// out of its drive.
    fn screen_locked(&self) -> impl Future<Output = bool> + Send {
        std::future::ready(false)
    }
}

/// The real thing: TMDB over the network and this computer's drive.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemHost;

impl Host for SystemHost {
    type Meta = Tmdb;
    type Discs = DiscDb;

    fn discdb(&self, settings: &Settings) -> Option<DiscDb> {
        // A client that cannot be built just means no lookup.
        settings.discdb.then(|| DiscDb::new().ok()).flatten()
    }

    fn metadata(&self, settings: &Settings) -> Result<Tmdb, MetadataError> {
        Tmdb::new(
            settings.tmdb_credential.as_deref().unwrap_or_default(),
            &settings.language,
        )
    }

    async fn eject(&self, device: Option<&str>) -> Result<(), EjectError> {
        platform::eject(device).await
    }

    async fn optical_view(&self) -> Option<String> {
        platform::optical_view().await
    }

    async fn optical_drives(&self) -> Option<Vec<OpticalDrive>> {
        platform::optical_drives().await
    }

    async fn disc_label(&self, device: &str) -> DiscLabel {
        platform::disc_label(device).await
    }

    fn disc_present(&self, device: &str) -> Option<bool> {
        platform::disc_present(device)
    }

    async fn screen_locked(&self) -> bool {
        platform::screen_locked().await
    }
}

/// Where the app keeps its own files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub settings: PathBuf,
    pub jobs: PathBuf,
}

impl AppPaths {
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            settings: dir.join("settings.json"),
            jobs: dir.join("jobs.json"),
        }
    }

    /// The standard location for this user.
    pub fn standard() -> Option<Self> {
        let settings = Settings::default_path()?;
        Some(Self::in_dir(settings.parent()?))
    }
}

/// Timings. The defaults suit a real drive; tests shorten them.
#[derive(Debug, Clone)]
pub struct Options {
    /// Pause between drive polls while idle.
    pub poll_interval: Duration,
    /// Pause between checks while something blocks ripping.
    pub blocked_interval: Duration,
    /// How often to look for a library folder that was unavailable.
    pub library_retry: Duration,
    /// Pause before asking a busy drive to eject again.
    pub eject_retry: Duration,
    /// MakeMKV's own settings file, which is rewritten for the length of each
    /// rip to choose audio and subtitle tracks. `None` leaves it alone, and
    /// every track is then kept.
    pub makemkv_settings_file: Option<PathBuf>,
    /// Whether a disc's own files are read once it is mounted (for its
    /// TheDiscDB fingerprint). Tests turn it off: their drives are made up,
    /// and must never lead to a real disc in this computer's drive.
    pub read_disc_files: bool,
    /// Whether to stop the computer going to sleep while a disc is read.
    /// Off in tests.
    pub keep_awake: bool,
    /// Connect a library's network share again when it has dropped out.
    pub reconnect_shares: bool,
    /// How long a finished disc is kept in mind once the system's records,
    /// and not a drive listing, say it has left its drive. A disc with its
    /// fingerprint turning up there meanwhile is taken to be the same disc,
    /// never let go, and is not ripped again. After that it is taken to
    /// have been put back, as when a listing sees the drive empty. A disc
    /// whose rip did not finish well is never kept in mind so: put back, it
    /// is tried again.
    pub let_go_grace: Duration,
    /// How long a copy may go without moving on before the window says so
    /// (see [`makemkv::NO_PROGRESS`]).
    pub no_progress_after: Duration,
}

/// The default [`Options::let_go_grace`].
const LET_GO_GRACE: Duration = Duration::from_secs(60);

impl Default for Options {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(3),
            blocked_interval: Duration::from_secs(30),
            library_retry: Duration::from_secs(15),
            eject_retry: Duration::from_secs(2),
            makemkv_settings_file: config_file::default_path(),
            read_disc_files: true,
            keep_awake: true,
            reconnect_shares: true,
            let_go_grace: LET_GO_GRACE,
            no_progress_after: makemkv::NO_PROGRESS,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("that disc is no longer in the list")]
    UnknownJob,
    #[error("that disc has moved on, so nothing was changed")]
    WrongState,
    #[error("that title was not ripped")]
    UnknownTitle,
    #[error("choose the series first")]
    NoSeries,
    #[error("add an OpenSubtitles API key in Settings first")]
    NoSubtitleKey,
    #[error("{0}")]
    Subtitles(String),
    #[error("a disc is being read; stop it first")]
    Busy,
    #[error(
        "with more than one drive connected, the app can't tell which tray this is; press the button on the drive instead"
    )]
    WhichTray,
    #[error("could not look it up: {0}")]
    Lookup(String),
    #[error("TMDB refused your key; enter a new one in Settings")]
    TmdbRefused,
    #[error("{0}")]
    Makemkv(String),
    #[error("this rip is being joined onto its film; wait for that to finish")]
    Joining,
    #[error("give at least one title its episode number")]
    NoEpisodes,
    #[error("two titles were given episode {0}")]
    SameEpisode(u32),
    #[error("TMDB lists no episode {1} in season {0} of that series")]
    NoSuchEpisode(u32, u32),
    #[error("episode {0} is already in the library, at {1}; nothing was replaced")]
    EpisodeFiled(u32, String),
    #[error(
        "every one of these episodes is already in the library; replace them, or discard this rip"
    )]
    AllFiled,
    #[error(transparent)]
    Join(#[from] join::JoinError),
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    Eject(#[from] EjectError),
    #[error(
        "the disk or network share this folder is on ({0}) isn't connected; connect it and try again"
    )]
    NotConnected(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// What one attempt to place a disc by its subtitles read and compared,
/// kept beside the fetched subtitle files.
#[derive(Debug, Default, serde::Serialize)]
struct SubtitleRecord {
    job_id: String,
    /// When, in seconds since 1970.
    at: u64,
    series_id: u64,
    outcome: String,
    compared: Vec<SubtitlesCompared>,
    read: Vec<SubtitlesRead>,
}

/// One title's subtitles against one episode's published ones.
#[derive(Debug, serde::Serialize)]
struct SubtitlesCompared {
    title_id: u32,
    season: u32,
    episode: u32,
    /// The share of what the title says that the episode also says.
    share: f32,
    same: bool,
}

/// The subtitle lines read off one title.
#[derive(Debug, serde::Serialize)]
struct SubtitlesRead {
    title_id: u32,
    lines: Vec<String>,
}

/// Which episode one ripped title is, as a person said: `last_episode` for a
/// title that holds a run of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub struct EpisodeAnswer {
    pub title_id: u32,
    pub episode: u32,
    #[serde(default)]
    pub last_episode: Option<u32>,
}

/// Where a library file waits while the rip replacing it is filed: beside
/// it, hidden, and without an ending a media server would list.
fn set_aside(old: &Path) -> PathBuf {
    let name = old.file_name().unwrap_or_default().to_string_lossy();
    old.with_file_name(format!(".{name}.being-replaced"))
}

/// What to do with a title whose episode is already in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IfFiled {
    /// Leave the library's file alone and delete this rip of the episode.
    Keep,
    /// Put this rip in its place: the library's file goes once this one is
    /// safely filed.
    Replace,
}

/// An episode a rip holds that the library has already.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FiledEpisode {
    pub title_id: u32,
    pub episode: u32,
    pub path: PathBuf,
}

/// Where the titles of a rip go as episodes of a series.
struct EpisodePlan {
    series: SeriesSummary,
    /// Each title's episode, its place in the library, and the file that is
    /// already there for it, if one is.
    places: Vec<(EpisodeAnswer, PathBuf, Option<PathBuf>)>,
}

/// Handle on the running app. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    paths: AppPaths,
    options: Options,
    shared: Mutex<Shared>,
    /// Serializes writes of the job list so an older copy never lands last.
    save_lock: Mutex<()>,
    /// Held from reading the settings to saving them, so two changes made
    /// at once never undo each other.
    settings_lock: Mutex<()>,
    events: broadcast::Sender<Event>,
    /// Wakes the drive loop before its pause is over.
    wake: Notify,
    /// Wakes the filing queue.
    filing: Notify,
    /// Wakes the loop that looks up again every rip TMDB could not be
    /// asked about, once a key has been accepted.
    relookup: Notify,
    /// Held while those rips are being looked up again, so it is done once
    /// at a time.
    relooking: tokio::sync::Mutex<()>,
    /// The last key TMDB accepted when it was checked before saving, so a
    /// key saved without that check is told from one that passed it.
    tmdb_tested: Mutex<Option<String>>,
    /// Held while a library's network share is being connected again.
    reconnecting: tokio::sync::Mutex<()>,
    shutdown: CancellationToken,
    warnings: Vec<String>,
    /// Raised by any MakeMKV run that is told its key has expired.
    key_expired: Arc<AtomicBool>,
}

struct Shared {
    settings: Settings,
    /// Newest first.
    jobs: Vec<Job>,
    status: Status,
    /// Drives with a disc being scanned or ripped, by MakeMKV's drive
    /// number: the job, and what cancels it.
    busy: BTreeMap<u32, (String, CancellationToken)>,
    /// Per drive, the label of a disc still in it after being dealt with,
    /// so it is not ripped again.
    handled: BTreeMap<u32, Handled>,
    /// Per drive, a finished disc that the system's records alone say has
    /// gone, with no drive listing to bear them out. For a while a disc with
    /// its fingerprint turning up there is taken to be it, never let go.
    let_go: BTreeMap<u32, LetGo>,
    /// Drives whose disc a person asked to have ripped again: it is ripped
    /// even if the library is found to hold its film already.
    insisted: BTreeSet<u32>,
    /// Labels of discs passed over because their film is in the library
    /// already, which a person asked for all the same: ripped when next
    /// put in.
    wanted_anyway: BTreeSet<String>,
    /// TV rips a person stopped part-way, asking to keep the episodes
    /// already copied (see [`Engine::stop_and_keep`]).
    keep_copied: BTreeSet<String>,
    /// Every drive as last seen, with its device and what it is doing.
    drives: BTreeMap<u32, DriveSlot>,
    /// Drives listed at least once this session.
    seen: BTreeSet<u32>,
    /// Whether MakeMKV has listed the drives yet this session, whatever it
    /// found.
    listed_once: bool,
    /// Per drive, when it was first listed in its present stretch of being
    /// connected and how many discs it has been given since. A drive that
    /// drops out of a listing starts afresh.
    connected: BTreeMap<u32, (u64, u32)>,
    /// How many drives the last listing found.
    drive_count: usize,
    /// Counts discs finished with. A drive listing started before the
    /// latest one finished may still show that disc in its drive (the tray
    /// opened while MakeMKV was looking), so it is not acted on.
    finished_discs: u64,
    /// The only drive, while a disc that has been dealt with sits in it.
    /// Until that disc goes, MakeMKV is not asked about the drive: each
    /// listing reads the disc and would keep it spinning.
    resting: Option<Resting>,
    /// The system's view of the drives (see [`Host::optical_view`]) taken
    /// just before the last listing that caught no drive part-way. Until the
    /// view changes, MakeMKV is not asked again, even while another drive
    /// rips: asking a drive that is loading a disc can make it give up and
    /// eject the disc.
    quiet: Option<String>,
    /// The drives the system knew of (see [`platform::drives_in_view`]) at
    /// the last listing. A single drive is otherwise left alone while it
    /// rips or holds a finished disc; another drive plugged in meanwhile
    /// shows here, and is the one reason to look anyway.
    listed_drives: Option<String>,
    /// How the system's records of the drives line up with MakeMKV's
    /// numbering of them, and the disc each held when last understood.
    /// Learnt at a drive listing; with it a change in the system's view is
    /// followed without another listing.
    known: Option<KnownDrives>,
    /// Discs the system has loaded but not yet mounted, so not yet named,
    /// by registry id: how many looks each has been waited for.
    arriving: BTreeMap<String, u32>,
    /// Drives holding a finished disc that the system would not let go
    /// because the screen was locked. The tray is opened once it is unlocked,
    /// if the disc noted in `handled` is still there.
    owed_tray: BTreeSet<u32>,
    /// Set when MakeMKV would not read a disc for want of a key or a newer
    /// version. Nothing is asked of the drive until a person has acted
    /// (`check_again`): asking again would only spin the disc and fail.
    refusal: Option<Blocker>,
    /// When a library's share was last asked to connect again, so a NAS that
    /// is switched off is not asked every few seconds.
    reconnect_tried: Option<Instant>,
    /// An unasked attempt was refused; no more until a person asks or the
    /// library is seen again.
    reconnect_refused: bool,
    /// When the libraries' shares were last noted, and for which folders.
    shares_noted: Option<(Instant, [PathBuf; 2])>,
    /// Jobs whose rip is being joined onto a film in the library right now.
    joining: BTreeSet<String>,
    /// Films being copied whose disc's other titles can still be asked for
    /// (see [`Engine::also_copy`]): from when the copy begins until nothing
    /// more will be copied from the disc. Not kept between sessions, as the
    /// disc's task is not either.
    offers: BTreeSet<String>,
    /// Rips being copied into the library that a person asked to let the
    /// next one go first: each copy gives up for now, keeping what it
    /// copied, and is queued again behind the rest.
    yielding: BTreeSet<String>,
}

/// The drives as the system's records and MakeMKV's listing both had them.
struct KnownDrives {
    /// The drives the system knew of then ([`platform::drives_in_view`]):
    /// a drive plugged in or taken away since, and this no longer holds.
    drives: String,
    /// By the drive's registry id.
    by_id: BTreeMap<String, KnownDrive>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KnownDrive {
    /// MakeMKV's number for the drive.
    index: u32,
    /// MakeMKV's name for it.
    name: String,
    /// The registry id of the disc in it when last understood.
    disc: Option<String>,
}

/// What came of following a change in the system's view of the drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Followed {
    /// Every difference is accounted for: nothing to ask MakeMKV.
    Settled,
    /// A disc has loaded and is not yet mounted: look again in a moment.
    Arriving,
    /// A drive that was reading has lost its disc and is finishing up: look
    /// again once it has.
    Finishing,
    /// Not something the system's records explain: ask MakeMKV.
    Unclear,
    /// Paused part-way through: nothing more is started, and the view is
    /// followed afresh once ripping carries on.
    Paused,
}

/// How many looks a loaded disc is given to be mounted, and so named,
/// before MakeMKV is asked what it is. A second or so is usual.
const LABEL_LOOKS: u32 = 10;

/// Whether the job that finished `handled`'s disc dealt with it: not one
/// that failed, was stopped or was thrown away, which a person putting the
/// disc back wants tried again. Nor one no longer in the list.
fn dealt_with(jobs: &[Job], handled: &Handled) -> bool {
    let Some(id) = handled.job.as_deref() else {
        return false;
    };
    jobs.iter().any(|job| {
        job.id == id
            && !matches!(
                job.state,
                JobState::Failed
                    | JobState::Cancelled
                    | JobState::Interrupted
                    | JobState::Discarded
            )
    })
}

/// Line the system's records of the drives up with MakeMKV's listing of
/// them: which registry entry is which of MakeMKV's numbers. A drive with a
/// disc in it is known by the disc both name; one without, by how it was
/// lined up `before`, or by being the only one left over. `None` when that
/// does not place every drive.
fn line_up(
    system: &[OpticalDrive],
    listed: &[Drive],
    before: Option<&KnownDrives>,
) -> Option<BTreeMap<String, KnownDrive>> {
    if system.len() != listed.len() {
        return None;
    }
    let mut by_id: BTreeMap<String, KnownDrive> = BTreeMap::new();
    let mut unplaced: Vec<&Drive> = Vec::new();
    for drive in listed {
        let by_disc = drive
            .device
            .as_deref()
            .filter(|_| drive.state == DriveState::Inserted)
            .and_then(|device| {
                system.iter().find(|entry| {
                    entry
                        .disc
                        .as_ref()
                        .is_some_and(|disc| platform::same_disc_node(&disc.device, device))
                })
            });
        if by_disc.is_none() && drive.state == DriveState::Inserted && drive.device.is_some() {
            // MakeMKV saw a disc the system has no record of: one of them is
            // out of date.
            return None;
        }
        let as_before = || {
            let (id, _) = before?
                .by_id
                .iter()
                .find(|(_, known)| known.index == drive.index)?;
            system.iter().find(|entry| entry.id == *id)
        };
        let Some(entry) = by_disc.or_else(as_before) else {
            unplaced.push(drive);
            continue;
        };
        let known = KnownDrive {
            index: drive.index,
            name: drive.drive_name.clone(),
            disc: by_disc
                .and_then(|entry| entry.disc.as_ref())
                .map(|disc| disc.id.clone()),
        };
        if by_id.insert(entry.id.clone(), known).is_some() {
            // Two of MakeMKV's drives cannot be the same one.
            return None;
        }
    }
    let spare: Vec<&OpticalDrive> = system
        .iter()
        .filter(|entry| !by_id.contains_key(&entry.id))
        .collect();
    match (unplaced.as_slice(), spare.as_slice()) {
        ([], []) => {}
        ([drive], [entry]) => {
            by_id.insert(
                entry.id.clone(),
                KnownDrive {
                    index: drive.index,
                    name: drive.drive_name.clone(),
                    disc: None,
                },
            );
        }
        _ => return None,
    }
    Some(by_id)
}

/// A finished disc left in the drive, as MakeMKV last confirmed it.
struct Resting {
    drive: u32,
    device: String,
    /// The host's mark for the disc; a different one is a different disc.
    mark: String,
}

/// One drive as last seen.
struct DriveSlot {
    device: Option<String>,
    info: DriveInfo,
    activity: Activity,
}

/// The disc a drive was last finished with, so it is not ripped again while
/// it sits there.
#[derive(Debug, Clone)]
struct Handled {
    label: String,
    /// The host's mark for that time in the drive, if the disc was still
    /// there when it was finished with (see [`Host::disc_mark`]).
    mark: Option<String>,
    /// The disc's fingerprint, when it could be read.
    hash: Option<String>,
    /// The job that dealt with it.
    job: Option<String>,
}

/// A finished disc the system's records say has left its drive.
struct LetGo {
    handled: Handled,
    when: Instant,
}

/// Why a disc's trip through the pipeline ended early.
enum Stop {
    Cancelled,
    /// What went wrong in a sentence, and what MakeMKV said about it, as
    /// written, where the sentence leaves that out.
    Failed(String, Option<String>),
    /// MakeMKV would not read the disc, and will not until a person acts.
    Refused(Blocker),
    /// The staging folder has no room for the rip. Nothing is wrong with the
    /// disc, which stays in the drive to be ripped once there is room.
    NoRoom(String),
}

impl From<makemkv::Error> for Stop {
    fn from(error: makemkv::Error) -> Self {
        match error {
            makemkv::Error::Cancelled => Self::Cancelled,
            other => match refusal_blocker(&other) {
                Some(blocker) => Self::Refused(blocker),
                None => Self::Failed(other.to_string(), other.detail()),
            },
        }
    }
}

/// The blocker for an error that means MakeMKV will not work until its key
/// or version is seen to.
fn refusal_blocker(error: &makemkv::Error) -> Option<Blocker> {
    match error {
        makemkv::Error::KeyExpired => Some(Blocker::MakemkvKeyExpired),
        makemkv::Error::EvaluationExpired => Some(Blocker::MakemkvExpired),
        makemkv::Error::VersionTooOld => Some(Blocker::MakemkvTooOld),
        _ => None,
    }
}

/// The blocker for no MakeMKV to run: the one chosen in Settings, when one
/// was, can't be used; otherwise none is installed.
fn missing_makemkv(settings: &Settings) -> Blocker {
    if settings.makemkvcon_path.is_some() {
        Blocker::MakemkvChosenUnusable
    } else {
        Blocker::MakemkvMissing
    }
}

/// What a disc's entry in the history says when MakeMKV refused it.
fn refusal_text(blocker: Blocker) -> &'static str {
    match blocker {
        Blocker::MakemkvKeyExpired => {
            "MakeMKV's key has expired, and it would not read this disc without one."
        }
        Blocker::MakemkvTooOld => "This copy of MakeMKV is too old and has stopped working.",
        _ => "MakeMKV's trial has run out, and it would not read this disc without a key.",
    }
}

impl Stop {
    fn from_pipeline(error: PipelineError, settings: &Settings) -> Self {
        match error {
            PipelineError::Scan(source) | PipelineError::Rip { source, .. } => source.into(),
            PipelineError::NothingToRip => Self::Failed(
                format!(
                    "MakeMKV found nothing on this disc that runs for at least {} seconds.",
                    settings.min_length_secs
                ),
                None,
            ),
            PipelineError::Verify { detail, .. } => {
                Self::Failed(format!("The rip is incomplete: {detail}."), None)
            }
            PipelineError::NoRoom { needed, free } => Self::NoRoom(format!(
                "There is not enough room in the staging folder ({}) to rip this disc: it needs about {} and {} is free. Make some room, then rip the disc again.",
                settings.staging_dir.display(),
                gigabytes(needed),
                gigabytes(free),
            )),
            // Kept in the drive, like a disc there is no room for.
            PipelineError::StagingOffline(volume) => Self::NoRoom(format!(
                "The staging folder ({}) is on a disk that isn't connected ({}). Connect it, or choose another staging folder in Settings, then rip the disc again.",
                settings.staging_dir.display(),
                volume.display(),
            )),
            PipelineError::File(error) => {
                let (message, detail) = filing_failed(&error);
                Self::Failed(message, detail)
            }
            PipelineError::Io(error) => Self::Failed(
                "The staging folder could not be read or written.".to_owned(),
                Some(error.to_string()),
            ),
        }
    }
}

/// Why a rip could not be filed, in a sentence, and what the system said
/// about it where the sentence leaves that out.
fn filing_failed(error: &MoveError) -> (String, Option<String>) {
    let because = |why: String| (format!("The rip could not be filed, because {why}."), None);
    match error {
        MoveError::LibraryUnavailable(root) => because(format!(
            "the library folder ({}) is not available",
            root.display()
        )),
        MoveError::OutsideLibrary(path) => because(format!(
            "where it would go ({}) is not inside the library folder",
            path.display()
        )),
        MoveError::SourceMissing(path) => because(format!(
            "its file is no longer in the staging folder ({})",
            path.display()
        )),
        MoveError::Conflict(path) => because(format!(
            "a different file is already in the library at {}",
            path.display()
        )),
        MoveError::VerifyFailed(path) => because(format!(
            "the copy in the library ({}) did not match the rip, so it was removed",
            path.display()
        )),
        MoveError::Stopped => because("filing it was stopped".to_owned()),
        MoveError::Paused => because("filing it was paused".to_owned()),
        MoveError::Io(error) => (
            "The rip could not be filed.".to_owned(),
            Some(error.to_string()),
        ),
    }
}

/// Whether a DVD of `bytes` can be copied whole into staging, with `free`
/// bytes free on its disk (`None` when that could not be measured). Never
/// when staging's disk is `offline`: the copy would land on the system disk.
fn room_to_back_up(offline: bool, free: Option<u64>, bytes: u64) -> bool {
    // Room for the copy and for the films ripped from it, at worst as big.
    !offline && free.is_none_or(|free| free > bytes.saturating_mul(2) + (1 << 30))
}

/// What to do with a disc once the drive has finished with it.
#[derive(Debug, PartialEq, Eq)]
enum Decision {
    /// Ripped, and its destination is known.
    File,
    /// Ripped, but a person has to say what it is.
    Review(ReviewReason),
    /// Not ripped: the library already holds it at this path.
    AlreadyInLibrary(PathBuf),
}

/// The metadata source for one disc. With no usable TMDB key every lookup
/// fails, which sends the disc to review; it never stops the rip.
enum Lookup<M> {
    Ready(M),
    Unavailable(MetadataError),
}

impl<M: Metadata> Metadata for Lookup<M> {
    async fn search_movies(
        &self,
        query: &str,
        year: Option<u32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        match self {
            Self::Ready(meta) => meta.search_movies(query, year).await,
            Self::Unavailable(error) => Err(error.clone()),
        }
    }

    async fn movie(&self, id: u64) -> Result<MovieDetails, MetadataError> {
        match self {
            Self::Ready(meta) => meta.movie(id).await,
            Self::Unavailable(error) => Err(error.clone()),
        }
    }
}

impl<M: TvMetadata> TvMetadata for Lookup<M> {
    async fn search_tv(&self, query: &str) -> Result<Vec<SeriesSummary>, MetadataError> {
        match self {
            Self::Ready(meta) => meta.search_tv(query).await,
            Self::Unavailable(error) => Err(error.clone()),
        }
    }

    async fn series(&self, id: u64) -> Result<SeriesDetails, MetadataError> {
        match self {
            Self::Ready(meta) => meta.series(id).await,
            Self::Unavailable(error) => Err(error.clone()),
        }
    }

    async fn season(&self, series_id: u64, season: u32) -> Result<Season, MetadataError> {
        match self {
            Self::Ready(meta) => meta.season(series_id, season).await,
            Self::Unavailable(error) => Err(error.clone()),
        }
    }
}

/// TMDB as the engine asks it, from wherever the question comes (a disc,
/// a rip looked up again, a search, Organise): each answer says whether the
/// key it was asked with is taken or refused. Made by [`Engine::tmdb`].
pub struct Watched<M> {
    meta: M,
    engine: Engine,
    /// The key it asks with: an answer only speaks for the key saved when
    /// it is that one.
    credential: Option<String>,
}

impl<M> Watched<M> {
    fn note<T>(&self, result: Result<T, MetadataError>) -> Result<T, MetadataError> {
        let credential = self.credential.as_deref();
        match &result {
            Ok(_) => self.engine.tmdb_answered_with(credential),
            Err(MetadataError::Unauthorized) => self.engine.tmdb_refused_with(credential),
            // Out of reach, or busy: nothing is learnt about the key.
            Err(_) => {}
        }
        result
    }
}

impl<M: Metadata> Metadata for Watched<M> {
    async fn search_movies(
        &self,
        query: &str,
        year: Option<u32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        self.note(self.meta.search_movies(query, year).await)
    }

    async fn movie(&self, id: u64) -> Result<MovieDetails, MetadataError> {
        self.note(self.meta.movie(id).await)
    }
}

impl<M: TvMetadata> TvMetadata for Watched<M> {
    async fn search_tv(&self, query: &str) -> Result<Vec<SeriesSummary>, MetadataError> {
        self.note(self.meta.search_tv(query).await)
    }

    async fn series(&self, id: u64) -> Result<SeriesDetails, MetadataError> {
        self.note(self.meta.series(id).await)
    }

    async fn season(&self, series_id: u64, season: u32) -> Result<Season, MetadataError> {
        self.note(self.meta.season(series_id, season).await)
    }
}

/// The host's tray in the shape the pipeline expects. The engine ejects for
/// itself, with retries and after its shutdown check, so the pipeline's own
/// eject step is never used here.
struct HostTray<'a, H>(&'a H);

impl<H: Host> Tray for HostTray<'_, H> {
    async fn eject(&self, device: Option<&str>) -> Result<(), EjectError> {
        self.0.eject(device).await
    }
}

/// A failed TMDB lookup as a command's error: a refused key says what to do.
fn lookup_error(error: MetadataError) -> CommandError {
    match error {
        MetadataError::Unauthorized => CommandError::TmdbRefused,
        other => CommandError::Lookup(other.to_string()),
    }
}

/// True for a rip waiting in review only because TMDB could not be asked.
fn lookup_was_missed(job: &Job) -> bool {
    job.state == JobState::NeedsReview
        && matches!(
            job.review,
            Some(ReviewReason::LookupFailed | ReviewReason::TmdbRefused)
        )
}

/// Whether MakeMKV's settings file, at `path`, holds a key. Not known with
/// no file to look in: on Windows MakeMKV keeps its key in the registry.
fn makemkv_key_saved(path: Option<&Path>) -> Option<bool> {
    path.map(
        |path| matches!(config_file::get(path, "app_Key"), Ok(Some(key)) if !key.trim().is_empty()),
    )
}

/// What the status says of the TMDB key at start. A rip still waiting
/// because the key was refused means the key saved still is, unless it was
/// replaced by one not yet checked (kept with the jobs): any key TMDB took
/// since had them all looked up again. With no key saved there is no
/// refusal to speak of, only the key missing.
fn start_status(settings: &Settings, jobs: &[Job], unchecked: bool) -> Status {
    let key_saved = settings
        .tmdb_credential
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty());
    let refused = key_saved
        && jobs
            .iter()
            .any(|job| lookup_was_missed(job) && job.review == Some(ReviewReason::TmdbRefused));
    Status {
        tmdb_key_refused: refused && !unchecked,
        tmdb_key_unchecked: refused && unchecked,
        ..Status::default()
    }
}

/// The job list's word for the pipeline's reason a rip needs review.
fn review_reason(reason: &pipeline::ReviewReason, label_is_generic: bool) -> ReviewReason {
    match reason {
        pipeline::ReviewReason::TvUncertain { .. } => ReviewReason::Tv,
        pipeline::ReviewReason::UnclearDisc => ReviewReason::UnknownKind,
        pipeline::ReviewReason::NoMatch if label_is_generic => ReviewReason::GenericLabel,
        pipeline::ReviewReason::NoMatch => ReviewReason::NoMatch,
        pipeline::ReviewReason::NotConfident => ReviewReason::NotConfident,
        pipeline::ReviewReason::AlternateVersions => ReviewReason::SeveralFeatures,
        pipeline::ReviewReason::LookupFailed { .. } => ReviewReason::LookupFailed,
        pipeline::ReviewReason::KeyRefused => ReviewReason::TmdbRefused,
        pipeline::ReviewReason::DestinationExists { .. } => ReviewReason::Conflict,
    }
}

impl Engine {
    /// Load settings and jobs and get ready to run. Nothing touches the drive
    /// until [`Engine::run`] is polled.
    ///
    /// A settings or job file that cannot be parsed is moved aside (never
    /// deleted) and reported in [`Engine::warnings`].
    pub fn open(paths: AppPaths, options: Options) -> Self {
        let mut warnings = Vec::new();

        let settings = Settings::load(&paths.settings).unwrap_or_else(|error| {
            warnings.push(set_aside_note(&paths.settings, &error.to_string()));
            Settings::default()
        });
        let saved = store::load_all(&paths.jobs).unwrap_or_else(|error| {
            warnings.push(set_aside_note(&paths.jobs, &error.to_string()));
            store::Saved::default()
        });
        let mut jobs = saved.jobs;
        let recovered = interrupt_scans(&mut jobs, unix_now());
        mark_old_joins(&mut jobs);
        let mut status = start_status(&settings, &jobs, saved.tmdb_key_unchecked);
        status.filing_paused = saved.filing_paused;
        status.makemkv_has_key = makemkv_key_saved(options.makemkv_settings_file.as_deref());

        let (events, _) = broadcast::channel(256);
        let engine = Self {
            inner: Arc::new(Inner {
                paths,
                options,
                shared: Mutex::new(Shared {
                    settings,
                    jobs,
                    status,
                    busy: BTreeMap::new(),
                    handled: BTreeMap::new(),
                    let_go: BTreeMap::new(),
                    insisted: BTreeSet::new(),
                    wanted_anyway: BTreeSet::new(),
                    keep_copied: BTreeSet::new(),
                    drives: BTreeMap::new(),
                    seen: BTreeSet::new(),
                    listed_once: false,
                    connected: BTreeMap::new(),
                    drive_count: 0,
                    listed_drives: None,
                    known: None,
                    arriving: BTreeMap::new(),
                    owed_tray: BTreeSet::new(),
                    finished_discs: 0,
                    resting: None,
                    quiet: None,
                    refusal: None,
                    reconnect_tried: None,
                    reconnect_refused: false,
                    shares_noted: None,
                    joining: BTreeSet::new(),
                    offers: BTreeSet::new(),
                    yielding: BTreeSet::new(),
                }),
                save_lock: Mutex::new(()),
                settings_lock: Mutex::new(()),
                events,
                wake: Notify::new(),
                filing: Notify::new(),
                relookup: Notify::new(),
                relooking: tokio::sync::Mutex::new(()),
                tmdb_tested: Mutex::new(None),
                reconnecting: tokio::sync::Mutex::new(()),
                shutdown: CancellationToken::new(),
                warnings,
                key_expired: Arc::default(),
            }),
        };
        if recovered {
            engine.persist();
        }
        engine
    }

    /// Problems found while loading, in words fit for a person.
    pub fn warnings(&self) -> &[String] {
        &self.inner.warnings
    }

    /// Run until [`Engine::shutdown`] is called.
    pub async fn run<H: Host>(&self, host: H) {
        // A rip cut short last time may have left its track rule in
        // MakeMKV's settings; put the user's own back first.
        if let Some(path) = &self.inner.options.makemkv_settings_file {
            config_file::recover(path);
        }
        // Shared with the task ripping each drive's disc.
        let host = Arc::new(host);
        tokio::join!(
            async {
                self.pick_up_rips(&*host).await;
                self.drive_loop(&host).await;
            },
            self.filing_loop(),
            self.relookup_loop(&*host)
        );
    }

    /// Whenever a TMDB key is accepted after rips missed their lookup, look
    /// them all up again.
    async fn relookup_loop<H: Host>(&self, host: &H) {
        loop {
            tokio::select! {
                () = self.inner.shutdown.cancelled() => return,
                () = self.inner.relookup.notified() => {}
            }
            // A refusal is noted on the rips and in the status as it happens.
            let _ = self.identify_all_again(host).await;
        }
    }

    /// Stop both loops and whatever `makemkvcon` is doing.
    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }

    /// The current state, and every change from now on.
    pub fn subscribe(&self) -> (Snapshot, broadcast::Receiver<Event>) {
        // Subscribe first: a change between the two steps is then delivered
        // twice rather than not at all, and every event replaces state.
        let receiver = self.inner.events.subscribe();
        (self.snapshot(), receiver)
    }

    pub fn snapshot(&self) -> Snapshot {
        let shared = self.lock();
        Snapshot {
            status: shared.status.clone(),
            jobs: shared.jobs.clone(),
        }
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    pub fn paths(&self) -> &AppPaths {
        &self.inner.paths
    }

    /// Save new settings and apply them from the next disc on.
    pub fn save_settings(&self, settings: Settings) -> Result<Settings, CommandError> {
        let _one_at_a_time = self
            .inner
            .settings_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.store_settings(settings)
    }

    /// Change the settings as they are now, and save them: `change` sees
    /// any change saved before it, and nothing else is saved meanwhile.
    pub fn change_settings(
        &self,
        change: impl FnOnce(&mut Settings),
    ) -> Result<Settings, CommandError> {
        let _one_at_a_time = self
            .inner
            .settings_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut settings = self.settings();
        change(&mut settings);
        self.store_settings(settings)
    }

    fn store_settings(&self, mut settings: Settings) -> Result<Settings, CommandError> {
        settings.tmdb_credential = settings
            .tmdb_credential
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty());
        settings.language = settings.language.trim().to_owned();
        settings.save(&self.inner.paths.settings)?;
        let (moved, key_changed) = {
            let mut shared = self.lock();
            let moved = shared.settings.makemkvcon_path != settings.makemkvcon_path;
            let key_changed = shared.settings.tmdb_credential != settings.tmdb_credential;
            shared.settings = settings.clone();
            (moved, key_changed)
        };
        if key_changed {
            self.tmdb_key_changed(settings.tmdb_credential.as_deref());
        }
        if moved {
            // A different MakeMKV may be willing where the last one was not.
            self.check_again();
        } else {
            self.wake_loops();
        }
        Ok(settings)
    }

    /// Use the MakeMKV at `path`: MakeMKV.app, or `makemkvcon` itself (see
    /// [`platform::makemkvcon_in`]). With no `path`, whichever copy is found
    /// in the usual places. Refused, and nothing changed, when that is not a
    /// MakeMKV this system can run, or there is no copy to find.
    pub fn use_makemkv(&self, path: Option<&Path>) -> Result<Settings, CommandError> {
        let chosen = match path {
            Some(path) => Some(
                platform::makemkvcon_in(path)
                    .map_err(|error| CommandError::Makemkv(error.to_string()))?,
            ),
            None if platform::find_makemkvcon(None).is_none() => {
                return Err(CommandError::Makemkv(
                    "No copy of MakeMKV was found in the usual places. Install it, or use Locate… to show where it is.".to_owned(),
                ));
            }
            None => None,
        };
        self.change_settings(|settings| settings.makemkvcon_path = chosen)
    }

    /// Use `path` as the films library: mark it and remember it. With `create`
    /// the folder is made first; otherwise it must already exist. Nothing is
    /// done about a TV shows folder: [`Engine::suggest_shows_folder`] offers
    /// one, for a person to confirm.
    pub fn use_movies_folder(&self, path: &Path, create: bool) -> Result<Settings, CommandError> {
        prepare_library_folder(path, create)?;
        self.change_settings(|settings| settings.movies_dir = path.to_owned())
    }

    /// Use `path` as the shows library, as [`Engine::use_movies_folder`]
    /// does for films.
    pub fn use_shows_folder(&self, path: &Path, create: bool) -> Result<Settings, CommandError> {
        prepare_library_folder(path, create)?;
        self.change_settings(|settings| settings.shows_dir = path.to_owned())
    }

    /// A TV shows folder to offer beside the films folder `films`: one that
    /// is there already, or a `Shows` folder to make. Nothing is made.
    pub fn suggest_shows_folder(&self, films: &Path) -> Option<ShowsSuggestion> {
        shows_beside(films)
    }

    /// Stop looking at the drive (after the disc in progress, if any), or start again.
    pub fn set_paused(&self, paused: bool) {
        self.set_status(|status| status.paused = paused);
        self.inner.wake.notify_one();
    }

    /// Look at the drive and the library now instead of at the next poll,
    /// and give MakeMKV another go if it had refused a disc.
    pub fn check_again(&self) {
        {
            let mut shared = self.lock();
            shared.refusal = None;
            shared.quiet = None;
        }
        // A key may have been given in MakeMKV's own window meanwhile.
        // Where that can't be looked at, what is known (a key given here) stands.
        if let Some(has_key) =
            makemkv_key_saved(self.inner.options.makemkv_settings_file.as_deref())
        {
            self.set_status(|status| {
                status.makemkv_has_key = Some(has_key);
                if has_key {
                    status.makemkv_key_expired = false;
                }
            });
        }
        self.wake_loops();
    }

    fn wake_loops(&self) {
        self.inner.wake.notify_one();
        self.inner.filing.notify_one();
    }

    /// Stop the scan or rip of the job `job_id`, or of every disc. A rip
    /// stopped while its film is copying is deleted. Once the film is copied
    /// and titles asked for with [`Engine::also_copy`] are being copied
    /// after it, only that stops: the film is kept and filed.
    pub fn cancel_rip(&self, job_id: Option<&str>) {
        for (id, cancel) in self.lock().busy.values() {
            if job_id.is_none_or(|wanted| wanted == id) {
                cancel.cancel();
            }
        }
    }

    /// Stop the rip of TV disc `job_id` and keep the episodes it has
    /// copied so far: they are filed, or wait in review, as a finished
    /// rip's would, and the rest are noted as missing. Stopped before an
    /// episode is copied, nothing is kept, as with [`Engine::cancel_rip`].
    /// Not for a film, nor a disc a person named as a film while it copied.
    pub fn stop_and_keep(&self, job_id: &str) -> Result<(), CommandError> {
        let mut shared = self.lock();
        let job = shared
            .jobs
            .iter()
            .find(|job| job.id == job_id)
            .ok_or(CommandError::UnknownJob)?;
        if job.state != JobState::Ripping || !keeps_episodes_when_stopped(job) {
            return Err(CommandError::WrongState);
        }
        shared.keep_copied.insert(job_id.to_owned());
        for (id, cancel) in shared.busy.values() {
            if id == job_id {
                cancel.cancel();
            }
        }
        Ok(())
    }

    /// Rip the disc in drive number `drive` again even though it has been
    /// dealt with, or the discs in every drive. A disc passed over because
    /// its film is already in the library is ripped this time: asking again
    /// is how a person says they want this copy too.
    pub fn rip_again(&self, drive: Option<u32>) {
        let mut shared = self.lock();
        let asked: Vec<u32> = match drive {
            Some(index) => vec![index],
            None => shared.handled.keys().copied().collect(),
        };
        for index in asked {
            shared.handled.remove(&index);
            shared.let_go.remove(&index);
            shared.insisted.insert(index);
        }
        // The disc has not moved, so the system's view has not changed.
        shared.quiet = None;
        drop(shared);
        self.inner.wake.notify_one();
    }

    /// Rip the disc of job `job_id` after all: one passed over because its
    /// film is already in the library. If it is still in its drive it is
    /// ripped now; otherwise when it is next put in. The rip then waits to
    /// be told which copy to keep.
    pub fn rip_anyway(&self, job_id: &str) -> Result<(), CommandError> {
        let mut shared = self.lock();
        let job = find_job(&mut shared.jobs, job_id)?;
        if !passed_over_as_filed(job) {
            return Err(CommandError::WrongState);
        }
        let (label, drive) = (job.label.clone(), job.drive);
        let mut by_drive = false;
        // A disc that left the drive is kept in mind for a minute so that it
        // is not ripped twice if the system shows it again; asked for, it is
        // wanted again, so it is not kept.
        if let Some(index) = drive
            && shared
                .let_go
                .get(&index)
                .is_some_and(|let_go| let_go.handled.label == label)
        {
            shared.let_go.remove(&index);
        }
        if let Some(index) = drive
            && let Some(handled) = shared.handled.remove(&index)
        {
            if handled.label == label {
                shared.quiet = None;
                // The label may be the system's name for the disc, and the
                // listing that finds it again MakeMKV's: the drive says it
                // as well. Only where a disc's loadings are told apart, so
                // what is ripped is the disc still sitting there.
                if handled.mark.is_some() {
                    shared.insisted.insert(index);
                    by_drive = true;
                }
            } else {
                shared.handled.insert(index, handled);
            }
        }
        // Not by its label as well, then: under the system's name it would
        // never be used up by MakeMKV's, and would rip a later disc of that
        // name with nobody asking.
        if !by_drive {
            shared.wanted_anyway.insert(label);
        }
        drop(shared);
        self.inner.wake.notify_one();
        Ok(())
    }

    /// Open a drive's tray on request: drive number `drive`, or the one the
    /// status is about. Refused while that drive is reading a disc.
    pub async fn open_tray<H: Host>(
        &self,
        host: &H,
        drive: Option<u32>,
    ) -> Result<(), CommandError> {
        // Read without sending the drives anything: a drive plugged in
        // since the last listing counts too.
        let in_the_system = if platform::UNNAMED_EJECT_REACHES_EVERY_DRIVE {
            host.optical_drives().await.map_or(0, |drives| drives.len())
        } else {
            0
        };
        let device = {
            let shared = self.lock();
            let index = drive
                .or_else(|| shared.status.drive.as_ref().map(|d| d.index))
                .or_else(|| shared.drives.keys().next().copied());
            if index.is_some_and(|i| shared.busy.contains_key(&i)) {
                return Err(CommandError::Busy);
            }
            let device = index
                .and_then(|i| shared.drives.get(&i))
                .and_then(|slot| slot.device.clone());
            // The node last seen in this drive may since have been given to
            // a disc being read in another, and opening by it would open
            // that drive mid-rip.
            let reading = |device: &str| {
                shared.busy.keys().any(|busy| {
                    shared
                        .drives
                        .get(busy)
                        .and_then(|slot| slot.device.as_deref())
                        .is_some_and(|theirs| platform::same_disc_node(theirs, device))
                })
            };
            match &device {
                Some(device) if reading(device) => return Err(CommandError::Busy),
                Some(_) => {}
                // With no node the request may reach every drive, opening
                // the others too: one mid-rip, or one holding a disc that is
                // waiting. The drive is not named some other way, as how the
                // system numbers its drives has not been matched to its
                // records; a person can press the drive's own button.
                None if platform::UNNAMED_EJECT_REACHES_EVERY_DRIVE => {
                    let known = [
                        shared.drives.len(),
                        shared.drive_count,
                        shared.known.as_ref().map_or(0, |known| known.by_id.len()),
                        in_the_system,
                    ];
                    if known.into_iter().max().unwrap_or(0) > 1 {
                        return Err(CommandError::WhichTray);
                    }
                    if !shared.busy.is_empty() {
                        return Err(CommandError::Busy);
                    }
                }
                None => {}
            }
            device
        };
        host.eject(device.as_deref()).await?;
        // A disc already dealt with stays dealt with until the drive is seen
        // without it, in case the tray didn't really open.
        self.inner.wake.notify_one();
        Ok(())
    }

    /// Settle a job in review: `title_id` is the film and `choice` says which
    /// film. The job's other ripped titles are set aside, and deleted once
    /// the film is filed; until then one of them can be chosen instead.
    pub fn resolve_review(
        &self,
        job_id: &str,
        title_id: u32,
        choice: MovieChoice,
    ) -> Result<(), CommandError> {
        self.settle_review(job_id, title_id, choice, JobState::Moving)?;
        self.inner.filing.notify_one();
        Ok(())
    }

    /// Settle a job in review as the first disc of a film that carries on
    /// onto another: named as [`Engine::resolve_review`] names it, but kept
    /// in staging so the next disc can be joined on before anything is
    /// copied to the library.
    pub fn hold_for_next_disc(
        &self,
        job_id: &str,
        title_id: u32,
        choice: MovieChoice,
    ) -> Result<(), CommandError> {
        self.settle_review(job_id, title_id, choice, JobState::AwaitingPart)
    }

    fn settle_review(
        &self,
        job_id: &str,
        title_id: u32,
        choice: MovieChoice,
        next: JobState,
    ) -> Result<(), CommandError> {
        let job = {
            let mut shared = self.lock();
            if shared.joining.contains(job_id) {
                return Err(CommandError::Joining);
            }
            let job = find_job(&mut shared.jobs, job_id)?;
            if job.state != JobState::NeedsReview {
                return Err(CommandError::WrongState);
            }
            let ripped = |t: &RippedTitle| t.title_id == title_id && t.file.is_some();
            // A title set aside when the rip was first named may be chosen
            // instead, after the one chosen then met a clash; but not for a
            // film joined from several discs, whose file is the join.
            let in_titles = job.titles.iter().any(ripped);
            let in_set_aside = job.discs <= 1 && job.set_aside.iter().any(ripped);
            if !(in_titles || in_set_aside) {
                return Err(CommandError::UnknownTitle);
            }
            if in_set_aside {
                job.titles.extend(std::mem::take(&mut job.set_aside));
            }
            set_aside_titles(job, |t| t.title_id == title_id);
            for title in &mut job.titles {
                title.target = None;
                title.replaces = None;
            }
            job.main_title = Some(title_id);
            job.kind = Some(JobKind::Movie);
            job.choice = Some(choice);
            job.review = None;
            job.target = None;
            job.error = None;
            job.error_detail = None;
            // Named afresh, so whatever was in the way of the old name and
            // what was said about it no longer apply. Nor does the list of
            // what else the disc holds: it was drawn up for the old name,
            // and what was copied of it has just been set aside.
            job.in_the_way = None;
            job.if_filed = None;
            job.also_on_disc.clear();
            job.state = next;
            job.clone()
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        Ok(())
    }

    /// Whether MKVToolNix's `mkvmerge`, which joins discs, is installed.
    pub fn can_join(&self) -> bool {
        join::find_mkvmerge().is_some()
    }

    /// Join the rip `job_id`, in review, onto the end of the film `held_id`
    /// that is waiting in staging for its next disc. `title_id` is the
    /// rip's title that carries the film on; its other titles are deleted,
    /// and so are any the held film's disc set aside. Both files are in
    /// staging, so nothing goes to the library until the film is filed: at
    /// once with `file_now`, or after yet another disc.
    ///
    /// This blocks while the film is written out again.
    pub fn join_held(
        &self,
        job_id: &str,
        title_id: u32,
        held_id: &str,
        file_now: bool,
    ) -> Result<(), CommandError> {
        let tool = join::find_mkvmerge().ok_or(join::JoinError::ToolMissing)?;
        let (film, part, work) = {
            let mut shared = self.lock();
            if shared.joining.contains(job_id) || shared.joining.contains(held_id) {
                return Err(CommandError::Joining);
            }
            let held = find_job(&mut shared.jobs, held_id)?;
            if held.state != JobState::AwaitingPart {
                return Err(CommandError::WrongState);
            }
            let film = held.main_file().cloned().ok_or(CommandError::WrongState)?;
            let job = find_job(&mut shared.jobs, job_id)?;
            if job.state != JobState::NeedsReview {
                return Err(CommandError::WrongState);
            }
            let part = job
                .titles
                .iter()
                .find(|t| t.title_id == title_id)
                .and_then(|t| t.file.clone())
                .ok_or(CommandError::UnknownTitle)?;
            let work = job.staging_dir.clone();
            shared.joining.insert(job_id.to_owned());
            shared.joining.insert(held_id.to_owned());
            (film, part, work)
        };
        let joined = join::append_part(&tool, &film, &part, &work);
        {
            let mut shared = self.lock();
            shared.joining.remove(job_id);
            shared.joining.remove(held_id);
        }
        let length = joined?;
        self.joined_onto_held(job_id, title_id, held_id, length, file_now);
        Ok(())
    }

    /// After [`Engine::join_held`] has written out the film `held_id` with
    /// the title `title_id` of `job_id` on its end, `length` seconds long:
    /// the rip is done, and what else either disc has in staging goes.
    fn joined_onto_held(
        &self,
        job_id: &str,
        title_id: u32,
        held_id: &str,
        length: u32,
        file_now: bool,
    ) {
        // The film is joined from more than one disc now, so no other title
        // of either could take its place after a clash: what else each has,
        // set aside before or not, goes.
        let mut leftovers = Vec::new();
        let mut work = None;
        let mut film = None;
        let mut choice = None;
        self.update_job(held_id, |held| {
            leftovers.extend(std::mem::take(&mut held.set_aside));
            film = held.main_file().cloned();
            choice = held.choice.clone();
        });
        self.update_job(job_id, |job| {
            let others = job.titles.iter().filter(|t| t.title_id != title_id);
            leftovers.extend(others.cloned());
            leftovers.extend(std::mem::take(&mut job.set_aside));
            work = Some(job.staging_dir.clone());
        });
        delete_set_aside(leftovers);
        if let Some(work) = &work {
            tidy_staging(work);
        }
        let size = film
            .as_ref()
            .and_then(|film| fs::metadata(film).ok())
            .map(|m| m.len());
        self.update_job(held_id, |held| {
            for title in held.titles.iter_mut().filter(|t| t.file.is_some()) {
                title.duration_secs = Some(length);
                title.size_bytes = size.or(title.size_bytes);
            }
            held.discs = held.discs.max(1) + 1;
            if file_now {
                held.state = JobState::Moving;
            }
        });
        let name = self
            .job(held_id)
            .map_or_else(|| "the film".to_owned(), |held| held.display_name());
        self.update_job(job_id, |job| {
            for title in &mut job.titles {
                title.file = None;
                title.target = None;
            }
            job.kind = Some(JobKind::Movie);
            job.choice = choice;
            job.state = JobState::Done;
            job.review = None;
            job.error = None;
            job.error_detail = None;
            job.target = None;
            job.finished_at = Some(unix_now());
            job.joined = true;
            job.joined_onto = Some(held_id.to_owned());
            job.note = Some(format!("Joined onto the earlier disc of {name}."));
        });
        if file_now {
            self.inner.filing.notify_one();
        }
    }

    /// The films with a disc waiting in staging for the next one, and how
    /// much of each is ripped so far. The length is read from the file, as a
    /// held film may already be several discs joined.
    async fn held_films(&self) -> Vec<HeldFilm> {
        let waiting: Vec<(u64, PathBuf, Option<u32>)> = self
            .lock()
            .jobs
            .iter()
            .filter(|job| job.state == JobState::AwaitingPart)
            .filter_map(|job| {
                let file = job.main_file()?.clone();
                let scanned = job
                    .titles
                    .iter()
                    .find(|t| t.file.as_ref() == Some(&file))
                    .and_then(|t| t.duration_secs);
                Some((job.choice.as_ref()?.tmdb_id, file, scanned))
            })
            .collect();
        if waiting.is_empty() {
            return Vec::new();
        }
        tokio::task::spawn_blocking(move || {
            waiting
                .into_iter()
                .filter_map(|(tmdb_id, file, scanned)| {
                    let secs = join::length_secs(&file).or(scanned)?;
                    Some(HeldFilm { tmdb_id, secs })
                })
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    /// True when the job is a film whose earlier disc is waiting in staging
    /// for its next one: filing it as it is would put half a film in the
    /// library under the whole film's name.
    fn continues_a_held_film(&self, id: &str) -> bool {
        let shared = self.lock();
        let Some(film) = shared
            .jobs
            .iter()
            .find(|job| job.id == id)
            .filter(|job| job.kind == Some(JobKind::Movie))
            .and_then(|job| job.choice.as_ref())
            .map(|choice| choice.tmdb_id)
        else {
            return false;
        };
        shared.jobs.iter().any(|job| {
            job.id != id
                && job.state == JobState::AwaitingPart
                && job.choice.as_ref().is_some_and(|c| c.tmdb_id == film)
        })
    }

    /// The copy of a film already in the library that a rip of the same
    /// film is held behind, beside what is known of the rip: for a film
    /// still copying that was found to be filed already, and for one in
    /// review because a file is filed under its name. `None` for any other
    /// job. Reads both files, which can take a moment on a network share.
    pub fn in_the_way(&self, job_id: &str) -> Option<InTheWay> {
        let job = self.job(job_id)?;
        if job.kind != Some(JobKind::Movie) {
            return None;
        }
        match job.state {
            JobState::Ripping => job.in_the_way,
            JobState::NeedsReview if job.review == Some(ReviewReason::Conflict) => {
                let path = job.target.clone()?;
                Some(InTheWay {
                    filed: CopyFacts::of_file(&path),
                    rip: CopyFacts::of_file(job.main_file()?),
                    path,
                })
            }
            _ => None,
        }
    }

    /// Say what to do with a rip of a film that is already in the library
    /// as a different copy: put this one in its place, or keep both. While
    /// the disc is still copying the answer is kept for when it is done
    /// (`None` takes it back, and the rip then waits in review); for a rip
    /// already in review for that reason, it is filed at once.
    pub fn set_if_filed(&self, job_id: &str, how: Option<IfFilmFiled>) -> Result<(), CommandError> {
        let (job, file_now) = {
            let mut shared = self.lock();
            if shared.joining.contains(job_id) {
                return Err(CommandError::Joining);
            }
            let job = find_job(&mut shared.jobs, job_id)?;
            if job.kind != Some(JobKind::Movie) {
                return Err(CommandError::WrongState);
            }
            let file_now = match (job.state, how) {
                (JobState::Ripping, _) if job.in_the_way.is_some() => false,
                (JobState::NeedsReview, Some(_))
                    if job.review == Some(ReviewReason::Conflict) && job.main_file().is_some() =>
                {
                    true
                }
                _ => return Err(CommandError::WrongState),
            };
            job.if_filed = how;
            if file_now {
                job.state = JobState::Moving;
                job.review = None;
                job.error = None;
                job.error_detail = None;
            }
            (job.clone(), file_now)
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        if file_now {
            self.inner.filing.notify_one();
        }
        Ok(())
    }

    /// What joining a rip onto the film in its way would involve, for a film
    /// rip in review because a file is already filed under its name; `None`
    /// for any other job.
    pub fn join_offer(&self, job_id: &str) -> Option<JoinOffer> {
        let (film, part, part_secs) = self.joinable(job_id).ok()?;
        Some(JoinOffer {
            film_secs: join::length_secs(&film),
            part_secs: part_secs.or_else(|| join::length_secs(&part)),
            mkvmerge: join::find_mkvmerge().is_some(),
        })
    }

    /// The film in the way of a rip in review, the rip's one file, and the
    /// rip's length as the disc gave it.
    fn joinable(&self, job_id: &str) -> Result<(PathBuf, PathBuf, Option<u32>), CommandError> {
        let mut shared = self.lock();
        let job = find_job(&mut shared.jobs, job_id)?;
        if job.state != JobState::NeedsReview
            || job.review != Some(ReviewReason::Conflict)
            || job.kind != Some(JobKind::Movie)
        {
            return Err(CommandError::WrongState);
        }
        let mut ripped = job
            .titles
            .iter()
            .filter_map(|t| Some((t.file.clone()?, t.duration_secs)));
        let (Some((part, part_secs)), None) = (ripped.next(), ripped.next()) else {
            return Err(CommandError::WrongState);
        };
        let film = job.target.clone().ok_or(CommandError::WrongState)?;
        Ok((film, part, part_secs))
    }

    /// Join a film rip in review onto the end of the film already filed
    /// under its name: the next disc of a film that came on several. The
    /// library then holds one longer file, and the rip is gone from staging.
    ///
    /// This blocks for minutes, while the film is written out again.
    pub fn join_part(&self, job_id: &str) -> Result<(), CommandError> {
        let tool = join::find_mkvmerge().ok_or(join::JoinError::ToolMissing)?;
        let (film, part, _) = self.joinable(job_id)?;
        let work = {
            let mut shared = self.lock();
            if !shared.joining.insert(job_id.to_owned()) {
                return Err(CommandError::Joining);
            }
            find_job(&mut shared.jobs, job_id)?.staging_dir.clone()
        };
        let joined = join::append_part(&tool, &film, &part, &work);
        self.lock().joining.remove(job_id);
        joined?;
        self.joined_part(job_id, &film, &work);
        Ok(())
    }

    /// After [`Engine::join_part`] has put the rip `job_id` on the end of
    /// `film` in the library: the rip is done, and the titles passed over
    /// when it was named, no longer wanted, are deleted before its staging
    /// folder `work` is tidied, so the folder can go.
    fn joined_part(&self, job_id: &str, film: &Path, work: &Path) {
        let mut passed_over = Vec::new();
        self.update_job(job_id, |job| {
            passed_over = std::mem::take(&mut job.set_aside);
            for title in &mut job.titles {
                title.file = None;
                title.target = Some(film.to_owned());
            }
            job.state = JobState::Done;
            job.review = None;
            job.error = None;
            job.error_detail = None;
            job.target = Some(film.to_owned());
            job.finished_at = Some(unix_now());
            job.joined = true;
            job.note = Some("Joined onto the end of the film already in the library.".to_owned());
        });
        delete_set_aside(passed_over);
        tidy_staging(work);
    }

    /// Look a disc waiting in review up again, from the names and running
    /// times recorded when it was ripped: identification may have improved
    /// since, or TMDB may have been unreachable. Files it if it is now
    /// certain, and returns whether it was. Otherwise the job keeps the new
    /// best guess and its doubts.
    ///
    /// A rip that was waiting only because TMDB could not be asked takes the
    /// reason TMDB's answer gives; one whose key is refused again is marked
    /// so, as is the status.
    pub async fn identify_again<H: Host>(
        &self,
        host: &H,
        job_id: &str,
    ) -> Result<bool, CommandError> {
        self.look_up_once_more(host, job_id)
            .await
            .map(|again| again == Again::Filed)
    }

    /// [`Engine::identify_again`], saying whether the rip was looked up at
    /// all. A refusal of the key marks a rip that was waiting only for a
    /// lookup as refused; the status says so as TMDB answers (see
    /// [`Watched`]).
    async fn look_up_once_more<H: Host>(
        &self,
        host: &H,
        job_id: &str,
    ) -> Result<Again, CommandError> {
        let result = self.look_up_again(host, job_id).await;
        if let Err(CommandError::TmdbRefused) = result {
            self.update_job(job_id, |job| {
                if lookup_was_missed(job) {
                    job.review = Some(ReviewReason::TmdbRefused);
                }
            });
        }
        result
    }

    /// Look up again every rip waiting only because TMDB could not be
    /// asked, oldest first, filing each one that is now certain. Stops at
    /// the first refusal of the key: the rest would be refused too.
    pub async fn identify_all_again<H: Host>(
        &self,
        host: &H,
    ) -> Result<LookedUpAgain, CommandError> {
        let _one_at_a_time = self.inner.relooking.lock().await;
        let ids: Vec<String> = {
            let shared = self.lock();
            shared
                .jobs
                .iter()
                .rev()
                .filter(|job| lookup_was_missed(job))
                .map(|job| job.id.clone())
                .collect()
        };
        let mut done = LookedUpAgain::default();
        for id in ids {
            // Dealt with by a person meanwhile.
            if !self.job(&id).is_some_and(|job| lookup_was_missed(&job)) {
                continue;
            }
            match self.look_up_once_more(host, &id).await {
                Ok(Again::Filed) => done.filed += 1,
                Ok(Again::Waiting) => done.waiting += 1,
                Ok(Again::NotLookedUp) => done.left += 1,
                Err(CommandError::TmdbRefused) => return Err(CommandError::TmdbRefused),
                Err(CommandError::Lookup(_)) => done.missed += 1,
                Err(error) => {
                    // Moved on meanwhile (filed, being filed, or deleted):
                    // not this batch's to count.
                    let moved_on = self.job(&id).is_none_or(|job| {
                        job.state != JobState::NeedsReview
                            || job.review == Some(ReviewReason::Conflict)
                    });
                    if !moved_on {
                        done.unfinished += 1;
                        done.first_error.get_or_insert_with(|| error.to_string());
                    }
                }
            }
        }
        Ok(done)
    }

    /// TMDB answered about the rip `job_id`: one that was waiting only for
    /// that now waits for `reason`, the question the answer leaves.
    fn looked_up(&self, job_id: &str, reason: ReviewReason) {
        self.update_job(job_id, |job| {
            if lookup_was_missed(job) {
                job.review = Some(reason);
            }
        });
    }

    async fn look_up_again<H: Host>(&self, host: &H, job_id: &str) -> Result<Again, CommandError> {
        let job = self.job(job_id).ok_or(CommandError::UnknownJob)?;
        if job.state != JobState::NeedsReview || job.review == Some(ReviewReason::Conflict) {
            return Err(CommandError::WrongState);
        }
        let settings = self.settings();
        let meta = self.tmdb(host, &settings).map_err(lookup_error)?;
        if let Some(filed) = self
            .identify_again_on_discdb(host, &meta, &settings, &job)
            .await
        {
            return Ok(if filed { Again::Filed } else { Again::Waiting });
        }
        let label = best_label([job.disc_name.as_deref().unwrap_or(""), job.label.as_str()]);
        // Only titles still on disk can be filed, in the disc's own order.
        let mut ripped: Vec<&RippedTitle> =
            job.titles.iter().filter(|t| t.file.is_some()).collect();
        ripped.sort_by_key(|t| t.title_id);
        let lookup = lookup_error;

        match job.kind {
            // What a person read off the disc is used by the set, below.
            // One that missed its lookup is looked up by the series it was
            // said to be; without one, by its name, as any other.
            Some(JobKind::Tv)
                if job.on_the_box.is_some()
                    && (!lookup_was_missed(&job) || series_of(&job).is_some()) =>
            {
                if let Some(series) = series_of(&job).filter(|_| lookup_was_missed(&job)) {
                    meta.series(series).await.map_err(lookup)?;
                    self.looked_up(job_id, ReviewReason::Tv);
                }
                Ok(Again::of(self.settle_set_checked(host, job_id).await?))
            }
            Some(JobKind::Tv) => {
                let titles = episode_titles(&ripped);
                let shows = settings.shows_dir.clone();
                let whole = filed_whole(&self.lock().jobs);
                let evidence = TvEvidence {
                    label: &label,
                    titles: &titles,
                    frame_rate: None,
                    last_filed: &|series, season| last_filed_episode(&shows, series, season),
                    filed_whole: Some(&whole),
                };
                let found = identify_tv(&meta, &evidence).await.map_err(lookup)?;
                self.looked_up(job_id, ReviewReason::Tv);
                let filing = match (found.series(), found.season) {
                    (Some(series), Some(season)) if found.confident() => {
                        let name = SeriesName {
                            title: &series.name,
                            year: series.year,
                            tmdb_id: series.id,
                            server: settings.media_server,
                        };
                        let targets: Vec<(u32, PathBuf)> = found
                            .assignments
                            .iter()
                            .map(|a| {
                                let path = name.episode_path(
                                    &settings.shows_dir,
                                    season,
                                    a.episode,
                                    a.last_episode,
                                    a.episode_name.as_deref(),
                                    "mkv",
                                );
                                (a.title_id, path)
                            })
                            .collect();
                        let note = season_note(series, season);
                        // Something already there is a question for a person.
                        (!targets
                            .iter()
                            .any(|(_, path)| already_filed(path).is_some()))
                        .then_some((targets, note))
                    }
                    _ => None,
                };
                self.update_job(job_id, |job| job.tv = Some(found));
                match filing {
                    Some((targets, note)) => {
                        let shows = settings.shows_dir.as_path();
                        if self.file_as(job_id, shows, &targets, |job| job.note = Some(note)) {
                            Ok(Again::Filed)
                        } else {
                            Err(CommandError::WrongState)
                        }
                    }
                    // Not placed on its own: try it with the other discs
                    // of the series that are waiting.
                    None => Ok(Again::of(self.settle_set_checked(host, job_id).await?)),
                }
            }
            Some(JobKind::Movie) => {
                let main = job
                    .main_title
                    .and_then(|id| ripped.iter().find(|t| t.title_id == id))
                    .or_else(|| ripped.iter().max_by_key(|t| t.duration_secs))
                    .copied();
                // Nothing ripped to look up by its length.
                let Some(main) = main else {
                    return Ok(Again::NotLookedUp);
                };
                let evidence = MovieEvidence {
                    label: &label,
                    duration_secs: main.duration_secs,
                    frame_rate: None,
                };
                let found = identify_movie(&meta, &evidence).await.map_err(lookup)?;
                let best = found
                    .best()
                    .filter(|_| found.confident)
                    .map(|best| MovieChoice::from(&best.movie));
                // Several feature-length titles stay a question either way.
                let one_feature = ripped.len() == 1;
                self.looked_up(
                    job_id,
                    if !one_feature {
                        ReviewReason::SeveralFeatures
                    } else if found.candidates.is_empty() && label.generic {
                        ReviewReason::GenericLabel
                    } else if found.candidates.is_empty() {
                        ReviewReason::NoMatch
                    } else {
                        ReviewReason::NotConfident
                    },
                );
                self.update_job(job_id, |job| job.candidates.clone_from(&found.candidates));
                match best.filter(|_| one_feature) {
                    Some(choice) => self
                        .resolve_review(job_id, main.title_id, choice)
                        .map(|()| Again::Filed),
                    None => Ok(Again::Waiting),
                }
            }
            // A person has to say what it is before it can be looked up.
            Some(JobKind::Unknown) | None => Ok(Again::NotLookedUp),
        }
    }

    /// The TheDiscDB part of [`Engine::identify_again`]: with the lookup on,
    /// and the disc's fingerprint and MakeMKV's description of it kept, ask
    /// TheDiscDB. `Some(true)` when it named the disc and it is being filed;
    /// `None` to carry on without it.
    async fn identify_again_on_discdb<H: Host>(
        &self,
        host: &H,
        meta: &(impl Metadata + TvMetadata),
        settings: &Settings,
        job: &Job,
    ) -> Option<bool> {
        let discdb = host.discdb(settings)?;
        let hash = job.disc_hash.as_deref()?;
        let log = fs::read_to_string(job.scan_log.as_ref()?).ok()?;
        let scan = makemkv::DiscScan::from_log(&log, settings.min_length_secs);
        let (finding, plan) = from_discdb::consult(&discdb, meta, settings, hash, &scan).await;
        self.update_job(&job.id, |job| job.discdb = finding);
        let plan = plan?;
        // Only what was ripped can be filed: every film or episode must be
        // here, and nothing may be in the way. Extras that were not ripped
        // are left out.
        let ripped = |id: u32| {
            job.titles
                .iter()
                .any(|t| t.title_id == id && t.file.is_some())
        };
        if !plan.main.iter().all(|(id, _)| ripped(*id))
            || plan
                .main
                .iter()
                .any(|(_, path)| already_filed(path).is_some())
        {
            return None;
        }
        // Another cut that was copied for review is filed as a version of
        // the film, wanted or not: it is off the disc already.
        let copied_cuts = plan
            .offered
            .iter()
            .filter(|item| item.kind == DiscItemKind::Cut)
            .map(|item| (item.title_id, item.target.clone()));
        let targets: Vec<(u32, PathBuf)> = plan
            .main
            .iter()
            .cloned()
            .chain(
                plan.also
                    .iter()
                    .cloned()
                    .chain(copied_cuts)
                    .filter(|(id, path)| ripped(*id) && already_filed(path).is_none()),
            )
            .collect();
        let main = plan.main[0].0;
        let root = match plan.library {
            Library::Movies => &settings.movies_dir,
            Library::Shows => &settings.shows_dir,
        };
        let filed = self.file_as(&job.id, root, &targets, |job| match plan.library {
            Library::Movies => {
                job.kind = Some(JobKind::Movie);
                job.main_title = Some(main);
                job.choice = plan
                    .identification
                    .as_ref()
                    .and_then(|found| found.best())
                    .map(|best| MovieChoice::from(&best.movie));
                if let Some(found) = &plan.identification {
                    job.candidates.clone_from(&found.candidates);
                }
            }
            Library::Shows => {
                job.kind = Some(JobKind::Tv);
                job.main_title = None;
                job.note = plan.tv.as_ref().and_then(|found| {
                    let (series, season) = (found.series()?, found.season?);
                    Some(season_note(series, season))
                });
                job.tv.clone_from(&plan.tv);
            }
        });
        Some(filed)
    }

    /// Where each title would go as the episode it is said to be, and what
    /// the library already has there. Nothing is changed.
    async fn episode_plan<H: Host>(
        &self,
        host: &H,
        series_id: u64,
        season: u32,
        episodes: &[EpisodeAnswer],
    ) -> Result<EpisodePlan, CommandError> {
        let settings = self.settings();
        let lookup = lookup_error;
        let meta = self.tmdb(host, &settings).map_err(lookup)?;
        let series = meta.series(series_id).await.map_err(lookup)?.summary();
        let listed = meta.season(series_id, season).await.map_err(lookup)?;
        let name = SeriesName {
            title: &series.name,
            year: series.year,
            tmdb_id: series.id,
            server: settings.media_server,
        };
        let mut places = Vec::with_capacity(episodes.len());
        for answer in episodes {
            let known = |number: u32| listed.episodes.iter().find(|e| e.number == number);
            let Some(first) = known(answer.episode) else {
                return Err(CommandError::NoSuchEpisode(season, answer.episode));
            };
            let last = answer.last_episode.filter(|last| *last > answer.episode);
            if let Some(last) = last
                && known(last).is_none()
            {
                return Err(CommandError::NoSuchEpisode(season, last));
            }
            // A run of episodes is named by its first only when it has one name.
            let episode_name = if last.is_none() {
                first.name.as_deref()
            } else {
                None
            };
            let path = name.episode_path(
                &settings.shows_dir,
                season,
                answer.episode,
                last,
                episode_name,
                "mkv",
            );
            let there = already_filed(&path);
            places.push((*answer, path, there));
        }
        Ok(EpisodePlan { series, places })
    }

    /// Which of the episodes a rip's titles are said to be are in the
    /// library already, so a person can say what to do about them before
    /// anything is filed.
    pub async fn episodes_already_filed<H: Host>(
        &self,
        host: &H,
        series_id: u64,
        season: u32,
        episodes: &[EpisodeAnswer],
    ) -> Result<Vec<FiledEpisode>, CommandError> {
        let plan = self.episode_plan(host, series_id, season, episodes).await?;
        Ok(plan
            .places
            .into_iter()
            .filter_map(|(answer, _, there)| {
                Some(FiledEpisode {
                    title_id: answer.title_id,
                    episode: answer.episode,
                    path: there?,
                })
            })
            .collect())
    }

    /// Settle a job in review as episodes of one season of a series, as a
    /// person named them. Titles given no episode are deleted. Nothing is
    /// changed unless every episode exists on TMDB. An episode already in
    /// the library stops it too, unless `if_filed` says what to do then:
    /// keep the library's file and delete this rip of it, or put this rip
    /// in its place.
    ///
    /// A TV rip held because some of its episodes clashed with files in
    /// the library is settled here too: the person numbers its episodes
    /// again, or says to keep or replace what is there. Episodes it filed
    /// before the clash stay as they are.
    pub async fn resolve_review_tv<H: Host>(
        &self,
        host: &H,
        job_id: &str,
        series_id: u64,
        season: u32,
        episodes: &[EpisodeAnswer],
        if_filed: Option<IfFiled>,
    ) -> Result<(), CommandError> {
        let job = self.job(job_id).ok_or(CommandError::UnknownJob)?;
        if job.state != JobState::NeedsReview
            || (job.review == Some(ReviewReason::Conflict) && !is_tv_clash(&job))
        {
            return Err(CommandError::WrongState);
        }
        if episodes.is_empty() {
            return Err(CommandError::NoEpisodes);
        }
        let mut taken = BTreeSet::new();
        for answer in episodes {
            if !job
                .titles
                .iter()
                .any(|t| t.title_id == answer.title_id && t.file.is_some())
            {
                return Err(CommandError::UnknownTitle);
            }
            let last = answer.last_episode.filter(|last| *last > answer.episode);
            for number in answer.episode..=last.unwrap_or(answer.episode) {
                if !taken.insert(number) {
                    return Err(CommandError::SameEpisode(number));
                }
            }
        }

        let settings = self.settings();
        let EpisodePlan { series, places } =
            self.episode_plan(host, series_id, season, episodes).await?;
        let mut targets = Vec::with_capacity(places.len());
        let mut replaced = Vec::new();
        for (answer, path, there) in places {
            match (there, if_filed) {
                (None, _) => {}
                (Some(there), None) => {
                    return Err(CommandError::EpisodeFiled(
                        answer.episode,
                        there.display().to_string(),
                    ));
                }
                // Left out, its rip is deleted with the titles not numbered.
                (Some(_), Some(IfFiled::Keep)) => continue,
                (Some(there), Some(IfFiled::Replace)) => replaced.push((answer.title_id, there)),
            }
            targets.push((answer.title_id, path));
        }
        if targets.is_empty() {
            return Err(CommandError::AllFiled);
        }

        let note = season_note(&series, season);
        let clash = is_tv_clash(&job);
        let filed = self.file_in_review(job_id, &settings.shows_dir, &targets, clash, |job| {
            job.kind = Some(JobKind::Tv);
            job.main_title = None;
            job.choice = None;
            job.target = None;
            job.in_the_way = None;
            job.if_filed = None;
            job.note = Some(note);
            for title in &mut job.titles {
                title.replaces = replaced
                    .iter()
                    .find(|(id, _)| *id == title.title_id)
                    .map(|(_, there)| there.clone());
            }
        });
        if !filed {
            return Err(CommandError::WrongState);
        }
        // Knowing where this disc sits may place the series' other discs
        // that are waiting. They stay as they are if it does not.
        // Not a disc with episodes missing: the others would be laid
        // straight after what it kept, with no room for what it did not.
        if !has_gaps(&job)
            && let Some(by_hand) = PlacedByHand::from_answers(&job, season, episodes)
        {
            let _ = self.settle_set(host, series_id, Some(&by_hand)).await;
        }
        Ok(())
    }

    /// Work out which episodes a TV rip waiting in review holds from what
    /// is said in them, and file it. Only ever done when a person asks: it
    /// takes a while, and it spends the few downloads OpenSubtitles allows
    /// a day.
    ///
    /// The subtitles near the start of the disc's first title are read and
    /// compared with published subtitles for one episode after another
    /// (`season` first, or the season the disc is thought to be) until one
    /// says the same. The disc's other titles are taken to follow in order,
    /// which the last title is checked against before anything is filed.
    ///
    /// Each step is told to the user interface as it starts, and so is the
    /// reason if it stops short. The result is where the disc was placed:
    /// its season, and its first and last episodes.
    pub async fn place_by_subtitles<H: Host>(
        &self,
        host: &H,
        job_id: &str,
        series_id: Option<u64>,
        season: Option<u32>,
    ) -> Result<(u32, u32, u32), CommandError> {
        let mut record = SubtitleRecord {
            job_id: job_id.to_owned(),
            at: unix_now(),
            ..SubtitleRecord::default()
        };
        let placed = self
            .place_by_subtitles_quietly(host, job_id, series_id, season, &mut record)
            .await;
        record.outcome = match &placed {
            Ok((season, first, last)) => {
                format!("filed as season {season}, episodes {first} to {last}")
            }
            Err(error) => format!("nothing filed: {error}"),
        };
        // Kept so a wrong or failed match can be looked into afterwards.
        let file = self
            .inner
            .paths
            .jobs
            .with_file_name("subtitles")
            .join("runs")
            .join(format!("{job_id}.json"));
        if let (Some(dir), Ok(json)) = (file.parent(), serde_json::to_vec_pretty(&record)) {
            let _ = fs::create_dir_all(dir);
            let _ = write_atomic(&file, &json, Access::Normal);
        }
        if let Err(error) = &placed {
            self.subtitle_step(
                job_id,
                SubtitleStep::Failed {
                    message: error.to_string(),
                },
            );
        }
        placed
    }

    fn subtitle_step(&self, job_id: &str, step: SubtitleStep) {
        self.emit(Event::Subtitles(SubtitleSearch {
            job_id: job_id.to_owned(),
            step,
        }));
    }

    async fn place_by_subtitles_quietly<H: Host>(
        &self,
        host: &H,
        job_id: &str,
        series_id: Option<u64>,
        season: Option<u32>,
        record: &mut SubtitleRecord,
    ) -> Result<(u32, u32, u32), CommandError> {
        let job = self.job(job_id).ok_or(CommandError::UnknownJob)?;
        if job.state != JobState::NeedsReview || job.review == Some(ReviewReason::Conflict) {
            return Err(CommandError::WrongState);
        }
        let series_id = series_id
            .or_else(|| series_of(&job))
            .ok_or(CommandError::NoSeries)?;
        let mut ripped: Vec<&RippedTitle> =
            job.titles.iter().filter(|t| t.file.is_some()).collect();
        ripped.sort_by_key(|t| t.title_id);
        let titles = episode_titles(&ripped);
        let file_of = |title: &RippedTitle| title.file.clone().unwrap_or_default();
        let (Some(first), Some(last)) = (ripped.first(), ripped.last()) else {
            return Err(CommandError::UnknownTitle);
        };

        let settings = self.settings();
        let source = host
            .dialogue(&settings)
            .ok_or(CommandError::NoSubtitleKey)?;
        let lookup = lookup_error;
        let meta = self.tmdb(host, &settings).map_err(lookup)?;
        let series = meta.series(series_id).await.map_err(lookup)?;

        // Every episode the first title could be, likeliest first: the
        // app's own guess, then the season named, then the others in order.
        let guess = job
            .tv
            .as_ref()
            .filter(|tv| tv.series().map(|s| s.id) == Some(series_id));
        let hint = season
            .or(job.on_the_box.map(|said| said.season))
            .or(guess.and_then(|tv| tv.season));
        let filed = filed_episodes(&settings.shows_dir, series_id);
        let mut candidates: Vec<(u32, u32)> = guess
            .and_then(|tv| Some((tv.season?, tv.assignments.first()?.episode)))
            .into_iter()
            .collect();
        let mut seasons: Vec<_> = series.seasons.iter().filter(|s| s.number > 0).collect();
        seasons.sort_by_key(|s| (Some(s.number) != hint, s.number));
        for listed in seasons {
            candidates.extend((1..=listed.episode_count).map(|e| (listed.number, e)));
        }
        let mut seen = BTreeSet::new();
        candidates.retain(|c| !filed.contains(c) && seen.insert(*c));

        let said = |e: SpokenError| CommandError::Subtitles(e.to_string());
        self.subtitle_step(job_id, SubtitleStep::Reading { title: 1 });
        let lines = host
            .spoken(&file_of(first), &settings.language)
            .await
            .map_err(said)?;
        let heard = Spoken::from_lines(lines.iter().map(String::as_str));
        record.series_id = series_id;
        record.read.push(SubtitlesRead {
            title_id: first.title_id,
            lines,
        });
        if heard.len() < crate::identify::dialogue::MIN_RUNS {
            return Err(CommandError::Subtitles(
                "too little is said in this disc's subtitles to tell its episodes by".to_owned(),
            ));
        }

        let mut fetches = 0;
        let mut start = None;
        let of = candidates.len() as u32;
        for (checked, (in_season, episode)) in candidates.into_iter().enumerate() {
            self.subtitle_step(
                job_id,
                SubtitleStep::Comparing {
                    season: in_season,
                    episode,
                    checked: checked as u32 + 1,
                    of,
                },
            );
            let published = self
                .published(&source, &mut fetches, series_id, in_season, episode)
                .await?;
            let same = published.is_some_and(|published| {
                let same = heard.is_same_episode(&published);
                record.compared.push(SubtitlesCompared {
                    title_id: first.title_id,
                    season: in_season,
                    episode,
                    share: heard.share_in(&published),
                    same,
                });
                same
            });
            if same {
                start = Some((in_season, episode));
                break;
            }
            if fetches >= DIALOGUE_FETCHES {
                break;
            }
        }
        let Some((in_season, first_episode)) = start else {
            return Err(CommandError::Subtitles(format!(
                "no episode of {} checked says what this disc's first title says",
                series.name
            )));
        };

        // The rest follow in order, a title that runs double holding two.
        let mut next = first_episode;
        let answers: Vec<EpisodeAnswer> = titles
            .iter()
            .map(|title| {
                let answer = EpisodeAnswer {
                    title_id: title.id,
                    episode: next,
                    last_episode: title.double.then_some(next + 1),
                };
                next = answer.last_episode.unwrap_or(next) + 1;
                answer
            })
            .collect();
        let last_episode = answers
            .last()
            .map_or(first_episode, |a| a.last_episode.unwrap_or(a.episode));
        if let Some(end) = answers.last().filter(|_| answers.len() > 1) {
            self.subtitle_step(
                job_id,
                SubtitleStep::Reading {
                    title: answers.len() as u32,
                },
            );
            let lines = host
                .spoken(&file_of(last), &settings.language)
                .await
                .map_err(said)?;
            let heard = Spoken::from_lines(lines.iter().map(String::as_str));
            record.read.push(SubtitlesRead {
                title_id: last.title_id,
                lines,
            });
            self.subtitle_step(
                job_id,
                SubtitleStep::Checking {
                    season: in_season,
                    episode: end.episode,
                },
            );
            let published = self
                .published(&source, &mut fetches, series_id, in_season, end.episode)
                .await?;
            // With nothing published for it there is nothing to check against.
            let differs = published.is_some_and(|published| {
                let same = heard.is_same_episode(&published);
                record.compared.push(SubtitlesCompared {
                    title_id: last.title_id,
                    season: in_season,
                    episode: end.episode,
                    share: heard.share_in(&published),
                    same,
                });
                !same
            });
            if differs {
                return Err(CommandError::Subtitles(format!(
                    "the first title is season {in_season} episode {first_episode}, but the last is not episode {}, so the disc is not in order; give each title its episode",
                    end.episode
                )));
            }
        }
        self.subtitle_step(
            job_id,
            SubtitleStep::Filing {
                season: in_season,
                first_episode,
                last_episode,
            },
        );
        self.resolve_review_tv(host, job_id, series_id, in_season, &answers, None)
            .await?;
        Ok((in_season, first_episode, last_episode))
    }

    fn subtitle_allowance_file(&self) -> PathBuf {
        self.inner
            .paths
            .jobs
            .with_file_name("subtitles")
            .join("allowance.json")
    }

    /// Keep what the subtitle service last said is left of the day's
    /// downloads. When it did not say when its count starts again, a day
    /// from now is assumed.
    fn note_subtitle_allowance(&self, allowance: Allowance) {
        // The time last heard still stands if it has not come yet.
        let known = self.subtitle_allowance().and_then(|kept| kept.resets_at);
        let kept = Allowance {
            resets_at: allowance.resets_at.or(known).or(Some(unix_now() + 86_400)),
            ..allowance
        };
        let file = self.subtitle_allowance_file();
        if let (Some(dir), Ok(json)) = (file.parent(), serde_json::to_vec(&kept)) {
            let _ = fs::create_dir_all(dir);
            let _ = write_atomic(&file, &json, Access::Normal);
        }
    }

    /// Sign in to the subtitle service with the account in the settings, to
    /// check it works, and say what is left of the day's downloads.
    pub async fn check_subtitle_account<H: Host>(
        &self,
        host: &H,
    ) -> Result<Option<Allowance>, CommandError> {
        let settings = self.settings();
        let source = host
            .dialogue(&settings)
            .ok_or(CommandError::NoSubtitleKey)?;
        let signed_in = source.sign_in().await;
        if let Some(allowance) = source.allowance() {
            self.note_subtitle_allowance(allowance);
        }
        signed_in.map_err(|e| CommandError::Subtitles(e.to_string()))?;
        Ok(self.subtitle_allowance())
    }

    /// What is left of today's subtitle downloads, as the service last
    /// said. `None` when it has not been asked since its count last started
    /// again, so the allowance is whole as far as anyone knows.
    pub fn subtitle_allowance(&self) -> Option<Allowance> {
        let kept: Allowance =
            serde_json::from_slice(&fs::read(self.subtitle_allowance_file()).ok()?).ok()?;
        kept.resets_at
            .is_some_and(|at| at > unix_now())
            .then_some(kept)
    }

    /// What is said in one episode, from its published subtitles: the copy
    /// kept from an earlier look, or fetched and kept. `None` when nothing
    /// is published for it.
    async fn published(
        &self,
        source: &impl DialogueSource,
        fetches: &mut usize,
        series_id: u64,
        season: u32,
        episode: u32,
    ) -> Result<Option<Spoken>, CommandError> {
        let language = self.settings().language;
        let kept = self
            .inner
            .paths
            .jobs
            .with_file_name("subtitles")
            .join(format!(
                "{series_id}-s{season:02}e{episode:02}-{}.srt",
                language.to_lowercase()
            ));
        if let Ok(text) = fs::read_to_string(&kept) {
            return Ok(Some(Spoken::from_srt(&text)));
        }
        *fetches += 1;
        let fetched = source.episode(series_id, season, episode, &language).await;
        if let Some(allowance) = source.allowance() {
            self.note_subtitle_allowance(allowance);
        }
        let text = fetched.map_err(|e: DialogueError| CommandError::Subtitles(e.to_string()))?;
        Ok(text.map(|text| {
            // Not keeping it only costs a download next time.
            if let Some(dir) = kept.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = write_atomic(&kept, text.as_bytes(), Access::Normal);
            Spoken::from_srt(&text)
        }))
    }

    /// Record the season and disc number a person read off a TV disc (and
    /// the series, if they chose one). For a disc still being ripped it is
    /// used when the rip ends. For one waiting in review it is used now, and
    /// the result says whether the disc could be filed with it.
    pub async fn say_what_the_box_says<H: Host>(
        &self,
        host: &H,
        job_id: &str,
        said: OnTheBox,
    ) -> Result<bool, CommandError> {
        let waiting = {
            let mut shared = self.lock();
            let job = find_job(&mut shared.jobs, job_id)?;
            let waiting = job.state == JobState::NeedsReview
                && !matches!(
                    job.review,
                    Some(ReviewReason::Conflict | ReviewReason::NextPart)
                );
            let ripping = job.state == JobState::Ripping
                && job.titles.iter().all(|t| t.target.is_none())
                && job.kind != Some(JobKind::Movie);
            if !waiting && !ripping {
                return Err(CommandError::WrongState);
            }
            if said.series_id.is_none() && guessed_series(job).is_none() {
                return Err(CommandError::NoSeries);
            }
            job.on_the_box = Some(said);
            if job.chosen_during_rip {
                // The numbers off the box say it is TV after all.
                job.chosen_during_rip = false;
                job.keep_for_next_disc = false;
                job.choice = None;
            }
            if waiting {
                job.kind = Some(JobKind::Tv);
                job.review = Some(ReviewReason::Tv);
                job.main_title = None;
            }
            waiting
        };
        self.persist();
        if let Some(job) = self.job(job_id) {
            self.emit(Event::Job(Box::new(job)));
        }
        if !waiting {
            return Ok(false);
        }
        let series = self
            .job(job_id)
            .as_ref()
            .and_then(series_of)
            .ok_or(CommandError::NoSeries)?;
        let filed = self.settle_set(host, series, None).await?;
        Ok(filed.iter().any(|id| id == job_id))
    }

    /// [`Engine::settle_set`] for the series a job in review is thought to
    /// be. True when that job was filed by it.
    async fn settle_set_of<H: Host>(&self, host: &H, job_id: &str) -> bool {
        self.settle_set_checked(host, job_id).await.unwrap_or(false)
    }

    /// [`Engine::settle_set_of`], with what went wrong asking TMDB.
    async fn settle_set_checked<H: Host>(
        &self,
        host: &H,
        job_id: &str,
    ) -> Result<bool, CommandError> {
        let series = self
            .job(job_id)
            .filter(in_a_set)
            .as_ref()
            .and_then(series_of);
        match series {
            Some(series) => Ok(self
                .settle_set(host, series, None)
                .await?
                .iter()
                .any(|id| id == job_id)),
            None => Ok(false),
        }
    }

    /// Place the TV rips waiting in review for one series together, as discs
    /// laid end to end over the series (see [`crate::identify::tv_set`]).
    /// If they fit the series' listing in exactly one way, and nothing can
    /// be missing at either end of the run or a person has numbered every
    /// disc, they are all filed, and their ids returned. Otherwise each
    /// keeps the closest fit as its best guess, for a person to confirm. A
    /// disc without which the rest fit, when they fit nowhere with it, is
    /// left in review as it was.
    ///
    /// `by_hand` is a disc of the same series a person has just placed,
    /// which the others must run on from or up to.
    async fn settle_set<H: Host>(
        &self,
        host: &H,
        series_id: u64,
        by_hand: Option<&PlacedByHand>,
    ) -> Result<Vec<String>, CommandError> {
        let settings = self.settings();
        let (mut members, filed_whole): (Vec<Job>, Vec<WholeDisc>) = {
            let shared = self.lock();
            let members = shared
                .jobs
                .iter()
                .filter(|job| in_a_set(job) && series_of(job) == Some(series_id))
                .cloned()
                .collect();
            (members, filed_whole(&shared.jobs))
        };
        members.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        // The same disc ripped twice is placed once; the second copy stays.
        // That goes for another rip of the disc a person has just placed,
        // too: its episodes are taken, so it would fit nowhere and hold the
        // other discs back.
        let mut seen: BTreeSet<String> = by_hand
            .and_then(|placed| placed.disc_hash.clone())
            .into_iter()
            .collect();
        members.retain(|job| {
            job.disc_hash
                .as_ref()
                .is_none_or(|hash| seen.insert(hash.clone()))
        });
        // What each disc says of itself: a person's word over the label's.
        let stated: Vec<(Option<u32>, Option<u32>)> = members.iter().map(stated_of).collect();
        // One disc alone is only worth trying when it says where it belongs:
        // otherwise it has already been tried by itself.
        let alone = members.len() + usize::from(by_hand.is_some()) < 2;
        if members.is_empty() || (alone && stated[0].0.is_none()) {
            return Ok(Vec::new());
        }

        let lookup = lookup_error;
        let meta = self.tmdb(host, &settings).map_err(lookup)?;
        let details = meta.series(series_id).await.map_err(lookup)?;
        let mut seasons = Vec::new();
        for season in details.seasons.iter().filter(|s| s.number > 0) {
            seasons.push(
                meta.season(series_id, season.number)
                    .await
                    .map_err(lookup)?,
            );
        }
        let filed = filed_episodes(&settings.shows_dir, series_id);

        let titles: Vec<Vec<EpisodeTitle>> = members
            .iter()
            .map(|job| {
                let mut ripped: Vec<&RippedTitle> =
                    job.titles.iter().filter(|t| t.file.is_some()).collect();
                ripped.sort_by_key(|t| t.title_id);
                episode_titles(&ripped)
            })
            .collect();
        let mut discs: Vec<SetDisc<'_>> = titles
            .iter()
            .zip(&stated)
            .map(|(titles, (season, number))| {
                // A later disc whose earlier one is not waiting here carries
                // on from the season's last episode in the library, but only
                // when that episode is known to be the end of the disc
                // before it: filed whole from a disc so numbered. Otherwise
                // a disc between them may never have been ripped.
                let follows_library =
                    number.is_some_and(|n| n > 1 && !stated.contains(&(*season, Some(n - 1))));
                let first_episode = season.filter(|_| follows_library).and_then(|season| {
                    let (_, last) = *filed.range((season, 0)..=(season, u32::MAX)).next_back()?;
                    let number = (*number)?;
                    carries_on_from_library(&filed_whole, series_id, season, number, last)
                        .then_some(last + 1)
                });
                SetDisc {
                    titles,
                    frame_rate: None,
                    season: *season,
                    number: *number,
                    first_episode,
                }
            })
            .collect();
        if let Some(by_hand) = by_hand {
            discs.push(SetDisc {
                titles: &by_hand.titles,
                frame_rate: None,
                season: Some(by_hand.season),
                number: None,
                first_episode: Some(by_hand.first_episode),
            });
        }
        let placement = place(&seasons, &discs, members.len(), &|season, episode| {
            filed.contains(&(season, episode))
        });
        // The waiting discs the arrangements are of, in their order; a stray
        // left out stays in review as it is.
        let kept: Vec<&Job> = placement.kept(members.len()).map(|i| &members[i]).collect();
        // A person's numbers for every disc are taken at their word, though
        // the discs may not reach the season's end.
        let numbered = kept
            .iter()
            .all(|job| job.on_the_box.is_some_and(|said| said.disc.is_some()));

        let series = details.summary();
        // The series a disc is filed or guessed under leads its candidates.
        let lead_with_series = |tv: &mut TvIdentification| {
            tv.candidates.retain(|c| c.series.id != series.id);
            tv.candidates.insert(
                0,
                SeriesCandidate {
                    series: series.clone(),
                    title_score: 1.0,
                },
            );
        };
        // A stray left out keeps no guess of an earlier try that falls on
        // episodes in the library, or on those the rest are about to fill.
        if let Some(stray) = placement.left_out.map(|index| &members[index]) {
            let mut taken = filed.clone();
            for placed in placement
                .settled(numbered)
                .iter()
                .flat_map(|only| &only.discs)
            {
                taken.extend(placed.assignments.iter().flat_map(|a| {
                    (a.episode..=a.last_episode.unwrap_or(a.episode)).map(|n| (placed.season, n))
                }));
            }
            let stale = stray.tv.as_ref().is_some_and(|tv| {
                tv.season.is_some_and(|season| {
                    tv.assignments.iter().any(|a| {
                        (a.episode..=a.last_episode.unwrap_or(a.episode))
                            .any(|n| taken.contains(&(season, n)))
                    })
                })
            });
            if stale {
                self.update_job(&stray.id, |job| {
                    if job.state != JobState::NeedsReview {
                        return;
                    }
                    if let Some(tv) = job.tv.as_mut() {
                        tv.assignments.clear();
                        if tv.doubts.is_empty() {
                            tv.doubts.push(TvDoubt::StartUnknown);
                        }
                    }
                });
            }
        }
        let Some(only) = placement.settled(numbered) else {
            // Not settled: show the closest fit as each disc's best guess.
            if let Some(best) = placement.found.found.first() {
                for (job, placed) in kept.iter().zip(&best.discs) {
                    self.update_job(&job.id, |job| {
                        if job.state != JobState::NeedsReview {
                            return;
                        }
                        let tv = job.tv.get_or_insert_with(TvIdentification::default);
                        lead_with_series(tv);
                        tv.season = Some(placed.season);
                        tv.assignments.clone_from(&placed.assignments);
                        tv.doubts
                            .retain(|d| !matches!(d, TvDoubt::NoSeries | TvDoubt::SeriesUnclear));
                        if tv.doubts.is_empty() {
                            tv.doubts.push(TvDoubt::StartUnknown);
                        }
                    });
                }
            }
            return Ok(Vec::new());
        };

        let name = SeriesName {
            title: &series.name,
            year: series.year,
            tmdb_id: series.id,
            server: settings.media_server,
        };
        let targets: Vec<Vec<(u32, PathBuf)>> = only
            .discs
            .iter()
            .take(kept.len())
            .map(|placed| {
                placed
                    .assignments
                    .iter()
                    .map(|a| {
                        let path = name.episode_path(
                            &settings.shows_dir,
                            placed.season,
                            a.episode,
                            a.last_episode,
                            a.episode_name.as_deref(),
                            "mkv",
                        );
                        (a.title_id, path)
                    })
                    .collect()
            })
            .collect();
        // Something already there is a question for a person.
        if targets
            .iter()
            .flatten()
            .any(|(_, path)| already_filed(path).is_some())
        {
            return Ok(Vec::new());
        }
        let mut settled = Vec::new();
        for ((job, placed), targets) in kept.iter().zip(&only.discs).zip(&targets) {
            let note = season_note(&series, placed.season);
            let filed = self.file_as(&job.id, &settings.shows_dir, targets, |job| {
                let tv = job.tv.get_or_insert_with(TvIdentification::default);
                lead_with_series(tv);
                tv.season = Some(placed.season);
                tv.assignments.clone_from(&placed.assignments);
                tv.doubts.clear();
                job.note = Some(note);
            });
            if filed {
                settled.push(job.id.clone());
            }
        }
        Ok(settled)
    }

    /// Send a job in review to be filed: each title in `targets` goes where
    /// it says, and every other ripped title is set aside, to be deleted
    /// once the rest is filed.
    ///
    /// Does nothing unless the job is still waiting in review: a lookup can
    /// take a while, and meanwhile someone may have named or discarded it.
    fn file_as(
        &self,
        job_id: &str,
        library_root: &Path,
        targets: &[(u32, PathBuf)],
        change: impl FnOnce(&mut Job),
    ) -> bool {
        self.file_in_review(job_id, library_root, targets, false, change)
    }

    /// [`Engine::file_as`], also for a TV rip held because its episodes
    /// clashed with the library's when `clash` is set. Of such a rip, the
    /// titles already filed before the clash (no file left, a target) are
    /// kept as the record of where they went.
    fn file_in_review(
        &self,
        job_id: &str,
        library_root: &Path,
        targets: &[(u32, PathBuf)],
        clash: bool,
        change: impl FnOnce(&mut Job),
    ) -> bool {
        let mut applied = false;
        self.update_job(job_id, |job| {
            if job.state != JobState::NeedsReview
                || (job.review == Some(ReviewReason::Conflict) && !(clash && is_tv_clash(job)))
            {
                return;
            }
            applied = true;
            for title in &mut job.titles {
                if clash && title.file.is_none() && title.target.is_some() {
                    continue;
                }
                title.target = targets
                    .iter()
                    .find(|(id, _)| *id == title.title_id)
                    .map(|(_, path)| path.clone());
            }
            set_aside_titles(job, |t| t.target.is_some());
            job.library_root = Some(library_root.to_owned());
            // Drawn up for what the disc was first taken to be.
            job.also_on_disc.clear();
            change(job);
            job.review = None;
            job.error = None;
            job.error_detail = None;
            job.state = JobState::Moving;
        });
        if applied {
            self.inner.filing.notify_one();
        }
        applied
    }

    /// Say which film a disc is while it is still ripping, or take that back
    /// with `None`. For a single-title film disc that was not identified
    /// with confidence, and for a disc read as TV whose episodes were not
    /// placed, which a person may know to be a film. Once the rip ends it is
    /// filed as this film instead of waiting in review; of a disc read as
    /// TV, the longest title is the film and the rest are dropped.
    pub fn choose_during_rip(
        &self,
        job_id: &str,
        choice: Option<MovieChoice>,
        keep_for_next_disc: bool,
    ) -> Result<(), CommandError> {
        let job = {
            let mut shared = self.lock();
            let job = find_job(&mut shared.jobs, job_id)?;
            if job.state != JobState::Ripping
                || !(can_choose_during_rip(job) || can_say_film_during_rip(job))
            {
                return Err(CommandError::WrongState);
            }
            if choice.is_some() {
                // A film has no season or disc number.
                job.on_the_box = None;
            }
            job.chosen_during_rip = choice.is_some();
            job.keep_for_next_disc = choice.is_some() && keep_for_next_disc;
            job.choice = choice;
            job.clone()
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        Ok(())
    }

    /// Say, while a disc is being ripped, that the film the app matched it
    /// to is wrong, or for a TV disc that the episodes it placed it as are
    /// (or, with `doubted` false, that it was right after all). The copy
    /// carries on; when it finishes, or a TV disc is stopped keeping the
    /// episodes copied, the rip waits in review to be named, instead of
    /// being filed under the wrong name.
    pub fn doubt_match(&self, job_id: &str, doubted: bool) -> Result<(), CommandError> {
        let job = {
            let mut shared = self.lock();
            let job = find_job(&mut shared.jobs, job_id)?;
            if !can_doubt_match(job) {
                return Err(CommandError::WrongState);
            }
            job.doubted = doubted;
            job.clone()
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        Ok(())
    }

    /// Say which of the other things on a film's disc (its other cuts and
    /// bonus features, `Job::also_on_disc`) to copy after the film, before
    /// the tray opens. `title_ids` is the whole set wanted: an item left out
    /// is no longer wanted. Items already being copied, copied or tried keep
    /// their state whatever is said.
    ///
    /// Refused once nothing more will be copied from the disc: the rip is
    /// over or has been stopped, or the last look for ticked items found
    /// none. A tick is therefore either copied or refused, never accepted
    /// and then left. Refused too while a person says the film is not the
    /// one it was matched to: the rip then waits in review to be named, and
    /// whatever is not the film is deleted there.
    pub fn also_copy(&self, job_id: &str, title_ids: &[u32]) -> Result<(), CommandError> {
        {
            let mut shared = self.lock();
            let open = shared.offers.contains(job_id);
            // Stopped, though the disc's task has yet to notice.
            let stopped = shared
                .busy
                .values()
                .any(|(id, cancel)| id == job_id && cancel.is_cancelled());
            let job = find_job(&mut shared.jobs, job_id)?;
            // A title the offer does not list is asked for from a view of
            // the job that is out of date.
            let unknown = title_ids
                .iter()
                .any(|id| job.also_on_disc.iter().all(|item| item.title_id != *id));
            if job.state != JobState::Ripping || !open || stopped || unknown || job.doubted {
                return Err(CommandError::WrongState);
            }
            for item in &mut job.also_on_disc {
                if matches!(item.state, DiscItemState::Offered | DiscItemState::Wanted) {
                    item.state = if title_ids.contains(&item.title_id) {
                        DiscItemState::Wanted
                    } else {
                        DiscItemState::Offered
                    };
                }
            }
            // Sent under the lock that `take_wanted` changes the job under,
            // so the window never hears of a tick after hearing it taken.
            self.emit(Event::Job(Box::new(job.clone())));
        }
        self.persist();
        Ok(())
    }

    /// Take the titles a person has ticked on job `id`'s offer, to copy
    /// them now: each goes from wanted to being copied. With none ticked,
    /// or `carry_on` false, or the rip stopped or its film said to be the
    /// wrong one, nothing is taken and the offer is closed under the same
    /// lock that [`Engine::also_copy`] ticks under, so a tick can never land
    /// after the last look and be left.
    ///
    /// Also gives the names of the ticked titles that will not be copied
    /// because `carry_on` is false: the disc or MakeMKV gave out. Those are
    /// marked as not copied. Ticks left by a person's own stop, or by a
    /// doubted film, go back on offer as they were.
    fn take_wanted(
        &self,
        id: &str,
        cancel: &CancellationToken,
        carry_on: bool,
    ) -> (Vec<u32>, Vec<String>) {
        let mut shared = self.lock();
        let mut batch = Vec::new();
        let mut dropped = Vec::new();
        let mut changed = false;
        if let Some(job) = shared.jobs.iter_mut().find(|job| job.id == id) {
            let stopped = cancel.is_cancelled() || job.doubted;
            let take = carry_on && !stopped;
            let before = job.also_on_disc.clone();
            let ticked = job
                .also_on_disc
                .iter_mut()
                .filter(|item| item.state == DiscItemState::Wanted)
                // Never a title the job already has: its folder holds
                // that title's finished file.
                .filter(|item| job.titles.iter().all(|t| t.title_id != item.title_id));
            for item in ticked {
                if take {
                    item.state = DiscItemState::Copying;
                    batch.push(item.title_id);
                } else if !stopped {
                    item.state = DiscItemState::Failed;
                    dropped.push(item.name.clone());
                }
            }
            if batch.is_empty() {
                // Ticked, and not to be copied after all.
                withdraw_offer(job);
            }
            changed = job.also_on_disc != before;
            if changed {
                // Sent under the lock, as by `also_copy`.
                self.emit(Event::Job(Box::new(job.clone())));
            }
        }
        if batch.is_empty() {
            shared.offers.remove(id);
        }
        drop(shared);
        if changed {
            self.persist();
        }
        (batch, dropped)
    }

    /// Send a finished rip whose film a person named while it was copying
    /// on its way: to filing, or to wait for the film's next disc, which is
    /// worth a notice.
    fn carry_on_as_named(&self, id: &str) -> Option<Notice> {
        let keep = self.job(id).is_some_and(|job| job.keep_for_next_disc);
        self.update_job(id, |job| {
            job.state = after_naming_during_rip(job);
            job.review = None;
        });
        if !keep {
            self.inner.filing.notify_one();
            return None;
        }
        self.job(id).map(|job| Notice {
            kind: NoticeKind::Done,
            title: format!("Waiting for the next disc of {}", job.display_name()),
            body: "Put the next disc in: it is joined onto this one before the film is filed."
                .to_owned(),
            job_id: Some(id.to_owned()),
        })
    }

    /// For a finished rip read as TV that a person said is a film: make it
    /// that film (see [`film_said_during_rip`]). True when it was done.
    fn made_the_film_said_during_rip(&self, id: &str) -> bool {
        let mut made = false;
        self.update_job(id, |job| made = film_said_during_rip(job));
        made
    }

    /// True when a person named this disc's film during the rip and the
    /// reason for review is only that the app could not name it itself.
    fn named_during_rip(&self, id: &str, reason: ReviewReason) -> bool {
        let film_question = matches!(
            reason,
            ReviewReason::GenericLabel
                | ReviewReason::NoMatch
                | ReviewReason::NotConfident
                | ReviewReason::LookupFailed
                | ReviewReason::TmdbRefused
        );
        film_question
            && !self.continues_a_held_film(id)
            && self.job(id).is_some_and(|job| {
                job.chosen_during_rip
                    && job.choice.is_some()
                    && job.main_file().is_some()
                    && can_choose_during_rip(&job)
            })
    }

    /// Register MakeMKV with a key (a purchased one, or the free beta key
    /// from MakeMKV's forum). Refused while a disc is being read, because
    /// MakeMKV's settings file is in use then.
    pub async fn register_makemkv(&self, key: &str) -> Result<(), CommandError> {
        if self.is_busy() {
            return Err(CommandError::Busy);
        }
        let settings = self.settings();
        let exe = crate::platform::find_makemkvcon(settings.makemkvcon_path.as_deref())
            .ok_or_else(|| CommandError::Makemkv("MakeMKV is not installed".to_owned()))?;
        MakeMkv::new(exe)
            .with_settings_file(self.inner.options.makemkv_settings_file.clone())
            .register(key)
            .await
            .map_err(|e| CommandError::Makemkv(e.to_string()))?;
        self.inner.key_expired.store(false, Ordering::Relaxed);
        self.set_status(|status| {
            status.makemkv_key_expired = false;
            status.makemkv_has_key = Some(true);
        });
        self.check_again();
        Ok(())
    }

    /// True while a finished rip is waiting to be, or being, moved into the
    /// library: not a moment to move library folders about.
    pub fn is_filing(&self) -> bool {
        let shared = self.lock();
        !shared.joining.is_empty() || shared.jobs.iter().any(|job| job.state == JobState::Moving)
    }

    /// [`Engine::is_filing`], leaving out rips a person paused: they wait
    /// for that person, and lose nothing if the app closes meanwhile.
    pub fn is_filing_unheld(&self) -> bool {
        let shared = self.lock();
        !shared.joining.is_empty()
            || (!shared.status.filing_paused
                && shared
                    .jobs
                    .iter()
                    .any(|job| job.state == JobState::Moving && !job.filing_paused))
    }

    /// True while a rip's files are being moved into the library: on a
    /// network share, a copy that keeps everything else asked of it waiting.
    pub fn is_moving(&self) -> bool {
        !self.lock().status.filing_now.is_empty()
    }

    /// How much of the staging folder the titles set aside take: those
    /// passed over for another when a rip was named, kept until that one is
    /// filed, whatever state its rip is in now.
    pub fn set_aside_bytes(&self) -> u64 {
        self.lock()
            .jobs
            .iter()
            .flat_map(|job| &job.set_aside)
            .filter(|t| t.file.is_some())
            .filter_map(|t| t.size_bytes)
            .sum()
    }

    /// A disc refused for lack of room in staging, said with how much of it
    /// titles set aside take, which filing or discarding their rips frees.
    /// Those rips may be in Needs review, waiting for the library or failed,
    /// so no one place is named. Not for a staging folder on a disk that
    /// isn't connected.
    fn with_set_aside_room(&self, message: String) -> String {
        let held = self.set_aside_bytes();
        let staging = self.settings().staging_dir;
        if held == 0 || crate::fsutil::missing_volume(&staging).is_some() {
            return message;
        }
        format!(
            "{message} Titles left out when rips were named take up {} of the staging folder. They're kept until their rips are filed or discarded.",
            gigabytes(held)
        )
    }

    /// True while any disc is being scanned or ripped.
    pub fn is_busy(&self) -> bool {
        !self.lock().busy.is_empty()
    }

    /// Keep the job list in step after filed files were moved to another
    /// film or series (see [`crate::library::refile`]): each job's recorded
    /// destination follows its files, and takes `choice` and `note`.
    pub fn refiled(
        &self,
        report: &RefileReport,
        old_folders: &[PathBuf],
        choice: Option<MovieChoice>,
        note: Option<String>,
    ) {
        let follow = |path: &Path| -> Option<PathBuf> {
            if let Some(rename) = report.moved.iter().find(|r| r.from == path) {
                return Some(rename.to.clone());
            }
            // A TV job records its season folder, which has no rename of
            // its own. A file the refile left behind keeps its old path.
            old_folders.iter().find_map(|folder| {
                let rel = path.strip_prefix(folder).ok()?;
                Some(report.new_folder.join(rel)).filter(|new| new.is_dir())
            })
        };
        // Where each recorded path has gone, worked out before taking the
        // lock: following a season folder asks the library's disk, which on
        // a network share can take a long time to answer.
        let recorded: Vec<PathBuf> = {
            let shared = self.lock();
            shared
                .jobs
                .iter()
                .flat_map(|job| {
                    job.target
                        .iter()
                        .chain(job.titles.iter().filter_map(|t| t.target.as_ref()))
                })
                .cloned()
                .collect()
        };
        let followed: BTreeMap<PathBuf, PathBuf> = recorded
            .into_iter()
            .filter_map(|path| follow(&path).map(|to| (path, to)))
            .collect();
        let follow = |path: &Path| followed.get(path).cloned();
        let changed: Vec<Job> = {
            let mut shared = self.lock();
            let mut changed = Vec::new();
            for job in &mut shared.jobs {
                let moved = job.target.as_deref().and_then(follow);
                let Some(target) = moved else {
                    continue;
                };
                job.target = Some(target);
                for title in &mut job.titles {
                    if let Some(to) = title.target.as_deref().and_then(follow) {
                        title.target = Some(to);
                    }
                }
                if choice.is_some() {
                    job.choice.clone_from(&choice);
                }
                if note.is_some() {
                    job.note.clone_from(&note);
                }
                changed.push(job.clone());
            }
            changed
        };
        if changed.is_empty() {
            return;
        }
        self.persist();
        for job in changed {
            self.emit(Event::Job(Box::new(job)));
        }
        self.refresh_media_servers();
    }

    /// Throw away what a rip still has waiting in staging.
    ///
    /// A rip that had filed part of itself before it stopped (the film,
    /// before another cut or a bonus feature failed, or some episodes) keeps
    /// what is in the library: only staging is emptied, and the rip is done,
    /// with a note, so its disc is not ripped again when it goes back in.
    pub fn discard_job(&self, job_id: &str) -> Result<(), CommandError> {
        let discardable = |state: JobState| {
            matches!(
                state,
                JobState::NeedsReview
                    | JobState::AwaitingPart
                    | JobState::WaitingForLibrary
                    | JobState::FilingStopped
                    | JobState::Failed
            )
        };
        // Titles no longer in staging that may have gone into the library.
        let (state, moved) = {
            let mut shared = self.lock();
            if shared.joining.contains(job_id) {
                return Err(CommandError::Joining);
            }
            let job = find_job(&mut shared.jobs, job_id)?;
            if !discardable(job.state) {
                return Err(CommandError::WrongState);
            }
            let moved: Vec<(u32, PathBuf)> = job
                .titles
                .iter()
                .filter(|t| t.file.is_none())
                .filter_map(|t| Some((t.title_id, t.target.clone()?)))
                .collect();
            (job.state, moved)
        };
        // Looked at without the lock: the library may be on a slow share.
        let filed: Vec<(u32, PathBuf)> = moved
            .into_iter()
            .filter(|(_, path)| path.is_file())
            .collect();
        let job = {
            let mut shared = self.lock();
            if shared.joining.contains(job_id) {
                return Err(CommandError::Joining);
            }
            let job = find_job(&mut shared.jobs, job_id)?;
            // Moved on meanwhile (filed, discarded): leave it be.
            if job.state != state {
                return Err(CommandError::WrongState);
            }
            for title in &mut job.titles {
                title.file = None;
            }
            // Deleted with the rest of its folder below.
            job.set_aside.clear();
            job.review = None;
            job.finished_at = Some(unix_now());
            if filed.is_empty() {
                job.state = JobState::Discarded;
            } else {
                let film = filed
                    .iter()
                    .find(|(id, _)| job.kind == Some(JobKind::Movie) && Some(*id) == job.main_title)
                    .map(|(_, path)| path.clone());
                job.state = JobState::Done;
                job.error = None;
                job.error_detail = None;
                job.note = Some(if film.is_some() {
                    "The film is filed. What else was copied from its disc was discarded."
                        .to_owned()
                } else {
                    "What was filed stays in your library. The rest of what was copied was discarded."
                        .to_owned()
                });
                job.target = film
                    .or_else(|| job.target.clone())
                    .or_else(|| Some(filed[0].1.clone()));
            }
            job.clone()
        };
        // Not under the lock: deleting gigabytes, on whatever disk staging
        // is on, would hold up everything else that needs it.
        remove_job_files(&job);
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        Ok(())
    }

    /// Notice rips waiting for a person (for review, or for the library)
    /// whose files were deleted outside the app: a title whose file has gone
    /// is forgotten, and a rip with none left is marked discarded, so it
    /// stops being offered for review. One whose film had already been filed
    /// (the copy was stopped, or the library went, before its other cuts or
    /// bonus features followed) is done instead: the film is in the library.
    ///
    /// Nothing is concluded while the staging folder's own folder is missing:
    /// that is an unplugged drive, not deleted files.
    fn forget_deleted_rips(&self) {
        let waiting = |state: JobState| {
            matches!(
                state,
                JobState::NeedsReview
                    | JobState::AwaitingPart
                    | JobState::WaitingForLibrary
                    | JobState::FilingStopped
            )
        };
        // Looked at without holding the lock: a slow disk mustn't stall the app.
        /// A rip that is waiting, as it stood when it was looked at.
        struct Waiting {
            id: String,
            state: JobState,
            staging: PathBuf,
            files: Vec<PathBuf>,
            /// Where the film went, if it is no longer in staging.
            film: Option<PathBuf>,
        }
        let candidates: Vec<Waiting> = self
            .lock()
            .jobs
            .iter()
            .filter(|job| waiting(job.state))
            .map(|job| Waiting {
                id: job.id.clone(),
                state: job.state,
                staging: job.staging_dir.clone(),
                files: job
                    .titles
                    .iter()
                    .chain(&job.set_aside)
                    .filter_map(|t| t.file.clone())
                    .collect(),
                film: job
                    .titles
                    .iter()
                    .find(|t| Some(t.title_id) == job.main_title && t.file.is_none())
                    .and_then(|t| t.target.clone())
                    .filter(|_| job.kind == Some(JobKind::Movie)),
            })
            .collect();
        let mut gone: Vec<(String, JobState, Vec<PathBuf>, Option<PathBuf>)> = Vec::new();
        for rip in candidates {
            let reachable = rip.staging.parent().is_some_and(Path::is_dir);
            let missing: Vec<PathBuf> = rip.files.into_iter().filter(|f| !f.exists()).collect();
            if reachable && !missing.is_empty() {
                let film = rip.film.filter(|path| path.is_file());
                gone.push((rip.id, rip.state, missing, film));
            }
        }
        if gone.is_empty() {
            return;
        }

        let mut changed = Vec::new();
        {
            let mut shared = self.lock();
            for (id, state, missing, film) in gone {
                // Settled meanwhile (filed, discarded): leave it be.
                let Some(job) = shared
                    .jobs
                    .iter_mut()
                    .find(|j| j.id == id && j.state == state)
                else {
                    continue;
                };
                for title in &mut job.titles {
                    if title.file.as_ref().is_some_and(|f| missing.contains(f)) {
                        title.file = None;
                    }
                }
                // A title set aside whose file has gone can't be chosen.
                job.set_aside
                    .retain(|t| !t.file.as_ref().is_some_and(|f| missing.contains(f)));
                if job.titles.iter().all(|t| t.file.is_none()) {
                    job.set_aside.clear();
                    remove_job_files(job);
                    job.review = None;
                    job.finished_at = Some(unix_now());
                    if let Some(film) = film {
                        // The film was filed before the rest went.
                        job.state = JobState::Done;
                        job.target = Some(film);
                        job.note = Some(
                            "The film is filed. What else was copied from its disc was deleted outside RoxTheRipper before it was filed."
                                .to_owned(),
                        );
                    } else {
                        job.state = JobState::Discarded;
                        job.note = Some("Its files were deleted outside RoxTheRipper.".to_owned());
                    }
                }
                changed.push(job.clone());
            }
        }
        if changed.is_empty() {
            return;
        }
        self.persist();
        for job in changed {
            self.emit(Event::Job(Box::new(job)));
        }
    }

    /// Try again to file a job whose move failed or is waiting for the library.
    pub fn retry_job(&self, job_id: &str) -> Result<(), CommandError> {
        let job = {
            let mut shared = self.lock();
            let job = find_job(&mut shared.jobs, job_id)?;
            // A named film still on disk, or a rip (episodes) whose every
            // remaining file already knows where it goes.
            let film = job.choice.is_some() && job.main_file().is_some();
            let ripped: Vec<&RippedTitle> =
                job.titles.iter().filter(|t| t.file.is_some()).collect();
            let targeted = !ripped.is_empty() && ripped.iter().all(|t| t.target.is_some());
            let can_file = film || targeted;
            let retryable = matches!(
                job.state,
                JobState::WaitingForLibrary
                    | JobState::FilingStopped
                    | JobState::Failed
                    // A film held for a next disc that isn't coming.
                    | JobState::AwaitingPart
            );
            if !(retryable && can_file) {
                return Err(CommandError::WrongState);
            }
            job.state = JobState::Moving;
            job.error = None;
            job.error_detail = None;
            job.finished_at = None;
            job.clone()
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        self.inner.filing.notify_one();
        Ok(())
    }

    // ---- shared state ----------------------------------------------------

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.inner
            .shared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Tell every user interface, and the webhook if one is set.
    fn notify(&self, notice: Notice) {
        let url = self
            .settings()
            .webhook_url
            .filter(|url| !url.trim().is_empty());
        if let (Some(url), Ok(runtime)) = (url, tokio::runtime::Handle::try_current()) {
            let notice = notice.clone();
            runtime.spawn(async move {
                if let Err(error) = outbound::send_webhook(&url, &notice).await {
                    eprintln!("rox: webhook: {error}");
                }
            });
        }
        self.emit(Event::Notice(notice));
    }

    /// Ask the media servers set up in the settings, if any, to look for
    /// the new files.
    fn refresh_media_servers(&self) {
        let settings = self.settings();
        if !outbound::has_media_server(&settings) {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                for (server, result) in outbound::refresh_media_servers(&settings).await {
                    if let Err(error) = result {
                        eprintln!("rox: {server}: {error}");
                    }
                }
            });
        }
    }

    fn emit(&self, event: Event) {
        // No receivers is normal: the window may not have connected yet.
        let _ = self.inner.events.send(event);
    }

    /// Record what drive `index` is doing, and bring the status up to date.
    fn set_drive(&self, device: Option<String>, info: DriveInfo, activity: Activity) {
        {
            let mut shared = self.lock();
            match shared.drives.get_mut(&info.index) {
                Some(slot) => {
                    if device.is_some() {
                        slot.device = device;
                    }
                    slot.info = info;
                    slot.activity = activity;
                }
                None => {
                    shared.drives.insert(
                        info.index,
                        DriveSlot {
                            device,
                            info,
                            activity,
                        },
                    );
                }
            }
        }
        self.show_drives();
    }

    /// Show every drive, the busiest as the status's own.
    fn show_drives(&self) {
        let drives: Vec<DriveStatus> = self
            .lock()
            .drives
            .values()
            .map(|slot| DriveStatus {
                drive: slot.info.clone(),
                activity: slot.activity.clone(),
            })
            .collect();
        let main = drives
            .iter()
            .min_by_key(|d| (busyness(&d.activity), d.drive.index))
            .cloned();
        self.set_status(|status| {
            if let Some(main) = main {
                status.activity = main.activity;
                status.drive = Some(main.drive);
            }
            // One drive needs no list beside it.
            status.drives = if drives.len() > 1 { drives } else { Vec::new() };
        });
    }

    /// Something stops every drive, or there are none: show that instead.
    fn clear_drives(&self, activity: Activity) {
        self.lock().drives.clear();
        self.set_status(|status| {
            status.activity = activity;
            status.drive = None;
            status.drives = Vec::new();
        });
    }

    /// TMDB, as the engine asks it with the key in `settings`: every answer
    /// it gives notes whether that key is taken or refused (see [`Watched`]).
    pub fn tmdb<H: Host>(
        &self,
        host: &H,
        settings: &Settings,
    ) -> Result<Watched<H::Meta>, MetadataError> {
        let credential = settings.tmdb_credential.clone();
        match host.metadata(settings) {
            Ok(meta) => Ok(Watched {
                meta,
                engine: self.clone(),
                credential,
            }),
            Err(error) => {
                if error == MetadataError::Unauthorized {
                    self.tmdb_refused_with(credential.as_deref());
                }
                Err(error)
            }
        }
    }

    /// True when `credential` is the key saved now.
    fn is_saved_key(&self, credential: Option<&str>) -> bool {
        credential.is_some() && self.lock().settings.tmdb_credential.as_deref() == credential
    }

    /// TMDB refused `credential`. Said until another key is saved or TMDB
    /// takes this one after all; a key no longer saved is not spoken for.
    fn tmdb_refused_with(&self, credential: Option<&str>) {
        if self.is_saved_key(credential) {
            self.set_status(|status| {
                status.tmdb_key_refused = true;
                status.tmdb_key_unchecked = false;
            });
        }
    }

    /// TMDB answered a question asked with `credential`. If that is the key
    /// saved and it had been refused, or was not checked since replacing
    /// one that was, the rips held up by the refusal are looked up again.
    fn tmdb_answered_with(&self, credential: Option<&str>) {
        if !self.is_saved_key(credential) {
            return;
        }
        let was = {
            let status = &self.lock().status;
            status.tmdb_key_refused || status.tmdb_key_unchecked
        };
        if was {
            self.set_status(|status| {
                status.tmdb_key_refused = false;
                status.tmdb_key_unchecked = false;
            });
            self.inner.relookup.notify_one();
        }
    }

    /// Ask TMDB whether it takes `credential`, as "Check" does in the window.
    /// Asked as every other question is (see [`Engine::tmdb`]), so when it is
    /// the key saved, a refusal is said in the status, and an answer clears
    /// any refusal and looks up again what it was refused for. Any other key
    /// is only checked, and taken as accepted if it is saved next (see
    /// [`Engine::tmdb_key_tested`]).
    pub async fn check_tmdb_key<H: Host>(
        &self,
        host: &H,
        credential: &str,
    ) -> Result<(), MetadataError> {
        let credential = credential.trim();
        let settings = Settings {
            tmdb_credential: Some(credential.to_owned()),
            ..self.settings()
        };
        let tmdb = self.tmdb(host, &settings)?;
        // Any authorised request proves the key; what comes back does not
        // matter.
        tmdb.search_movies("Casablanca", None).await?;
        self.tmdb_key_tested(credential);
        Ok(())
    }

    /// TMDB accepted `credential` when it was checked before saving (see
    /// `test_tmdb` in the window). Saving it is then taken as accepted;
    /// if it is the key saved already, it is accepted now.
    pub fn tmdb_key_tested(&self, credential: &str) {
        let credential = credential.trim().to_owned();
        let saved = self.is_saved_key(Some(&credential));
        *self
            .inner
            .tmdb_tested
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(credential);
        if saved {
            self.tmdb_key_accepted();
        }
    }

    /// TMDB has accepted the key now saved: whatever it refused before is
    /// over, and every rip it could not be asked about is looked up again.
    fn tmdb_key_accepted(&self) {
        self.set_status(|status| {
            status.tmdb_key_refused = false;
            status.tmdb_key_unchecked = false;
        });
        self.inner.relookup.notify_one();
    }

    /// The key saved is now `credential`. One TMDB accepted when checked is
    /// accepted. One saved without that check is not known to work: what
    /// the old key was refused for stays as it is, said as a key not yet
    /// checked, until TMDB is asked with it. With no key at all, there is
    /// no refusal to speak of.
    fn tmdb_key_changed(&self, credential: Option<&str>) {
        let Some(credential) = credential else {
            self.set_status(|status| {
                status.tmdb_key_refused = false;
                status.tmdb_key_unchecked = false;
            });
            return;
        };
        let tested = self
            .inner
            .tmdb_tested
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            == Some(credential);
        if tested {
            self.tmdb_key_accepted();
        } else {
            self.set_status(|status| {
                if status.tmdb_key_refused {
                    status.tmdb_key_refused = false;
                    status.tmdb_key_unchecked = true;
                }
            });
        }
    }

    fn set_status(&self, change: impl FnOnce(&mut Status)) {
        let (status, unchecked_changed) = {
            let mut shared = self.lock();
            let before = shared.status.clone();
            change(&mut shared.status);
            if shared.status == before {
                return;
            }
            let unchecked_changed = shared.status.tmdb_key_unchecked != before.tmdb_key_unchecked;
            (shared.status.clone(), unchecked_changed)
        };
        // Kept with the jobs, so a restart says the same of the key.
        if unchecked_changed {
            self.persist();
        }
        self.emit(Event::Status(status));
    }

    fn job(&self, id: &str) -> Option<Job> {
        self.lock().jobs.iter().find(|j| j.id == id).cloned()
    }

    fn update_job(&self, id: &str, change: impl FnOnce(&mut Job)) {
        let job = {
            let mut shared = self.lock();
            let Some(job) = shared.jobs.iter_mut().find(|j| j.id == id) else {
                return;
            };
            change(job);
            job.clone()
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
    }

    fn persist(&self) {
        let _guard = self
            .inner
            .save_lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (jobs, unchecked, filing_paused) = {
            let shared = self.lock();
            (
                shared.jobs.clone(),
                shared.status.tmdb_key_unchecked,
                shared.status.filing_paused,
            )
        };
        if let Err(error) = store::save_all(&self.inner.paths.jobs, &jobs, unchecked, filing_paused)
        {
            eprintln!("rox: {error}");
        }
    }

    /// Wait for `pause`, a wake-up call, or shutdown.
    async fn idle(&self, pause: Duration) {
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            () = self.inner.wake.notified() => {}
            () = self.inner.shutdown.cancelled() => {}
        }
    }

    // ---- drive loop ------------------------------------------------------

    /// What stops ripping right now, or the MakeMKV to rip with.
    fn gate(&self, settings: &Settings) -> Result<MakeMkv, Activity> {
        let blocked = |blocker| Activity::Blocked { blocker };
        if !settings.setup_done {
            return Err(blocked(Blocker::SetupIncomplete));
        }
        let Some(exe) = platform::find_makemkvcon(settings.makemkvcon_path.as_deref()) else {
            return Err(blocked(missing_makemkv(settings)));
        };
        if let Some(blocker) = self.lock().refusal {
            return Err(blocked(blocker));
        }
        let has_key = settings
            .tmdb_credential
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty());
        if !has_key {
            return Err(blocked(Blocker::TmdbKeyMissing));
        }
        if self.lock().status.paused {
            return Err(Activity::Paused);
        }
        Ok(MakeMkv::new(exe)
            .with_min_length(settings.min_length_secs)
            .with_settings_file(self.inner.options.makemkv_settings_file.clone())
            .with_disc_files(self.inner.options.read_disc_files)
            .with_no_progress_after(self.inner.options.no_progress_after)
            .with_key_expiry_flag(self.inner.key_expired.clone()))
    }

    /// If MakeMKV has just said its key expired, say so once: it carries on
    /// as an unregistered copy, which may or may not still read discs.
    fn note_key_expiry(&self) {
        if !self.inner.key_expired.swap(false, Ordering::Relaxed)
            || self.lock().status.makemkv_key_expired
        {
            return;
        }
        self.set_status(|status| status.makemkv_key_expired = true);
        self.notify(Notice {
            kind: NoticeKind::MakemkvKeyExpired,
            title: "MakeMKV's key has expired".to_owned(),
            body: "MakeMKV has dropped its key. Discs it reads without one are still ripped; \
                   add a new key in Setup for the rest."
                .to_owned(),
            job_id: None,
        });
    }

    /// The blocker to show for a refusal. Once MakeMKV has dropped an
    /// expired key it only says its trial is over or its version too old;
    /// the key is still what changed, and a new one what puts it right.
    fn refusal_shown(&self, blocker: Blocker) -> Blocker {
        let lapsed = self.lock().status.makemkv_key_expired;
        match blocker {
            Blocker::MakemkvExpired | Blocker::MakemkvTooOld if lapsed => {
                Blocker::MakemkvKeyExpired
            }
            other => other,
        }
    }

    async fn drive_loop<H: Host>(&self, host: &Arc<H>) {
        let shutdown = &self.inner.shutdown;
        let options = &self.inner.options;
        // One task per disc being read, so other drives are watched meanwhile.
        let mut discs = JoinSet::new();
        loop {
            while discs.try_join_next().is_some() {}
            if shutdown.is_cancelled() {
                break;
            }
            self.forget_deleted_rips();
            self.open_owed_trays(&**host).await;
            let settings = self.settings();
            let makemkv = match self.gate(&settings) {
                Ok(makemkv) => makemkv,
                Err(activity) => {
                    // A disc already being read carries on, and says so.
                    if !self.is_busy() {
                        self.clear_drives(activity);
                    }
                    self.idle(options.blocked_interval).await;
                    continue;
                }
            };
            // The system's own view of the drives, read without sending them
            // anything.
            let view = host.optical_view().await;
            // With a single drive, nothing else needs watching while it reads
            // a disc, and MakeMKV is left alone with the drive: unless the
            // system now knows of a drive that was not there at the last look.
            let only_drive = self.lock().drive_count <= 1;
            let drives_changed = {
                let shared = self.lock();
                match (&view, &shared.listed_drives) {
                    (Some(view), Some(listed)) => platform::drives_in_view(view) != listed,
                    _ => false,
                }
            };
            if only_drive
                && !drives_changed
                && (self.is_busy() || self.finished_disc_is_resting(&**host))
            {
                self.idle(options.poll_interval).await;
                continue;
            }

            // Leave the drives alone until the view changes, also while
            // another drive is ripping. MakeMKV opens and reads each drive it
            // lists, and a drive asked while it is still loading a disc may
            // give up and eject it.
            // Not while a disc is awaited, though: one that goes again before
            // it is named returns the view to what it was.
            let quiet = self.lock().quiet.clone();
            if view.is_some() && view == quiet && self.lock().arriving.is_empty() {
                self.idle(options.poll_interval).await;
                continue;
            }

            // A change the system's own records explain (a disc gone, or a
            // disc loaded in a drive already listed) is acted on at once.
            // Asking MakeMKV instead takes about a minute while another
            // drive rips, and a disc put in meanwhile waits for it. Only
            // from a view that was understood: a look asked for (`quiet`
            // cleared) is always MakeMKV's.
            if quiet.is_some()
                && let Some(seen) = &view
            {
                let followed = self
                    .follow_system(host, &makemkv, &settings, seen, &mut discs)
                    .await;
                let pause = match followed {
                    Followed::Settled => {
                        // Unless a look was asked for meanwhile (`quiet`
                        // cleared, as by "rip again"), which still stands.
                        let mut shared = self.lock();
                        if shared.quiet == quiet {
                            shared.quiet.clone_from(&view);
                        }
                        Some(options.poll_interval)
                    }
                    Followed::Arriving => Some(options.poll_interval.min(Duration::from_secs(1))),
                    Followed::Finishing | Followed::Paused => Some(options.poll_interval),
                    Followed::Unclear => None,
                };
                if let Some(pause) = pause {
                    self.idle(pause).await;
                    continue;
                }
            }

            let finished_before = self.lock().finished_discs;
            let drives = tokio::select! {
                () = shutdown.cancelled() => break,
                drives = makemkv.list_drives() => drives,
            };
            self.note_key_expiry();
            if self.lock().status.paused {
                // Paused while MakeMKV was listing drives.
                continue;
            }
            if self.lock().finished_discs != finished_before {
                // A disc was finished with (and maybe ejected) while MakeMKV
                // was looking: what it saw may be out of date. Look again.
                continue;
            }
            // What this listing saw stands until the view changes, unless a
            // drive was caught part-way (still loading, or in a state not
            // understood): then look again at the next poll.
            let settled = drives.as_ref().is_ok_and(|drives| {
                drives
                    .iter()
                    .all(|drive| !matches!(drive.state, DriveState::Loading | DriveState::Unknown))
            });
            if drives.is_ok() {
                self.lock().listed_drives = view
                    .as_deref()
                    .map(|view| platform::drives_in_view(view).to_owned());
            }
            self.lock().quiet = settled.then(|| view.clone()).flatten();
            match drives {
                Ok(drives) => {
                    self.on_drives(host, &makemkv, &settings, &drives, &mut discs)
                        .await;
                    let understood = view.as_deref().filter(|_| settled);
                    self.learn_drives(&**host, understood, &drives).await;
                    self.idle(options.poll_interval).await;
                }
                Err(error) => {
                    let chosen = settings.makemkvcon_path.is_some();
                    let activity = match error {
                        makemkv::Error::NotFound(_) => Activity::Blocked {
                            blocker: missing_makemkv(&settings),
                        },
                        // The copy chosen in Settings is there but will not
                        // start, broken by an update, say.
                        makemkv::Error::Spawn(_) if chosen => Activity::Blocked {
                            blocker: Blocker::MakemkvChosenUnusable,
                        },
                        other => match refusal_blocker(&other) {
                            Some(blocker) => Activity::Blocked {
                                blocker: self.refusal_shown(blocker),
                            },
                            None => Activity::Trouble {
                                message: other.to_string(),
                            },
                        },
                    };
                    if !self.is_busy() {
                        self.clear_drives(activity);
                    }
                    self.idle(options.blocked_interval).await;
                }
            }
        }
        // Discs in progress end themselves on shutdown; let them record it.
        while discs.join_next().await.is_some() {}
    }

    /// True while the disc MakeMKV last saw finished in the only drive is
    /// still there, going by the host's mark and so without waking the drive.
    /// Asking for it to be ripped again, or the disc going, ends the rest.
    fn finished_disc_is_resting<H: Host>(&self, host: &H) -> bool {
        let mut shared = self.lock();
        let still = shared.resting.as_ref().is_some_and(|resting| {
            shared.handled.contains_key(&resting.drive)
                && host.disc_mark(&resting.device).as_deref() == Some(resting.mark.as_str())
        });
        if !still {
            shared.resting = None;
        }
        still
    }

    async fn on_drives<H: Host>(
        &self,
        host: &Arc<H>,
        makemkv: &MakeMkv,
        settings: &Settings,
        drives: &[Drive],
        discs: &mut JoinSet<()>,
    ) {
        {
            let mut shared = self.lock();
            shared.drive_count = drives.len();
            shared.listed_once = true;
            shared.resting = None;
            // Forget drives that have gone, unless one is still reading.
            let listed: BTreeSet<u32> = drives.iter().map(|d| d.index).collect();
            let busy: BTreeSet<u32> = shared.busy.keys().copied().collect();
            shared
                .drives
                .retain(|index, _| listed.contains(index) || busy.contains(index));
            shared
                .connected
                .retain(|index, _| listed.contains(index) || busy.contains(index));
            let now = unix_now();
            for index in &listed {
                shared.connected.entry(*index).or_insert((now, 0));
            }
            // `handled` is kept for a drive missing from this listing: a USB
            // drive waking from sleep can drop out of one listing and come
            // back with the same disc, which must not be ripped again. It is
            // cleared once the drive is seen without that disc.
        }
        if drives.is_empty() && !self.is_busy() {
            self.clear_drives(Activity::NoDrive);
            return;
        }

        for drive in drives {
            // A drive reading a disc reports for itself.
            if self.lock().busy.contains_key(&drive.index) {
                continue;
            }
            let first_look = self.lock().seen.insert(drive.index);
            let info = DriveInfo {
                index: drive.index,
                name: drive.drive_name.clone(),
                state: drive.state,
                disc_label: drive.disc_name.clone(),
            };
            let activity = match drive.state {
                DriveState::Inserted => {
                    if !self.already_handled(&**host, drive).await {
                        self.spawn_disc(host, makemkv, settings, drive, info, discs);
                        continue;
                    }
                    // The finished disc is still here. With one drive there is
                    // nothing else to watch, so leave it in peace until it goes.
                    if drives.len() == 1
                        && let Some(device) = &drive.device
                        && let Some(mark) = host.disc_mark(device)
                    {
                        self.lock().resting = Some(Resting {
                            drive: drive.index,
                            device: device.clone(),
                            mark,
                        });
                    }
                    // Keep pointing at the job that was just finished, if any.
                    let current = self
                        .lock()
                        .drives
                        .get(&drive.index)
                        .map(|slot| slot.activity.clone());
                    match current {
                        Some(current @ Activity::DiscFinished { .. }) => current,
                        _ => Activity::DiscFinished { job_id: None },
                    }
                }
                DriveState::Loading => Activity::DiscLoading,
                DriveState::EmptyOpen => Activity::WaitingForDisc { tray_open: true },
                DriveState::EmptyClosed => {
                    // On launch with an empty drive, open the tray as an
                    // invitation. Only then: a tray shut empty later was shut
                    // on purpose.
                    // Not by asking every drive, though, where a request with
                    // no drive named does that: it would open the others too,
                    // one perhaps just started on.
                    let reaches_others = drive.device.is_none()
                        && platform::UNNAMED_EJECT_REACHES_EVERY_DRIVE
                        && drives.len() > 1;
                    let invite = first_look && settings.open_tray_when_idle && !reaches_others;
                    let tray_open = invite && host.eject(drive.device.as_deref()).await.is_ok();
                    Activity::WaitingForDisc { tray_open }
                }
                DriveState::NoDrive | DriveState::Unknown => Activity::Trouble {
                    message: "The drive reported a state that is not understood.".to_owned(),
                },
            };
            if drive.state != DriveState::Inserted {
                let mut shared = self.lock();
                shared.handled.remove(&drive.index);
                // Borne out: the disc did go.
                shared.let_go.remove(&drive.index);
            }
            self.set_drive(drive.device.clone(), info, activity);
        }
    }

    /// Start on the disc in `drive`: its job, and the task that takes it
    /// through.
    fn spawn_disc<H: Host>(
        &self,
        host: &Arc<H>,
        makemkv: &MakeMkv,
        settings: &Settings,
        drive: &Drive,
        info: DriveInfo,
        discs: &mut JoinSet<()>,
    ) {
        let (id, cancel) = self.start_disc(settings, drive, info);
        let (engine, host) = (self.clone(), Arc::clone(host));
        let (makemkv, settings, drive) = (makemkv.clone(), settings.clone(), drive.clone());
        discs.spawn(async move {
            // Sleep would stall the drive part-way through.
            let _awake = engine
                .inner
                .options
                .keep_awake
                .then(platform::KeepAwake::start)
                .flatten();
            // Frees the drive even if the task panics.
            let _release = ReleaseDrive {
                engine: engine.clone(),
                drive: drive.index,
                job_id: id.clone(),
            };
            engine
                .process_disc(&*host, &makemkv, &settings, &drive, &id, &cancel)
                .await;
        });
    }

    /// After a drive listing: note how the system's records of the drives
    /// line up with it, so that later changes can be followed without
    /// another. `view` is the system's view the listing stands for, or
    /// `None` when the listing caught a drive part-way.
    async fn learn_drives<H: Host>(&self, host: &H, view: Option<&str>, listed: &[Drive]) {
        let system = match view {
            Some(_) => host.optical_drives().await,
            None => None,
        };
        // The records are read after the listing. A disc that came or went
        // meanwhile (one taken out, or the next given its node) would be
        // paired with what MakeMKV saw before, and put in the wrong drive.
        let view = match view {
            Some(view) if host.optical_view().await.as_deref() == Some(view) => Some(view),
            _ => None,
        };
        let mut shared = self.lock();
        shared.arriving.clear();
        let learnt = view.zip(system).and_then(|(view, system)| {
            let drives = platform::drives_in_view(view);
            let before = shared.known.as_ref().filter(|known| known.drives == drives);
            Some(KnownDrives {
                drives: drives.to_owned(),
                by_id: line_up(&system, listed, before)?,
            })
        });
        shared.known = learnt;
    }

    /// Act on a change in the system's view of the drives from its own
    /// records, where they explain it: a disc gone from a drive, or a disc
    /// loaded in one. MakeMKV is not asked, so no drive is sent anything
    /// beyond what the disc's own scan sends it.
    async fn follow_system<H: Host>(
        &self,
        host: &Arc<H>,
        makemkv: &MakeMkv,
        settings: &Settings,
        view: &str,
        discs: &mut JoinSet<()>,
    ) -> Followed {
        let known: Option<BTreeMap<String, KnownDrive>> = {
            let shared = self.lock();
            shared
                .known
                .as_ref()
                .filter(|known| known.drives == platform::drives_in_view(view))
                .map(|known| known.by_id.clone())
        };
        let Some(known) = known else {
            return Followed::Unclear;
        };
        let Some(system) = host.optical_drives().await else {
            return Followed::Unclear;
        };
        if system.len() != known.len() || system.iter().any(|drive| !known.contains_key(&drive.id))
        {
            return Followed::Unclear;
        }
        {
            // Discs that went before they were ever named are waited for no more.
            let mut shared = self.lock();
            shared.arriving.retain(|id, _| {
                system.iter().any(|drive| {
                    drive.disc.as_ref().is_some_and(|disc| disc.id == *id)
                        || drive.loading.as_ref() == Some(id)
                })
            });
        }

        let mut outcome = Followed::Settled;
        for drive in &system {
            let was = &known[&drive.id];
            let now = drive.disc.as_ref().map(|disc| &disc.id);
            if self.lock().busy.contains_key(&was.index) {
                // A drive reading a disc reports for itself. One whose disc
                // has changed under it is about to be finished with.
                if now != was.disc.as_ref() && outcome == Followed::Settled {
                    outcome = Followed::Finishing;
                }
                continue;
            }
            let Some(disc) = &drive.disc else {
                if let Some(loading) = &drive.loading {
                    // Counted in the view already, and not yet given a node.
                    if !self.await_disc(loading, was) {
                        return Followed::Unclear;
                    }
                    outcome = Followed::Arriving;
                    continue;
                }
                let loading_shown = self
                    .lock()
                    .drives
                    .get(&was.index)
                    .is_some_and(|slot| matches!(slot.activity, Activity::DiscLoading));
                if was.disc.is_some() || loading_shown {
                    // A disc that went before it was named was never noted,
                    // and has nothing finished to forget.
                    if was.disc.is_some() {
                        self.note_disc(&drive.id, was.index, None);
                    }
                    let info = DriveInfo {
                        index: was.index,
                        name: was.name.clone(),
                        state: DriveState::EmptyOpen,
                        disc_label: String::new(),
                    };
                    self.set_drive(None, info, Activity::WaitingForDisc { tray_open: true });
                    // The node was the disc's, and the next disc in either
                    // drive may be given it.
                    self.forget_device(was.index);
                }
                continue;
            };
            // The finished disc, sitting where it was.
            if now == was.disc.as_ref() && self.lock().handled.contains_key(&was.index) {
                continue;
            }
            let label = match host.disc_label(&disc.device).await {
                DiscLabel::Named(label) => label,
                DiscLabel::NotMounted => {
                    // The system has no name for it yet.
                    if !self.await_disc(&disc.id, was) {
                        return Followed::Unclear;
                    }
                    outcome = Followed::Arriving;
                    continue;
                }
                // Named, but perhaps not as MakeMKV has it; waiting would not
                // make it any surer.
                DiscLabel::Doubtful => return Followed::Unclear,
            };
            let found = Drive {
                index: was.index,
                state: DriveState::Inserted,
                state_code: 2,
                flags: 0,
                drive_name: was.name.clone(),
                disc_name: label.clone(),
                device: Some(disc.device.clone()),
            };
            let info = DriveInfo {
                index: was.index,
                name: was.name.clone(),
                state: DriveState::Inserted,
                disc_label: label,
            };
            if self.already_handled(&**host, &found).await {
                // Keep pointing at the job that was just finished, if any:
                // also when the disc is back after the system let it go.
                let (current, job_id) = {
                    let shared = self.lock();
                    (
                        shared
                            .drives
                            .get(&was.index)
                            .map(|slot| slot.activity.clone()),
                        shared.handled.get(&was.index).and_then(|h| h.job.clone()),
                    )
                };
                let activity = match current {
                    Some(current @ Activity::DiscFinished { .. }) => current,
                    _ => Activity::DiscFinished { job_id },
                };
                self.set_drive(found.device.clone(), info, activity);
            } else if self.lock().status.paused {
                // Paused while the disc was being named. The disc is not
                // noted, so it is looked at again once ripping carries on.
                return Followed::Paused;
            } else {
                self.spawn_disc(host, makemkv, settings, &found, info, discs);
            }
            self.note_disc(&drive.id, was.index, Some(&disc.id));
        }
        outcome
    }

    /// One more look at a disc the system has loaded in `was` and not yet
    /// named, shown as loading meanwhile. False once it has been waited for
    /// long enough: MakeMKV may still read it.
    fn await_disc(&self, disc: &str, was: &KnownDrive) -> bool {
        let looks = {
            let mut shared = self.lock();
            let looks = shared.arriving.entry(disc.to_owned()).or_insert(0);
            *looks += 1;
            *looks
        };
        if looks > LABEL_LOOKS {
            return false;
        }
        let info = DriveInfo {
            index: was.index,
            name: was.name.clone(),
            state: DriveState::Loading,
            disc_label: String::new(),
        };
        self.set_drive(None, info, Activity::DiscLoading);
        true
    }

    /// Forget the device node last seen in drive `index`, now empty: on a
    /// system where a node is the disc's and not the drive's, it may be
    /// given to the next disc in another drive, and asking to open this
    /// drive's tray by it would open that one's.
    fn forget_device(&self, index: u32) {
        if let Some(slot) = self.lock().drives.get_mut(&index) {
            slot.device = None;
        }
    }

    /// Record the disc now understood to be in the drive with registry id
    /// `id` (MakeMKV's drive `index`); with none, the drive is empty and
    /// whatever was finished in it has gone.
    fn note_disc(&self, id: &str, index: u32, disc: Option<&String>) {
        let mut shared = self.lock();
        if disc.is_none()
            && let Some(handled) = shared.handled.remove(&index)
        {
            // On the system's word alone, where a drive listing would have
            // asked the drive. An eject can be taken with the tray left shut
            // (a drive half-asleep), and the disc then shown again. Only a
            // disc that was dealt with, though: one whose rip failed or was
            // stopped is put back to be tried again, as a listing would.
            if dealt_with(&shared.jobs, &handled) {
                let when = Instant::now();
                shared.let_go.insert(index, LetGo { handled, when });
            }
        }
        if let Some(disc) = disc {
            shared.arriving.remove(disc);
        }
        if let Some(known) = shared
            .known
            .as_mut()
            .and_then(|known| known.by_id.get_mut(id))
        {
            known.disc = disc.cloned();
        }
    }

    /// Open the tray of each drive whose finished disc the system held on to
    /// while the screen was locked, now that it is unlocked and if that same
    /// disc is still there.
    async fn open_owed_trays<H: Host>(&self, host: &H) {
        if self.lock().owed_tray.is_empty() || host.screen_locked().await {
            return;
        }
        let owed = std::mem::take(&mut self.lock().owed_tray);
        if !self.settings().auto_eject {
            return;
        }
        for drive in owed {
            // The finished disc as last made out: a drive that dropped out
            // and came back meanwhile (a locked Mac often sleeps) gives the
            // same disc a new node, which `handled` follows.
            let finished = {
                let mut guard = self.lock();
                let shared = &mut *guard;
                let mark = shared.handled.get(&drive).and_then(|h| h.mark.clone());
                match shared.drives.get(&drive) {
                    // Not listed yet, as when a rip left from before the app
                    // opened ended while the screen was locked. A drive the
                    // first listing did not find is not waited for: nor is
                    // the screen read for it at every pass.
                    None if mark.is_some() && !shared.listed_once => {
                        shared.owed_tray.insert(drive);
                        None
                    }
                    Some(slot) if !shared.busy.contains_key(&drive) => {
                        slot.device.clone().zip(mark)
                    }
                    _ => None,
                }
            };
            let Some((device, mark)) = finished else {
                continue;
            };
            if host.disc_mark(&device).as_deref() != Some(mark.as_str()) {
                continue;
            }
            // Asked once, not over and over as at the end of a rip: this is
            // the drive loop, and a disc put in another drive waits while it
            // asks. A tray that does not open is left to a person, the
            // finished disc showing its button for it.
            let _ = host.eject(Some(&device)).await;
            if host.screen_locked().await {
                // Locked again before the disc could go.
                self.lock().owed_tray.insert(drive);
            }
        }
    }

    /// True when the disc in `drive` is the one this drive was last finished
    /// with. A disc is known by its label; but labels repeat (`DVD_VIDEO`,
    /// or the discs of one set), so when the host's mark shows the disc
    /// went in afresh, its fingerprint settles whether it is another disc.
    /// Where that cannot be told the label decides, as a drive waking from
    /// sleep can show the same disc as newly arrived.
    async fn already_handled<H: Host>(&self, host: &H, drive: &Drive) -> bool {
        let Some(handled) = self.lock().handled.get(&drive.index).cloned() else {
            let let_go = self.lock().let_go.remove(&drive.index);
            return match let_go {
                Some(let_go) => self.never_let_go(host, drive, let_go).await,
                None => false,
            };
        };
        let mark = drive.device.as_deref().and_then(|d| host.disc_mark(d));
        // The same loading of the disc is the same disc, whatever it is
        // called: the system's name for one can differ from MakeMKV's.
        if mark.is_some() && mark == handled.mark {
            return true;
        }
        // For the same reason, where both fingerprints are known they decide
        // before the label: the disc may have been named by the system when
        // it was finished with, and by MakeMKV now.
        let now = match (&handled.hash, &mark) {
            (Some(_), Some(_)) => host.disc_fingerprint(drive.device.as_deref()).await,
            _ => None,
        };
        if now.is_none() && handled.label != drive.disc_name {
            return false;
        }
        if mark.is_none() {
            return true;
        }
        let same = match (&handled.hash, now) {
            (Some(was), Some(now)) => *was == now,
            _ => true,
        };
        if same {
            // The same disc, back after the drive dropped out: not looked
            // into again until it next changes.
            if let Some(handled) = self.lock().handled.get_mut(&drive.index) {
                handled.mark = mark;
            }
        }
        same
    }

    /// True when the disc now in `drive` is the finished disc the system's
    /// records said had gone: the same loading of it, or, soon after, a disc
    /// with its fingerprint. It is then noted as handled again. Otherwise it
    /// is a disc put in, judged afresh as when a listing has seen the drive
    /// empty in between; so with no fingerprint to go by, and so when its
    /// job has since failed, been stopped or been thrown away.
    async fn never_let_go<H: Host>(&self, host: &H, drive: &Drive, let_go: LetGo) -> bool {
        let LetGo { mut handled, when } = let_go;
        let mark = drive.device.as_deref().and_then(|d| host.disc_mark(d));
        let in_mind = when.elapsed() < self.inner.options.let_go_grace
            && handled.hash.is_some()
            && dealt_with(&self.lock().jobs, &handled);
        let same = (mark.is_some() && mark == handled.mark)
            || (in_mind && host.disc_fingerprint(drive.device.as_deref()).await == handled.hash);
        if same {
            handled.mark = mark;
            self.lock().handled.insert(drive.index, handled);
        }
        same
    }

    /// Make the job for the disc in `drive` and mark the drive as busy with
    /// it, before its task starts, so the next look at the drives leaves it be.
    fn start_disc(
        &self,
        settings: &Settings,
        drive: &Drive,
        info: DriveInfo,
    ) -> (String, CancellationToken) {
        let now = unix_now();
        let cancel = self.inner.shutdown.child_token();
        let job = {
            let mut shared = self.lock();
            let id = new_job_id(&shared.jobs, &drive.disc_name, now);
            let staging = settings.staging_dir.join(&id);
            let mut job = Job::new(id.clone(), drive.disc_name.clone(), staging, now);
            job.drive = Some(drive.index);
            job.device.clone_from(&drive.device);
            let (since, discs) = shared.connected.entry(drive.index).or_insert((now, 0));
            *discs += 1;
            job.drive_since = Some(*since);
            job.drive_disc = Some(*discs);
            shared.jobs.insert(0, job.clone());
            shared.busy.insert(drive.index, (id, cancel.clone()));
            job
        };
        let id = job.id.clone();
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        self.set_drive(
            drive.device.clone(),
            info,
            Activity::Working { job_id: id.clone() },
        );
        (id, cancel)
    }

    /// Take one disc through the whole pipeline. Returns once the disc has
    /// been ripped (or not) and, when wanted, ejected.
    async fn process_disc<H: Host>(
        &self,
        host: &H,
        makemkv: &MakeMkv,
        settings: &Settings,
        drive: &Drive,
        id: &str,
        cancel: &CancellationToken,
    ) {
        let id = id.to_owned();
        // The disc as it went in. Whatever holds its node when it is done
        // with may be another disc if its mark differs: this one taken out
        // by hand and the next put in, perhaps in the other drive. Or it may
        // be this one, its node made afresh as the drive dropped out.
        let started = drive.device.as_deref().and_then(|d| host.disc_mark(d));
        let started_hash = match started {
            Some(_) => host.disc_fingerprint(drive.device.as_deref()).await,
            None => None,
        };
        let result = self
            .rip_disc(host, makemkv, settings, drive, &id, cancel)
            .await;
        self.lock().keep_copied.remove(&id);
        self.note_key_expiry();

        let closing = self.inner.shutdown.is_cancelled();
        if closing && result.is_err() {
            // The app is closing mid-rip. Leave the tray alone; the disc is
            // ripped afresh next time. A rip that had just finished is kept
            // and dealt with below like any other.
            self.end_without_files(&id, JobState::Interrupted, None, None);
            self.lock().busy.remove(&drive.index);
            return;
        }

        if let Err(Stop::Refused(blocker)) = result {
            // The disc stays where it is, to be ripped once MakeMKV is
            // willing: it is not ejected and not counted as dealt with.
            let blocker = self.refusal_shown(blocker);
            self.end_without_files(
                &id,
                JobState::Failed,
                Some(refusal_text(blocker).to_owned()),
                None,
            );
            {
                let mut shared = self.lock();
                shared.busy.remove(&drive.index);
                shared.finished_discs += 1;
                shared.refusal = Some(blocker);
            }
            let cure = if blocker == Blocker::MakemkvTooOld {
                "Update MakeMKV in Setup"
            } else {
                "Add a MakeMKV key in Setup"
            };
            self.notify(Notice {
                kind: NoticeKind::OnHold,
                title: "Ripping is on hold".to_owned(),
                body: format!(
                    "{} {cure}; the disc is still in the drive and will be ripped then.",
                    refusal_text(blocker)
                ),
                job_id: Some(id),
            });
            self.inner.wake.notify_one();
            return;
        }

        // A disc there was no room for is kept in the drive: it is fine, and
        // can be ripped again from there once room is made.
        let keep_disc = matches!(result, Err(Stop::NoRoom(_)));
        let mut notice = None;
        match result {
            Ok(Decision::File) if self.continues_a_held_film(&id) => {
                self.update_job(&id, |job| {
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::NextPart);
                });
                notice = self.job(&id).map(|job| Notice {
                    kind: NoticeKind::NeedsReview,
                    title: format!("Next disc of {}", job.display_name()),
                    body: "It is ripped and ready to join onto the disc that is waiting."
                        .to_owned(),
                    job_id: Some(id.clone()),
                });
            }
            Ok(Decision::File) if self.job(&id).is_some_and(|job| job.doubted) => {
                // A person said the match is wrong: keep the rip to be named.
                // Episodes wait to be numbered, and are left out of placing
                // the series' discs as a set, which would file them unseen.
                let tv = self
                    .job(&id)
                    .is_some_and(|job| job.kind == Some(JobKind::Tv));
                self.update_job(&id, |job| {
                    job.state = JobState::NeedsReview;
                    job.review = Some(if tv {
                        ReviewReason::Tv
                    } else {
                        ReviewReason::NotConfident
                    });
                    // Where the episodes were to go is what was said to be
                    // wrong. Kept, an episode not copied would look filed.
                    if tv {
                        for title in &mut job.titles {
                            title.target = None;
                        }
                    }
                });
                notice = self.job(&id).map(|job| Notice {
                    kind: NoticeKind::NeedsReview,
                    title: format!("Needs review: {}", job.display_name()),
                    body: if tv {
                        "It is ripped and waiting for you to say which episodes these are."
                    } else {
                        "It is ripped and waiting for you to say which film it is."
                    }
                    .to_owned(),
                    job_id: Some(id.clone()),
                });
            }
            Ok(Decision::File) => {
                self.update_job(&id, |job| job.state = JobState::Moving);
                self.inner.filing.notify_one();
            }
            Ok(Decision::Review(reason)) if self.named_during_rip(&id, reason) => {
                notice = self.carry_on_as_named(&id);
            }
            Ok(Decision::Review(_)) if self.made_the_film_said_during_rip(&id) => {
                // Read as TV, and a person said which film it is instead.
                if self.continues_a_held_film(&id) {
                    self.update_job(&id, |job| {
                        job.state = JobState::NeedsReview;
                        job.review = Some(ReviewReason::NextPart);
                    });
                    notice = self.job(&id).map(|job| Notice {
                        kind: NoticeKind::NeedsReview,
                        title: format!("Next disc of {}", job.display_name()),
                        body: "It is ripped and ready to join onto the disc that is waiting."
                            .to_owned(),
                        job_id: Some(id.clone()),
                    });
                } else {
                    notice = self.carry_on_as_named(&id);
                }
            }
            Ok(Decision::Review(reason)) => {
                // A person who gave the season and disc number during the
                // rip has said it is TV, whatever the app made of it.
                let said = self.job(&id).is_some_and(|job| job.on_the_box.is_some());
                let reason = if said { ReviewReason::Tv } else { reason };
                self.update_job(&id, |job| {
                    job.state = JobState::NeedsReview;
                    job.review = Some(reason);
                    if said {
                        job.kind = Some(JobKind::Tv);
                        job.main_title = None;
                    }
                    // Named as a film, which could not be made of what was
                    // copied (see [`film_said_during_rip`]).
                    if let Some(film) = job.choice.clone().filter(|_| said_to_be_a_film(job)) {
                        job.keep_for_next_disc = false;
                        let why = if job.left_behind_secs.is_some() {
                            "the disc's longest title was left out"
                        } else {
                            "its longest title did not come off the disc"
                        };
                        job.note = Some(format!(
                            "Named as {} while it copied, but {why}, so it was not filed as that film.",
                            film.title
                        ));
                    }
                });
                // A TV disc that could not be placed alone may be placed by
                // what the person said, or with the series' other discs
                // waiting in review.
                let placed = reason == ReviewReason::Tv && self.settle_set_of(host, &id).await;
                notice = self.job(&id).filter(|_| !placed).map(|job| Notice {
                    kind: NoticeKind::NeedsReview,
                    title: format!("Needs review: {}", job.display_name()),
                    body: "It is ripped and waiting for you to say what it is.".to_owned(),
                    job_id: Some(id.clone()),
                });
            }
            Ok(Decision::AlreadyInLibrary(path)) => {
                self.update_job(&id, |job| {
                    job.state = JobState::Done;
                    job.target = Some(path);
                    job.finished_at = Some(unix_now());
                    job.note =
                        Some("Already in the library, so this disc was not ripped.".to_owned());
                });
                notice = self.job(&id).map(|job| Notice {
                    kind: NoticeKind::Done,
                    title: format!("Already in the library: {}", job.display_name()),
                    body: "The disc was not ripped again.".to_owned(),
                    job_id: Some(id.clone()),
                });
            }
            Err(Stop::Cancelled) => self.end_without_files(&id, JobState::Cancelled, None, None),
            Err(Stop::Refused(_)) => unreachable!("dealt with above"),
            Err(Stop::Failed(message, said)) => {
                self.end_without_files(&id, JobState::Failed, Some(message.clone()), said);
                notice = self.job(&id).map(|job| Notice {
                    kind: NoticeKind::Failed,
                    title: format!("Could not rip {}", job.display_name()),
                    body: message,
                    job_id: Some(id.clone()),
                });
            }
            Err(Stop::NoRoom(message)) => {
                let message = self.with_set_aside_room(message);
                self.end_without_files(&id, JobState::Failed, Some(message.clone()), None);
                notice = self.job(&id).map(|job| Notice {
                    kind: NoticeKind::Failed,
                    title: format!("Could not rip {}", job.display_name()),
                    body: message,
                    job_id: Some(id.clone()),
                });
            }
        }

        // Whether what is in the drive now is the disc that was ripped. A
        // new mark alone does not say it is not: the node of a disc is made
        // afresh when its drive drops out and comes back.
        let now = drive.device.as_deref().and_then(|d| host.disc_mark(d));
        let job_hash = self
            .job(&id)
            .and_then(|job| job.disc_hash)
            .or_else(|| started_hash.clone());
        let ours = match (&started, &now, drive.device.as_deref()) {
            (Some(started), Some(now), Some(device)) if started != now => {
                self.same_disc_still(
                    host,
                    drive.index,
                    device,
                    job_hash.as_deref(),
                    &drive.disc_name,
                )
                .await
            }
            _ => true,
        };
        // The ripped disc's mark: as it is now while it is there, otherwise
        // as it went in, so that another disc in its place is never asked
        // to go.
        let ripped = if ours {
            now.or_else(|| started.clone())
        } else {
            started.clone()
        };
        let tray_wanted = settings.auto_eject && !closing && !keep_disc;
        let ejected = tray_wanted
            && self
                .eject(host, drive.device.as_deref(), ripped.clone())
                .await;
        let info = DriveInfo {
            index: drive.index,
            name: drive.drive_name.clone(),
            state: if ejected {
                DriveState::EmptyOpen
            } else {
                drive.state
            },
            disc_label: if ejected {
                String::new()
            } else {
                drive.disc_name.clone()
            },
        };
        let activity = if ejected {
            Activity::WaitingForDisc { tray_open: true }
        } else {
            Activity::DiscFinished {
                job_id: Some(id.clone()),
            }
        };
        // Taken now and not before the rip: it is the disc as it sits from
        // here on that later looks are compared with. Only if it is still
        // the disc that was ripped, though: another in its place is judged
        // on its own, by its label and fingerprint.
        let mark = drive
            .device
            .as_deref()
            .and_then(|d| host.disc_mark(d))
            .filter(|now| ripped.is_none() || ripped.as_ref() == Some(now));
        let hash = match job_hash {
            Some(hash) => Some(hash),
            None if mark.is_some() => host.disc_fingerprint(drive.device.as_deref()).await,
            None => None,
        };
        // The system does not let a disc go while the screen is locked. The
        // tray is then opened when it is unlocked, if the disc is still there.
        let owed = drive.device.is_some()
            && mark.is_some()
            && tray_wanted
            && !ejected
            && host.screen_locked().await;
        {
            let mut shared = self.lock();
            shared.busy.remove(&drive.index);
            shared.finished_discs += 1;
            if owed {
                shared.owed_tray.insert(drive.index);
            } else {
                shared.owed_tray.remove(&drive.index);
            }
            // Remembered even when the tray was opened: an eject can report
            // success without the tray moving (a drive half-asleep), and the
            // disc would then be ripped again. Seeing the drive empty clears it.
            shared.let_go.remove(&drive.index);
            shared.handled.insert(
                drive.index,
                Handled {
                    label: drive.disc_name.clone(),
                    mark,
                    hash,
                    job: Some(id.clone()),
                },
            );
        }
        self.set_drive(drive.device.clone(), info, activity);
        if let Some(notice) = notice {
            self.notify(notice);
        }
        // Look at the drives again now rather than at the next poll.
        self.inner.wake.notify_one();
    }

    /// Scan, identify, rip and verify, using the same per-disc pipeline as
    /// the command-line tool. Leaves the job in `Ripping` with its files
    /// recorded; the caller sets the final state.
    async fn rip_disc<H: Host>(
        &self,
        host: &H,
        makemkv: &MakeMkv,
        settings: &Settings,
        drive: &Drive,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Decision, Stop> {
        // Before anything is written to staging, the whole-disc copy
        // included: with its disk unplugged, a copy there would land on the
        // system disk (in a folder left where the disk was), or fail.
        if let Some(volume) = host.missing_volume(&settings.staging_dir).await {
            return Err(Stop::from_pipeline(
                PipelineError::StagingOffline(volume),
                settings,
            ));
        }
        if settings.unlock_once
            && !self.ripped_before(host, drive).await
            && self.worth_backing_up(drive, settings).await
        {
            let out = settings.staging_dir.join(id).join(BACKUP_FOLDER);
            // Not needed once the titles are ripped from it, however that ends.
            let _tidy = RemoveOnDrop(out.clone());
            match self.back_up(makemkv, drive, id, &out, cancel).await {
                Ok(folder) => {
                    let reader = FromBackup {
                        makemkv,
                        folder,
                        label: Some(drive.disc_name.trim().to_owned()).filter(|l| !l.is_empty()),
                    };
                    return self
                        .rip_from(host, &reader, settings, drive, id, cancel)
                        .await;
                }
                // The copy went wrong but the disc may rip directly.
                Err(
                    error @ (makemkv::Error::RipFailed { .. }
                    | makemkv::Error::Io(_)
                    | makemkv::Error::Folder(_)),
                ) => {
                    eprintln!(
                        "rox: copying the whole disc failed, so it is ripped directly. {}",
                        error.in_full()
                    );
                }
                Err(error) => return Err(error.into()),
            }
        }
        self.rip_from(host, makemkv, settings, drive, id, cancel)
            .await
    }

    /// True when this very disc (by its fingerprint) has been ripped and
    /// filed before, and what was filed is still there. It will most likely
    /// be found already in the library once it is read, so copying it whole
    /// first would be wasted; if it is ripped after all, it is ripped
    /// directly.
    async fn ripped_before<H: Host>(&self, host: &H, drive: &Drive) -> bool {
        let Some(hash) = host.disc_fingerprint(drive.device.as_deref()).await else {
            return false;
        };
        let filed: Vec<PathBuf> = self
            .lock()
            .jobs
            .iter()
            .filter(|job| job.state == JobState::Done && job.disc_hash.as_deref() == Some(&hash))
            .flat_map(|job| {
                job.titles
                    .iter()
                    .filter_map(|title| title.target.clone())
                    .chain(job.target.clone())
            })
            .collect();
        tokio::task::spawn_blocking(move || filed.iter().any(|path| path.exists()))
            .await
            .unwrap_or(false)
    }

    /// True when copying the disc whole first is possible and sensible: a
    /// DVD (a Blu-ray is many times larger), with room for it in staging.
    /// When the disc's files cannot be looked at, it is tried anyway. Never
    /// when staging's disk is not connected: that is not room.
    async fn worth_backing_up(&self, drive: &Drive, settings: &Settings) -> bool {
        let Some(dvd) = self.dvd_size(drive).await else {
            return true;
        };
        let Some(bytes) = dvd else {
            return false;
        };
        let staging = settings.staging_dir.clone();
        let (offline, free) = tokio::task::spawn_blocking(move || {
            // The staging folder may not exist yet; its disk is what counts.
            let offline = crate::fsutil::missing_volume(&staging).is_some();
            (offline, crate::fsutil::free_for(&staging))
        })
        .await
        .unwrap_or((true, None));
        room_to_back_up(offline, free, bytes)
    }

    /// How many bytes the video files of the DVD in `drive` hold, from the
    /// mounted disc: `None` when that cannot be looked at, and an inner
    /// `None` when the disc is not a DVD.
    async fn dvd_size(&self, drive: &Drive) -> Option<Option<u64>> {
        if !self.inner.options.read_disc_files {
            return None;
        }
        let root = platform::disc_mount_point(drive.device.as_deref()?).await?;
        tokio::task::spawn_blocking(move || {
            let video_ts = root.join("VIDEO_TS");
            video_ts.is_dir().then(|| folder_bytes(&video_ts))
        })
        .await
        .ok()
    }

    /// Copy the disc in `drive` whole into `out`, showing how far it has got.
    async fn back_up(
        &self,
        makemkv: &MakeMkv,
        drive: &Drive,
        id: &str,
        out: &Path,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, makemkv::Error> {
        let total = self.dvd_size(drive).await.flatten();
        let meter = Mutex::new(Meter::new(self, id, Stage::Rip, 1));
        let lock = || meter.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let mut meter = lock();
            meter.plan(&[total]);
            meter.start_run(0);
        }
        let backup = makemkv.backup(drive.index, out, cancel, |event| {
            let (ProgressEvent::CurrentTask(name) | ProgressEvent::TotalTask { name, .. }) = event
            else {
                return;
            };
            lock().before_copying(name);
        });
        tokio::pin!(backup);
        // MakeMKV's own progress during a backup is not understood well
        // enough to trust; how much has landed in the folder is plain.
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                result = &mut backup => return result,
                _ = tick.tick() => {
                    let dir = out.to_owned();
                    let done = tokio::task::spawn_blocking(move || folder_bytes(&dir))
                        .await
                        .unwrap_or(0);
                    lock().backed_up(done);
                }
            }
        }
    }

    async fn rip_from<H: Host, R: DiscReader>(
        &self,
        host: &H,
        reader: &R,
        settings: &Settings,
        drive: &Drive,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Decision, Stop> {
        let meta = match self.tmdb(host, settings) {
            Ok(meta) => Lookup::Ready(meta),
            Err(error) => Lookup::Unavailable(error),
        };
        let tray = HostTray(host);
        let discdb = host.discdb(settings);
        let held = self.held_films().await;
        let whole = filed_whole(&self.lock().jobs);
        let pipeline = Pipeline {
            reader,
            meta: &meta,
            tray: &tray,
            probe: &FileProbe,
            discdb: &discdb,
            settings,
            held: &held,
            filed_whole: Some(&whole),
        };

        // Scan and identify. The lookup is on the network, so stay cancellable.
        let mut watch = Watch::new(self, id);
        let mut on_event = |event: PipelineEvent| watch.event(event);
        let prepared = tokio::select! {
            () = cancel.cancelled() => return Err(Stop::Cancelled),
            prepared = pipeline.prepare(drive, cancel, &mut on_event) => prepared,
        }
        .map_err(|error| Stop::from_pipeline(error, settings))?;
        // A film already filed when something asked for with it is not
        // (another cut, the bonus features) is first a film already filed:
        // should it be wanted again, as below, the disc is ripped for it
        // just as it would be with nothing more asked for, and the rest
        // waits for another time.
        let prepared = match prepared.film_alone(settings) {
            Some(alone) if self.film_wanted_again(&alone, drive, false).await.is_some() => alone,
            _ => prepared,
        };
        let scan = &prepared.scan;
        let label_is_generic = best_label(scan.labels()).generic;
        let (kind, main) = match &prepared.classification.kind {
            DiscKind::Movie { main, .. } => (JobKind::Movie, Some(*main)),
            DiscKind::Tv { .. } => (JobKind::Tv, None),
            DiscKind::Unknown => (JobKind::Unknown, None),
        };
        let targets: Vec<Option<PathBuf>> = match &prepared.plan {
            FilingPlan::File { targets, .. } => targets.iter().cloned().map(Some).collect(),
            _ => vec![None; prepared.titles.len()],
        };
        let library_root = match &prepared.plan {
            FilingPlan::File {
                library: Library::Movies,
                ..
            } => Some(settings.movies_dir.clone()),
            FilingPlan::File {
                library: Library::Shows,
                ..
            } => Some(settings.shows_dir.clone()),
            _ => None,
        };
        // The film is only recorded as chosen when it will be filed unseen.
        let choice = match &prepared.plan {
            FilingPlan::File {
                library: Library::Movies,
                ..
            }
            | FilingPlan::AlreadyInLibrary { .. } => prepared
                .identification
                .as_ref()
                .filter(|found| found.confident)
                .and_then(|found| found.best())
                .map(|best| MovieChoice::from(&best.movie)),
            FilingPlan::File { .. } | FilingPlan::Review { .. } => None,
        };
        // For episodes there is no film to show, so say what they were matched to.
        let note = prepared
            .tv
            .as_ref()
            .filter(|found| found.confident())
            .and_then(|found| Some((found.series()?, found.season?)))
            .map(|(series, season)| season_note(series, season));
        // A title that is the others played in a row, or one of them over
        // again, is nothing the rip has missed.
        let repeats = |id: u32| {
            prepared
                .classification
                .dropped
                .iter()
                .any(|(dropped, why)| {
                    *dropped == id && matches!(why, DropReason::PlayAll | DropReason::Duplicate)
                })
        };
        // Nor is one that is offered: it is there for the asking.
        let offered = |id: u32| prepared.also_on_disc.iter().any(|item| item.title_id == id);
        let longest = |chosen: bool| {
            scan.titles
                .iter()
                .filter(|t| prepared.titles.contains(&t.id) == chosen && !repeats(t.id))
                .filter(|t| chosen || !offered(t.id))
                .filter_map(|t| t.duration_secs)
                .max()
                .unwrap_or(0)
        };
        let left_behind = left_behind_secs(longest(true), longest(false));
        self.update_job(id, |job| {
            job.disc_name.clone_from(&scan.name);
            job.kind = Some(kind);
            job.main_title = main;
            job.left_behind_secs = left_behind;
            job.titles = prepared
                .titles
                .iter()
                .zip(targets)
                .filter_map(|(title_id, target)| {
                    let title = scan.titles.iter().find(|t| t.id == *title_id)?;
                    Some(RippedTitle {
                        replaces: None,
                        title_id: title.id,
                        duration_secs: title.duration_secs,
                        size_bytes: title.size_bytes,
                        file: None,
                        target,
                    })
                })
                .collect();
            job.candidates = prepared
                .identification
                .as_ref()
                .map(|found| found.candidates.clone())
                .unwrap_or_default();
            job.choice = choice;
            job.note = note;
            job.discdb.clone_from(&prepared.discdb);
            job.disc_hash.clone_from(&prepared.content_hash);
            job.library_root = library_root;
            job.tv.clone_from(&prepared.tv);
            job.also_on_disc.clone_from(&prepared.also_on_disc);
        });

        if let FilingPlan::AlreadyInLibrary { path } = &prepared.plan {
            let Some(in_the_way) = self.film_wanted_again(&prepared, drive, true).await else {
                return Ok(Decision::AlreadyInLibrary(path.clone()));
            };
            self.update_job(id, |job| job.in_the_way = Some(in_the_way));
        } else {
            // Asked for again, and nothing was filed to ask it of.
            let mut shared = self.lock();
            shared.insisted.remove(&drive.index);
            shared.wanted_anyway.remove(&drive.disc_name);
        }

        // Rip and verify: one `makemkvcon` run per title, or one for the lot.
        // From here until nothing more will be copied from the disc, what
        // else it holds can be asked for.
        let _offer = Offer::open(self, id, !prepared.also_on_disc.is_empty());
        self.update_job(id, |job| {
            job.state = JobState::Ripping;
            job.rip_started_at = Some(unix_now());
        });
        let staging = settings.staging_dir.join(id);
        let mut watch = Watch::new(self, id);
        let Ripped {
            files,
            failed,
            mut read_errors,
            mut hard_to_read,
            stopped,
        } = pipeline
            .rip(drive, &prepared, &staging, cancel, &mut |event| {
                watch.event(event);
            })
            .await
            .map_err(|error| Stop::from_pipeline(error, settings))?;
        // Stopped part-way. Only a TV disc a person asked to keep what was
        // copied of carries on, with what was copied: anything else stopped
        // is deleted, as when stopped before a title was copied.
        if !stopped.is_empty() && !(kind == JobKind::Tv && self.lock().keep_copied.contains(id)) {
            return Err(Stop::Cancelled);
        }
        // A film to be filed unseen is its main title: bonus features
        // without the film are not worth keeping. It is looked for by its
        // title, as a disc whose film is already filed is ripped for its
        // other cuts or bonus features alone, and then the film is not
        // among the titles at all.
        let film_missing = kind == JobKind::Movie
            && matches!(prepared.plan, FilingPlan::File { .. })
            && prepared
                .titles
                .iter()
                .zip(&files)
                .any(|(title, file)| Some(*title) == main && file.is_none());
        if film_missing {
            let (detail, said) = failed
                .iter()
                .find(|f| Some(f.title) == main)
                .map_or_else(Default::default, |f| (f.detail.clone(), f.said.clone()));
            return Err(Stop::Failed(
                format!("The film itself could not be ripped. {detail}")
                    .trim_end()
                    .to_owned(),
                said,
            ));
        }
        // Recorded at once and not when the disc is done with: what is
        // copied after this must not cost the film, also when the app closes
        // part-way (see `keep_or_redo`).
        for (title_id, file) in prepared.titles.iter().zip(files) {
            let Some(file) = file else {
                continue;
            };
            let size = fs::metadata(&file).map(|m| m.len()).ok();
            self.update_job(id, |job| {
                if let Some(ripped) = job.titles.iter_mut().find(|t| t.title_id == *title_id) {
                    ripped.size_bytes = size.or(ripped.size_bytes);
                    ripped.file = Some(file);
                }
            });
        }
        // A disc whose film was filed before is ripped for the rest alone.
        // The film is still what the job shows, where it is filed, as for
        // one filed by an earlier try.
        if let (Some(film), Some(path)) = (main, &prepared.film_filed)
            && !prepared.titles.contains(&film)
        {
            let duration_secs = scan
                .titles
                .iter()
                .find(|t| t.id == film)
                .and_then(|t| t.duration_secs);
            self.update_job(id, |job| {
                job.titles.push(RippedTitle {
                    replaces: None,
                    title_id: film,
                    duration_secs,
                    size_bytes: None,
                    file: None,
                    target: Some(path.clone()),
                });
            });
        }
        // Each title by the name it would have been filed under.
        let names = |titles: &mut dyn Iterator<Item = u32>| -> Vec<String> {
            let job = self.job(id);
            titles
                .map(|wanted| {
                    job.as_ref()
                        .and_then(|job| {
                            let title = job.titles.iter().find(|t| t.title_id == wanted)?;
                            let name = title.target.as_ref()?.file_stem()?;
                            Some(name.to_string_lossy().into_owned())
                        })
                        .unwrap_or_else(|| format!("title {wanted}"))
                })
                .collect()
        };
        if !stopped.is_empty() {
            let copied = prepared.titles.len() - stopped.len() - failed.len();
            let missing = format!(
                "You stopped the copy after {copied} of {} episodes. Not copied: {}.",
                prepared.titles.len(),
                names(&mut stopped.iter().copied()).join(", ")
            );
            self.update_job(id, |job| job.missing = Some(missing));
        }
        if !failed.is_empty() {
            // Say which.
            let names = names(&mut failed.iter().map(|f| f.title));
            let missing = format!(
                "{} of {} titles could not be read from the disc and {} missing: {}.",
                failed.len(),
                prepared.titles.len(),
                if failed.len() == 1 { "is" } else { "are" },
                names.join(", ")
            );
            self.update_job(id, |job| {
                job.missing = Some(match job.missing.take() {
                    Some(stopped) => format!("{stopped} {missing}"),
                    None => missing.clone(),
                });
            });
            if let Some(job) = self.job(id) {
                self.notify(Notice {
                    kind: NoticeKind::Failed,
                    title: format!("Part of {} could not be ripped", job.display_name()),
                    body: format!(
                        "{missing} The rest was kept. The disc may be scratched or dirty: clean it and rip it again for the missing part. {}",
                        failed[0].in_full()
                    ),
                    job_id: Some(id.to_owned()),
                });
            }
        }

        // The film is safe. Now what a person ticked of the disc's other
        // cuts and bonus features, a batch at a time for as long as more is
        // ticked. Nothing that goes wrong from here costs the film: the
        // titles that did not come off are marked, and the rest is filed.
        let mut tried = prepared.titles.len();
        // By name, with what went wrong for the first of them.
        let mut not_copied: Vec<String> = Vec::new();
        let mut why_not = String::new();
        let mut carry_on = true;
        loop {
            let (batch, dropped) = self.take_wanted(id, cancel, carry_on);
            not_copied.extend(dropped);
            if batch.is_empty() {
                break;
            }
            let later = prepared.for_later_pass(&batch, settings);
            tried += batch.len();
            // A meter of its own, so that progress is of this pass alone.
            let mut watch = Watch::new(self, id);
            let ripped = pipeline
                .rip(drive, &later, &staging, cancel, &mut |event| {
                    watch.event(event);
                })
                .await;
            let mut details: Vec<(u32, String)> = Vec::new();
            let files: Vec<Option<PathBuf>> = match ripped {
                Ok(ripped) => {
                    read_errors += ripped.read_errors;
                    hard_to_read.extend(ripped.hard_to_read);
                    details.extend(ripped.failed.iter().map(|f| (f.title, f.in_full())));
                    ripped.files
                }
                Err(error) => {
                    // Stopped, or the disc or MakeMKV gave out: no more is
                    // asked of the disc. Not for a title that would not copy
                    // or came out short, which says nothing of the others: a
                    // pass of that one title alone fails so, and what was
                    // ticked meanwhile is still copied. A title this pass
                    // had finished before that is whole, and is kept.
                    carry_on = error.concerns_one_title();
                    let _ = fs::remove_dir_all(staging.join(pipeline::ALL_TITLES_DIR));
                    let detail = match Stop::from_pipeline(error, settings) {
                        Stop::Failed(detail, said) => {
                            makemkv::with_detail(&detail, said.as_deref())
                        }
                        Stop::NoRoom(detail) => detail,
                        Stop::Refused(blocker) => refusal_text(blocker).to_owned(),
                        Stop::Cancelled => String::new(),
                    };
                    details.extend(later.titles.iter().map(|title| (*title, detail.clone())));
                    later
                        .titles
                        .iter()
                        .map(|title| {
                            let length = scan
                                .titles
                                .iter()
                                .find(|t| t.id == *title)
                                .and_then(|t| t.duration_secs);
                            complete_title(&staging, *title, length)
                        })
                        .collect()
                }
            };
            let copied = |title: u32| {
                later
                    .titles
                    .iter()
                    .zip(&files)
                    .find_map(|(id, file)| file.clone().filter(|_| *id == title))
            };
            // A person who stopped the copy has not been let down by it.
            let stopped = cancel.is_cancelled();
            let mut left: Vec<u32> = Vec::new();
            self.update_job(id, |job| {
                for title_id in &batch {
                    let Some(item) = job
                        .also_on_disc
                        .iter_mut()
                        .find(|item| item.title_id == *title_id)
                    else {
                        continue;
                    };
                    let Some(file) = copied(*title_id) else {
                        item.state = if stopped {
                            DiscItemState::Offered
                        } else {
                            DiscItemState::Failed
                        };
                        left.push(*title_id);
                        if !stopped {
                            not_copied.push(item.name.clone());
                        }
                        continue;
                    };
                    item.state = DiscItemState::Copied;
                    job.titles.push(RippedTitle {
                        replaces: None,
                        title_id: *title_id,
                        duration_secs: item.duration_secs,
                        size_bytes: fs::metadata(&file)
                            .map(|m| m.len())
                            .ok()
                            .or(item.size_bytes),
                        file: Some(file),
                        target: Some(item.target.clone()),
                    });
                }
            });
            // Nothing half-written is left to be filed or mistaken for a rip.
            for title_id in &left {
                remove_title_folder(&staging, *title_id);
                if why_not.is_empty()
                    && !stopped
                    && let Some((_, detail)) = details.iter().find(|(id, _)| id == title_id)
                {
                    why_not.clone_from(detail);
                }
            }
        }

        self.update_job(id, |job| job.ripped_at = Some(unix_now()));
        let scan_log = staging.join(SCAN_LOG_FILE);
        if scan_log.is_file() {
            self.update_job(id, |job| job.scan_log = Some(scan_log));
        }
        if !not_copied.is_empty() {
            let missing = format!(
                "Ticked but not copied after the film: {}.",
                not_copied.join(", ")
            );
            self.update_job(id, |job| {
                job.missing = Some(match job.missing.take() {
                    Some(earlier) => format!("{earlier} {missing}"),
                    None => missing.clone(),
                });
            });
            if let Some(job) = self.job(id) {
                self.notify(Notice {
                    kind: NoticeKind::Failed,
                    title: format!("Part of {} could not be ripped", job.display_name()),
                    body: format!(
                        "{missing} The film was kept.{}",
                        if why_not.is_empty() {
                            String::new()
                        } else {
                            format!(" {why_not}")
                        }
                    ),
                    job_id: Some(id.to_owned()),
                });
            }
        }
        if read_errors > 0 {
            // MakeMKV says so for every attempt, also when the next one
            // works, so this is a warning and not a verdict: the rip is
            // kept and filed as usual.
            let warning = format!(
                "The drive had trouble reading the disc {} while copying{}. The file may skip or freeze where that happened: check that it plays through, or clean the disc and rip it again.",
                if read_errors == 1 {
                    "once".to_owned()
                } else {
                    format!("{read_errors} times")
                },
                if tried > 1 && hard_to_read.len() == 1 {
                    format!(" title {}", hard_to_read[0])
                } else {
                    String::new()
                },
            );
            self.update_job(id, |job| job.hard_to_read = Some(warning.clone()));
            if let Some(job) = self.job(id) {
                self.notify(Notice {
                    kind: NoticeKind::Failed,
                    title: format!("Check {}: the disc was hard to read", job.display_name()),
                    body: warning,
                    job_id: Some(id.to_owned()),
                });
            }
        }

        Ok(match &prepared.plan {
            FilingPlan::Review { reason } => {
                Decision::Review(review_reason(reason, label_is_generic))
            }
            FilingPlan::File { .. } | FilingPlan::AlreadyInLibrary { .. } => Decision::File,
        })
    }

    /// Whether a film already filed is ripped again all the same, from a
    /// disc `prepared` plans as [`FilingPlan::AlreadyInLibrary`], and if so
    /// the copy in its way. The same film at a clearly different length is
    /// not this disc again: it is another disc of the film, or another cut.
    /// With a sharper picture it is a better copy of it: the Blu-ray of a
    /// film filed from its DVD. Either is ripped, as is a disc a person
    /// asked for again; filing then finds the file in its way and asks what
    /// to do, unless they have said by then. `take` uses up the asking
    /// again; without it, it is only looked at.
    async fn film_wanted_again(
        &self,
        prepared: &Prepared,
        drive: &Drive,
        take: bool,
    ) -> Option<InTheWay> {
        let FilingPlan::AlreadyInLibrary { path } = &prepared.plan else {
            return None;
        };
        let insisted = {
            let mut shared = self.lock();
            if take {
                let again = shared.insisted.remove(&drive.index);
                shared.wanted_anyway.remove(&drive.disc_name) || again
            } else {
                shared.insisted.contains(&drive.index)
                    || shared.wanted_anyway.contains(&drive.disc_name)
            }
        };
        let DiscKind::Movie { main, .. } = prepared.classification.kind else {
            return None;
        };
        let title = prepared.scan.titles.iter().find(|t| t.id == main);
        let rip = CopyFacts {
            height: title.and_then(picture_height),
            size_bytes: title.and_then(|title| title.size_bytes),
            duration_secs: title.and_then(|title| title.duration_secs),
        };
        let filed_path = path.clone();
        let filed = tokio::task::spawn_blocking(move || CopyFacts::of_file(&filed_path))
            .await
            .ok()?;
        let wanted = insisted
            || rip.sharper_than(&filed)
            || join::differs_in_length(filed.duration_secs, rip.duration_secs);
        wanted.then(|| InTheWay {
            path: path.clone(),
            filed,
            rip,
        })
    }

    /// Mark a job as over with nothing to show for it, removing partial files.
    /// `said` is what MakeMKV said about the `error`, as written.
    fn end_without_files(
        &self,
        id: &str,
        state: JobState,
        error: Option<String>,
        said: Option<String>,
    ) {
        self.update_job(id, |job| {
            remove_job_files(job);
            for title in &mut job.titles {
                title.file = None;
            }
            // Whatever was ticked of the disc's other titles went with it.
            withdraw_offer(job);
            job.state = state;
            job.error = error;
            job.error_detail = said;
            job.finished_at = Some(unix_now());
        });
    }

    /// Whether the disc now in `device`, whose mark is not the one the
    /// finished disc had, is that disc all the same, its node made afresh.
    /// Its fingerprint says where both are known (`hash` is the finished
    /// disc's); otherwise the name the system gives it, which must be
    /// `label`. Failing both it is taken to be another disc, and left be.
    async fn same_disc_still<H: Host>(
        &self,
        host: &H,
        drive: u32,
        device: &str,
        hash: Option<&str>,
        label: &str,
    ) -> bool {
        // The node may have gone to a disc another drive is reading: that
        // disc is never this one, whatever it is called.
        let elsewhere = {
            let shared = self.lock();
            shared
                .busy
                .keys()
                .filter(|busy| **busy != drive)
                .any(|busy| {
                    shared
                        .drives
                        .get(busy)
                        .and_then(|slot| slot.device.as_deref())
                        .is_some_and(|theirs| platform::same_disc_node(theirs, device))
                })
        };
        if elsewhere {
            return false;
        }
        let now = match hash {
            Some(_) => host.disc_fingerprint(Some(device)).await,
            None => None,
        };
        match (hash, now) {
            (Some(was), Some(now)) => was == now,
            _ => host.disc_label(device).await == DiscLabel::Named(label.to_owned()),
        }
    }

    /// Open the tray, asking again if the drive is still busy or the disc is
    /// still there afterwards: a drive that has only just stopped reading can
    /// accept the request and not move. True once the disc is out.
    ///
    /// `ripped` is the host's mark for the disc to be let out, where the
    /// caller knows it; otherwise whatever is in `device` now is taken to be
    /// that disc. Another disc in its place is never asked to go.
    async fn eject<H: Host>(&self, host: &H, device: Option<&str>, ripped: Option<String>) -> bool {
        let before = ripped.or_else(|| device.and_then(|device| host.disc_mark(device)));
        let mut unmoved = 0;
        for attempt in 1..=EJECT_ATTEMPTS {
            // The disc may be out already, taken by hand or let go late.
            // Asking again then would open the tray on whichever disc was
            // put in next.
            let gone = match (device, &before) {
                (Some(device), Some(before)) => host.disc_mark(device).as_ref() != Some(before),
                (Some(device), None) => host.disc_present(device) == Some(false),
                (None, _) => false,
            };
            if gone {
                return true;
            }
            if host.eject(device).await.is_ok() {
                if self.disc_went(host, device, &before).await {
                    return true;
                }
                // Accepted, and the disc is still there: a few more goes,
                // then it is left for a person to open.
                unmoved += 1;
                if unmoved == EJECT_UNMOVED {
                    return false;
                }
            }
            // With the screen locked the system holds on to the disc however
            // often it is asked, and each asking spins the disc up again.
            if host.screen_locked().await {
                return false;
            }
            if attempt < EJECT_ATTEMPTS {
                tokio::time::sleep(self.inner.options.eject_retry).await;
            }
        }
        false
    }

    /// After an eject that was accepted: whether the disc marked `before`
    /// leaves the drive within a few seconds. Taken as gone where there is
    /// no telling.
    async fn disc_went<H: Host>(
        &self,
        host: &H,
        device: Option<&str>,
        before: &Option<String>,
    ) -> bool {
        let (Some(device), Some(before)) = (device, before) else {
            return true;
        };
        for _ in 0..EJECT_CHECKS {
            if host.disc_mark(device).as_ref() != Some(before) {
                return true;
            }
            tokio::time::sleep(self.inner.options.eject_retry / 2).await;
        }
        false
    }

    // ---- rips left behind ------------------------------------------------

    /// Deal with rips the app was in the middle of when it last closed, before
    /// anything touches the drive. MakeMKV may have carried on without it:
    /// wait for a copy that is still writing, then keep the files if they are
    /// complete (the same check as after every rip) and send them on as if
    /// the rip had ended normally. Anything short is deleted and the disc is
    /// ripped again.
    async fn pick_up_rips<H: Host>(&self, host: &H) {
        let left: Vec<String> = self
            .lock()
            .jobs
            .iter()
            .filter(|job| job.state == JobState::Ripping)
            .map(|job| job.id.clone())
            .collect();
        for id in left {
            let Some(job) = self.job(&id) else {
                continue;
            };
            if host.rip_running_into(&job.staging_dir).await {
                self.set_status(|status| {
                    status.activity = Activity::Working { job_id: id.clone() };
                });
                if !self.wait_for_leftover_rip(host, &job).await {
                    // Closing again: the job is judged next time.
                    return;
                }
            }
            self.keep_or_redo(host, &id).await;
        }
    }

    /// Wait for a leftover `makemkvcon` to finish, showing how far it has got
    /// from the size of what it has written. False if the app closes first.
    async fn wait_for_leftover_rip<H: Host>(&self, host: &H, job: &Job) -> bool {
        // Its titles, and whatever was being copied after the film.
        let after_film = job
            .also_on_disc
            .iter()
            .filter(|item| item.state == DiscItemState::Copying);
        let expected: u64 = job
            .titles
            .iter()
            .filter_map(|t| t.size_bytes)
            .chain(after_film.clone().filter_map(|item| item.size_bytes))
            .sum();
        let title_count = (job.titles.len() + after_film.count()).max(1) as u32;
        let started = Instant::now();
        let at_start = staged_bytes(&job.staging_dir);
        while host.rip_running_into(&job.staging_dir).await {
            let done = staged_bytes(&job.staging_dir);
            let watched = started.elapsed();
            // Time left from the rate seen since the app reopened.
            let eta_secs = (watched >= Duration::from_secs(15) && done > at_start).then(|| {
                let rate = (done - at_start) as f64 / watched.as_secs_f64();
                (expected.saturating_sub(done) as f64 / rate).round() as u32
            });
            let fraction = (expected > 0).then(|| (done as f32 / expected as f32).min(0.99));
            self.emit(Event::Progress(Progress {
                job_id: job.id.clone(),
                stage: Stage::Rip,
                task: "Finishing the rip MakeMKV carried on with while the app was closed"
                    .to_owned(),
                fraction,
                title_index: 1,
                title_count,
                eta_secs,
                elapsed_secs: watched.as_secs() as u32,
                active_secs: None,
                phase_fraction: fraction,
                phase_number: 3,
                bytes_per_sec: None,
                bytes_done: Some(done),
                bytes_total: (expected > 0).then_some(expected),
                setup_secs: None,
                titles_copied: 0,
                copying_all: false,
                read_errors: 0,
                no_progress_secs: None,
            }));
            tokio::select! {
                () = self.inner.shutdown.cancelled() => return false,
                () = tokio::time::sleep(self.inner.options.poll_interval) => {}
            }
        }
        true
    }

    /// Keep a left-behind rip whose every title is complete, or delete it.
    ///
    /// A film whose own copy was over when the app closed is kept whatever
    /// became of the titles being copied after it (see [`Engine::also_copy`]):
    /// of those, one that is whole is kept too, and one that is not is
    /// deleted and marked as not copied.
    async fn keep_or_redo<H: Host>(&self, host: &H, id: &str) {
        let Some(job) = self.job(id) else {
            return;
        };
        // A title's file is recorded as soon as the film's own pass is over,
        // so one that is recorded says that pass had ended.
        let film_safe = job.titles.iter().any(|t| t.file.is_some());
        // A one-run rip left everything in one folder: sort the wanted files
        // into their title folders and drop the rest. Not once the film is
        // safe: its folder holds the finished file, and such a run copies
        // the film again.
        let all_dir = job.staging_dir.join(pipeline::ALL_TITLES_DIR);
        if all_dir.is_dir() {
            if !film_safe {
                for title in &job.titles {
                    pipeline::take_from_all(&all_dir, &job.staging_dir, title.title_id, None);
                }
            }
            let _ = fs::remove_dir_all(&all_dir);
        }
        let complete: Option<Vec<(u32, PathBuf)>> = if film_safe {
            Some(
                job.titles
                    .iter()
                    .filter_map(|title| Some((title.title_id, title.file.clone()?)))
                    .filter(|(_, file)| file.is_file())
                    .collect(),
            )
        } else {
            job.titles
                .iter()
                .map(|title| {
                    let file =
                        complete_title(&job.staging_dir, title.title_id, title.duration_secs)?;
                    Some((title.title_id, file))
                })
                .collect()
        };
        let Some(files) = complete.filter(|files| !files.is_empty()) else {
            // Short or missing: the disc is ripped again if it is still in.
            self.end_without_files(id, JobState::Interrupted, None, None);
            return;
        };
        // What was being copied after the film when the app closed.
        let after_film: Vec<(u32, Option<PathBuf>)> = job
            .also_on_disc
            .iter()
            .filter(|item| item.state == DiscItemState::Copying)
            .filter(|item| job.titles.iter().all(|t| t.title_id != item.title_id))
            .map(|item| {
                let file = complete_title(&job.staging_dir, item.title_id, item.duration_secs);
                if file.is_none() {
                    remove_title_folder(&job.staging_dir, item.title_id);
                }
                (item.title_id, file)
            })
            .collect();

        let interrupted = !after_film.is_empty();

        let mut state = JobState::NeedsReview;
        self.update_job(id, |job| {
            for (title_id, file) in files {
                if let Some(title) = job.titles.iter_mut().find(|t| t.title_id == title_id) {
                    title.size_bytes = fs::metadata(&file)
                        .map(|m| m.len())
                        .ok()
                        .or(title.size_bytes);
                    title.file = Some(file);
                }
            }
            for (title_id, file) in after_film {
                let item = job
                    .also_on_disc
                    .iter_mut()
                    .find(|item| item.title_id == title_id);
                if let (Some(item), Some(file)) = (item, file) {
                    item.state = DiscItemState::Copied;
                    job.titles.push(RippedTitle {
                        replaces: None,
                        title_id,
                        duration_secs: item.duration_secs,
                        size_bytes: fs::metadata(&file)
                            .map(|m| m.len())
                            .ok()
                            .or(item.size_bytes),
                        file: Some(file),
                        target: Some(item.target.clone()),
                    });
                }
            }
            // No more is copied from this disc: what is still marked as
            // being copied did not come off whole.
            withdraw_offer(job);
            // Read as TV, and a person said which film it is instead.
            film_said_during_rip(job);
            let (next, review) = after_pick_up(job);
            state = next;
            job.state = next;
            job.review = review;
            // Where a doubted TV disc's episodes were to go is what was said
            // to be wrong. Kept, an episode not copied would look filed.
            if job.doubted && review == Some(ReviewReason::Tv) {
                for title in &mut job.titles {
                    title.target = None;
                }
            }
            if interrupted {
                job.note = Some(
                    "The app closed while more was being copied from the disc after the film. The film was kept."
                        .to_owned(),
                );
            } else if !film_safe {
                job.note = Some("MakeMKV finished this rip while the app was closed.".to_owned());
            }
        });
        if state == JobState::Moving {
            self.inner.filing.notify_one();
        } else if let Some(job) = self.job(id) {
            self.notify(Notice {
                kind: NoticeKind::NeedsReview,
                title: format!("Needs review: {}", job.display_name()),
                body: "It is ripped and waiting for you to say what it is.".to_owned(),
                job_id: Some(id.to_owned()),
            });
        }

        // The disc is done with, as after any rip. But the app was closed:
        // the disc may have been swapped meanwhile and its node given to
        // another, in either drive. Where the host can tell one disc from
        // the next, what is there now is only taken to be this rip's disc
        // if it has the job's fingerprint, or failing that if the system
        // calls it by the job's label. Otherwise it is left alone, to be
        // judged at the first drive listing like any other disc.
        let device = job.device.as_deref();
        let now = device.and_then(|d| host.disc_mark(d));
        let ours = match device.filter(|_| now.is_some()) {
            Some(device) => {
                self.same_disc_still(
                    host,
                    job.drive.unwrap_or(u32::MAX),
                    device,
                    job.disc_hash.as_deref(),
                    &job.label,
                )
                .await
            }
            None => true,
        };
        let tray_wanted = self.settings().auto_eject && ours;
        let ejected = tray_wanted && self.eject(host, device, now).await;
        // Even when ejected, as after any disc (see `process_disc`). Jobs from
        // before drives were told apart were all from the first.
        let mark = device.and_then(|d| host.disc_mark(d)).filter(|_| ours);
        let index = job.drive.unwrap_or(0);
        let owed = device.is_some()
            && mark.is_some()
            && tray_wanted
            && !ejected
            && host.screen_locked().await;
        {
            let mut shared = self.lock();
            if owed {
                shared.owed_tray.insert(index);
            }
            shared.let_go.remove(&index);
            shared.handled.insert(
                index,
                Handled {
                    label: job.label.clone(),
                    mark,
                    hash: job.disc_hash.clone(),
                    job: Some(id.to_owned()),
                },
            );
        }
        self.set_status(|status| {
            status.activity = if ejected {
                Activity::WaitingForDisc { tray_open: true }
            } else {
                Activity::DiscFinished {
                    job_id: Some(id.to_owned()),
                }
            };
        });
    }

    /// Stop a job's move into the library, whether it is under way, still
    /// queued or paused. The rip stays in staging until
    /// [`Engine::retry_job`]; a copy that had started, or was paused, is
    /// thrown away and begins again from the start.
    pub fn stop_filing(&self, job_id: &str) -> Result<(), CommandError> {
        let (job, leftover) = {
            let mut shared = self.lock();
            let copying = shared.status.filing_now.iter().any(|id| id == job_id);
            let job = find_job(&mut shared.jobs, job_id)?;
            if job.state != JobState::Moving {
                return Err(CommandError::WrongState);
            }
            // The copy watches for this and gives up within a moment,
            // removing what it had copied. One paused or cut short earlier
            // is removed here; one still being copied, once it gives up
            // (see [`Engine::filing_ended`]).
            job.state = JobState::FilingStopped;
            let leftover = if copying {
                None
            } else {
                leave_filing_queue(job)
            };
            (job.clone(), leftover)
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        if let Some(part) = leftover {
            let _ = fs::remove_file(part);
        }
        Ok(())
    }

    /// Hold one rip's filing: a copy under way gives up for now, keeping
    /// what it copied, and the rip is not started again until
    /// [`Engine::resume_filing`]. Lasts when the app is closed.
    pub fn pause_filing(&self, job_id: &str) -> Result<(), CommandError> {
        self.queue_change(job_id, |job, _, _| {
            if job.filing_paused {
                return Err(CommandError::WrongState);
            }
            job.filing_paused = true;
            Ok(false)
        })
    }

    /// Let a paused rip be filed again, carrying on where its copy stopped.
    /// It keeps its place in the queue.
    pub fn resume_filing(&self, job_id: &str) -> Result<(), CommandError> {
        self.queue_change(job_id, |job, _, _| {
            if !job.filing_paused {
                return Err(CommandError::WrongState);
            }
            job.filing_paused = false;
            Ok(false)
        })
    }

    /// Let the next rip go first. One being copied gives up for now,
    /// keeping what it copied, and carries on once the rips waiting ahead
    /// of it have had their turn; one waiting goes to the back of the queue.
    pub fn skip_filing(&self, job_id: &str) -> Result<(), CommandError> {
        self.queue_change(job_id, |job, (_, last), copying| {
            if job.filing_paused {
                return Err(CommandError::WrongState);
            }
            job.filing_order = last.saturating_add(1);
            Ok(copying)
        })
    }

    /// Put a waiting rip at the front of the queue. It starts as soon as a
    /// copy under way finishes; none is cut short for it.
    pub fn file_next(&self, job_id: &str) -> Result<(), CommandError> {
        self.queue_change(job_id, |job, (first, _), copying| {
            if copying {
                return Err(CommandError::WrongState);
            }
            job.filing_order = first.saturating_sub(1);
            Ok(false)
        })
    }

    /// Hold all filing, or let it carry on. Held, the copies under way give
    /// up for now, keeping what they copied, and none starts; let go, each
    /// carries on where it stopped. Lasts when the app is closed.
    pub fn set_filing_paused(&self, paused: bool) {
        self.set_status(|status| status.filing_paused = paused);
        self.persist();
        self.inner.filing.notify_one();
    }

    /// Change a queued job by `change`, which is given the lowest and
    /// highest places in the queue and whether the job is being copied now,
    /// and answers whether that copy is to give up for now. Then save, tell
    /// the windows and wake the queue so a freed place is filled at once.
    fn queue_change(
        &self,
        job_id: &str,
        change: impl FnOnce(&mut Job, (i64, i64), bool) -> Result<bool, CommandError>,
    ) -> Result<(), CommandError> {
        let job = {
            let mut shared = self.lock();
            let copying = shared.status.filing_now.iter().any(|id| id == job_id);
            let places = shared
                .jobs
                .iter()
                .filter(|job| job.state == JobState::Moving)
                .map(|job| job.filing_order);
            let ends = (places.clone().min().unwrap_or(0), places.max().unwrap_or(0));
            let job = find_job(&mut shared.jobs, job_id)?;
            if job.state != JobState::Moving {
                return Err(CommandError::WrongState);
            }
            let give_way = change(job, ends, copying)?;
            let job = job.clone();
            if give_way {
                shared.yielding.insert(job_id.to_owned());
            }
            job
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        self.inner.filing.notify_one();
        Ok(())
    }

    /// What a job's copy into the library is to do now: stop once the job
    /// is no longer wanted there, pause while it or all filing is paused or
    /// it is letting the next one go first.
    fn filing_halt(&self, id: &str) -> Halt {
        let shared = self.lock();
        match shared.jobs.iter().find(|job| job.id == id) {
            Some(job) if job.state == JobState::Moving => {
                if job.filing_paused || shared.status.filing_paused || shared.yielding.contains(id)
                {
                    Halt::Pause
                } else {
                    Halt::Go
                }
            }
            _ => Halt::Stop,
        }
    }

    /// The next job to start filing beside the ones `under_way`, noted as
    /// being copied now; none while all filing is paused.
    fn claim_next_to_file(&self, under_way: &[String]) -> Option<String> {
        let (status, id) = {
            let mut shared = self.lock();
            if shared.status.filing_paused {
                return None;
            }
            let id = next_to_file(&shared.jobs, under_way)?;
            shared.status.filing_now.push(id.clone());
            (shared.status.clone(), id)
        };
        self.emit(Event::Status(status));
        Some(id)
    }

    /// A job's turn in the filing queue is over. Unless it is still queued
    /// (paused, or letting the next one go first), it leaves the queue, and
    /// a half-made copy kept for it is removed.
    fn filing_ended(&self, id: &str) {
        let (status, job, leftover) = {
            let mut shared = self.lock();
            shared.status.filing_now.retain(|other| other != id);
            shared.yielding.remove(id);
            let status = shared.status.clone();
            let (job, leftover) = match shared.jobs.iter_mut().find(|job| job.id == id) {
                Some(job) if job.state != JobState::Moving => {
                    let changed =
                        job.filing_paused || job.filing_order != 0 || job.filing_into.is_some();
                    let leftover = leave_filing_queue(job);
                    (changed.then(|| job.clone()), leftover)
                }
                _ => (None, None),
            };
            (status, job, leftover)
        };
        self.emit(Event::Status(status));
        if let Some(job) = job {
            self.persist();
            self.emit(Event::Job(Box::new(job)));
        }
        // Filed, the copy is in its place; otherwise it was removed when the
        // move gave up, unless it was paused just before being stopped.
        if let Some(part) = leftover {
            let _ = fs::remove_file(part);
        }
    }

    /// Remove the half-made copies still noted for rips that are finished
    /// (discarded, say, while the library was away), once the folder each
    /// would be in can be reached again.
    async fn remove_left_copies(&self) {
        let left: Vec<(String, PathBuf)> = self
            .lock()
            .jobs
            .iter()
            .filter(|job| job.state.is_finished())
            .filter_map(|job| Some((job.id.clone(), job.filing_into.clone()?)))
            .collect();
        if left.is_empty() {
            return;
        }
        // A dead share can take a long time to answer: not under the lock.
        let gone: Vec<(String, PathBuf)> = tokio::task::spawn_blocking(move || {
            left.into_iter()
                .filter(|(id, dest)| {
                    if !dest.parent().is_some_and(Path::is_dir) {
                        return false;
                    }
                    match fs::remove_file(partial_copy_for(dest, id)) {
                        Ok(()) => true,
                        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                    }
                })
                .collect()
        })
        .await
        .unwrap_or_default();
        if gone.is_empty() {
            return;
        }
        {
            let mut shared = self.lock();
            for job in &mut shared.jobs {
                if job.state.is_finished()
                    && gone
                        .iter()
                        .any(|(id, dest)| *id == job.id && job.filing_into.as_ref() == Some(dest))
                {
                    job.filing_into = None;
                }
            }
        }
        self.persist();
    }

    // ---- filing queue ----------------------------------------------------

    async fn filing_loop(&self) {
        let shutdown = &self.inner.shutdown;
        loop {
            self.remember_shares_if_due().await;
            self.promote_waiting().await;
            self.remove_left_copies().await;
            let mut filed = false;
            // A sleeping Mac drops its network shares, which fails a copy onto
            // a NAS part-way ("Input/output error", seen 2026-11-19 when the
            // last disc of a sitting was being filed). Stay awake until the
            // queue is empty.
            let mut awake = None;
            // A few at a time, so a short film is not kept waiting behind a
            // long one, and rips bound for different disks do not queue for
            // each other. More than a few gains nothing: they share the one
            // disk or network link.
            let mut moving: JoinSet<String> = JoinSet::new();
            let mut under_way: Vec<String> = Vec::new();
            loop {
                while under_way.len() < FILING_AT_ONCE && !shutdown.is_cancelled() {
                    let Some(id) = self.claim_next_to_file(&under_way) else {
                        break;
                    };
                    if awake.is_none() && self.inner.options.keep_awake {
                        awake = platform::KeepAwake::start();
                    }
                    under_way.push(id.clone());
                    let engine = self.clone();
                    moving.spawn(async move {
                        engine.file_job(&id).await;
                        engine.filing_ended(&id);
                        id
                    });
                }
                if moving.is_empty() {
                    break;
                }
                // Moves under way are seen through, shutdown or not: each
                // gives up by itself when its job is stopped or paused. A
                // change to the queue meanwhile (a rip resumed, or put
                // first) may let another start beside them.
                let ended = tokio::select! {
                    ended = moving.join_next() => ended,
                    () = self.inner.filing.notified(), if !shutdown.is_cancelled() => continue,
                };
                let Some(ended) = ended else {
                    break;
                };
                match ended {
                    Ok(id) => {
                        filed |= self.job(&id).is_some_and(|job| job.state == JobState::Done);
                        under_way.retain(|other| *other != id);
                    }
                    // A move that panicked: nothing says which, so wait for
                    // the rest and let the next pass look again.
                    Err(_) => {
                        while moving.join_next().await.is_some() {}
                        under_way.clear();
                        let status = {
                            let mut shared = self.lock();
                            shared.status.filing_now.clear();
                            shared.yielding.clear();
                            shared.status.clone()
                        };
                        self.emit(Event::Status(status));
                        break;
                    }
                }
            }
            if shutdown.is_cancelled() {
                return;
            }
            drop(awake);
            // Once per batch, so a run of discs does not start a scan each.
            if filed {
                self.refresh_media_servers();
            }
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = self.inner.filing.notified() => {}
                () = tokio::time::sleep(self.inner.options.library_retry) => {}
            }
        }
    }

    /// Where the network shares the libraries live on are written down, so
    /// they can be connected again after they drop out (a sleeping Mac lets
    /// go of them).
    fn shares_file(&self) -> PathBuf {
        self.inner.paths.jobs.with_file_name("shares.json")
    }

    /// Bring the note of which network share each library folder is on up
    /// to date. Blocking: it asks the system what is mounted.
    fn remember_shares(&self) {
        let settings = self.settings();
        let dirs = [settings.movies_dir, settings.shows_dir];
        let path = self.shares_file();
        let before = load_shares(&path);
        let mut known = before.clone();
        note_shares(&mut known, &dirs, &platform::connected_shares(), &|dir| {
            check_library_root(dir).is_ok()
        });
        if known != before
            && let Ok(json) = serde_json::to_vec_pretty(&known)
            && let Err(error) = write_atomic(&path, &json, Access::Private)
        {
            eprintln!("rox: could not note the library's network share: {error}");
        }
    }

    /// [`Engine::remember_shares`], when the library folders have changed
    /// since it last ran or it has not run for a while.
    async fn remember_shares_if_due(&self) {
        if !self.inner.options.reconnect_shares {
            return;
        }
        let settings = self.settings();
        let dirs = [settings.movies_dir, settings.shows_dir];
        {
            let mut shared = self.lock();
            let fresh = shared
                .shares_noted
                .as_ref()
                .is_some_and(|(at, noted)| *noted == dirs && at.elapsed() < REMEMBER_SHARES_EVERY);
            if fresh {
                return;
            }
            shared.shares_noted = Some((Instant::now(), dirs));
        }
        let engine = self.clone();
        let _ = tokio::task::spawn_blocking(move || engine.remember_shares()).await;
    }

    /// Connect again the network share of any library folder that cannot be
    /// read, because a person asked. Says, for each library folder, whether
    /// it can be read afterwards, whether or not anything had to be connected:
    /// the films folder may be on the share and the TV folder not.
    pub async fn reconnect_libraries(&self) -> LibrariesReached {
        self.reconnect(true).await
    }

    /// The same, unasked and out of the filing queue's way: it can take a
    /// minute, and films bound for a library that is there should not wait.
    fn reconnect_in_background(&self) {
        let engine = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = engine.inner.shutdown.cancelled() => {}
                _ = engine.reconnect(false) => {}
            }
        });
    }

    async fn reconnect(&self, asked: bool) -> LibrariesReached {
        let settings = self.settings();
        let dirs = [settings.movies_dir, settings.shows_dir];
        // Whether each library folder can be read now.
        let reached = |dirs: [PathBuf; 2]| async move {
            tokio::task::spawn_blocking(move || {
                let [movies, shows] = dirs.map(|dir| check_library_root(&dir).is_ok());
                LibrariesReached { movies, shows }
            })
            .await
            .unwrap_or_default()
        };
        // One attempt at a time: two at once can mount a share twice.
        let _turn = if asked {
            self.inner.reconnecting.lock().await
        } else {
            match self.inner.reconnecting.try_lock() {
                Ok(turn) => turn,
                Err(_) => return LibrariesReached::default(),
            }
        };
        // Unasked, at most every so often: looking at a dead share is slow
        // in itself.
        let held_off = |shared: &Shared| {
            shared.reconnect_refused
                || shared
                    .reconnect_tried
                    .is_some_and(|at| at.elapsed() < RECONNECT_EVERY)
        };
        if !asked && held_off(&self.lock()) {
            return LibrariesReached::default();
        }
        let path = self.shares_file();
        let (missing, shares) = tokio::task::spawn_blocking({
            let dirs = dirs.clone();
            move || {
                let missing: Vec<PathBuf> = dirs
                    .into_iter()
                    .filter(|dir| check_library_root(dir).is_err())
                    .collect();
                let shares = shares_to_connect(&load_shares(&path), &missing);
                (missing, shares)
            }
        })
        .await
        .unwrap_or_default();
        if missing.is_empty() {
            // Nothing is missing (any more).
            return LibrariesReached {
                movies: true,
                shows: true,
            };
        }
        if shares.is_empty() || !self.inner.options.reconnect_shares {
            return reached(dirs).await;
        }
        if !asked {
            self.lock().reconnect_tried = Some(Instant::now());
        }
        let before = missing.len();
        let mut refused = false;
        for share in &shares {
            let outcome = platform::restore_share(share, asked).await;
            refused |= outcome == platform::ShareOutcome::Refused;
        }
        // Refused with nobody asking: the system may have put a question on
        // screen. Not again until a person asks or the library is seen back.
        self.lock().reconnect_refused = refused && !asked;

        let now = reached(dirs).await;
        if now.missing() < before {
            self.inner.filing.notify_one();
        }
        now
    }

    /// Queue jobs that were waiting for a library folder, if it is back.
    async fn promote_waiting(&self) {
        let waiting: Vec<(String, bool)> = self
            .lock()
            .jobs
            .iter()
            .filter(|job| job.state == JobState::WaitingForLibrary)
            .map(|job| (job.id.clone(), files_into_shows(job)))
            .collect();
        if waiting.is_empty() {
            return;
        }
        // A dead network share can take a long time to answer, so each
        // folder is looked at once a pass.
        let settings = self.settings();
        let (movies, shows) = (settings.movies_dir, settings.shows_dir);
        let (movies_back, shows_back) = tokio::task::spawn_blocking(move || {
            (
                check_library_root(&movies).is_ok(),
                check_library_root(&shows).is_ok(),
            )
        })
        .await
        .unwrap_or((false, false));
        let here = |into_shows: bool| if into_shows { shows_back } else { movies_back };
        if waiting.iter().any(|(_, into_shows)| !here(*into_shows)) {
            self.reconnect_in_background();
        } else {
            self.lock().reconnect_refused = false;
        }
        for (id, into_shows) in waiting {
            if here(into_shows) {
                self.update_job(&id, |job| {
                    if job.state == JobState::WaitingForLibrary {
                        job.state = JobState::Moving;
                    }
                });
            }
        }
    }

    /// Move one job's files into the library: a film, or each episode of a
    /// TV disc. Always leaves the job in a state other than `Moving`.
    async fn file_job(&self, id: &str) {
        let Some(job) = self.job(id) else {
            return;
        };
        let settings = self.settings();
        let into_shows = files_into_shows(&job);
        let root = if into_shows {
            settings.shows_dir
        } else {
            settings.movies_dir
        };

        // Titles identified before the rip carry their own destinations. A
        // film named in review has none, and is filed from that choice.
        // Targets worked out under a library folder that has since been
        // changed in Settings go to the same place in the current one.
        let rebase = |target: PathBuf| -> PathBuf {
            match job
                .library_root
                .as_deref()
                .map(|old| target.strip_prefix(old))
            {
                Some(Ok(rel)) if job.library_root.as_deref() != Some(root.as_path()) => {
                    root.join(rel)
                }
                _ => target,
            }
        };
        let mut moves: Vec<(u32, PathBuf, PathBuf)> = job
            .titles
            .iter()
            .filter_map(|t| Some((t.title_id, t.file.clone()?, rebase(t.target.clone()?))))
            .collect();
        // Library files these titles take the place of, as a person asked.
        let mut replaced: Vec<(u32, PathBuf)> = job
            .titles
            .iter()
            .filter_map(|t| Some((t.title_id, rebase(t.replaces.clone()?))))
            .filter(|(_, old)| old.starts_with(&root) && old.parent() != Some(root.as_path()))
            .collect();
        if moves.is_empty()
            && let (Some(choice), Some(source)) = (&job.choice, job.main_file())
            && let Some(title) = job.titles.iter().find(|t| t.file.as_ref() == Some(source))
        {
            let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("mkv");
            let target = MovieName {
                title: &choice.title,
                year: choice.year,
                tmdb_id: choice.tmdb_id,
                server: self.settings().media_server,
            }
            .file_path(&root, None, extension);
            moves.push((title.title_id, source.clone(), target));
        }
        if moves.is_empty() {
            self.update_job(id, |job| {
                job.state = JobState::Failed;
                job.error = Some("There is no ripped file or no chosen film to file.".to_owned());
                job.finished_at = Some(unix_now());
            });
            return;
        }
        // A film the library holds another copy of, and a person's word on
        // which to keep. Without their word the copy in the way stops the
        // move below, and the rip waits in review.
        let mut settled = None;
        let film = moves
            .iter()
            .position(|(title_id, ..)| Some(*title_id) == job.main_title)
            .or((moves.len() == 1).then_some(0));
        if !into_shows && let (Some(how), Some(index)) = (job.if_filed, film) {
            let (title_id, source, target) = moves[index].clone();
            let (there, height) = tokio::task::spawn_blocking({
                let (source, target) = (source.clone(), target.clone());
                move || (already_filed(&target), CopyFacts::of_file(&source).height)
            })
            .await
            .unwrap_or((None, None));
            match (there, how, &job.choice) {
                (Some(old), IfFilmFiled::Replace, _)
                    if old.starts_with(&root) && old.parent() != Some(root.as_path()) =>
                {
                    replaced.push((title_id, old));
                    settled = Some("Put in the place of the copy that was in the library.");
                }
                (Some(_), IfFilmFiled::KeepBoth, Some(choice)) => {
                    let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("mkv");
                    moves[index].2 = MovieName {
                        title: &choice.title,
                        year: choice.year,
                        tmdb_id: choice.tmdb_id,
                        server: self.settings().media_server,
                    }
                    .file_path(&root, Some(&version_label(height)), extension);
                    settled = Some("Filed beside the copy already in the library.");
                }
                _ => {}
            }
        }

        let name = job.display_name();
        let folder = root.file_name().map_or_else(
            || root.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        let count = moves.len() as u32;
        let mut duplicate = false;
        let mut filed_at: Option<PathBuf> = None;
        // Where the film itself went. It is what the job shows, also when it
        // was filed by an earlier try and only another cut or bonus features
        // were left for this one.
        let mut film_at: Option<PathBuf> = job
            .titles
            .iter()
            .find(|t| Some(t.title_id) == job.main_title && t.file.is_none())
            .and_then(|t| t.target.clone())
            .map(rebase)
            .filter(|_| !into_shows && job.titles.iter().any(|t| t.file.is_some()));
        for (index, (title_id, source, target)) in moves.into_iter().enumerate() {
            // Stopped, or paused between one file and the next.
            if self.filing_halt(id) != Halt::Go {
                return;
            }
            // Its own half-made copy, carried on from after a pause. One kept
            // for where the file was bound before (the films folder or the
            // naming changed while it was paused) is of no use now.
            let part = partial_copy_for(&target, id);
            let mut was_bound_for = None;
            self.update_job(id, |job| {
                was_bound_for = job.filing_into.replace(target.clone());
            });
            if let Some(old) = was_bound_for.filter(|old| *old != target) {
                let _ = fs::remove_file(partial_copy_for(&old, id));
            }
            // A half-made copy under the name versions before per-rip copies
            // gave it, left by a copy cut short then. Nothing carries on
            // from it any more, and it is as big as the film. Organise still
            // copies under that name, so only one nothing has written to for
            // a while: a copy under way is written to all the time.
            let unowned = partial_copy(&target);
            if fs::metadata(&unowned)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|idle| idle >= UNOWNED_COPY_IDLE)
            {
                let _ = fs::remove_file(&unowned);
            }
            // The file this one replaces is put aside first, under a name
            // media servers pass over, so that it can be put back if the
            // new one does not arrive whole.
            let aside = replaced
                .iter()
                .find(|(id, _)| *id == title_id)
                .map(|(_, old)| (old.clone(), set_aside(old)));
            let moved = tokio::task::spawn_blocking({
                let engine = self.clone();
                let id = id.to_owned();
                let (source, root, target) = (source.clone(), root.clone(), target.clone());
                let part = part.clone();
                let aside = aside.clone();
                move || {
                    // Not when it is aside already, from a try that was cut short.
                    if let Some((old, aside)) = &aside
                        && old.is_file()
                        && !aside.exists()
                    {
                        check_library_root(&root)?;
                        fs::rename(old, aside)?;
                    }
                    let mut meter = Meter::new(&engine, &id, Stage::Move, count);
                    meter.start_run(index as u32);
                    let stopper = engine.clone();
                    move_into_library_via(
                        &source,
                        &root,
                        &target,
                        &part,
                        &mut |done, total| meter.copied(done, total),
                        &|| stopper.filing_halt(&id),
                    )
                }
            })
            .await
            .unwrap_or_else(|panic| Err(MoveError::Io(std::io::Error::other(panic))));
            if let Some((old, aside)) = &aside {
                match &moved {
                    Ok(_) => {
                        let _ = fs::remove_file(aside);
                    }
                    // Nothing took its place: back where it was.
                    Err(_) if aside.is_file() && !old.exists() => {
                        let _ = fs::rename(aside, old);
                    }
                    Err(_) => {}
                }
            }
            // A share that drops out mid-copy fails with whatever error the
            // system picks. If the library has gone, that is the real story,
            // and the job waits for it instead of failing.
            let moved = match moved {
                Err(MoveError::Io(_)) if check_library_root(&root).is_err() => {
                    Err(MoveError::LibraryUnavailable(root.clone()))
                }
                other => other,
            };

            let notice = match moved {
                // Stopped or paused by the user, who has been shown as much
                // already. Paused, the job stays queued and the half-made
                // copy is kept for next time.
                Err(MoveError::Stopped | MoveError::Paused) => return,
                Ok(outcome) => {
                    if outcome == MoveOutcome::AlreadyThere {
                        // The library already holds this exact file; the copy
                        // in staging is spare.
                        duplicate = true;
                        let _ = fs::remove_file(&source);
                    }
                    // Kept by a pause before the file turned up there some
                    // other way; a copy that went in has taken it with it.
                    let _ = fs::remove_file(&part);
                    if Some(title_id) == job.main_title {
                        film_at = Some(target.clone());
                    }
                    filed_at.get_or_insert(target);
                    self.update_job(id, |job| {
                        if let Some(title) = job.titles.iter_mut().find(|t| t.title_id == title_id)
                        {
                            title.file = None;
                        }
                        job.filing_into = None;
                    });
                    continue;
                }
                Err(MoveError::LibraryUnavailable(_)) => {
                    let waiting_note = format!("Waiting for {}", root.display());
                    let first_time = job.note.as_deref() != Some(waiting_note.as_str());
                    self.update_job(id, |job| {
                        job.state = JobState::WaitingForLibrary;
                        job.note = Some(waiting_note);
                    });
                    first_time.then(|| Notice {
                        kind: NoticeKind::WaitingForLibrary,
                        title: format!("{folder} is not available"),
                        body: format!(
                            "{name} is ripped and will be filed when the folder is back."
                        ),
                        job_id: Some(id.to_owned()),
                    })
                }
                Err(MoveError::Conflict(existing)) => {
                    self.update_job(id, |job| {
                        job.state = JobState::NeedsReview;
                        job.review = Some(ReviewReason::Conflict);
                        job.target = Some(existing);
                        // Whatever was said did not clear the way: ask again.
                        job.if_filed = None;
                    });
                    Some(Notice {
                        kind: NoticeKind::NeedsReview,
                        title: format!("Needs review: {name}"),
                        body: "A different file is already in the library under that name."
                            .to_owned(),
                        job_id: Some(id.to_owned()),
                    })
                }
                Err(error) => {
                    let (message, detail) = filing_failed(&error);
                    self.update_job(id, |job| {
                        job.state = JobState::Failed;
                        job.error = Some(message.clone());
                        job.error_detail = detail;
                        job.finished_at = Some(unix_now());
                    });
                    Some(Notice {
                        kind: NoticeKind::Failed,
                        title: format!("Could not file {name}"),
                        body: message,
                        job_id: Some(id.to_owned()),
                    })
                }
            };
            // Anything but success ends the job's turn in the queue.
            if let Some(notice) = notice {
                self.notify(notice);
            }
            return;
        }

        // What was chosen is in the library: the titles passed over for it
        // are no longer wanted. Deleted before staging is tidied, so its
        // folder can go.
        let mut passed_over = Vec::new();
        self.update_job(id, |job| passed_over = std::mem::take(&mut job.set_aside));
        delete_set_aside(passed_over);
        tidy_staging(&job.staging_dir);
        // A film's own path, before that of anything else from its disc;
        // for episodes, the season folder they went into.
        let film_at = film_at.filter(|path| !into_shows && path.is_file());
        let shown = film_at
            .or(filed_at)
            .map(|path| match (into_shows, path.parent()) {
                (true, Some(season)) => season.to_owned(),
                _ => path,
            });
        self.update_job(id, |job| {
            job.state = JobState::Done;
            job.target = shown;
            job.finished_at = Some(unix_now());
            if duplicate {
                job.note = Some("An identical file was already in the library.".to_owned());
            } else if let Some(settled) = settled {
                job.note = Some(settled.to_owned());
            } else if job
                .note
                .as_deref()
                .is_some_and(|n| n.starts_with("Waiting for "))
            {
                job.note = None;
            }
        });
        self.notify(Notice {
            kind: NoticeKind::Done,
            title: format!("Filed: {name}"),
            body: format!("Saved in {folder}."),
            job_id: Some(id.to_owned()),
        });
    }
}

/// How many rips are moved into the library at the same time.
const FILING_AT_ONCE: usize = 3;

/// How long a half-made copy under the old shared name must have gone
/// unwritten before filing takes it to be left over and removes it.
const UNOWNED_COPY_IDLE: Duration = Duration::from_secs(10 * 60);

/// Where a job's files are bound, near enough to tell two jobs that would
/// meet there: the folder its titles go into, or the film it was named as.
#[derive(Debug, PartialEq, Eq)]
enum FilingPlace {
    Folder(PathBuf),
    Film(u64),
}

/// Of `jobs`, newest first: the first in the filing queue (by
/// [`Job::filing_order`], then oldest first) that is queued for the move,
/// not paused, and can start beside the ones `under_way`: not one of them,
/// and not bound for the same place as one of them (two discs of one film,
/// or of one season), which take their turns so that which file is in the
/// other's way stays certain.
fn next_to_file(jobs: &[Job], under_way: &[String]) -> Option<String> {
    let busy: Vec<FilingPlace> = jobs
        .iter()
        .filter(|job| under_way.contains(&job.id))
        .filter_map(filing_place)
        .collect();
    jobs.iter()
        .rev()
        .filter(|job| {
            job.state == JobState::Moving
                && !job.filing_paused
                && !under_way.contains(&job.id)
                && filing_place(job).is_none_or(|place| !busy.contains(&place))
        })
        .min_by_key(|job| job.filing_order)
        .map(|job| job.id.clone())
}

/// Take a job that is no longer queued for the move out of the filing
/// queue: not paused, no place in it. Says where the half-made copy kept
/// for it would be, to be removed.
///
/// While the folder it would be in can't be reached (a share that went
/// away mid-copy), nothing can say whether a copy is there: where it was
/// bound stays noted, so the next go at filing carries on from it or
/// removes it, or [`Engine::remove_left_copies`] does once the rip is
/// finished and the folder is back.
fn leave_filing_queue(job: &mut Job) -> Option<PathBuf> {
    job.filing_paused = false;
    job.filing_order = 0;
    let dest = job.filing_into.take()?;
    if !dest.parent().is_some_and(Path::is_dir) {
        job.filing_into = Some(dest);
        return None;
    }
    Some(partial_copy_for(&dest, &job.id)).filter(|part| part.is_file())
}

fn filing_place(job: &Job) -> Option<FilingPlace> {
    job.titles
        .iter()
        .find_map(|title| title.target.as_deref()?.parent().map(Path::to_owned))
        .map(FilingPlace::Folder)
        .or_else(|| job.choice.as_ref().map(|c| FilingPlace::Film(c.tmdb_id)))
}

/// Where in a job's staging folder the whole-disc copy goes.
const BACKUP_FOLDER: &str = "disc";

/// Bytes held by the files in `dir` and below.
fn folder_bytes(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.metadata().ok())
        .filter(std::fs::Metadata::is_file)
        .map(|meta| meta.len())
        .sum()
}

/// Deletes a folder when dropped.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Whether each library folder can be read, after reconnecting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct LibrariesReached {
    pub movies: bool,
    pub shows: bool,
}

impl LibrariesReached {
    /// How many of the library folders cannot be read.
    fn missing(self) -> usize {
        usize::from(!self.movies) + usize::from(!self.shows)
    }
}

/// How often a library's missing network share is asked to connect again.
const RECONNECT_EVERY: Duration = Duration::from_secs(120);

/// How often the note of the libraries' shares is brought up to date while
/// the library folders stay the same.
const REMEMBER_SHARES_EVERY: Duration = Duration::from_secs(600);

/// The network shares noted by [`Engine::remember_shares`]: where each is
/// mounted, and the address to connect it by.
fn load_shares(path: &Path) -> BTreeMap<PathBuf, String> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Make (with `create`) and mark `path` as a library folder, unless the disk
/// or share it is on is not connected: a folder made there would be on the
/// system disk, and a folder found there was left behind on it.
fn prepare_library_folder(path: &Path, create: bool) -> Result<(), CommandError> {
    if let crate::fsutil::Reach::NotConnected(volume) = crate::fsutil::reach(path) {
        return Err(CommandError::NotConnected(volume.display().to_string()));
    }
    if create {
        fs::create_dir_all(path)?;
    }
    mark_library_root(path)?;
    Ok(())
}

/// What looking up again every rip TMDB could not be asked about came to.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct LookedUpAgain {
    /// Now certain, and filed.
    pub filed: u32,
    /// Looked up, and still a question for a person.
    pub waiting: u32,
    /// TMDB could not be asked about them this time either.
    pub missed: u32,
    /// Not looked up: a person has to say what they are first (a film or
    /// episodes, say, or the film with nothing of it ripped).
    pub left: u32,
    /// Something other than TMDB went wrong with them (filing them, say,
    /// with the library's disk not connected). Still waiting in review.
    pub unfinished: u32,
    /// What went wrong with the first of those, in words fit for a person.
    pub first_error: Option<String>,
}

/// What looking one rip up again came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Again {
    /// Now certain, and filed.
    Filed,
    /// Looked up, and still a question for a person.
    Waiting,
    /// Nothing about it could be looked up.
    NotLookedUp,
}

impl Again {
    fn of(filed: bool) -> Self {
        if filed { Self::Filed } else { Self::Waiting }
    }
}

/// What to offer for TV shows beside the films folder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShowsSuggestion {
    /// This folder. `exists` is false for one that would be made when it is
    /// confirmed.
    Folder { path: PathBuf, exists: bool },
    /// The films folder is a whole drive or share (`/Volumes/Movies`): a
    /// folder beside it would be among the mount points, on no disk, so the
    /// TV folder is to be chosen instead.
    Choose,
}

/// Names a TV library folder is often given, in the order they are offered.
const SHOWS_FOLDER_NAMES: [&str; 4] = ["tv", "tv shows", "series", "shows"];

/// A TV shows folder beside the films folder `films`: one already there,
/// whatever its case (one already chosen in the app first), or else a
/// `Shows` folder that would be made. `None` when the films folder's
/// parent cannot be listed, or a file is in the way of `Shows`. Never a
/// folder directly in `/Volumes`, `/mnt` or the like, where the films folder
/// is a whole drive or share and its neighbours are other drives or none.
fn shows_beside(films: &Path) -> Option<ShowsSuggestion> {
    let parent = films.parent()?;
    if crate::fsutil::holds_mount_points(parent) {
        return Some(ShowsSuggestion::Choose);
    }
    if crate::fsutil::missing_volume(parent).is_some() {
        return None;
    }
    let rank = |name: &str| {
        let plain = name.to_lowercase().replace(['-', '_', '.'], " ");
        SHOWS_FOLDER_NAMES.iter().position(|n| *n == plain)
    };
    let mut found: Vec<(bool, usize, PathBuf)> = fs::read_dir(parent)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let rank = rank(entry.file_name().to_str()?)?;
            (path != films && path.is_dir())
                .then(|| (!path.join(LIBRARY_MARKER).is_file(), rank, path))
        })
        .collect();
    found.sort();
    if let Some((_, _, path)) = found.into_iter().next() {
        return Some(ShowsSuggestion::Folder { path, exists: true });
    }
    let shows = parent.join("Shows");
    (!shows.exists() && films != shows).then_some(ShowsSuggestion::Folder {
        path: shows,
        exists: false,
    })
}

/// Bring the note of shares up to date for the library folders `dirs`, given
/// the shares `connected` now and whether each folder is `readable`.
///
/// A folder on a share has that share noted. A folder that can be read and
/// is not on a share has moved to a local disk, so an old note for its path
/// is dropped: connecting the old share there later would file rips in the
/// wrong place. A folder that cannot be read keeps whatever was noted, which
/// is what will bring it back. Notes for folders no longer in use are dropped.
fn note_shares(
    known: &mut BTreeMap<PathBuf, String>,
    dirs: &[PathBuf],
    connected: &[platform::NetworkShare],
    readable: &dyn Fn(&Path) -> bool,
) {
    for dir in dirs {
        match platform::share_holding(connected, dir) {
            Some(share) => {
                known.retain(|mount, _| !dir.starts_with(mount));
                known.insert(share.mount_point.clone(), share.url.clone());
            }
            None if readable(dir) => known.retain(|mount, _| !dir.starts_with(mount)),
            None => {}
        }
    }
    known.retain(|mount, _| dirs.iter().any(|dir| dir.starts_with(mount)));
}

/// The noted shares that hold the `missing` folders, each once.
fn shares_to_connect(
    known: &BTreeMap<PathBuf, String>,
    missing: &[PathBuf],
) -> Vec<platform::NetworkShare> {
    let noted: Vec<platform::NetworkShare> = known
        .iter()
        .map(|(mount_point, url)| platform::NetworkShare {
            url: url.clone(),
            mount_point: mount_point.clone(),
        })
        .collect();
    let mut wanted: Vec<platform::NetworkShare> = Vec::new();
    for dir in missing {
        if let Some(share) = platform::share_holding(&noted, dir)
            && !wanted.contains(share)
        {
            wanted.push(share.clone());
        }
    }
    wanted
}

/// A size in gigabytes, to one decimal place: `4.7 GB`.
fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// Discs joined before joins were recorded carry only a note saying so:
/// mark them joined, and link each to the earlier disc it went onto (the
/// latest earlier rip of the same film that was not itself joined).
fn mark_old_joins(jobs: &mut [Job]) {
    for i in 0..jobs.len() {
        let job = &jobs[i];
        let Some(note) = job
            .note
            .as_deref()
            .filter(|_| !job.joined && job.state == JobState::Done)
        else {
            continue;
        };
        let onto_held = note.starts_with("Joined onto the earlier disc of ");
        if !onto_held && !note.starts_with("Joined onto the end of the film already in the library")
        {
            continue;
        }
        let film = job.choice.as_ref().map(|c| c.tmdb_id);
        let created = job.created_at;
        let held = onto_held
            .then(|| {
                jobs.iter()
                    .enumerate()
                    .filter(|(j, other)| {
                        *j != i
                            && !other.joined
                            && other.created_at <= created
                            && film.is_some()
                            && other.choice.as_ref().map(|c| c.tmdb_id) == film
                    })
                    .max_by_key(|(_, other)| other.created_at)
                    .map(|(j, _)| j)
            })
            .flatten();
        jobs[i].joined = true;
        if let Some(j) = held {
            jobs[i].joined_onto = Some(jobs[j].id.clone());
            jobs[j].discs = jobs[j].discs.max(2);
        }
    }
}

/// Where a rip named during its copy goes once the copy is done: to the
/// library, or to wait in staging when the person said another disc follows.
fn after_naming_during_rip(job: &Job) -> JobState {
    if job.keep_for_next_disc {
        JobState::AwaitingPart
    } else {
        JobState::Moving
    }
}

/// A film disc whose one title was not identified with confidence: the only
/// kind of disc that can be named while it rips.
/// True while a film the app matched by itself is still being ripped: the
/// one time a person can say the match is wrong before it is filed.
fn can_doubt_match(job: &Job) -> bool {
    job.state == JobState::Ripping
        && match job.kind {
            Some(JobKind::Movie) => job.choice.is_some() && !job.chosen_during_rip,
            // Episodes the app placed itself, before copying, to be filed
            // unseen. One it couldn't place goes to review anyway, and a
            // person can give the season and disc number meanwhile.
            Some(JobKind::Tv) => {
                job.choice.is_none()
                    && !job.titles.is_empty()
                    && job.titles.iter().all(|t| t.target.is_some())
            }
            Some(JobKind::Unknown) | None => false,
        }
}

fn can_choose_during_rip(job: &Job) -> bool {
    job.kind == Some(JobKind::Movie)
        && job.titles.len() == 1
        && job.titles.iter().all(|t| t.target.is_none())
}

/// A disc read as TV whose episodes were not placed: a person may say,
/// while it rips, that it is a film after all.
fn can_say_film_during_rip(job: &Job) -> bool {
    job.kind == Some(JobKind::Tv)
        && !job.titles.is_empty()
        && job.titles.iter().all(|t| t.target.is_none())
}

/// True for a film's disc that was not ripped because the library already
/// holds the film.
fn passed_over_as_filed(job: &Job) -> bool {
    job.state == JobState::Done
        && job.kind == Some(JobKind::Movie)
        && job.rip_started_at.is_none()
        && job.titles.iter().all(|title| title.file.is_none())
        && !job.joined
}

/// What a second copy of a film is called beside the first: by its
/// picture, which is what tells a Blu-ray's copy from a DVD's.
fn version_label(height: Option<u32>) -> String {
    height.map_or_else(|| "Other copy".to_owned(), |height| format!("{height}p"))
}

/// The height in pixels of a title's picture, from MakeMKV's `1920x1080`.
fn picture_height(title: &makemkv::Title) -> Option<u32> {
    title
        .streams
        .iter()
        .filter_map(|stream| stream.video_size.as_deref())
        .find_map(|size| size.split_once('x')?.1.trim().parse().ok())
}

/// How long the title a rip left behind runs, when it is of a film's
/// length and well beyond the longest title chosen for ripping: a film read
/// as TV by its extras, with the film left out. An episode a little longer
/// than the rest, set aside as an extra, is no film.
fn left_behind_secs(longest_chosen: u32, longest_left_out: u32) -> Option<u32> {
    (longest_left_out >= MIN_FEATURE_SECS
        && u64::from(longest_chosen) * 5 < u64::from(longest_left_out) * 4)
        .then_some(longest_left_out)
}

/// True for a disc read as TV that a person has said, while it ripped, is a
/// film: it is not to be placed as episodes, whatever becomes of it.
fn said_to_be_a_film(job: &Job) -> bool {
    job.kind == Some(JobKind::Tv) && job.chosen_during_rip && job.choice.is_some()
}

/// Make a finished rip that was read as TV into the film a person named
/// while it was copying. The longest title is the film; the others are set
/// aside, to be deleted once it is filed. False, with the job untouched,
/// when no film was named, or the longest title was not ripped, or the disc
/// holds a film-length title much longer than any that was chosen for
/// ripping: what is left is then not known to be the film.
fn film_said_during_rip(job: &mut Job) -> bool {
    if !(can_say_film_during_rip(job) && job.chosen_during_rip && job.choice.is_some())
        || job.left_behind_secs.is_some()
    {
        return false;
    }
    // Of titles the same length, the first on the disc.
    let Some(film) = job
        .titles
        .iter()
        .rev()
        .max_by_key(|t| t.duration_secs.unwrap_or(0))
        .filter(|t| t.file.is_some())
        .map(|t| t.title_id)
    else {
        return false;
    };
    set_aside_titles(job, |t| t.title_id == film);
    job.main_title = Some(film);
    job.kind = Some(JobKind::Movie);
    job.on_the_box = None;
    true
}

/// Move the titles of `job` that `keep` turns down out of its titles: those
/// still in staging onto its set-aside list ([`Job::set_aside`]), kept until
/// the rest is filed, and those with no file left out altogether.
fn set_aside_titles(job: &mut Job, keep: impl Fn(&RippedTitle) -> bool) {
    let (kept, left): (Vec<RippedTitle>, Vec<RippedTitle>) = std::mem::take(&mut job.titles)
        .into_iter()
        .partition(|t| keep(t));
    job.titles = kept;
    for mut title in left.into_iter().filter(|t| t.file.is_some()) {
        title.target = None;
        title.replaces = None;
        job.set_aside.retain(|t| t.title_id != title.title_id);
        job.set_aside.push(title);
    }
    job.set_aside.sort_by_key(|t| t.title_id);
}

/// Delete the titles a job set aside, now that what was chosen is filed.
fn delete_set_aside(titles: Vec<RippedTitle>) {
    for file in titles.into_iter().filter_map(|t| t.file) {
        let _ = fs::remove_file(file);
    }
}

/// True when a job's files go into the shows library: TV episodes whose
/// destinations were decided before the rip.
/// The series the app takes a TV rip to be, when it is sure enough of it to
/// place the rip with others.
fn guessed_series(job: &Job) -> Option<u64> {
    let tv = job.tv.as_ref()?;
    let unsure = tv
        .doubts
        .iter()
        .any(|d| matches!(d, TvDoubt::NoSeries | TvDoubt::SeriesUnclear));
    tv.series().filter(|_| !unsure).map(|series| series.id)
}

/// The series a TV rip belongs to: the one a person chose, or the app's own
/// guess.
fn series_of(job: &Job) -> Option<u64> {
    job.on_the_box
        .and_then(|said| said.series_id)
        .or_else(|| guessed_series(job))
}

/// True for a rip that keeps what it copied when stopped part-way, if asked
/// to: a TV disc, unless a person said while it copied that it is a film.
fn keeps_episodes_when_stopped(job: &Job) -> bool {
    job.kind == Some(JobKind::Tv) && job.choice.is_none() && !job.chosen_during_rip
}

/// True for a TV rip held in review because some of its episodes clashed
/// with different files already in the library. It is still episodes, and
/// a person can number them again or say which copies to keep.
fn is_tv_clash(job: &Job) -> bool {
    job.review == Some(ReviewReason::Conflict) && job.kind == Some(JobKind::Tv)
}

/// True for a TV rip waiting in review whose series is known, so it can be
/// placed together with the series' other discs. Not one with episodes
/// missing: laid end to end with the others, it would leave no room for them.
/// Nor one a person said, while it copied, was placed wrong: placed again
/// with the others, it could be filed unseen as the same episodes.
fn in_a_set(job: &Job) -> bool {
    job.state == JobState::NeedsReview
        && job.review == Some(ReviewReason::Tv)
        && job.kind == Some(JobKind::Tv)
        && !job.doubted
        && !said_to_be_a_film(job)
        && job.titles.iter().any(|t| t.file.is_some())
        && series_of(job).is_some()
        && !has_gaps(job)
}

/// True for a rip some of whose titles were not copied: stopped part-way
/// with what was copied kept, or with titles that could not be read. What
/// it holds does not run from one end of its disc to the other.
fn has_gaps(job: &Job) -> bool {
    job.missing.is_some()
}

/// The season and disc number a disc says of itself: a person's word over
/// the label's.
fn stated_of(job: &Job) -> (Option<u32>, Option<u32>) {
    match job.on_the_box {
        Some(said) => (Some(said.season), said.disc),
        None => {
            let label = best_label([job.disc_name.as_deref().unwrap_or(""), job.label.as_str()]);
            (label.season, label.disc)
        }
    }
}

/// The numbered TV discs of these rips that were filed whole.
fn filed_whole(jobs: &[Job]) -> Vec<WholeDisc> {
    jobs.iter().filter_map(whole_disc_of).collect()
}

/// A numbered TV disc filed whole, with the series, season and last
/// episode its files were filed under. Not one filed across several series
/// or seasons.
fn whole_disc_of(job: &Job) -> Option<WholeDisc> {
    if job.state != JobState::Done || job.kind != Some(JobKind::Tv) || has_gaps(job) {
        return None;
    }
    let number = stated_of(job).1?;
    let filed: Vec<(Option<u64>, u32, u32)> = job
        .titles
        .iter()
        .filter_map(|t| {
            let target = t.target.as_ref()?;
            let code = find_episode_code(target.file_name()?.to_str()?)?;
            // The series folder, two up, carries the series' id.
            let series = target
                .parent()?
                .parent()?
                .file_name()?
                .to_str()
                .and_then(|name| parse_name(name).tmdb_id);
            Some((series, code.season, code.last_episode))
        })
        .collect();
    let (series, season, _) = *filed.first()?;
    let series_id = series.or_else(|| series_of(job))?;
    if filed.iter().any(|(other, other_season, _)| {
        other.is_some_and(|id| id != series_id) || *other_season != season
    }) {
        return None;
    }
    let last = filed.iter().map(|(_, _, last)| *last).max()?;
    Some(WholeDisc {
        series_id,
        season,
        number,
        last,
    })
}

/// A disc as a person placed it: its titles in order, and where they start.
struct PlacedByHand {
    titles: Vec<EpisodeTitle>,
    season: u32,
    first_episode: u32,
    /// Which disc it was, so another rip of it is not placed as well.
    disc_hash: Option<String>,
}

impl PlacedByHand {
    /// `None` unless the answers run on from one another in disc order, as
    /// the titles of a disc laid over a season do.
    fn from_answers(job: &Job, season: u32, answers: &[EpisodeAnswer]) -> Option<Self> {
        let mut answers: Vec<&EpisodeAnswer> = answers.iter().collect();
        answers.sort_by_key(|a| a.title_id);
        let first_episode = answers.first()?.episode;
        let mut next = first_episode;
        let mut titles = Vec::with_capacity(answers.len());
        for answer in answers {
            let last = answer.last_episode.unwrap_or(answer.episode);
            if answer.episode != next || last > answer.episode + 1 {
                return None;
            }
            let ripped = job.titles.iter().find(|t| t.title_id == answer.title_id)?;
            titles.push(EpisodeTitle {
                id: answer.title_id,
                duration_secs: ripped.duration_secs?,
                double: last > answer.episode,
            });
            next = last + 1;
        }
        Some(Self {
            titles,
            season,
            first_episode,
            disc_hash: job.disc_hash.clone(),
        })
    }
}

/// A review job's ripped titles as episodes, with the ones running about
/// twice as long as the rest taken to hold two.
fn episode_titles(ripped: &[&RippedTitle]) -> Vec<EpisodeTitle> {
    let facts: Vec<TitleFacts> = ripped
        .iter()
        .map(|t| TitleFacts {
            id: t.title_id,
            duration_secs: t.duration_secs.unwrap_or(0),
            size_bytes: t.size_bytes,
            segments_map: None,
            clips: None,
            order: t.title_id,
        })
        .collect();
    let doubles = match classify(&facts).kind {
        DiscKind::Tv { doubles, .. } => doubles,
        _ => Vec::new(),
    };
    ripped
        .iter()
        .map(|t| EpisodeTitle {
            id: t.title_id,
            duration_secs: t.duration_secs.unwrap_or(0),
            double: doubles.contains(&t.title_id),
        })
        .collect()
}

fn files_into_shows(job: &Job) -> bool {
    job.kind == Some(JobKind::Tv) && job.titles.iter().any(|t| t.target.is_some())
}

/// Feeds the pipeline's events to the job list and the progress meter.
struct Watch<'a> {
    engine: &'a Engine,
    job_id: &'a str,
    meter: Meter<'a>,
}

impl<'a> Watch<'a> {
    fn new(engine: &'a Engine, job_id: &'a str) -> Self {
        Self {
            engine,
            job_id,
            meter: Meter::new(engine, job_id, Stage::Scan, 1),
        }
    }

    fn event(&mut self, event: PipelineEvent) {
        match event {
            PipelineEvent::Stage(pipeline::Stage::Identifying) => {
                self.engine
                    .update_job(self.job_id, |job| job.state = JobState::Identifying);
            }
            PipelineEvent::RipPlan { runs } => {
                if self.meter.stage != Stage::Rip {
                    self.meter = Meter::new(self.engine, self.job_id, Stage::Rip, 0);
                }
                self.meter.plan(&runs);
            }
            PipelineEvent::Stage(pipeline::Stage::Ripping { number, of, .. }) => {
                if self.meter.stage != Stage::Rip {
                    self.meter = Meter::new(self.engine, self.job_id, Stage::Rip, of as u32);
                }
                let run = self.meter.plan_start + number.saturating_sub(1) as u32;
                self.meter.copying_all = false;
                self.meter.start_run(run);
            }
            PipelineEvent::Stage(pipeline::Stage::RippingAll { .. }) => {
                if self.meter.stage != Stage::Rip {
                    self.meter = Meter::new(self.engine, self.job_id, Stage::Rip, 1);
                }
                self.meter.copying_all = true;
                self.meter.start_run(self.meter.plan_start);
            }
            PipelineEvent::Stage(_) => {}
            // Name the disc as soon as it has been read.
            PipelineEvent::Scanned { disc_name, .. } => {
                self.engine
                    .update_job(self.job_id, |job| job.disc_name = disc_name);
            }
            PipelineEvent::Task { name } => self.meter.event(ProgressEvent::CurrentTask(name)),
            PipelineEvent::Phase { code, name } => {
                self.meter.event(ProgressEvent::TotalTask { code, name });
            }
            PipelineEvent::Progress { current, total } => {
                self.meter.event(ProgressEvent::Progress { current, total });
            }
            PipelineEvent::ReadError => self.meter.event(ProgressEvent::ReadError),
            PipelineEvent::NoProgress { after } => {
                self.meter.event(ProgressEvent::NoProgress(after));
            }
            // Told with the next figures, which follow within moments.
            PipelineEvent::TitleCopied { .. } => self.meter.titles_copied += 1,
            PipelineEvent::Identified { .. } | PipelineEvent::IdentifiedTv { .. } => {}
        }
    }
}

/// Turns MakeMKV's stream of progress lines into a few updates a second.
struct Meter<'a> {
    engine: &'a Engine,
    job_id: &'a str,
    stage: Stage,
    runs: u32,
    run: u32,
    /// Bytes each `makemkvcon` run copies, where the scan said; see
    /// [`PipelineEvent::RipPlan`].
    run_bytes: Vec<Option<u64>>,
    /// The run the latest plan's first run is.
    plan_start: u32,
    /// Overall phases seen in this run; a rip's last one writes the files.
    phases: u32,
    saving: bool,
    saving_since: Option<Instant>,
    started: Instant,
    run_started: Instant,
    /// How long the latest run took to start copying: MakeMKV reads the
    /// disc's layout again each time. Every run still to come costs as much.
    setup: Option<Duration>,
    /// Bytes copied so far, with when, over the last [`SPEED_WINDOW`].
    samples: VecDeque<(Instant, u64)>,
    bytes_done: Option<u64>,
    /// Bytes a second over the recent copying; kept between runs.
    rate: Option<f64>,
    task: String,
    phase_fraction: Option<f32>,
    last_sent: Option<Instant>,
    /// Titles copied and checked so far in this stage.
    titles_copied: u32,
    /// The run under way copies every title at once.
    copying_all: bool,
    /// The fraction last sent, for sending the figures again when only
    /// the trouble below has changed.
    fraction: Option<f32>,
    /// Times the drive had trouble reading the disc in this stage.
    read_errors: u32,
    /// The count of those last sent: a burst can outrun the gap between sends.
    errors_sent: u32,
    /// The run under way has not moved on for this long.
    no_progress: Option<Duration>,
}

impl<'a> Meter<'a> {
    fn new(engine: &'a Engine, job_id: &'a str, stage: Stage, runs: u32) -> Self {
        Self {
            engine,
            job_id,
            stage,
            runs: runs.max(1),
            run: 0,
            run_bytes: Vec::new(),
            plan_start: 0,
            phases: 0,
            saving: false,
            saving_since: None,
            started: Instant::now(),
            run_started: Instant::now(),
            setup: None,
            samples: VecDeque::new(),
            bytes_done: None,
            rate: None,
            task: String::new(),
            phase_fraction: None,
            last_sent: None,
            titles_copied: 0,
            copying_all: false,
            fraction: None,
            read_errors: 0,
            errors_sent: 0,
            no_progress: None,
        }
    }

    /// More runs to come, as announced by the pipeline.
    fn plan(&mut self, runs: &[Option<u64>]) {
        self.plan_start = self.run_bytes.len() as u32;
        self.run_bytes.extend_from_slice(runs);
        self.runs = (self.run_bytes.len() as u32).max(1);
    }

    fn start_run(&mut self, run: u32) {
        self.run = run;
        self.phases = 0;
        self.saving = false;
        self.phase_fraction = None;
        self.no_progress = None;
        self.run_started = Instant::now();
        // The pause while the next run reads the disc is not copying.
        self.samples.clear();
    }

    /// Total bytes the rip copies, if the scan gave every run's size.
    fn bytes_total(&self) -> Option<u64> {
        if self.run_bytes.len() != self.runs as usize {
            return None;
        }
        let total: u64 = self.run_bytes.iter().copied().sum::<Option<u64>>()?;
        (total > 0).then_some(total)
    }

    /// Bytes copied once the current run is `total` of the way through.
    fn bytes_at(&self, total: f32) -> Option<u64> {
        self.bytes_total()?;
        let run = self.run as usize;
        let before: u64 = self.run_bytes[..run.min(self.run_bytes.len())]
            .iter()
            .flatten()
            .sum();
        let this = self.run_bytes.get(run).copied().flatten().unwrap_or(0);
        Some(before + (f64::from(total) * this as f64) as u64)
    }

    fn note_copied(&mut self, bytes: u64) {
        let now = Instant::now();
        self.bytes_done = Some(bytes);
        self.samples.push_back((now, bytes));
        while self
            .samples
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_WINDOW)
        {
            self.samples.pop_front();
        }
        if let (Some((first_at, first)), Some((last_at, last))) =
            (self.samples.front(), self.samples.back())
        {
            let span = last_at.duration_since(*first_at);
            if span >= SPEED_MIN_SPAN && last >= first {
                self.rate = Some((last - first) as f64 / span.as_secs_f64());
            }
        }
    }

    fn event(&mut self, event: ProgressEvent) {
        match event {
            ProgressEvent::TotalTask { code, name } => {
                self.phases += 1;
                // The code is the reliable sign. Should MakeMKV ever change
                // it, fall back on position: find drives, open disc, save.
                let saving =
                    self.stage == Stage::Rip && (code == codes::SAVING_TO_MKV || self.phases >= 3);
                if saving && !self.saving {
                    self.setup = Some(self.run_started.elapsed());
                }
                self.saving = saving;
                if self.saving {
                    self.saving_since.get_or_insert_with(Instant::now);
                }
                self.task = name;
                self.phase_fraction = Some(0.0);
                self.send(None);
            }
            ProgressEvent::CurrentTask(name) => {
                if !self.saving {
                    self.task = name;
                }
                self.send_errors();
            }
            ProgressEvent::Progress { total, .. } => {
                let total = total.clamp(0.0, 1.0);
                self.phase_fraction = Some(total);
                // Only the saving phase measures the rip itself; the phases
                // before it each run 0 to 100% in a few seconds.
                let bytes = self.saving.then(|| self.bytes_at(total)).flatten();
                if let Some(bytes) = bytes {
                    self.note_copied(bytes);
                }
                if self.last_sent.is_some_and(|t| t.elapsed() < PROGRESS_GAP) {
                    return;
                }
                let fraction = self.saving.then(|| match (bytes, self.bytes_total()) {
                    (Some(done), Some(all)) => (done as f64 / all as f64) as f32,
                    _ => (self.run as f32 + total) / self.runs as f32,
                });
                self.send(fraction);
            }
            ProgressEvent::ReadError => {
                self.read_errors += 1;
                // Many can come at once; a count held back is sent with the
                // next figures, or with whatever MakeMKV says next.
                self.send_errors();
            }
            ProgressEvent::NoProgress(after) => {
                if self.no_progress != after {
                    self.no_progress = after;
                    self.send(self.fraction);
                }
            }
            ProgressEvent::Message(_) => {}
        }
    }

    /// Send a count of read errors not yet sent, unless something was sent
    /// only moments ago.
    fn send_errors(&mut self) {
        if self.read_errors != self.errors_sent
            && !self.last_sent.is_some_and(|t| t.elapsed() < PROGRESS_GAP)
        {
            self.send(self.fraction);
        }
    }

    /// What MakeMKV says it is doing before a whole-disc copy gets going
    /// (unlocking the disc, mostly).
    fn before_copying(&mut self, task: String) {
        if !self.saving && self.task != task {
            self.task = task;
            self.send(None);
        }
    }

    /// A whole-disc copy has put `done` bytes in its folder.
    fn backed_up(&mut self, done: u64) {
        if done == 0 {
            return;
        }
        if !self.saving {
            self.saving = true;
            self.setup = Some(self.run_started.elapsed());
            self.saving_since = Some(Instant::now());
        }
        self.note_copied(done);
        if self.last_sent.is_some_and(|t| t.elapsed() < PROGRESS_GAP) {
            return;
        }
        let fraction = self
            .bytes_total()
            .map(|all| (done as f64 / all as f64).min(1.0) as f32);
        self.send(fraction);
    }

    /// Progress of a copy into the library.
    /// A file being filed has `done` of its `total` bytes in the library.
    /// The bytes go out too, so the speed of a copy to another disk or a
    /// network share can be shown; a rename on the same disk sends none.
    ///
    /// `done` is how far the whole move has got, not bytes: the mover counts
    /// the copy as the first half of `total` and reading it back to check it
    /// as the second (see [`crate::library::mover::move_into_library`]). Each half passes over the
    /// whole file, so the bytes moved are twice `done`: that gives the speed,
    /// and the bytes in the library are those, up to the file's size.
    fn copied(&mut self, done: u64, total: u64) {
        if total == 0 || self.last_sent.is_some_and(|t| t.elapsed() < PROGRESS_GAP) {
            return;
        }
        self.saving_since.get_or_insert_with(Instant::now);
        self.note_copied(done.saturating_mul(2));
        self.bytes_done = Some(done.saturating_mul(2).min(total));
        self.send(Some(done as f32 / total as f32));
    }

    /// Time left from the recent speed: the bytes still to copy, plus the
    /// time each run still to come spends reading the disc first.
    fn time_left(&self) -> Option<u32> {
        let rate = self.rate.filter(|r| *r > 0.0)?;
        let left = self.bytes_total()?.saturating_sub(self.bytes_done?);
        let setup = self.setup?.as_secs_f64();
        let runs_after = self.runs.saturating_sub(self.run + 1);
        let this_setup = if self.saving {
            0.0
        } else {
            (setup - self.run_started.elapsed().as_secs_f64()).max(0.0)
        };
        let secs = left as f64 / rate + f64::from(runs_after) * setup + this_setup;
        Some(secs.round() as u32)
    }

    fn send(&mut self, fraction: Option<f32>) {
        self.last_sent = Some(Instant::now());
        self.fraction = fraction;
        self.errors_sent = self.read_errors;
        let eta_secs = self
            .time_left()
            .or_else(|| match (fraction, self.saving_since) {
                (Some(fraction), Some(since)) => eta(since.elapsed(), fraction),
                _ => None,
            });
        self.engine.emit(Event::Progress(Progress {
            job_id: self.job_id.to_owned(),
            stage: self.stage,
            task: self.task.clone(),
            fraction,
            title_index: self.run + 1,
            title_count: self.runs,
            eta_secs,
            elapsed_secs: self.started.elapsed().as_secs() as u32,
            active_secs: self
                .saving_since
                .map(|since| since.elapsed().as_secs() as u32),
            phase_fraction: self.phase_fraction,
            phase_number: self.phases,
            bytes_per_sec: self.rate.map(|r| r.round() as u64),
            bytes_done: self.bytes_done,
            bytes_total: self.bytes_total(),
            setup_secs: self
                .setup
                .map(|setup| setup.as_secs().try_into().unwrap_or(u32::MAX)),
            titles_copied: self.titles_copied,
            copying_all: self.copying_all,
            read_errors: self.read_errors,
            no_progress_secs: self
                .no_progress
                .map(|after| after.as_secs().try_into().unwrap_or(u32::MAX)),
        }));
    }
}

/// Time left, once there is enough history for the guess to mean something.
fn eta(elapsed: Duration, fraction: f32) -> Option<u32> {
    if fraction < 0.02 || elapsed < Duration::from_secs(15) {
        return None;
    }
    let total = elapsed.as_secs_f32() / fraction.min(1.0);
    Some((total - elapsed.as_secs_f32()).max(0.0).round() as u32)
}

/// Marks a drive free when its disc's task ends, however it ends, so a
/// panic cannot leave the drive busy for good. Only for the job it was made
/// for: by then the drive may already be reading the next disc.
struct ReleaseDrive {
    engine: Engine,
    drive: u32,
    job_id: String,
}

impl Drop for ReleaseDrive {
    fn drop(&mut self) {
        let mut shared = self.engine.lock();
        if shared
            .busy
            .get(&self.drive)
            .is_some_and(|(id, _)| *id == self.job_id)
        {
            shared.busy.remove(&self.drive);
            drop(shared);
            self.engine.inner.wake.notify_one();
        }
    }
}

/// Keeps open a film's offer of what else its disc holds (see
/// [`Engine::also_copy`]) while its disc's task may still copy more, and
/// closes it when that task leaves off, however it does.
struct Offer<'a> {
    engine: &'a Engine,
    job_id: &'a str,
}

impl<'a> Offer<'a> {
    /// `open` is whether there is anything to offer.
    fn open(engine: &'a Engine, job_id: &'a str, open: bool) -> Self {
        if open {
            engine.lock().offers.insert(job_id.to_owned());
        }
        Self { engine, job_id }
    }
}

impl Drop for Offer<'_> {
    fn drop(&mut self) {
        self.engine.lock().offers.remove(self.job_id);
    }
}

/// How much a drive's activity matters to someone glancing at the app:
/// lower first. The status shows the drive that matters most.
fn busyness(activity: &Activity) -> u8 {
    match activity {
        Activity::Working { .. } => 0,
        Activity::DiscLoading => 1,
        Activity::DiscFinished { .. } => 2,
        Activity::Trouble { .. } => 3,
        Activity::WaitingForDisc { .. } => 4,
        _ => 5,
    }
}

fn find_job<'a>(jobs: &'a mut [Job], id: &str) -> Result<&'a mut Job, CommandError> {
    jobs.iter_mut()
        .find(|job| job.id == id)
        .ok_or(CommandError::UnknownJob)
}

/// Jobs caught reading or identifying a disc by a crash or quit start again
/// from scratch; any files are removed. Rips are left for
/// [`Engine::pick_up_rips`], as MakeMKV may have finished them on its own.
fn interrupt_scans(jobs: &mut [Job], now: u64) -> bool {
    let mut changed = false;
    for job in jobs
        .iter_mut()
        .filter(|job| job.state.uses_drive() && job.state != JobState::Ripping)
    {
        remove_job_files(job);
        for title in &mut job.titles {
            title.file = None;
        }
        job.state = JobState::Interrupted;
        job.finished_at = Some(now);
        changed = true;
    }
    changed
}

/// Where a rip picked up after a restart goes next: on to filing when it was
/// identified (or named during the rip), otherwise to review. The reason for
/// review is worked out again from what the job recorded.
fn after_pick_up(job: &Job) -> (JobState, Option<ReviewReason>) {
    let identified = !job.titles.is_empty() && job.titles.iter().all(|t| t.target.is_some());
    let named = job.chosen_during_rip && job.choice.is_some() && can_choose_during_rip(job);
    if named {
        return (after_naming_during_rip(job), None);
    }
    // A person said while it copied that the match was wrong: as when the
    // rip finishes with the app open, it waits to be named.
    if job.doubted {
        let reason = if job.kind == Some(JobKind::Tv) {
            ReviewReason::Tv
        } else {
            ReviewReason::NotConfident
        };
        return (JobState::NeedsReview, Some(reason));
    }
    if identified {
        return (JobState::Moving, None);
    }
    let reason = match job.kind {
        Some(JobKind::Tv) => ReviewReason::Tv,
        Some(JobKind::Movie) if job.titles.len() > 1 => ReviewReason::SeveralFeatures,
        Some(JobKind::Movie) if job.candidates.is_empty() => ReviewReason::NoMatch,
        Some(JobKind::Movie) => ReviewReason::NotConfident,
        Some(JobKind::Unknown) | None => ReviewReason::UnknownKind,
    };
    (JobState::NeedsReview, Some(reason))
}

/// Settle what was asked of a film's disc beyond the film, once nothing
/// more will be copied from it: a title ticked and never started is on offer
/// as before, and one caught part-way was not copied.
fn withdraw_offer(job: &mut Job) {
    for item in &mut job.also_on_disc {
        item.state = match item.state {
            DiscItemState::Wanted => DiscItemState::Offered,
            DiscItemState::Copying => DiscItemState::Failed,
            settled => settled,
        };
    }
}

/// Title `id`'s file in a job's folder, when it is the only one there and
/// runs as long as the disc said: the check made after every rip, which a
/// file MakeMKV did not finish cannot pass.
fn complete_title(job_dir: &Path, id: u32, duration_secs: Option<u32>) -> Option<PathBuf> {
    let file = only_video_in(&job_dir.join(format!("t{id:02}")))?;
    check_running_time(&FileProbe, duration_secs, &file).ok()?;
    Some(file)
}

/// Delete title `id`'s folder from a job's folder with whatever a copy
/// that did not finish left in it. The job's other titles are not touched.
fn remove_title_folder(job_dir: &Path, id: u32) {
    let _ = fs::remove_dir_all(job_dir.join(format!("t{id:02}")));
}

/// The one video file MakeMKV wrote into a title's folder, if there is
/// exactly one.
fn only_video_in(dir: &Path) -> Option<PathBuf> {
    let mut videos = fs::read_dir(dir).ok()?.filter_map(|entry| {
        let path = entry.ok()?.path();
        let is_mkv = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mkv"));
        (is_mkv && path.is_file()).then_some(path)
    });
    let first = videos.next()?;
    videos.next().is_none().then_some(first)
}

/// Bytes written so far into a job's title folders.
fn staged_bytes(job_dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(job_dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| is_title_folder(&entry.path()))
        .filter_map(|entry| fs::read_dir(entry.path()).ok())
        .flatten()
        .filter_map(|file| file.ok()?.metadata().ok())
        .filter(fs::Metadata::is_file)
        .map(|m| m.len())
        .sum()
}

/// True for the folders a rip writes into: `t00`, `t01` and so on, one per
/// title, and [`pipeline::ALL_TITLES_DIR`] for a one-run rip.
fn is_title_folder(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str());
    name == Some(pipeline::ALL_TITLES_DIR)
        || name
            .and_then(|name| name.strip_prefix('t'))
            .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

/// Delete a job's files from staging: the files directly inside its own
/// folder and inside its per-title folders, then those folders if that leaves
/// them empty. Never goes deeper, and only ever touches a folder named after
/// the job.
fn remove_job_files(job: &Job) {
    let dir = &job.staging_dir;
    if dir.file_name().and_then(|n| n.to_str()) != Some(job.id.as_str()) {
        return;
    }
    let remove_files_in = |dir: &Path| {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                let _ = fs::remove_file(entry.path());
            }
        }
    };
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) && is_title_folder(&path) {
                remove_files_in(&path);
                let _ = fs::remove_dir(&path);
            }
        }
    }
    remove_files_in(dir);
    let _ = fs::remove_dir(dir);
}

/// Remove a job's staging folder once its files have been moved out: the
/// empty per-title folders, then the folder itself. `remove_dir` refuses a
/// folder with anything in it, so a file that is still there stays.
fn tidy_staging(dir: &Path) {
    // Kept only so the disc could be added to TheDiscDB from review.
    let _ = fs::remove_file(dir.join(SCAN_LOG_FILE));
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_title_folder(&path) {
                let _ = fs::remove_dir(path);
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

/// An id that sorts by time and reads as the disc: `1794864295-dvd-video`.
fn new_job_id(jobs: &[Job], label: &str, now: u64) -> String {
    let mut slug = String::new();
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_end_matches('-').chars().take(40).collect();
    let slug = if slug.is_empty() { "disc" } else { &slug };
    let base = format!("{now}-{slug}");
    let mut id = base.clone();
    let mut n = 1;
    while jobs.iter().any(|job| job.id == id) {
        n += 1;
        id = format!("{base}-{n}");
    }
    id
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn set_aside_note(path: &Path, problem: &str) -> String {
    match store::set_aside(path) {
        Ok(aside) => format!(
            "{problem}. It was kept as {} and a fresh one was started.",
            aside.display()
        ),
        Err(_) => format!("{problem}. A fresh one is in use for now."),
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[tokio::test]
    async fn filing_across_disks_sends_the_bytes_copied_and_the_speed() {
        let dir = TempDir::new().unwrap();
        let engine = Engine::open(AppPaths::in_dir(dir.path()), Options::default());
        let (_, mut events) = engine.subscribe();
        let mut meter = Meter::new(&engine, "job", Stage::Move, 1);
        meter.start_run(0);
        // As if the copy had begun 20 seconds ago.
        meter
            .samples
            .push_back((Instant::now() - Duration::from_secs(20), 0));
        // The mover counts copying as the first half and checking the copy
        // as the second: 20 MB of the 100 MB move is 40 MB copied.
        meter.copied(20_000_000, 100_000_000);

        let mut sent = None;
        while let Ok(event) = events.try_recv() {
            if let Event::Progress(progress) = event {
                sent = Some(progress);
            }
        }
        let sent = sent.expect("how far the filing has got is sent");
        assert_eq!(sent.stage, Stage::Move);
        assert_eq!(sent.fraction, Some(0.2));
        assert_eq!(sent.bytes_done, Some(40_000_000));
        let rate = sent.bytes_per_sec.expect("a speed");
        assert!(
            (1_990_000..=2_000_000).contains(&rate),
            "40 MB in about 20 seconds, not {rate}"
        );
    }

    fn listed(index: u32, device: Option<&str>) -> Drive {
        Drive {
            index,
            state: if device.is_some() {
                DriveState::Inserted
            } else {
                DriveState::EmptyOpen
            },
            state_code: 0,
            flags: 0,
            drive_name: format!("Drive {index}"),
            disc_name: String::new(),
            device: device.map(str::to_owned),
        }
    }

    fn in_system(id: &str, disc: Option<(&str, &str)>) -> OpticalDrive {
        OpticalDrive {
            id: id.to_owned(),
            disc: disc.map(|(id, device)| platform::OpticalDisc {
                id: id.to_owned(),
                device: device.to_owned(),
            }),
            loading: None,
        }
    }

    #[test]
    fn a_tv_disc_filed_whole_is_recorded_by_the_series_folder_it_went_into() {
        let filed = |label: &str, episodes: &[u32]| {
            let mut job = Job::new("job".into(), label.into(), PathBuf::from("/staging/job"), 1);
            job.state = JobState::Done;
            job.kind = Some(JobKind::Tv);
            job.titles = episodes
                .iter()
                .enumerate()
                .map(|(i, e)| RippedTitle {
                    replaces: None,
                    title_id: i as u32,
                    duration_secs: None,
                    size_bytes: None,
                    file: None,
                    target: Some(PathBuf::from(format!(
                        "/shows/Friends (1994) [tmdbid-100]/Season 02/Friends (1994) S02E{e:02}.mkv"
                    ))),
                })
                .collect();
            job
        };
        assert_eq!(
            whole_disc_of(&filed("FRIENDS_S2_D2", &[5, 6, 7, 8])),
            Some(WholeDisc {
                series_id: 100,
                season: 2,
                number: 2,
                last: 8,
            })
        );
        // No disc number, stopped with episodes missing, or not filed.
        assert_eq!(whole_disc_of(&filed("FRIENDS_S2", &[5, 6])), None);
        let mut partial = filed("FRIENDS_S2_D2", &[5, 6]);
        partial.missing = Some("You stopped the copy after 2 of 4 episodes.".into());
        assert_eq!(whole_disc_of(&partial), None);
        let mut waiting = filed("FRIENDS_S2_D2", &[5, 6]);
        waiting.state = JobState::NeedsReview;
        assert_eq!(whole_disc_of(&waiting), None);
    }

    #[test]
    fn drives_are_lined_up_by_the_disc_both_name() {
        let placed = |by_id: &BTreeMap<String, KnownDrive>, id: &str| {
            let known = &by_id[id];
            (known.index, known.disc.clone())
        };

        // One with a disc is known by it; the other can only be the other.
        let system = [
            in_system("a", None),
            in_system("b", Some(("disc-1", "/dev/disk6"))),
        ];
        let by_id = line_up(
            &system,
            &[listed(0, None), listed(1, Some("/dev/rdisk6"))],
            None,
        )
        .expect("both placed");
        assert_eq!(placed(&by_id, "a"), (0, None));
        assert_eq!(placed(&by_id, "b"), (1, Some("disc-1".to_owned())));
        assert_eq!(by_id["b"].name, "Drive 1");

        // Two empty drives cannot be told apart...
        let empty = [in_system("a", None), in_system("b", None)];
        let both_empty = [listed(0, None), listed(1, None)];
        assert_eq!(line_up(&empty, &both_empty, None), None);
        // ...unless they were lined up before.
        let before = KnownDrives {
            drives: String::new(),
            by_id,
        };
        let again = line_up(&empty, &both_empty, Some(&before)).expect("as before");
        assert_eq!(placed(&again, "a"), (0, None));
        assert_eq!(placed(&again, "b"), (1, None));

        // A single drive is itself, disc or no disc.
        let one = line_up(&[in_system("a", None)], &[listed(0, None)], None).expect("placed");
        assert_eq!(placed(&one, "a"), (0, None));

        // A listing that disagrees with the system is not guessed at.
        assert_eq!(line_up(&empty, &[listed(0, None)], None), None);
        let elsewhere = [
            in_system("a", Some(("disc-9", "/dev/disk9"))),
            in_system("b", None),
        ];
        assert_eq!(
            line_up(
                &elsewhere,
                &[listed(0, Some("/dev/rdisk5")), listed(1, None)],
                None
            ),
            None
        );
        // Nor is what was learnt before trusted over the disc in the drive.
        let swapped = [
            in_system("a", Some(("disc-2", "/dev/disk6"))),
            in_system("b", None),
        ];
        assert_eq!(
            line_up(
                &swapped,
                &[listed(0, None), listed(1, Some("/dev/rdisk6"))],
                Some(&before)
            ),
            None
        );
        // Nor a disc MakeMKV saw that the system has no record of: one of
        // the two is out of date.
        let gone = [in_system("a", None), in_system("b", None)];
        assert_eq!(
            line_up(
                &gone,
                &[listed(0, Some("/dev/rdisk5")), listed(1, None)],
                Some(&before)
            ),
            None
        );
    }

    #[test]
    fn pipeline_reasons_map_onto_the_job_lists_reasons() {
        use pipeline::ReviewReason as P;
        let map = |reason: P, generic: bool| review_reason(&reason, generic);
        assert_eq!(map(P::NoMatch, true), ReviewReason::GenericLabel);
        assert_eq!(map(P::NoMatch, false), ReviewReason::NoMatch);
        assert_eq!(map(P::NotConfident, false), ReviewReason::NotConfident);
        assert_eq!(
            map(P::AlternateVersions, false),
            ReviewReason::SeveralFeatures
        );
        assert_eq!(map(P::UnclearDisc, false), ReviewReason::UnknownKind);
        assert_eq!(
            map(P::TvUncertain { doubts: vec![] }, false),
            ReviewReason::Tv
        );
        assert_eq!(
            map(
                P::LookupFailed {
                    detail: "offline".into()
                },
                false
            ),
            ReviewReason::LookupFailed
        );
        assert_eq!(map(P::KeyRefused, false), ReviewReason::TmdbRefused);
        assert_eq!(
            map(P::DestinationExists { path: "/x".into() }, false),
            ReviewReason::Conflict
        );
    }

    #[test]
    fn job_ids_are_readable_and_unique() {
        let mut jobs = Vec::new();
        let first = new_job_id(&jobs, "BRIDGET_JONES_DIARY", 100);
        assert_eq!(first, "100-bridget-jones-diary");
        jobs.push(Job::new(first, String::new(), PathBuf::new(), 100));
        assert_eq!(
            new_job_id(&jobs, "BRIDGET_JONES_DIARY", 100),
            "100-bridget-jones-diary-2"
        );
        assert_eq!(new_job_id(&jobs, "", 100), "100-disc");
        assert_eq!(new_job_id(&jobs, "../..", 100), "100-disc");
    }

    #[test]
    fn eta_waits_for_enough_history() {
        assert_eq!(eta(Duration::from_secs(5), 0.5), None);
        assert_eq!(eta(Duration::from_secs(60), 0.01), None);
        assert_eq!(eta(Duration::from_secs(60), 0.25), Some(180));
        assert_eq!(eta(Duration::from_secs(60), 1.0), Some(0));
    }

    #[test]
    fn interrupted_jobs_lose_their_partial_files_and_nothing_else() {
        let dir = TempDir::new().unwrap();
        let staging = dir.path().join("staging");
        let job_dir = staging.join("5-disc");
        fs::create_dir_all(&job_dir).unwrap();
        fs::write(job_dir.join("title_t00.mkv"), b"partial").unwrap();
        let bystander = staging.join("keep.txt");
        fs::write(&bystander, b"not ours").unwrap();

        let mut scanning = Job::new("5-disc".into(), "DISC".into(), job_dir.clone(), 5);
        scanning.state = JobState::Scanning;
        let mut waiting = Job::new("4-disc".into(), "DISC".into(), staging.join("4-disc"), 4);
        waiting.state = JobState::NeedsReview;
        let mut ripping = Job::new("3-disc".into(), "DISC".into(), staging.join("3-disc"), 3);
        ripping.state = JobState::Ripping;
        let mut jobs = vec![scanning, waiting, ripping];

        assert!(interrupt_scans(&mut jobs, 9));

        assert_eq!(jobs[0].state, JobState::Interrupted);
        assert_eq!(jobs[0].finished_at, Some(9));
        assert!(!job_dir.exists());
        assert_eq!(jobs[1].state, JobState::NeedsReview, "left as it was");
        assert_eq!(
            jobs[2].state,
            JobState::Ripping,
            "left for the pick-up step"
        );
        assert!(bystander.exists());
        assert!(!interrupt_scans(&mut jobs, 10), "nothing left to interrupt");
    }

    #[test]
    fn job_files_are_only_removed_from_the_jobs_own_folder() {
        let dir = TempDir::new().unwrap();
        let elsewhere = dir.path().join("Movies");
        fs::create_dir_all(&elsewhere).unwrap();
        let film = elsewhere.join("film.mkv");
        fs::write(&film, b"precious").unwrap();

        // A job whose folder does not carry its own id is never cleaned.
        let job = Job::new("7-disc".into(), "DISC".into(), elsewhere, 7);
        remove_job_files(&job);
        assert!(film.exists());
    }

    /// Films queued to be filed, newest first, as the engine keeps them.
    fn queued_films(ids: &[&str]) -> Vec<Job> {
        ids.iter()
            .enumerate()
            .map(|(i, id)| {
                let mut job = Job::new((*id).into(), "DVD".into(), format!("/s/{id}").into(), 0);
                job.state = JobState::Moving;
                job.choice = Some(MovieChoice {
                    tmdb_id: 100 + i as u64,
                    title: (*id).into(),
                    year: None,
                    poster_path: None,
                });
                job
            })
            .collect()
    }

    /// An engine whose job list is `jobs`, as if saved last time.
    fn engine_with(dir: &Path, jobs: &[Job]) -> Engine {
        store::save(&dir.join("jobs.json"), jobs).unwrap();
        Engine::open(AppPaths::in_dir(dir), Options::default())
    }

    #[test]
    fn the_filing_queue_goes_in_its_own_order_and_passes_over_paused_rips() {
        let mut jobs = queued_films(&["3-c", "2-b", "1-a"]);
        assert_eq!(next_to_file(&jobs, &[]).as_deref(), Some("1-a"));
        // Paused, a rip is passed over.
        jobs[2].filing_paused = true;
        assert_eq!(next_to_file(&jobs, &[]).as_deref(), Some("2-b"));
        // Put first, a newer rip goes before the older ones.
        jobs[2].filing_paused = false;
        jobs[0].filing_order = -1;
        assert_eq!(next_to_file(&jobs, &[]).as_deref(), Some("3-c"));
        // Sent to the back, it goes last.
        jobs[0].filing_order = 1;
        assert_eq!(next_to_file(&jobs, &[]).as_deref(), Some("1-a"));
        assert_eq!(
            next_to_file(&jobs, &["1-a".into(), "2-b".into()]).as_deref(),
            Some("3-c")
        );
        // Still never two bound for the same place at once.
        jobs[0].choice.as_mut().unwrap().tmdb_id = 102;
        jobs[0].filing_order = -1;
        assert_eq!(next_to_file(&jobs, &["1-a".into()]).as_deref(), Some("2-b"));
    }

    #[tokio::test]
    async fn file_next_and_skip_move_a_rip_in_the_queue() {
        let dir = TempDir::new().unwrap();
        let engine = engine_with(dir.path(), &queued_films(&["3-c", "2-b", "1-a"]));
        let next = |under_way: &[&str]| {
            let under_way: Vec<String> = under_way.iter().map(|id| (*id).to_owned()).collect();
            next_to_file(&engine.lock().jobs, &under_way)
        };

        engine.file_next("3-c").unwrap();
        assert_eq!(next(&[]).as_deref(), Some("3-c"));
        engine.skip_filing("3-c").unwrap();
        assert_eq!(next(&[]).as_deref(), Some("1-a"));
        assert_eq!(next(&["1-a", "2-b"]).as_deref(), Some("3-c"));
        engine.skip_filing("1-a").unwrap();
        assert_eq!(next(&[]).as_deref(), Some("2-b"));

        // A rip being copied lets the next go first: its copy gives up for
        // now, keeping what it copied, and it is not left paused.
        assert_eq!(engine.claim_next_to_file(&[]).as_deref(), Some("2-b"));
        assert_eq!(engine.filing_halt("2-b"), Halt::Go);
        assert!(matches!(
            engine.file_next("2-b"),
            Err(CommandError::WrongState)
        ));
        engine.skip_filing("2-b").unwrap();
        assert_eq!(engine.filing_halt("2-b"), Halt::Pause);
        engine.filing_ended("2-b");
        assert_eq!(engine.filing_halt("2-b"), Halt::Go);
        assert!(!engine.job("2-b").unwrap().filing_paused);
        assert_eq!(next(&[]).as_deref(), Some("3-c"));

        // Only rips queued for the move.
        engine.update_job("1-a", |job| job.state = JobState::Done);
        for command in [
            Engine::file_next,
            Engine::skip_filing,
            Engine::pause_filing,
            Engine::resume_filing,
        ] {
            assert!(matches!(
                command(&engine, "1-a"),
                Err(CommandError::WrongState)
            ));
        }
    }

    #[tokio::test]
    async fn a_paused_rip_waits_until_resumed_and_keeps_its_place() {
        let dir = TempDir::new().unwrap();
        let engine = engine_with(dir.path(), &queued_films(&["2-b", "1-a"]));

        engine.pause_filing("1-a").unwrap();
        assert!(matches!(
            engine.pause_filing("1-a"),
            Err(CommandError::WrongState)
        ));
        assert!(matches!(
            engine.skip_filing("1-a"),
            Err(CommandError::WrongState)
        ));
        assert!(matches!(
            engine.resume_filing("2-b"),
            Err(CommandError::WrongState)
        ));
        assert_eq!(engine.filing_halt("1-a"), Halt::Pause);
        assert_eq!(engine.claim_next_to_file(&[]).as_deref(), Some("2-b"));
        assert_eq!(engine.claim_next_to_file(&["2-b".into()]), None);
        assert_eq!(engine.snapshot().status.filing_now, ["2-b"]);
        assert!(engine.is_moving());

        engine.resume_filing("1-a").unwrap();
        assert_eq!(engine.filing_halt("1-a"), Halt::Go);
        assert_eq!(
            engine.claim_next_to_file(&["2-b".into()]).as_deref(),
            Some("1-a")
        );
    }

    #[tokio::test]
    async fn pausing_all_filing_holds_copies_and_starts_none() {
        let dir = TempDir::new().unwrap();
        let engine = engine_with(dir.path(), &queued_films(&["2-b", "1-a"]));
        assert_eq!(engine.claim_next_to_file(&[]).as_deref(), Some("1-a"));

        engine.set_filing_paused(true);
        assert!(engine.snapshot().status.filing_paused);
        assert_eq!(engine.filing_halt("1-a"), Halt::Pause);
        assert_eq!(engine.claim_next_to_file(&["1-a".into()]), None);
        engine.filing_ended("1-a");
        assert_eq!(engine.claim_next_to_file(&[]), None);
        assert!(engine.is_filing());
        assert!(!engine.is_filing_unheld(), "nothing files until resumed");
        // Not left paused one by one.
        assert!(!engine.job("1-a").unwrap().filing_paused);

        engine.set_filing_paused(false);
        assert_eq!(engine.filing_halt("1-a"), Halt::Go);
        assert_eq!(engine.claim_next_to_file(&[]).as_deref(), Some("1-a"));
    }

    #[tokio::test]
    async fn pauses_and_the_queue_order_last_when_the_app_is_closed() {
        let dir = TempDir::new().unwrap();
        {
            let engine = engine_with(dir.path(), &queued_films(&["3-c", "2-b", "1-a"]));
            engine.pause_filing("1-a").unwrap();
            engine.file_next("3-c").unwrap();
            engine.set_filing_paused(true);
        }
        let engine = Engine::open(AppPaths::in_dir(dir.path()), Options::default());
        let status = engine.snapshot().status;
        assert!(status.filing_paused);
        assert!(status.filing_now.is_empty());
        assert!(engine.job("1-a").unwrap().filing_paused);
        assert_eq!(engine.claim_next_to_file(&[]), None);
        engine.set_filing_paused(false);
        assert_eq!(engine.claim_next_to_file(&[]).as_deref(), Some("3-c"));
        assert_eq!(
            engine.claim_next_to_file(&["3-c".into()]).as_deref(),
            Some("2-b")
        );
    }

    #[tokio::test]
    async fn a_half_made_copy_in_a_library_that_went_away_is_removed_once_it_is_back() {
        let dir = TempDir::new().unwrap();
        let library = dir.path().join("Films");
        let dest = library.join("A (2000)/A (2000).mkv");
        let mut jobs = queued_films(&["1-a"]);
        jobs[0].filing_into = Some(dest.clone());
        let engine = engine_with(dir.path(), &jobs);
        let part = partial_copy_for(&dest, "1-a");

        // The share is away: nothing can say whether a copy is there, so
        // where it was bound stays noted when its turn ends.
        assert_eq!(engine.claim_next_to_file(&[]).as_deref(), Some("1-a"));
        engine.update_job("1-a", |job| job.state = JobState::WaitingForLibrary);
        engine.filing_ended("1-a");
        assert_eq!(engine.job("1-a").unwrap().filing_into, Some(dest.clone()));

        // Discarded meanwhile, it is still noted until the folder is back.
        engine.update_job("1-a", |job| job.state = JobState::Discarded);
        engine.remove_left_copies().await;
        assert_eq!(engine.job("1-a").unwrap().filing_into, Some(dest.clone()));

        // Back, with the half-made copy in it: removed, and forgotten.
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&part, b"half").unwrap();
        engine.remove_left_copies().await;
        assert!(!part.exists());
        assert_eq!(engine.job("1-a").unwrap().filing_into, None);
    }

    #[tokio::test]
    async fn stopping_a_paused_rip_removes_its_half_made_copy() {
        let dir = TempDir::new().unwrap();
        let library = dir.path().join("Films");
        fs::create_dir_all(&library).unwrap();
        let dest = library.join("A (2000).mkv");
        let mut jobs = queued_films(&["2-b", "1-a"]);
        for job in &mut jobs {
            job.filing_into = Some(dest.clone());
        }
        jobs[1].filing_paused = true;
        let engine = engine_with(dir.path(), &jobs);
        let (part_a, part_b) = (
            partial_copy_for(&dest, "1-a"),
            partial_copy_for(&dest, "2-b"),
        );
        assert_ne!(part_a, part_b, "each rip has its own");

        // Paused with nothing copying it: removed at once, and the other
        // rip bound for the same file, being copied now, keeps its own.
        fs::write(&part_a, b"half").unwrap();
        fs::write(&part_b, b"half").unwrap();
        assert_eq!(engine.claim_next_to_file(&[]).as_deref(), Some("2-b"));
        engine.stop_filing("1-a").unwrap();
        assert!(!part_a.exists());
        assert!(part_b.exists(), "not pulled from under the other copy");
        let stopped = engine.job("1-a").unwrap();
        assert_eq!(stopped.state, JobState::FilingStopped);
        assert!(!stopped.filing_paused && stopped.filing_into.is_none());

        // Being copied: the copy removes it as it gives up, and whatever a
        // pause just before kept is removed once its turn is over.
        engine.stop_filing("2-b").unwrap();
        assert_eq!(engine.filing_halt("2-b"), Halt::Stop);
        assert!(part_b.exists(), "not pulled from under the copy");
        engine.filing_ended("2-b");
        assert!(!part_b.exists());
        assert!(engine.snapshot().status.filing_now.is_empty());
    }

    #[test]
    fn rips_are_filed_side_by_side_unless_they_are_bound_for_the_same_place() {
        let film = |id: &str, tmdb_id: u64, state: JobState| {
            let mut job = Job::new(id.into(), "DVD_VIDEO".into(), format!("/s/{id}").into(), 0);
            job.state = state;
            job.choice = Some(MovieChoice {
                tmdb_id,
                title: "A film".into(),
                year: None,
                poster_path: None,
            });
            job
        };
        let episodes = |id: &str, season: &str| {
            let mut job = film(id, 0, JobState::Moving);
            job.choice = None;
            job.titles = vec![RippedTitle {
                replaces: None,
                title_id: 0,
                duration_secs: None,
                size_bytes: None,
                file: Some(format!("/s/{id}/t00.mkv").into()),
                target: Some(format!("/shows/A Show/{season}/A Show S01E01.mkv").into()),
            }];
            job
        };
        // Newest first, as the engine keeps them.
        let jobs = vec![
            episodes("6-other-season", "Season 02"),
            episodes("5-same-season", "Season 01"),
            episodes("4-season", "Season 01"),
            film("3-part-two", 603, JobState::Moving),
            film("2-review", 11, JobState::NeedsReview),
            film("1-film", 603, JobState::Moving),
        ];
        let under = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();

        // The oldest goes first, and only what is queued for the move.
        assert_eq!(next_to_file(&jobs, &[]).as_deref(), Some("1-film"));
        // The same film's other disc waits its turn; another title does not.
        assert_eq!(
            next_to_file(&jobs, &under(&["1-film"])).as_deref(),
            Some("4-season")
        );
        // Nor do two discs of one season go at once, though another season may.
        assert_eq!(
            next_to_file(&jobs, &under(&["1-film", "4-season"])).as_deref(),
            Some("6-other-season")
        );
        assert_eq!(
            next_to_file(&jobs, &under(&["1-film", "4-season", "6-other-season"])),
            None
        );
        // Once the first disc is filed, its second can go.
        assert_eq!(
            next_to_file(&jobs, &under(&["4-season"])).as_deref(),
            Some("1-film")
        );
    }

    #[test]
    fn a_copy_is_sharper_only_when_both_pictures_are_known() {
        let copy = |height| CopyFacts {
            height,
            ..CopyFacts::default()
        };
        assert!(copy(Some(1080)).sharper_than(&copy(Some(576))));
        assert!(!copy(Some(576)).sharper_than(&copy(Some(576))));
        assert!(!copy(Some(576)).sharper_than(&copy(Some(1080))));
        assert!(!copy(Some(1080)).sharper_than(&copy(None)));
        assert!(!copy(None).sharper_than(&copy(Some(576))));
        assert_eq!(version_label(Some(1080)), "1080p");
    }

    #[test]
    fn only_a_film_the_app_matched_itself_can_be_doubted_and_only_while_it_rips() {
        let mut job = Job::new("1-x".into(), "THE_MATRIX".into(), "/s/1-x".into(), 0);
        job.kind = Some(JobKind::Movie);
        job.state = JobState::Ripping;
        // Nothing matched: there is nothing to doubt.
        assert!(!can_doubt_match(&job));

        job.choice = Some(MovieChoice {
            tmdb_id: 603,
            title: "The Matrix".into(),
            year: Some(1999),
            poster_path: None,
        });
        assert!(can_doubt_match(&job));

        // A person's own choice is changed by choosing again, not doubted.
        job.chosen_during_rip = true;
        assert!(!can_doubt_match(&job));
        job.chosen_during_rip = false;

        // A filed film is put right in the library.
        job.state = JobState::Done;
        assert!(!can_doubt_match(&job));
    }

    #[test]
    fn only_episodes_the_app_placed_itself_can_be_doubted_while_they_rip() {
        let title = |id: u32, target: Option<&str>| RippedTitle {
            replaces: None,
            title_id: id,
            duration_secs: Some(1800),
            size_bytes: None,
            file: None,
            target: target.map(PathBuf::from),
        };
        let mut job = Job::new("1-x".into(), "BLACKADDER".into(), "/s/1-x".into(), 0);
        job.kind = Some(JobKind::Tv);
        job.state = JobState::Ripping;
        // Not placed: it goes to review anyway, where it is numbered.
        job.titles = vec![title(0, None), title(1, None)];
        assert!(!can_doubt_match(&job));
        job.titles = vec![title(0, Some("/tv/S01E01.mkv")), title(1, None)];
        assert!(!can_doubt_match(&job));

        job.titles = vec![
            title(0, Some("/tv/S01E01.mkv")),
            title(1, Some("/tv/S01E02.mkv")),
        ];
        assert!(can_doubt_match(&job));

        // Named as a film while it copied: that is changed by naming again.
        job.choice = Some(MovieChoice {
            tmdb_id: 603,
            title: "The Matrix".into(),
            year: Some(1999),
            poster_path: None,
        });
        assert!(!can_doubt_match(&job));
        job.choice = None;
        job.state = JobState::Moving;
        assert!(!can_doubt_match(&job));
    }

    #[test]
    fn only_an_unsure_single_title_film_can_be_named_during_its_rip() {
        let title = |target: Option<&str>| RippedTitle {
            replaces: None,
            title_id: 0,
            duration_secs: Some(7793),
            size_bytes: None,
            file: None,
            target: target.map(PathBuf::from),
        };
        let mut job = Job::new("1-x".into(), "THE_MATRIX".into(), "/s/1-x".into(), 0);
        job.kind = Some(JobKind::Movie);
        job.titles = vec![title(None)];
        assert!(can_choose_during_rip(&job));

        // Already identified with confidence: it has somewhere to go.
        job.titles = vec![title(Some("/lib/The Matrix (1999)/The Matrix (1999).mkv"))];
        assert!(!can_choose_during_rip(&job));

        // Two feature-length titles: which one is the film is a question too.
        job.titles = vec![
            title(None),
            RippedTitle {
                replaces: None,
                title_id: 1,
                ..title(None)
            },
        ];
        assert!(!can_choose_during_rip(&job));

        // Episodes are not films.
        job.titles = vec![title(None)];
        job.kind = Some(JobKind::Tv);
        assert!(!can_choose_during_rip(&job));
    }

    #[test]
    fn a_disc_read_as_tv_becomes_the_film_named_during_its_rip() {
        let title = |title_id: u32, secs: u32, ripped: bool| RippedTitle {
            replaces: None,
            title_id,
            duration_secs: Some(secs),
            size_bytes: None,
            file: ripped.then(|| PathBuf::from(format!("/s/1-x/t{title_id:02}/title.mkv"))),
            target: None,
        };
        let matrix = MovieChoice {
            tmdb_id: 603,
            title: "The Matrix".into(),
            year: Some(1999),
            poster_path: None,
        };
        let mut job = Job::new("1-x".into(), "THE_MATRIX".into(), "/s/1-x".into(), 0);
        job.kind = Some(JobKind::Tv);
        job.state = JobState::Ripping;
        job.titles = vec![title(0, 1500, true), title(1, 8170, true)];
        assert!(can_say_film_during_rip(&job));
        assert!(!can_choose_during_rip(&job));

        // Nobody said it is a film: it stays as it was read.
        let before = job.clone();
        assert!(!film_said_during_rip(&mut job));
        assert_eq!(job, before);

        job.choice = Some(matrix.clone());
        job.chosen_during_rip = true;
        job.on_the_box = Some(OnTheBox {
            series_id: None,
            season: 1,
            disc: Some(1),
        });
        let mut film = job.clone();
        assert!(film_said_during_rip(&mut film));
        // The episode-length title is kept aside until the film is filed.
        assert_eq!(
            film.set_aside
                .iter()
                .map(|t| t.file.clone())
                .collect::<Vec<_>>(),
            [Some(PathBuf::from("/s/1-x/t00/title.mkv"))]
        );
        assert_eq!(film.kind, Some(JobKind::Movie));
        assert_eq!(film.main_title, Some(1));
        assert_eq!(film.titles.len(), 1);
        assert_eq!(film.choice, Some(matrix));
        assert_eq!(film.on_the_box, None);
        assert!(film.main_file().is_some());
        // And from there it goes where any film named during its rip goes.
        assert_eq!(after_pick_up(&film), (JobState::Moving, None));

        // The longest title did not come off the disc: what did is not
        // known to be the film, so the rip is left for review.
        job.titles = vec![title(0, 1500, true), title(1, 8170, false)];
        let before = job.clone();
        assert!(!film_said_during_rip(&mut job));
        assert_eq!(job, before);

        // The disc's film was not among the titles chosen: the longest of
        // its extras is not filed in its place.
        job.titles = vec![title(2, 2504, true), title(6, 2578, true)];
        job.left_behind_secs = left_behind_secs(2578, 8177);
        assert_eq!(job.left_behind_secs, Some(8177));
        let before = job.clone();
        assert!(!film_said_during_rip(&mut job));
        assert_eq!(job, before);
        // Nor is it placed as episodes with the series' other discs.
        job.state = JobState::NeedsReview;
        job.review = Some(ReviewReason::Tv);
        job.on_the_box = Some(OnTheBox {
            series_id: Some(1),
            season: 1,
            disc: Some(1),
        });
        assert!(!in_a_set(&job));
        job.chosen_during_rip = false;
        assert!(in_a_set(&job));
        job.chosen_during_rip = true;
        job.on_the_box = None;
        job.state = JobState::Ripping;
        job.review = None;
        job.left_behind_secs = None;
        assert!(film_said_during_rip(&mut job.clone()));

        // A title a little longer than those chosen is no film left behind,
        // nor is an episode set aside as an extra, short of a film's length.
        assert_eq!(left_behind_secs(2578, 2600), None);
        assert_eq!(left_behind_secs(2520, 3300), None);
        assert_eq!(left_behind_secs(2520, 3600), Some(3600));
        assert_eq!(left_behind_secs(6000, 7000), None);

        // Episodes that were placed before the rip are not in question.
        job.titles = vec![title(0, 1500, true)];
        job.titles[0].target = Some(PathBuf::from("/shows/S01E01.mkv"));
        assert!(!can_say_film_during_rip(&job));
        assert!(!film_said_during_rip(&mut job));
    }

    #[test]
    fn discs_joined_before_joins_were_recorded_are_marked_on_load() {
        let film = |id: &str, tmdb_id: u64, created: u64, note: Option<&str>| {
            let mut job = Job::new(id.into(), "FILM".into(), "/s".into(), created);
            job.state = JobState::Done;
            job.choice = Some(MovieChoice {
                tmdb_id,
                title: "Film".into(),
                year: Some(2000),
                poster_path: None,
            });
            job.note = note.map(str::to_owned);
            job
        };
        let mut jobs = vec![
            film("1-other", 8, 1, None),
            film("2-first", 7, 2, None),
            film(
                "3-second",
                7,
                3,
                Some("Joined onto the earlier disc of Film (2000)."),
            ),
            film(
                "4-onto-library",
                9,
                4,
                Some("Joined onto the end of the film already in the library."),
            ),
        ];
        mark_old_joins(&mut jobs);
        assert!(!jobs[0].joined && jobs[0].discs == 0);
        assert!(!jobs[1].joined);
        assert_eq!(jobs[1].discs, 2);
        assert!(jobs[2].joined);
        assert_eq!(jobs[2].joined_onto.as_deref(), Some("2-first"));
        assert!(jobs[3].joined);
        assert_eq!(jobs[3].joined_onto, None);
    }

    #[test]
    fn a_film_named_during_its_rip_is_filed_or_kept_for_its_next_disc() {
        let mut job = Job::new("1-x".into(), "FILM_D1".into(), "/s/1-x".into(), 0);
        job.kind = Some(JobKind::Movie);
        job.titles = vec![RippedTitle {
            replaces: None,
            title_id: 0,
            duration_secs: Some(3600),
            size_bytes: None,
            file: Some(PathBuf::from("/s/1-x/t00/title.mkv")),
            target: None,
        }];
        job.main_title = Some(0);
        job.choice = Some(MovieChoice {
            tmdb_id: 7,
            title: "Film".into(),
            year: Some(2000),
            poster_path: None,
        });
        job.chosen_during_rip = true;
        assert_eq!(after_pick_up(&job), (JobState::Moving, None));

        // The person said the film carries on onto another disc.
        job.keep_for_next_disc = true;
        assert_eq!(after_naming_during_rip(&job), JobState::AwaitingPart);
        assert_eq!(after_pick_up(&job), (JobState::AwaitingPart, None));
    }

    #[test]
    fn job_files_in_title_folders_are_removed_but_nothing_deeper() {
        let dir = TempDir::new().unwrap();
        let staging = dir.path().join("1794864295-dvd-video");
        for path in [
            "t00/film.mkv",
            "t01/extra.mkv",
            "loose.mkv",
            "keep/notes.txt",
        ] {
            let path = staging.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
        let job = Job::new(
            "1794864295-dvd-video".into(),
            "DVD_VIDEO".into(),
            staging.clone(),
            0,
        );

        remove_job_files(&job);

        assert!(!staging.join("t00").exists());
        assert!(!staging.join("t01").exists());
        assert!(!staging.join("loose.mkv").exists());
        assert!(
            staging.join("keep/notes.txt").exists(),
            "a folder the app did not make is left alone"
        );
    }

    #[test]
    fn staging_is_tidied_only_when_empty() {
        let dir = TempDir::new().unwrap();
        let emptied = dir.path().join("job-a");
        fs::create_dir_all(emptied.join("t00")).unwrap();
        fs::create_dir_all(emptied.join("t03")).unwrap();
        tidy_staging(&emptied);
        assert!(!emptied.exists());

        let in_use = dir.path().join("job-b");
        fs::create_dir_all(in_use.join("t00")).unwrap();
        fs::write(in_use.join("t00/still-here.mkv"), b"x").unwrap();
        tidy_staging(&in_use);
        assert!(in_use.join("t00/still-here.mkv").exists());

        assert!(is_title_folder(Path::new("/s/job/t00")));
        assert!(is_title_folder(Path::new("t12")));
        assert!(!is_title_folder(Path::new("t")));
        assert!(!is_title_folder(Path::new("t0a")));
        assert!(!is_title_folder(Path::new("tmp")));
    }

    #[cfg(unix)]
    mod with_a_fake_makemkv {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

        use super::*;
        use crate::identify::TvDoubt;
        use crate::identify::discdb::{
            DiscDbError, DiscRecord, ItemKind, MediaKind, RecordItem, RecordMedia, RecordTitle,
        };
        use crate::identify::testing::{Fake, FakeBoth, FakeTv};
        use crate::jobs::{DiscItem, DiscItemKind};

        const DRIVES_INSERTED: &str =
            include_str!("../../tests/fixtures/makemkv/drives-disc-inserted.txt");
        const DRIVES_TRAY_OPEN: &str =
            include_str!("../../tests/fixtures/makemkv/drives-tray-open.txt");
        const SCAN: &str = include_str!("../../tests/fixtures/makemkv/scan-dvd-video.txt");
        const RIP: &str = include_str!("../../tests/fixtures/makemkv/rip-one-title.txt");
        const TINY_MKV: &[u8] = include_bytes!("../../tests/fixtures/media/tiny.mkv");

        /// Stands in for `makemkvcon`: replays captured output and "rips" by
        /// copying a prepared file under the name the scan promised.
        ///
        /// Whatever title is asked for, it is the film (`film.mkv`, named as
        /// title 0) that comes out, unless the test left a `title-N.mkv`
        /// for title N: that title then comes out as that file under its
        /// own name. `hold-title-N` keeps title N's copy open until the
        /// file is taken away, and `fail-title-N` makes it fail; with
        /// `scratched` it says it can't read the disc all the while. With
        /// `unreadable-title-N` the disc cannot be opened for title N, as
        /// when it has gone bad. The titles asked for are listed in
        /// `ripped`, one run to a line. A run of every title (`all`) with
        /// an `all-titles` list copies each `title-N.mkv` it names in turn,
        /// holding at any with a `hold-title-N`.
        const SCRIPT: &str = r#"#!/bin/sh
dir="$(dirname "$0")"
mode=""
for arg in "$@"; do
  case "$arg" in info|mkv|backup) mode="$arg" ;; esac
  case "$arg" in disc:9999) ;; disc:*|file:*) echo "$mode ${arg%%:*}" >> "$dir/calls" ;; esac
  title="$last"
  last="$arg"
done
if [ "$mode" = "backup" ]; then
  mkdir -p "$last/VIDEO_TS"
  echo x > "$last/VIDEO_TS/VTS_01_1.VOB"
  echo 'MSG:5070,0,0,"Backup done","Backup done"'
elif [ "$mode" = "info" ]; then
  case "$last" in
    disc:9999) echo x >> "$dir/listings"; out="$(cat "$dir/drives.txt")"
      if [ -f "$dir/list-delay" ]; then
        printf '%s\n' "$out" > "$dir/listed"; sleep "$(cat "$dir/list-delay")"
      fi
      printf '%s\n' "$out" ;;
    *)
      if [ -f "$dir/scan-first.txt" ]; then
        cat "$dir/scan-first.txt"
        rm "$dir/scan-first.txt"
      else
        cat "$dir/scan.txt"
      fi ;;
  esac
else
  echo "$title" >> "$dir/ripped"
  if [ -f "$dir/open-delay" ]; then
    echo 'MSG:1005,0,1,"MakeMKV started","%1 started","MakeMKV"'
    sleep "$(cat "$dir/open-delay")"
  fi
  if [ -f "$dir/rip-delay" ]; then
    echo 'MSG:1005,0,1,"MakeMKV started","%1 started","MakeMKV"'
    echo 'PRGT:5024,0,"Saving to MKV file"'
    sleep "$(cat "$dir/rip-delay")"
  fi
  if [ "$title" = "all" ] && [ -f "$dir/all-titles" ]; then
    echo 'MSG:1005,0,1,"MakeMKV started","%1 started","MakeMKV"'
    echo 'PRGT:5024,0,"Saving to MKV file"'
    for n in $(cat "$dir/all-titles"); do
      while [ -f "$dir/hold-title-$n" ]; do sleep 0.02; done
      cp "$dir/title-$n.mkv" "$last/The Fisher King_t$(printf %02d "$n").mkv"
    done
    cat "$dir/rip.txt"
    exit 0
  fi
  if [ -f "$dir/hold-title-$title" ]; then
    echo 'MSG:1005,0,1,"MakeMKV started","%1 started","MakeMKV"'
    echo 'PRGT:5024,0,"Saving to MKV file"'
    n=0
    while [ -f "$dir/hold-title-$title" ]; do
      if [ -f "$dir/scratched" ]; then
        n=$((n+1))
        echo "MSG:2003,0,3,\"Error 'Scsi error - MEDIUM ERROR' occurred while reading '/VIDEO_TS/VTS_01_1.VOB' at offset '$n'\",\"x\",\"y\",\"z\",\"$n\""
      fi
      sleep 0.02
    done
  fi
  if [ -f "$dir/fail-title-$title" ]; then
    echo 'MSG:5003,0,2,"Failed to save title to file","Failed to save title %1 to file %2","0","x"'
    echo 'MSG:5037,260,2,"Copy complete. 0 titles saved, 1 failed.","Copy complete. %1 titles saved, %2 failed.","0","1"'
    exit 0
  fi
  if [ -f "$dir/unreadable-title-$title" ]; then
    echo 'MSG:5010,0,1,"Failed to open disc","Failed to open disc"'
    exit 0
  fi
  if [ -f "$dir/title-$title.mkv" ]; then
    cp "$dir/title-$title.mkv" "$last/The Fisher King_t$(printf %02d "$title").mkv"
  else
    cp "$dir/film.mkv" "$last/The Fisher King-A5_t00.mkv"
  fi
  cat "$dir/rip.txt"
fi
"#;

        /// The 3-second fixture with its header rewritten to claim `secs`.
        fn mkv_claiming(secs: u32) -> Vec<u8> {
            let mut bytes = TINY_MKV.to_vec();
            // Duration element: id 0x4489, 8-byte float, in milliseconds.
            let at = bytes
                .windows(3)
                .position(|w| w == [0x44, 0x89, 0x88])
                .expect("fixture has a duration");
            bytes[at + 3..at + 11].copy_from_slice(&(f64::from(secs) * 1000.0).to_be_bytes());
            bytes
        }

        struct FakeHost {
            tools: PathBuf,
            films: Vec<(u64, &'static str, u32, Option<u32>)>,
            /// The series TMDB knows.
            shows: fn() -> FakeTv,
            /// What TheDiscDB knows, for any fingerprint.
            record: Option<DiscRecord>,
            ejects: Arc<AtomicU32>,
            /// Stands for a `makemkvcon` left running by an earlier session.
            leftover: Arc<AtomicBool>,
            /// The tray says it opened but doesn't (a drive half-asleep).
            stuck_tray: Arc<AtomicBool>,
            /// A subtitle service, when the test has one.
            subtitles: Option<FakeSubtitles>,
        }

        /// A subtitle service that has every episode of any series, and
        /// discs whose titles say what their files name: a file holding
        /// `says 2 5` is season 2 episode 5.
        #[derive(Clone, Default)]
        struct FakeSubtitles {
            /// Every episode asked for, in order.
            asked: Arc<Mutex<Vec<(u32, u32)>>>,
            /// How many more may be fetched before the day's are spent.
            allowed: Option<Arc<AtomicU32>>,
        }

        /// What is said in an episode: words no other episode has.
        fn script(season: u32, episode: u32) -> Vec<String> {
            (0..40)
                .map(|line| {
                    (0..5)
                        .map(|word| format!("s{season}e{episode}w{}", line * 5 + word))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect()
        }

        impl DialogueSource for FakeSubtitles {
            fn allowance(&self) -> Option<Allowance> {
                self.allowed.as_ref().map(|allowed| Allowance {
                    remaining: allowed.load(Ordering::SeqCst),
                    resets_at: None,
                })
            }

            async fn episode(
                &self,
                _series: u64,
                season: u32,
                episode: u32,
                _language: &str,
            ) -> Result<Option<String>, DialogueError> {
                if let Some(allowed) = &self.allowed
                    && allowed
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                        .is_err()
                {
                    return Err(DialogueError::Spent(None));
                }
                self.asked.lock().unwrap().push((season, episode));
                let lines = script(season, episode);
                Ok(Some(
                    lines
                        .iter()
                        .enumerate()
                        .map(|(i, line)| {
                            format!("{}\n00:00:01,000 --> 00:00:02,000\n{line}\n\n", i + 1)
                        })
                        .collect(),
                ))
            }
        }

        /// TheDiscDB holding one record, whatever the fingerprint.
        struct FakeDiscs(Option<DiscRecord>);

        impl DiscDatabase for FakeDiscs {
            async fn lookup(&self, _hash: &str) -> Result<Option<DiscRecord>, DiscDbError> {
                Ok(self.0.clone())
            }
        }

        impl Host for FakeHost {
            type Meta = FakeBoth;
            type Discs = FakeDiscs;

            fn discdb(&self, settings: &Settings) -> Option<FakeDiscs> {
                settings.discdb.then(|| FakeDiscs(self.record.clone()))
            }

            fn metadata(&self, settings: &Settings) -> Result<FakeBoth, MetadataError> {
                // TMDB turns this key away, as it would one revoked.
                if settings.tmdb_credential.as_deref() == Some("refused-key") {
                    return Err(MetadataError::Unauthorized);
                }
                Ok(FakeBoth {
                    films: Fake::new(&self.films),
                    tv: (self.shows)(),
                })
            }

            async fn eject(&self, device: Option<&str>) -> Result<(), EjectError> {
                self.ejects.fetch_add(1, Ordering::SeqCst);
                // The screen locking just as the tray is asked, where a test
                // leaves `locks-on-eject`.
                if self.tools.join("locks-on-eject").exists() {
                    fs::write(self.tools.join("screen-locked"), "").unwrap();
                }
                // As macOS has it: with the screen locked the request is
                // taken and the disc stays where it is.
                let held = self.tools.join("screen-locked").exists();
                if !held && !self.stuck_tray.load(Ordering::SeqCst) {
                    fs::write(self.tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    let _ = fs::remove_file(self.tools.join("disc-mark"));
                    // Where a test has written the system's records of the
                    // drives, the disc leaves those too.
                    if let Some(drives) = system_drives(&self.tools) {
                        let emptied: Vec<OpticalDrive> = drives
                            .into_iter()
                            .map(|mut drive| {
                                let ours = drive.disc.as_ref().is_some_and(|disc| {
                                    device.is_none_or(|device| disc.device == device)
                                });
                                if ours {
                                    drive.disc = None;
                                }
                                drive
                            })
                            .collect();
                        show_system(&self.tools, &emptied);
                    }
                }
                Ok(())
            }

            async fn rip_running_into(&self, _dir: &Path) -> bool {
                self.leftover.load(Ordering::SeqCst)
            }

            /// Every folder's disk is taken as unplugged where a test leaves
            /// `disks-unplugged`, while the folders themselves can still be
            /// written to: only asking the host tells.
            async fn missing_volume(&self, dir: &Path) -> Option<PathBuf> {
                if self.tools.join("disks-unplugged").exists() {
                    return Some(PathBuf::from("/Volumes/rox-test-unplugged"));
                }
                crate::fsutil::missing_volume(dir)
            }

            fn dialogue(&self, _settings: &Settings) -> Option<impl DialogueSource> {
                self.subtitles.clone()
            }

            async fn spoken(
                &self,
                file: &Path,
                _language: &str,
            ) -> Result<Vec<String>, SpokenError> {
                let text = fs::read_to_string(file).unwrap_or_default();
                let mut parts = text.split_whitespace();
                match (parts.next(), parts.next(), parts.next()) {
                    (Some("says"), Some(season), Some(episode)) => {
                        Ok(script(season.parse().unwrap(), episode.parse().unwrap()))
                    }
                    _ => Err(SpokenError::Subtitles(
                        crate::media::subtitles::SubtitleError::NoSubtitles,
                    )),
                }
            }

            /// Whatever the test wrote in `disc-hash`; none without it.
            async fn disc_fingerprint(&self, _device: Option<&str>) -> Option<String> {
                fs::read_to_string(self.tools.join("disc-hash")).ok()
            }

            /// Whatever the test wrote in `disc-mark`; none without it.
            fn disc_mark(&self, _device: &str) -> Option<String> {
                fs::read_to_string(self.tools.join("disc-mark")).ok()
            }

            /// Whatever the test wrote in `optical-view`; none without it.
            async fn optical_view(&self) -> Option<String> {
                fs::read_to_string(self.tools.join("optical-view")).ok()
            }

            /// Whatever the test wrote with `show_system`; none without it.
            /// Each read is counted in `looks`.
            async fn optical_drives(&self) -> Option<Vec<OpticalDrive>> {
                let drives = system_drives(&self.tools)?;
                let mut looks = fs::read_to_string(self.tools.join("looks")).unwrap_or_default();
                looks.push_str("x\n");
                fs::write(self.tools.join("looks"), looks).unwrap();
                Some(drives)
            }

            /// From `labels`, a device and its disc's label to a line, `?`
            /// for a name that cannot be trusted; after `label-delay`
            /// milliseconds, where a test leaves that.
            async fn disc_label(&self, device: &str) -> DiscLabel {
                if let Ok(ms) = fs::read_to_string(self.tools.join("label-delay")) {
                    tokio::time::sleep(Duration::from_millis(ms.trim().parse().unwrap())).await;
                }
                let labels = fs::read_to_string(self.tools.join("labels")).unwrap_or_default();
                let label = labels.lines().find_map(|line| {
                    let (of, label) = line.split_once(' ')?;
                    (of == device).then_some(label)
                });
                match label {
                    None => DiscLabel::NotMounted,
                    Some("?") => DiscLabel::Doubtful,
                    Some(label) => DiscLabel::Named(label.to_owned()),
                }
            }

            /// Gone when the test left `disc-gone`; no telling otherwise.
            fn disc_present(&self, _device: &str) -> Option<bool> {
                self.tools.join("disc-gone").exists().then_some(false)
            }

            /// Locked while the test leaves `screen-locked` there.
            async fn screen_locked(&self) -> bool {
                self.tools.join("screen-locked").exists()
            }
        }

        /// Write the system's records of the drives for `FakeHost`: each
        /// drive with the disc in it, and the view that changes with them.
        fn show_system(tools: &Path, drives: &[OpticalDrive]) {
            let lines: String = drives
                .iter()
                .map(|drive| match (&drive.disc, &drive.loading) {
                    (Some(disc), _) => format!("{} {} {}\n", drive.id, disc.id, disc.device),
                    (None, Some(loading)) => format!("{} {loading} loading\n", drive.id),
                    (None, None) => format!("{}\n", drive.id),
                })
                .collect();
            let ids = |of: &dyn Fn(&OpticalDrive) -> Option<String>| {
                let ids: Vec<String> = drives.iter().filter_map(of).collect();
                ids.join(" ")
            };
            // As on macOS, a disc with no node yet is in the view already.
            let view = format!(
                "drives {}; discs {}",
                ids(&|drive| Some(drive.id.clone())),
                ids(&|drive| {
                    drive
                        .disc
                        .as_ref()
                        .map(|disc| disc.id.clone())
                        .or_else(|| drive.loading.clone())
                }),
            );
            // The view last: it is what says there is something new to read.
            fs::write(tools.join("optical-drives"), lines).unwrap();
            fs::write(tools.join("optical-view"), view).unwrap();
        }

        fn system_drives(tools: &Path) -> Option<Vec<OpticalDrive>> {
            let text = fs::read_to_string(tools.join("optical-drives")).ok()?;
            Some(
                text.lines()
                    .filter_map(|line| {
                        let mut parts = line.split_whitespace();
                        let id = parts.next()?.to_owned();
                        let (disc, loading) = match (parts.next(), parts.next()) {
                            (Some(disc), Some("loading")) => (None, Some(disc.to_owned())),
                            (Some(id), Some(device)) => (
                                Some(platform::OpticalDisc {
                                    id: id.to_owned(),
                                    device: device.to_owned(),
                                }),
                                None,
                            ),
                            _ => (None, None),
                        };
                        Some(OpticalDrive { id, disc, loading })
                    })
                    .collect(),
            )
        }

        /// A drive as the system's records have it, for `show_system`.
        fn system_drive(id: &str, disc: Option<(&str, &str)>) -> OpticalDrive {
            OpticalDrive {
                id: id.to_owned(),
                disc: disc.map(|(id, device)| platform::OpticalDisc {
                    id: id.to_owned(),
                    device: device.to_owned(),
                }),
                loading: None,
            }
        }

        struct Bench {
            _dir: TempDir,
            engine: Engine,
            movies: PathBuf,
            shows: PathBuf,
            staging: PathBuf,
            ejects: Arc<AtomicU32>,
            leftover: Arc<AtomicBool>,
            stuck_tray: Arc<AtomicBool>,
            events: broadcast::Receiver<Event>,
        }

        impl Bench {
            /// A disc is in the drive and the app is set up. `mark_library`
            /// decides whether the films folder is usable yet.
            fn start(films: &[(u64, &'static str, u32, Option<u32>)], mark_library: bool) -> Self {
                Self::start_with(films, mark_library, false, |_, _| Vec::new())
            }

            /// As `start`, with `before` run on the films and staging folders
            /// before the app opens; the jobs it returns are what the app
            /// finds from an earlier session. `leftover` says whether a
            /// `makemkvcon` from that session is still running.
            fn start_with(
                films: &[(u64, &'static str, u32, Option<u32>)],
                mark_library: bool,
                leftover: bool,
                before: impl FnOnce(&Path, &Path) -> Vec<Job>,
            ) -> Self {
                Self::start_in(films, mark_library, leftover, before, |_| {})
            }

            /// As `start_with`, with `tools` run on the fake MakeMKV's
            /// folder once its files are in place, to change what it says.
            fn start_in(
                films: &[(u64, &'static str, u32, Option<u32>)],
                mark_library: bool,
                leftover: bool,
                before: impl FnOnce(&Path, &Path) -> Vec<Job>,
                tools_setup: impl FnOnce(&Path),
            ) -> Self {
                let dir = TempDir::new().unwrap();
                let tools = dir.path().join("tools");
                let movies = dir.path().join("Movies");
                // Never the real shows folder, which the defaults point at.
                let shows = dir.path().join("Shows");
                let staging = dir.path().join("Staging");
                fs::create_dir_all(&tools).unwrap();
                fs::create_dir_all(&movies).unwrap();
                fs::create_dir_all(&shows).unwrap();
                if mark_library {
                    mark_library_root(&movies).unwrap();
                    mark_library_root(&shows).unwrap();
                }
                let earlier = before(&movies, &staging);

                let script = tools.join("makemkvcon");
                fs::write(&script, SCRIPT).unwrap();
                fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
                fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
                fs::write(tools.join("scan.txt"), SCAN).unwrap();
                fs::write(tools.join("rip.txt"), RIP).unwrap();
                // The scan fixture's feature runs 2:11:49.
                fs::write(tools.join("film.mkv"), mkv_claiming(7909)).unwrap();
                tools_setup(&tools);

                let paths = AppPaths::in_dir(&dir.path().join("config"));
                if !earlier.is_empty() {
                    fs::create_dir_all(paths.jobs.parent().unwrap()).unwrap();
                    store::save(&paths.jobs, &earlier).unwrap();
                }
                Settings {
                    movies_dir: movies.clone(),
                    shows_dir: shows.clone(),
                    // On a disk that is not plugged in, for a test leaving
                    // this file among the tools.
                    staging_dir: if tools.join("staging-unplugged").exists() {
                        unplugged().join("Staging")
                    } else {
                        staging.clone()
                    },
                    tmdb_credential: Some("test-key".into()),
                    makemkvcon_path: Some(script),
                    open_tray_when_idle: tools.join("invite").exists(),
                    setup_done: true,
                    // Asked for by a test leaving this file among the tools.
                    unlock_once: tools.join("unlock-once").exists(),
                    extras: tools.join("extras").exists(),
                    auto_eject: !tools.join("no-auto-eject").exists(),
                    ..Settings::default()
                }
                .save(&paths.settings)
                .unwrap();

                let quick = Duration::from_millis(20);
                let engine = Engine::open(
                    paths,
                    Options {
                        poll_interval: quick,
                        blocked_interval: quick,
                        library_retry: quick,
                        eject_retry: quick,
                        makemkv_settings_file: None,
                        read_disc_files: false,
                        keep_awake: false,
                        reconnect_shares: false,
                        // As the app has it, unless a test leaves this file
                        // among the tools: then a disc let go is forgotten at
                        // once, as when a listing has seen the drive empty.
                        let_go_grace: if tools.join("no-let-go-grace").exists() {
                            Duration::ZERO
                        } else {
                            LET_GO_GRACE
                        },
                        // Short, for a test leaving this file among the
                        // tools: its drive is stuck on a scratch.
                        no_progress_after: if tools.join("scratched").exists() {
                            Duration::from_millis(300)
                        } else {
                            makemkv::NO_PROGRESS
                        },
                    },
                );
                let (_, events) = engine.subscribe();
                let ejects = Arc::new(AtomicU32::new(0));
                let leftover = Arc::new(AtomicBool::new(leftover));
                let stuck_tray = Arc::new(AtomicBool::new(false));
                tokio::spawn({
                    let engine = engine.clone();
                    let host = FakeHost {
                        tools,
                        films: films.to_vec(),
                        shows: blackadder,
                        record: None,
                        ejects: ejects.clone(),
                        leftover: leftover.clone(),
                        stuck_tray: stuck_tray.clone(),
                        subtitles: None,
                    };
                    async move { engine.run(host).await }
                });
                Self {
                    _dir: dir,
                    engine,
                    movies,
                    shows,
                    staging,
                    ejects,
                    leftover,
                    stuck_tray,
                    events,
                }
            }

            /// Wait until the only job reaches `state`.
            async fn job_in(&self, state: JobState) -> Job {
                let wait = async {
                    loop {
                        let jobs = self.engine.snapshot().jobs;
                        if let Some(job) = jobs.first().filter(|job| job.state == state) {
                            return job.clone();
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                };
                tokio::time::timeout(Duration::from_secs(20), wait)
                    .await
                    .unwrap_or_else(|_| {
                        panic!(
                            "never reached {state:?}; jobs: {:#?}",
                            self.engine.snapshot().jobs
                        )
                    })
            }

            fn notices(&mut self) -> Vec<NoticeKind> {
                self.notices_in_full()
                    .into_iter()
                    .map(|notice| notice.kind)
                    .collect()
            }

            fn notices_in_full(&mut self) -> Vec<Notice> {
                let mut notices = Vec::new();
                while let Ok(event) = self.events.try_recv() {
                    if let Event::Notice(notice) = event {
                        notices.push(notice);
                    }
                }
                notices
            }
        }

        /// Blackadder as TMDB lists it: four series of six.
        fn blackadder() -> FakeTv {
            FakeTv::default()
                .series(7246, "Blackadder", 1983)
                .season(7246, 1, &[34, 34, 33, 34, 30, 31].map(Some))
                .season(7246, 2, &[30, 27, 30, 30, 29, 29].map(Some))
                .season(7246, 3, &[29, 29, 30, 27, 30, 30].map(Some))
                .season(7246, 4, &[29, 29, 29, 29, 28, 30].map(Some))
        }

        /// A film rip waiting in review, with one file in staging.
        fn film_in_review(staging: &Path, id: &str, contents: &Path) -> Job {
            let dir = staging.join(id);
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join("title_t00.mkv");
            fs::copy(contents, &file).unwrap();
            let mut job = Job::new(id.into(), "FILM".into(), dir, 1);
            job.state = JobState::NeedsReview;
            job.review = Some(ReviewReason::NotConfident);
            job.kind = Some(JobKind::Movie);
            job.main_title = Some(0);
            job.titles = vec![RippedTitle {
                replaces: None,
                title_id: 0,
                duration_secs: None,
                size_bytes: None,
                file: Some(file),
                target: None,
            }];
            job
        }

        fn film() -> MovieChoice {
            MovieChoice {
                tmdb_id: 7,
                title: "Film".into(),
                year: Some(2000),
                poster_path: None,
            }
        }

        fn job_named(bench: &Bench, id: &str) -> Job {
            let jobs = bench.engine.snapshot().jobs;
            jobs.into_iter().find(|job| job.id == id).unwrap()
        }

        #[tokio::test]
        async fn a_film_held_for_its_next_disc_stays_in_staging_until_asked_for() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    let contents = staging.join("contents");
                    fs::create_dir_all(staging).unwrap();
                    fs::write(&contents, "the first disc").unwrap();
                    vec![
                        film_in_review(staging, "2-next", &contents),
                        film_in_review(staging, "1-first", &contents),
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let filed = bench
                .movies
                .join("Film (2000) [tmdbid-7]/Film (2000) [tmdbid-7].mkv");

            bench
                .engine
                .hold_for_next_disc("1-first", 0, film())
                .unwrap();
            let held = job_named(&bench, "1-first");
            assert_eq!(held.state, JobState::AwaitingPart);
            assert!(held.main_file().unwrap().is_file());
            assert!(!filed.exists());

            // Another rip named as the same film is that film's next disc.
            assert!(!bench.engine.continues_a_held_film("2-next"));
            bench
                .engine
                .update_job("2-next", |job| job.choice = Some(film()));
            assert!(bench.engine.continues_a_held_film("2-next"));
            assert!(!bench.engine.continues_a_held_film("1-first"));

            // No next disc after all: it is filed as it is.
            bench.engine.retry_job("1-first").unwrap();
            let wait = async {
                while job_named(&bench, "1-first").state != JobState::Done {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap();
            assert_eq!(fs::read_to_string(&filed).unwrap(), "the first disc");
        }

        /// The whole of it with the real mkvmerge:
        /// `ROX_TEST_PARTS=/folder/with/part1.mkv+part2.mkv cargo test -p rox-core two_discs -- --ignored`
        #[tokio::test]
        #[ignore = "needs mkvmerge installed and ROX_TEST_PARTS naming a folder with part1.mkv and part2.mkv"]
        async fn two_discs_of_a_film_are_joined_in_staging_and_filed_once() {
            let parts = PathBuf::from(std::env::var_os("ROX_TEST_PARTS").expect("ROX_TEST_PARTS"));
            let lengths = [
                join::length_secs(&parts.join("part1.mkv")).unwrap(),
                join::length_secs(&parts.join("part2.mkv")).unwrap(),
            ];
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    vec![
                        film_in_review(staging, "2-next", &parts.join("part2.mkv")),
                        film_in_review(staging, "1-first", &parts.join("part1.mkv")),
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let filed = bench
                .movies
                .join("Film (2000) [tmdbid-7]/Film (2000) [tmdbid-7].mkv");

            bench
                .engine
                .hold_for_next_disc("1-first", 0, film())
                .unwrap();
            bench
                .engine
                .join_held("2-next", 0, "1-first", true)
                .unwrap();

            let next = job_named(&bench, "2-next");
            assert_eq!(next.state, JobState::Done);
            assert!(next.titles.iter().all(|t| t.file.is_none()));
            // Each disc says it was joined: the second onto the first.
            assert!(next.joined);
            assert_eq!(next.joined_onto.as_deref(), Some("1-first"));
            assert_eq!(job_named(&bench, "1-first").discs, 2);
            let wait = async {
                while job_named(&bench, "1-first").state != JobState::Done {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap();
            let joined = join::length_secs(&filed).unwrap();
            assert!(joined.abs_diff(lengths[0] + lengths[1]) <= 1);
            // Nothing is left behind in staging.
            assert!(!bench.staging.join("1-first/title_t00.mkv").exists());
            assert!(!bench.staging.join("2-next/title_t00.mkv").exists());
        }

        #[tokio::test]
        async fn joining_is_offered_only_for_a_film_with_its_own_name_in_the_way() {
            let rip = |staging: &Path, id: &str, review: ReviewReason, target: Option<PathBuf>| {
                let dir = staging.join(id);
                fs::create_dir_all(&dir).unwrap();
                let file = dir.join("title_t00.mkv");
                fs::write(&file, "the second disc").unwrap();
                let mut job = Job::new(id.into(), "FILM_D2".into(), dir, 1);
                job.state = JobState::NeedsReview;
                job.review = Some(review);
                job.kind = Some(JobKind::Movie);
                job.target = target;
                job.titles = vec![RippedTitle {
                    replaces: None,
                    title_id: 0,
                    duration_secs: Some(3600),
                    size_bytes: None,
                    file: Some(file),
                    target: None,
                }];
                job
            };
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |movies, staging| {
                    let film = movies.join("Film (2000)/Film (2000).mkv");
                    fs::create_dir_all(film.parent().unwrap()).unwrap();
                    fs::write(&film, "the first disc").unwrap();
                    vec![
                        rip(staging, "1-in-the-way", ReviewReason::Conflict, Some(film)),
                        rip(staging, "2-unnamed", ReviewReason::NotConfident, None),
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );

            // The rip's length is the disc's; the made-up film file has none.
            let offer = bench.engine.join_offer("1-in-the-way").unwrap();
            assert_eq!((offer.film_secs, offer.part_secs), (None, Some(3600)));
            assert!(bench.engine.join_offer("2-unnamed").is_none());
            assert!(matches!(
                bench.engine.joinable("2-unnamed"),
                Err(CommandError::WrongState)
            ));
            // Nothing asked for, nothing touched.
            assert!(!bench.engine.is_filing());
        }

        #[tokio::test]
        async fn a_film_with_another_copy_filed_replaces_it_or_goes_beside_it_as_asked() {
            const FILED: &str = "Film (2000) [tmdbid-7]/Film (2000) [tmdbid-7].mkv";
            const OTHER: &str = "Other (2001) [tmdbid-8]/Other (2001) [tmdbid-8].mkv";
            let rip = |staging: &Path, id: &str, film: (u64, &str, u32), in_the_way: PathBuf| {
                let dir = staging.join(id);
                fs::create_dir_all(&dir).unwrap();
                let file = dir.join("title_t00.mkv");
                fs::write(&file, format!("the blu-ray of {}", film.1)).unwrap();
                fs::create_dir_all(in_the_way.parent().unwrap()).unwrap();
                fs::write(&in_the_way, "the dvd").unwrap();
                let mut job = Job::new(id.into(), "FILM".into(), dir, 1);
                job.state = JobState::NeedsReview;
                job.review = Some(ReviewReason::Conflict);
                job.kind = Some(JobKind::Movie);
                job.main_title = Some(0);
                job.choice = Some(MovieChoice {
                    tmdb_id: film.0,
                    title: film.1.into(),
                    year: Some(film.2),
                    poster_path: None,
                });
                job.target = Some(in_the_way);
                job.titles = vec![RippedTitle {
                    replaces: None,
                    title_id: 0,
                    duration_secs: Some(7200),
                    size_bytes: None,
                    file: Some(file),
                    target: None,
                }];
                job
            };
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |movies, staging| {
                    vec![
                        rip(staging, "1-replace", (7, "Film", 2000), movies.join(FILED)),
                        rip(staging, "2-both", (8, "Other", 2001), movies.join(OTHER)),
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let movies = bench.engine.settings().movies_dir;
            let done = |id: &'static str| {
                let bench = &bench;
                async move {
                    let wait = async {
                        while job_named(bench, id).state != JobState::Done {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    };
                    tokio::time::timeout(Duration::from_secs(20), wait)
                        .await
                        .unwrap_or_else(|_| panic!("{:?}", job_named(bench, id)));
                    job_named(bench, id)
                }
            };

            // Both copies are described, for a person to choose between.
            let found = bench.engine.in_the_way("1-replace").unwrap();
            assert_eq!(found.path, movies.join(FILED));
            assert_eq!(found.filed.size_bytes, Some(7));
            // Taking an answer back is only for a disc still copying.
            assert!(matches!(
                bench.engine.set_if_filed("1-replace", None),
                Err(CommandError::WrongState)
            ));

            bench
                .engine
                .set_if_filed("1-replace", Some(IfFilmFiled::Replace))
                .unwrap();
            let job = done("1-replace").await;
            assert_eq!(
                fs::read_to_string(movies.join(FILED)).unwrap(),
                "the blu-ray of Film"
            );
            assert_eq!(job.target, Some(movies.join(FILED)));
            assert!(job.note.unwrap().starts_with("Put in the place"));
            // The old copy is gone, with nothing left where it was put aside.
            let left: Vec<_> = fs::read_dir(movies.join(FILED).parent().unwrap())
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name())
                .collect();
            assert_eq!(left.len(), 1, "{left:?}");

            bench
                .engine
                .set_if_filed("2-both", Some(IfFilmFiled::KeepBoth))
                .unwrap();
            let job = done("2-both").await;
            assert_eq!(fs::read_to_string(movies.join(OTHER)).unwrap(), "the dvd");
            let beside =
                movies.join("Other (2001) [tmdbid-8]/Other (2001) [tmdbid-8] - Other copy.mkv");
            assert_eq!(fs::read_to_string(&beside).unwrap(), "the blu-ray of Other");
            assert_eq!(job.target, Some(beside));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tv_disc_in_review_is_filed_when_looked_up_again() {
            let secs = [1808, 1603, 1801, 1792, 1750, 1754];
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    // Ripped by an older version that could not place it.
                    let dir = staging.join("1-black-adder-ii");
                    let mut job = Job::new(
                        "1-black-adder-ii".into(),
                        "BLACK_ADDER_II".into(),
                        dir.clone(),
                        1,
                    );
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::Tv);
                    job.kind = Some(JobKind::Tv);
                    job.main_title = None;
                    job.titles = secs
                        .iter()
                        .enumerate()
                        .map(|(i, secs)| {
                            let folder = dir.join(format!("t{i:02}"));
                            fs::create_dir_all(&folder).unwrap();
                            let file = folder.join(format!("title_t{i:02}.mkv"));
                            fs::write(&file, format!("episode {i}")).unwrap();
                            RippedTitle {
                                replaces: None,
                                title_id: i as u32,
                                duration_secs: Some(*secs),
                                size_bytes: None,
                                file: Some(file),
                                target: None,
                            }
                        })
                        .collect();
                    vec![job]
                },
                // No disc in the drive: this is only about the queue.
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = FakeHost {
                tools: PathBuf::new(),
                films: Vec::new(),
                shows: blackadder,
                record: None,
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            };

            let filed = bench
                .engine
                .identify_again(&host, "1-black-adder-ii")
                .await
                .unwrap();
            assert!(filed);
            let job = bench.job_in(JobState::Done).await;
            assert_eq!(job.tv.as_ref().and_then(|tv| tv.season), Some(2));
            let season = bench
                .shows
                .join("Blackadder (1983) [tmdbid-7246]/Season 02");
            for episode in 1..=6 {
                let file = season.join(format!("Blackadder (1983) S02E{episode:02}.mkv"));
                assert_eq!(
                    fs::read_to_string(&file).unwrap(),
                    format!("episode {}", episode - 1)
                );
            }
            bench.engine.shutdown();
        }

        /// Mr. Robot as TMDB lists it.
        fn mr_robot() -> FakeTv {
            FakeTv::default()
                .series(62560, "Mr. Robot", 2015)
                .season(
                    62560,
                    1,
                    &[65, 48, 46, 46, 45, 45, 45, 46, 45, 54].map(Some),
                )
                .season(
                    62560,
                    2,
                    &[41, 42, 64, 66, 52, 50, 49, 47, 49, 43, 48, 48].map(Some),
                )
                .season(
                    62560,
                    3,
                    &[54, 48, 50, 47, 45, 46, 48, 47, 49, 58].map(Some),
                )
                .season(
                    62560,
                    4,
                    &[61, 48, 48, 50, 50, 47, 57, 45, 47, 46, 53, 45, 51].map(Some),
                )
        }

        /// A disc of Mr. Robot waiting in review, labelled only `MR_ROBOT`,
        /// with a title of each given length. Each file holds its own name.
        fn mr_robot_disc(staging: &Path, id: &str, created_at: u64, secs: &[u32]) -> Job {
            let dir = staging.join(id);
            let mut job = Job::new(id.into(), "MR_ROBOT".into(), dir.clone(), created_at);
            job.state = JobState::NeedsReview;
            job.review = Some(ReviewReason::Tv);
            job.kind = Some(JobKind::Tv);
            job.disc_hash = Some(format!("hash of {id}"));
            job.tv = Some(TvIdentification {
                candidates: vec![crate::identify::SeriesCandidate {
                    series: SeriesSummary {
                        id: 62560,
                        name: "Mr. Robot".into(),
                        original_name: None,
                        year: Some(2015),
                        popularity: 50.0,
                        vote_count: 0,
                        poster_path: None,
                        original_language: Some("en".into()),
                    },
                    title_score: 1.0,
                }],
                season: None,
                assignments: Vec::new(),
                doubts: vec![TvDoubt::SeasonUnknown],
            });
            job.titles = secs
                .iter()
                .enumerate()
                .map(|(i, secs)| {
                    let folder = dir.join(format!("t{i:02}"));
                    fs::create_dir_all(&folder).unwrap();
                    let file = folder.join(format!("title_t{i:02}.mkv"));
                    fs::write(&file, format!("{id} title {i}")).unwrap();
                    RippedTitle {
                        replaces: None,
                        title_id: i as u32,
                        duration_secs: Some(*secs),
                        size_bytes: None,
                        file: Some(file),
                        target: None,
                    }
                })
                .collect();
            job
        }

        fn mr_robot_host() -> FakeHost {
            FakeHost {
                tools: PathBuf::new(),
                films: Vec::new(),
                shows: mr_robot,
                record: None,
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            }
        }

        /// What each filed episode of Mr. Robot's first season holds, once
        /// every job but those in `waiting` is done.
        async fn mr_robot_season_one(bench: &Bench, waiting: &[&str]) -> Vec<(u32, String)> {
            let all_filed = async {
                loop {
                    let jobs = bench.engine.snapshot().jobs;
                    if jobs.iter().all(|job| {
                        job.state == JobState::Done || waiting.contains(&job.id.as_str())
                    }) {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), all_filed)
                .await
                .unwrap_or_else(|_| panic!("not filed: {:#?}", bench.engine.snapshot().jobs));
            let season = bench
                .shows
                .join("Mr. Robot (2015) [tmdbid-62560]/Season 01");
            let mut episodes: Vec<(u32, String)> = fs::read_dir(season)
                .unwrap()
                .flatten()
                .map(|file| {
                    let name = file.file_name().to_string_lossy().into_owned();
                    let code = crate::library::find_episode_code(&name).unwrap();
                    assert_eq!(code.season, 1);
                    (code.episode, fs::read_to_string(file.path()).unwrap())
                })
                .collect();
            episodes.sort();
            episodes
        }

        // The three season 1 DVDs as read on a UK drive.
        const ROBOT_ONE: [u32; 3] = [3734, 2706, 2591];
        const ROBOT_TWO: [u32; 4] = [2590, 2572, 2562, 2582];
        const ROBOT_THREE: [u32; 3] = [2589, 2821, 3105];

        #[tokio::test]
        async fn discs_no_label_can_place_are_filed_together_when_they_fit_one_way() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    let mut again = mr_robot_disc(staging, "4-again", 4, &ROBOT_ONE);
                    again.disc_hash = Some("hash of 1-first".into());
                    vec![
                        // Ripped out of order, and the first disc twice.
                        mr_robot_disc(staging, "3-third", 1, &ROBOT_THREE),
                        mr_robot_disc(staging, "1-first", 2, &ROBOT_ONE),
                        mr_robot_disc(staging, "2-second", 3, &ROBOT_TWO),
                        again,
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = mr_robot_host();

            let filed = bench
                .engine
                .identify_again(&host, "2-second")
                .await
                .unwrap();
            assert!(filed);
            let episodes = mr_robot_season_one(&bench, &["4-again"]).await;
            let expected: Vec<(u32, String)> = [
                (1, "1-first title 0"),
                (2, "1-first title 1"),
                (3, "1-first title 2"),
                (4, "2-second title 0"),
                (5, "2-second title 1"),
                (6, "2-second title 2"),
                (7, "2-second title 3"),
                (8, "3-third title 0"),
                (9, "3-third title 1"),
                (10, "3-third title 2"),
            ]
            .map(|(n, holds)| (n, holds.to_owned()))
            .into();
            assert_eq!(episodes, expected);
            // The second copy of the first disc is left for a person.
            let again = bench.engine.job("4-again").unwrap();
            assert_eq!(again.state, JobState::NeedsReview);
            assert!(
                again
                    .titles
                    .iter()
                    .all(|t| t.file.as_ref().unwrap().exists())
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_stray_disc_in_review_does_not_stop_the_rest_of_its_set_filing() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    // Taken for Mr. Robot, but two 90-minute titles fit
                    // nowhere in it. An earlier try guessed episodes 4 and
                    // 5, which the rest of the set is about to fill.
                    let mut stray = mr_robot_disc(staging, "2-stray", 2, &[5400, 5400]);
                    let tv = stray.tv.as_mut().unwrap();
                    tv.season = Some(1);
                    tv.doubts = vec![TvDoubt::StartUnknown];
                    tv.assignments = [(0, 4), (1, 5)]
                        .map(|(title_id, episode)| crate::identify::EpisodeAssignment {
                            title_id,
                            episode,
                            last_episode: None,
                            episode_name: None,
                            runtime_delta_mins: None,
                        })
                        .into();
                    vec![
                        mr_robot_disc(staging, "1-first", 1, &ROBOT_ONE),
                        stray,
                        mr_robot_disc(staging, "3-second", 3, &ROBOT_TWO),
                        mr_robot_disc(staging, "4-third", 4, &ROBOT_THREE),
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = mr_robot_host();

            let filed = bench
                .engine
                .identify_again(&host, "3-second")
                .await
                .unwrap();
            assert!(filed);
            let episodes = mr_robot_season_one(&bench, &["2-stray"]).await;
            assert_eq!(
                episodes.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
                (1..=10).collect::<Vec<_>>()
            );
            assert_eq!(episodes[3], (4, "3-second title 0".to_owned()));
            // The stray is left in review, its files still in staging, and
            // no longer guessed to be episodes now in the library.
            let stray = bench.engine.job("2-stray").unwrap();
            assert_eq!(stray.state, JobState::NeedsReview);
            let tv = stray.tv.unwrap();
            assert!(tv.assignments.is_empty(), "{:?}", tv.assignments);
            assert!(!tv.doubts.is_empty());
            assert!(
                stray
                    .titles
                    .iter()
                    .all(|t| t.file.as_ref().unwrap().exists())
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn discs_that_fit_several_ways_wait_until_a_person_places_one() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    vec![
                        // The first disc without its long pilot.
                        mr_robot_disc(staging, "1-first", 1, &ROBOT_ONE[1..]),
                        mr_robot_disc(staging, "2-second", 2, &ROBOT_TWO),
                        mr_robot_disc(staging, "3-third", 3, &ROBOT_THREE),
                        // The first disc, ripped a second time.
                        {
                            let mut again =
                                mr_robot_disc(staging, "4-first-again", 4, &ROBOT_ONE[1..]);
                            again.disc_hash = Some("hash of 1-first".into());
                            again
                        },
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = mr_robot_host();

            let filed = bench.engine.identify_again(&host, "3-third").await.unwrap();
            assert!(!filed);
            // Nothing moved, and each disc now shows the closest fit.
            let guess = |id: &str| {
                let job = bench.engine.job(id).unwrap();
                assert_eq!(job.state, JobState::NeedsReview);
                let tv = job.tv.unwrap();
                assert!(!tv.doubts.is_empty());
                (
                    tv.season,
                    tv.assignments.iter().map(|a| a.episode).collect::<Vec<_>>(),
                )
            };
            assert_eq!(guess("1-first"), (Some(1), vec![2, 3]));
            assert_eq!(guess("2-second"), (Some(1), vec![4, 5, 6, 7]));
            assert_eq!(guess("3-third"), (Some(1), vec![8, 9, 10]));

            // Confirming one disc places the other two.
            let episodes = [(0, 2), (1, 3)].map(|(title_id, episode)| EpisodeAnswer {
                title_id,
                episode,
                last_episode: None,
            });
            bench
                .engine
                .resolve_review_tv(&host, "1-first", 62560, 1, &episodes, None)
                .await
                .unwrap();
            // The second rip of the first disc does not get in their way.
            let episodes = mr_robot_season_one(&bench, &["4-first-again"]).await;
            assert_eq!(
                episodes.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
                (2..=10).collect::<Vec<_>>()
            );
            assert_eq!(
                bench.engine.job("4-first-again").unwrap().state,
                JobState::NeedsReview
            );
            assert_eq!(episodes[2], (4, "2-second title 0".to_owned()));
            assert_eq!(episodes[8], (10, "3-third title 2".to_owned()));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_second_rip_keeps_or_replaces_episodes_already_filed_as_asked() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    // One disc ripped three times.
                    ["1-first", "2-again", "3-again"]
                        .iter()
                        .zip(1..)
                        .map(|(id, at)| {
                            let mut job = mr_robot_disc(staging, id, at, &ROBOT_ONE);
                            job.disc_hash = Some("hash of 1-first".into());
                            job
                        })
                        .collect()
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = mr_robot_host();
            let answer = |(title_id, episode)| EpisodeAnswer {
                title_id,
                episode,
                last_episode: None,
            };
            let all = [(0, 1), (1, 2), (2, 3)].map(answer);

            // The first rip went in without its pilot.
            bench
                .engine
                .resolve_review_tv(&host, "1-first", 62560, 1, &all[1..], None)
                .await
                .unwrap();
            let waiting = ["2-again", "3-again"];
            assert_eq!(mr_robot_season_one(&bench, &waiting).await.len(), 2);

            // Unasked, the second rip is not filed over them.
            let refused = bench
                .engine
                .resolve_review_tv(&host, "2-again", 62560, 1, &all, None)
                .await;
            assert!(matches!(refused, Err(CommandError::EpisodeFiled(2, _))));
            let there = bench
                .engine
                .episodes_already_filed(&host, 62560, 1, &all)
                .await
                .unwrap();
            assert_eq!(
                there
                    .iter()
                    .map(|e| (e.title_id, e.episode))
                    .collect::<Vec<_>>(),
                [(1, 2), (2, 3)]
            );

            // Keeping the library's: only the pilot is new.
            bench
                .engine
                .resolve_review_tv(&host, "2-again", 62560, 1, &all, Some(IfFiled::Keep))
                .await
                .unwrap();
            assert_eq!(
                mr_robot_season_one(&bench, &["3-again"]).await,
                [
                    (1, "2-again title 0".to_owned()),
                    (2, "1-first title 1".to_owned()),
                    (3, "1-first title 2".to_owned()),
                ]
            );
            assert!(!bench.staging.join("2-again").exists());

            // With all three there, keeping them leaves nothing to file.
            let nothing = bench
                .engine
                .resolve_review_tv(&host, "3-again", 62560, 1, &all, Some(IfFiled::Keep))
                .await;
            assert!(matches!(nothing, Err(CommandError::AllFiled)));
            assert_eq!(
                bench.engine.job("3-again").unwrap().state,
                JobState::NeedsReview
            );

            // Replacing them: one file an episode, each from the last rip.
            bench
                .engine
                .resolve_review_tv(&host, "3-again", 62560, 1, &all, Some(IfFiled::Replace))
                .await
                .unwrap();
            assert_eq!(
                mr_robot_season_one(&bench, &[]).await,
                [
                    (1, "3-again title 0".to_owned()),
                    (2, "3-again title 1".to_owned()),
                    (3, "3-again title 2".to_owned()),
                ]
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tv_rip_that_clashed_with_the_library_is_filed_as_episodes_when_told() {
            let season = |shows: &Path| shows.join("Mr. Robot (2015) [tmdbid-62560]/Season 01");
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |movies, staging| {
                    let shows = movies.with_file_name("Shows");
                    let shows = shows.as_path();
                    let first = mr_robot_disc(staging, "1-first", 1, &ROBOT_ONE);
                    // Filing went as far as its pilot, then found a
                    // different file where episode 2 goes.
                    let mut clash = mr_robot_disc(staging, "2-clash", 2, &ROBOT_ONE);
                    clash.review = Some(ReviewReason::Conflict);
                    let pilot = season(shows).join("Mr. Robot (2015) S01E01.mkv");
                    fs::create_dir_all(pilot.parent().unwrap()).unwrap();
                    fs::write(&pilot, "2-clash title 0").unwrap();
                    let _ = fs::remove_file(clash.titles[0].file.take().unwrap());
                    clash.titles[0].target = Some(pilot);
                    clash.target = Some(season(shows).join("Mr. Robot (2015) S01E02.mkv"));
                    // A film held by its own clash is not episodes.
                    let mut film = mr_robot_disc(staging, "3-film", 3, &ROBOT_ONE[..1]);
                    film.review = Some(ReviewReason::Conflict);
                    film.kind = Some(JobKind::Movie);
                    vec![first, clash, film]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = mr_robot_host();
            let answer = |(title_id, episode)| EpisodeAnswer {
                title_id,
                episode,
                last_episode: None,
            };
            let rest = [(1, 2), (2, 3)].map(answer);

            // Another rip of the disc puts episodes 2 and 3 in the way.
            bench
                .engine
                .resolve_review_tv(&host, "1-first", 62560, 1, &rest, None)
                .await
                .unwrap();
            mr_robot_season_one(&bench, &["2-clash", "3-film"]).await;

            // Unasked, nothing in the library is replaced.
            let refused = bench
                .engine
                .resolve_review_tv(&host, "2-clash", 62560, 1, &rest, None)
                .await;
            assert!(matches!(refused, Err(CommandError::EpisodeFiled(2, _))));
            assert_eq!(
                bench.engine.job("2-clash").unwrap().review,
                Some(ReviewReason::Conflict)
            );

            // Told to, this rip's copies take their place, and the pilot
            // it filed before the clash stays where it went.
            bench
                .engine
                .resolve_review_tv(&host, "2-clash", 62560, 1, &rest, Some(IfFiled::Replace))
                .await
                .unwrap();
            assert_eq!(
                mr_robot_season_one(&bench, &["3-film"]).await,
                [
                    (1, "2-clash title 0".to_owned()),
                    (2, "2-clash title 1".to_owned()),
                    (3, "2-clash title 2".to_owned()),
                ]
            );
            let filed = bench.engine.job("2-clash").unwrap();
            assert_eq!(filed.review, None);
            assert!(filed.titles.iter().any(|t| t.title_id == 0));

            let film = bench
                .engine
                .resolve_review_tv(&host, "3-film", 62560, 1, &[answer((0, 4))], None)
                .await;
            assert!(matches!(film, Err(CommandError::WrongState)));
            bench.engine.shutdown();
        }

        /// Make each title of a disc waiting in review say what one
        /// episode says, in the order given.
        fn disc_saying(job: &Job, episodes: &[(u32, u32)]) {
            for (title, (season, episode)) in job.titles.iter().zip(episodes) {
                fs::write(
                    title.file.as_ref().unwrap(),
                    format!("says {season} {episode}"),
                )
                .unwrap();
            }
        }

        #[tokio::test]
        async fn same_length_episodes_are_told_apart_by_what_is_said_when_asked() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    let middle = sitcom_disc(staging, "1-dvd-video", 1);
                    disc_saying(&middle, &(9..=16).map(|e| (2, e)).collect::<Vec<_>>());
                    let shuffled = sitcom_disc(staging, "2-dvd-video", 2);
                    disc_saying(
                        &shuffled,
                        &[1, 2, 3, 4, 6, 7, 8, 5].map(|episode| (1, episode)),
                    );
                    let silent = sitcom_disc(staging, "3-dvd-video", 3);
                    vec![middle, shuffled, silent]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let subtitles = FakeSubtitles {
                asked: Arc::default(),
                allowed: Some(Arc::new(AtomicU32::new(3))),
            };
            let host = FakeHost {
                shows: sitcom,
                subtitles: Some(subtitles.clone()),
                ..mr_robot_host()
            };
            let still_waiting = |id: &str| {
                assert_eq!(bench.engine.job(id).unwrap().state, JobState::NeedsReview);
            };
            let problem = |result: Result<(u32, u32, u32), CommandError>| match result {
                Err(CommandError::Subtitles(problem)) => problem,
                other => panic!("{other:?}"),
            };

            // Without a key for the service there is nothing to ask.
            let keyless = FakeHost {
                shows: sitcom,
                ..mr_robot_host()
            };
            assert!(matches!(
                bench
                    .engine
                    .place_by_subtitles(&keyless, "1-dvd-video", Some(500), Some(2))
                    .await,
                Err(CommandError::NoSubtitleKey)
            ));
            // Nothing was asked of the service until a person asked.
            assert!(subtitles.asked.lock().unwrap().is_empty());
            assert_eq!(bench.engine.subtitle_allowance(), None);

            // The day's downloads run out before the episode is found.
            let spent = problem(
                bench
                    .engine
                    .place_by_subtitles(&host, "1-dvd-video", Some(500), Some(2))
                    .await,
            );
            assert!(spent.contains("used up"), "{spent}");
            still_waiting("1-dvd-video");
            // What is left is remembered, to show before the next try.
            let left = bench.engine.subtitle_allowance().unwrap();
            assert_eq!(left.remaining, 0);
            assert!(left.resets_at.is_some());

            // The next day it carries on from where it stopped: the first
            // title is episode 9, and the last is checked to be episode 16.
            subtitles
                .allowed
                .as_ref()
                .unwrap()
                .store(100, Ordering::SeqCst);
            let (_, mut events) = bench.engine.subscribe();
            let placed = bench
                .engine
                .place_by_subtitles(&host, "1-dvd-video", Some(500), Some(2))
                .await
                .unwrap();
            assert_eq!(placed, (2, 9, 16));
            // What was read and how it compared is kept to look at later.
            let record: serde_json::Value = serde_json::from_slice(
                &fs::read(
                    bench
                        .engine
                        .paths()
                        .jobs
                        .with_file_name("subtitles")
                        .join("runs/1-dvd-video.json"),
                )
                .unwrap(),
            )
            .unwrap();
            assert_eq!(record["outcome"], "filed as season 2, episodes 9 to 16");
            assert_eq!(record["read"].as_array().unwrap().len(), 2);
            let compared = record["compared"].as_array().unwrap();
            assert_eq!(compared.len(), 10);
            assert_eq!(compared[0]["same"], false);
            assert_eq!(compared[8]["share"], 1.0);
            // Each step was told as it started.
            let mut steps = Vec::new();
            while let Ok(event) = events.try_recv() {
                if let Event::Subtitles(search) = event {
                    assert_eq!(search.job_id, "1-dvd-video");
                    steps.push(search.step);
                }
            }
            assert_eq!(steps.first(), Some(&SubtitleStep::Reading { title: 1 }));
            assert!(steps.contains(&SubtitleStep::Comparing {
                season: 2,
                episode: 9,
                checked: 9,
                of: 48,
            }));
            assert_eq!(
                steps[steps.len() - 3..],
                [
                    SubtitleStep::Reading { title: 8 },
                    SubtitleStep::Checking {
                        season: 2,
                        episode: 16
                    },
                    SubtitleStep::Filing {
                        season: 2,
                        first_episode: 9,
                        last_episode: 16
                    },
                ]
            );
            let mut expected: Vec<(u32, u32)> = (1..=9).map(|e| (2, e)).collect();
            expected.push((2, 16));
            assert_eq!(*subtitles.asked.lock().unwrap(), expected);
            assert_eq!(bench.engine.subtitle_allowance().unwrap().remaining, 93);
            assert_eq!(
                sitcom_season(&bench, 2, &["2-dvd-video", "3-dvd-video"]).await,
                (9..=16).collect::<Vec<_>>()
            );

            // A disc whose titles are not in episode order is left alone.
            let shuffled = problem(
                bench
                    .engine
                    .place_by_subtitles(&host, "2-dvd-video", Some(500), None)
                    .await,
            );
            assert!(shuffled.contains("not in order"), "{shuffled}");
            still_waiting("2-dvd-video");

            // And so is one with no subtitles to read.
            let silent = problem(
                bench
                    .engine
                    .place_by_subtitles(&host, "3-dvd-video", Some(500), None)
                    .await,
            );
            assert!(silent.contains("no DVD subtitles"), "{silent}");
            still_waiting("3-dvd-video");
            assert!(
                sitcom_season(&bench, 1, &["2-dvd-video", "3-dvd-video"])
                    .await
                    .is_empty()
            );
            bench.engine.shutdown();
        }

        /// A sitcom: two seasons of 24 episodes, every one 22 minutes.
        fn sitcom() -> FakeTv {
            FakeTv::default()
                .series(500, "Flatmates", 1994)
                .season(500, 1, &[Some(22); 24])
                .season(500, 2, &[Some(22); 24])
        }

        /// A disc of eight Flatmates episodes waiting in review under a
        /// label that says nothing, so the app has no idea what it is.
        fn sitcom_disc(staging: &Path, id: &str, created_at: u64) -> Job {
            let mut job = mr_robot_disc(staging, id, created_at, &[1270; 8]);
            job.label = "DVD_VIDEO".into();
            job.tv = None;
            job
        }

        /// The episode numbers filed in one season of Flatmates once every
        /// job but those in `waiting` is done.
        async fn sitcom_season(bench: &Bench, season: u32, waiting: &[&str]) -> Vec<u32> {
            let all_filed = async {
                loop {
                    let jobs = bench.engine.snapshot().jobs;
                    if jobs.iter().all(|job| {
                        job.state == JobState::Done || waiting.contains(&job.id.as_str())
                    }) {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), all_filed)
                .await
                .unwrap_or_else(|_| panic!("not filed: {:#?}", bench.engine.snapshot().jobs));
            let folder = bench
                .shows
                .join(format!("Flatmates (1994) [tmdbid-500]/Season {season:02}"));
            let mut episodes: Vec<u32> = fs::read_dir(folder)
                .map(|files| {
                    files
                        .flatten()
                        .map(|file| {
                            let name = file.file_name().to_string_lossy().into_owned();
                            crate::library::find_episode_code(&name).unwrap().episode
                        })
                        .collect()
                })
                .unwrap_or_default();
            episodes.sort_unstable();
            episodes
        }

        #[tokio::test]
        async fn the_season_and_disc_number_off_the_box_place_same_length_episodes() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    vec![
                        sitcom_disc(staging, "1-dvd-video", 1),
                        sitcom_disc(staging, "2-dvd-video", 2),
                        sitcom_disc(staging, "3-dvd-video", 3),
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = FakeHost {
                shows: sitcom,
                ..mr_robot_host()
            };
            let say = |id: &'static str, series_id, disc| {
                let (engine, host) = (bench.engine.clone(), &host);
                async move {
                    let said = OnTheBox {
                        series_id,
                        season: 2,
                        disc: Some(disc),
                    };
                    engine.say_what_the_box_says(host, id, said).await
                }
            };

            // With no idea of the series, the person has to choose one.
            assert!(matches!(
                say("2-dvd-video", None, 2).await,
                Err(CommandError::NoSeries)
            ));
            // Disc 2 with nothing before it cannot be placed: it waits,
            // with a guess.
            assert!(!say("2-dvd-video", Some(500), 2).await.unwrap());
            let waiting = bench.engine.job("2-dvd-video").unwrap();
            assert_eq!(waiting.state, JobState::NeedsReview);
            assert_eq!(
                waiting.tv.as_ref().and_then(|tv| tv.series()).map(|s| s.id),
                Some(500)
            );

            // Disc 1 starts the season, and disc 2 was waiting to follow it.
            assert!(say("1-dvd-video", Some(500), 1).await.unwrap());
            assert_eq!(
                sitcom_season(&bench, 2, &["3-dvd-video"]).await,
                (1..=16).collect::<Vec<_>>()
            );

            // Disc 3 comes later and carries on from what is in the library.
            assert!(say("3-dvd-video", Some(500), 3).await.unwrap());
            assert_eq!(
                sitcom_season(&bench, 2, &[]).await,
                (1..=24).collect::<Vec<_>>()
            );
            assert!(sitcom_season(&bench, 1, &[]).await.is_empty());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_later_disc_follows_the_library_only_when_its_disc_before_is_there() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    vec![
                        sitcom_disc(staging, "1-dvd-video", 1),
                        sitcom_disc(staging, "3-dvd-video", 2),
                    ]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = FakeHost {
                shows: sitcom,
                ..mr_robot_host()
            };
            let said = |disc| OnTheBox {
                series_id: Some(500),
                season: 2,
                disc: Some(disc),
            };
            assert!(
                bench
                    .engine
                    .say_what_the_box_says(&host, "1-dvd-video", said(1))
                    .await
                    .unwrap()
            );
            assert_eq!(
                sitcom_season(&bench, 2, &["3-dvd-video"]).await,
                (1..=8).collect::<Vec<_>>()
            );

            // Disc 2 was never ripped, so disc 3 cannot be put straight
            // after disc 1's episodes: it waits, with a guess.
            assert!(
                !bench
                    .engine
                    .say_what_the_box_says(&host, "3-dvd-video", said(3))
                    .await
                    .unwrap()
            );
            let waiting = bench.engine.job("3-dvd-video").unwrap();
            assert_eq!(waiting.state, JobState::NeedsReview);
            let tv = waiting.tv.unwrap();
            assert_eq!(tv.season, Some(2));
            assert!(!tv.assignments.is_empty());
            assert!(!tv.doubts.is_empty());
            assert_eq!(
                sitcom_season(&bench, 2, &["3-dvd-video"]).await,
                (1..=8).collect::<Vec<_>>()
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_stopped_with_episodes_missing_does_not_place_the_rest_of_its_set() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    // Disc 1 was stopped after 4 of its 6 episodes, and
                    // those 4 kept.
                    let mut partial = mr_robot_disc(staging, "1-partial", 1, &[1270; 4]);
                    partial.label = "DVD_VIDEO".into();
                    partial.tv = None;
                    partial.on_the_box = Some(OnTheBox {
                        series_id: Some(500),
                        season: 2,
                        disc: Some(1),
                    });
                    partial.missing = Some(
                        "You stopped the copy after 4 of 6 episodes. Not copied: title 4, title 5."
                            .into(),
                    );
                    vec![partial, sitcom_disc(staging, "2-dvd-video", 2)]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = FakeHost {
                shows: sitcom,
                ..mr_robot_host()
            };

            // Both numbered, but disc 2 does not start at episode 5.
            let said = OnTheBox {
                series_id: Some(500),
                season: 2,
                disc: Some(2),
            };
            assert!(
                !bench
                    .engine
                    .say_what_the_box_says(&host, "2-dvd-video", said)
                    .await
                    .unwrap()
            );
            for id in ["1-partial", "2-dvd-video"] {
                let job = bench.engine.job(id).unwrap();
                assert_eq!(job.state, JobState::NeedsReview, "{id}");
                assert!(job.titles.iter().all(|t| t.file.as_ref().unwrap().exists()));
            }
            let guess = bench.engine.job("2-dvd-video").unwrap().tv.unwrap();
            assert_eq!(guess.season, Some(2));
            assert!(!guess.assignments.is_empty());
            assert!(!guess.doubts.is_empty());

            // Placing the partial disc by hand files it, and still leaves
            // disc 2 for a person.
            let episodes = (0..4).map(|title_id| EpisodeAnswer {
                title_id,
                episode: title_id + 1,
                last_episode: None,
            });
            bench
                .engine
                .resolve_review_tv(
                    &host,
                    "1-partial",
                    500,
                    2,
                    &episodes.collect::<Vec<_>>(),
                    None,
                )
                .await
                .unwrap();
            assert_eq!(
                sitcom_season(&bench, 2, &["2-dvd-video"]).await,
                [1, 2, 3, 4]
            );
            assert_eq!(
                bench.engine.job("2-dvd-video").unwrap().state,
                JobState::NeedsReview
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tv_disc_in_review_is_filed_as_the_episodes_a_person_gives() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    let dir = staging.join("1-dvd-video");
                    let mut job =
                        Job::new("1-dvd-video".into(), "DVD_VIDEO".into(), dir.clone(), 1);
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::Tv);
                    job.kind = Some(JobKind::Tv);
                    job.main_title = None;
                    job.titles = (0..3u32)
                        .map(|i| {
                            let folder = dir.join(format!("t{i:02}"));
                            fs::create_dir_all(&folder).unwrap();
                            let file = folder.join(format!("title_t{i:02}.mkv"));
                            fs::write(&file, format!("title {i}")).unwrap();
                            RippedTitle {
                                replaces: None,
                                title_id: i,
                                duration_secs: Some(1800),
                                size_bytes: None,
                                file: Some(file),
                                target: None,
                            }
                        })
                        .collect();
                    vec![job]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = FakeHost {
                tools: PathBuf::new(),
                films: Vec::new(),
                shows: blackadder,
                record: None,
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            };
            let answer = |title_id, episode| EpisodeAnswer {
                title_id,
                episode,
                last_episode: None,
            };
            let give = |episodes: Vec<EpisodeAnswer>| {
                let (engine, host) = (bench.engine.clone(), &host);
                async move {
                    engine
                        .resolve_review_tv(host, "1-dvd-video", 7246, 2, &episodes, None)
                        .await
                }
            };

            // Nothing is changed by an answer that cannot be carried out.
            assert!(matches!(
                give(Vec::new()).await,
                Err(CommandError::NoEpisodes)
            ));
            assert!(matches!(
                give(vec![answer(0, 4), answer(1, 4)]).await,
                Err(CommandError::SameEpisode(4))
            ));
            assert!(matches!(
                give(vec![answer(0, 40)]).await,
                Err(CommandError::NoSuchEpisode(2, 40))
            ));
            assert!(matches!(
                give(vec![answer(9, 4)]).await,
                Err(CommandError::UnknownTitle)
            ));
            let staged = bench.engine.job("1-dvd-video").unwrap();
            assert_eq!(staged.state, JobState::NeedsReview);
            assert!(
                staged
                    .titles
                    .iter()
                    .all(|t| t.file.as_ref().unwrap().exists())
            );

            // The first and last titles are episodes 4 and 5; the middle one is not an episode.
            let middle = staged.titles[1].file.clone().unwrap();
            give(vec![answer(0, 4), answer(2, 5)]).await.unwrap();
            let job = bench.job_in(JobState::Done).await;
            assert_eq!(job.kind, Some(JobKind::Tv));
            assert!(!middle.exists());
            let season = bench
                .shows
                .join("Blackadder (1983) [tmdbid-7246]/Season 02");
            let mut filed: Vec<(String, String)> = fs::read_dir(&season)
                .unwrap()
                .flatten()
                .map(|entry| {
                    (
                        entry.file_name().to_string_lossy().into_owned(),
                        fs::read_to_string(entry.path()).unwrap(),
                    )
                })
                .collect();
            filed.sort();
            assert_eq!(filed.len(), 2);
            assert!(filed[0].0.starts_with("Blackadder (1983) S02E04"));
            assert_eq!(filed[0].1, "title 0");
            assert!(filed[1].0.starts_with("Blackadder (1983) S02E05"));
            assert_eq!(filed[1].1, "title 2");
            bench.engine.shutdown();
        }

        /// A film's rip waiting in review for `reason`, as made from the
        /// scan fixture's disc under the label `label`.
        fn film_waiting(staging: &Path, label: &str, reason: ReviewReason) -> Job {
            let id = format!("1-{}", label.to_lowercase().replace('_', "-"));
            let dir = staging.join(&id);
            let file = dir.join("t00/title_t00.mkv");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, b"the film").unwrap();
            let mut job = Job::new(id, label.into(), dir, 1);
            job.state = JobState::NeedsReview;
            job.review = Some(reason);
            job.kind = Some(JobKind::Movie);
            job.main_title = Some(0);
            job.titles = vec![RippedTitle {
                replaces: None,
                title_id: 0,
                duration_secs: Some(7909),
                size_bytes: None,
                file: Some(file),
                target: None,
            }];
            job
        }

        /// Wait until the status says `refused` of the TMDB key.
        async fn key_refused_is(bench: &Bench, refused: bool) {
            let wait = async {
                while bench.engine.snapshot().status.tmdb_key_refused != refused {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("the status never changed");
        }

        /// TMDB as a test asks it directly, knowing `films` and Blackadder.
        fn tmdb_knowing(films: &[(u64, &'static str, u32, Option<u32>)]) -> FakeHost {
            FakeHost {
                tools: PathBuf::new(),
                films: films.to_vec(),
                shows: blackadder,
                record: None,
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            }
        }

        /// A bench with no disc in the drive and one rip of The Fisher King
        /// waiting for `reason`.
        fn fisher_king_waiting(reason: ReviewReason) -> Bench {
            Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, staging| vec![film_waiting(staging, "THE_FISHER_KING", reason)],
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            )
        }

        #[tokio::test]
        async fn a_refused_key_is_noted_and_its_rips_are_looked_up_again_with_a_new_one() {
            let bench = fisher_king_waiting(ReviewReason::LookupFailed);
            let host = tmdb_knowing(&[FISHER_KING]);
            assert!(!bench.engine.snapshot().status.tmdb_key_refused);

            // A key TMDB turns away: the rips are tried with it, and refused.
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("refused-key".into()))
                .unwrap();
            assert!(matches!(
                bench.engine.identify_all_again(&host).await,
                Err(CommandError::TmdbRefused)
            ));
            key_refused_is(&bench, true).await;
            let job = bench.engine.snapshot().jobs[0].clone();
            assert_eq!(job.state, JobState::NeedsReview);
            assert_eq!(job.review, Some(ReviewReason::TmdbRefused));

            // Another key, which TMDB accepted when checked before it was
            // saved: the refusal is over and the rip is filed.
            bench.engine.tmdb_key_tested("good-key");
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("good-key".into()))
                .unwrap();
            assert!(!bench.engine.snapshot().status.tmdb_key_refused);
            bench.job_in(JobState::Done).await;
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_key_saved_without_being_checked_leaves_the_refused_rips_as_they_are() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            assert!(bench.engine.snapshot().status.tmdb_key_refused);

            // Saved as "check later", with TMDB out of reach.
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("new-key".into()))
                .unwrap();
            let status = bench.engine.snapshot().status;
            assert!(!status.tmdb_key_refused, "the new key was never refused");
            assert!(status.tmdb_key_unchecked);
            // Nothing is looked up by itself: the rip still waits as refused.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let job = bench.engine.snapshot().jobs[0].clone();
            assert_eq!(job.state, JobState::NeedsReview);
            assert_eq!(job.review, Some(ReviewReason::TmdbRefused));

            // Once TMDB answers with it, the new key is known to work.
            let host = tmdb_knowing(&[FISHER_KING]);
            let done = bench.engine.identify_all_again(&host).await.unwrap();
            assert_eq!(done.filed, 1);
            assert!(!bench.engine.snapshot().status.tmdb_key_unchecked);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn checking_the_saved_key_again_looks_up_what_it_was_refused_for() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            assert!(bench.engine.snapshot().status.tmdb_key_refused);
            // The key saved is checked again, as it is, and TMDB takes it:
            // saving it would change nothing.
            bench.engine.tmdb_key_tested(" test-key ");
            assert!(!bench.engine.snapshot().status.tmdb_key_refused);
            bench.job_in(JobState::Done).await;
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn checking_the_saved_key_and_being_refused_says_so() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            // Saved as "check later": not yet known to be refused.
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("refused-key".into()))
                .unwrap();
            assert!(bench.engine.snapshot().status.tmdb_key_unchecked);
            // "Check it now", and TMDB turns it away.
            let host = tmdb_knowing(&[FISHER_KING]);
            assert_eq!(
                bench.engine.check_tmdb_key(&host, "refused-key").await,
                Err(MetadataError::Unauthorized)
            );
            let status = bench.engine.snapshot().status;
            assert!(status.tmdb_key_refused);
            assert!(!status.tmdb_key_unchecked);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn checking_the_saved_key_and_being_accepted_looks_up_what_was_refused() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("new-key".into()))
                .unwrap();
            assert!(bench.engine.snapshot().status.tmdb_key_unchecked);
            let host = tmdb_knowing(&[FISHER_KING]);
            bench
                .engine
                .check_tmdb_key(&host, " new-key ")
                .await
                .unwrap();
            let status = bench.engine.snapshot().status;
            assert!(!status.tmdb_key_refused);
            assert!(!status.tmdb_key_unchecked);
            bench.job_in(JobState::Done).await;
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn checking_a_key_not_saved_and_being_refused_says_nothing_of_the_saved_one() {
            let bench = fisher_king_waiting(ReviewReason::LookupFailed);
            let host = tmdb_knowing(&[FISHER_KING]);
            assert_eq!(
                bench.engine.check_tmdb_key(&host, "refused-key").await,
                Err(MetadataError::Unauthorized)
            );
            assert!(!bench.engine.snapshot().status.tmdb_key_refused);
            bench.engine.shutdown();
        }

        /// The engine as the app would open it again on the bench's files.
        fn reopened(bench: &Bench) -> Engine {
            Engine::open(
                bench.engine.paths().clone(),
                bench.engine.inner.options.clone(),
            )
        }

        #[tokio::test]
        async fn a_removed_key_is_not_said_to_be_refused_after_a_restart() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = None)
                .unwrap();
            bench.engine.shutdown();
            let status = reopened(&bench).snapshot().status;
            assert!(!status.tmdb_key_refused);
            assert!(!status.tmdb_key_unchecked);
        }

        #[tokio::test]
        async fn a_new_key_not_yet_checked_is_still_unchecked_after_a_restart() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("new-key".into()))
                .unwrap();
            bench.engine.shutdown();
            let status = reopened(&bench).snapshot().status;
            assert!(!status.tmdb_key_refused, "the new key was never refused");
            assert!(status.tmdb_key_unchecked);
        }

        #[tokio::test]
        async fn checking_another_key_says_nothing_of_the_one_saved() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            bench.engine.tmdb_key_tested("another-key");
            assert!(bench.engine.snapshot().status.tmdb_key_refused);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn removing_the_key_takes_the_refusal_with_it() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            assert!(bench.engine.snapshot().status.tmdb_key_refused);
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = None)
                .unwrap();
            let status = bench.engine.snapshot().status;
            assert!(!status.tmdb_key_refused);
            assert!(!status.tmdb_key_unchecked);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn an_answer_only_speaks_for_the_key_it_was_asked_with() {
            let bench = fisher_king_waiting(ReviewReason::TmdbRefused);
            let host = tmdb_knowing(&[FISHER_KING]);
            let settings = bench.engine.settings();
            let old = bench.engine.tmdb(&host, &settings).unwrap();
            let old_refused = bench
                .engine
                .tmdb(
                    &host,
                    &Settings {
                        tmdb_credential: Some("other-key".into()),
                        ..settings.clone()
                    },
                )
                .unwrap();

            // A new key, not checked. A rip still asking with the old key
            // that TMDB now answers says nothing of the new one.
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("new-key".into()))
                .unwrap();
            old.search_movies("The Fisher King", None).await.unwrap();
            let status = bench.engine.snapshot().status;
            assert!(status.tmdb_key_unchecked);
            assert!(!status.tmdb_key_refused);
            // Nor does a refusal of a key no longer saved.
            let _ = old_refused.note::<()>(Err(MetadataError::Unauthorized));
            assert!(!bench.engine.snapshot().status.tmdb_key_refused);

            // An answer to the key saved does: it works.
            let new = bench.engine.tmdb(&host, &bench.engine.settings()).unwrap();
            new.search_movies("The Fisher King", None).await.unwrap();
            assert!(!bench.engine.snapshot().status.tmdb_key_unchecked);
            bench.job_in(JobState::Done).await;
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_search_refused_says_so_and_a_later_answer_with_the_same_key_clears_it() {
            let bench = fisher_king_waiting(ReviewReason::NotConfident);
            let host = tmdb_knowing(&[FISHER_KING]);
            let tmdb = bench.engine.tmdb(&host, &bench.engine.settings()).unwrap();
            // As a search in Needs review or Organise would be refused.
            let _ = tmdb.note::<()>(Err(MetadataError::Unauthorized));
            assert!(bench.engine.snapshot().status.tmdb_key_refused);
            // Out of reach says nothing either way.
            let _ = tmdb.note::<()>(Err(MetadataError::Network("down".into())));
            assert!(bench.engine.snapshot().status.tmdb_key_refused);
            // The same key answered after all: TMDB takes it.
            tmdb.search_movies("The Fisher King", None).await.unwrap();
            assert!(!bench.engine.snapshot().status.tmdb_key_refused);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_later_disc_answered_with_the_saved_key_lifts_the_refusal() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, staging| {
                    vec![film_waiting(
                        staging,
                        "NOTHING_LIKE_IT",
                        ReviewReason::TmdbRefused,
                    )]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            assert!(bench.engine.snapshot().status.tmdb_key_refused);
            fs::write(bench.tools().join("drives.txt"), DRIVES_INSERTED).unwrap();
            key_refused_is(&bench, false).await;
            // The rip refused before is looked up again, and TMDB answers.
            let wait = async {
                while bench.engine.job("1-nothing-like-it").unwrap().review
                    != Some(ReviewReason::NoMatch)
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("never looked up again");
            bench.engine.shutdown();
        }

        /// Blackadder II as ripped, waiting in review for `reason`.
        fn blackadder_waiting(staging: &Path, reason: ReviewReason) -> Job {
            let secs = [1808, 1603, 1801, 1792, 1750, 1754];
            let dir = staging.join("1-black-adder-ii");
            let mut job = Job::new(
                "1-black-adder-ii".into(),
                "BLACK_ADDER_II".into(),
                dir.clone(),
                1,
            );
            job.state = JobState::NeedsReview;
            job.review = Some(reason);
            job.kind = Some(JobKind::Tv);
            job.titles = secs
                .iter()
                .enumerate()
                .map(|(i, secs)| {
                    let folder = dir.join(format!("t{i:02}"));
                    fs::create_dir_all(&folder).unwrap();
                    let file = folder.join(format!("title_t{i:02}.mkv"));
                    fs::write(&file, format!("episode {i}")).unwrap();
                    RippedTitle {
                        replaces: None,
                        title_id: i as u32,
                        duration_secs: Some(*secs),
                        size_bytes: None,
                        file: Some(file),
                        target: None,
                    }
                })
                .collect();
            job
        }

        #[tokio::test]
        async fn a_tv_rip_refused_its_lookup_is_filed_when_looked_up_again() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| vec![blackadder_waiting(staging, ReviewReason::TmdbRefused)],
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let done = bench
                .engine
                .identify_all_again(&tmdb_knowing(&[]))
                .await
                .unwrap();
            assert_eq!(done.filed, 1, "{done:?}");
            bench.job_in(JobState::Done).await;
            let episode = bench
                .shows
                .join("Blackadder (1983) [tmdbid-7246]/Season 02/Blackadder (1983) S02E01.mkv");
            assert_eq!(fs::read_to_string(episode).unwrap(), "episode 0");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tv_rip_numbered_off_the_box_is_looked_up_by_its_series_again() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    let mut job = blackadder_waiting(staging, ReviewReason::LookupFailed);
                    job.on_the_box = Some(OnTheBox {
                        series_id: Some(7246),
                        season: 3,
                        disc: Some(2),
                    });
                    vec![job]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let done = bench
                .engine
                .identify_all_again(&tmdb_knowing(&[]))
                .await
                .unwrap();
            assert_eq!(done.filed + done.waiting, 1, "{done:?}");
            assert_eq!(done.left + done.missed, 0, "{done:?}");
            // TMDB was asked: it no longer waits for a lookup.
            let job = bench.engine.job("1-black-adder-ii").unwrap();
            assert_ne!(job.review, Some(ReviewReason::LookupFailed));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_that_cannot_be_looked_up_by_itself_is_counted_as_left() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, staging| {
                    let mut unknown =
                        film_waiting(staging, "THE_FISHER_KING", ReviewReason::LookupFailed);
                    unknown.kind = Some(JobKind::Unknown);
                    let mut gone =
                        film_waiting(staging, "NOTHING_LIKE_IT", ReviewReason::LookupFailed);
                    // Its file was deleted.
                    gone.titles[0].file = None;
                    vec![unknown, gone]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let done = bench
                .engine
                .identify_all_again(&tmdb_knowing(&[FISHER_KING]))
                .await
                .unwrap();
            assert_eq!(
                done,
                LookedUpAgain {
                    filed: 0,
                    waiting: 0,
                    missed: 0,
                    left: 2,
                    ..LookedUpAgain::default()
                }
            );
            for job in bench.engine.snapshot().jobs {
                assert_eq!(job.review, Some(ReviewReason::LookupFailed), "{}", job.id);
            }
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_looked_up_but_not_filed_is_counted_with_what_went_wrong() {
            let bench = fisher_king_waiting(ReviewReason::LookupFailed);
            let id = bench.engine.snapshot().jobs[0].id.clone();
            // Being joined onto a film as TMDB answers, so it can't be filed.
            bench.engine.lock().joining.insert(id.clone());
            let done = bench
                .engine
                .identify_all_again(&tmdb_knowing(&[FISHER_KING]))
                .await
                .unwrap();
            assert_eq!(done.unfinished, 1, "{done:?}");
            assert_eq!(
                done.first_error.as_deref(),
                Some(CommandError::Joining.to_string().as_str())
            );
            assert_eq!(done.filed + done.waiting + done.missed + done.left, 0);
            assert_eq!(bench.engine.job(&id).unwrap().state, JobState::NeedsReview);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn nothing_waiting_for_a_lookup_comes_to_nothing() {
            let bench = fisher_king_waiting(ReviewReason::NotConfident);
            let done = bench
                .engine
                .identify_all_again(&tmdb_knowing(&[FISHER_KING]))
                .await
                .unwrap();
            assert_eq!(done, LookedUpAgain::default());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_ripped_with_a_refused_key_says_so() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            bench
                .engine
                .change_settings(|s| s.tmdb_credential = Some("refused-key".into()))
                .unwrap();
            fs::write(bench.tools().join("drives.txt"), DRIVES_INSERTED).unwrap();
            let job = bench.job_in(JobState::NeedsReview).await;
            assert_eq!(job.review, Some(ReviewReason::TmdbRefused));
            key_refused_is(&bench, true).await;
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_refused_key_is_still_said_after_a_restart() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, staging| {
                    vec![film_waiting(
                        staging,
                        "THE_FISHER_KING",
                        ReviewReason::TmdbRefused,
                    )]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            assert!(bench.engine.snapshot().status.tmdb_key_refused);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_looked_up_again_takes_the_reason_tmdbs_answer_gives() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    vec![film_waiting(
                        staging,
                        "NOTHING_LIKE_IT",
                        ReviewReason::TmdbRefused,
                    )]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = FakeHost {
                tools: PathBuf::new(),
                films: Vec::new(),
                shows: FakeTv::default,
                record: None,
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            };
            let done = bench.engine.identify_all_again(&host).await.unwrap();
            assert_eq!(
                done,
                LookedUpAgain {
                    filed: 0,
                    waiting: 1,
                    missed: 0,
                    left: 0,
                    ..LookedUpAgain::default()
                }
            );
            let job = bench.engine.snapshot().jobs[0].clone();
            assert_eq!(job.state, JobState::NeedsReview);
            // TMDB answered, with nothing under the name.
            assert_eq!(job.review, Some(ReviewReason::NoMatch));
            assert!(!bench.engine.snapshot().status.tmdb_key_refused);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn looking_up_again_leaves_a_disc_still_in_doubt_in_review() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, staging| {
                    let dir = staging.join("1-mystery");
                    let mut job =
                        Job::new("1-mystery".into(), "MYSTERY_SHOW".into(), dir.clone(), 1);
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::Tv);
                    job.kind = Some(JobKind::Tv);
                    let folder = dir.join("t00");
                    fs::create_dir_all(&folder).unwrap();
                    let file = folder.join("title_t00.mkv");
                    fs::write(&file, b"x").unwrap();
                    job.titles = vec![RippedTitle {
                        replaces: None,
                        title_id: 0,
                        duration_secs: Some(1800),
                        size_bytes: None,
                        file: Some(file),
                        target: None,
                    }];
                    vec![job]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let host = FakeHost {
                tools: PathBuf::new(),
                films: Vec::new(),
                shows: blackadder,
                record: None,
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            };
            assert!(
                !bench
                    .engine
                    .identify_again(&host, "1-mystery")
                    .await
                    .unwrap()
            );
            let job = bench.engine.snapshot().jobs[0].clone();
            assert_eq!(job.state, JobState::NeedsReview);
            assert!(job.tv.unwrap().doubts.contains(&TvDoubt::NoSeries));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_in_review_is_named_by_the_disc_db_once_it_is_turned_on() {
            // Ripped with the lookup off: the fingerprint and MakeMKV's
            // description were kept, but nobody asked TheDiscDB.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, staging| {
                    let dir = staging.join("1-dvd-video");
                    let folder = dir.join("t00");
                    fs::create_dir_all(&folder).unwrap();
                    let file = folder.join("title_t00.mkv");
                    fs::write(&file, b"the film").unwrap();
                    let trailer = dir.join("t01/title_t01.mkv");
                    fs::create_dir_all(trailer.parent().unwrap()).unwrap();
                    fs::write(&trailer, b"a trailer").unwrap();
                    let log = dir.join(pipeline::SCAN_LOG_FILE);
                    fs::write(&log, SCAN).unwrap();
                    let mut job = Job::new("1-dvd-video".into(), "DVD_VIDEO".into(), dir, 1);
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::UnknownKind);
                    job.kind = Some(JobKind::Unknown);
                    job.disc_hash = Some("0123456789ABCDEF".into());
                    job.scan_log = Some(log);
                    job.titles = [(0, file, 7909), (1, trailer, 136)]
                        .into_iter()
                        .map(|(id, file, secs)| RippedTitle {
                            replaces: None,
                            title_id: id,
                            duration_secs: Some(secs),
                            size_bytes: None,
                            file: Some(file),
                            target: None,
                        })
                        .collect();
                    vec![job]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let mut settings = bench.engine.settings();
            settings.discdb = true;
            bench.engine.save_settings(settings).unwrap();
            let host = FakeHost {
                tools: PathBuf::new(),
                films: vec![FISHER_KING],
                shows: FakeTv::default,
                record: Some(DiscRecord {
                    content_hash: "0123456789ABCDEF".into(),
                    media: RecordMedia {
                        title: "The Fisher King".into(),
                        year: Some(1991),
                        kind: MediaKind::Movie,
                        tmdb_id: Some(177),
                    },
                    release: None,
                    disc: None,
                    titles: vec![RecordTitle {
                        index: 0,
                        source_file: Some("01".into()),
                        duration_secs: Some(7909),
                        size_bytes: None,
                        item: Some(RecordItem {
                            title: "The Fisher King".into(),
                            kind: ItemKind::MainMovie,
                            season: None,
                            episodes: None,
                        }),
                    }],
                }),
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            };

            assert!(
                bench
                    .engine
                    .identify_again(&host, "1-dvd-video")
                    .await
                    .unwrap()
            );
            let job = bench.job_in(JobState::Done).await;
            assert!(job.discdb.unwrap().used);
            assert_eq!(job.choice.unwrap().tmdb_id, 177);
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            assert!(
                !bench.staging.join("1-dvd-video").exists(),
                "the trailer went too"
            );
            bench.engine.shutdown();
        }

        const KEY_EXPIRED_LINE: &str = "MSG:5073,0,0,\"Your temporary key has expired and was removed. Please restart the application.\",\"x\"\n";
        const REFUSED_SCAN: &str = "MSG:5055,0,0,\"Evaluation period has expired, shareware functionality unavailable.\",\"x\"\nMSG:5010,0,0,\"Failed to open disc\",\"Failed to open disc\"\n";

        impl Bench {
            fn tools(&self) -> PathBuf {
                self._dir.path().join("tools")
            }

            /// Wait until the drive loop is stopped by `blocker`.
            async fn blocked_by(&self, blocker: Blocker) {
                let wanted = Activity::Blocked { blocker };
                let wait = async {
                    while self.engine.snapshot().status.activity != wanted {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                };
                tokio::time::timeout(Duration::from_secs(20), wait)
                    .await
                    .unwrap_or_else(|_| {
                        panic!(
                            "never blocked by {blocker:?}: {:#?}",
                            self.engine.snapshot().status
                        )
                    });
            }
        }

        const LOCKED_SCAN: &str = "MSG:2003,0,3,\"Error 'Scsi error - ILLEGAL REQUEST:READ OF SCRAMBLED SECTOR WITHOUT AUTHENTICATION' occurred while reading 'DVD+R-DL ASUS' at offset '1048576'\",\"x\",\"y\"\nMSG:5010,0,0,\"Failed to open disc\",\"Failed to open disc\"\n";

        #[tokio::test]
        async fn a_disc_the_drive_would_not_open_is_tried_once_more() {
            // The first go fails; the second finds the disc as usual.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("scan-first.txt"), LOCKED_SCAN).unwrap(),
            );
            let done = bench.job_in(JobState::Done).await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "one job, not two");
            assert!(done.error.is_none());
            // The first disc since the drive was first seen.
            assert_eq!(done.drive_disc, Some(1));
            assert!(done.drive_since.is_some());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_the_drive_never_opens_fails_after_its_second_go() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("scan.txt"), LOCKED_SCAN).unwrap(),
            );
            let failed = bench.job_in(JobState::Failed).await;
            assert!(failed.error.unwrap().contains("unplug the drive"));
            let calls = fs::read_to_string(bench.tools().join("calls")).unwrap();
            assert_eq!(calls.matches("info disc").count(), 2, "{calls}");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_chosen_makemkv_that_stopped_working_holds_ripping_and_is_not_swapped() {
            // The copy chosen in Settings can no longer be run, as after a
            // broken update.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    let script = tools.join("makemkvcon");
                    fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
                },
            );
            bench.blocked_by(Blocker::MakemkvChosenUnusable).await;
            assert!(bench.engine.snapshot().jobs.is_empty());
            assert!(!bench.tools().join("calls").exists(), "MakeMKV never ran");

            // Something that isn't MakeMKV is refused, changing nothing.
            let before = bench.engine.settings().makemkvcon_path;
            let other = bench.tools().join("rip.txt");
            assert!(bench.engine.use_makemkv(Some(&other)).is_err());
            assert_eq!(bench.engine.settings().makemkvcon_path, before);

            // MakeMKV.app is taken as the makemkvcon inside it, and ripping
            // carries on with it.
            let app = bench.tools().join("MakeMKV.app");
            let inside = app.join("Contents/MacOS/makemkvcon");
            fs::create_dir_all(inside.parent().unwrap()).unwrap();
            // Hands over to the fake, which finds its files beside itself.
            let fake = bench.tools().join("makemkvcon");
            fs::write(
                &inside,
                format!("#!/bin/sh\nexec sh '{}' \"$@\"\n", fake.display()),
            )
            .unwrap();
            fs::set_permissions(&inside, fs::Permissions::from_mode(0o755)).unwrap();
            let saved = bench.engine.use_makemkv(Some(&app)).unwrap();
            assert_eq!(saved.makemkvcon_path, Some(inside));
            bench.job_in(JobState::Done).await;
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_makemkv_could_not_copy_fails_in_a_sentence_keeping_what_makemkv_said() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("fail-title-0"), "").unwrap(),
            );
            let failed = bench.job_in(JobState::Failed).await;
            assert_eq!(
                failed.error.as_deref(),
                Some("MakeMKV could not copy this title.")
            );
            assert_eq!(
                failed.error_detail.as_deref(),
                Some("Failed to save title to file")
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_there_is_no_room_for_stays_in_the_drive_unripped() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    // The film is said to be far bigger than any disk.
                    let huge = SCAN.replace(
                        "TINFO:0,11,0,\"7051618304\"",
                        "TINFO:0,11,0,\"1152921504606846976\"",
                    );
                    assert_ne!(huge, SCAN);
                    fs::write(tools.join("scan.txt"), huge).unwrap();
                },
            );
            let failed = bench.job_in(JobState::Failed).await;
            assert!(failed.error.unwrap().contains("not enough room"));
            let calls = fs::read_to_string(bench.tools().join("calls")).unwrap();
            assert!(!calls.contains("mkv"), "{calls}");
            assert_eq!(bench.ejects.load(Ordering::Relaxed), 0);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_makemkv_refuses_waits_in_the_drive_until_makemkv_is_seen_to() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("scan.txt"), REFUSED_SCAN).unwrap(),
            );
            bench.blocked_by(Blocker::MakemkvExpired).await;
            let failed = bench.job_in(JobState::Failed).await;
            assert!(failed.error.unwrap().contains("trial has run out"));
            assert_eq!(bench.notices(), vec![NoticeKind::OnHold]);

            // Nothing more is asked of the drive, and the disc stays in it.
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "not tried again");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 0, "not ejected");

            // A key is given (here, MakeMKV simply starts working again).
            fs::write(bench.tools().join("scan.txt"), SCAN).unwrap();
            bench.engine.check_again();
            let done = bench.job_in(JobState::Done).await;
            assert_ne!(done.id, failed.id);
            assert_eq!(bench.engine.snapshot().jobs.len(), 2);
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn an_expired_key_is_announced_once_and_ripping_carries_on() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    // Every listing says so here; MakeMKV itself says it once.
                    let drives = format!("{KEY_EXPIRED_LINE}{DRIVES_INSERTED}");
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                },
            );
            bench.job_in(JobState::Done).await;
            assert!(bench.engine.snapshot().status.makemkv_key_expired);
            let notices = bench.notices();
            assert_eq!(
                notices
                    .iter()
                    .filter(|kind| **kind == NoticeKind::MakemkvKeyExpired)
                    .count(),
                1
            );
            assert!(notices.contains(&NoticeKind::Done));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_refusal_after_the_key_expired_is_blamed_on_the_key() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    let drives = format!("{KEY_EXPIRED_LINE}{DRIVES_INSERTED}");
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                    fs::write(tools.join("scan.txt"), REFUSED_SCAN).unwrap();
                },
            );
            bench.blocked_by(Blocker::MakemkvKeyExpired).await;
            let failed = bench.job_in(JobState::Failed).await;
            assert!(failed.error.unwrap().contains("key has expired"));
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 0);
            bench.engine.shutdown();
        }

        const FISHER_KING: (u64, &str, u32, Option<u32>) =
            (177, "The Fisher King", 1991, Some(138));
        const FILED_AS: &str =
            "The Fisher King (1991) [tmdbid-177]/The Fisher King (1991) [tmdbid-177].mkv";

        #[tokio::test]
        async fn a_film_already_filed_is_ripped_when_asked_for_again_and_replaces_it_when_told() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, _| {
                    let filed = movies.join(FILED_AS);
                    fs::create_dir_all(filed.parent().unwrap()).unwrap();
                    fs::write(&filed, b"an earlier rip").unwrap();
                    Vec::new()
                },
                |_| {},
            );
            let filed = bench.movies.join(FILED_AS);

            // Left alone to begin with: the film is there, at no known
            // difference in length or picture.
            let skipped = bench.job_in(JobState::Done).await;
            assert!(skipped.note.unwrap().contains("Already in the library"));
            assert_eq!(fs::read(&filed).unwrap(), b"an earlier rip");

            // Asked for all the same, it is ripped, and waits to be told
            // which copy to keep. The wait is for the disc to be finished
            // with, which stays true: the note that it was handled goes as
            // soon as the drive is seen open, too soon to be sure of catching.
            let wait = async {
                while bench.engine.lock().finished_discs == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap();
            // The tray has opened by now, so the asking is remembered for
            // when the disc goes back in.
            bench.engine.rip_anyway(&skipped.id).unwrap();
            fs::write(bench.tools().join("disc-mark"), "second").unwrap();
            fs::write(bench.tools().join("drives.txt"), DRIVES_INSERTED).unwrap();
            let held = bench.job_in(JobState::NeedsReview).await;
            assert_eq!(held.review, Some(ReviewReason::Conflict));
            let known = held.in_the_way.unwrap();
            assert_eq!(known.path, filed);
            assert_eq!(known.rip.height, Some(576));
            assert_eq!(fs::read(&filed).unwrap(), b"an earlier rip");

            bench
                .engine
                .set_if_filed(&held.id, Some(IfFilmFiled::Replace))
                .unwrap();
            let wait = async {
                while job_named(&bench, &held.id).state != JobState::Done {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap();
            assert_ne!(fs::read(&filed).unwrap(), b"an earlier rip");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn unlocking_once_reads_the_disc_once_and_rips_from_the_copy() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("unlock-once"), "").unwrap(),
            );

            let job = bench.job_in(JobState::Done).await;

            assert!(bench.movies.join(FILED_AS).is_file());
            // The drive is read once; everything after is from the copy.
            let calls = fs::read_to_string(bench.tools().join("calls")).unwrap();
            let calls: Vec<&str> = calls.lines().collect();
            assert_eq!(calls, ["backup disc", "info file", "mkv file"]);
            // The copy is gone once the film is ripped from it.
            assert!(!job.staging_dir.join(BACKUP_FOLDER).exists());
            bench.engine.shutdown();
        }

        /// Where a disk that is not plugged in would be mounted.
        fn unplugged() -> &'static Path {
            if cfg!(target_os = "macos") {
                Path::new("/Volumes/rox-test-no-such-disk")
            } else {
                Path::new("/media/rox-test-no-such-user/no-such-disk")
            }
        }

        #[test]
        fn there_is_no_room_to_copy_a_disc_whole_on_a_disk_that_is_not_connected() {
            let dvd = 8 << 30;
            assert!(room_to_back_up(false, Some(40 << 30), dvd));
            assert!(
                room_to_back_up(false, None, dvd),
                "tried when it can't be measured"
            );
            assert!(!room_to_back_up(false, Some(10 << 30), dvd));
            assert!(!room_to_back_up(true, None, dvd));
            assert!(!room_to_back_up(true, Some(40 << 30), dvd));
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[tokio::test]
        async fn a_disc_is_not_copied_whole_when_stagings_disk_is_not_connected() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("unlock-once"), "").unwrap();
                    fs::write(tools.join("staging-unplugged"), "").unwrap();
                },
            );

            let failed = bench.job_in(JobState::Failed).await;
            let error = failed.error.unwrap();
            assert!(error.contains("isn't connected"), "{error}");
            // Neither the whole-disc copy nor a rip was started.
            let calls = fs::read_to_string(bench.tools().join("calls")).unwrap_or_default();
            assert!(!calls.contains("backup"), "{calls}");
            assert!(!calls.contains("mkv"), "{calls}");
            assert!(!unplugged().exists());
            // Kept in the drive, like a disc there is no room for.
            assert_eq!(bench.ejects.load(Ordering::Relaxed), 0);
            bench.engine.shutdown();
        }

        /// Staging here can still be written to, so nothing but the check
        /// before the whole-disc copy stops that copy landing in it.
        #[tokio::test]
        async fn the_whole_disc_copy_is_not_started_when_stagings_disk_is_not_connected() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("unlock-once"), "").unwrap();
                    fs::write(tools.join("disks-unplugged"), "").unwrap();
                },
            );

            let failed = bench.job_in(JobState::Failed).await;
            let error = failed.error.unwrap();
            assert!(error.contains("isn't connected"), "{error}");
            let calls = fs::read_to_string(bench.tools().join("calls")).unwrap_or_default();
            assert!(!calls.contains("backup"), "{calls}");
            assert!(!calls.contains("mkv"), "{calls}");
            assert_eq!(bench.ejects.load(Ordering::Relaxed), 0);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_that_will_not_copy_whole_is_ripped_directly() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("unlock-once"), "").unwrap();
                    // MakeMKV's backup fails; its scan and rip still work.
                    let script = fs::read_to_string(tools.join("makemkvcon")).unwrap();
                    let failing = script.replace(
                        r#"echo 'MSG:5070,0,0,"Backup done","Backup done"'"#,
                        r#"echo 'MSG:5080,0,0,"Backup failed.","Backup failed."'"#,
                    );
                    fs::write(tools.join("makemkvcon"), failing).unwrap();
                },
            );

            bench.job_in(JobState::Done).await;

            assert!(bench.movies.join(FILED_AS).is_file());
            let calls = fs::read_to_string(bench.tools().join("calls")).unwrap();
            let calls: Vec<&str> = calls.lines().collect();
            assert_eq!(calls, ["backup disc", "info disc", "mkv disc"]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_recognised_film_goes_from_drive_to_library_untouched() {
            let mut bench = Bench::start(&[FISHER_KING], true);

            let job = bench.job_in(JobState::Done).await;

            let filed = bench.movies.join(FILED_AS);
            assert_eq!(job.target.as_deref(), Some(filed.as_path()));
            assert_eq!(fs::read(&filed).unwrap(), mkv_claiming(7909));
            assert_eq!(job.label, "DVD_VIDEO");
            assert_eq!(job.disc_name.as_deref(), Some("The Fisher King"));
            assert_eq!(job.kind, Some(JobKind::Movie));
            assert_eq!(job.choice.as_ref().map(|c| c.tmdb_id), Some(177));
            assert_eq!(job.review, None);
            assert!(!job.staging_dir.exists(), "staging folder is cleared");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1, "ejected once");
            assert_eq!(bench.notices(), vec![NoticeKind::Done]);
            // How long it took is kept, in order, apart from filing.
            let started = job.rip_started_at.expect("copy start kept");
            let ripped = job.ripped_at.expect("copy end kept");
            assert!(job.created_at <= started && started <= ripped);
            assert!(ripped <= job.finished_at.unwrap());

            // The tray is open and empty: nothing is ripped twice.
            tokio::time::sleep(Duration::from_millis(150)).await;
            let snapshot = bench.engine.snapshot();
            assert_eq!(snapshot.jobs.len(), 1);
            assert_eq!(
                snapshot.status.activity,
                Activity::WaitingForDisc { tray_open: true }
            );
            // What is on disk matches what is in memory.
            assert_eq!(
                store::load(&bench.engine.paths().jobs).unwrap(),
                snapshot.jobs
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_whose_tray_did_not_really_open_is_not_ripped_again() {
            let bench = Bench::start(&[FISHER_KING], true);
            bench.stuck_tray.store(true, Ordering::SeqCst);

            bench.job_in(JobState::Done).await;
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1);
            // The drive still lists the disc after the eject said yes.
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "ripped once");

            // Once taken out and put back, it is a new insertion and is ripped.
            // The engine has to see the drive without the disc in between: it
            // has, once the disc it finished is no longer noted as handled.
            let tools = bench._dir.path().join("tools");
            let finished = async {
                while bench.engine.lock().finished_discs == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), finished)
                .await
                .expect("the disc is finished with");
            fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
            let seen_open = async {
                while !bench.engine.lock().handled.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), seen_open)
                .await
                .expect("the open tray is seen");
            fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
            let wait = async {
                while bench.engine.snapshot().jobs.len() < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("a disc put back in is ripped");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn another_disc_with_the_same_label_is_told_apart_by_its_fingerprint() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "AAAA").unwrap();
                },
            );
            bench.stuck_tray.store(true, Ordering::SeqCst);
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;

            // The drive drops out and comes back with the same disc: it
            // looks newly arrived, but its fingerprint says it is not.
            fs::write(tools.join("disc-mark"), "second").unwrap();
            tokio::time::sleep(Duration::from_millis(400)).await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "ripped once");

            // Another disc, with the same label, is ripped.
            fs::write(tools.join("disc-hash"), "BBBB").unwrap();
            fs::write(tools.join("disc-mark"), "third").unwrap();
            let wait = async {
                while bench.engine.snapshot().jobs.len() < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("a different disc with the same label is ripped");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_ripped_before_is_not_copied_whole_to_find_that_out() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    let filed = movies.join(FILED_AS);
                    fs::create_dir_all(filed.parent().unwrap()).unwrap();
                    fs::write(&filed, b"an earlier rip").unwrap();
                    let mut job = Job::new(
                        "1-dvd-video".into(),
                        "DVD_VIDEO".into(),
                        staging.join("1-dvd-video"),
                        1,
                    );
                    job.state = JobState::Done;
                    job.disc_hash = Some("AAAA".into());
                    job.target = Some(filed);
                    vec![job]
                },
                |tools| {
                    fs::write(tools.join("unlock-once"), "").unwrap();
                    fs::write(tools.join("disc-hash"), "AAAA").unwrap();
                },
            );
            let wait = async {
                while bench.engine.snapshot().jobs.len() < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("the disc is looked at");

            let job = bench.job_in(JobState::Done).await;

            assert!(job.note.unwrap().contains("Already in the library"));
            // Read once to see what it is; neither copied whole nor ripped.
            let calls = fs::read_to_string(bench.tools().join("calls")).unwrap();
            let calls: Vec<&str> = calls.lines().collect();
            assert_eq!(calls, ["info disc"]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_is_filed_without_the_bonus_features_that_would_not_rip() {
            // The fake MakeMKV only ever produces the film, so each bonus
            // feature asked for comes out wrong and fails its check.
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("extras"), "").unwrap(),
            );

            let job = bench.job_in(JobState::Done).await;

            assert!(bench.movies.join(FILED_AS).is_file());
            assert!(job.titles.len() > 1, "bonus features were wanted");
            let missing = job.missing.expect("the job says what is missing");
            assert!(
                missing.contains(&format!(
                    "{} of {} titles",
                    job.titles.len() - 1,
                    job.titles.len()
                )),
                "{missing}"
            );
            assert!(missing.contains("Extra 1"), "{missing}");
            assert_eq!(bench.notices(), vec![NoticeKind::Failed, NoticeKind::Done]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn bonus_features_are_not_kept_without_the_film() {
            // Whatever is asked for, the fake MakeMKV produces a file as
            // long as the first bonus feature (2:16): that feature passes
            // its check, and the film does not.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("extras"), "").unwrap();
                    fs::write(tools.join("film.mkv"), mkv_claiming(136)).unwrap();
                },
            );

            let failed = bench.job_in(JobState::Failed).await;

            let error = failed.error.unwrap();
            assert!(
                error.contains("The film itself could not be ripped"),
                "{error}"
            );
            assert!(!bench.movies.join(FILED_AS).exists());
            assert!(failed.titles.iter().all(|t| t.file.is_none()));
            assert!(!failed.staging_dir.exists(), "nothing is left in staging");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_films_bonus_features_are_listed_on_its_job_as_on_offer() {
            let bench = Bench::start(&[FISHER_KING], true);

            let job = bench.job_in(JobState::Done).await;

            assert!(bench.movies.join(FILED_AS).is_file());
            let copied: Vec<u32> = job.titles.iter().map(|t| t.title_id).collect();
            assert_eq!(copied, [0], "only the film was copied");
            let offered: Vec<(u32, &str, Option<u32>)> = job
                .also_on_disc
                .iter()
                .map(|item| {
                    assert_eq!(item.kind, crate::jobs::DiscItemKind::Extra);
                    assert_eq!(item.state, crate::jobs::DiscItemState::Offered);
                    assert!(item.target.starts_with(&bench.movies), "{:?}", item.target);
                    (item.title_id, item.name.as_str(), item.duration_secs)
                })
                .collect();
            assert_eq!(
                offered,
                [
                    (1, "Extra 1", Some(136)),
                    (2, "Extra 2", Some(164)),
                    (3, "Extra 3", Some(149)),
                    (4, "Extra 4", Some(129)),
                ]
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_finished_disc_left_in_the_drive_is_not_kept_spinning() {
            let listings = |tools: &Path| {
                fs::read_to_string(tools.join("listings"))
                    .map(|text| text.lines().count())
                    .unwrap_or(0)
            };
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("disc-mark"), "first").unwrap(),
            );
            bench.stuck_tray.store(true, Ordering::SeqCst);
            let tools = bench._dir.path().join("tools");
            bench.job_in(JobState::Done).await;

            // Once MakeMKV has seen the finished disc still there, it is not
            // asked again while the same disc stays put. (The wait covers the
            // goes at opening a tray that will not open.)
            let resting = async {
                while bench.engine.lock().resting.is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), resting)
                .await
                .expect("the finished disc is seen resting in the drive");
            let settled = listings(&tools);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(listings(&tools), settled, "MakeMKV left alone");
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "ripped once");

            // Asking for it again wakes MakeMKV and rips it.
            bench.engine.rip_again(None);
            let wait = async {
                while bench.engine.snapshot().jobs.len() < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("ripped again on request");
            bench.job_in(JobState::Done).await;
            tokio::time::sleep(Duration::from_millis(900)).await;
            let settled = listings(&tools);

            // A different disc in its place is noticed and ripped.
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(
                tools.join("drives.txt"),
                DRIVES_INSERTED.replace("\"DVD_VIDEO\"", "\"ANOTHER_DISC\""),
            )
            .unwrap();
            let wait = async {
                while bench.engine.snapshot().jobs.len() < 3 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("a different disc is ripped");
            assert!(listings(&tools) > settled, "MakeMKV asked again");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn an_empty_drive_is_left_alone_until_the_system_sees_a_disc() {
            let listings = |tools: &Path| {
                fs::read_to_string(tools.join("listings"))
                    .map(|text| text.lines().count())
                    .unwrap_or(0)
            };
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    fs::write(tools.join("optical-view"), "drive, no disc").unwrap();
                },
            );
            let tools = bench._dir.path().join("tools");

            // Once MakeMKV has found the drive empty, it is not asked again
            // while the system's view stays the same: a drive still loading
            // a disc may eject it when asked.
            let looked = async {
                while listings(&tools) == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), looked)
                .await
                .expect("MakeMKV looks once");
            tokio::time::sleep(Duration::from_millis(300)).await;
            let settled = listings(&tools);
            fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(listings(&tools), settled, "MakeMKV left alone");
            assert!(bench.engine.snapshot().jobs.is_empty());

            // The system reporting a loaded disc wakes MakeMKV, which rips it.
            fs::write(tools.join("optical-view"), "drive, disc").unwrap();
            let wait = async {
                while bench.engine.snapshot().jobs.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("the disc is ripped once the system sees it");
            bench.engine.shutdown();
        }

        /// How many times MakeMKV has been asked to list the drives.
        fn listings(tools: &Path) -> usize {
            fs::read_to_string(tools.join("listings"))
                .map(|text| text.lines().count())
                .unwrap_or(0)
        }

        /// Wait until there are `count` jobs.
        async fn jobs_number(bench: &Bench, count: usize) -> Vec<Job> {
            let wait = async {
                loop {
                    let jobs = bench.engine.snapshot().jobs;
                    if jobs.len() >= count {
                        return jobs;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap_or_else(|_| panic!("jobs: {:#?}", bench.engine.snapshot().jobs))
        }

        #[tokio::test]
        async fn the_next_disc_is_started_on_without_another_drive_listing() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            let tools = bench._dir.path().join("tools");
            bench.job_in(JobState::Done).await;
            let waiting = async {
                loop {
                    let status = bench.engine.snapshot().status;
                    if matches!(
                        status.activity,
                        Activity::WaitingForDisc { tray_open: true }
                    ) {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), waiting)
                .await
                .expect("the tray opens and the drive waits");
            // The tray opening is known from the system, not asked of MakeMKV.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(listings(&tools), 1, "listed once, when the app opened");

            // Another disc goes in. MakeMKV's listing is left saying the tray
            // is open: were it asked, the disc would never be found.
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 ANOTHER_DISC\n").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-2", "/dev/rdisk5")))],
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "ANOTHER_DISC");
            assert_eq!(jobs[0].drive, Some(0));
            assert_eq!(jobs[0].device.as_deref(), Some("/dev/rdisk5"));
            assert_eq!(listings(&tools), 1, "MakeMKV was not asked again");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_put_in_while_another_drive_rips_is_started_on_at_once() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    let second = "DRV:1,1,999,0,\"Second Drive\",\"\",\"\"";
                    let drives = DRIVES_INSERTED.replace("DRV:1,256,999,0,\"\",\"\",\"\"", second);
                    assert!(drives.contains(second));
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                    fs::write(tools.join("rip-delay"), "3").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[
                            system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                            system_drive("drive-b", None),
                        ],
                    );
                },
            );
            let tools = bench._dir.path().join("tools");
            bench.job_in(JobState::Ripping).await;
            assert_eq!(listings(&tools), 1);

            // A disc goes into the second drive. MakeMKV's listing still has
            // that drive empty, and is not asked.
            fs::write(
                tools.join("labels"),
                "/dev/rdisk5 DVD_VIDEO\n/dev/rdisk6 SECOND_DISC\n",
            )
            .unwrap();
            show_system(
                &tools,
                &[
                    system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                    system_drive("drive-b", Some(("disc-2", "/dev/rdisk6"))),
                ],
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "SECOND_DISC");
            assert_eq!(jobs[0].drive, Some(1));
            assert_eq!(jobs[0].device.as_deref(), Some("/dev/rdisk6"));
            assert_eq!(
                jobs[1].state,
                JobState::Ripping,
                "the first drive was still ripping"
            );
            assert_eq!(listings(&tools), 1, "MakeMKV was not asked again");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_the_system_cannot_name_is_asked_of_makemkv() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            let tools = bench._dir.path().join("tools");
            bench.job_in(JobState::Done).await;
            while bench.ejects.load(Ordering::SeqCst) == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            // The next disc is loaded but never mounted, so the system has
            // no name for it. After a short wait MakeMKV is asked instead.
            fs::remove_file(tools.join("labels")).unwrap();
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(
                tools.join("drives.txt"),
                DRIVES_INSERTED.replace("\"DVD_VIDEO\"", "\"ANOTHER_DISC\""),
            )
            .unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-2", "/dev/rdisk5")))],
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "ANOTHER_DISC");
            assert!(listings(&tools) > 1, "MakeMKV was asked");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_already_taken_out_is_not_asked_to_eject() {
            // The disc was taken out by hand as its rip ended. Asking the
            // drive to eject now could open the tray on the next disc.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("disc-gone"), "").unwrap(),
            );
            bench.job_in(JobState::Done).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 0);
            assert_eq!(bench.engine.snapshot().jobs.len(), 1);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn the_tray_opens_once_the_screen_is_unlocked() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("screen-locked"), "").unwrap();
                },
            );
            let tools = bench._dir.path().join("tools");
            bench.job_in(JobState::Done).await;
            let owed = async {
                while bench.engine.lock().owed_tray.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), owed)
                .await
                .expect("the tray is owed");

            // Asked once and held on to: not asked over and over, which
            // would only spin the disc up each time.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1);
            assert!(tools.join("disc-mark").exists(), "the disc is still in");

            fs::remove_file(tools.join("screen-locked")).unwrap();
            let opened = async {
                while tools.join("disc-mark").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), opened)
                .await
                .expect("the tray opens once unlocked");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 2);
            assert!(bench.engine.lock().owed_tray.is_empty());
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "ripped once");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tray_owed_is_still_owed_if_the_screen_locks_as_it_is_asked() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("screen-locked"), "").unwrap();
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;
            eventually("the tray is owed", || {
                !bench.engine.lock().owed_tray.is_empty()
            })
            .await;

            // Unlocked, and locked again as the tray is asked: the disc stays.
            fs::write(tools.join("locks-on-eject"), "").unwrap();
            fs::remove_file(tools.join("screen-locked")).unwrap();
            eventually("the tray is asked", || {
                bench.ejects.load(Ordering::SeqCst) == 2
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(tools.join("disc-mark").exists(), "the disc is still in");
            assert!(bench.engine.lock().owed_tray.contains(&0), "still owed");

            // Unlocked for good: the tray opens.
            fs::remove_file(tools.join("locks-on-eject")).unwrap();
            fs::remove_file(tools.join("screen-locked")).unwrap();
            eventually("the tray opens once unlocked", || {
                !tools.join("disc-mark").exists()
            })
            .await;
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 3);
            assert!(bench.engine.lock().owed_tray.is_empty());
            bench.engine.shutdown();
        }

        /// Wait for `check` to hold, failing the test as `what` if it does
        /// not within the usual time.
        async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
            let wait = async {
                while !check() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap_or_else(|_| panic!("never: {what}"));
        }

        /// How many times the system's records of the drives have been read.
        fn looks(tools: &Path) -> usize {
            fs::read_to_string(tools.join("looks"))
                .map(|text| text.lines().count())
                .unwrap_or(0)
        }

        const FIRST_DRIVE: &str = "DVD+R-DL ASUS SDRW-08U9M-U A114 SERIAL0000";

        /// A drive as MakeMKV lists it: `state` 1 for an open tray, 2 for a
        /// disc in, 3 for one loading.
        fn drv(index: u32, state: u32, label: &str, device: &str) -> String {
            let name = if index == 0 {
                FIRST_DRIVE
            } else {
                "Second Drive"
            };
            let flags = u32::from(state == 2);
            format!("DRV:{index},{state},999,{flags},\"{name}\",\"{label}\",\"{device}\"")
        }

        /// MakeMKV's listing with its first two drives as given.
        fn listing(first: &str, second: &str) -> String {
            DRIVES_INSERTED
                .lines()
                .map(|line| {
                    if line.starts_with("DRV:0,") {
                        first
                    } else if line.starts_with("DRV:1,") {
                        second
                    } else {
                        line
                    }
                })
                .map(|line| format!("{line}\n"))
                .collect()
        }

        #[tokio::test]
        async fn a_finished_disc_taken_out_during_a_drive_listing_is_noticed() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            // The tray stays shut: the finished disc sits in the drive.
            bench.stuck_tray.store(true, Ordering::SeqCst);
            let tools = bench.tools();
            eventually("the disc is finished with", || {
                bench.engine.lock().finished_discs > 0
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(bench.engine.lock().handled.contains_key(&0));

            // A listing is asked for. MakeMKV reads the drive at once and
            // takes a second to answer.
            fs::write(tools.join("list-delay"), "1").unwrap();
            bench.engine.check_again();
            eventually("MakeMKV reads the drives", || tools.join("listed").exists()).await;
            // Meanwhile the disc is taken out by hand.
            fs::remove_file(tools.join("list-delay")).unwrap();
            fs::remove_file(tools.join("disc-mark")).unwrap();
            fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
            show_system(&tools, &[system_drive("drive-a", None)]);

            // What MakeMKV said is out of date by the time it is read, so the
            // drives are asked again and the drive is seen empty.
            eventually("the finished disc is forgotten", || {
                bench.engine.lock().handled.is_empty()
            })
            .await;
            assert!(matches!(
                bench.engine.snapshot().status.activity,
                Activity::WaitingForDisc { .. }
            ));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_listing_that_overlapped_a_disc_change_does_not_say_which_drive_is_which() {
            let first = drv(0, 2, "DVD_VIDEO", "/dev/rdisk5");
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    // The second drive is loading at the first listings, so
                    // nothing is learnt from them.
                    fs::write(
                        tools.join("drives.txt"),
                        listing(&first, &drv(1, 3, "", "")),
                    )
                    .unwrap();
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[
                            system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                            system_drive("drive-b", None),
                        ],
                    );
                },
            );
            bench.stuck_tray.store(true, Ordering::SeqCst);
            let tools = bench.tools();
            eventually("the first disc is finished with", || {
                bench.engine.lock().finished_discs > 0
            })
            .await;

            // The second drive turns out to be empty. The next listing reads
            // the drives, then takes a second to answer.
            fs::write(tools.join("list-delay"), "1").unwrap();
            fs::write(
                tools.join("drives.txt"),
                listing(&first, &drv(1, 1, "", "")),
            )
            .unwrap();
            eventually("MakeMKV reads the drives with the second empty", || {
                fs::read_to_string(tools.join("listed")).is_ok_and(|seen| seen.contains("DRV:1,1,"))
            })
            .await;
            // While it answers, the finished disc is taken out of the first
            // drive, and a disc put in the second is given its node.
            fs::remove_file(tools.join("list-delay")).unwrap();
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 SECOND_DISC\n").unwrap();
            fs::write(
                tools.join("drives.txt"),
                listing(&drv(0, 1, "", ""), &drv(1, 2, "SECOND_DISC", "/dev/rdisk5")),
            )
            .unwrap();
            show_system(
                &tools,
                &[
                    system_drive("drive-a", None),
                    system_drive("drive-b", Some(("disc-2", "/dev/rdisk5"))),
                ],
            );

            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "SECOND_DISC");
            assert_eq!(
                jobs[0].drive,
                Some(1),
                "MakeMKV's number for the second drive"
            );
            bench.engine.shutdown();
        }

        /// Two drives, a finished disc staying in the first; a disc goes into
        /// the second, and the system takes a while to say what it is called.
        /// "Rip again" is asked for the first drive `after` that.
        async fn rip_again_while_the_other_drive_is_followed(after: Duration) -> Vec<Job> {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    let drives =
                        listing(&drv(0, 2, "DVD_VIDEO", "/dev/rdisk5"), &drv(1, 1, "", ""));
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[
                            system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                            system_drive("drive-b", None),
                        ],
                    );
                },
            );
            bench.stuck_tray.store(true, Ordering::SeqCst);
            let tools = bench.tools();
            eventually("the first disc is finished with", || {
                bench.engine.lock().finished_discs > 0
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            fs::write(tools.join("label-delay"), "400").unwrap();
            fs::write(tools.join("rip-delay"), "2").unwrap();
            fs::write(
                tools.join("labels"),
                "/dev/rdisk5 DVD_VIDEO\n/dev/rdisk6 SECOND_DISC\n",
            )
            .unwrap();
            show_system(
                &tools,
                &[
                    system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                    system_drive("drive-b", Some(("disc-2", "/dev/rdisk6"))),
                ],
            );
            tokio::time::sleep(after).await;
            bench.engine.rip_again(Some(0));
            let jobs = jobs_number(&bench, 3).await;
            bench.engine.shutdown();
            jobs
        }

        #[tokio::test]
        async fn rip_again_asked_while_another_drive_is_followed_still_rips() {
            let jobs =
                rip_again_while_the_other_drive_is_followed(Duration::from_millis(150)).await;
            assert_eq!(jobs[0].label, "DVD_VIDEO");
            assert_eq!(jobs[0].drive, Some(0));
        }

        #[tokio::test]
        async fn a_pause_while_a_disc_is_being_named_stops_it_being_started() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;
            eventually("the tray opens and the drive waits", || {
                matches!(
                    bench.engine.snapshot().status.activity,
                    Activity::WaitingForDisc { tray_open: true }
                )
            })
            .await;

            // The next disc goes in, and the system takes a while to name it.
            fs::write(tools.join("label-delay"), "400").unwrap();
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 ANOTHER_DISC\n").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-2", "/dev/rdisk5")))],
            );
            tokio::time::sleep(Duration::from_millis(150)).await;
            bench.engine.set_paused(true);
            tokio::time::sleep(Duration::from_millis(800)).await;
            assert_eq!(
                bench.engine.snapshot().jobs.len(),
                1,
                "nothing started while paused"
            );

            bench.engine.set_paused(false);
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "ANOTHER_DISC");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_that_goes_before_it_is_named_leaves_the_drive_waiting() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            let tools = bench.tools();
            let activity = || bench.engine.snapshot().status.activity;
            eventually("the drive waits", || {
                matches!(activity(), Activity::WaitingForDisc { .. })
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            // Loaded, not mounted yet...
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-2", "/dev/rdisk5")))],
            );
            eventually("the drive is shown loading", || {
                matches!(activity(), Activity::DiscLoading)
            })
            .await;
            // ...and out again at once.
            show_system(&tools, &[system_drive("drive-a", None)]);
            eventually("the empty drive is shown waiting again", || {
                matches!(activity(), Activity::WaitingForDisc { .. })
            })
            .await;
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_swapped_in_during_a_rip_is_ripped_too() {
            // The tray is left alone, and the disc is swapped by hand for
            // another while its rip is still going.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("no-auto-eject"), "").unwrap();
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("rip-delay"), "2").unwrap();
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Ripping).await;
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(
                tools.join("drives.txt"),
                DRIVES_INSERTED.replace("\"DVD_VIDEO\"", "\"ANOTHER_DISC\""),
            )
            .unwrap();
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "ANOTHER_DISC");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 0);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_put_in_place_of_the_one_ripped_is_not_ejected() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("rip-delay"), "2").unwrap();
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Ripping).await;
            // Taken out by hand while it rips, and another put in, given the
            // same node.
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(
                tools.join("drives.txt"),
                DRIVES_INSERTED.replace("\"DVD_VIDEO\"", "\"ANOTHER_DISC\""),
            )
            .unwrap();
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "ANOTHER_DISC");
            assert_eq!(
                bench.ejects.load(Ordering::SeqCst),
                0,
                "the other disc was not asked to go"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_left_from_before_does_not_eject_the_disc_now_in_its_place() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    let mut jobs = left_ripping(movies, staging, Some(&mkv_claiming(7909)));
                    jobs[0].device = Some("/dev/rdisk5".into());
                    jobs[0].drive = Some(0);
                    jobs
                },
                |tools| {
                    // While the app was closed the disc was swapped for
                    // another, which has the node it had.
                    fs::write(tools.join("disc-mark"), "disc-b").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 ANOTHER_DISC\n").unwrap();
                    fs::write(tools.join("rip-delay"), "2").unwrap();
                    fs::write(
                        tools.join("drives.txt"),
                        DRIVES_INSERTED.replace("\"DVD_VIDEO\"", "\"ANOTHER_DISC\""),
                    )
                    .unwrap();
                },
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "ANOTHER_DISC");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 0);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tray_owed_opens_after_the_same_disc_comes_back_under_a_new_node() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "same-disc").unwrap();
                    fs::write(tools.join("screen-locked"), "").unwrap();
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;
            eventually("the tray is owed", || {
                !bench.engine.lock().owed_tray.is_empty()
            })
            .await;

            // The drive drops out and comes back with the same disc, as a
            // locked Mac asleep and woken does.
            fs::write(tools.join("disc-mark"), "first-again").unwrap();
            eventually("the same disc is made out again", || {
                bench
                    .engine
                    .lock()
                    .handled
                    .get(&0)
                    .is_some_and(|handled| handled.mark.as_deref() == Some("first-again"))
            })
            .await;

            fs::remove_file(tools.join("screen-locked")).unwrap();
            eventually("the tray opens once unlocked", || {
                !tools.join("disc-mark").exists()
            })
            .await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "ripped once");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_left_from_before_that_ends_while_locked_opens_its_tray_on_unlock() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    let mut jobs = left_ripping(movies, staging, Some(&mkv_claiming(7909)));
                    jobs[0].device = Some("/dev/rdisk5".into());
                    jobs[0].drive = Some(0);
                    jobs
                },
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    fs::write(tools.join("screen-locked"), "").unwrap();
                },
            );
            let tools = bench.tools();
            eventually("the tray is owed", || {
                !bench.engine.lock().owed_tray.is_empty()
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(tools.join("disc-mark").exists(), "held while locked");

            fs::remove_file(tools.join("screen-locked")).unwrap();
            eventually("the tray opens once unlocked", || {
                !tools.join("disc-mark").exists()
            })
            .await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "not ripped again");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tray_owed_to_a_drive_no_longer_there_is_given_up_once_listed() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    let mut jobs = left_ripping(movies, staging, Some(&mkv_claiming(7909)));
                    jobs[0].device = Some("/dev/rdisk5".into());
                    // A drive the first listing does not find.
                    jobs[0].drive = Some(1);
                    jobs
                },
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    fs::write(tools.join("screen-locked"), "").unwrap();
                },
            );
            let tools = bench.tools();
            eventually("the tray is owed", || {
                !bench.engine.lock().owed_tray.is_empty()
            })
            .await;
            eventually("MakeMKV lists the drives", || listings(&tools) > 0).await;
            fs::remove_file(tools.join("screen-locked")).unwrap();
            eventually("the tray is no longer owed", || {
                bench.engine.lock().owed_tray.is_empty()
            })
            .await;
            bench.engine.shutdown();
        }

        #[test]
        fn a_rip_that_could_not_be_filed_says_why_in_a_sentence() {
            let (text, detail) = filing_failed(&MoveError::VerifyFailed("/films/F.mkv".into()));
            assert_eq!(
                text,
                "The rip could not be filed, because the copy in the library (/films/F.mkv) did not match the rip, so it was removed."
            );
            assert_eq!(detail, None);
            let (text, detail) = filing_failed(&MoveError::Io(std::io::Error::other("disk full")));
            assert_eq!(text, "The rip could not be filed.");
            assert_eq!(detail.as_deref(), Some("disk full"));
        }

        #[test]
        fn whether_makemkv_has_a_key_is_read_from_its_settings_on_start_and_on_check_again() {
            let dir = TempDir::new().unwrap();
            let makemkv_settings = dir.path().join("settings.conf");
            config_file::set(&makemkv_settings, "app_DestinationType", Some("2")).unwrap();
            let open = || {
                Engine::open(
                    AppPaths::in_dir(&dir.path().join("config")),
                    Options {
                        makemkv_settings_file: Some(makemkv_settings.clone()),
                        read_disc_files: false,
                        keep_awake: false,
                        reconnect_shares: false,
                        ..Options::default()
                    },
                )
            };
            let engine = open();
            assert_eq!(engine.snapshot().status.makemkv_has_key, Some(false));

            // A key given in MakeMKV's own window is seen on Check again.
            config_file::set(&makemkv_settings, "app_Key", Some("T-abc")).unwrap();
            engine.check_again();
            assert_eq!(engine.snapshot().status.makemkv_has_key, Some(true));
            assert_eq!(
                open().snapshot().status.makemkv_has_key,
                Some(true),
                "and on start"
            );

            config_file::set(&makemkv_settings, "app_Key", None).unwrap();
            engine.check_again();
            assert_eq!(engine.snapshot().status.makemkv_has_key, Some(false));
        }

        #[test]
        fn with_no_makemkv_settings_file_to_read_a_key_given_here_is_not_forgotten() {
            // As on Windows, where MakeMKV keeps its key in the registry.
            let dir = TempDir::new().unwrap();
            let engine = Engine::open(
                AppPaths::in_dir(&dir.path().join("config")),
                Options {
                    makemkv_settings_file: None,
                    read_disc_files: false,
                    keep_awake: false,
                    reconnect_shares: false,
                    ..Options::default()
                },
            );
            assert_eq!(engine.snapshot().status.makemkv_has_key, None, "not known");
            engine.check_again();
            assert_eq!(engine.snapshot().status.makemkv_has_key, None);

            // What register_makemkv does once MakeMKV takes the key.
            engine.set_status(|status| status.makemkv_has_key = Some(true));
            engine.check_again();
            assert_eq!(engine.snapshot().status.makemkv_has_key, Some(true));
        }

        /// An engine whose loops are not running, and a host for it, so its
        /// parts can be called one at a time.
        fn engine_at_rest() -> (TempDir, Engine, FakeHost, Arc<AtomicU32>) {
            let dir = TempDir::new().unwrap();
            let tools = dir.path().join("tools");
            fs::create_dir_all(&tools).unwrap();
            let paths = AppPaths::in_dir(&dir.path().join("config"));
            let engine = Engine::open(
                paths,
                Options {
                    poll_interval: Duration::from_millis(20),
                    blocked_interval: Duration::from_millis(20),
                    library_retry: Duration::from_millis(20),
                    eject_retry: Duration::from_millis(20),
                    makemkv_settings_file: None,
                    read_disc_files: false,
                    keep_awake: false,
                    reconnect_shares: false,
                    let_go_grace: LET_GO_GRACE,
                    no_progress_after: makemkv::NO_PROGRESS,
                },
            );
            let ejects = Arc::new(AtomicU32::new(0));
            let host = FakeHost {
                tools,
                films: vec![FISHER_KING],
                shows: blackadder,
                record: None,
                ejects: ejects.clone(),
                leftover: Arc::new(AtomicBool::new(false)),
                stuck_tray: Arc::new(AtomicBool::new(false)),
                subtitles: None,
            };
            (dir, engine, host, ejects)
        }

        /// The finished disc noted for drive 0 on `/dev/rdisk5`, its tray
        /// owed.
        fn owe_a_tray(engine: &Engine) {
            let mut shared = engine.lock();
            shared.owed_tray.insert(0);
            shared.handled.insert(
                0,
                Handled {
                    label: "DVD_VIDEO".to_owned(),
                    mark: Some("first".to_owned()),
                    hash: None,
                    job: None,
                },
            );
            shared.drives.insert(
                0,
                DriveSlot {
                    device: Some("/dev/rdisk5".to_owned()),
                    info: DriveInfo {
                        index: 0,
                        name: FIRST_DRIVE.to_owned(),
                        state: DriveState::Inserted,
                        disc_label: "DVD_VIDEO".to_owned(),
                    },
                    activity: Activity::DiscFinished { job_id: None },
                },
            );
        }

        #[tokio::test]
        async fn an_owed_tray_is_not_opened_on_another_disc() {
            let (_dir, engine, host, ejects) = engine_at_rest();
            owe_a_tray(&engine);
            fs::write(host.tools.join("disc-mark"), "other").unwrap();
            engine.open_owed_trays(&host).await;
            assert_eq!(ejects.load(Ordering::SeqCst), 0);
            assert!(
                engine.lock().owed_tray.is_empty(),
                "owed to the finished disc only"
            );
        }

        /// How many times the tray was asked to open on launch with every
        /// drive in `drives` empty and shut, an open tray being the app's
        /// invitation.
        async fn invited(drives: String) -> u32 {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("invite"), "").unwrap();
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                },
            );
            let tools = bench.tools();
            eventually("MakeMKV lists the drives", || listings(&tools) > 0).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let ejects = bench.ejects.load(Ordering::SeqCst);
            bench.engine.shutdown();
            ejects
        }

        #[tokio::test]
        async fn the_invitation_opens_no_tray_by_asking_every_drive() {
            let refused = platform::UNNAMED_EJECT_REACHES_EVERY_DRIVE;
            let empty = drv(0, 0, "", "");
            assert_eq!(
                invited(listing(&empty, &drv(1, 0, "", ""))).await,
                if refused { 0 } else { 2 }
            );
            // The only drive is asked all the same.
            let alone = DRIVES_INSERTED.replace(&drv(0, 2, "DVD_VIDEO", "/dev/rdisk5"), &empty);
            assert_ne!(alone, DRIVES_INSERTED);
            assert_eq!(invited(alone).await, 1);
        }

        #[tokio::test]
        async fn an_owed_tray_waits_for_the_first_listing() {
            // A rip left from before ended while the screen was locked, and
            // it is unlocked before MakeMKV has listed the drives.
            let (_dir, engine, host, ejects) = engine_at_rest();
            owe_a_tray(&engine);
            engine.lock().drives.clear();
            fs::write(host.tools.join("disc-mark"), "first").unwrap();
            engine.open_owed_trays(&host).await;
            assert_eq!(ejects.load(Ordering::SeqCst), 0);
            assert!(engine.lock().owed_tray.contains(&0), "still owed");

            // Listed now.
            owe_a_tray(&engine);
            engine.lock().listed_once = true;
            engine.open_owed_trays(&host).await;
            assert_eq!(ejects.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn an_owed_tray_is_dropped_when_no_listing_finds_its_drive() {
            let (_dir, engine, host, ejects) = engine_at_rest();
            owe_a_tray(&engine);
            {
                let mut shared = engine.lock();
                shared.drives.clear();
                shared.listed_once = true;
            }
            fs::write(host.tools.join("disc-mark"), "first").unwrap();
            engine.open_owed_trays(&host).await;
            assert_eq!(ejects.load(Ordering::SeqCst), 0);
            assert!(
                engine.lock().owed_tray.is_empty(),
                "not waited for, nor the screen read for it, at every pass"
            );
        }

        #[tokio::test]
        async fn an_owed_tray_is_asked_once_at_unlock() {
            let (_dir, engine, host, ejects) = engine_at_rest();
            owe_a_tray(&engine);
            fs::write(host.tools.join("disc-mark"), "first").unwrap();
            // Taken, and the disc stays: the drive is not asked over and over
            // while discs in other drives wait.
            host.stuck_tray.store(true, Ordering::SeqCst);
            engine.open_owed_trays(&host).await;
            assert_eq!(ejects.load(Ordering::SeqCst), 1);
            assert!(engine.lock().owed_tray.is_empty());
        }

        /// Drive 0 empty, with `device` last seen in it; drive 1 reading the
        /// disc on `/dev/rdisk5`.
        fn one_drive_reading(engine: &Engine, device: Option<&str>) {
            let slot = |index: u32, device: Option<&str>, activity| DriveSlot {
                device: device.map(str::to_owned),
                info: DriveInfo {
                    index,
                    name: format!("Drive {index}"),
                    state: DriveState::EmptyOpen,
                    disc_label: String::new(),
                },
                activity,
            };
            let mut shared = engine.lock();
            shared.drives.insert(
                0,
                slot(0, device, Activity::WaitingForDisc { tray_open: false }),
            );
            shared.drives.insert(
                1,
                slot(
                    1,
                    Some("/dev/rdisk5"),
                    Activity::Working {
                        job_id: "the-job".to_owned(),
                    },
                ),
            );
            shared
                .busy
                .insert(1, ("the-job".to_owned(), CancellationToken::new()));
        }

        #[tokio::test]
        async fn a_tray_is_not_opened_by_a_node_another_drive_is_reading() {
            // The node last seen in drive 0 has since been given to the disc
            // drive 1 is reading.
            let (_dir, engine, host, ejects) = engine_at_rest();
            one_drive_reading(&engine, Some("/dev/disk5"));
            let asked = engine.open_tray(&host, Some(0)).await;
            assert!(matches!(asked, Err(CommandError::Busy)), "{asked:?}");
            assert_eq!(ejects.load(Ordering::SeqCst), 0);
        }

        #[tokio::test]
        async fn a_tray_with_no_node_is_opened_only_where_that_reaches_no_other_drive() {
            let (_dir, engine, host, ejects) = engine_at_rest();
            one_drive_reading(&engine, None);
            let asked = engine.open_tray(&host, Some(0)).await;
            let refused = platform::UNNAMED_EJECT_REACHES_EVERY_DRIVE;
            assert_eq!(
                matches!(asked, Err(CommandError::WhichTray)),
                refused,
                "{asked:?}"
            );
            assert_eq!(ejects.load(Ordering::SeqCst), u32::from(!refused));
        }

        #[tokio::test]
        async fn a_tray_with_no_node_is_not_opened_while_another_drive_is_known() {
            let refused = platform::UNNAMED_EJECT_REACHES_EVERY_DRIVE;
            // The other drive holds a finished disc, and nothing is ripping.
            let (_dir, engine, host, ejects) = engine_at_rest();
            one_drive_reading(&engine, None);
            engine.lock().busy.clear();
            let asked = engine.open_tray(&host, Some(0)).await;
            assert_eq!(
                matches!(asked, Err(CommandError::WhichTray)),
                refused,
                "{asked:?}"
            );
            assert_eq!(ejects.load(Ordering::SeqCst), u32::from(!refused));

            // One drive listed, and the system knows of another since.
            let (_dir, engine, host, ejects) = engine_at_rest();
            one_drive_reading(&engine, None);
            {
                let mut shared = engine.lock();
                shared.busy.clear();
                shared.drives.remove(&1);
            }
            show_system(
                &host.tools,
                &[system_drive("drive-a", None), system_drive("drive-b", None)],
            );
            let asked = engine.open_tray(&host, Some(0)).await;
            assert_eq!(
                matches!(asked, Err(CommandError::WhichTray)),
                refused,
                "{asked:?}"
            );
            assert_eq!(ejects.load(Ordering::SeqCst), u32::from(!refused));

            // The only drive: asking every drive asks just this one.
            fs::remove_file(host.tools.join("optical-drives")).unwrap();
            engine.open_tray(&host, Some(0)).await.unwrap();
            assert_eq!(ejects.load(Ordering::SeqCst), 1 + u32::from(!refused));
        }

        #[tokio::test]
        async fn a_disc_seen_before_it_has_a_node_is_started_once_it_has_one() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;
            eventually("the tray opens and the drive waits", || {
                matches!(
                    bench.engine.snapshot().status.activity,
                    Activity::WaitingForDisc { tray_open: true }
                )
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            // The next disc is in the system's view before it has a node.
            show_system(
                &tools,
                &[OpticalDrive {
                    loading: Some("disc-2".to_owned()),
                    ..system_drive("drive-a", None)
                }],
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
            // Then it has one and is mounted, and the view is the same.
            fs::write(tools.join("disc-mark"), "second").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 ANOTHER_DISC\n").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-2", "/dev/rdisk5")))],
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "ANOTHER_DISC");
            bench.engine.shutdown();
        }

        /// The disc is named by the system as `system_name`, and by MakeMKV
        /// as `DVD_VIDEO`. It is ripped from the system's records, kept in
        /// the drive (the screen is locked), and then the drive drops out
        /// and comes back with it. The jobs made.
        async fn named_by_the_system(system_name: &str, fingerprint: bool) -> Vec<Job> {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            let tools = bench.tools();
            eventually("the drive waits", || {
                matches!(
                    bench.engine.snapshot().status.activity,
                    Activity::WaitingForDisc { .. }
                )
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            fs::write(tools.join("screen-locked"), "").unwrap();
            fs::write(tools.join("disc-mark"), "first").unwrap();
            if fingerprint {
                fs::write(tools.join("disc-hash"), "the-disc").unwrap();
            }
            fs::write(tools.join("labels"), format!("/dev/rdisk5 {system_name}\n")).unwrap();
            fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
            );
            jobs_number(&bench, 1).await;
            eventually("the tray is owed", || {
                !bench.engine.lock().owed_tray.is_empty()
            })
            .await;

            // MakeMKV is asked about the drives, and lists the disc by its
            // own name.
            let before = listings(&tools);
            bench.engine.check_again();
            eventually("MakeMKV lists the drives", || listings(&tools) > before).await;
            tokio::time::sleep(Duration::from_millis(300)).await;

            if fingerprint {
                // The drive drops out and comes back (as after sleep): a new
                // registry entry for it, and the disc's node made afresh.
                let before = listings(&tools);
                fs::write(tools.join("disc-mark"), "first-again").unwrap();
                show_system(
                    &tools,
                    &[system_drive("drive-b", Some(("disc-1b", "/dev/rdisk5")))],
                );
                eventually("MakeMKV lists the drives", || listings(&tools) > before).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            let jobs = bench.engine.snapshot().jobs;
            bench.engine.shutdown();
            jobs
        }

        #[tokio::test]
        async fn a_disc_the_system_names_differently_is_not_ripped_twice() {
            let jobs = named_by_the_system("DVD_VIDEO 1", true).await;
            assert_eq!(jobs.len(), 1, "{jobs:#?}");
            assert_eq!(jobs[0].label, "DVD_VIDEO 1");
        }

        #[tokio::test]
        async fn the_same_loading_of_a_disc_is_known_whatever_it_is_called() {
            let jobs = named_by_the_system("DVD_VIDEO 1", false).await;
            assert_eq!(jobs.len(), 1, "{jobs:#?}");
        }

        #[tokio::test]
        async fn rip_anyway_rips_a_disc_the_system_named_differently() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, _| {
                    let filed = movies.join(FILED_AS);
                    fs::create_dir_all(filed.parent().unwrap()).unwrap();
                    fs::write(&filed, b"an earlier rip").unwrap();
                    Vec::new()
                },
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            bench.stuck_tray.store(true, Ordering::SeqCst);
            let tools = bench.tools();
            eventually("the drive waits", || {
                matches!(
                    bench.engine.snapshot().status.activity,
                    Activity::WaitingForDisc { .. }
                )
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            // Named by the system, not as MakeMKV has it.
            fs::write(tools.join("disc-mark"), "first").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO 1\n").unwrap();
            fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
            );
            let skipped = bench.job_in(JobState::Done).await;
            assert!(skipped.note.unwrap().contains("Already in the library"));
            eventually("the disc is finished with", || {
                bench.engine.lock().finished_discs > 0
            })
            .await;

            // Still in the drive, and asked for all the same.
            bench.engine.rip_anyway(&skipped.id).unwrap();
            let held = bench.job_in(JobState::NeedsReview).await;
            assert_eq!(held.review, Some(ReviewReason::Conflict));
            // Nothing is left to rip a later disc of the system's name for
            // it with nobody asking.
            assert!(bench.engine.lock().wanted_anyway.is_empty());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_node_handed_to_the_other_drive_mid_rip_is_not_taken_for_the_finished_disc() {
            // Drive A's disc is taken out while it is being ripped, and the
            // system gives its node to a disc of the same name put in drive
            // B. When A's rip ends, that disc must not be taken for A's and
            // ejected from under B's rip.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    let drives =
                        listing(&drv(0, 2, "DVD_VIDEO", "/dev/rdisk5"), &drv(1, 1, "", ""));
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                    fs::write(tools.join("rip-delay"), "2").unwrap();
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[
                            system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                            system_drive("drive-b", None),
                        ],
                    );
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Ripping).await;
            // A's copy is under way; B's, still to start, takes longer.
            tokio::time::sleep(Duration::from_millis(200)).await;
            fs::write(tools.join("rip-delay"), "6").unwrap();

            fs::write(tools.join("disc-mark"), "second").unwrap();
            show_system(
                &tools,
                &[
                    system_drive("drive-a", None),
                    system_drive("drive-b", Some(("disc-2", "/dev/rdisk5"))),
                ],
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].drive, Some(1));
            let first = jobs[1].id.clone();
            eventually("drive A's rip ends", || {
                bench
                    .engine
                    .snapshot()
                    .jobs
                    .iter()
                    .any(|job| job.id == first && job.state != JobState::Ripping)
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            let jobs = bench.engine.snapshot().jobs;
            assert!(
                jobs.iter()
                    .any(|job| job.drive == Some(1) && job.state.uses_drive()),
                "drive B is still reading: {jobs:#?}"
            );
            assert_eq!(
                bench.ejects.load(Ordering::SeqCst),
                0,
                "B's disc left alone"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn rip_anyway_rips_a_disc_put_back_soon_after_it_left() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, _| {
                    let filed = movies.join(FILED_AS);
                    fs::create_dir_all(filed.parent().unwrap()).unwrap();
                    fs::write(&filed, b"an earlier rip").unwrap();
                    Vec::new()
                },
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "the-disc").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            let tools = bench.tools();
            let skipped = bench.job_in(JobState::Done).await;
            assert!(skipped.note.unwrap().contains("Already in the library"));
            eventually("the drive is seen empty", || {
                bench.engine.lock().drives[&0].device.is_none()
            })
            .await;
            assert!(bench.engine.lock().let_go.contains_key(&0));

            // Asked for after it left, and put straight back: it is ripped.
            bench.engine.rip_anyway(&skipped.id).unwrap();
            fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
            fs::write(tools.join("disc-mark"), "again").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1b", "/dev/rdisk5")))],
            );
            jobs_number(&bench, 2).await;
            let held = bench.job_in(JobState::NeedsReview).await;
            assert_eq!(held.review, Some(ReviewReason::Conflict));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_finished_disc_left_in_is_not_started_again_when_the_other_drive_changes() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    let drives =
                        listing(&drv(0, 2, "DVD_VIDEO", "/dev/rdisk5"), &drv(1, 1, "", ""));
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    fs::write(tools.join("screen-locked"), "").unwrap();
                    show_system(
                        tools,
                        &[
                            system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                            system_drive("drive-b", None),
                        ],
                    );
                },
            );
            let tools = bench.tools();
            eventually("the tray is owed", || {
                !bench.engine.lock().owed_tray.is_empty()
            })
            .await;

            // A disc goes into the other drive, which changes the view.
            fs::write(
                tools.join("labels"),
                "/dev/rdisk5 DVD_VIDEO\n/dev/rdisk6 SECOND_DISC\n",
            )
            .unwrap();
            show_system(
                &tools,
                &[
                    system_drive("drive-a", Some(("disc-1", "/dev/rdisk5"))),
                    system_drive("drive-b", Some(("disc-2", "/dev/rdisk6"))),
                ],
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "SECOND_DISC");
            eventually("the second disc is finished with", || {
                bench.engine.lock().finished_discs > 1
            })
            .await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(
                bench.engine.snapshot().jobs.len(),
                2,
                "the first not started again"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_taken_out_and_put_back_is_ripped_again() {
            // Once the system's word that it went is no longer doubted, as
            // when it is seen out by MakeMKV: put back, it is a new insertion.
            // The grace is left out so as not to wait for it.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("no-let-go-grace"), "").unwrap();
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "the-disc").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;
            eventually("the finished disc is seen gone", || {
                bench.engine.lock().handled.is_empty()
            })
            .await;
            // Its node was the disc's, and may go to the next disc anywhere.
            assert_eq!(bench.engine.lock().drives[&0].device, None);

            fs::write(tools.join("disc-mark"), "second").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1b", "/dev/rdisk5")))],
            );
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "DVD_VIDEO");
            assert_eq!(listings(&tools), 1, "known from the system alone");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_the_system_lets_go_of_and_shows_again_is_not_ripped_twice() {
            // An eject taken with the tray left shut: the system's records
            // lose the disc, then show it again under a new mark. Nothing but
            // a listing could say whether it left, and none was asked.
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "the-disc").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;
            eventually("the drive is seen empty", || {
                bench.engine.lock().drives[&0].device.is_none()
            })
            .await;

            fs::write(tools.join("disc-mark"), "second").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1b", "/dev/rdisk5")))],
            );
            eventually("the disc is shown again", || {
                bench.engine.lock().drives[&0].device.is_some()
            })
            .await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            let jobs = bench.engine.snapshot().jobs;
            assert_eq!(jobs.len(), 1, "ripped once");
            // Still the film's own row, not one for a disc unknown.
            assert_eq!(
                bench.engine.lock().drives[&0].activity,
                Activity::DiscFinished {
                    job_id: Some(jobs[0].id.clone())
                }
            );
            assert_eq!(listings(&tools), 1);

            // Another disc put in meanwhile is ripped.
            fs::remove_file(tools.join("disc-mark")).unwrap();
            show_system(&tools, &[system_drive("drive-a", None)]);
            eventually("the drive is seen empty again", || {
                bench.engine.lock().drives[&0].device.is_none()
            })
            .await;
            fs::write(tools.join("disc-mark"), "third").unwrap();
            fs::write(tools.join("disc-hash"), "another-disc").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-2", "/dev/rdisk5")))],
            );
            jobs_number(&bench, 2).await;
            bench.engine.shutdown();
        }

        /// A bench whose disc, `the-disc` on `/dev/rdisk5`, is in the
        /// system's records as well as MakeMKV's listing, with `tools` run
        /// on the fake MakeMKV's folder too.
        fn followed_bench(
            films: &[(u64, &'static str, u32, Option<u32>)],
            tools_setup: impl FnOnce(&Path),
        ) -> Bench {
            Bench::start_in(
                films,
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "the-disc").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
                    show_system(
                        tools,
                        &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
                    );
                    tools_setup(tools);
                },
            )
        }

        /// The same disc put back in drive A, under a new mark.
        fn put_back(tools: &Path) {
            fs::write(tools.join("disc-mark"), "again").unwrap();
            show_system(
                tools,
                &[system_drive("drive-a", Some(("disc-1b", "/dev/rdisk5")))],
            );
        }

        #[tokio::test]
        async fn a_disc_whose_rip_failed_is_tried_again_when_put_back_at_once() {
            let bench = followed_bench(&[FISHER_KING], |tools| {
                fs::write(tools.join("scan.txt"), LOCKED_SCAN).unwrap();
            });
            let tools = bench.tools();
            bench.job_in(JobState::Failed).await;
            eventually("the drive is seen empty", || {
                bench.engine.lock().drives[&0].device.is_none()
            })
            .await;
            assert!(bench.engine.lock().let_go.is_empty(), "not kept in mind");

            // Wiped and pushed straight back in.
            put_back(&tools);
            let jobs = jobs_number(&bench, 2).await;
            assert_eq!(jobs[0].label, "DVD_VIDEO");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_whose_rip_was_thrown_away_is_ripped_again_when_put_back() {
            let bench = followed_bench(&[], |_| {});
            let tools = bench.tools();
            let job = bench.job_in(JobState::NeedsReview).await;
            eventually("the drive is seen empty", || {
                bench.engine.lock().drives[&0].device.is_none()
            })
            .await;
            assert!(bench.engine.lock().let_go.contains_key(&0));

            // Thrown away once the disc was out, and the disc put back.
            bench.engine.discard_job(&job.id).unwrap();
            put_back(&tools);
            jobs_number(&bench, 2).await;
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_listing_that_sees_the_drive_empty_lets_the_disc_go() {
            let bench = followed_bench(&[FISHER_KING], |_| {});
            let tools = bench.tools();
            bench.job_in(JobState::Done).await;
            eventually("the drive is seen empty", || {
                bench.engine.lock().drives[&0].device.is_none()
            })
            .await;
            assert!(bench.engine.lock().let_go.contains_key(&0));

            // MakeMKV is asked, and finds the drive empty: the disc did go.
            let before = listings(&tools);
            bench.engine.check_again();
            eventually("MakeMKV lists the drives", || listings(&tools) > before).await;
            eventually("the disc is let go", || {
                bench.engine.lock().let_go.is_empty()
            })
            .await;

            // So put back within the grace, it is a new insertion.
            put_back(&tools);
            jobs_number(&bench, 2).await;
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_the_system_cannot_surely_name_is_asked_of_makemkv_at_once() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            let tools = bench.tools();
            eventually("the drive waits", || {
                matches!(
                    bench.engine.snapshot().status.activity,
                    Activity::WaitingForDisc { .. }
                )
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            // Mounted as `NAME 1` beside a share called NAME, say.
            let (listed, looked) = (listings(&tools), looks(&tools));
            fs::write(tools.join("disc-mark"), "first").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 ?\n").unwrap();
            fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
            );
            eventually("MakeMKV lists the drives", || listings(&tools) > listed).await;
            // Not waited on as a disc still to be mounted would be.
            let waited = looks(&tools) - looked;
            assert!(waited < LABEL_LOOKS as usize, "{waited} looks");
            let jobs = jobs_number(&bench, 1).await;
            assert_eq!(jobs[0].label, "DVD_VIDEO", "MakeMKV's name for it");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_left_from_before_ejects_its_disc_known_by_its_fingerprint() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    let mut jobs = left_ripping(movies, staging, Some(&mkv_claiming(7909)));
                    jobs[0].device = Some("/dev/rdisk5".into());
                    jobs[0].drive = Some(0);
                    jobs[0].disc_hash = Some("the-disc".into());
                    jobs
                },
                |tools| {
                    // The same disc, under a name the system may not share
                    // with MakeMKV.
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "the-disc").unwrap();
                    fs::write(tools.join("labels"), "/dev/rdisk5 ?\n").unwrap();
                },
            );
            let tools = bench.tools();
            eventually("the tray opens", || !tools.join("disc-mark").exists()).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "not ripped again");
            bench.engine.shutdown();
        }

        /// The disc ripped, its node made afresh while it is read (as when
        /// the drive drops out and comes back), and known again by
        /// `known_by` being left among the tools: `disc-hash`, or `labels`.
        /// How many times the tray was asked to open.
        async fn given_a_new_node_while_ripped(known_by: &str) -> u32 {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("rip-delay"), "1").unwrap();
                    match known_by {
                        "disc-hash" => fs::write(tools.join("disc-hash"), "the-disc").unwrap(),
                        _ => fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap(),
                    }
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Ripping).await;
            fs::write(tools.join("disc-mark"), "first-again").unwrap();
            eventually("the disc is finished with", || {
                bench.engine.lock().finished_discs > 0
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert!(!tools.join("disc-mark").exists(), "the disc is out");
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "ripped once");
            let ejects = bench.ejects.load(Ordering::SeqCst);
            bench.engine.shutdown();
            ejects
        }

        #[tokio::test]
        async fn the_same_disc_given_a_new_node_while_locked_is_owed_its_tray() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("disc-mark"), "first").unwrap();
                    fs::write(tools.join("disc-hash"), "the-disc").unwrap();
                    fs::write(tools.join("rip-delay"), "1").unwrap();
                    fs::write(tools.join("screen-locked"), "").unwrap();
                },
            );
            let tools = bench.tools();
            bench.job_in(JobState::Ripping).await;
            fs::write(tools.join("disc-mark"), "first-again").unwrap();
            eventually("the tray is owed", || {
                bench.engine.lock().owed_tray.contains(&0)
            })
            .await;
            assert_eq!(
                bench.engine.lock().handled[&0].mark.as_deref(),
                Some("first-again")
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn the_same_disc_given_a_new_node_during_its_rip_is_ejected() {
            assert_eq!(given_a_new_node_while_ripped("disc-hash").await, 1);
        }

        #[tokio::test]
        async fn the_same_disc_given_a_new_node_is_known_by_its_name_without_a_fingerprint() {
            assert_eq!(given_a_new_node_while_ripped("labels").await, 1);
        }

        #[tokio::test]
        async fn a_finished_disc_left_in_is_not_read_again_until_something_changes() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            bench.stuck_tray.store(true, Ordering::SeqCst);
            let tools = bench.tools();
            eventually("the drives are lined up", || {
                bench.engine.lock().known.is_some()
            })
            .await;
            fs::write(tools.join("disc-mark"), "first").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
            );
            bench.job_in(JobState::Done).await;
            eventually("the disc is finished with", || {
                bench.engine.lock().finished_discs > 0
            })
            .await;
            // The view is not what it was before the disc went in, so only
            // the view noted after following it keeps the records unread.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let settled = looks(&tools);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(looks(&tools), settled, "the records are left alone");
            assert_eq!(listings(&tools), 1);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_listing_that_caught_a_drive_loading_is_not_learnt_from() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(
                        tools.join("drives.txt"),
                        listing(&drv(0, 3, "", ""), &drv(1, 256, "", "")),
                    )
                    .unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            let tools = bench.tools();
            eventually("MakeMKV lists the drives", || listings(&tools) > 1).await;
            assert!(bench.engine.lock().known.is_none());
            assert!(bench.engine.lock().quiet.is_none());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_drive_plugged_in_is_asked_of_makemkv() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            let tools = bench.tools();
            eventually("the drives are lined up", || {
                bench.engine.lock().known.is_some()
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let before = listings(&tools);
            show_system(
                &tools,
                &[system_drive("drive-a", None), system_drive("drive-b", None)],
            );
            eventually("MakeMKV is asked", || listings(&tools) > before).await;
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_change_followed_is_not_read_again_until_the_next() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                    show_system(tools, &[system_drive("drive-a", None)]);
                },
            );
            let tools = bench.tools();
            eventually("the drives are lined up", || {
                bench.engine.lock().known.is_some()
            })
            .await;
            fs::write(tools.join("disc-mark"), "first").unwrap();
            fs::write(tools.join("labels"), "/dev/rdisk5 DVD_VIDEO\n").unwrap();
            show_system(
                &tools,
                &[system_drive("drive-a", Some(("disc-1", "/dev/rdisk5")))],
            );
            bench.job_in(JobState::Done).await;
            eventually("the tray opens and the drive waits", || {
                matches!(
                    bench.engine.snapshot().status.activity,
                    Activity::WaitingForDisc { tray_open: true }
                )
            })
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            let settled = looks(&tools);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(looks(&tools), settled, "the records are left alone");
            assert_eq!(listings(&tools), 1);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_drive_that_drops_out_of_a_listing_does_not_rip_its_disc_again() {
            let bench = Bench::start(&[FISHER_KING], true);
            bench.stuck_tray.store(true, Ordering::SeqCst);
            bench.job_in(JobState::Done).await;

            // A USB drive waking from sleep: missing from a few listings,
            // then back with the same disc in it.
            let tools = bench._dir.path().join("tools");
            let no_drive: String = DRIVES_INSERTED
                .lines()
                .filter(|line| !line.starts_with("DRV:0,"))
                .map(|line| format!("{line}\n"))
                .collect();
            fs::write(tools.join("drives.txt"), no_drive).unwrap();
            tokio::time::sleep(Duration::from_millis(150)).await;
            fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "ripped once");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_drive_plugged_in_while_the_only_drive_rips_is_found() {
            let listings = |tools: &Path| {
                fs::read_to_string(tools.join("listings"))
                    .map(|text| text.lines().count())
                    .unwrap_or(0)
            };
            let loaded = "DRV:1,2,999,1,\"Second Drive\",\"DVD_VIDEO\",\"/dev/rdisk6\"";
            let slot = "DRV:1,256,999,0,\"\",\"\",\"\"";
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("optical-view"), "drives a; discs x").unwrap();
                    fs::write(tools.join("rip-delay"), "3").unwrap();
                },
            );
            let tools = bench._dir.path().join("tools");
            let ripping = async {
                while bench.engine.snapshot().jobs.first().map(|j| j.state)
                    != Some(JobState::Ripping)
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), ripping)
                .await
                .expect("the disc rips");

            // A change in the discs alone leaves the only drive to MakeMKV.
            let settled = listings(&tools);
            fs::write(tools.join("optical-view"), "drives a; discs y").unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(listings(&tools), settled, "MakeMKV left alone");

            // Another drive appearing is looked at, and its disc ripped
            // alongside.
            fs::write(
                tools.join("drives.txt"),
                DRIVES_INSERTED.replace(slot, loaded),
            )
            .unwrap();
            fs::write(tools.join("optical-view"), "drives a b; discs y z").unwrap();
            let second = async {
                while bench.engine.snapshot().jobs.len() < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), second)
                .await
                .expect("the new drive's disc is ripped");
            let snapshot = bench.engine.snapshot();
            assert_eq!(snapshot.status.drives.len(), 2, "both drives are shown");
            assert!(
                snapshot
                    .jobs
                    .iter()
                    .any(|j| j.drive == Some(0) && j.state == JobState::Ripping),
                "found while the first was still at work"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_put_in_while_another_is_being_opened_is_started_too() {
            let listings = |tools: &Path| {
                fs::read_to_string(tools.join("listings"))
                    .map(|text| text.lines().count())
                    .unwrap_or(0)
            };
            let empty = "DRV:1,1,999,0,\"Second Drive\",\"\",\"\"";
            let loaded = "DRV:1,2,999,1,\"Second Drive\",\"DVD_VIDEO\",\"/dev/rdisk6\"";
            let slot = "DRV:1,256,999,0,\"\",\"\",\"\"";
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(
                        tools.join("drives.txt"),
                        DRIVES_INSERTED.replace(slot, empty),
                    )
                    .unwrap();
                    fs::write(tools.join("optical-view"), "two drives, one disc").unwrap();
                    fs::write(tools.join("open-delay"), "4").unwrap();
                    fs::write(tools.join("rip-delay"), "2").unwrap();
                },
            );
            let tools = bench._dir.path().join("tools");
            let ripping = async {
                while bench.engine.snapshot().jobs.first().map(|j| j.state)
                    != Some(JobState::Ripping)
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), ripping)
                .await
                .expect("the first disc rips");

            // A disc goes into the second drive while MakeMKV is still
            // opening the first. It is not kept waiting for that to end.
            let settled = listings(&tools);
            fs::write(
                tools.join("drives.txt"),
                DRIVES_INSERTED.replace(slot, loaded),
            )
            .unwrap();
            fs::write(tools.join("optical-view"), "two drives, two discs").unwrap();
            let second = async {
                while bench.engine.snapshot().jobs.len() < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(3), second)
                .await
                .expect("the second disc starts while the first is still being opened");
            assert!(listings(&tools) > settled);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_second_drive_is_left_alone_while_the_first_rips() {
            let listings = |tools: &Path| {
                fs::read_to_string(tools.join("listings"))
                    .map(|text| text.lines().count())
                    .unwrap_or(0)
            };
            let empty = "DRV:1,1,999,0,\"Second Drive\",\"\",\"\"";
            let loaded = "DRV:1,2,999,1,\"Second Drive\",\"DVD_VIDEO\",\"/dev/rdisk6\"";
            let slot = "DRV:1,256,999,0,\"\",\"\",\"\"";
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(
                        tools.join("drives.txt"),
                        DRIVES_INSERTED.replace(slot, empty),
                    )
                    .unwrap();
                    fs::write(tools.join("optical-view"), "two drives, one disc").unwrap();
                    fs::write(tools.join("rip-delay"), "2").unwrap();
                },
            );
            let tools = bench._dir.path().join("tools");

            // While the first drive rips, MakeMKV is not asked about the
            // drives again: the second may be loading a disc.
            let ripping = async {
                while bench.engine.snapshot().jobs.first().map(|j| j.state)
                    != Some(JobState::Ripping)
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), ripping)
                .await
                .expect("the first disc rips");
            let settled = listings(&tools);
            fs::write(
                tools.join("drives.txt"),
                DRIVES_INSERTED.replace(slot, loaded),
            )
            .unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(listings(&tools), settled, "MakeMKV left alone");
            assert_eq!(bench.engine.snapshot().jobs.len(), 1);

            // The system seeing the second disc loaded starts it alongside.
            fs::write(tools.join("optical-view"), "two drives, two discs").unwrap();
            let second = async {
                while bench.engine.snapshot().jobs.len() < 2 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), second)
                .await
                .expect("the second disc is ripped once the system sees it");
            let drives: BTreeSet<Option<u32>> = bench
                .engine
                .snapshot()
                .jobs
                .iter()
                .map(|j| j.drive)
                .collect();
            assert_eq!(drives, BTreeSet::from([Some(0), Some(1)]));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn discs_in_two_drives_are_ripped_side_by_side() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    let second = "DRV:1,2,999,1,\"Second Drive\",\"DVD_VIDEO\",\"/dev/rdisk6\"";
                    let drives = DRIVES_INSERTED.replace("DRV:1,256,999,0,\"\",\"\",\"\"", second);
                    fs::write(tools.join("drives.txt"), drives).unwrap();
                    fs::write(tools.join("rip-delay"), "1").unwrap();
                },
            );

            // Both drives are busy at once, each with its own job.
            let both = async {
                loop {
                    let status = bench.engine.snapshot().status;
                    let working = status
                        .drives
                        .iter()
                        .filter(|d| matches!(d.activity, Activity::Working { .. }))
                        .count();
                    if working == 2 {
                        return status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let status = tokio::time::timeout(Duration::from_secs(20), both)
                .await
                .expect("both drives work at once");
            let indexes: Vec<u32> = status.drives.iter().map(|d| d.drive.index).collect();
            assert_eq!(indexes, [0, 1]);
            assert!(matches!(status.activity, Activity::Working { .. }));

            // Both finish. The second copy of the same film is spotted as
            // identical to the first and not kept twice.
            let done = async {
                loop {
                    let jobs = bench.engine.snapshot().jobs;
                    if jobs.len() == 2 && jobs.iter().all(|j| j.state.is_finished()) {
                        return jobs;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let jobs = tokio::time::timeout(Duration::from_secs(20), done)
                .await
                .unwrap_or_else(|_| panic!("jobs: {:#?}", bench.engine.snapshot().jobs));
            let mut drives: Vec<Option<u32>> = jobs.iter().map(|j| j.drive).collect();
            drives.sort_unstable();
            assert_eq!(drives, [Some(0), Some(1)]);
            assert!(jobs.iter().all(|j| j.state == JobState::Done), "{jobs:#?}");
            assert!(bench.movies.join(FILED_AS).is_file());
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 2, "each tray opens");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_already_in_the_library_is_not_ripped_again() {
            let mut bench = Bench::start_with(&[FISHER_KING], true, false, |movies, _| {
                let filed = movies.join(FILED_AS);
                fs::create_dir_all(filed.parent().unwrap()).unwrap();
                fs::write(filed, b"an earlier rip").unwrap();
                Vec::new()
            });

            let job = bench.job_in(JobState::Done).await;

            let filed = bench.movies.join(FILED_AS);
            assert_eq!(job.target.as_deref(), Some(filed.as_path()));
            assert!(
                job.note
                    .as_deref()
                    .unwrap()
                    .contains("Already in the library")
            );
            assert_eq!(job.choice.as_ref().map(|c| c.tmdb_id), Some(177));
            assert!(job.titles.iter().all(|t| t.file.is_none()));
            assert_eq!(
                fs::read(&filed).unwrap(),
                b"an earlier rip",
                "left exactly as it was"
            );
            assert!(
                !bench.staging.join(&job.id).exists(),
                "nothing was ripped into staging"
            );
            // The tray still opens, so the next disc can go in.
            let ejected = async {
                while bench.ejects.load(Ordering::SeqCst) == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(5), ejected)
                .await
                .expect("the tray opens");
            assert!(bench.notices().contains(&NoticeKind::Done));
        }

        #[tokio::test]
        async fn an_unknown_film_waits_in_review_until_someone_names_it() {
            let mut bench = Bench::start(&[], true);

            let job = bench.job_in(JobState::NeedsReview).await;
            assert_eq!(job.review, Some(ReviewReason::NoMatch));
            assert_eq!(job.choice, None);
            let ripped = job.main_file().expect("ripped file is kept").clone();
            assert!(ripped.starts_with(&bench.staging));
            assert!(ripped.is_file());
            assert_eq!(
                bench.ejects.load(Ordering::SeqCst),
                1,
                "ejected without waiting"
            );
            assert_eq!(bench.notices(), vec![NoticeKind::NeedsReview]);

            let choice = MovieChoice {
                tmdb_id: 177,
                title: "The Fisher King".into(),
                year: Some(1991),
                poster_path: None,
            };
            assert!(matches!(
                bench.engine.resolve_review(&job.id, 99, choice.clone()),
                Err(CommandError::UnknownTitle)
            ));
            bench.engine.resolve_review(&job.id, 0, choice).unwrap();

            let job = bench.job_in(JobState::Done).await;
            assert!(bench.movies.join(FILED_AS).is_file());
            assert!(!ripped.exists());
            assert_eq!(job.review, None);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_waits_for_a_missing_library_and_is_filed_when_it_returns() {
            let mut bench = Bench::start(&[FISHER_KING], false);

            let job = bench.job_in(JobState::WaitingForLibrary).await;
            assert!(job.main_file().is_some_and(|f| f.is_file()));
            assert!(!bench.movies.join(FILED_AS).exists());
            // Several retries pass, but only one notification is sent.
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(bench.notices(), vec![NoticeKind::WaitingForLibrary]);

            bench
                .engine
                .use_movies_folder(&bench.movies, false)
                .unwrap();

            bench.job_in(JobState::Done).await;
            assert!(bench.movies.join(FILED_AS).is_file());
            bench.engine.shutdown();
        }

        fn share(url: &str, at: &str) -> platform::NetworkShare {
            platform::NetworkShare {
                url: url.to_owned(),
                mount_point: at.into(),
            }
        }

        #[test]
        fn a_librarys_share_is_noted_and_forgotten_when_the_library_moves() {
            let nas = [share("smb://me@nas/media", "/Volumes/media")];
            let dirs = [
                PathBuf::from("/Volumes/media/movies"),
                PathBuf::from("/Users/me/Shows"),
            ];
            let mut known = BTreeMap::new();
            note_shares(&mut known, &dirs, &nas, &|_| true);
            assert_eq!(
                known,
                BTreeMap::from([(
                    PathBuf::from("/Volumes/media"),
                    "smb://me@nas/media".to_owned()
                )])
            );

            // The share drops out: the note is what brings it back, so it stays.
            note_shares(&mut known, &dirs, &[], &|dir| !dir.starts_with("/Volumes"));
            assert_eq!(known.len(), 1);

            // A USB drive of the same name takes its place and can be read:
            // the old share must not be connected over it later.
            note_shares(&mut known, &dirs, &[], &|_| true);
            assert!(known.is_empty(), "{known:?}");

            // A library moved elsewhere takes its note with it.
            note_shares(&mut known, &dirs, &nas, &|_| true);
            let moved = [
                PathBuf::from("/Users/me/Movies"),
                PathBuf::from("/Users/me/Shows"),
            ];
            note_shares(&mut known, &moved, &nas, &|_| false);
            assert!(known.is_empty(), "{known:?}");
        }

        #[test]
        fn only_the_shares_of_missing_folders_are_connected_each_once() {
            let known = BTreeMap::from([
                (
                    PathBuf::from("/Volumes/media"),
                    "smb://nas/media".to_owned(),
                ),
                (
                    PathBuf::from("/Volumes/media/films"),
                    "smb://nas/films".to_owned(),
                ),
                (
                    PathBuf::from("/Volumes/other"),
                    "smb://nas/other".to_owned(),
                ),
            ]);
            let missing = [
                PathBuf::from("/Volumes/media/films/all"),
                PathBuf::from("/Volumes/media/tv"),
                PathBuf::from("/Volumes/media/tv-more"),
                PathBuf::from("/Users/me/Movies"),
            ];
            assert_eq!(
                shares_to_connect(&known, &missing),
                vec![
                    share("smb://nas/films", "/Volumes/media/films"),
                    share("smb://nas/media", "/Volumes/media"),
                ]
            );
            assert!(shares_to_connect(&known, &[]).is_empty());
        }

        #[tokio::test]
        async fn asking_to_reconnect_reports_whether_the_libraries_can_be_read() {
            let bench = Bench::start(&[FISHER_KING], false);
            bench.job_in(JobState::WaitingForLibrary).await;
            // The films folder is missing and no share is noted for it. The
            // TV folder is said to be there all along, not failed with it.
            fs::create_dir_all(&bench.engine.settings().shows_dir).unwrap();
            mark_library_root(&bench.engine.settings().shows_dir).unwrap();
            assert_eq!(
                bench.engine.reconnect_libraries().await,
                LibrariesReached {
                    movies: false,
                    shows: true,
                }
            );

            // Back by other means: nothing to connect, and that is good news.
            bench
                .engine
                .use_movies_folder(&bench.movies, false)
                .unwrap();
            assert_eq!(
                bench.engine.reconnect_libraries().await,
                LibrariesReached {
                    movies: true,
                    shows: true,
                }
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn choosing_a_films_folder_makes_no_shows_folder_and_offers_the_tv_one_beside_it() {
            let bench = Bench::start(&[], false);
            let library = bench.movies.parent().unwrap().join("Library");
            let films = library.join("Films");
            fs::create_dir_all(&films).unwrap();
            fs::create_dir_all(library.join("TV Shows")).unwrap();
            let shows_before = bench.engine.settings().shows_dir;

            bench.engine.use_movies_folder(&films, false).unwrap();
            let settings = bench.engine.settings();
            assert_eq!(settings.movies_dir, films);
            assert_eq!(settings.shows_dir, shows_before, "not changed unasked");
            assert!(!library.join("Shows").exists(), "nothing is made");

            assert_eq!(
                bench.engine.suggest_shows_folder(&films),
                Some(ShowsSuggestion::Folder {
                    path: library.join("TV Shows"),
                    exists: true,
                })
            );
            bench.engine.shutdown();
        }

        #[test]
        fn a_tv_folder_beside_the_films_is_offered_whatever_its_case() {
            let dir = TempDir::new().unwrap();
            let films = dir.path().join("films");
            fs::create_dir_all(&films).unwrap();
            let offered = || match shows_beside(&films) {
                Some(ShowsSuggestion::Folder { path, exists }) => (path, exists),
                other => panic!("no folder offered: {other:?}"),
            };

            // None there: a Shows folder is offered, and not made.
            assert_eq!(offered(), (dir.path().join("Shows"), false));
            assert!(!dir.path().join("Shows").exists());

            // A file of a likely name is not a folder.
            fs::write(dir.path().join("tv"), b"").unwrap();
            fs::create_dir_all(dir.path().join("SERIES")).unwrap();
            assert_eq!(offered(), (dir.path().join("SERIES"), true));

            fs::create_dir_all(dir.path().join("Tv_Shows")).unwrap();
            assert_eq!(offered().0, dir.path().join("Tv_Shows"));

            // One already chosen in the app comes first.
            mark_library_root(&dir.path().join("SERIES")).unwrap();
            assert_eq!(offered().0, dir.path().join("SERIES"));
        }

        #[cfg(any(target_os = "macos", target_os = "linux"))]
        #[test]
        fn a_films_folder_that_is_a_whole_share_asks_for_the_tv_folder_to_be_chosen() {
            // Never `/Volumes/Shows`, which could only fail.
            let root = if cfg!(target_os = "macos") {
                "/Volumes/Movies"
            } else {
                "/mnt/films"
            };
            assert_eq!(shows_beside(Path::new(root)), Some(ShowsSuggestion::Choose));
        }

        #[test]
        fn what_to_offer_for_tv_shows_reads_well_in_the_window() {
            assert_eq!(
                serde_json::to_value(ShowsSuggestion::Choose).unwrap(),
                serde_json::json!({ "kind": "choose" })
            );
            assert_eq!(
                serde_json::to_value(ShowsSuggestion::Folder {
                    path: "/Volumes/NAS/TV".into(),
                    exists: true,
                })
                .unwrap(),
                serde_json::json!({ "kind": "folder", "path": "/Volumes/NAS/TV", "exists": true })
            );
        }

        #[test]
        fn nothing_is_offered_when_a_file_is_where_shows_would_go() {
            let dir = TempDir::new().unwrap();
            let films = dir.path().join("Films");
            fs::create_dir_all(&films).unwrap();
            fs::write(dir.path().join("Shows"), b"").unwrap();
            assert_eq!(shows_beside(&films), None);
        }

        #[cfg(target_os = "macos")]
        #[tokio::test]
        async fn no_library_folder_is_made_or_chosen_on_a_disk_that_is_not_connected() {
            let bench = Bench::start(&[], true);
            let gone = Path::new("/Volumes/rox-test-no-such-disk");
            for create in [true, false] {
                assert!(matches!(
                    bench.engine.use_movies_folder(&gone.join("Films"), create),
                    Err(CommandError::NotConnected(_))
                ));
                assert!(matches!(
                    bench.engine.use_shows_folder(&gone.join("TV"), create),
                    Err(CommandError::NotConnected(_))
                ));
            }
            assert!(!gone.exists());
            assert_eq!(bench.engine.settings().movies_dir, bench.movies);
            assert_eq!(shows_beside(&gone.join("Films")), None);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn filing_that_is_stopped_waits_to_be_asked_again() {
            let bench = Bench::start(&[FISHER_KING], false);
            let job = bench.job_in(JobState::WaitingForLibrary).await;

            // Queued for the move, then stopped before it gets anywhere.
            bench.engine.retry_job(&job.id).unwrap();
            bench.engine.stop_filing(&job.id).unwrap();
            bench
                .engine
                .use_movies_folder(&bench.movies, false)
                .unwrap();

            // The library is back, but a stopped job is not filed by itself.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let stopped = bench.job_in(JobState::FilingStopped).await;
            assert!(stopped.main_file().is_some_and(|f| f.is_file()));
            assert!(!bench.movies.join(FILED_AS).exists());
            assert!(matches!(
                bench.engine.stop_filing(&job.id),
                Err(CommandError::WrongState)
            ));

            bench.engine.retry_job(&job.id).unwrap();
            bench.job_in(JobState::Done).await;
            assert!(bench.movies.join(FILED_AS).is_file());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn paused_filing_waits_until_resumed() {
            let bench = Bench::start(&[FISHER_KING], false);
            let job = bench.job_in(JobState::WaitingForLibrary).await;

            bench.engine.set_filing_paused(true);
            bench.engine.retry_job(&job.id).unwrap();
            bench
                .engine
                .use_movies_folder(&bench.movies, false)
                .unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(bench.engine.job(&job.id).unwrap().state, JobState::Moving);
            assert!(!bench.movies.join(FILED_AS).exists());

            // Paused by itself as well: resuming all filing is not enough.
            bench.engine.pause_filing(&job.id).unwrap();
            bench.engine.set_filing_paused(false);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(bench.engine.job(&job.id).unwrap().state, JobState::Moving);

            bench.engine.resume_filing(&job.id).unwrap();
            bench.job_in(JobState::Done).await;
            assert!(bench.movies.join(FILED_AS).is_file());
            let filed = bench.engine.job(&job.id).unwrap();
            assert!(!filed.filing_paused && filed.filing_into.is_none());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_copy_kept_for_where_a_paused_rip_was_bound_before_is_removed() {
            let bench = Bench::start(&[FISHER_KING], false);
            let job = bench.job_in(JobState::WaitingForLibrary).await;
            bench.engine.set_filing_paused(true);
            bench.engine.retry_job(&job.id).unwrap();
            bench.engine.pause_filing(&job.id).unwrap();
            bench.engine.set_filing_paused(false);

            // As if paused part-way into a films folder used before.
            let before = bench.movies.with_file_name("Old films").join(FILED_AS);
            fs::create_dir_all(before.parent().unwrap()).unwrap();
            let kept = partial_copy_for(&before, &job.id);
            fs::write(&kept, b"half").unwrap();
            // And one left under the old shared name by an earlier version.
            let unowned = partial_copy(&bench.movies.join(FILED_AS));
            fs::create_dir_all(unowned.parent().unwrap()).unwrap();
            fs::write(&unowned, b"old").unwrap();
            let long_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
            fs::File::options()
                .write(true)
                .open(&unowned)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
            bench
                .engine
                .update_job(&job.id, |job| job.filing_into = Some(before.clone()));
            bench
                .engine
                .use_movies_folder(&bench.movies, false)
                .unwrap();

            bench.engine.resume_filing(&job.id).unwrap();
            bench.job_in(JobState::Done).await;
            assert!(bench.movies.join(FILED_AS).is_file());
            assert!(!kept.exists(), "not left behind in the old folder");
            assert!(!unowned.exists(), "nor one an earlier version left");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_discarded_rip_is_deleted() {
            let bench = Bench::start(&[], true);
            let job = bench.job_in(JobState::NeedsReview).await;
            let ripped = job.main_file().unwrap().clone();

            bench.engine.discard_job(&job.id).unwrap();

            let job = bench.job_in(JobState::Discarded).await;
            assert!(!ripped.exists());
            assert!(!job.staging_dir.exists());
            assert!(matches!(
                bench.engine.discard_job(&job.id),
                Err(CommandError::WrongState)
            ));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_whose_files_are_deleted_by_hand_leaves_the_review_queue() {
            let bench = Bench::start(&[], true);
            let job = bench.job_in(JobState::NeedsReview).await;
            fs::remove_dir_all(&job.staging_dir).unwrap();

            bench.engine.forget_deleted_rips();

            let job = bench.job_in(JobState::Discarded).await;
            assert_eq!(job.review, None);
            assert!(job.titles.iter().all(|t| t.file.is_none()));
            assert!(job.note.is_some());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_on_an_unplugged_drive_stays_in_the_review_queue() {
            let bench = Bench::start(&[], true);
            let job = bench.job_in(JobState::NeedsReview).await;
            let file = job.main_file().unwrap().clone();
            // As if the staging drive were unplugged: its folder is gone too.
            let staging_root = job.staging_dir.parent().unwrap().to_owned();
            let away = staging_root.with_extension("away");
            fs::rename(&staging_root, &away).unwrap();

            bench.engine.forget_deleted_rips();

            let still = bench.engine.job(&job.id).unwrap();
            assert_eq!(still.state, JobState::NeedsReview);
            assert_eq!(still.main_file(), Some(&file));
            fs::rename(&away, &staging_root).unwrap();
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_that_comes_out_short_fails_and_leaves_nothing_behind() {
            let bench = Bench::start(&[FISHER_KING], true);
            // Swap in a file that stops after 3 seconds.
            let tools = bench._dir.path().join("tools");
            fs::write(tools.join("film.mkv"), TINY_MKV).unwrap();

            let job = bench.job_in(JobState::Failed).await;

            let error = job.error.unwrap();
            assert!(
                error.contains("0:00:03") && error.contains("2:11:49"),
                "{error}"
            );
            assert!(!job.staging_dir.exists());
            assert!(!bench.movies.join(FILED_AS).exists());
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1, "still ejected");
            bench.engine.shutdown();
        }

        /// A film the app was ripping when it last closed, with whatever is in
        /// its title folder: `ripped`, or nothing at all.
        fn left_ripping(movies: &Path, staging: &Path, ripped: Option<&[u8]>) -> Vec<Job> {
            let id = "1700000000-dvd-video".to_owned();
            let job_dir = staging.join(&id);
            if let Some(bytes) = ripped {
                fs::create_dir_all(job_dir.join("t00")).unwrap();
                fs::write(job_dir.join("t00/B1_t00.mkv"), bytes).unwrap();
            }
            let mut job = Job::new(id, "DVD_VIDEO".into(), job_dir, 1_700_000_000);
            job.state = JobState::Ripping;
            job.kind = Some(JobKind::Movie);
            job.main_title = Some(0);
            job.choice = Some(MovieChoice {
                tmdb_id: 177,
                title: "The Fisher King".into(),
                year: Some(1991),
                poster_path: None,
            });
            job.titles = vec![RippedTitle {
                replaces: None,
                title_id: 0,
                duration_secs: Some(7909),
                size_bytes: Some(7_051_618_304),
                file: None,
                target: Some(movies.join(FILED_AS)),
            }];
            vec![job]
        }

        #[tokio::test]
        async fn a_rip_makemkv_finished_after_the_app_closed_is_filed_not_redone() {
            let mut bench = Bench::start_with(&[FISHER_KING], true, false, |movies, staging| {
                left_ripping(movies, staging, Some(&mkv_claiming(7909)))
            });

            let job = bench.job_in(JobState::Done).await;

            assert_eq!(
                job.id, "1700000000-dvd-video",
                "the earlier job, not a new one"
            );
            assert_eq!(
                fs::read(bench.movies.join(FILED_AS)).unwrap(),
                mkv_claiming(7909)
            );
            assert!(!job.staging_dir.exists());
            assert_eq!(
                bench.ejects.load(Ordering::SeqCst),
                1,
                "the disc is ejected"
            );
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "not ripped again");
            assert!(bench.notices().contains(&NoticeKind::Done));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_said_to_be_wrong_before_the_app_closed_waits_in_review() {
            let bench = Bench::start_with(&[FISHER_KING], true, false, |movies, staging| {
                let mut jobs = left_ripping(movies, staging, Some(&mkv_claiming(7909)));
                jobs[0].doubted = true;
                jobs
            });

            let job = bench.job_in(JobState::NeedsReview).await;

            assert_eq!(job.id, "1700000000-dvd-video");
            assert_eq!(job.review, Some(ReviewReason::NotConfident));
            assert!(job.main_file().is_some_and(|f| f.is_file()));
            assert!(!bench.movies.join(FILED_AS).exists(), "not filed unseen");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn episodes_said_to_be_wrong_before_the_app_closed_wait_to_be_numbered() {
            let bench = Bench::start_with(&[FISHER_KING], true, false, |movies, staging| {
                let id = "1700000000-dvd-video".to_owned();
                let job_dir = staging.join(&id);
                let mut job = Job::new(id, "SHOW_D1".into(), job_dir.clone(), 1_700_000_000);
                job.state = JobState::Ripping;
                job.kind = Some(JobKind::Tv);
                job.doubted = true;
                job.titles = (0..2)
                    .map(|n| {
                        let folder = job_dir.join(format!("t{n:02}"));
                        fs::create_dir_all(&folder).unwrap();
                        fs::write(folder.join(format!("B1_t{n:02}.mkv")), mkv_claiming(1800))
                            .unwrap();
                        RippedTitle {
                            replaces: None,
                            title_id: n,
                            duration_secs: Some(1800),
                            size_bytes: None,
                            file: None,
                            target: Some(movies.join(format!("Show S01E0{}.mkv", n + 1))),
                        }
                    })
                    .collect();
                vec![job]
            });

            let job = bench.job_in(JobState::NeedsReview).await;

            assert_eq!(job.review, Some(ReviewReason::Tv));
            assert!(
                job.titles
                    .iter()
                    .all(|t| t.target.is_none() && t.file.as_ref().is_some_and(|f| f.is_file())),
                "{:?}",
                job.titles
            );
            assert!(
                !bench.movies.join("Show S01E01.mkv").exists(),
                "not filed unseen"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_rip_cut_short_by_the_app_closing_is_deleted_and_redone() {
            let bench = Bench::start_with(&[FISHER_KING], true, false, |movies, staging| {
                // What MakeMKV leaves when it is stopped part way: unreadable.
                left_ripping(movies, staging, Some(b"half a film"))
            });

            // The disc is ripped afresh as a new job, and filed.
            let fresh = bench.job_in(JobState::Done).await;
            assert_ne!(fresh.id, "1700000000-dvd-video");
            let jobs = bench.engine.snapshot().jobs;
            let earlier = jobs
                .iter()
                .find(|j| j.id == "1700000000-dvd-video")
                .unwrap();
            assert_eq!(earlier.state, JobState::Interrupted);
            assert!(!earlier.staging_dir.exists(), "the partial file is gone");
            assert!(bench.movies.join(FILED_AS).is_file());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn the_app_waits_for_a_leftover_makemkv_before_judging_its_rip() {
            let mut bench = Bench::start_with(&[FISHER_KING], true, true, |movies, staging| {
                left_ripping(movies, staging, Some(b"still being written"))
            });

            tokio::time::sleep(Duration::from_millis(200)).await;
            let snapshot = bench.engine.snapshot();
            assert_eq!(snapshot.jobs.len(), 1, "the drive is left alone");
            assert_eq!(snapshot.jobs[0].state, JobState::Ripping);
            assert_eq!(
                snapshot.status.activity,
                Activity::Working {
                    job_id: "1700000000-dvd-video".into()
                }
            );
            let mut progress = false;
            while let Ok(event) = bench.events.try_recv() {
                progress |=
                    matches!(event, Event::Progress(p) if p.job_id == "1700000000-dvd-video");
            }
            assert!(progress, "how far it has got is shown");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 0);

            // MakeMKV finishes the file and exits.
            let job_dir = bench.staging.join("1700000000-dvd-video");
            fs::write(job_dir.join("t00/B1_t00.mkv"), mkv_claiming(7909)).unwrap();
            bench.leftover.store(false, Ordering::SeqCst);

            let job = bench.job_in(JobState::Done).await;
            assert_eq!(job.id, "1700000000-dvd-video");
            assert!(bench.movies.join(FILED_AS).is_file());
            bench.engine.shutdown();
        }

        /// The scan fixture with a second, longer cut of the film added to
        /// the disc as title 5.
        fn scan_with_a_longer_cut() -> String {
            let mut scan = SCAN.replace("TCOUNT:5", "TCOUNT:6");
            assert_ne!(scan, SCAN);
            if !scan.ends_with('\n') {
                scan.push('\n');
            }
            let of_the_film = SCAN
                .lines()
                .filter(|line| line.starts_with("TINFO:0,") || line.starts_with("SINFO:0,"));
            for line in of_the_film {
                let line = line
                    .replacen("INFO:0,", "INFO:5,", 1)
                    .replace("2:11:49", "2:27:10")
                    .replace("\"7051618304\"", "\"7851618304\"")
                    .replace("\"1-30\"", "\"1-34\"")
                    .replace("A5_t00", "C1_t05");
                scan.push_str(&line);
                scan.push('\n');
            }
            scan
        }

        /// A disc holding the film (title 0), a longer cut of it (title 5)
        /// and four bonus features (titles 1 to 4), each of which the fake
        /// MakeMKV copies as itself.
        fn disc_with_two_cuts(tools: &Path) {
            fs::write(tools.join("scan.txt"), scan_with_a_longer_cut()).unwrap();
            for (title, secs) in [(5, 8830), (1, 136), (2, 164), (3, 149), (4, 129)] {
                fs::write(tools.join(format!("title-{title}.mkv")), mkv_claiming(secs)).unwrap();
            }
        }

        const FILM_FOLDER: &str = "The Fisher King (1991) [tmdbid-177]";
        const LONGER_CUT: &str = "The Fisher King (1991) [tmdbid-177]/The Fisher King (1991) [tmdbid-177] - Longer Cut.mkv";
        /// How big the scan says the longer cut is.
        const LONGER_CUT_BYTES: u64 = 7_851_618_304;

        impl Bench {
            /// The titles the fake MakeMKV was asked to copy, a run to each.
            fn copied(&self) -> Vec<String> {
                fs::read_to_string(self.tools().join("ripped"))
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_owned)
                    .collect()
            }

            /// Wait until the fake MakeMKV has been asked for just these
            /// titles, the last of which it is then copying.
            async fn copying(&self, titles: &[&str]) {
                let wait = async {
                    while self.copied() != titles {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                };
                tokio::time::timeout(Duration::from_secs(20), wait)
                    .await
                    .unwrap_or_else(|_| {
                        panic!("never copying {titles:?}, but {:?}", self.copied())
                    });
            }

            /// Wait until the only job is as `wanted` says.
            async fn job_when(&self, what: &str, wanted: impl Fn(&Job) -> bool) -> Job {
                let wait = async {
                    loop {
                        let jobs = self.engine.snapshot().jobs;
                        if let Some(job) = jobs.first().filter(|job| wanted(job)) {
                            return job.clone();
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                };
                tokio::time::timeout(Duration::from_secs(20), wait)
                    .await
                    .unwrap_or_else(|_| {
                        panic!("never {what}; jobs: {:#?}", self.engine.snapshot().jobs)
                    })
            }
        }

        /// How title `title` of what else a job's disc holds stands.
        fn state_of(job: &Job, title: u32) -> Option<DiscItemState> {
            job.also_on_disc
                .iter()
                .find(|item| item.title_id == title)
                .map(|item| item.state)
        }

        fn title_ids(job: &Job) -> Vec<u32> {
            job.titles.iter().map(|t| t.title_id).collect()
        }

        #[tokio::test]
        async fn only_the_film_is_copied_from_a_disc_with_two_cuts_when_nothing_is_ticked() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                disc_with_two_cuts,
            );

            let job = bench.job_in(JobState::Done).await;

            assert_eq!(bench.copied(), ["0"], "one run, for the film");
            assert_eq!(
                fs::read(bench.movies.join(FILED_AS)).unwrap(),
                mkv_claiming(7909)
            );
            assert!(!bench.movies.join(LONGER_CUT).exists());
            assert_eq!(
                job.main_title,
                Some(0),
                "the cut that runs as long as the film"
            );
            assert_eq!(title_ids(&job), [0]);
            let offered: Vec<(u32, DiscItemKind, &str, DiscItemState)> = job
                .also_on_disc
                .iter()
                .map(|item| (item.title_id, item.kind, item.name.as_str(), item.state))
                .collect();
            assert_eq!(
                offered,
                [
                    (5, DiscItemKind::Cut, "Longer Cut", DiscItemState::Offered),
                    (1, DiscItemKind::Extra, "Extra 1", DiscItemState::Offered),
                    (2, DiscItemKind::Extra, "Extra 2", DiscItemState::Offered),
                    (3, DiscItemKind::Extra, "Extra 3", DiscItemState::Offered),
                    (4, DiscItemKind::Extra, "Extra 4", DiscItemState::Offered),
                ]
            );
            assert_eq!(job.also_on_disc[0].target, bench.movies.join(LONGER_CUT));
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1, "the tray opened");
            assert_eq!(bench.notices(), vec![NoticeKind::Done]);
            // What else the disc holds is kept with the job on disk.
            assert_eq!(
                store::load(&bench.engine.paths().jobs).unwrap(),
                bench.engine.snapshot().jobs
            );

            // The disc is done with: nothing more can be asked of it.
            assert!(matches!(
                bench.engine.also_copy(&job.id, &[5]),
                Err(CommandError::WrongState)
            ));
            let after = job_named(&bench, &job.id);
            assert_eq!(state_of(&after, 5), Some(DiscItemState::Offered));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn trouble_reading_a_disc_is_shown_while_it_copies() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                    fs::write(tools.join("scratched"), "").unwrap();
                },
            );
            let tools = bench.tools();
            let ripping = bench.job_in(JobState::Ripping).await;

            // Stuck on a scratch: the count goes up as the drive retries,
            // and the copy is said not to have moved on.
            let stuck = async {
                loop {
                    match bench.events.recv().await {
                        Ok(Event::Progress(progress))
                            if progress.job_id == ripping.id
                                && progress.read_errors >= 3
                                && progress.no_progress_secs.is_some() =>
                        {
                            return progress;
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => panic!("no more events"),
                    }
                }
            };
            let stuck = tokio::time::timeout(Duration::from_secs(20), stuck)
                .await
                .expect("the trouble is shown while the disc copies");
            assert_eq!(stuck.stage, Stage::Rip);
            assert_eq!(bench.engine.snapshot().jobs[0].state, JobState::Ripping);

            // It is not counted as stuck for good: the copy finishes and is
            // filed, with the usual warning about the file.
            fs::remove_file(tools.join("hold-title-0")).unwrap();
            let done = bench.job_in(JobState::Done).await;
            assert!(done.hard_to_read.is_some());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn what_is_ticked_while_the_film_copies_is_copied_after_it_and_filed_with_it() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                    fs::write(tools.join("hold-title-5"), "").unwrap();
                },
            );
            let tools = bench.tools();
            let ripping = bench.job_in(JobState::Ripping).await;

            // A title the disc was not said to hold is not taken on trust.
            assert!(matches!(
                bench.engine.also_copy(&ripping.id, &[5, 9]),
                Err(CommandError::WrongState)
            ));
            bench.engine.also_copy(&ripping.id, &[5]).unwrap();
            let ticked = job_named(&bench, &ripping.id);
            assert_eq!(state_of(&ticked, 5), Some(DiscItemState::Wanted));
            assert_eq!(state_of(&ticked, 1), Some(DiscItemState::Offered));
            assert_eq!(ticked.main_file(), None, "the film is still copying");

            // The film finishes, and the cut is copied with the disc still in.
            fs::remove_file(tools.join("hold-title-0")).unwrap();
            let after = bench
                .job_when("copying the cut", |job| {
                    state_of(job, 5) == Some(DiscItemState::Copying)
                })
                .await;
            assert_eq!(after.state, JobState::Ripping);
            assert!(
                after.main_file().is_some_and(|file| file.is_file()),
                "the film is recorded as soon as it is copied"
            );
            assert_eq!(title_ids(&after), [0]);
            assert_eq!(after.ripped_at, None, "the disc is not done with");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 0, "the disc stays in");
            assert!(!bench.movies.join(FILED_AS).exists());
            // Progress starts again, and is of the cut alone.
            let progress = async {
                loop {
                    match bench.events.recv().await {
                        Ok(Event::Progress(progress))
                            if progress.bytes_total == Some(LONGER_CUT_BYTES) =>
                        {
                            return progress;
                        }
                        Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                        Err(broadcast::error::RecvError::Closed) => panic!("no more events"),
                    }
                }
            };
            let progress = tokio::time::timeout(Duration::from_secs(20), progress)
                .await
                .expect("progress of the cut's own copy");
            assert_eq!((progress.title_index, progress.title_count), (1, 1));

            // More can be ticked while that goes on. What is being copied
            // is past changing: leaving it out does not untick it.
            bench.engine.also_copy(&after.id, &[2]).unwrap();
            let more = job_named(&bench, &after.id);
            assert_eq!(state_of(&more, 5), Some(DiscItemState::Copying));
            assert_eq!(state_of(&more, 2), Some(DiscItemState::Wanted));

            fs::remove_file(tools.join("hold-title-5")).unwrap();
            let done = bench.job_in(JobState::Done).await;

            assert_eq!(bench.copied(), ["0", "5", "2"], "the film first");
            let film = bench.movies.join(FILED_AS);
            assert_eq!(fs::read(&film).unwrap(), mkv_claiming(7909));
            assert_eq!(
                fs::read(bench.movies.join(LONGER_CUT)).unwrap(),
                mkv_claiming(8830)
            );
            let extra = done
                .also_on_disc
                .iter()
                .find(|item| item.title_id == 2)
                .unwrap();
            assert!(extra.target.starts_with(bench.movies.join(FILM_FOLDER)));
            assert_eq!(fs::read(&extra.target).unwrap(), mkv_claiming(164));
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Copied));
            assert_eq!(state_of(&done, 2), Some(DiscItemState::Copied));
            assert_eq!(state_of(&done, 1), Some(DiscItemState::Offered));
            assert_eq!(title_ids(&done), [0, 5, 2]);
            assert!(done.titles.iter().all(|t| t.file.is_none()), "all filed");
            assert_eq!(
                done.target.as_deref(),
                Some(film.as_path()),
                "the film is shown"
            );
            assert_eq!(done.missing, None);
            assert!(done.rip_started_at.unwrap() <= done.ripped_at.expect("copy end kept"));
            assert!(!done.staging_dir.exists(), "staging folder is cleared");
            assert_eq!(
                bench.ejects.load(Ordering::SeqCst),
                1,
                "the tray opened once, at the end"
            );
            assert_eq!(bench.notices(), vec![NoticeKind::Done]);
            assert!(matches!(
                bench.engine.also_copy(&done.id, &[1]),
                Err(CommandError::WrongState)
            ));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_ticked_title_that_will_not_copy_is_marked_and_the_film_is_filed_with_the_rest() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                    fs::write(tools.join("fail-title-5"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[1, 5]).unwrap();
            fs::remove_file(bench.tools().join("hold-title-0")).unwrap();

            let done = bench.job_in(JobState::Done).await;

            assert_eq!(bench.copied(), ["0", "5", "1"]);
            assert!(bench.movies.join(FILED_AS).is_file(), "the film is filed");
            assert!(!bench.movies.join(LONGER_CUT).exists());
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Failed));
            assert_eq!(state_of(&done, 1), Some(DiscItemState::Copied));
            let extra = &done.also_on_disc[1];
            assert_eq!(fs::read(&extra.target).unwrap(), mkv_claiming(136));
            assert_eq!(title_ids(&done), [0, 1]);
            let missing = done.missing.expect("the job says what is missing");
            assert!(missing.contains("Longer Cut"), "{missing}");
            assert!(!missing.contains("Extra 1"), "{missing}");
            assert!(!done.staging_dir.exists(), "nothing is left in staging");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1);
            let notices = bench.notices_in_full();
            let kinds: Vec<_> = notices.iter().map(|notice| notice.kind).collect();
            assert_eq!(kinds, vec![NoticeKind::Failed, NoticeKind::Done]);
            // The notice, and so the webhook, says what MakeMKV said.
            let body = &notices[0].body;
            assert!(
                body.contains("MakeMKV could not copy this title. (Failed to save title to file)"),
                "{body}"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn the_film_is_filed_when_nothing_ticked_after_it_can_be_copied() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                    fs::write(tools.join("fail-title-5"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[5]).unwrap();
            fs::remove_file(bench.tools().join("hold-title-0")).unwrap();

            let done = bench.job_in(JobState::Done).await;

            assert_eq!(bench.copied(), ["0", "5"]);
            assert_eq!(
                fs::read(bench.movies.join(FILED_AS)).unwrap(),
                mkv_claiming(7909)
            );
            assert!(!bench.movies.join(LONGER_CUT).exists());
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Failed));
            assert_eq!(title_ids(&done), [0]);
            assert!(done.missing.unwrap().contains("Longer Cut"));
            assert!(done.error.is_none());
            assert!(done.ripped_at.is_some());
            assert!(!done.staging_dir.exists(), "nothing is left in staging");
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1);
            assert_eq!(bench.notices(), vec![NoticeKind::Failed, NoticeKind::Done]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn stopping_while_ticked_titles_are_copied_keeps_and_files_the_film() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                    fs::write(tools.join("hold-title-1"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[5, 1, 2]).unwrap();
            fs::remove_file(bench.tools().join("hold-title-0")).unwrap();
            // The cut is copied, and the first bonus feature is under way.
            bench.copying(&["0", "5", "1"]).await;
            let copying = job_named(&bench, &ripping.id);
            for title in [5, 1, 2] {
                assert_eq!(state_of(&copying, title), Some(DiscItemState::Copying));
            }
            // What MakeMKV has written of it so far.
            let partial = copying.staging_dir.join("t01");
            fs::create_dir_all(&partial).unwrap();
            fs::write(partial.join("The Fisher King_t01.mkv"), b"half of it").unwrap();

            bench.engine.cancel_rip(Some(&ripping.id));

            // Stopped: no more is taken on.
            assert!(matches!(
                bench.engine.also_copy(&ripping.id, &[3]),
                Err(CommandError::WrongState)
            ));
            let done = bench.job_in(JobState::Done).await;
            assert_eq!(
                fs::read(bench.movies.join(FILED_AS)).unwrap(),
                mkv_claiming(7909),
                "the film is filed"
            );
            // The cut had come off whole before the stop, so it is kept.
            assert_eq!(
                fs::read(bench.movies.join(LONGER_CUT)).unwrap(),
                mkv_claiming(8830)
            );
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Copied));
            // The rest is on offer as it was: nobody was let down.
            assert_eq!(state_of(&done, 1), Some(DiscItemState::Offered));
            assert_eq!(state_of(&done, 2), Some(DiscItemState::Offered));
            assert_eq!(state_of(&done, 3), Some(DiscItemState::Offered));
            assert_eq!(title_ids(&done), [0, 5]);
            assert_eq!(bench.copied(), ["0", "5", "1"], "nothing more was started");
            assert!(
                !done
                    .also_on_disc
                    .iter()
                    .any(|item| item.kind == DiscItemKind::Extra && item.target.exists()),
                "no bonus feature was filed"
            );
            assert_eq!(done.missing, None);
            assert!(
                !done.staging_dir.exists(),
                "the half-copied title is gone from staging"
            );
            assert_eq!(bench.ejects.load(Ordering::SeqCst), 1);
            assert_eq!(bench.notices(), vec![NoticeKind::Done]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn stopping_while_the_film_copies_deletes_the_rip_whatever_was_ticked() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[5, 1]).unwrap();
            bench.copying(&["0"]).await;

            bench.engine.cancel_rip(Some(&ripping.id));

            let cancelled = bench.job_in(JobState::Cancelled).await;
            assert_eq!(bench.copied(), ["0"], "nothing was copied after the stop");
            assert!(!bench.movies.join(FILED_AS).exists());
            assert!(!bench.movies.join(LONGER_CUT).exists());
            assert!(cancelled.titles.iter().all(|t| t.file.is_none()));
            assert!(
                !cancelled.staging_dir.exists(),
                "nothing is left in staging"
            );
            assert_eq!(state_of(&cancelled, 5), Some(DiscItemState::Offered));
            assert_eq!(state_of(&cancelled, 1), Some(DiscItemState::Offered));
            assert!(matches!(
                bench.engine.also_copy(&cancelled.id, &[5]),
                Err(CommandError::WrongState)
            ));
            bench.engine.shutdown();
        }

        /// A disc of three Blackadder episodes and the title that plays
        /// them all, which the fake MakeMKV copies one by one, each as
        /// itself.
        fn disc_of_episodes(tools: &Path) {
            disc_of_episodes_and(tools, None);
        }

        /// [`disc_of_episodes`], with a title of `fourth` seconds in place
        /// of the one that plays them all, when given.
        fn disc_of_episodes_and(tools: &Path, fourth: Option<(&str, u32)>) {
            let episodes = [
                (0, "0:34:02", 2042),
                (1, "0:33:41", 2021),
                (2, "0:33:05", 1985),
            ];
            let all_secs: u32 = episodes.iter().map(|(_, _, secs)| secs).sum();
            let mut scan: String = SCAN
                .lines()
                .filter(|line| !line.starts_with("TINFO:") && !line.starts_with("SINFO:"))
                .map(|line| {
                    line.replace("TCOUNT:5", "TCOUNT:4")
                        .replace("The Fisher King", "Blackadder")
                        + "\n"
                })
                .collect();
            let of_the_film: Vec<&str> = SCAN
                .lines()
                .filter(|line| line.starts_with("TINFO:0,") || line.starts_with("SINFO:0,"))
                .collect();
            let all = fourth.map_or((3, "1:40:48", all_secs), |(length, secs)| (3, length, secs));
            for (title, length, secs) in episodes.into_iter().chain([all]) {
                let bytes = u64::from(secs) * 650_000;
                for line in &of_the_film {
                    scan.push_str(
                        &line
                            .replacen("INFO:0,", &format!("INFO:{title},"), 1)
                            .replace("2:11:49", length)
                            .replace("\"7051618304\"", &format!("\"{bytes}\""))
                            .replace("The Fisher King-A5_t00", &format!("Blackadder_t{title:02}"))
                            .replace("The Fisher King", "Blackadder"),
                    );
                    scan.push('\n');
                }
                fs::write(tools.join(format!("title-{title}.mkv")), mkv_claiming(secs)).unwrap();
            }
            fs::write(tools.join("scan.txt"), scan).unwrap();
        }

        #[tokio::test]
        async fn a_tv_disc_stopped_part_way_keeps_the_episodes_copied_when_asked() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_of_episodes(tools);
                    fs::write(tools.join("hold-title-2"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            assert_eq!(ripping.kind, Some(JobKind::Tv));
            bench.copying(&["0", "1", "2"]).await;

            bench.engine.stop_and_keep(&ripping.id).unwrap();

            let kept = bench
                .job_when("left ripping", |job| {
                    !matches!(
                        job.state,
                        JobState::Scanning | JobState::Identifying | JobState::Ripping
                    )
                })
                .await;
            // Its season was not known, so it waits in review as any
            // such disc would, with the two episodes copied.
            assert_eq!(
                (kept.state, kept.review),
                (JobState::NeedsReview, Some(ReviewReason::Tv))
            );
            assert_eq!(
                bench.copied(),
                ["0", "1", "2"],
                "nothing more was asked for"
            );
            let copied: Vec<u32> = kept
                .titles
                .iter()
                .filter(|t| t.file.as_ref().is_some_and(|f| f.is_file()))
                .map(|t| t.title_id)
                .collect();
            assert_eq!(copied, [0, 1], "the episode being copied is not kept");
            assert!(!kept.staging_dir.join("t02").exists());
            let missing = kept.missing.unwrap_or_default();
            assert!(
                missing.starts_with("You stopped the copy after 2 of 3 episodes."),
                "{missing}"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tv_disc_copied_in_one_run_keeps_the_episodes_finished_when_stopped() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    // A short trailer beside the episodes: cheaper to copy
                    // than reading the disc again for each episode.
                    disc_of_episodes_and(tools, Some(("0:01:00", 60)));
                    fs::write(tools.join("all-titles"), "0 1 2 3").unwrap();
                    fs::write(tools.join("hold-title-2"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            assert_eq!(ripping.kind, Some(JobKind::Tv));
            bench.copying(&["all"]).await;
            let all = ripping.staging_dir.join(pipeline::ALL_TITLES_DIR);
            eventually("two episodes are copied", || {
                all.join("The Fisher King_t01.mkv").is_file()
            })
            .await;

            bench.engine.stop_and_keep(&ripping.id).unwrap();

            let kept = bench
                .job_when("left ripping", |job| {
                    !matches!(
                        job.state,
                        JobState::Scanning | JobState::Identifying | JobState::Ripping
                    )
                })
                .await;
            assert_eq!(
                (kept.state, kept.review),
                (JobState::NeedsReview, Some(ReviewReason::Tv))
            );
            assert_eq!(bench.copied(), ["all"], "nothing more was asked for");
            let copied: Vec<u32> = kept
                .titles
                .iter()
                .filter(|t| t.file.as_ref().is_some_and(|f| f.is_file()))
                .map(|t| t.title_id)
                .collect();
            assert_eq!(copied, [0, 1], "the episodes the run finished are kept");
            assert!(!all.exists(), "the rest of the run is gone");
            let missing = kept.missing.unwrap_or_default();
            assert!(
                missing.starts_with("You stopped the copy after 2 of 3 episodes."),
                "{missing}"
            );
            bench.engine.shutdown();
        }

        /// [`disc_of_episodes`], labelled as Blackadder's first disc of
        /// series 1: its three episodes are placed as 1 to 3 before they
        /// are copied, and filed unseen.
        fn first_disc_of_blackadder(tools: &Path) {
            disc_of_episodes(tools);
            let label = "BLACKADDER_SEASON_1_DISC_1";
            for file in ["scan.txt", "drives.txt"] {
                let text = fs::read_to_string(tools.join(file))
                    .unwrap()
                    .replace("\"DVD_VIDEO\"", &format!("\"{label}\""))
                    .replace("\"Blackadder\"", &format!("\"{label}\""));
                fs::write(tools.join(file), text).unwrap();
            }
        }

        /// The episodes filed in Blackadder's series 1 folder.
        fn filed_episodes(shows: &Path) -> Vec<String> {
            let season = shows.join("Blackadder (1983) [tmdbid-7246]/Season 01");
            let mut names: Vec<String> = fs::read_dir(season)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }

        #[tokio::test]
        async fn a_placed_tv_disc_said_to_be_the_wrong_episodes_while_it_copies_waits_in_review() {
            let mut bench = Bench::start_in(
                &[],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    first_disc_of_blackadder(tools);
                    fs::write(tools.join("hold-title-1"), "").unwrap();
                },
            );
            let tools = bench.tools();
            let ripping = bench.job_in(JobState::Ripping).await;
            assert_eq!(ripping.kind, Some(JobKind::Tv));
            assert!(
                ripping.titles.iter().all(|t| t.target.is_some()),
                "placed before it is copied: {:?}",
                ripping.titles
            );

            bench.engine.doubt_match(&ripping.id, true).unwrap();
            assert!(bench.engine.job(&ripping.id).unwrap().doubted);
            fs::remove_file(tools.join("hold-title-1")).unwrap();

            let after = bench
                .job_when("left ripping", |job| job.state != JobState::Ripping)
                .await;
            assert_eq!(
                (after.state, after.review),
                (JobState::NeedsReview, Some(ReviewReason::Tv))
            );
            assert_eq!(bench.copied(), ["0", "1", "2"], "the copy carried on");
            assert!(
                after
                    .titles
                    .iter()
                    .all(|t| t.file.as_ref().is_some_and(|f| f.is_file()))
            );
            assert!(after.titles.iter().all(|t| t.target.is_none()));
            assert_eq!(filed_episodes(&bench.shows), Vec::<String>::new());
            assert!(bench.notices().contains(&NoticeKind::NeedsReview));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_placed_tv_disc_not_doubted_is_filed_unseen() {
            // As above, without the doubt: what makes the difference.
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    first_disc_of_blackadder(tools);
                },
            );
            let done = bench
                .job_when("left ripping", |job| {
                    !matches!(
                        job.state,
                        JobState::Scanning
                            | JobState::Identifying
                            | JobState::Ripping
                            | JobState::Moving
                    )
                })
                .await;
            assert_eq!(done.state, JobState::Done, "{done:#?}");
            assert_eq!(filed_episodes(&bench.shows).len(), 3);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn episodes_kept_from_a_doubted_tv_disc_wait_in_review() {
            let bench = Bench::start_in(
                &[],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    first_disc_of_blackadder(tools);
                    fs::write(tools.join("hold-title-2"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.copying(&["0", "1", "2"]).await;
            bench.engine.doubt_match(&ripping.id, true).unwrap();

            bench.engine.stop_and_keep(&ripping.id).unwrap();

            let kept = bench
                .job_when("left ripping", |job| job.state != JobState::Ripping)
                .await;
            assert_eq!(
                (kept.state, kept.review),
                (JobState::NeedsReview, Some(ReviewReason::Tv))
            );
            let copied: Vec<u32> = kept
                .titles
                .iter()
                .filter(|t| t.file.as_ref().is_some_and(|f| f.is_file()))
                .map(|t| t.title_id)
                .collect();
            assert_eq!(copied, [0, 1]);
            assert!(
                kept.titles.iter().all(|t| t.target.is_none()),
                "the episode not copied is not taken for one filed"
            );
            assert_eq!(filed_episodes(&bench.shows), Vec::<String>::new());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn only_a_tv_disc_can_be_stopped_keeping_what_is_copied() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| fs::write(tools.join("hold-title-0"), "").unwrap(),
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            assert!(matches!(
                bench.engine.stop_and_keep(&ripping.id),
                Err(CommandError::WrongState)
            ));
            bench.engine.cancel_rip(Some(&ripping.id));
            bench.job_in(JobState::Cancelled).await;
            bench.engine.shutdown();
        }

        /// Something else on the Fisher King disc, as a job lists it.
        fn on_the_disc(
            movies: &Path,
            title_id: u32,
            name: &str,
            secs: u32,
            state: DiscItemState,
        ) -> DiscItem {
            let folder = movies.join(FILM_FOLDER);
            let (kind, target) = if title_id == 5 {
                (DiscItemKind::Cut, movies.join(LONGER_CUT))
            } else {
                (
                    DiscItemKind::Extra,
                    folder.join(format!("extras/{name}.mkv")),
                )
            };
            DiscItem {
                title_id,
                kind,
                name: name.to_owned(),
                group: None,
                duration_secs: Some(secs),
                size_bytes: Some(1_000_000),
                target,
                state,
            }
        }

        #[tokio::test]
        async fn a_film_is_kept_when_the_app_closed_while_more_was_being_copied_after_it() {
            let mut bench = Bench::start_with(&[FISHER_KING], true, false, |movies, staging| {
                let mut jobs = left_ripping(movies, staging, Some(&mkv_claiming(7909)));
                let job = &mut jobs[0];
                let dir = job.staging_dir.clone();
                // The film's own copy was over, and recorded as it ended.
                job.titles[0].file = Some(dir.join("t00/B1_t00.mkv"));
                job.rip_started_at = Some(1_700_000_100);
                job.also_on_disc = vec![
                    on_the_disc(movies, 5, "Longer Cut", 8830, DiscItemState::Copying),
                    on_the_disc(movies, 1, "Extra 1", 136, DiscItemState::Copying),
                    on_the_disc(movies, 2, "Extra 2", 164, DiscItemState::Wanted),
                    on_the_disc(movies, 3, "Extra 3", 149, DiscItemState::Offered),
                ];
                // MakeMKV had finished one of the two and was part-way
                // through the other.
                fs::create_dir_all(dir.join("t05")).unwrap();
                fs::write(dir.join("t05/C1_t05.mkv"), b"half a cut").unwrap();
                fs::create_dir_all(dir.join("t01")).unwrap();
                fs::write(dir.join("t01/B1_t01.mkv"), mkv_claiming(136)).unwrap();
                jobs
            });

            let job = bench.job_in(JobState::Done).await;

            assert_eq!(
                job.id, "1700000000-dvd-video",
                "the earlier job, not a new one"
            );
            let film = bench.movies.join(FILED_AS);
            assert_eq!(fs::read(&film).unwrap(), mkv_claiming(7909));
            assert_eq!(job.target.as_deref(), Some(film.as_path()));
            assert!(!bench.movies.join(LONGER_CUT).exists());
            assert_eq!(state_of(&job, 5), Some(DiscItemState::Failed));
            // The one that was whole is kept and filed too.
            assert_eq!(state_of(&job, 1), Some(DiscItemState::Copied));
            assert_eq!(
                fs::read(&job.also_on_disc[1].target).unwrap(),
                mkv_claiming(136)
            );
            // The disc is done with, so what was ticked and never begun is
            // on offer as before.
            assert_eq!(state_of(&job, 2), Some(DiscItemState::Offered));
            assert_eq!(state_of(&job, 3), Some(DiscItemState::Offered));
            assert_eq!(title_ids(&job), [0, 1]);
            assert!(job.note.unwrap().contains("The film was kept"));
            assert!(!job.staging_dir.exists(), "the half-copied cut is gone");
            assert_eq!(
                bench.ejects.load(Ordering::SeqCst),
                1,
                "the disc is ejected"
            );
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(bench.engine.snapshot().jobs.len(), 1, "not ripped again");
            assert!(bench.notices().contains(&NoticeKind::Done));
            assert!(matches!(
                bench.engine.also_copy(&job.id, &[3]),
                Err(CommandError::WrongState)
            ));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_already_filed_is_done_when_the_rest_of_its_rip_is_deleted_by_hand() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    // Filing was stopped after the film and before its
                    // other cut, which has since been deleted.
                    let film = movies.join(FILED_AS);
                    fs::create_dir_all(film.parent().unwrap()).unwrap();
                    fs::write(&film, b"the film").unwrap();
                    let mut jobs = left_ripping(movies, staging, None);
                    let job = &mut jobs[0];
                    fs::create_dir_all(&job.staging_dir).unwrap();
                    job.state = JobState::FilingStopped;
                    job.titles.push(RippedTitle {
                        replaces: None,
                        title_id: 5,
                        duration_secs: Some(8830),
                        size_bytes: None,
                        file: Some(job.staging_dir.join("t05/C1_t05.mkv")),
                        target: Some(movies.join(LONGER_CUT)),
                    });
                    jobs
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );

            bench.engine.forget_deleted_rips();

            let job = bench.job_in(JobState::Done).await;
            assert_eq!(job.target, Some(bench.movies.join(FILED_AS)));
            assert!(job.titles.iter().all(|t| t.file.is_none()));
            assert!(job.note.unwrap().contains("The film is filed"));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn discarding_a_rip_whose_film_is_filed_keeps_the_film_and_leaves_it_dealt_with() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    // The film was filed, then its other cut failed to go.
                    let film = movies.join(FILED_AS);
                    fs::create_dir_all(film.parent().unwrap()).unwrap();
                    fs::write(&film, b"the film").unwrap();
                    let mut jobs = left_ripping(movies, staging, None);
                    let job = &mut jobs[0];
                    let cut = job.staging_dir.join("t05/C1_t05.mkv");
                    fs::create_dir_all(cut.parent().unwrap()).unwrap();
                    fs::write(&cut, b"the longer cut").unwrap();
                    job.state = JobState::Failed;
                    job.error = Some("The library ran out of room.".into());
                    job.titles.push(RippedTitle {
                        replaces: None,
                        title_id: 5,
                        duration_secs: Some(8830),
                        size_bytes: None,
                        file: Some(cut),
                        target: Some(movies.join(LONGER_CUT)),
                    });
                    jobs
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let job = bench.job_in(JobState::Failed).await;

            bench.engine.discard_job(&job.id).unwrap();

            let job = bench.job_in(JobState::Done).await;
            assert_eq!(job.target, Some(bench.movies.join(FILED_AS)));
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            assert!(!bench.movies.join(LONGER_CUT).exists());
            assert!(!job.staging_dir.exists(), "staging is emptied");
            assert!(job.titles.iter().all(|t| t.file.is_none()));
            assert_eq!(job.error, None);
            assert!(job.note.as_deref().unwrap().contains("The film is filed"));
            // Put back in, the disc is not ripped again.
            let handled = Handled {
                label: job.label.clone(),
                mark: None,
                hash: None,
                job: Some(job.id.clone()),
            };
            assert!(dealt_with(&bench.engine.snapshot().jobs, &handled));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tick_after_the_last_look_for_ticks_is_refused() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            // The disc's task looks for ticks and finds none: the offer is
            // closed with that look.
            let (taken, dropped) =
                bench
                    .engine
                    .take_wanted(&ripping.id, &CancellationToken::new(), true);
            assert!(taken.is_empty() && dropped.is_empty());
            assert!(matches!(
                bench.engine.also_copy(&ripping.id, &[5]),
                Err(CommandError::WrongState)
            ));
            assert_eq!(
                state_of(&job_named(&bench, &ripping.id), 5),
                Some(DiscItemState::Offered)
            );
            fs::remove_file(bench.tools().join("hold-title-0")).unwrap();
            bench.job_in(JobState::Done).await;
            assert_eq!(bench.copied(), ["0"]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_title_unticked_while_the_film_copies_is_not_copied() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[5, 1]).unwrap();
            // The whole set is sent each time: one left out is unticked.
            bench.engine.also_copy(&ripping.id, &[5]).unwrap();
            let ticked = job_named(&bench, &ripping.id);
            assert_eq!(state_of(&ticked, 5), Some(DiscItemState::Wanted));
            assert_eq!(state_of(&ticked, 1), Some(DiscItemState::Offered));

            fs::remove_file(bench.tools().join("hold-title-0")).unwrap();
            let done = bench.job_in(JobState::Done).await;
            assert_eq!(bench.copied(), ["0", "5"]);
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Copied));
            assert_eq!(state_of(&done, 1), Some(DiscItemState::Offered));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_tick_made_while_a_title_fails_to_copy_after_the_film_is_still_copied() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                    fs::write(tools.join("hold-title-5"), "").unwrap();
                    fs::write(tools.join("fail-title-5"), "").unwrap();
                },
            );
            let tools = bench.tools();
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[5]).unwrap();
            fs::remove_file(tools.join("hold-title-0")).unwrap();
            bench.copying(&["0", "5"]).await;
            // Ticked while the cut's copy runs, alone in its pass.
            bench.engine.also_copy(&ripping.id, &[2]).unwrap();
            fs::remove_file(tools.join("hold-title-5")).unwrap();

            let done = bench.job_in(JobState::Done).await;
            // One title that would not copy says nothing of the disc.
            assert_eq!(bench.copied(), ["0", "5", "2"]);
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Failed));
            assert_eq!(state_of(&done, 2), Some(DiscItemState::Copied));
            assert_eq!(
                fs::read(&done.also_on_disc[2].target).unwrap(),
                mkv_claiming(164)
            );
            assert!(bench.movies.join(FILED_AS).is_file());
            let missing = done.missing.unwrap();
            assert!(missing.contains("Longer Cut"), "{missing}");
            assert!(!missing.contains("Extra 2"), "{missing}");
            assert_eq!(bench.notices(), vec![NoticeKind::Failed, NoticeKind::Done]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_that_goes_bad_after_the_film_ends_the_copying_and_says_what_was_lost() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                    fs::write(tools.join("hold-title-5"), "").unwrap();
                    fs::write(tools.join("unreadable-title-5"), "").unwrap();
                },
            );
            let tools = bench.tools();
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[5]).unwrap();
            fs::remove_file(tools.join("hold-title-0")).unwrap();
            bench.copying(&["0", "5"]).await;
            bench.engine.also_copy(&ripping.id, &[5, 1]).unwrap();
            fs::remove_file(tools.join("hold-title-5")).unwrap();

            let done = bench.job_in(JobState::Done).await;
            // Tried once more, as any disc that will not open is, and then
            // nothing more is asked of it.
            assert_eq!(bench.copied(), ["0", "5", "5"]);
            assert!(bench.movies.join(FILED_AS).is_file(), "the film is filed");
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Failed));
            // Accepted, never begun, and not quietly put back on offer.
            assert_eq!(state_of(&done, 1), Some(DiscItemState::Failed));
            assert_eq!(title_ids(&done), [0]);
            let missing = done.missing.unwrap();
            assert!(missing.contains("Longer Cut"), "{missing}");
            assert!(missing.contains("Extra 1"), "{missing}");
            assert_eq!(bench.notices(), vec![NoticeKind::Failed, NoticeKind::Done]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn nothing_more_is_copied_from_the_disc_of_a_film_said_to_be_wrong() {
            let mut bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |_, _| Vec::new(),
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("hold-title-0"), "").unwrap();
                },
            );
            let ripping = bench.job_in(JobState::Ripping).await;
            bench.engine.also_copy(&ripping.id, &[5]).unwrap();
            bench.engine.doubt_match(&ripping.id, true).unwrap();
            // In review, whatever is not the film is deleted when it is
            // named, so nothing more is taken on.
            assert!(matches!(
                bench.engine.also_copy(&ripping.id, &[5, 1]),
                Err(CommandError::WrongState)
            ));
            fs::remove_file(bench.tools().join("hold-title-0")).unwrap();

            let review = bench.job_in(JobState::NeedsReview).await;
            assert_eq!(bench.copied(), ["0"]);
            assert_eq!(state_of(&review, 5), Some(DiscItemState::Offered));
            assert_eq!(title_ids(&review), [0]);
            assert!(!bench.notices().contains(&NoticeKind::Failed));

            // Named in review: what the disc was first taken to hold no
            // longer stands.
            let choice = review.choice.clone().unwrap();
            bench.engine.resolve_review(&review.id, 0, choice).unwrap();
            let done = bench.job_in(JobState::Done).await;
            assert!(done.also_on_disc.is_empty());
            bench.engine.shutdown();
        }

        /// The Fisher King filed before, with whatever `film` holds, and its
        /// disc put back in with bonus features wanted.
        fn filed_and_back_in(film: Vec<u8>, tools_setup: impl FnOnce(&Path)) -> Bench {
            Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                move |movies, _| {
                    let filed = movies.join(FILED_AS);
                    fs::create_dir_all(filed.parent().unwrap()).unwrap();
                    fs::write(&filed, film).unwrap();
                    Vec::new()
                },
                |tools| {
                    disc_with_two_cuts(tools);
                    fs::write(tools.join("extras"), "").unwrap();
                    tools_setup(tools);
                },
            )
        }

        #[tokio::test]
        async fn a_filed_film_is_ripped_again_for_its_bonus_features_alone() {
            // Nothing the app can read of the filed copy says it differs.
            let mut bench = filed_and_back_in(b"the film".to_vec(), |_| {});

            let done = bench.job_in(JobState::Done).await;

            assert_eq!(bench.copied(), ["1", "2", "3", "4"]);
            let film = bench.movies.join(FILED_AS);
            assert_eq!(fs::read(&film).unwrap(), b"the film", "left alone");
            for n in 1..=4 {
                let extra = bench
                    .movies
                    .join(FILM_FOLDER)
                    .join(format!("extras/Extra {n}.mkv"));
                assert!(extra.is_file(), "{extra:?}");
            }
            assert_eq!(done.main_title, Some(0));
            assert_eq!(
                done.target.as_deref(),
                Some(film.as_path()),
                "the film is shown, where it was filed"
            );
            assert_eq!(state_of(&done, 5), Some(DiscItemState::Offered));
            assert_eq!(done.error, None);
            assert_eq!(bench.notices(), vec![NoticeKind::Done]);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_filed_film_is_filed_with_the_bonus_features_that_did_copy() {
            let mut bench = filed_and_back_in(b"the film".to_vec(), |tools| {
                fs::write(tools.join("fail-title-1"), "").unwrap();
            });

            let done = bench.job_in(JobState::Done).await;

            // The film was not among what was ripped, so one bonus feature
            // that would not copy is not the film going missing.
            assert_eq!(done.error, None);
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            let extras = bench.movies.join(FILM_FOLDER).join("extras");
            assert!(!extras.join("Extra 1.mkv").exists());
            for n in 2..=4 {
                assert!(extras.join(format!("Extra {n}.mkv")).is_file());
            }
            assert_eq!(done.target, Some(bench.movies.join(FILED_AS)));
            assert!(done.missing.unwrap().contains("Extra 1"));
            assert_eq!(bench.notices(), vec![NoticeKind::Failed, NoticeKind::Done]);
            bench.engine.shutdown();
        }

        /// What becomes of a disc whose film was filed from another disc at
        /// a clearly different length, with bonus features wanted or not.
        async fn filed_at_another_length(extras: bool) -> (Job, Vec<String>) {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, _| {
                    let filed = movies.join(FILED_AS);
                    fs::create_dir_all(filed.parent().unwrap()).unwrap();
                    fs::write(&filed, mkv_claiming(5000)).unwrap();
                    Vec::new()
                },
                move |tools| {
                    disc_with_two_cuts(tools);
                    if extras {
                        fs::write(tools.join("extras"), "").unwrap();
                    }
                },
            );
            let job = bench
                .job_when("settled", |job| {
                    matches!(job.state, JobState::Done | JobState::NeedsReview)
                })
                .await;
            let copied = bench.copied();
            bench.engine.shutdown();
            (job, copied)
        }

        #[tokio::test]
        async fn a_film_filed_at_another_length_is_ripped_whatever_else_is_wanted() {
            let (without, copied_without) = filed_at_another_length(false).await;
            let (with, copied_with) = filed_at_another_length(true).await;
            for (job, copied) in [(&without, &copied_without), (&with, &copied_with)] {
                assert_eq!(job.state, JobState::NeedsReview);
                assert_eq!(job.review, Some(ReviewReason::Conflict));
                assert!(job.in_the_way.is_some(), "the filed copy is in its way");
                assert_eq!(title_ids(job), [0]);
                assert_eq!(copied, &["0"]);
                assert!(job.also_on_disc.is_empty());
            }
        }

        #[tokio::test]
        async fn a_film_asked_for_again_is_ripped_whatever_else_is_wanted() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, _| {
                    let filed = movies.join(FILED_AS);
                    fs::create_dir_all(filed.parent().unwrap()).unwrap();
                    fs::write(&filed, b"an earlier rip").unwrap();
                    Vec::new()
                },
                disc_with_two_cuts,
            );
            // Bonus features are wanted from the next disc on. This one has
            // begun with the settings as they were, so is passed over: the
            // film is there, at no known difference. Saving now, not once it
            // is done, leaves the drive loop no time to start the disc again
            // with the old settings.
            let wait = async {
                while bench.engine.snapshot().jobs.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap();
            let mut settings = bench.engine.settings();
            settings.extras = true;
            bench.engine.save_settings(settings).unwrap();
            let skipped = bench.job_in(JobState::Done).await;
            assert!(skipped.note.unwrap().contains("Already in the library"));
            let wait = async {
                while bench.engine.lock().finished_discs == 0 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .unwrap();

            // The film is asked for again before the disc goes back in.
            // Looking at whether it is wanted again, before the bonus
            // features are planned, must not use the asking up.
            bench.engine.rip_anyway(&skipped.id).unwrap();
            fs::write(bench.tools().join("disc-mark"), "second").unwrap();
            fs::write(bench.tools().join("drives.txt"), DRIVES_INSERTED).unwrap();
            let held = bench.job_in(JobState::NeedsReview).await;

            assert_eq!(held.review, Some(ReviewReason::Conflict));
            assert_eq!(
                held.in_the_way.as_ref().unwrap().path,
                bench.movies.join(FILED_AS)
            );
            assert_eq!(title_ids(&held), [0], "the film, as with nothing more");
            assert_eq!(bench.copied(), ["0"], "and not the bonus features");
            assert!(held.also_on_disc.is_empty());
            assert!(!bench.movies.join(FILM_FOLDER).join("extras").exists());
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_film_is_kept_when_the_app_closed_after_the_film_and_a_bonus_feature_failed() {
            let bench = Bench::start_with(&[FISHER_KING], true, false, |movies, staging| {
                let mut jobs = left_ripping(movies, staging, Some(&mkv_claiming(7909)));
                let job = &mut jobs[0];
                let dir = job.staging_dir.clone();
                job.titles[0].file = Some(dir.join("t00/B1_t00.mkv"));
                job.rip_started_at = Some(1_700_000_100);
                // Wanted from the start, and it did not come off.
                job.titles.push(RippedTitle {
                    replaces: None,
                    title_id: 2,
                    duration_secs: Some(164),
                    size_bytes: None,
                    file: None,
                    target: Some(movies.join(FILM_FOLDER).join("extras/Extra 2.mkv")),
                });
                job.also_on_disc = vec![on_the_disc(
                    movies,
                    5,
                    "Longer Cut",
                    8830,
                    DiscItemState::Copying,
                )];
                fs::create_dir_all(dir.join("t05")).unwrap();
                fs::write(dir.join("t05/C1_t05.mkv"), b"half a cut").unwrap();
                jobs
            });

            let job = bench.job_in(JobState::Done).await;

            assert_eq!(job.id, "1700000000-dvd-video", "kept, not ripped again");
            assert_eq!(
                fs::read(bench.movies.join(FILED_AS)).unwrap(),
                mkv_claiming(7909)
            );
            assert!(
                !bench
                    .movies
                    .join(FILM_FOLDER)
                    .join("extras/Extra 2.mkv")
                    .exists()
            );
            assert_eq!(state_of(&job, 5), Some(DiscItemState::Failed));
            assert!(!bench.movies.join(LONGER_CUT).exists());
            assert!(!job.staging_dir.exists(), "the half-copied cut is gone");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn looking_a_film_up_again_files_the_other_cut_it_copied_too() {
            let bench = Bench::start_in(
                &[FISHER_KING],
                true,
                false,
                |movies, staging| {
                    let dir = staging.join("1-dvd-video");
                    let film = dir.join("t00/title_t00.mkv");
                    let cut = dir.join("t05/title_t05.mkv");
                    for (file, what) in [(&film, "the film"), (&cut, "the other cut")] {
                        fs::create_dir_all(file.parent().unwrap()).unwrap();
                        fs::write(file, what).unwrap();
                    }
                    // Title 5 is its own title set on this disc.
                    let log = dir.join(pipeline::SCAN_LOG_FILE);
                    fs::write(
                        &log,
                        scan_with_a_longer_cut()
                            .replace("TINFO:5,24,0,\"01\"", "TINFO:5,24,0,\"06\""),
                    )
                    .unwrap();
                    let mut job = Job::new("1-dvd-video".into(), "DVD_VIDEO".into(), dir, 1);
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::SeveralFeatures);
                    job.kind = Some(JobKind::Movie);
                    job.main_title = Some(5);
                    job.disc_hash = Some("0123456789ABCDEF".into());
                    job.scan_log = Some(log);
                    job.titles = [(0, film, 7909), (5, cut, 8830)]
                        .into_iter()
                        .map(|(id, file, secs)| RippedTitle {
                            replaces: None,
                            title_id: id,
                            duration_secs: Some(secs),
                            size_bytes: None,
                            file: Some(file),
                            target: None,
                        })
                        .collect();
                    // Drawn up for the disc as first read.
                    job.also_on_disc = vec![on_the_disc(
                        movies,
                        1,
                        "Extra 1",
                        136,
                        DiscItemState::Offered,
                    )];
                    vec![job]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            );
            let mut settings = bench.engine.settings();
            settings.discdb = true;
            bench.engine.save_settings(settings).unwrap();
            let main = |index: u32, source: &str, secs: u32, title: &str| RecordTitle {
                index,
                source_file: Some(source.into()),
                duration_secs: Some(secs),
                size_bytes: None,
                item: Some(RecordItem {
                    title: title.into(),
                    kind: ItemKind::MainMovie,
                    season: None,
                    episodes: None,
                }),
            };
            let host = FakeHost {
                tools: PathBuf::new(),
                films: vec![FISHER_KING],
                shows: FakeTv::default,
                record: Some(DiscRecord {
                    content_hash: "0123456789ABCDEF".into(),
                    media: RecordMedia {
                        title: "The Fisher King".into(),
                        year: Some(1991),
                        kind: MediaKind::Movie,
                        tmdb_id: Some(177),
                    },
                    release: None,
                    disc: None,
                    titles: vec![
                        main(0, "01", 7909, "The Fisher King"),
                        main(1, "06", 8830, "The Fisher King Director's Cut"),
                    ],
                }),
                ejects: Arc::default(),
                leftover: Arc::default(),
                stuck_tray: Arc::default(),
                subtitles: None,
            };

            assert!(
                bench
                    .engine
                    .identify_again(&host, "1-dvd-video")
                    .await
                    .unwrap()
            );
            let job = bench.job_in(JobState::Done).await;
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            // Already off the disc, so filed rather than thrown away, though
            // other cuts are not asked for.
            let cut = bench
                .movies
                .join(FILM_FOLDER)
                .join(format!("{FILM_FOLDER} - Director's Cut.mkv"));
            assert_eq!(fs::read(&cut).unwrap(), b"the other cut");
            assert!(job.also_on_disc.is_empty());
            bench.engine.shutdown();
        }

        /// A disc with two feature-length titles waiting in review: title 0
        /// holds "the film", title 5 "the other cut". With `in_library`, the
        /// films folder holds that under the film's name already; with
        /// `library_ready` false, it can't be filed into yet.
        fn two_cuts_waiting(in_library: Option<&'static [u8]>, library_ready: bool) -> Bench {
            Bench::start_in(
                &[FISHER_KING],
                library_ready,
                false,
                move |movies, staging| {
                    if let Some(there) = in_library {
                        let filed = movies.join(FILED_AS);
                        fs::create_dir_all(filed.parent().unwrap()).unwrap();
                        fs::write(filed, there).unwrap();
                    }
                    let dir = staging.join("1-dvd-video");
                    let mut job =
                        Job::new("1-dvd-video".into(), "DVD_VIDEO".into(), dir.clone(), 1);
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::SeveralFeatures);
                    job.kind = Some(JobKind::Movie);
                    job.main_title = Some(0);
                    job.titles = [(0, "the film", 7909), (5, "the other cut", 8830)]
                        .into_iter()
                        .map(|(id, what, secs)| {
                            let file = dir.join(format!("t{id:02}/title_t{id:02}.mkv"));
                            fs::create_dir_all(file.parent().unwrap()).unwrap();
                            fs::write(&file, what).unwrap();
                            RippedTitle {
                                replaces: None,
                                title_id: id,
                                duration_secs: Some(secs),
                                size_bytes: Some(what.len() as u64),
                                file: Some(file),
                                target: None,
                            }
                        })
                        .collect();
                    vec![job]
                },
                |tools| fs::write(tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap(),
            )
        }

        fn fisher_king() -> MovieChoice {
            MovieChoice {
                tmdb_id: 177,
                title: "The Fisher King".into(),
                year: Some(1991),
                poster_path: None,
            }
        }

        /// Wait until the bench's job is held in review by a clash.
        async fn clashed(bench: &Bench) -> Job {
            let wait = async {
                loop {
                    let job = bench.engine.snapshot().jobs[0].clone();
                    if job.review == Some(ReviewReason::Conflict) {
                        return job;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), wait)
                .await
                .expect("never held by a clash")
        }

        #[tokio::test]
        async fn a_title_not_chosen_is_kept_until_the_film_is_filed() {
            // The library isn't there to file into at first.
            let bench = two_cuts_waiting(None, false);
            let job = bench.engine.snapshot().jobs[0].clone();
            let (film, cut) = (
                job.titles[0].file.clone().unwrap(),
                job.titles[1].file.clone().unwrap(),
            );
            bench
                .engine
                .resolve_review(&job.id, 0, fisher_king())
                .unwrap();
            // Set aside, not deleted, while the film waits to be filed.
            let waiting = bench.job_in(JobState::WaitingForLibrary).await;
            assert_eq!(title_ids(&waiting), [0]);
            assert_eq!(
                waiting
                    .set_aside
                    .iter()
                    .map(|t| t.title_id)
                    .collect::<Vec<_>>(),
                [5]
            );
            assert!(cut.is_file());

            bench
                .engine
                .use_movies_folder(&bench.movies, false)
                .unwrap();
            let done = bench.job_in(JobState::Done).await;
            assert_eq!(fs::read(bench.movies.join(FILED_AS)).unwrap(), b"the film");
            assert!(done.set_aside.is_empty());
            assert!(!film.exists() && !cut.exists());
            assert!(!job.staging_dir.exists(), "its staging folder is gone");
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn after_a_clash_a_title_set_aside_can_be_chosen_instead() {
            // The library has the other cut already, under the film's name.
            let bench = two_cuts_waiting(Some(b"the other cut"), true);
            let job = bench.engine.snapshot().jobs[0].clone();
            let cut = job.titles[1].file.clone().unwrap();
            bench
                .engine
                .resolve_review(&job.id, 0, fisher_king())
                .unwrap();
            let held = clashed(&bench).await;
            assert_eq!(held.state, JobState::NeedsReview);
            assert!(cut.is_file(), "the other cut is still there to choose");
            assert_eq!(
                held.set_aside
                    .iter()
                    .map(|t| t.title_id)
                    .collect::<Vec<_>>(),
                [5]
            );

            // The other cut is the very file the library has, so it is
            // filed at once, and the title chosen first, set aside in its
            // turn, is deleted with it.
            bench
                .engine
                .resolve_review(&job.id, 5, fisher_king())
                .unwrap();
            let done = bench.job_in(JobState::Done).await;
            assert_eq!(done.main_title, Some(5));
            assert_eq!(
                fs::read(bench.movies.join(FILED_AS)).unwrap(),
                b"the other cut"
            );
            assert!(done.set_aside.is_empty());
            assert!(
                !job.staging_dir.exists(),
                "both titles are gone from staging"
            );
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn titles_set_aside_survive_a_restart_and_go_when_the_rip_is_discarded() {
            let bench = two_cuts_waiting(Some(b"a different film"), true);
            let job = bench.engine.snapshot().jobs[0].clone();
            let cut = job.titles[1].file.clone().unwrap();
            bench
                .engine
                .resolve_review(&job.id, 0, fisher_king())
                .unwrap();
            clashed(&bench).await;
            // Counted in what staging holds for review, and said when a
            // disc is refused for want of room.
            assert_eq!(
                bench.engine.set_aside_bytes(),
                b"the other cut".len() as u64
            );
            assert!(
                bench
                    .engine
                    .with_set_aside_room("No room.".into())
                    .starts_with("No room. Titles left out when rips were named take up 0.0 GB")
            );
            bench.engine.shutdown();

            let again = reopened(&bench);
            let held = again.snapshot().jobs[0].clone();
            assert_eq!(held.review, Some(ReviewReason::Conflict));
            assert_eq!(
                held.set_aside
                    .iter()
                    .map(|t| t.file.clone())
                    .collect::<Vec<_>>(),
                [Some(cut.clone())]
            );
            assert!(cut.is_file());
            // Still there to choose after the restart.
            let other = held.set_aside[0].title_id;
            assert_eq!(other, 5);

            again.discard_job(&job.id).unwrap();
            let discarded = again.snapshot().jobs[0].clone();
            assert_eq!(discarded.state, JobState::Discarded);
            assert!(discarded.set_aside.is_empty());
            assert!(!cut.exists());
            assert!(!job.staging_dir.exists());
            assert_eq!(
                fs::read(bench.movies.join(FILED_AS)).unwrap(),
                b"a different film",
                "the library is left alone"
            );
            assert_eq!(again.set_aside_bytes(), 0);
            again.shutdown();
        }

        #[tokio::test]
        async fn a_title_set_aside_is_forgotten_when_its_file_is_deleted() {
            let bench = two_cuts_waiting(Some(b"a different film"), true);
            let job = bench.engine.snapshot().jobs[0].clone();
            let cut = job.titles[1].file.clone().unwrap();
            bench
                .engine
                .resolve_review(&job.id, 0, fisher_king())
                .unwrap();
            clashed(&bench).await;
            fs::remove_file(&cut).unwrap();
            bench.engine.forget_deleted_rips();
            let held = bench.engine.snapshot().jobs[0].clone();
            assert!(held.set_aside.is_empty());
            assert_eq!(held.state, JobState::NeedsReview, "the film is still there");
            assert!(matches!(
                bench.engine.resolve_review(&job.id, 5, fisher_king()),
                Err(CommandError::UnknownTitle)
            ));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn joining_a_rip_onto_the_library_after_a_clash_deletes_what_it_set_aside() {
            // The library has the film's first disc under its name, so the
            // film chosen from this one, its second, clashes with it.
            let bench = two_cuts_waiting(Some(b"the first disc"), true);
            let job = bench.engine.snapshot().jobs[0].clone();
            let (part, cut) = (
                job.titles[0].file.clone().unwrap(),
                job.titles[1].file.clone().unwrap(),
            );
            bench
                .engine
                .resolve_review(&job.id, 0, fisher_king())
                .unwrap();
            clashed(&bench).await;
            // One title to join on, and the other cut set aside.
            let (film, joined_part, _) = bench.engine.joinable(&job.id).unwrap();
            assert_eq!(joined_part, part);
            assert!(cut.is_file());

            // What mkvmerge leaves: one longer film, and no part.
            fs::write(&film, "the first disc and the second").unwrap();
            fs::remove_file(&part).unwrap();
            bench.engine.joined_part(&job.id, &film, &job.staging_dir);

            let done = bench.engine.snapshot().jobs[0].clone();
            assert_eq!(done.state, JobState::Done);
            assert!(done.set_aside.is_empty());
            assert!(!cut.exists(), "the other cut is deleted with the join");
            assert!(!job.staging_dir.exists(), "its staging folder is gone");
            assert_eq!(bench.engine.set_aside_bytes(), 0);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn joining_onto_a_film_held_for_its_next_disc_deletes_what_either_set_aside() {
            let bench = two_cuts_waiting(None, true);
            let first = bench.engine.snapshot().jobs[0].clone();
            let held_cut = first.titles[1].file.clone().unwrap();
            // The first disc's film, held for its next disc, its other cut set aside.
            bench
                .engine
                .hold_for_next_disc(&first.id, 0, fisher_king())
                .unwrap();
            let held = bench.engine.snapshot().jobs[0].clone();
            assert_eq!(held.state, JobState::AwaitingPart);
            assert_eq!(
                held.set_aside
                    .iter()
                    .map(|t| t.title_id)
                    .collect::<Vec<_>>(),
                [5]
            );

            // The next disc, in review, with the part, a title not chosen
            // and one set aside before.
            let dir = bench.staging.join("2-next");
            let file = |id: u32| {
                let file = dir.join(format!("t{id:02}/title_t{id:02}.mkv"));
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, format!("title {id}")).unwrap();
                RippedTitle {
                    replaces: None,
                    title_id: id,
                    duration_secs: Some(3600),
                    size_bytes: Some(7),
                    file: Some(file),
                    target: None,
                }
            };
            let mut next = Job::new("2-next".into(), "FISHER_KING_D2".into(), dir.clone(), 1);
            next.state = JobState::NeedsReview;
            next.review = Some(ReviewReason::NotConfident);
            next.titles = vec![file(0), file(1)];
            next.set_aside = vec![file(2)];
            let staged: Vec<PathBuf> = next
                .titles
                .iter()
                .chain(&next.set_aside)
                .filter_map(|t| t.file.clone())
                .collect();
            bench.engine.lock().jobs.insert(0, next);

            // What mkvmerge leaves: the held film longer, and no part.
            let film = held.main_file().unwrap().clone();
            fs::write(&film, "the film and its second disc").unwrap();
            fs::remove_file(&staged[0]).unwrap();
            bench
                .engine
                .joined_onto_held("2-next", 0, &first.id, 9000, false);

            let held = job_named(&bench, &first.id);
            assert_eq!(held.discs, 2);
            assert_eq!(held.state, JobState::AwaitingPart);
            assert!(held.set_aside.is_empty(), "no longer one to choose");
            assert!(!held_cut.exists());
            assert!(film.is_file(), "the joined film is kept");
            let next = job_named(&bench, "2-next");
            assert_eq!(next.state, JobState::Done);
            assert!(next.set_aside.is_empty());
            assert!(staged.iter().all(|f| !f.exists()));
            assert!(!dir.exists(), "its staging folder is gone");
            assert_eq!(bench.engine.set_aside_bytes(), 0);
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn a_disc_refused_for_room_counts_what_rips_waiting_for_the_library_set_aside() {
            // The library is offline, so the film waits for it, its other
            // cut kept: not a rip in Needs review, so none is named.
            let bench = two_cuts_waiting(None, false);
            let job = bench.engine.snapshot().jobs[0].clone();
            bench
                .engine
                .resolve_review(&job.id, 0, fisher_king())
                .unwrap();
            bench.job_in(JobState::WaitingForLibrary).await;
            assert_eq!(
                bench.engine.set_aside_bytes(),
                b"the other cut".len() as u64
            );
            let said = bench.engine.with_set_aside_room("No room.".into());
            assert!(said.starts_with("No room. Titles left out when rips were named take up"));
            assert!(!said.contains("Needs review"));
            bench.engine.shutdown();
        }

        #[tokio::test]
        async fn nothing_touches_the_drive_until_setup_is_finished() {
            let bench = Bench::start(&[FISHER_KING], true);
            bench.engine.shutdown();
            tokio::time::sleep(Duration::from_millis(50)).await;

            // A second engine on the same files, with setup not finished.
            let mut settings = bench.engine.settings();
            settings.setup_done = false;
            settings.save(&bench.engine.paths().settings).unwrap();
            let before = store::load(&bench.engine.paths().jobs).unwrap().len();
            let engine = Engine::open(
                bench.engine.paths().clone(),
                Options {
                    blocked_interval: Duration::from_millis(10),
                    makemkv_settings_file: None,
                    read_disc_files: false,
                    keep_awake: false,
                    reconnect_shares: false,
                    ..Options::default()
                },
            );
            let ejects = Arc::new(AtomicU32::new(0));
            tokio::spawn({
                let engine = engine.clone();
                let host = FakeHost {
                    tools: bench._dir.path().join("tools"),
                    films: Vec::new(),
                    shows: FakeTv::default,
                    record: None,
                    ejects: ejects.clone(),
                    leftover: Arc::new(AtomicBool::new(false)),
                    stuck_tray: Arc::default(),
                    subtitles: None,
                };
                async move { engine.run(host).await }
            });
            tokio::time::sleep(Duration::from_millis(150)).await;

            let snapshot = engine.snapshot();
            assert_eq!(
                snapshot.status.activity,
                Activity::Blocked {
                    blocker: Blocker::SetupIncomplete
                }
            );
            assert_eq!(snapshot.jobs.len(), before, "no new disc was started");
            assert_eq!(ejects.load(Ordering::SeqCst), 0);
            engine.shutdown();
        }
    }
}
