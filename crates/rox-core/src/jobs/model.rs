//! What the app is doing and has done: one job per disc, the drive loop's
//! current activity, and the events sent to a user interface.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::from_discdb::DiscDbFinding;
use crate::identify::{MovieCandidate, MovieSummary, SeriesSummary, TvIdentification};
use crate::makemkv::{DriveState, Title};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Reading the disc's table of contents.
    Scanning,
    /// Deciding what the disc is and looking it up.
    Identifying,
    Ripping,
    /// Ripped, but a person has to say what it is. Files wait in staging.
    NeedsReview,
    /// Ripped and identified, but the library folder is not reachable.
    WaitingForLibrary,
    /// A film that carries on onto another disc: ripped, named, and kept in
    /// staging until the next disc has been joined onto it.
    AwaitingPart,
    /// Queued for, or in the middle of, the move into the library.
    Moving,
    /// Ripped and identified, but the user stopped the move into the
    /// library. Files wait in staging until they ask for it again.
    FilingStopped,
    Done,
    Failed,
    /// The app stopped while this disc was in progress. Partial files are gone.
    Interrupted,
    /// Stopped by the user mid-rip.
    Cancelled,
    /// Ripped, then thrown away from the review queue.
    Discarded,
}

impl JobState {
    /// True while the disc is in the drive and being worked on.
    pub fn uses_drive(self) -> bool {
        matches!(self, Self::Scanning | Self::Identifying | Self::Ripping)
    }

    /// True once nothing more will happen to the job by itself.
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Interrupted | Self::Cancelled | Self::Discarded
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Movie,
    Tv,
    Unknown,
}

/// Why a job is waiting for a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReason {
    /// The label says nothing about the content (`DVD_VIDEO`).
    GenericLabel,
    /// Nothing was found for the label.
    NoMatch,
    /// Films were found, but none clearly enough to file unseen.
    NotConfident,
    /// Several feature-length titles; someone must pick the one to keep.
    SeveralFeatures,
    /// TV episodes whose series, season or episode numbers are not certain.
    Tv,
    /// Could not tell a film from a set of episodes.
    UnknownKind,
    /// TMDB could not be reached.
    LookupFailed,
    /// TMDB refused the key it was asked with.
    TmdbRefused,
    /// A different file is already at the destination.
    Conflict,
    /// Named as a film whose earlier disc is waiting in staging for its
    /// next one.
    NextPart,
}

/// What joining a rip onto the film already filed under its name involves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct JoinOffer {
    /// How long the film in the library runs now.
    pub film_secs: Option<u32>,
    /// How long the rip runs.
    pub part_secs: Option<u32>,
    /// Whether MKVToolNix's `mkvmerge`, which does the joining, is installed.
    pub mkvmerge: bool,
}

/// What to do with a rip of a film when another copy of that film is
/// already in the library: the same film from a DVD, say, when this disc is
/// the Blu-ray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IfFilmFiled {
    /// Put this rip in the place of the library's copy, which goes once
    /// this one is safely filed.
    Replace,
    /// File this rip beside the library's copy, as another version of the
    /// film.
    KeepBoth,
}

/// What can be said of one copy of a film without playing it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyFacts {
    /// The picture's height in pixels: 576 or 480 for a DVD, 1080 for a
    /// Blu-ray.
    pub height: Option<u32>,
    pub size_bytes: Option<u64>,
    pub duration_secs: Option<u32>,
}

impl CopyFacts {
    /// What a video file says of itself.
    pub fn of_file(path: &Path) -> Self {
        let info = crate::media::probe(path).ok();
        Self {
            height: info.as_ref().and_then(|info| info.height),
            size_bytes: std::fs::metadata(path).ok().map(|meta| meta.len()),
            duration_secs: info.and_then(|info| info.duration_secs),
        }
    }

