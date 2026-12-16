//! Take one disc from "in the drive" to "in the library".
//!
//! prepare (scan → classify → identify) → rip → verify → eject → file.
//!
//! Ripping never waits for a person. Anything that cannot be filed with
//! confidence is still ripped and left in staging for review, with a
//! `job.json` describing what is known about it.
//!
//! The steps are public so a caller with its own queueing (the app's engine
//! files on a separate queue) can run them one at a time.
//! [`Pipeline::process`] runs them in order.

use std::future::Future;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::classify::{Classification, DiscKind, DropReason, classify};
use crate::identify::discdb::{self, DiscDatabase};
use crate::identify::{
    EpisodeTitle, Metadata, MovieEvidence, MovieIdentification, TvDoubt, TvEvidence,
    TvIdentification, TvMetadata, best_label, identify_movie, identify_tv_with_long,
    movie::runtime_delta_mins,
};
use crate::library::{
    ExtraKind, MoveError, MoveOutcome, MovieName, SeriesName, already_filed, last_filed_episode,
    move_into_library,
};
use crate::makemkv::{
    self, DiscScan, Drive, MakeMkv, ProgressEvent, RipSummary, SelectionContext, Source, Title,
    TitleSelection, selection_rule,
};
use crate::media::{MediaInfo, ProbeError};
use crate::platform::{self, EjectError};
use crate::settings::Settings;
use crate::source::title_facts;

use super::from_discdb::{self, DiscDbFinding};

/// How far a ripped file's length may differ from the scan, as a fraction.
const DURATION_TOLERANCE: f64 = 0.02;
/// When a disc's main content is unclear, rip at most this many of its longest titles.
const MAX_UNCLEAR_TITLES: usize = 3;
/// Every `makemkvcon mkv` run reads the disc's layout again before copying
/// anything: about 75 seconds on the test drive, and never much less from a
/// drive. A disc whose own scan took longer counts as that long.
const SECS_PER_RUN: f64 = 75.0;
/// Copying speed of a slow drive (the test drive manages about 3 MB/s). The
/// slower the drive, the more copying unwanted titles costs, so this errs
/// towards ripping one title at a time.
const SLOW_DRIVE_BYTES_PER_SEC: f64 = 3_000_000.0;
/// The folder a one-run rip writes every title into, before each wanted
/// file is moved to its own title folder.
pub const ALL_TITLES_DIR: &str = "all";
/// MakeMKV's description of a disc kept for review, in the form TheDiscDB
/// accepts when the disc is added there.
pub const SCAN_LOG_FILE: &str = "makemkv-info.txt";
/// Without TheDiscDB, a set-aside title must run this long to be kept as an
/// extra; anything shorter is a logo, a warning or a menu loop.
const MIN_EXTRA_SECS: u32 = 60;

/// Reads discs. Implemented by [`MakeMkv`]; faked in tests.
pub trait DiscReader: Send + Sync {
    fn scan(
        &self,
        drive: u32,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> impl Future<Output = Result<DiscScan, makemkv::Error>> + Send;

    /// Rip one title into `out_dir`, which holds nothing else.
    fn rip_title(
        &self,
        drive: u32,
        title: u32,
        out_dir: &Path,
        selection_rule: &str,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> impl Future<Output = Result<RipSummary, makemkv::Error>> + Send;

    /// Rip every title into `out_dir`, which holds nothing else, in one run.
    fn rip_all(
        &self,
        drive: u32,
        out_dir: &Path,
        selection_rule: &str,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> impl Future<Output = Result<RipSummary, makemkv::Error>> + Send;

    /// TheDiscDB's fingerprint of the disc in `drive`, read from the mounted
    /// disc's files. `None` when the disc is not mounted.
    fn fingerprint(&self, _drive: &Drive) -> impl Future<Output = Option<String>> + Send {
        async { None }
    }

    /// What this reader's runs cost, where nothing was measured.
    fn run_costs(&self) -> RunCosts {
        RunCosts::SLOW_DRIVE
    }
}

/// What a `makemkvcon mkv` run costs, for choosing between one run for
/// every title and one run per wanted title.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RunCosts {
    /// Seconds a run spends reading the disc's layout before it copies
    /// anything.
    pub secs_per_run: f64,
    /// How fast titles are copied.
    pub bytes_per_sec: f64,
}

impl RunCosts {
    /// A slow drive, as measured on the first test drive. The slower the
    /// copy, the more copying unwanted titles costs, so this errs towards
    /// ripping one title at a time.
    pub const SLOW_DRIVE: Self = Self {
        secs_per_run: SECS_PER_RUN,
        bytes_per_sec: SLOW_DRIVE_BYTES_PER_SEC,
    };
    /// A decrypted copy of the disc on this computer's own disk: opening it
    /// takes seconds, and copying from it is many times faster than a drive.
    pub const LOCAL_COPY: Self = Self {
        secs_per_run: 5.0,
        bytes_per_sec: 60_000_000.0,
    };

    /// These costs for a disc whose scan took `scan_secs`. Every run reads
    /// the layout the way the scan did, so a disc that was slow to scan
    /// (ten minutes, where MakeMKV has to work out its keys) is as slow to
    /// open again for each run.
    #[must_use]
    pub fn after_scan(self, scan_secs: f64) -> Self {
        Self {
            secs_per_run: self.secs_per_run.max(scan_secs),
            ..self
        }
    }
}

/// TheDiscDB's fingerprint of the disc mounted from `device`, read from its
/// files. `None` when it is not mounted.
pub async fn disc_fingerprint(device: Option<&str>) -> Option<String> {
    let root = platform::disc_mount_point(device?).await?;
    tokio::task::spawn_blocking(move || discdb::content_hash(&root).ok().flatten())
        .await
        .ok()
        .flatten()
}

impl DiscReader for MakeMkv {
    async fn fingerprint(&self, drive: &Drive) -> Option<String> {
        if !self.reads_disc_files() {
            return None;
        }
        disc_fingerprint(drive.device.as_deref()).await
    }

    async fn scan(
        &self,
        drive: u32,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> Result<DiscScan, makemkv::Error> {
        MakeMkv::scan(self, &Source::Disc(drive), cancel, on_event).await
    }

    async fn rip_title(
        &self,
        drive: u32,
        title: u32,
        out_dir: &Path,
        selection_rule: &str,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> Result<RipSummary, makemkv::Error> {
        MakeMkv::rip(
            self,
            &Source::Disc(drive),
            TitleSelection::One(title),
            out_dir,
            Some(selection_rule),
            cancel,
            on_event,
        )
        .await
    }

    async fn rip_all(
        &self,
        drive: u32,
        out_dir: &Path,
        selection_rule: &str,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> Result<RipSummary, makemkv::Error> {
        MakeMkv::rip(
            self,
            &Source::Disc(drive),
            TitleSelection::All,
            out_dir,
            Some(selection_rule),
            cancel,
            on_event,
        )
        .await
    }
}

/// Reads a disc from a decrypted copy of it made by [`MakeMkv::backup`]
/// rather than from the drive, so MakeMKV does not have to unlock the disc
/// again for each step. The drive number it is given is ignored.
pub struct FromBackup<'a> {
    pub makemkv: &'a MakeMkv,
    /// The backup's `VIDEO_TS` (or other) folder.
    pub folder: PathBuf,
    /// The disc's volume label, as the drive reported it. A backup is just
    /// files, which carry no label of their own.
    pub label: Option<String>,
}

impl FromBackup<'_> {
    fn source(&self) -> Source {
        Source::Folder(self.folder.clone())
    }

    /// Names a scan of the backup can only have taken from its folders.
    fn is_folder_name(&self, name: &str) -> bool {
        let named = |path: Option<&Path>| {
            path.and_then(Path::file_name)
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name.trim()))
        };
        named(Some(&self.folder)) || named(self.folder.parent())
    }
}

impl DiscReader for FromBackup<'_> {
    async fn fingerprint(&self, drive: &Drive) -> Option<String> {
        // The disc is still in the drive and mounted.
        self.makemkv.fingerprint(drive).await
    }

    fn run_costs(&self) -> RunCosts {
        RunCosts::LOCAL_COPY
    }

    async fn scan(
        &self,
        _drive: u32,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> Result<DiscScan, makemkv::Error> {
        let mut scan = MakeMkv::scan(self.makemkv, &self.source(), cancel, on_event).await?;
        if scan.name.as_deref().is_some_and(|n| self.is_folder_name(n)) {
            scan.name = None;
        }
        let label_missing = scan
            .volume_name
            .as_deref()
            .is_none_or(|n| n.trim().is_empty() || self.is_folder_name(n));
        if label_missing {
            scan.volume_name.clone_from(&self.label);
        }
        Ok(scan)
    }

    async fn rip_title(
        &self,
        _drive: u32,
        title: u32,
        out_dir: &Path,
        selection_rule: &str,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> Result<RipSummary, makemkv::Error> {
        MakeMkv::rip(
            self.makemkv,
            &self.source(),
            TitleSelection::One(title),
            out_dir,
            Some(selection_rule),
            cancel,
            on_event,
        )
        .await
    }

    async fn rip_all(
        &self,
        _drive: u32,
        out_dir: &Path,
        selection_rule: &str,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(ProgressEvent) + Send),
    ) -> Result<RipSummary, makemkv::Error> {
        MakeMkv::rip(
            self.makemkv,
            &self.source(),
            TitleSelection::All,
            out_dir,
            Some(selection_rule),
            cancel,
            on_event,
        )
        .await
    }
}

/// Opens the drive tray.
pub trait Tray: Send + Sync {
    fn eject(&self, device: Option<&str>) -> impl Future<Output = Result<(), EjectError>> + Send;
}

/// The real drive tray.
pub struct SystemTray;

impl Tray for SystemTray {
    async fn eject(&self, device: Option<&str>) -> Result<(), EjectError> {
        platform::eject(device).await
    }
}

/// Reads a video file's own metadata.
pub trait MediaProbe: Send + Sync {
    fn probe(&self, path: &Path) -> Result<MediaInfo, ProbeError>;
}

/// Reads real files.
pub struct FileProbe;

impl MediaProbe for FileProbe {
    fn probe(&self, path: &Path) -> Result<MediaInfo, ProbeError> {
        crate::media::probe(path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "stage")]
pub enum Stage {
    Scanning,
    Identifying,
    Ripping {
        title: u32,
        /// Position of this title among those being ripped, from 1.
        number: usize,
        of: usize,
    },
    /// Every title on the disc in one run; the unwanted ones are deleted after.
    RippingAll {
        /// How many of them are wanted.
        wanted: usize,
        of: usize,
    },
    Verifying,
    Ejecting,
    Filing,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum PipelineEvent {
    Stage(Stage),
    /// Sent once before ripping: how many bytes each `makemkvcon` run will
    /// copy, in order, where the scan says.
    RipPlan {
        runs: Vec<Option<u64>>,
    },
    /// MakeMKV's name for what it is doing right now.
    Task {
        name: String,
    },
    /// MakeMKV began a new overall phase. `code` identifies it in any language
    /// (see [`makemkv::codes::SAVING_TO_MKV`]); `Progress::total` restarts
    /// with each phase, so only the saving phase measures the rip itself.
    Phase {
        code: u32,
        name: String,
    },
    /// Fractions from 0 to 1 for the current step and the phase as a whole.
    Progress {
        current: f32,
        total: f32,
    },
    /// The disc has been read. Sent before any lookup, so the disc can be
    /// named even if identification fails.
    Scanned {
        disc_name: Option<String>,
        volume_name: Option<String>,
        classification: Classification,
    },
    /// A film disc has been looked up.
    Identified {
        identification: MovieIdentification,
    },
    /// A TV disc has been looked up.
    IdentifiedTv {
        identification: TvIdentification,
    },
}

/// Why a rip was left in staging instead of being filed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum ReviewReason {
    /// TV episodes whose series, season or episode numbers are not certain.
    TvUncertain { doubts: Vec<TvDoubt> },
    /// Could not tell what the disc's main content is.
    UnclearDisc,
    /// The disc's names say nothing, or no film matched them.
    NoMatch,
    /// Candidates were found, but none clearly enough.
    NotConfident,
    /// The disc holds more than one feature-length title.
    AlternateVersions,
    /// The lookup itself failed (no network, bad key).
    LookupFailed { detail: String },
    /// A file is already at one of the destinations.
    DestinationExists { path: PathBuf },
}

/// A ripped file and where it belongs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Filing {
    pub file: PathBuf,
    pub target: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Outcome {
    /// In the library: one path for a film, one per episode for TV.
    Filed { paths: Vec<PathBuf> },
    /// The library already holds this film or these episodes, so the disc
    /// was not ripped.
    AlreadyInLibrary { path: PathBuf },
    /// Ripped and waiting in staging for a person.
    NeedsReview {
        reason: ReviewReason,
        files: Vec<PathBuf>,
    },
    /// Ripped and identified, but the library folder is not reachable.
    WaitingForLibrary { pending: Vec<Filing> },
}

/// Which library a rip is filed into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Library {
    Movies,
    Shows,
}

/// What will happen to the ripped files, decided before ripping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "plan")]
pub enum FilingPlan {
    /// File each ripped title; `targets[i]` is for [`Prepared::titles`]`[i]`.
    File {
        library: Library,
        targets: Vec<PathBuf>,
    },
    /// Every target is already there. Nothing needs ripping.
    AlreadyInLibrary { path: PathBuf },
    /// Rip, then leave in staging for a person.
    Review { reason: ReviewReason },
}

/// Everything decided about a disc before it is ripped.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Prepared {
    pub scan: DiscScan,
    pub classification: Classification,
    /// Set for a film disc that could be looked up.
    pub identification: Option<MovieIdentification>,
    /// Set for a TV disc that could be looked up.
    pub tv: Option<TvIdentification>,
    /// Ids of the titles to rip, in order.
    pub titles: Vec<u32>,
    /// The track selection rule for the rip.
    pub selection_rule: String,
    pub plan: FilingPlan,
    /// What TheDiscDB said, when it was asked.
    pub discdb: Option<DiscDbFinding>,
    /// TheDiscDB's fingerprint of the disc, when it was mounted.
    pub content_hash: Option<String>,
    /// How long reading the disc's layout took, in seconds.
    pub scan_secs: f64,
}