    /// True when this copy's picture is known to be larger than `other`'s.
    pub fn sharper_than(&self, other: &Self) -> bool {
        matches!((self.height, other.height), (Some(mine), Some(theirs)) if mine > theirs)
    }
}

/// A copy of a film already in the library where a rip of that film would
/// go, with what is known of each, for a person to choose between.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InTheWay {
    pub path: PathBuf,
    pub filed: CopyFacts,
    /// This rip: as the disc describes it until it is copied.
    pub rip: CopyFacts,
}

/// The film a job is filed as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovieChoice {
    pub tmdb_id: u64,
    pub title: String,
    pub year: Option<u32>,
    pub poster_path: Option<String>,
}

impl From<&MovieSummary> for MovieChoice {
    fn from(movie: &MovieSummary) -> Self {
        Self {
            tmdb_id: movie.id,
            title: movie.title.clone(),
            year: movie.year,
            poster_path: movie.poster_path.clone(),
        }
    }
}

/// How a job matched to a season is described: `Friends (1994), season 2`.
pub fn season_note(series: &SeriesSummary, season: u32) -> String {
    match series.year {
        Some(year) => format!("{} ({year}), season {season}", series.name),
        None => format!("{}, season {season}", series.name),
    }
}

/// What a person read off a disc or its box: enough to place a disc whose
/// label and episode lengths cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnTheBox {
    /// The series, when the person chose one; otherwise the app's own guess
    /// stands.
    #[serde(default)]
    pub series_id: Option<u64>,
    pub season: u32,
    /// Which disc of the season it is.
    #[serde(default)]
    pub disc: Option<u32>,
}

/// A title chosen for ripping. `file` is set once it is on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RippedTitle {
    /// MakeMKV's title id from the scan.
    pub title_id: u32,
    pub duration_secs: Option<u32>,
    /// Size reported by the scan, replaced by the real file size after the rip.
    pub size_bytes: Option<u64>,
    pub file: Option<PathBuf>,
    /// Where this title belongs in the library, when that was decided before
    /// the rip: a film's path, or an episode's.
    #[serde(default)]
    pub target: Option<PathBuf>,
    /// A file already in the library for the same episode, which a person
    /// said this title is to take the place of. It is removed only once
    /// this title is safely filed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<PathBuf>,
}

/// What a title a film's disc holds besides the film is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscItemKind {
    /// Another cut of the film: a director's cut, an extended version.
    Cut,
    /// A bonus feature.
    Extra,
}

/// How far a title that was offered has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscItemState {
    /// On the disc, and nobody has asked for it.
    #[default]
    Offered,
    /// Asked for: copied once the film is safe, before the tray opens.
    Wanted,
    /// Being copied now.
    Copying,
    /// Copied, and listed among the job's titles.
    Copied,
    /// Asked for, but it could not be copied.
    Failed,
}

/// Something a film's disc holds besides the film, which was not copied
/// with it: another cut, or a bonus feature. A person can ask for it while
/// the film copies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscItem {
    /// MakeMKV's title id from the scan.
    pub title_id: u32,
    pub kind: DiscItemKind,
    /// What to call it: `Director's Cut`, `Making Of`, `Extra 1`.
    pub name: String,
    /// For a bonus feature TheDiscDB names, the kind it is, in words:
    /// `Featurette`, `Trailer`, `Deleted scene`.
    #[serde(default)]
    pub group: Option<String>,
    pub duration_secs: Option<u32>,
    /// Size reported by the scan.
    pub size_bytes: Option<u64>,
    /// Where it would be filed.
    pub target: PathBuf,
    #[serde(default)]
    pub state: DiscItemState,
}

impl DiscItem {
    /// `title` as the disc's scan describes it, not yet asked for.
    pub fn offered(
        title: &Title,
        kind: DiscItemKind,
        name: String,
        group: Option<String>,
        target: PathBuf,
    ) -> Self {
        Self {
            title_id: title.id,
            kind,
            name,
            group,
            duration_secs: title.duration_secs,
            size_bytes: title.size_bytes,
            target,
            state: DiscItemState::Offered,
        }
    }
}