/// Everything that happened to one disc.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiscReport {
    pub job_id: String,
    pub job_dir: PathBuf,
    pub disc_name: Option<String>,
    pub volume_name: Option<String>,
    pub classification: Classification,
    pub identification: Option<MovieIdentification>,
    pub tv: Option<TvIdentification>,
    /// The track selection rule the rip used.
    pub selection_rule: String,
    pub outcome: Outcome,
    /// Set if the tray would not open; the rip itself is unaffected.
    pub eject_error: Option<String>,
    pub discdb: Option<DiscDbFinding>,
    /// Wanted titles that could not be ripped, when others could.
    pub failed_titles: Vec<FailedTitle>,
    /// How many times MakeMKV said the disc could not be read properly
    /// while copying the titles that were kept.
    pub read_errors: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("could not read the disc: {0}")]
    Scan(#[source] makemkv::Error),
    #[error("the disc has no titles long enough to rip")]
    NothingToRip,
    #[error("ripping title {title} failed: {source}")]
    Rip {
        title: u32,
        #[source]
        source: makemkv::Error,
    },
    #[error("title {title} did not rip correctly: {detail}")]
    Verify { title: u32, detail: String },
    #[error(
        "not enough room in the staging folder: the rip needs about {needed} bytes and {free} are free"
    )]
    NoRoom { needed: u64, free: u64 },
    #[error("could not file the rip: {0}")]
    File(#[from] MoveError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A title that was wanted and could not be ripped, while others could.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedTitle {
    pub title: u32,
    /// What went wrong, in words.
    pub detail: String,
}

/// What a rip produced.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ripped {
    /// One for each of [`Prepared::titles`], in order: the title's file, or
    /// nothing for a title that could not be ripped.
    pub files: Vec<Option<PathBuf>>,
    /// The titles that could not be ripped, and why.
    pub failed: Vec<FailedTitle>,
    /// How many times, over the runs whose files were kept, MakeMKV said
    /// the disc could not be read properly while it copied.
    pub read_errors: u32,
    /// The ripped titles from those runs: their files may be damaged.
    pub hard_to_read: Vec<u32>,
}

type Events<'a> = &'a mut (dyn FnMut(PipelineEvent) + Send);

pub struct Pipeline<'a, R, M, T, P, D> {
    pub reader: &'a R,
    pub meta: &'a M,
    pub tray: &'a T,
    pub probe: &'a P,
    /// Asked only when [`Settings::discdb`] is on.
    pub discdb: &'a D,
    pub settings: &'a Settings,
    /// Films with an earlier disc waiting in staging for the next one.
    pub held: &'a [HeldFilm],
}