/// One disc's trip through the pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    /// Seconds since the Unix epoch.
    pub created_at: u64,
    pub finished_at: Option<u64>,
    /// When copying from the disc began, after it was read and identified,
    /// and when the copy was done. Kept to show how long a rip took;
    /// `finished_at` also counts time spent waiting for review.
    #[serde(default)]
    pub rip_started_at: Option<u64>,
    #[serde(default)]
    pub ripped_at: Option<u64>,
    pub state: JobState,
    /// Volume label of the disc.
    pub label: String,
    /// MakeMKV's name for the disc, which is often the real title.
    pub disc_name: Option<String>,
    pub kind: Option<JobKind>,
    pub titles: Vec<RippedTitle>,
    /// The title that holds the film, among `titles`.
    pub main_title: Option<u32>,
    /// Film candidates, best first.
    pub candidates: Vec<MovieCandidate>,
    pub choice: Option<MovieChoice>,
    pub review: Option<ReviewReason>,
    pub error: Option<String>,
    /// What MakeMKV said about the `error`, as written, where the sentence
    /// leaves it out. Shown in History for the curious and for bug reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_detail: Option<String>,
    /// This job's own folder inside the staging folder.
    pub staging_dir: PathBuf,
    /// Where the file ended up (or, for a conflict, where it would have gone).
    pub target: Option<PathBuf>,
    pub note: Option<String>,
    /// Set when some of the disc's wanted titles could not be ripped while
    /// others could: which ones, in a sentence. The rest of the job carries
    /// on without them.
    #[serde(default)]
    pub missing: Option<String>,
    /// Set when MakeMKV said, while copying, that the disc could not be
    /// read properly: how often, and what to do, in a sentence. The files
    /// were kept and may be damaged where it happened.
    #[serde(default)]
    pub hard_to_read: Option<String>,
    /// The film was chosen by a person while the disc was still ripping, so
    /// the rip is filed as soon as it is done instead of waiting in review.
    #[serde(default)]
    pub chosen_during_rip: bool,
    /// With a film chosen during the rip: the person said the film carries
    /// on onto another disc, so the rip waits in staging for that disc
    /// instead of being filed when it is done.
    #[serde(default)]
    pub keep_for_next_disc: bool,
    /// A person said, while the disc was ripping, that the film the app
    /// matched it to is not the right one, or for a TV disc that the
    /// episodes it placed it as are not: the rip waits in review to be
    /// named instead of being filed as that.
    #[serde(default)]
    pub doubted: bool,
    /// This disc was joined onto the end of another disc of the same film,
    /// so it has no file of its own.
    #[serde(default)]
    pub joined: bool,
    /// For a disc joined onto a rip that was waiting in staging: that rip's
    /// id. `None` when it was joined onto a film already in the library.
    #[serde(default)]
    pub joined_onto: Option<String>,
    /// How many discs this rip's film was joined from: 0 or 1 for one disc.
    #[serde(default)]
    pub discs: u32,
    /// What TheDiscDB said about the disc, when it was asked.
    #[serde(default)]
    pub discdb: Option<DiscDbFinding>,
    /// MakeMKV's description of the disc, kept while it waits for review so
    /// it can be added to TheDiscDB.
    #[serde(default)]
    pub scan_log: Option<PathBuf>,
    /// MakeMKV's number for the drive the disc was in, and the drive's
    /// operating-system device, so the right tray opens afterwards.
    #[serde(default)]
    pub drive: Option<u32>,
    #[serde(default)]
    pub device: Option<String>,
    /// When the app first saw the drive in its present stretch of being
    /// connected, and which disc of that stretch this is (1 for the first):
    /// kept to see whether a drive fails more the longer it has been on.
    #[serde(default)]
    pub drive_since: Option<u64>,
    #[serde(default)]
    pub drive_disc: Option<u32>,
    /// For TV episodes: the best guess at series, season and episodes, and
    /// what makes it uncertain.
    #[serde(default)]
    pub tv: Option<TvIdentification>,
    /// For TV episodes: the season and disc number a person read off the
    /// disc, which place it when nothing else can.
    #[serde(default)]
    pub on_the_box: Option<OnTheBox>,
    /// How long a title left out of the rip runs, when it is of a film's
    /// length and well beyond every title chosen: the rip has left the main
    /// thing behind.
    #[serde(default)]
    pub left_behind_secs: Option<u32>,
    /// TheDiscDB's fingerprint of the disc, kept even with the lookup off,
    /// so the rip can be looked up later.
    #[serde(default)]
    pub disc_hash: Option<String>,
    /// The library folder the titles' targets were worked out under, so
    /// they follow if that folder is changed before they are filed.
    #[serde(default)]
    pub library_root: Option<PathBuf>,
    /// For a film found, before it was ripped, to be in the library
    /// already as a different copy: that copy and this one.
    #[serde(default)]
    pub in_the_way: Option<InTheWay>,
    /// What a person said to do about the copy of this film already in the
    /// library. Until they say, the rip waits in review and nothing in the
    /// library is touched.
    #[serde(default)]
    pub if_filed: Option<IfFilmFiled>,
    /// What else a film's disc holds that was not copied with the film:
    /// its other cuts and its bonus features, each with where it would be
    /// filed. Only for a film that is filed unseen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_on_disc: Vec<DiscItem>,
    /// Ripped titles a person (or the app) left out when the rip was named,
    /// still in staging. Kept until what was chosen is filed, so that after
    /// a clash in the library another of them can be chosen instead; then
    /// deleted, or with the rest of the rip when it is discarded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_aside: Vec<RippedTitle>,
    /// A person paused filing this rip. It stays queued (`Moving`) but is
    /// not started until resumed; a copy under way gives up for now and
    /// keeps what it copied, to carry on from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub filing_paused: bool,
    /// Its place in the filing queue: lowest goes first, and rips with the
    /// same number go oldest first. Moved by File next and Skip.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub filing_order: i64,
    /// The file in the library a copy across disks was last being made for,
    /// so the half-made copy beside it can be removed if filing is stopped
    /// while nothing is copying it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filing_into: Option<PathBuf>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl Job {
    pub fn new(id: String, label: String, staging_dir: PathBuf, now: u64) -> Self {
        Self {
            id,
            created_at: now,
            finished_at: None,
            rip_started_at: None,
            ripped_at: None,
            state: JobState::Scanning,
            label,
            disc_name: None,
            kind: None,
            titles: Vec::new(),
            main_title: None,
            candidates: Vec::new(),
            choice: None,
            review: None,
            error: None,
            error_detail: None,
            staging_dir,
            target: None,
            note: None,
            missing: None,
            hard_to_read: None,
            chosen_during_rip: false,
            keep_for_next_disc: false,
            doubted: false,
            joined: false,
            joined_onto: None,
            discs: 0,
            discdb: None,
            scan_log: None,
            drive: None,
            device: None,
            drive_since: None,
            drive_disc: None,
            tv: None,
            on_the_box: None,
            left_behind_secs: None,
            disc_hash: None,
            library_root: None,
            in_the_way: None,
            if_filed: None,
            also_on_disc: Vec::new(),
            set_aside: Vec::new(),
            filing_paused: false,
            filing_order: 0,
            filing_into: None,
        }
    }

    /// What to call this job when talking to a person.
    pub fn display_name(&self) -> String {
        if let Some(choice) = &self.choice {
            return match choice.year {
                Some(year) => format!("{} ({year})", choice.title),
                None => choice.title.clone(),
            };
        }
        self.disc_name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| {
                if self.label.trim().is_empty() {
                    "Unnamed disc".to_owned()
                } else {
                    self.label.clone()
                }
            })
    }

    /// The ripped file that holds the film, if it is on disk.
    pub fn main_file(&self) -> Option<&PathBuf> {
        let main = self.main_title?;
        self.titles
            .iter()
            .find(|t| t.title_id == main)
            .and_then(|t| t.file.as_ref())
    }
}