impl<R: DiscReader, M: Metadata + TvMetadata, T: Tray, P: MediaProbe, D: DiscDatabase>
    Pipeline<'_, R, M, T, P, D>
{
    /// Process the disc in `drive` from start to finish. `job_id` names the
    /// staging folder.
    pub async fn process(
        &self,
        drive: &Drive,
        job_id: &str,
        cancel: &CancellationToken,
        on_event: Events<'_>,
    ) -> Result<DiscReport, PipelineError> {
        let prepared = self.prepare(drive, cancel, on_event).await?;
        let job_dir = self.settings.staging_dir.join(job_id);

        let ripped = if matches!(prepared.plan, FilingPlan::AlreadyInLibrary { .. }) {
            Ok(Ripped::default())
        } else {
            self.rip(drive, &prepared, &job_dir, cancel, on_event).await
        };
        // The disc is finished with either way, so free the drive before
        // reporting a failure.
        let eject_error = self.eject(drive, on_event).await;
        let Ripped {
            files,
            failed: failed_titles,
            read_errors,
            ..
        } = ripped?;
        let outcome = self.file(&prepared, files, on_event).await?;

        let Prepared {
            scan,
            classification,
            identification,
            tv,
            selection_rule,
            discdb,
            ..
        } = prepared;
        let report = DiscReport {
            job_id: job_id.to_owned(),
            job_dir: job_dir.clone(),
            disc_name: scan.name.clone(),
            volume_name: scan.volume_name.clone(),
            classification,
            identification,
            tv,
            selection_rule,
            outcome,
            eject_error,
            discdb,
            failed_titles,
            read_errors,
        };
        match &report.outcome {
            Outcome::Filed { .. } => remove_empty_dirs(&job_dir),
            // Nothing was ripped, so there is no staging folder.
            Outcome::AlreadyInLibrary { .. } => {}
            // Leave a record beside the files so nothing known is lost.
            Outcome::NeedsReview { .. } | Outcome::WaitingForLibrary { .. } => {
                write_record(&job_dir, &report, &scan)?;
            }
        }
        Ok(report)
    }

    /// Read the disc and decide everything that can be decided before
    /// ripping: what it is, which titles to rip, which tracks to keep, and
    /// where the result goes.
    pub async fn prepare(
        &self,
        drive: &Drive,
        cancel: &CancellationToken,
        on_event: Events<'_>,
    ) -> Result<Prepared, PipelineError> {
        on_event(PipelineEvent::Stage(Stage::Scanning));
        let scan_began = std::time::Instant::now();
        let scan = self
            .reader
            .scan(drive.index, cancel, &mut forward(on_event))
            .await
            .map_err(PipelineError::Scan)?;
        let scan_secs = scan_began.elapsed().as_secs_f64();
        let mut classification = classify(&title_facts(&scan));
        on_event(PipelineEvent::Scanned {
            disc_name: scan.name.clone(),
            volume_name: scan.volume_name.clone(),
            classification: classification.clone(),
        });

        on_event(PipelineEvent::Stage(Stage::Identifying));
        // Read even with the lookup off: it costs nothing, is kept with the
        // job, and lets a rip in review be looked up later if it is turned on.
        let content_hash = self.reader.fingerprint(drive).await;
        let (discdb, from_record) = match (&content_hash, self.settings.discdb) {
            (Some(hash), true) => {
                from_discdb::consult(self.discdb, self.meta, self.settings, hash, &scan).await
            }
            _ => (None, None),
        };
        let decided = match from_record {
            // The record says which titles are what, and TMDB agrees.
            Some(plan) => {
                classification.kind = plan.kind;
                if let Some(found) = &plan.identification {
                    on_event(PipelineEvent::Identified {
                        identification: found.clone(),
                    });
                }
                if let Some(found) = &plan.tv {
                    on_event(PipelineEvent::IdentifiedTv {
                        identification: found.clone(),
                    });
                }
                Decided {
                    next_part: None,
                    titles: plan.main.iter().map(|(id, _)| *id).collect(),
                    identification: plan.identification,
                    tv: plan.tv,
                    review: None,
                    filing: Some(Destinations {
                        library: plan.library,
                        main: plan.main,
                        extras: plan.extras,
                    }),
                    original_language: plan.original_language,
                }
            }
            None => self.identify(&scan, &classification, on_event).await?,
        };
        if let Some(main) = decided.next_part {
            classification.kind = DiscKind::Movie {
                main,
                alternates: Vec::new(),
            };
        }

        let (titles, plan) = match (decided.review, decided.filing) {
            (Some(reason), _) => (decided.titles, FilingPlan::Review { reason }),
            (
                None,
                Some(Destinations {
                    library,
                    main,
                    extras,
                }),
            ) => {
                let main_ids: Vec<u32> = main.iter().map(|(id, _)| *id).collect();
                let present: Vec<PathBuf> = main
                    .iter()
                    .filter_map(|(_, target)| already_filed(target))
                    .collect();
                if present.len() == main.len() {
                    // Ripping would only produce a file with nowhere to go.
                    let path = present[0].clone();
                    (main_ids, FilingPlan::AlreadyInLibrary { path })
                } else if let Some(first) = present.first() {
                    // Part of the disc is filed and part is not: do not guess.
                    let path = first.clone();
                    (
                        main_ids,
                        FilingPlan::Review {
                            reason: ReviewReason::DestinationExists { path },
                        },
                    )
                } else {
                    // An extra already filed is simply not ripped again.
                    let wanted: Vec<(u32, PathBuf)> = main
                        .into_iter()
                        .chain(
                            extras
                                .into_iter()
                                .filter(|(_, target)| already_filed(target).is_none()),
                        )
                        .collect();
                    (
                        wanted.iter().map(|(id, _)| *id).collect(),
                        FilingPlan::File {
                            library,
                            targets: wanted.into_iter().map(|(_, target)| target).collect(),
                        },
                    )
                }
            }
            (None, None) => (
                decided.titles,
                FilingPlan::Review {
                    reason: ReviewReason::NoMatch,
                },
            ),
        };

        let preferred = [self.settings.language.clone()];
        let rule = selection_rule(
            self.settings.tracks,
            SelectionContext {
                preferred: &preferred,
                original: decided.original_language.as_deref(),
            },
            titles
                .iter()
                .filter_map(|id| find_title(&scan, *id))
                .flat_map(|t| t.streams.iter()),
        );

        Ok(Prepared {
            titles,
            scan,
            classification,
            identification: decided.identification,
            tv: decided.tv,
            selection_rule: rule,
            plan,
            discdb,
            content_hash,
            scan_secs,
        })
    }

    /// Identify the disc from its names and running times.
    async fn identify(
        &self,
        scan: &DiscScan,
        classification: &Classification,
        on_event: Events<'_>,
    ) -> Result<Decided, PipelineError> {
        let (mut titles, mut review) = titles_to_rip(scan, classification)?;
        let label = best_label(scan.labels());
        let mut next_part = None;
        let mut identification = None;
        let mut tv = None;
        let mut filing: Option<Destinations> = None;
        // Only trusted from a confident match; without it all audio is kept.
        let mut original_language: Option<String> = None;

        match &classification.kind {
            DiscKind::Movie { main, .. } => {
                let main = find_title(scan, *main);
                let evidence = MovieEvidence {
                    label: &label,
                    duration_secs: main.and_then(|t| t.duration_secs),
                    frame_rate: main.and_then(Title::frame_rate),
                };
                match identify_movie(self.meta, &evidence).await {
                    Ok(found) => {
                        on_event(PipelineEvent::Identified {
                            identification: found.clone(),
                        });
                        match (found.best().filter(|_| found.confident), main) {
                            (Some(film), Some(main)) => {
                                original_language.clone_from(&film.movie.original_language);
                                let name = MovieName {
                                    title: &film.movie.title,
                                    year: film.movie.year,
                                    tmdb_id: film.movie.id,
                                    server: self.settings.media_server,
                                };
                                let target = name.file_path(&self.settings.movies_dir, None, "mkv");
                                let extras = if self.settings.extras {
                                    unnamed_extras(scan, classification)
                                        .into_iter()
                                        .enumerate()
                                        .map(|(i, id)| {
                                            let extra = format!("Extra {}", i + 1);
                                            let path = name.extra_path(
                                                &self.settings.movies_dir,
                                                ExtraKind::Extras,
                                                &extra,
                                                "mkv",
                                            );
                                            (id, path)
                                        })
                                        .collect()
                                } else {
                                    Vec::new()
                                };
                                filing = Some(Destinations {
                                    library: Library::Movies,
                                    main: vec![(main.id, target)],
                                    extras,
                                });
                            }
                            _ => {
                                // The next disc of a film that is waiting
                                // does not match the whole film's length.
                                // Rip the title that is the rest of it.
                                next_part =
                                    next_part_of_held(scan, classification, &found, self.held);
                                if let Some(part) = next_part.and_then(|id| find_title(scan, id)) {
                                    titles = vec![part];
                                }
                                review.get_or_insert(if found.candidates.is_empty() {
                                    ReviewReason::NoMatch
                                } else {
                                    ReviewReason::NotConfident
                                });
                            }
                        }
                        identification = Some(found);
                    }
                    Err(e) => {
                        review.get_or_insert(ReviewReason::LookupFailed {
                            detail: e.to_string(),
                        });
                    }
                }
            }
            DiscKind::Tv { doubles, long, .. } => {
                let episodes: Vec<EpisodeTitle> = titles
                    .iter()
                    .map(|t| EpisodeTitle {
                        id: t.id,
                        duration_secs: t.duration_secs.unwrap_or(0),
                        double: doubles.contains(&t.id),
                    })
                    .collect();
                let shows = &self.settings.shows_dir;
                let evidence = TvEvidence {
                    label: &label,
                    titles: &episodes,
                    frame_rate: titles.first().and_then(|t| t.frame_rate()),
                    // The shows library is the record of what is already filed.
                    last_filed: &|series, season| last_filed_episode(shows, series, season),
                };
                match identify_tv_with_long(self.meta, &evidence, long).await {
                    Ok((found, long_are_extras)) => {
                        if long_are_extras {
                            titles.retain(|t| !long.contains(&t.id));
                        }
                        on_event(PipelineEvent::IdentifiedTv {
                            identification: found.clone(),
                        });
                        match (found.series(), found.season) {
                            (Some(series), Some(season)) if found.confident() => {
                                original_language.clone_from(&series.original_language);
                                let name = SeriesName {
                                    title: &series.name,
                                    year: series.year,
                                    tmdb_id: series.id,
                                    server: self.settings.media_server,
                                };
                                let main = found
                                    .assignments
                                    .iter()
                                    .map(|a| {
                                        let path = name.episode_path(
                                            shows,
                                            season,
                                            a.episode,
                                            a.last_episode,
                                            a.episode_name.as_deref(),
                                            "mkv",
                                        );
                                        (a.title_id, path)
                                    })
                                    .collect();
                                filing = Some(Destinations {
                                    library: Library::Shows,
                                    main,
                                    extras: Vec::new(),
                                });
                            }
                            _ => {
                                review.get_or_insert(ReviewReason::TvUncertain {
                                    doubts: found.doubts.clone(),
                                });
                            }
                        }
                        tv = Some(found);
                    }
                    Err(e) => {
                        review.get_or_insert(ReviewReason::LookupFailed {
                            detail: e.to_string(),
                        });
                    }
                }
            }
            DiscKind::Unknown => {}
        }

        Ok(Decided {
            next_part,
            titles: titles.iter().map(|t| t.id).collect(),
            identification,
            tv,
            review,
            filing,
            original_language,
        })
    }

    /// Rip the prepared titles into `job_dir` and check each file is complete.
    ///
    /// A title that cannot be read (a scratch, say) does not cost the disc
    /// its other titles: those are still ripped and returned, with the ones
    /// that failed listed beside them. Only when no title at all could be
    /// ripped is that an error, as is anything that ends the whole disc
    /// (stopped by a person, MakeMKV refusing to work).
    ///
    /// Each file ends up alone in its title's folder, `t00` and so on. Several
    /// wanted titles are ripped in one run when the unwanted ones are small
    /// enough that copying them costs less than reading the disc again for
    /// each title (see [`rip_in_one_run`]); a title that run did not produce
    /// is then ripped on its own.
    pub async fn rip(
        &self,
        drive: &Drive,
        prepared: &Prepared,
        job_dir: &Path,
        cancel: &CancellationToken,
        on_event: Events<'_>,
    ) -> Result<Ripped, PipelineError> {
        let titles: Vec<&Title> = prepared
            .titles
            .iter()
            .filter_map(|id| find_title(&prepared.scan, *id))
            .collect();

        // Found out now rather than half an hour into the copy. The scan's
        // sizes run a little high (tracks are left out), which errs safely.
        let free = free_in(job_dir);
        let wanted_bytes: Option<u64> = titles.iter().map(|t| t.size_bytes).sum();
        if let (Some(needed), Some(free)) = (wanted_bytes, free)
            && needed > free
        {
            return Err(PipelineError::NoRoom { needed, free });
        }

        // A disc for review keeps MakeMKV's description of it, ready to add
        // to TheDiscDB once a person has said what it is.
        if matches!(prepared.plan, FilingPlan::Review { .. }) && !prepared.scan.log.is_empty() {
            std::fs::create_dir_all(job_dir)?;
            let mut log = prepared.scan.log.join("\n");
            log.push('\n');
            std::fs::write(job_dir.join(SCAN_LOG_FILE), log)?;
        }

        let mut done: Vec<Option<PathBuf>> = vec![None; titles.len()];
        // The first thing to go wrong, reported if no title is ripped at all.
        let mut first_error: Option<PipelineError> = None;
        // A drive that stalls twice is not going to read the rest either,
        // and each stall is a long wait.
        let mut stalls = 0;
        let all: Option<u64> = prepared.scan.titles.iter().map(|t| t.size_bytes).sum();
        // One run also copies the unwanted titles, which need room too.
        let room_for_all = !matches!((all, free), (Some(all), Some(free)) if all > free);
        let mut read_errors = 0;
        let mut hard_to_read: Vec<u32> = Vec::new();
        let costs = self.reader.run_costs().after_scan(prepared.scan_secs);
        if room_for_all && rip_in_one_run(&prepared.scan, &prepared.titles, costs) {
            on_event(PipelineEvent::RipPlan { runs: vec![all] });
            on_event(PipelineEvent::Stage(Stage::RippingAll {
                wanted: titles.len(),
                of: prepared.scan.titles.len(),
            }));
            let out_dir = job_dir.join(ALL_TITLES_DIR);
            let ripped = self
                .reader
                .rip_all(
                    drive.index,
                    &out_dir,
                    &prepared.selection_rule,
                    cancel,
                    &mut forward(on_event),
                )
                .await;
            let mut troubled = 0;
            match ripped {
                Ok(summary) => troubled = summary.read_errors,
                // Some titles failed, or the drive stuck on one: whatever
                // was saved is still sorted below, and the rest are tried
                // one by one.
                Err(source) if concerns_one_title(&source) => {
                    stalls += usize::from(matches!(source, makemkv::Error::Stalled(..)));
                    first_error = Some(PipelineError::Rip {
                        title: titles.first().map_or(0, |t| t.id),
                        source,
                    });
                }
                Err(source) => {
                    return Err(PipelineError::Rip {
                        title: titles.first().map_or(0, |t| t.id),
                        source,
                    });
                }
            }
            on_event(PipelineEvent::Stage(Stage::Verifying));
            for (slot, title) in done.iter_mut().zip(&titles) {
                *slot = take_from_all(&out_dir, job_dir, title.id, title.output_file.as_deref())
                    .filter(|file| self.verify(title, file).is_ok());
                // One run copied them all, so which title the trouble was
                // in is not known: it may be any of them.
                if slot.is_some() && troubled > 0 {
                    hard_to_read.push(title.id);
                }
            }
            if !hard_to_read.is_empty() {
                read_errors += troubled;
            }
            // The unwanted titles, and anything short.
            let _ = std::fs::remove_dir_all(&out_dir);
        }

        let left: Vec<usize> = (0..titles.len()).filter(|&i| done[i].is_none()).collect();
        if !left.is_empty() {
            on_event(PipelineEvent::RipPlan {
                runs: left.iter().map(|&i| titles[i].size_bytes).collect(),
            });
        }
        let mut failed: Vec<FailedTitle> = Vec::new();
        // Set when the disc itself can no longer be read: the titles still
        // to come are not tried.
        let mut disc_gone: Option<String> = None;
        for (number, &index) in left.iter().enumerate() {
            let title = titles[index];
            if let Some(why) = &disc_gone {
                failed.push(FailedTitle {
                    title: title.id,
                    detail: format!("not tried: {why}"),
                });
                continue;
            }
            on_event(PipelineEvent::Stage(Stage::Ripping {
                title: title.id,
                number: number + 1,
                of: left.len(),
            }));
            // One folder per title, so the file that appears is unambiguous.
            let out_dir = job_dir.join(format!("t{:02}", title.id));
            // Clear out a short file left by a one-run rip.
            let _ = std::fs::remove_dir_all(&out_dir);
            let ripped = self
                .reader
                .rip_title(
                    drive.index,
                    title.id,
                    &out_dir,
                    &prepared.selection_rule,
                    cancel,
                    &mut forward(on_event),
                )
                .await;
            let error = match ripped {
                Ok(summary) => {
                    on_event(PipelineEvent::Stage(Stage::Verifying));
                    let checked = match summary.files.as_slice() {
                        [file] => self.verify(title, file).map(|()| file.clone()),
                        files => Err(PipelineError::Verify {
                            title: title.id,
                            detail: format!("expected one file, found {}", files.len()),
                        }),
                    };
                    match checked {
                        Ok(file) => {
                            done[index] = Some(file);
                            if summary.read_errors > 0 {
                                read_errors += summary.read_errors;
                                hard_to_read.push(title.id);
                            }
                            continue;
                        }
                        Err(error) => error,
                    }
                }
                Err(source) if ends_the_disc(&source) => {
                    return Err(PipelineError::Rip {
                        title: title.id,
                        source,
                    });
                }
                Err(source) => {
                    stalls += usize::from(matches!(source, makemkv::Error::Stalled(..)));
                    if !concerns_one_title(&source) || stalls >= 2 {
                        disc_gone = Some(source.to_string());
                    }
                    PipelineError::Rip {
                        title: title.id,
                        source,
                    }
                }
            };
            // Nothing half-written is left to be mistaken for a rip.
            let _ = std::fs::remove_dir_all(&out_dir);
            failed.push(FailedTitle {
                title: title.id,
                detail: match &error {
                    PipelineError::Rip { source, .. } => source.to_string(),
                    PipelineError::Verify { detail, .. } => detail.clone(),
                    other => other.to_string(),
                },
            });
            first_error.get_or_insert(error);
        }
        if done.iter().all(Option::is_none)
            && let Some(error) = first_error
        {
            return Err(error);
        }
        Ok(Ripped {
            files: done,
            failed,
            read_errors,
            hard_to_read,
        })
    }

    /// Open the tray, if the settings ask for it. Returns the reason if the
    /// tray would not open; that never fails the disc.
    pub async fn eject(&self, drive: &Drive, on_event: Events<'_>) -> Option<String> {
        if !self.settings.auto_eject {
            return None;
        }
        on_event(PipelineEvent::Stage(Stage::Ejecting));
        self.tray
            .eject(drive.device.as_deref())
            .await
            .err()
            .map(|e| e.to_string())
    }

    /// Carry out the filing plan for ripped `files` (as returned by
    /// [`Pipeline::rip`]). Does not touch the drive, so it can run while the
    /// next disc is being read.
    pub async fn file(
        &self,
        prepared: &Prepared,
        files: Vec<Option<PathBuf>>,
        on_event: Events<'_>,
    ) -> Result<Outcome, PipelineError> {
        let (library, targets) = match &prepared.plan {
            FilingPlan::Review { reason } => {
                return Ok(Outcome::NeedsReview {
                    reason: reason.clone(),
                    files: files.into_iter().flatten().collect(),
                });
            }
            FilingPlan::AlreadyInLibrary { path } => {
                return Ok(Outcome::AlreadyInLibrary { path: path.clone() });
            }
            FilingPlan::File { library, targets } => (*library, targets),
        };
        on_event(PipelineEvent::Stage(Stage::Filing));
        let root = match library {
            Library::Movies => &self.settings.movies_dir,
            Library::Shows => &self.settings.shows_dir,
        };

        // A title that could not be ripped has no file, and is passed over.
        let moves: Vec<(&PathBuf, &PathBuf)> = files
            .iter()
            .zip(targets)
            .filter_map(|(file, target)| Some((file.as_ref()?, target)))
            .collect();
        let mut paths = Vec::with_capacity(moves.len());
        for (index, (file, target)) in moves.iter().enumerate() {
            match self.move_one(file, root, target, on_event).await? {
                Moved::Done => paths.push((*target).clone()),
                // Whatever is left waits; earlier files are already in place.
                Moved::LibraryUnavailable => {
                    return Ok(Outcome::WaitingForLibrary {
                        pending: moves[index..]
                            .iter()
                            .map(|(file, target)| Filing {
                                file: (*file).clone(),
                                target: (*target).clone(),
                            })
                            .collect(),
                    });
                }
                Moved::Conflict(path) => {
                    return Ok(Outcome::NeedsReview {
                        reason: ReviewReason::DestinationExists { path },
                        files: moves[index..]
                            .iter()
                            .map(|(file, _)| (*file).clone())
                            .collect(),
                    });
                }
            }
        }
        Ok(Outcome::Filed { paths })
    }

    /// Check the ripped file is complete: it must report a running time that
    /// matches the scan.
    fn verify(&self, title: &Title, file: &Path) -> Result<(), PipelineError> {
        check_running_time(self.probe, title.duration_secs, file).map_err(|detail| {
            PipelineError::Verify {
                title: title.id,
                detail,
            }
        })
    }

    async fn move_one(
        &self,
        source: &Path,
        root: &Path,
        target: &Path,
        on_event: Events<'_>,
    ) -> Result<Moved, PipelineError> {
        let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel::<(u64, u64)>();
        let moving = tokio::task::spawn_blocking({
            let (source, root, target) = (source.to_owned(), root.to_owned(), target.to_owned());
            move || {
                move_into_library(&source, &root, &target, &mut |done, total| {
                    let _ = progress_tx.send((done, total));
                })
            }
        });
        // Ends when the move finishes and drops its sender.
        while let Some((done, total)) = progress_rx.recv().await {
            let fraction = if total == 0 {
                1.0
            } else {
                done as f32 / total as f32
            };
            on_event(PipelineEvent::Progress {
                current: fraction,
                total: fraction,
            });
        }

        match moving.await.map_err(std::io::Error::other)? {
            Ok(MoveOutcome::Renamed | MoveOutcome::Copied) => Ok(Moved::Done),
            Ok(MoveOutcome::AlreadyThere) => {
                // The library already holds these exact bytes.
                std::fs::remove_file(source)?;
                Ok(Moved::Done)
            }
            Err(MoveError::LibraryUnavailable(_)) => Ok(Moved::LibraryUnavailable),
            Err(MoveError::Conflict(path)) => Ok(Moved::Conflict(path)),
            Err(other) => Err(other.into()),
        }
    }
}

enum Moved {
    Done,
    LibraryUnavailable,
    Conflict(PathBuf),
}

/// A film whose earlier disc is ripped and waiting for its next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldFilm {
    pub tmdb_id: u64,
    /// How much of the film is ripped so far.
    pub secs: u32,
}

/// How far, in minutes, what is held plus a title may be from the film's
/// running time for the title to count as the rest of the film.
const NEXT_PART_FITS_MINS: f32 = 4.0;
/// How well the disc's name has to match a held film's for the disc to be
/// looked at as that film's next disc.
const HELD_NAME_SCORE: f32 = 0.75;

/// The title that is the rest of a film held for its next disc: the one
/// that, added to what is held, comes to the film's running time. The second
/// disc of a long film often carries a documentary longer than what is left
/// of the film, so the longest title is not to be trusted there.
fn next_part_of_held(
    scan: &DiscScan,
    classification: &Classification,
    found: &MovieIdentification,
    held: &[HeldFilm],
) -> Option<u32> {
    let repeats = |id: u32| {
        classification
            .dropped
            .iter()
            .any(|(dropped, reason)| *dropped == id && *reason == DropReason::Duplicate)
    };
    let mut best: Option<(f32, u32)> = None;
    for candidate in &found.candidates {
        let Some(runtime) = candidate.runtime_mins else {
            continue;
        };
        if candidate.title_score < HELD_NAME_SCORE {
            continue;
        }
        for film in held.iter().filter(|h| h.tmdb_id == candidate.movie.id) {
            for title in scan.titles.iter().filter(|t| !repeats(t.id)) {
                let Some(secs) = title.duration_secs else {
                    continue;
                };
                let off = runtime_delta_mins(film.secs + secs, title.frame_rate(), runtime);
                if off <= NEXT_PART_FITS_MINS && best.is_none_or(|(least, _)| off < least) {
                    best = Some((off, title.id));
                }
            }
        }
    }
    best.map(|(_, id)| id)
}

/// What identification settled, before checking the library.
struct Decided {
    /// The title to rip as the film, when it is not the one the disc's shape
    /// pointed to: the rest of a film held for its next disc.
    next_part: Option<u32>,
    /// The titles to rip if the disc goes to review.
    titles: Vec<u32>,
    identification: Option<MovieIdentification>,
    tv: Option<TvIdentification>,
    review: Option<ReviewReason>,
    filing: Option<Destinations>,
    original_language: Option<String>,
}

/// Where each title goes: the film or episodes, then any bonus features.
struct Destinations {
    library: Library,
    main: Vec<(u32, PathBuf)>,
    extras: Vec<(u32, PathBuf)>,
}

/// Titles set aside as too short or unlike the film that are still long
/// enough to be bonus features, in the disc's own order. Without TheDiscDB
/// nothing more is known about them.
fn unnamed_extras(scan: &DiscScan, classification: &Classification) -> Vec<u32> {
    let mut extras: Vec<&Title> = classification
        .dropped
        .iter()
        .filter(|(_, reason)| *reason == DropReason::Extra)
        .filter_map(|(id, _)| find_title(scan, *id))
        .filter(|t| t.duration_secs.is_some_and(|secs| secs >= MIN_EXTRA_SECS))
        .collect();
    extras.sort_by_key(|t| t.original_title_id.unwrap_or(t.id));
    extras.into_iter().map(|t| t.id).collect()
}

/// Which titles to rip, and a reason for review if the disc's shape alone
/// rules out filing it unseen.
fn titles_to_rip<'s>(
    scan: &'s DiscScan,
    classification: &Classification,
) -> Result<(Vec<&'s Title>, Option<ReviewReason>), PipelineError> {
    let (ids, review): (Vec<u32>, Option<ReviewReason>) = match &classification.kind {
        DiscKind::Movie { main, alternates } if alternates.is_empty() => (vec![*main], None),
        DiscKind::Movie { main, alternates } => (
            std::iter::once(*main)
                .chain(alternates.iter().copied())
                .collect(),
            Some(ReviewReason::AlternateVersions),
        ),
        DiscKind::Tv { episodes, .. } => (episodes.clone(), None),
        DiscKind::Unknown => {
            // A repeat of a title already in the list would be copied for
            // nothing: the person choosing gains no version from it.
            let repeats = |id: u32| {
                classification
                    .dropped
                    .iter()
                    .any(|(dropped, reason)| *dropped == id && *reason == DropReason::Duplicate)
            };
            let mut by_length: Vec<&Title> =
                scan.titles.iter().filter(|t| !repeats(t.id)).collect();
            by_length.sort_by_key(|t| std::cmp::Reverse(t.duration_secs));
            (
                by_length
                    .iter()
                    .take(MAX_UNCLEAR_TITLES)
                    .map(|t| t.id)
                    .collect(),
                Some(ReviewReason::UnclearDisc),
            )
        }
    };
    let titles: Vec<&Title> = ids.iter().filter_map(|id| find_title(scan, *id)).collect();
    if titles.is_empty() {
        return Err(PipelineError::NothingToRip);
    }
    Ok((titles, review))
}

/// Bytes free on the disk `dir` is on, or will be on once it is made.
fn free_in(dir: &Path) -> Option<u64> {
    dir.ancestors()
        .find(|dir| dir.is_dir())
        .and_then(crate::fsutil::free_bytes)
}

/// True for a failure that is about the title being ripped and says nothing
/// of the next: it could not be read or saved, or the drive stuck on it.
fn concerns_one_title(error: &makemkv::Error) -> bool {
    matches!(
        error,
        makemkv::Error::RipFailed { .. } | makemkv::Error::Stalled(..)
    )
}

/// True for a failure after which nothing ripped so far is kept: a person
/// stopped the rip, or MakeMKV cannot or will not work at all. (A disc
/// MakeMKV refuses stays in the drive to be ripped whole later.)
fn ends_the_disc(error: &makemkv::Error) -> bool {
    use makemkv::Error;
    matches!(
        error,
        Error::Cancelled
            | Error::NotFound(_)
            | Error::Spawn(_)
            | Error::EvaluationExpired
            | Error::KeyExpired
            | Error::VersionTooOld
            | Error::Registration(_)
    )
}

/// True when ripping every title in one run should be quicker than one run
/// per wanted title. Each run saved spares a fresh read of the disc's layout;
/// the price is copying the titles nobody wants, which is only worth it when
/// they are small (trailers, short extras) and not, say, a TV disc's "play
/// all" title, which is as big as all its episodes.
pub fn rip_in_one_run(scan: &DiscScan, wanted: &[u32], costs: RunCosts) -> bool {
    if wanted.len() < 2 || wanted.iter().any(|id| find_title(scan, *id).is_none()) {
        return false;
    }
    let unwanted: Option<u64> = scan
        .titles
        .iter()
        .filter(|t| !wanted.contains(&t.id))
        .map(|t| t.size_bytes)
        .sum();
    let Some(unwanted) = unwanted else {
        return false;
    };
    let runs_saved = (wanted.len() - 1) as f64;
    unwanted as f64 / costs.bytes_per_sec <= runs_saved * costs.secs_per_run
}

/// Move title `id`'s file out of a one-run rip's folder into the title's own
/// folder, as a one-title rip would have left it. MakeMKV names it as the
/// scan said it would (`output_file`); failing that, by its `_tNN` ending.
pub fn take_from_all(
    all_dir: &Path,
    job_dir: &Path,
    id: u32,
    output_file: Option<&str>,
) -> Option<PathBuf> {
    let ending = format!("_t{id:02}.mkv");
    let found = output_file
        .map(|name| all_dir.join(name))
        .filter(|path| path.is_file())
        .or_else(|| {
            std::fs::read_dir(all_dir)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .find(|path| {
                    path.is_file()
                        && path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.to_ascii_lowercase().ends_with(&ending))
                })
        })?;
    let dir = job_dir.join(format!("t{id:02}"));
    std::fs::create_dir_all(&dir).ok()?;
    let to = dir.join(found.file_name()?);
    std::fs::rename(&found, &to).ok()?;
    Some(to)
}

fn find_title(scan: &DiscScan, id: u32) -> Option<&Title> {
    scan.titles.iter().find(|t| t.id == id)
}

/// Seconds as `h:mm:ss`.
fn clock(secs: u32) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// Adapt MakeMKV's progress events to pipeline events.
fn forward(on_event: Events<'_>) -> impl FnMut(ProgressEvent) + Send {
    move |event| match event {
        ProgressEvent::Progress { current, total } => {
            on_event(PipelineEvent::Progress { current, total });
        }
        ProgressEvent::CurrentTask(name) => on_event(PipelineEvent::Task { name }),
        ProgressEvent::TotalTask { code, name } => on_event(PipelineEvent::Phase { code, name }),
        ProgressEvent::Message(_) => {}
    }
}

/// Remove the job's folders if, and only if, they are empty.
fn remove_empty_dirs(job_dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(job_dir) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_dir(entry.path());
        }
    }
    let _ = std::fs::remove_dir(job_dir);
}