/// Something that stops the drive loop until a person acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blocker {
    /// First-run setup has not been finished.
    SetupIncomplete,
    MakemkvMissing,
    /// The MakeMKV the owner chose in Settings has been moved or deleted,
    /// or will not run. No other copy is used in its place unasked.
    MakemkvChosenUnusable,
    /// MakeMKV's evaluation period has run out, and it will not read the
    /// disc without a key.
    MakemkvExpired,
    /// MakeMKV's key (the free beta key lasts a month or two) has expired,
    /// and it will not carry on without a new one.
    MakemkvKeyExpired,
    MakemkvTooOld,
    TmdbKeyMissing,
}

/// What the drive loop is doing right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Activity {
    Starting,
    Blocked {
        blocker: Blocker,
    },
    Paused,
    NoDrive,
    WaitingForDisc {
        tray_open: bool,
    },
    DiscLoading,
    /// Working on the job with this id; the job's state says which step.
    Working {
        job_id: String,
    },
    /// The disc in the drive has been dealt with and is waiting to be removed.
    DiscFinished {
        job_id: Option<String>,
    },
    /// Something went wrong talking to the drive; the loop keeps retrying.
    Trouble {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveInfo {
    /// MakeMKV's number for the drive.
    #[serde(default)]
    pub index: u32,
    pub name: String,
    pub state: DriveState,
    pub disc_label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Scan,
    Rip,
    Move,
}

/// Progress of the long-running step of one job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub job_id: String,
    pub stage: Stage,
    /// MakeMKV's name for the current sub-task.
    pub task: String,
    /// Fraction of the whole stage, 0 to 1. `None` while there is nothing
    /// meaningful to measure, such as MakeMKV opening the disc before a rip.
    pub fraction: Option<f32>,
    /// Which title is being ripped, counting from 1, and out of how many.
    pub title_index: u32,
    pub title_count: u32,
    pub eta_secs: Option<u32>,
    /// Seconds since this stage began.
    #[serde(default)]
    pub elapsed_secs: u32,
    /// Seconds spent in the part `fraction` measures (writing the files),
    /// so a speed can be worked out from it.
    #[serde(default)]
    pub active_secs: Option<u32>,
    /// MakeMKV's progress through its current phase, 0 to 1. Unlike
    /// `fraction` this moves while the disc is being read, too.
    #[serde(default)]
    pub phase_fraction: Option<f32>,
    /// How many of MakeMKV's phases this run has been through.
    #[serde(default)]
    pub phase_number: u32,
    /// Copying speed over the last minute or so of copying.
    #[serde(default)]
    pub bytes_per_sec: Option<u64>,
    /// Bytes copied so far, and in all, where the disc's scan gave sizes.
    /// Unwanted titles a one-run rip copies count too.
    #[serde(default)]
    pub bytes_done: Option<u64>,
    #[serde(default)]
    pub bytes_total: Option<u64>,
    /// How long the latest run took to start copying, in seconds: MakeMKV
    /// reads the disc's layout again for every run, so each run still to
    /// come costs about as much.
    #[serde(default)]
    pub setup_secs: Option<u32>,
    /// How many of the rip's titles are copied and checked so far: what
    /// would be kept if a TV disc were stopped now and its copied episodes
    /// kept.
    #[serde(default)]
    pub titles_copied: u32,
    /// Every title is being copied in one run, so none is known to be
    /// copied until the run ends: `titles_copied` stays 0 meanwhile, though
    /// stopping a TV disc and keeping its episodes keeps those finished.
    #[serde(default)]
    pub copying_all: bool,
    /// How many times the drive has had trouble reading the disc so far in
    /// this rip. The copy goes on; the files may skip where it happened.
    #[serde(default)]
    pub read_errors: u32,
    /// The copy has not moved on for this many seconds (MakeMKV may be
    /// retrying a scratched spot), counted only while saving the files.
    /// The figure is the fixed mark, not a clock: it stays the same until
    /// the copy moves on and it goes back to `None`.
    #[serde(default)]
    pub no_progress_secs: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// What the busiest drive is doing, or what stops every drive.
    pub activity: Activity,
    pub paused: bool,
    /// The drive `activity` is about.
    pub drive: Option<DriveInfo>,
    /// Every drive and what it is doing, when there is more than one to
    /// tell apart. Empty while something stops them all.
    #[serde(default)]
    pub drives: Vec<DriveStatus>,
    /// MakeMKV has said its key expired, and no new one has been given
    /// since. It may still be ripping: see `activity` for whether it is.
    #[serde(default)]
    pub makemkv_key_expired: bool,
    /// A key is entered in MakeMKV's settings, whether given here or in
    /// MakeMKV's own window. Looked at on start, on Check again and when a
    /// key is given here. `None` where MakeMKV's settings can't be read (on
    /// Windows they are in the registry) and no key has been given here.
    #[serde(default)]
    pub makemkv_has_key: Option<bool>,
    /// TMDB refused the key saved when it was last asked with it. Rips are
    /// still made; they wait in review.
    #[serde(default)]
    pub tmdb_key_refused: bool,
    /// A key TMDB refused was replaced by one saved without TMDB checking
    /// it, and TMDB has not been asked with the new one since. The rips
    /// the old key was refused for are still waiting.
    #[serde(default)]
    pub tmdb_key_unchecked: bool,
    /// A person paused all filing: copies under way have given up for now,
    /// keeping what they copied, and nothing new starts until resumed.
    /// Kept with the jobs, so it lasts when the app is closed.
    #[serde(default)]
    pub filing_paused: bool,
    /// The rips being copied into the library right now, in the order they
    /// started. Others moving are waiting their turn.
    #[serde(default)]
    pub filing_now: Vec<String>,
}