fn write_record(job_dir: &Path, report: &DiscReport, scan: &DiscScan) -> std::io::Result<()> {
    let record = serde_json::json!({ "report": report, "scan": scan });
    let json = serde_json::to_string_pretty(&record).map_err(std::io::Error::other)?;
    std::fs::create_dir_all(job_dir)?;
    std::fs::write(job_dir.join("job.json"), json)
}

/// Check a ripped file is complete: it must report a running time that
/// matches the one the disc scan gave (`expected`, when known). A file
/// MakeMKV has not finished cannot even be read, as it writes the running
/// time last. Says what is wrong if anything is.
pub fn check_running_time(
    probe: &impl MediaProbe,
    expected: Option<u32>,
    file: &Path,
) -> Result<(), String> {
    let info = probe.probe(file).map_err(|e| e.to_string())?;
    let Some(actual) = info.duration_secs else {
        return Err("the file records no running time".to_owned());
    };
    if let Some(expected) = expected {
        let allowed = (f64::from(expected) * DURATION_TOLERANCE).max(2.0);
        if f64::from(actual.abs_diff(expected)) > allowed {
            return Err(format!(
                "the file runs {} but the disc said {}",
                clock(actual),
                clock(expected)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tempfile::TempDir;

    use super::*;
    use crate::identify::testing::{Broken, Fake, FakeBoth, FakeTv};
    use crate::identify::{MovieCandidate, MovieSummary};
    use crate::library::{LIBRARY_MARKER, mark_library_root};
    use crate::makemkv::{DriveState, Stream};

    /// A disc reader that returns a canned scan and writes small files.
    struct FakeReader {
        scan: DiscScan,
        fail_title: Option<u32>,
        ripped: Mutex<Vec<(u32, String)>>,
        /// One-run rips: the rule each was given.
        ripped_all: Mutex<Vec<String>>,
        /// A title a one-run rip fails to save (a one-title rip still works).
        all_misses: Option<u32>,
        /// TheDiscDB fingerprint of the disc, if it is mounted.
        fingerprint: Option<String>,
        /// How many read errors every rip reports while copying.
        read_errors: u32,
    }

    impl FakeReader {
        fn new(scan: DiscScan) -> Self {
            Self {
                scan,
                fail_title: None,
                ripped: Mutex::new(Vec::new()),
                ripped_all: Mutex::new(Vec::new()),
                all_misses: None,
                fingerprint: None,
                read_errors: 0,
            }
        }

        fn one_runs(&self) -> usize {
            self.ripped_all.lock().unwrap().len()
        }

        fn ripped_titles(&self) -> Vec<u32> {
            self.ripped
                .lock()
                .unwrap()
                .iter()
                .map(|(t, _)| *t)
                .collect()
        }

        fn rules(&self) -> Vec<String> {
            self.ripped
                .lock()
                .unwrap()
                .iter()
                .map(|(_, r)| r.clone())
                .collect()
        }
    }

    impl DiscReader for FakeReader {
        async fn fingerprint(&self, _drive: &Drive) -> Option<String> {
            self.fingerprint.clone()
        }

        async fn scan(
            &self,
            _drive: u32,
            _cancel: &CancellationToken,
            on_event: &mut (dyn FnMut(ProgressEvent) + Send),
        ) -> Result<DiscScan, makemkv::Error> {
            on_event(ProgressEvent::CurrentTask("Scanning contents".into()));
            Ok(self.scan.clone())
        }

        async fn rip_title(
            &self,
            _drive: u32,
            title: u32,
            out_dir: &Path,
            selection_rule: &str,
            _cancel: &CancellationToken,
            on_event: &mut (dyn FnMut(ProgressEvent) + Send),
        ) -> Result<RipSummary, makemkv::Error> {
            self.ripped
                .lock()
                .unwrap()
                .push((title, selection_rule.to_owned()));
            if self.fail_title == Some(title) {
                return Err(makemkv::Error::RipFailed {
                    saved: 0,
                    failed: 1,
                    detail: None,
                });
            }
            on_event(ProgressEvent::Progress {
                current: 1.0,
                total: 1.0,
            });
            std::fs::create_dir_all(out_dir).unwrap();
            let file = out_dir.join(format!("title_t{title:02}.mkv"));
            std::fs::write(&file, format!("contents of title {title}")).unwrap();
            Ok(RipSummary {
                saved: 1,
                failed: 0,
                selection_applied: true,
                files: vec![file],
                read_errors: self.read_errors,
            })
        }

        async fn rip_all(
            &self,
            _drive: u32,
            out_dir: &Path,
            selection_rule: &str,
            _cancel: &CancellationToken,
            on_event: &mut (dyn FnMut(ProgressEvent) + Send),
        ) -> Result<RipSummary, makemkv::Error> {
            self.ripped_all
                .lock()
                .unwrap()
                .push(selection_rule.to_owned());
            std::fs::create_dir_all(out_dir).unwrap();
            let mut files = Vec::new();
            let missed = self.fail_title.or(self.all_misses);
            for title in &self.scan.titles {
                if missed == Some(title.id) {
                    continue;
                }
                let file = out_dir.join(format!("DISC-A1_t{:02}.mkv", title.id));
                std::fs::write(&file, format!("contents of title {}", title.id)).unwrap();
                files.push(file);
            }
            on_event(ProgressEvent::Progress {
                current: 1.0,
                total: 1.0,
            });
            let saved = files.len() as u32;
            if missed.is_some() {
                return Err(makemkv::Error::RipFailed {
                    saved,
                    failed: 1,
                    detail: None,
                });
            }
            Ok(RipSummary {
                saved,
                failed: 0,
                selection_applied: true,
                files,
                read_errors: self.read_errors,
            })
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_scan_of_a_backup_keeps_the_discs_own_label() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        // MakeMKV names a folder of files after the folder.
        let script = dir.path().join("makemkvcon");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'CINFO:2,0,\"VIDEO_TS\"'\necho 'CINFO:32,0,\"disc\"'\necho 'TCOUNT:0'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let makemkv = MakeMkv::new(&script);
        let reader = FromBackup {
            makemkv: &makemkv,
            folder: dir.path().join("job").join("disc").join("VIDEO_TS"),
            label: Some("GE_103519".to_owned()),
        };

        let scan = reader
            .scan(0, &CancellationToken::new(), &mut |_| {})
            .await
            .unwrap();

        assert_eq!(scan.name, None);
        assert_eq!(scan.volume_name.as_deref(), Some("GE_103519"));
    }

    #[derive(Default)]
    struct FakeTray {
        ejected: Mutex<Vec<Option<String>>>,
        refuse: bool,
    }

    impl Tray for FakeTray {
        async fn eject(&self, device: Option<&str>) -> Result<(), EjectError> {
            self.ejected.lock().unwrap().push(device.map(str::to_owned));
            if self.refuse {
                Err(EjectError::Refused("drive busy".into()))
            } else {
                Ok(())
            }
        }
    }

    /// Reports each ripped file as running exactly as long as the scan said,
    /// unless told to lie.
    struct FakeProbe {
        scan: DiscScan,
        short_by_secs: u32,
    }

    impl MediaProbe for FakeProbe {
        fn probe(&self, path: &Path) -> Result<MediaInfo, ProbeError> {
            let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
            let id: u32 = stem.rsplit_once("_t").unwrap().1.parse().unwrap();
            let duration = find_title(&self.scan, id).unwrap().duration_secs.unwrap();
            Ok(MediaInfo {
                duration_secs: Some(duration - self.short_by_secs),
                ..MediaInfo::default()
            })
        }
    }

    fn stream(kind: &str, lang: Option<&str>) -> Stream {
        Stream {
            index: 0,
            kind: Some(kind.to_owned()),
            codec: None,
            lang_code: lang.map(str::to_owned),
            lang_name: None,
            channels: None,
            frame_rate: (kind == "Video").then_some(25.0),
            video_size: None,
            aspect_ratio: None,
        }
    }

    /// A disc whose titles run the given minutes, each with English and French
    /// audio and subtitles.
    fn disc(name: &str, volume: &str, minutes: &[f64]) -> DiscScan {
        DiscScan {
            name: Some(name.to_owned()),
            volume_name: Some(volume.to_owned()),
            disc_type: Some("DVD disc".into()),
            min_length_secs: 120,
            titles: minutes
                .iter()
                .enumerate()
                .map(|(i, m)| Title {
                    id: i as u32,
                    name: None,
                    duration_secs: Some((m * 60.0) as u32),
                    size_bytes: Some((m * 50_000_000.0) as u64 + i as u64 * 90_000_000),
                    chapters: None,
                    source_file: None,
                    original_title_id: Some(i as u32 + 1),
                    segments_count: None,
                    segments_map: None,
                    output_file: None,
                    streams: vec![
                        stream("Video", None),
                        stream("Audio", Some("eng")),
                        stream("Audio", Some("fre")),
                        stream("Subtitles", Some("eng")),
                        stream("Subtitles", Some("fre")),
                    ],
                })
                .collect(),
            messages: Vec::new(),
            log: Vec::new(),
        }
    }

    fn films() -> Fake {
        Fake::new(&[
            (634, "Bridget Jones's Diary", 2001, Some(97)),
            (9001, "Bridget Jones: The Edge of Reason", 2004, Some(108)),
            (9500, "Amélie", 2001, Some(122)),
        ])
        .with_original_language(9500, "fr")
    }

    /// TheDiscDB with at most one record, for the fingerprint `HASH`.
    #[derive(Default)]
    struct FakeDb {
        record: Option<discdb::DiscRecord>,
        down: bool,
    }

    const HASH: &str = "0123456789ABCDEF0123456789ABCDEF";

    impl DiscDatabase for FakeDb {
        async fn lookup(
            &self,
            content_hash: &str,
        ) -> Result<Option<discdb::DiscRecord>, discdb::DiscDbError> {
            if self.down {
                return Err(discdb::DiscDbError::Http(503));
            }
            Ok(self.record.clone().filter(|_| content_hash == HASH))
        }
    }

    struct World {
        _dir: TempDir,
        settings: Settings,
        drive: Drive,
        discdb: FakeDb,
    }

    fn world() -> World {
        let dir = TempDir::new().unwrap();
        let settings = Settings {
            movies_dir: dir.path().join("Movies"),
            shows_dir: dir.path().join("Shows"),
            staging_dir: dir.path().join("Staging"),
            language: "en-GB".into(),
            ..Settings::default()
        };
        for library in [&settings.movies_dir, &settings.shows_dir] {
            std::fs::create_dir_all(library).unwrap();
            mark_library_root(library).unwrap();
        }
        World {
            _dir: dir,
            settings,
            drive: Drive {
                index: 0,
                state: DriveState::Inserted,
                state_code: 2,
                flags: 1,
                drive_name: "Test Drive".into(),
                disc_name: "DISC".into(),
                device: Some("/dev/rdisk9".into()),
            },
            discdb: FakeDb::default(),
        }
    }

    struct Run {
        result: Result<DiscReport, PipelineError>,
        reader: FakeReader,
        tray: FakeTray,
        events: Vec<PipelineEvent>,
    }

    async fn run_with(
        world: &World,
        scan: DiscScan,
        meta: &(impl Metadata + TvMetadata),
        tweak: impl FnOnce(&mut FakeReader, &mut FakeTray, &mut FakeProbe),
    ) -> Run {
        let mut reader = FakeReader::new(scan.clone());
        let mut tray = FakeTray::default();
        let mut probe = FakeProbe {
            scan,
            short_by_secs: 0,
        };
        tweak(&mut reader, &mut tray, &mut probe);
        let mut events = Vec::new();
        let result = Pipeline {
            reader: &reader,
            meta,
            tray: &tray,
            probe: &probe,
            discdb: &world.discdb,
            settings: &world.settings,
            held: &[],
        }
        .process(&world.drive, "job-1", &CancellationToken::new(), &mut |e| {
            events.push(e);
        })
        .await;
        Run {
            result,
            reader,
            tray,
            events,
        }
    }

    /// Friends: two seasons of 22-minute episodes. The id is made up.
    fn shows() -> FakeTv {
        FakeTv::default()
            .series(100, "Friends", 1994)
            .season(100, 1, &[Some(22); 24])
            .season(100, 2, &[Some(22); 24])
    }

    fn meta() -> FakeBoth {
        FakeBoth {
            films: films(),
            tv: shows(),
        }
    }

    async fn run(world: &World, scan: DiscScan) -> Run {
        run_with(world, scan, &meta(), |_, _, _| {}).await
    }

    fn bridget() -> DiscScan {
        // 97 minutes at PAL speed, plus two extras.
        disc(
            "BRIDGET_JONES_DIARY",
            "BRIDGET_JONES_DIARY",
            &[93.1, 12.0, 4.0],
        )
    }

    #[tokio::test]
    async fn confident_film_is_ripped_filed_and_ejected() {
        let w = world();
        let run = run(&w, bridget()).await;
        let report = run.result.unwrap();

        let expected = w.settings.movies_dir.join(
            "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv",
        );
        assert_eq!(
            report.outcome,
            Outcome::Filed {
                paths: vec![expected.clone()]
            }
        );
        assert_eq!(
            std::fs::read_to_string(&expected).unwrap(),
            "contents of title 0"
        );

        assert_eq!(run.reader.ripped_titles(), [0], "extras are not ripped");
        assert_eq!(
            run.reader.rules(),
            [
                "-sel:all,+sel:video,+sel:(audio&(eng|nolang)),+sel:(subtitle&(eng)),-sel:mvcvideo,=100:all,-10:(eng)"
            ]
        );
        assert_eq!(
            *run.tray.ejected.lock().unwrap(),
            [Some("/dev/rdisk9".to_owned())]
        );
        assert_eq!(report.eject_error, None);
        assert!(
            !report.job_dir.exists(),
            "staging is cleaned up after filing"
        );

        let stages: Vec<&Stage> = run
            .events
            .iter()
            .filter_map(|e| match e {
                PipelineEvent::Stage(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(
            stages,
            [
                &Stage::Scanning,
                &Stage::Identifying,
                &Stage::Ripping {
                    title: 0,
                    number: 1,
                    of: 1
                },
                &Stage::Verifying,
                &Stage::Ejecting,
                &Stage::Filing,
            ]
        );
        assert!(
            run.events
                .iter()
                .any(|e| matches!(e, PipelineEvent::Identified { .. }))
        );
        assert!(
            run.events
                .iter()
                .any(|e| matches!(e, PipelineEvent::Progress { .. }))
        );
    }

    #[tokio::test]
    async fn foreign_film_keeps_its_original_audio() {
        let w = world();
        let run = run(&w, disc("AMELIE", "AMELIE", &[117.1])).await;
        assert!(matches!(run.result.unwrap().outcome, Outcome::Filed { .. }));
        let rules = run.reader.rules();
        assert!(
            rules[0].contains("+sel:(audio&(eng|fre|nolang))"),
            "{}",
            rules[0]
        );
        assert!(rules[0].contains("+sel:(subtitle&(eng))"), "{}", rules[0]);
    }

    #[tokio::test]
    async fn useless_volume_label_falls_back_to_the_disc_name() {
        let w = world();
        let run = run(&w, disc("Bridget Jones's Diary", "DVD_VIDEO", &[93.1])).await;
        assert!(matches!(run.result.unwrap().outcome, Outcome::Filed { .. }));
    }

    #[tokio::test]
    async fn unidentified_disc_is_still_ripped_and_kept_for_review() {
        let w = world();
        let run = run(&w, disc("DVD_VIDEO", "DVD_VIDEO", &[101.0])).await;
        let report = run.result.unwrap();

        let Outcome::NeedsReview { reason, files } = &report.outcome else {
            panic!("unexpected: {:?}", report.outcome);
        };
        assert_eq!(*reason, ReviewReason::NoMatch);
        assert_eq!(files.len(), 1);
        assert!(files[0].starts_with(&w.settings.staging_dir));
        assert!(files[0].exists());
        // Nothing is known about the film, so no audio is dropped.
        assert!(run.reader.rules()[0].contains("+sel:audio,"));
        assert_eq!(
            run.tray.ejected.lock().unwrap().len(),
            1,
            "ejected for the next disc"
        );

        let record = std::fs::read_to_string(report.job_dir.join("job.json")).unwrap();
        assert!(record.contains("no_match"));
        assert!(record.contains("DVD_VIDEO"));
    }

    #[test]
    fn the_rest_of_a_held_film_is_ripped_not_the_longer_documentary() {
        // Disc 2 of a 195-minute film on PAL discs: 2:08:03 is held. The
        // disc has the last 58:46 of the film, a short, and a 77-minute
        // documentary, which is the longest title.
        let scan = disc("SCHINDLERS_LIST", "SCHINDLERS_LIST", &[58.77, 11.45, 77.48]);
        let classification = classify(&title_facts(&scan));
        let candidate = |id: u64, runtime: Option<u32>, title_score: f32| MovieCandidate {
            movie: MovieSummary {
                id,
                title: "Schindler's List".into(),
                original_title: None,
                original_language: Some("en".into()),
                year: Some(1993),
                popularity: 1.0,
                vote_count: 0,
                poster_path: None,
                overview: None,
            },
            runtime_mins: runtime,
            score: 0.5,
            title_score,
            runtime_delta_mins: None,
        };
        let found = |candidate| MovieIdentification {
            candidates: vec![candidate],
            confident: false,
        };
        let held = [HeldFilm {
            tmdb_id: 424,
            secs: 7683,
        }];
        let part = |found: &MovieIdentification, held: &[HeldFilm]| {
            next_part_of_held(&scan, &classification, found, held)
        };

        assert_eq!(part(&found(candidate(424, Some(195), 1.0)), &held), Some(0));
        // Nothing is held, another film is held, or the name is a poor match.
        assert_eq!(part(&found(candidate(424, Some(195), 1.0)), &[]), None);
        assert_eq!(part(&found(candidate(9, Some(195), 1.0)), &held), None);
        assert_eq!(part(&found(candidate(424, Some(195), 0.4)), &held), None);
        // No title is the right length for what is left of the film.
        assert_eq!(part(&found(candidate(424, Some(260), 1.0)), &held), None);
        assert_eq!(part(&found(candidate(424, None, 1.0)), &held), None);
    }

    #[tokio::test]
    async fn uncertain_match_goes_to_review_with_its_candidates() {
        let w = world();
        // Matches the title, but runs 20 minutes longer than either film.
        let run = run(&w, disc("BRIDGET_JONES", "BRIDGET_JONES", &[140.0])).await;
        let report = run.result.unwrap();
        assert!(matches!(
            report.outcome,
            Outcome::NeedsReview {
                reason: ReviewReason::NotConfident,
                ..
            }
        ));
        assert!(!report.identification.unwrap().candidates.is_empty());
    }

    fn friends_s2(episodes: &[u32]) -> Vec<String> {
        episodes
            .iter()
            .map(|e| format!("Friends (1994) [tmdbid-100]/Season 02/Friends (1994) S02E{e:02}.mkv"))
            .collect()
    }

    #[tokio::test]
    async fn tv_disc_with_a_clear_label_is_filed_as_episodes() {
        let w = world();
        let run = run(
            &w,
            disc("FRIENDS_S2_D1", "FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 3.0]),
        )
        .await;
        let report = run.result.unwrap();

        let expected: Vec<PathBuf> = friends_s2(&[1, 2, 3])
            .iter()
            .map(|p| w.settings.shows_dir.join(p))
            .collect();
        assert_eq!(
            report.outcome,
            Outcome::Filed {
                paths: expected.clone()
            }
        );
        assert_eq!(
            std::fs::read_to_string(&expected[2]).unwrap(),
            "contents of title 2"
        );
        assert_eq!(
            run.reader.one_runs(),
            1,
            "the 3-minute extra costs less than reading the disc twice more"
        );
        assert!(run.reader.ripped_titles().is_empty());
        assert_eq!(report.identification, None);
        assert!(report.tv.unwrap().confident());
        assert!(
            !report.job_dir.exists(),
            "staging is cleaned up after filing"
        );
        assert!(
            run.events
                .iter()
                .any(|e| matches!(e, PipelineEvent::IdentifiedTv { .. }))
        );
    }

    #[tokio::test]
    async fn later_tv_disc_carries_on_from_the_library() {
        let w = world();
        for path in friends_s2(&[1, 2, 3, 4]) {
            let path = w.settings.shows_dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "filed earlier").unwrap();
        }
        let run = run(&w, disc("FRIENDS_S2_D2", "FRIENDS_S2_D2", &[22.0, 21.5])).await;
        let expected: Vec<PathBuf> = friends_s2(&[5, 6])
            .iter()
            .map(|p| w.settings.shows_dir.join(p))
            .collect();
        assert_eq!(
            run.result.unwrap().outcome,
            Outcome::Filed { paths: expected }
        );
    }

    #[tokio::test]
    async fn uncertain_tv_disc_is_ripped_and_kept_with_its_doubts() {
        let w = world();
        // Not disc 1, and nothing of this season is in the library.
        let later_disc = run(&w, disc("FRIENDS_S2_D3", "FRIENDS_S2_D3", &[22.0, 21.5])).await;
        let report = later_disc.result.unwrap();
        let Outcome::NeedsReview { reason, files } = &report.outcome else {
            panic!("unexpected: {:?}", report.outcome);
        };
        assert_eq!(
            *reason,
            ReviewReason::TvUncertain {
                doubts: vec![TvDoubt::StartUnknown]
            }
        );
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|f| f.exists()));
        // The best guess is recorded for the review screen.
        assert_eq!(report.tv.as_ref().unwrap().assignments.len(), 2);
        assert!(report.job_dir.join("job.json").exists());

        // A series nobody has heard of.
        let unknown = run(
            &w,
            disc("OBSCURE_SHOW_S1_D1", "OBSCURE_SHOW_S1_D1", &[22.0, 21.5]),
        )
        .await;
        assert!(matches!(
            unknown.result.unwrap().outcome,
            Outcome::NeedsReview {
                reason: ReviewReason::TvUncertain { .. },
                ..
            }
        ));
    }

    #[tokio::test]
    async fn two_feature_length_titles_are_both_ripped_for_review() {
        let w = world();
        let run = run(
            &w,
            disc("BRIDGET_JONES_DIARY", "BRIDGET_JONES_DIARY", &[93.1, 93.1]),
        )
        .await;
        let report = run.result.unwrap();
        assert!(matches!(
            report.outcome,
            Outcome::NeedsReview {
                reason: ReviewReason::AlternateVersions,
                ..
            }
        ));
        assert_eq!(run.reader.one_runs(), 1, "nothing else on the disc");
        assert!(
            w.settings.movies_dir.read_dir().unwrap().count() == 1,
            "only the marker"
        );
    }

    /// The titles of a German *Beauty and the Beast* DVD (2026-12-06): two
    /// cuts, each in variants a few cells apart, and the longer cut's two
    /// variants listed a second time as titles 5 and 6.
    #[test]
    fn an_unclear_disc_is_not_ripped_twice_over() {
        const LONG_A: &str = "7-8,9,11-29,30-32,33-35,36,37,39,40,42-47,48-49,50-51,52";
        const LONG_B: &str = "7-8,10,11-29,30-32,33-35,36,38,39,41,42-47,48-49,50-51,52";
        let titles: [(u32, u64, &str); 8] = [
            (5258, 3_822_641_152, LONG_A),
            (5258, 3_824_474_112, LONG_B),
            (4864, 3_564_210_176, LONG_A),
            (4864, 3_566_043_136, LONG_B),
            (4864, 3_023_415_296, "7-28,29-46,47"),
            (5258, 3_822_641_152, LONG_A),
            (5258, 3_824_474_112, LONG_B),
            (285, 178_620_416, "1,2"),
        ];
        let mut scan = disc(
            "BEAUTY_AND_THE_BEAST_DE",
            "BEAUTY_AND_THE_BEAST_DE",
            &[0.0; 8],
        );
        for (title, (secs, bytes, map)) in scan.titles.iter_mut().zip(titles) {
            title.duration_secs = Some(secs);
            title.size_bytes = Some(bytes);
            title.segments_map = Some(map.to_owned());
        }
        let classification = classify(&title_facts(&scan));
        assert_eq!(classification.kind, DiscKind::Unknown);

        let (chosen, review) = titles_to_rip(&scan, &classification).unwrap();
        let ids: Vec<u32> = chosen.iter().map(|t| t.id).collect();
        assert_eq!(
            ids,
            [0, 1, 2],
            "both long variants and one short, no repeat"
        );
        assert!(matches!(review, Some(ReviewReason::UnclearDisc)));
    }

    #[test]
    fn one_run_only_when_the_unwanted_titles_are_cheap_to_copy() {
        let slow = RunCosts::SLOW_DRIVE;
        // Sizes from `disc`: 50 MB a minute, plus 90 MB per position.
        let extra = disc("D", "D", &[22.0, 21.5, 22.4, 3.0]);
        assert!(
            rip_in_one_run(&extra, &[0, 1, 2], slow),
            "a small extra rides along"
        );
        assert!(
            !rip_in_one_run(&extra, &[0], slow),
            "one title is one run anyway"
        );

        let play_all = disc("D", "D", &[22.0, 21.5, 22.4, 65.9]);
        assert!(
            !rip_in_one_run(&play_all, &[0, 1, 2], slow),
            "copying a play-all title costs more than three scans"
        );
        // A disc that took ten minutes to open costs that again for every
        // run, which is more than copying even the play-all title.
        assert!(
            rip_in_one_run(&play_all, &[0, 1, 2], slow.after_scan(641.0)),
            "unless each scan takes ten minutes"
        );
        assert_eq!(slow.after_scan(20.0), slow, "a drive is never quicker");
        // From a copy on this computer a run costs next to nothing.
        assert!(!rip_in_one_run(&play_all, &[0, 1, 2], RunCosts::LOCAL_COPY));

        let mut no_size = extra.clone();
        no_size.titles[3].size_bytes = None;
        assert!(!rip_in_one_run(&no_size, &[0, 1, 2], slow), "unknown cost");
    }

    #[tokio::test]
    async fn a_title_the_one_run_rip_missed_is_ripped_on_its_own() {
        let w = world();
        let run = run_with(
            &w,
            disc("FRIENDS_S2_D1", "FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 3.0]),
            &meta(),
            |reader, _, _| reader.all_misses = Some(1),
        )
        .await;
        let report = run.result.unwrap();
        assert!(matches!(report.outcome, Outcome::Filed { ref paths } if paths.len() == 3));
        assert_eq!(run.reader.one_runs(), 1);
        assert_eq!(run.reader.ripped_titles(), [1]);
        let plans: Vec<&Vec<Option<u64>>> = run
            .events
            .iter()
            .filter_map(|e| match e {
                PipelineEvent::RipPlan { runs } => Some(runs),
                _ => None,
            })
            .collect();
        assert_eq!(plans.len(), 2, "the extra run is announced");
        assert_eq!(plans[1].len(), 1);
    }

    #[tokio::test]
    async fn short_file_from_a_one_run_rip_is_ripped_again() {
        // The probe says every file is short, so the one-run files fail the
        // check, each title is ripped on its own and fails it too.
        let w = world();
        let run = run_with(
            &w,
            disc("FRIENDS_S2_D1", "FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 3.0]),
            &meta(),
            |_, _, probe| probe.short_by_secs = 600,
        )
        .await;
        assert!(matches!(
            run.result,
            Err(PipelineError::Verify { title: 0, .. })
        ));
        assert_eq!(run.reader.one_runs(), 1);
        // One bad title does not stop the others being tried; with none
        // good, the first failure is the one reported.
        assert_eq!(run.reader.ripped_titles(), [0, 1, 2]);
    }

    #[tokio::test]
    async fn unclear_disc_rips_only_the_longest_few() {
        let w = world();
        let decoys = [100.0, 100.1, 100.2, 100.3, 100.4, 100.5];
        let run = run(&w, disc("MYSTERY", "MYSTERY", &decoys)).await;
        let report = run.result.unwrap();
        assert!(matches!(
            report.outcome,
            Outcome::NeedsReview {
                reason: ReviewReason::UnclearDisc,
                ..
            }
        ));
        assert_eq!(run.reader.ripped_titles(), [5, 4, 3]);
    }

    #[tokio::test]
    async fn lookup_failure_does_not_stop_the_rip() {
        let w = world();
        let run = run_with(&w, bridget(), &Broken, |_, _, _| {}).await;
        let report = run.result.unwrap();
        let Outcome::NeedsReview { reason, files } = &report.outcome else {
            panic!("unexpected: {:?}", report.outcome);
        };
        assert!(matches!(reason, ReviewReason::LookupFailed { .. }));
        assert!(files[0].exists());
    }

    #[tokio::test]
    async fn unreachable_library_leaves_the_rip_waiting() {
        let w = world();
        std::fs::remove_file(w.settings.movies_dir.join(LIBRARY_MARKER)).unwrap();
        let run = run(&w, bridget()).await;
        let report = run.result.unwrap();
        let Outcome::WaitingForLibrary { pending } = &report.outcome else {
            panic!("unexpected: {:?}", report.outcome);
        };
        assert_eq!(pending.len(), 1);
        assert!(pending[0].file.exists());
        assert!(!pending[0].target.exists());
        assert!(report.job_dir.join("job.json").exists());
    }

    #[tokio::test]
    async fn film_already_in_the_library_is_not_ripped_again() {
        let w = world();
        let folder = w
            .settings
            .movies_dir
            .join("Bridget Jones's Diary (2001) [tmdbid-634]");
        std::fs::create_dir_all(&folder).unwrap();
        let existing = folder.join("Bridget Jones's Diary (2001) [tmdbid-634].mkv");
        std::fs::write(&existing, "an earlier rip").unwrap();

        let run = run(&w, bridget()).await;
        let report = run.result.unwrap();

        assert_eq!(
            report.outcome,
            Outcome::AlreadyInLibrary {
                path: existing.clone()
            }
        );
        assert!(
            run.reader.ripped_titles().is_empty(),
            "no half-hour rip for nothing"
        );
        assert_eq!(
            run.tray.ejected.lock().unwrap().len(),
            1,
            "the tray still opens"
        );
        assert!(!report.job_dir.exists(), "nothing was written to staging");
        assert_eq!(
            std::fs::read_to_string(&existing).unwrap(),
            "an earlier rip"
        );
        assert!(!run.events.iter().any(|e| matches!(
            e,
            PipelineEvent::Stage(Stage::Ripping { .. } | Stage::Filing)
        )));
    }

    #[tokio::test]
    async fn tv_disc_already_filed_is_skipped_and_a_half_filed_one_is_reviewed() {
        let w = world();
        let file = |episode: u32| {
            let path = w.settings.shows_dir.join(&friends_s2(&[episode])[0]);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "filed earlier").unwrap();
        };
        file(1);
        // Episode 1 is there but episode 2 is not: do not guess.
        let half = run(&w, disc("FRIENDS_S2_D1", "FRIENDS_S2_D1", &[22.0, 21.5])).await;
        assert!(matches!(
            half.result.unwrap().outcome,
            Outcome::NeedsReview {
                reason: ReviewReason::DestinationExists { .. },
                ..
            }
        ));

        file(2);
        let whole = run(&w, disc("FRIENDS_S2_D1", "FRIENDS_S2_D1", &[22.0, 21.5])).await;
        assert!(matches!(
            whole.result.unwrap().outcome,
            Outcome::AlreadyInLibrary { .. }
        ));
        assert!(whole.reader.ripped_titles().is_empty());
    }

    #[tokio::test]
    async fn steps_can_be_run_separately() {
        let w = world();
        let scan = bridget();
        let reader = FakeReader::new(scan.clone());
        let tray = FakeTray::default();
        let probe = FakeProbe {
            scan,
            short_by_secs: 0,
        };
        let meta = meta();
        let pipeline = Pipeline {
            reader: &reader,
            meta: &meta,
            tray: &tray,
            probe: &probe,
            discdb: &w.discdb,
            settings: &w.settings,
            held: &[],
        };
        let cancel = CancellationToken::new();
        let mut events = Vec::new();
        let mut sink = |e| events.push(e);

        let prepared = pipeline
            .prepare(&w.drive, &cancel, &mut sink)
            .await
            .unwrap();
        assert_eq!(prepared.titles, [0]);
        assert!(matches!(
            &prepared.plan,
            FilingPlan::File {
                library: Library::Movies,
                targets
            } if targets.len() == 1
        ));
        assert!(reader.ripped_titles().is_empty(), "preparing does not rip");

        let job_dir = w.settings.staging_dir.join("job-9");
        let files = pipeline
            .rip(&w.drive, &prepared, &job_dir, &cancel, &mut sink)
            .await
            .unwrap();
        assert!(files.failed.is_empty());
        let files = files.files;
        assert_eq!(files, [Some(job_dir.join("t00/title_t00.mkv"))]);
        assert!(
            tray.ejected.lock().unwrap().is_empty(),
            "ripping does not eject"
        );

        // Filing needs neither the drive nor the tray.
        let outcome = pipeline.file(&prepared, files, &mut sink).await.unwrap();
        assert!(matches!(outcome, Outcome::Filed { .. }));
        assert!(matches!(
            events.first(),
            Some(PipelineEvent::Stage(Stage::Scanning))
        ));
        assert!(
            events
                .iter()
                .any(|e| matches!(e, PipelineEvent::Scanned { .. }))
        );
    }

    #[tokio::test]
    async fn failed_rip_still_opens_the_tray() {
        let w = world();
        let run = run_with(&w, bridget(), &meta(), |reader, _, _| {
            reader.fail_title = Some(0);
        })
        .await;
        assert!(matches!(
            run.result,
            Err(PipelineError::Rip { title: 0, .. })
        ));
        assert_eq!(run.tray.ejected.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_episode_that_cannot_be_read_does_not_cost_the_others() {
        let w = world();
        let scan = disc("FRIENDS_S2_D1", "FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 3.0]);
        let run = run_with(&w, scan, &meta(), |reader, _, _| {
            reader.fail_title = Some(1);
        })
        .await;
        let report = run.result.unwrap();

        // The one run saved the others; the missing one was tried once more.
        assert_eq!(run.reader.one_runs(), 1);
        assert_eq!(run.reader.ripped_titles(), [1]);
        let expected: Vec<PathBuf> = friends_s2(&[1, 3])
            .iter()
            .map(|p| w.settings.shows_dir.join(p))
            .collect();
        assert_eq!(report.outcome, Outcome::Filed { paths: expected });
        assert_eq!(report.failed_titles.len(), 1);
        assert_eq!(report.failed_titles[0].title, 1);
    }

    #[tokio::test]
    async fn a_disc_that_was_hard_to_read_is_filed_and_says_so() {
        let w = world();
        let run = run_with(&w, bridget(), &meta(), |reader, _, _| {
            reader.read_errors = 7;
        })
        .await;
        let report = run.result.unwrap();

        assert!(matches!(report.outcome, Outcome::Filed { .. }));
        assert_eq!(report.read_errors, 7);
    }

    #[tokio::test]
    async fn a_disc_there_is_no_room_for_is_not_started() {
        let w = world();
        let mut scan = bridget();
        for title in &mut scan.titles {
            title.size_bytes = Some(1 << 60);
        }
        let run = run_with(&w, scan, &meta(), |_, _, _| {}).await;

        assert!(matches!(run.result, Err(PipelineError::NoRoom { .. })));
        assert!(run.reader.ripped_titles().is_empty());
        assert_eq!(run.reader.one_runs(), 0);
    }

    #[tokio::test]
    async fn truncated_rip_is_caught_and_not_filed() {
        let w = world();
        let run = run_with(&w, bridget(), &meta(), |_, _, probe| {
            probe.short_by_secs = 600;
        })
        .await;
        assert!(matches!(
            run.result,
            Err(PipelineError::Verify { title: 0, .. })
        ));
        assert_eq!(run.tray.ejected.lock().unwrap().len(), 1);
        assert!(
            w.settings.movies_dir.read_dir().unwrap().count() == 1,
            "only the marker"
        );
    }

    #[tokio::test]
    async fn eject_can_be_turned_off_and_a_stuck_tray_is_reported_not_fatal() {
        let mut w = world();
        w.settings.auto_eject = false;
        let run = run(&w, bridget()).await;
        assert!(run.result.is_ok());
        assert!(run.tray.ejected.lock().unwrap().is_empty());

        let w = world();
        let run = run_with(&w, bridget(), &meta(), |_, tray, _| tray.refuse = true).await;
        let report = run.result.unwrap();
        assert!(matches!(report.outcome, Outcome::Filed { .. }));
        assert!(report.eject_error.unwrap().contains("drive busy"));
    }

    #[tokio::test]
    async fn empty_disc_is_an_error() {
        let w = world();
        let run = run(&w, disc("EMPTY", "EMPTY", &[])).await;
        assert!(matches!(run.result, Err(PipelineError::NothingToRip)));
        assert!(run.reader.ripped_titles().is_empty());
    }

    // ---- TheDiscDB ------------------------------------------------------

    use crate::identify::discdb::{
        DiscRecord, ItemKind, MediaKind, RecordItem, RecordMedia, RecordTitle,
    };
    use crate::jobs::DiscDbSkip;

    /// One described title: the DVD title number, its length in minutes
    /// (as `disc()` makes them), what it is and what it is called.
    struct Described<'a> {
        source: u32,
        minutes: f64,
        kind: ItemKind,
        title: &'a str,
        episodes: Option<(u32, u32)>,
    }

    fn described(source: u32, minutes: f64, kind: ItemKind, title: &str) -> Described<'_> {
        Described {
            source,
            minutes,
            kind,
            title,
            episodes: None,
        }
    }

    fn episode(source: u32, minutes: f64, title: &str, number: u32) -> Described<'_> {
        Described {
            episodes: Some((number, number)),
            ..described(source, minutes, ItemKind::Episode, title)
        }
    }

    fn record(kind: MediaKind, title: &str, tmdb_id: u64, titles: &[Described<'_>]) -> DiscRecord {
        DiscRecord {
            content_hash: HASH.to_owned(),
            media: RecordMedia {
                title: title.to_owned(),
                year: None,
                kind,
                tmdb_id: Some(tmdb_id),
            },
            release: Some("Special Edition".to_owned()),
            disc: Some("Disc 1".to_owned()),
            titles: titles
                .iter()
                .enumerate()
                .map(|(i, d)| RecordTitle {
                    index: i as u32,
                    source_file: Some(format!("{:02}", d.source)),
                    duration_secs: Some((d.minutes * 60.0) as u32),
                    size_bytes: None,
                    item: Some(RecordItem {
                        title: d.title.to_owned(),
                        kind: d.kind,
                        season: d.episodes.map(|_| 2),
                        episodes: d.episodes,
                    }),
                })
                .collect(),
        }
    }

    /// A world with TheDiscDB turned on and holding `record`.
    fn world_with(record: DiscRecord) -> World {
        let mut w = world();
        w.settings.discdb = true;
        w.discdb.record = Some(record);
        w
    }

    async fn run_mounted(world: &World, scan: DiscScan) -> Run {
        run_with(world, scan, &meta(), |reader, _, _| {
            reader.fingerprint = Some(HASH.to_owned());
        })
        .await
    }

    fn bridget_record(titles: &[Described<'_>]) -> DiscRecord {
        record(MediaKind::Movie, "Bridget Jones's Diary", 634, titles)
    }

    fn filed(report: &DiscReport) -> Vec<String> {
        let Outcome::Filed { paths } = &report.outcome else {
            panic!("not filed: {:?}", report.outcome);
        };
        paths
            .iter()
            .map(|p| p.components().rev().take(2).collect::<Vec<_>>())
            .map(|parts| {
                parts
                    .iter()
                    .rev()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .collect()
    }

    #[tokio::test]
    async fn a_disc_named_by_the_disc_db_is_filed_even_with_a_useless_label() {
        let w = world_with(bridget_record(&[described(
            1,
            93.1,
            ItemKind::MainMovie,
            "Bridget Jones's Diary",
        )]));
        let run = run_mounted(&w, disc("DVD_VIDEO", "DVD_VIDEO", &[93.1, 12.0, 4.0])).await;
        let report = run.result.unwrap();
        assert_eq!(
            filed(&report),
            [
                "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv"
            ]
        );
        let finding = report.discdb.unwrap();
        assert!(finding.used);
        assert_eq!(finding.content_hash, HASH);
        assert_eq!(
            finding.record.unwrap().release.as_deref(),
            Some("Special Edition")
        );
        assert_eq!(run.reader.ripped_titles(), [0]);
    }

    #[tokio::test]
    async fn the_record_is_ignored_when_the_setting_is_off() {
        let mut w = world_with(bridget_record(&[described(
            1,
            93.1,
            ItemKind::MainMovie,
            "Bridget Jones's Diary",
        )]));
        w.settings.discdb = false;
        let run = run_mounted(&w, disc("DVD_VIDEO", "DVD_VIDEO", &[93.1])).await;
        let report = run.result.unwrap();
        assert_eq!(report.discdb, None);
        assert!(matches!(report.outcome, Outcome::NeedsReview { .. }));
    }

    #[tokio::test]
    async fn a_record_tmdb_disagrees_with_is_set_aside_for_the_label() {
        // The record points at the sequel, which runs 108 minutes.
        let w = world_with(record(
            MediaKind::Movie,
            "Bridget Jones: The Edge of Reason",
            9001,
            &[described(1, 93.1, ItemKind::MainMovie, "Edge of Reason")],
        ));
        let run = run_mounted(&w, bridget()).await;
        let report = run.result.unwrap();
        let finding = report.discdb.clone().unwrap();
        assert!(!finding.used);
        assert_eq!(finding.skipped, Some(DiscDbSkip::TmdbDisagrees));
        // The label still identifies it.
        assert_eq!(
            filed(&report),
            [
                "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv"
            ]
        );
    }

    #[tokio::test]
    async fn a_record_for_another_pressing_is_set_aside() {
        let w = world_with(bridget_record(&[described(
            1,
            99.0,
            ItemKind::MainMovie,
            "Bridget Jones's Diary",
        )]));
        let report = run_mounted(&w, bridget()).await.result.unwrap();
        assert_eq!(
            report.discdb.unwrap().skipped,
            Some(DiscDbSkip::TitlesDiffer)
        );
    }

    #[tokio::test]
    async fn the_disc_db_being_down_does_not_stop_the_disc() {
        let mut w = world_with(bridget_record(&[]));
        w.discdb.down = true;
        let report = run_mounted(&w, bridget()).await.result.unwrap();
        assert!(matches!(
            report.discdb.unwrap().skipped,
            Some(DiscDbSkip::LookupFailed { .. })
        ));
        assert!(matches!(report.outcome, Outcome::Filed { .. }));
    }

    #[tokio::test]
    async fn cuts_of_a_film_are_filed_as_versions() {
        let w = world_with(bridget_record(&[
            described(
                1,
                110.0,
                ItemKind::MainMovie,
                "Bridget Jones's Diary (Extended Cut)",
            ),
            described(2, 93.1, ItemKind::MainMovie, "Bridget Jones's Diary"),
        ]));
        let run = run_mounted(&w, disc("DVD_VIDEO", "DVD_VIDEO", &[110.0, 93.1])).await;
        let report = run.result.unwrap();
        // The one matching TMDB's running time is the film itself.
        assert_eq!(
            filed(&report),
            [
                "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv",
                "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634] - Extended Cut.mkv",
            ]
        );
    }

    #[tokio::test]
    async fn two_different_films_on_one_disc_go_to_review() {
        let w = world_with(bridget_record(&[
            described(1, 93.1, ItemKind::MainMovie, "Bridget Jones's Diary"),
            described(2, 117.0, ItemKind::MainMovie, "Amélie"),
        ]));
        let report = run_mounted(&w, disc("DVD_VIDEO", "DVD_VIDEO", &[93.1, 117.0]))
            .await
            .result
            .unwrap();
        assert_eq!(
            report.discdb.unwrap().skipped,
            Some(DiscDbSkip::SeveralFilms)
        );
        assert!(matches!(report.outcome, Outcome::NeedsReview { .. }));
    }

    #[tokio::test]
    async fn extras_are_filed_by_kind_when_wanted() {
        let mut w = world_with(bridget_record(&[
            described(1, 93.1, ItemKind::MainMovie, "Bridget Jones's Diary"),
            described(2, 12.0, ItemKind::Featurette, "The Making Of"),
            described(3, 4.0, ItemKind::Trailer, "Theatrical Trailer"),
            described(4, 2.5, ItemKind::Trailer, "Amélie"),
            described(5, 9.0, ItemKind::DeletedScene, "Deleted Scenes - Play All"),
            described(6, 3.0, ItemKind::DeletedScene, "Daniel's Office"),
            described(7, 2.0, ItemKind::Other, "Studio Logo"),
        ]));
        w.settings.extras = true;
        let run = run_mounted(
            &w,
            disc(
                "DVD_VIDEO",
                "DVD_VIDEO",
                &[93.1, 12.0, 4.0, 2.5, 9.0, 3.0, 2.0],
            ),
        )
        .await;
        let report = run.result.unwrap();
        assert_eq!(
            filed(&report),
            [
                "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv",
                "featurettes/The Making Of.mkv",
                "trailers/Theatrical Trailer.mkv",
                "deleted scenes/Daniel's Office.mkv",
            ]
        );
    }

    #[tokio::test]
    async fn without_the_disc_db_extras_are_filed_as_plain_extras() {
        let mut w = world();
        w.settings.extras = true;
        let run = run(&w, bridget()).await;
        assert_eq!(
            filed(&run.result.unwrap()),
            [
                "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv",
                "extras/Extra 1.mkv",
                "extras/Extra 2.mkv",
            ]
        );
    }

    #[tokio::test]
    async fn an_extra_already_filed_is_not_ripped_again() {
        let mut w = world();
        w.settings.extras = true;
        let folder = w
            .settings
            .movies_dir
            .join("Bridget Jones's Diary (2001) [tmdbid-634]/extras");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Extra 1.mkv"), "old").unwrap();
        let report = run(&w, bridget()).await.result.unwrap();
        assert_eq!(
            filed(&report),
            [
                "Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv",
                "extras/Extra 2.mkv",
            ]
        );
    }

    fn friends_record(names: &[&str]) -> DiscRecord {
        let titles: Vec<Described> = names
            .iter()
            .enumerate()
            .map(|(i, name)| episode(i as u32 + 1, 22.0, name, i as u32 + 1))
            .collect();
        record(MediaKind::Series, "Friends", 100, &titles)
    }

    #[tokio::test]
    async fn episodes_named_by_the_disc_db_are_filed() {
        let w = world_with(friends_record(&["Episode 1", "Episode 2", "Episode 3"]));
        let report = run_mounted(&w, disc("DVD_VIDEO", "DVD_VIDEO", &[22.0, 22.0, 22.0]))
            .await
            .result
            .unwrap();
        assert_eq!(
            filed(&report),
            [
                "Season 02/Friends (1994) S02E01.mkv",
                "Season 02/Friends (1994) S02E02.mkv",
                "Season 02/Friends (1994) S02E03.mkv",
            ]
        );
        assert!(report.discdb.unwrap().used);
    }

    #[tokio::test]
    async fn a_compilation_filed_under_the_wrong_series_is_caught_by_episode_names() {
        // Episodes of another show, recorded under Friends' TMDB id.
        let w = world_with(friends_record(&[
            "Puppy Ciao",
            "Cruisin'",
            "Day of the Flecko",
        ]));
        let report = run_mounted(&w, disc("DVD_VIDEO", "DVD_VIDEO", &[22.0, 22.0, 22.0]))
            .await
            .result
            .unwrap();
        assert_eq!(
            report.discdb.unwrap().skipped,
            Some(DiscDbSkip::TmdbDisagrees)
        );
        assert!(matches!(report.outcome, Outcome::NeedsReview { .. }));
    }

    #[tokio::test]
    async fn a_disc_for_review_keeps_makemkvs_description_for_the_disc_db() {
        let w = world();
        let mut scan = disc("DVD_VIDEO", "DVD_VIDEO", &[93.1]);
        scan.log = vec!["CINFO:2,0,\"DVD_VIDEO\"".to_owned(), "TCOUNT:1".to_owned()];
        let report = run(&w, scan).await.result.unwrap();
        assert!(matches!(report.outcome, Outcome::NeedsReview { .. }));
        assert_eq!(
            std::fs::read_to_string(report.job_dir.join(SCAN_LOG_FILE)).unwrap(),
            "CINFO:2,0,\"DVD_VIDEO\"\nTCOUNT:1\n"
        );
    }
}