/// One drive and what it is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveStatus {
    pub drive: DriveInfo,
    pub activity: Activity,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            activity: Activity::Starting,
            paused: false,
            drive: None,
            drives: Vec::new(),
            makemkv_key_expired: false,
            makemkv_has_key: None,
            tmdb_key_refused: false,
            tmdb_key_unchecked: false,
            filing_paused: false,
            filing_now: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Done,
    NeedsReview,
    Failed,
    WaitingForLibrary,
    /// MakeMKV's key has expired. Ripping may well be carrying on.
    MakemkvKeyExpired,
    /// Ripping has stopped until a person sees to MakeMKV.
    OnHold,
}

/// Something worth a desktop notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub kind: NoticeKind,
    pub title: String,
    pub body: String,
    pub job_id: Option<String>,
}

/// Everything a user interface needs when it first connects.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub status: Status,
    /// Newest first.
    pub jobs: Vec<Job>,
}

/// A change, sent to every connected user interface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "data")]
pub enum Event {
    Status(Status),
    /// A job was added or changed.
    Job(Box<Job>),
    Progress(Progress),
    Notice(Notice),
    /// How far working out a disc's episodes from its subtitles has got.
    Subtitles(SubtitleSearch),
}

/// Working out one disc's episodes from its subtitles, as it goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleSearch {
    pub job_id: String,
    pub step: SubtitleStep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum SubtitleStep {
    /// Reading the subtitles off one of the disc's titles, counted from 1.
    Reading { title: u32 },
    /// Comparing the first title with one episode's published subtitles:
    /// the `checked`th of at most `of`.
    Comparing {
        season: u32,
        episode: u32,
        checked: u32,
        of: u32,
    },
    /// The first title is known; making sure the last is `episode`.
    Checking { season: u32, episode: u32 },
    /// Found: the episodes are being filed.
    Filing {
        season: u32,
        first_episode: u32,
        last_episode: u32,
    },
    /// It stopped without filing anything.
    Failed { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_prefers_the_chosen_film() {
        let mut job = Job::new("1".into(), "DVD_VIDEO".into(), "/s/1".into(), 0);
        assert_eq!(job.display_name(), "DVD_VIDEO");
        job.disc_name = Some("The Fisher King".into());
        assert_eq!(job.display_name(), "The Fisher King");
        job.choice = Some(MovieChoice {
            tmdb_id: 177,
            title: "The Fisher King".into(),
            year: Some(1991),
            poster_path: None,
        });
        assert_eq!(job.display_name(), "The Fisher King (1991)");

        let blank = Job::new("2".into(), " ".into(), "/s/2".into(), 0);
        assert_eq!(blank.display_name(), "Unnamed disc");
    }

    #[test]
    fn events_have_a_stable_wire_shape() {
        let event = Event::Status(Status {
            activity: Activity::WaitingForDisc { tray_open: true },
            ..Status::default()
        });
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "status");
        assert_eq!(json["data"]["activity"]["kind"], "waiting_for_disc");
        assert_eq!(json["data"]["activity"]["tray_open"], true);

        let blocked = serde_json::to_value(Activity::Blocked {
            blocker: Blocker::MakemkvMissing,
        })
        .unwrap();
        assert_eq!(blocked["kind"], "blocked");
        assert_eq!(blocked["blocker"], "makemkv_missing");

        // A job with nothing else to offer says nothing of it, so a job
        // list written now reads as one written before there was such a
        // thing; and one written before still loads.
        let mut job = Job::new("1".into(), "ALIEN".into(), "/s/1".into(), 0);
        let plain = serde_json::to_value(&job).unwrap();
        assert!(plain.get("also_on_disc").is_none());
        let loaded: Job = serde_json::from_value(plain).unwrap();
        assert!(loaded.also_on_disc.is_empty());

        job.also_on_disc = vec![DiscItem {
            title_id: 1,
            kind: DiscItemKind::Cut,
            name: "Director's Cut".into(),
            group: None,
            duration_secs: Some(6949),
            size_bytes: Some(32_131_178_496),
            target: "/m/Alien (1979)/Alien (1979) - Director's Cut.mkv".into(),
            state: DiscItemState::Offered,
        }];
        let json = serde_json::to_value(&job).unwrap();
        let item = &json["also_on_disc"][0];
        assert_eq!(item["title_id"], 1);
        assert_eq!(item["kind"], "cut");
        assert_eq!(item["name"], "Director's Cut");
        assert_eq!(item["group"], serde_json::Value::Null);
        assert_eq!(item["duration_secs"], 6949);
        assert_eq!(item["size_bytes"], 32_131_178_496_u64);
        assert_eq!(item["state"], "offered");
        assert!(item["target"].is_string());
        let states = [
            (DiscItemState::Offered, "offered"),
            (DiscItemState::Wanted, "wanted"),
            (DiscItemState::Copying, "copying"),
            (DiscItemState::Copied, "copied"),
            (DiscItemState::Failed, "failed"),
        ];
        for (state, word) in states {
            assert_eq!(serde_json::to_value(state).unwrap(), word);
        }
        assert_eq!(serde_json::to_value(DiscItemKind::Extra).unwrap(), "extra");

        // An item with no state or group written is one still on offer.
        let bare: DiscItem = serde_json::from_value(serde_json::json!({
            "title_id": 4,
            "kind": "extra",
            "name": "Extra 1",
            "duration_secs": null,
            "size_bytes": null,
            "target": "/m/extras/Extra 1.mkv",
        }))
        .unwrap();
        assert_eq!(bare.state, DiscItemState::Offered);
        assert_eq!(bare.group, None);
    }
}
