//! The drive loop, the per-disc pipeline and the filing queue.
//!
//! Two things run side by side. The drive loop is the only code that starts
//! `makemkvcon`, so two copies never touch the drive at once. The filing queue
//! moves finished rips into the library, so a slow copy to a network share
//! never holds up the next disc.

use std::collections::HashSet;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;

use super::model::{
    Activity, Blocker, DriveInfo, Event, Job, JobKind, JobState, MovieChoice, Notice, NoticeKind,
    Progress, ReviewReason, RippedTitle, Snapshot, Stage, Status,
};
use super::store;
use crate::classify::{Classification, DiscKind, classify};
use crate::identify::{
    LabelInfo, Metadata, MetadataError, MovieEvidence, MovieIdentification, Tmdb, best_label,
    identify_movie,
};
use crate::library::{
    MoveError, MoveOutcome, MovieName, check_library_root, mark_library_root, move_into_library,
};
use crate::makemkv::{
    self, DiscScan, Drive, DriveState, MakeMkv, ProgressEvent, SelectionContext, Source, Title,
    TitleSelection, codes, config_file, selection_rule,
};
use crate::media::probe;
use crate::platform::{self, EjectError};
use crate::settings::{Settings, SettingsError};
use crate::source::title_facts;

/// A disc that cannot be classified is ripped whole so review can sort it out,
/// but only up to this many titles: copy-protected discs can list dozens of
/// feature-length decoys, and ripping them all would fill the disk.
const MAX_UNSORTED_TITLES: usize = 6;
/// With several feature-length titles, rip at most this many candidates.
const MAX_FEATURE_CANDIDATES: usize = 3;
/// At most this many progress updates a second reach the user interface.
const PROGRESS_GAP: Duration = Duration::from_millis(200);
/// A ripped file must run within this fraction of the length the disc reported.
const DURATION_TOLERANCE: f64 = 0.02;
const EJECT_ATTEMPTS: u32 = 3;

/// The parts of the outside world the engine needs, so tests can stand in for
/// TMDB and the drive tray.
pub trait Host: Send + Sync + 'static {
    type Meta: Metadata;

    fn metadata(&self, settings: &Settings) -> Result<Self::Meta, MetadataError>;

    /// Open the drive tray.
    fn eject(&self, device: Option<&str>) -> impl Future<Output = Result<(), EjectError>> + Send;
}

/// The real thing: TMDB over the network and this computer's drive.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemHost;

impl Host for SystemHost {
    type Meta = Tmdb;

    fn metadata(&self, settings: &Settings) -> Result<Tmdb, MetadataError> {
        Tmdb::new(
            settings.tmdb_credential.as_deref().unwrap_or_default(),
            &settings.language,
        )
    }

    async fn eject(&self, device: Option<&str>) -> Result<(), EjectError> {
        platform::eject(device).await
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
}

impl Default for Options {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(3),
            blocked_interval: Duration::from_secs(30),
            library_retry: Duration::from_secs(15),
            eject_retry: Duration::from_secs(2),
            makemkv_settings_file: config_file::default_path(),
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
    #[error("a disc is being read; stop it first")]
    Busy,
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    Eject(#[from] EjectError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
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
    events: broadcast::Sender<Event>,
    /// Wakes the drive loop before its pause is over.
    wake: Notify,
    /// Wakes the filing queue.
    filing: Notify,
    shutdown: CancellationToken,
    warnings: Vec<String>,
}

struct Shared {
    settings: Settings,
    /// Newest first.
    jobs: Vec<Job>,
    status: Status,
    /// Cancels the scan or rip in progress.
    rip_cancel: Option<CancellationToken>,
    /// Label of a disc that is still in the drive after being dealt with, so
    /// it is not ripped again.
    handled: Option<String>,
    /// Operating-system device of the drive last seen.
    device: Option<String>,
    /// False until the drive has been listed once this session.
    seen_drive: bool,
}

/// Why a disc's trip through the pipeline ended early.
enum Stop {
    Cancelled,
    Failed(String),
}

impl From<makemkv::Error> for Stop {
    fn from(error: makemkv::Error) -> Self {
        match error {
            makemkv::Error::Cancelled => Self::Cancelled,
            other => Self::Failed(other.to_string()),
        }
    }
}

/// What to do with a disc once it is ripped.
#[derive(Debug, PartialEq, Eq)]
enum Decision {
    File,
    Review(ReviewReason),
}

/// Which titles to rip, decided from the scan alone.
#[derive(Debug, PartialEq, Eq)]
struct RipPlan {
    kind: JobKind,
    title_ids: Vec<u32>,
    /// The title to identify as a film.
    main: Option<u32>,
    /// Set when the disc needs review whatever the lookup says.
    review: Option<ReviewReason>,
}

fn plan_rip(scan: &DiscScan, classification: &Classification) -> Result<RipPlan, String> {
    Ok(match &classification.kind {
        DiscKind::Movie { main, alternates } => {
            let mut title_ids = vec![*main];
            title_ids.extend(alternates.iter().take(MAX_FEATURE_CANDIDATES - 1));
            RipPlan {
                kind: JobKind::Movie,
                title_ids,
                main: Some(*main),
                review: (!alternates.is_empty()).then_some(ReviewReason::SeveralFeatures),
            }
        }
        DiscKind::Tv { episodes, .. } => RipPlan {
            kind: JobKind::Tv,
            title_ids: episodes.clone(),
            main: None,
            review: Some(ReviewReason::Tv),
        },
        DiscKind::Unknown => {
            if scan.titles.len() > MAX_UNSORTED_TITLES {
                return Err(format!(
                    "This disc lists {} titles with no clear main feature, which usually \
                     means copy protection that hides the real one. Nothing was ripped.",
                    scan.titles.len()
                ));
            }
            RipPlan {
                kind: JobKind::Unknown,
                title_ids: scan.titles.iter().map(|t| t.id).collect(),
                main: None,
                review: Some(ReviewReason::UnknownKind),
            }
        }
    })
}

/// Why a film lookup is not good enough to file unseen, if it is not.
fn lookup_verdict(found: &MovieIdentification, label: &LabelInfo) -> Option<ReviewReason> {
    if found.confident {
        None
    } else if !found.candidates.is_empty() {
        Some(ReviewReason::NotConfident)
    } else if label.generic {
        Some(ReviewReason::GenericLabel)
    } else {
        Some(ReviewReason::NoMatch)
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
        let mut jobs = store::load(&paths.jobs).unwrap_or_else(|error| {
            warnings.push(set_aside_note(&paths.jobs, &error.to_string()));
            Vec::new()
        });
        let recovered = recover(&mut jobs, unix_now());

        let (events, _) = broadcast::channel(256);
        let engine = Self {
            inner: Arc::new(Inner {
                paths,
                options,
                shared: Mutex::new(Shared {
                    settings,
                    jobs,
                    status: Status::default(),
                    rip_cancel: None,
                    handled: None,
                    device: None,
                    seen_drive: false,
                }),
                save_lock: Mutex::new(()),
                events,
                wake: Notify::new(),
                filing: Notify::new(),
                shutdown: CancellationToken::new(),
                warnings,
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
        tokio::join!(self.drive_loop(&host), self.filing_loop());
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
    pub fn save_settings(&self, mut settings: Settings) -> Result<Settings, CommandError> {
        settings.tmdb_credential = settings
            .tmdb_credential
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty());
        settings.language = settings.language.trim().to_owned();
        settings.save(&self.inner.paths.settings)?;
        self.lock().settings = settings.clone();
        self.check_again();
        Ok(settings)
    }

    /// Use `path` as the films library: mark it and remember it. With `create`
    /// the folder is made first; otherwise it must already exist.
    pub fn use_movies_folder(&self, path: &Path, create: bool) -> Result<Settings, CommandError> {
        if create {
            fs::create_dir_all(path)?;
        }
        mark_library_root(path)?;
        let mut settings = self.settings();
        settings.movies_dir = path.to_owned();
        self.save_settings(settings)
    }

    /// Stop looking at the drive (after the disc in progress, if any), or start again.
    pub fn set_paused(&self, paused: bool) {
        self.set_status(|status| status.paused = paused);
        self.inner.wake.notify_one();
    }

    /// Look at the drive and the library now instead of at the next poll.
    pub fn check_again(&self) {
        self.inner.wake.notify_one();
        self.inner.filing.notify_one();
    }

    /// Stop the scan or rip in progress.
    pub fn cancel_rip(&self) {
        if let Some(cancel) = &self.lock().rip_cancel {
            cancel.cancel();
        }
    }

    /// Rip the disc in the drive even though it has been dealt with already.
    pub fn rip_again(&self) {
        self.lock().handled = None;
        self.inner.wake.notify_one();
    }

    /// Open the tray on request. Refused while a disc is being read.
    pub async fn open_tray<H: Host>(&self, host: &H) -> Result<(), CommandError> {
        let device = {
            let shared = self.lock();
            if shared.rip_cancel.is_some() {
                return Err(CommandError::Busy);
            }
            shared.device.clone()
        };
        host.eject(device.as_deref()).await?;
        self.lock().handled = None;
        self.inner.wake.notify_one();
        Ok(())
    }

    /// Settle a job in review: `title_id` is the film and `choice` says which
    /// film. The job's other ripped titles are deleted.
    pub fn resolve_review(
        &self,
        job_id: &str,
        title_id: u32,
        choice: MovieChoice,
    ) -> Result<(), CommandError> {
        let (job, leftovers) = {
            let mut shared = self.lock();
            let job = find_job(&mut shared.jobs, job_id)?;
            if job.state != JobState::NeedsReview {
                return Err(CommandError::WrongState);
            }
            if !job
                .titles
                .iter()
                .any(|t| t.title_id == title_id && t.file.is_some())
            {
                return Err(CommandError::UnknownTitle);
            }
            let leftovers: Vec<PathBuf> = job
                .titles
                .iter()
                .filter(|t| t.title_id != title_id)
                .filter_map(|t| t.file.clone())
                .collect();
            job.titles.retain(|t| t.title_id == title_id);
            job.main_title = Some(title_id);
            job.kind = Some(JobKind::Movie);
            job.choice = Some(choice);
            job.review = None;
            job.target = None;
            job.error = None;
            job.state = JobState::Moving;
            (job.clone(), leftovers)
        };
        for file in leftovers {
            let _ = fs::remove_file(file);
        }
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        self.inner.filing.notify_one();
        Ok(())
    }

    /// Throw away a rip that is waiting in staging.
    pub fn discard_job(&self, job_id: &str) -> Result<(), CommandError> {
        let job = {
            let mut shared = self.lock();
            let job = find_job(&mut shared.jobs, job_id)?;
            if !matches!(
                job.state,
                JobState::NeedsReview | JobState::WaitingForLibrary | JobState::Failed
            ) {
                return Err(CommandError::WrongState);
            }
            remove_job_files(job);
            for title in &mut job.titles {
                title.file = None;
            }
            job.state = JobState::Discarded;
            job.review = None;
            job.finished_at = Some(unix_now());
            job.clone()
        };
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        Ok(())
    }

    /// Try again to file a job whose move failed or is waiting for the library.
    pub fn retry_job(&self, job_id: &str) -> Result<(), CommandError> {
        let job = {
            let mut shared = self.lock();
            let job = find_job(&mut shared.jobs, job_id)?;
            let can_file = job.choice.is_some() && job.main_file().is_some_and(|f| f.is_file());
            let retryable = matches!(job.state, JobState::WaitingForLibrary | JobState::Failed);
            if !(retryable && can_file) {
                return Err(CommandError::WrongState);
            }
            job.state = JobState::Moving;
            job.error = None;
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

    fn emit(&self, event: Event) {
        // No receivers is normal: the window may not have connected yet.
        let _ = self.inner.events.send(event);
    }

    fn set_status(&self, change: impl FnOnce(&mut Status)) {
        let status = {
            let mut shared = self.lock();
            let before = shared.status.clone();
            change(&mut shared.status);
            if shared.status == before {
                return;
            }
            shared.status.clone()
        };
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
        let jobs = self.lock().jobs.clone();
        if let Err(error) = store::save(&self.inner.paths.jobs, &jobs) {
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
            return Err(blocked(Blocker::MakemkvMissing));
        };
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
            .with_settings_file(self.inner.options.makemkv_settings_file.clone()))
    }

    async fn drive_loop<H: Host>(&self, host: &H) {
        let shutdown = &self.inner.shutdown;
        let options = &self.inner.options;
        loop {
            if shutdown.is_cancelled() {
                return;
            }
            let settings = self.settings();
            let makemkv = match self.gate(&settings) {
                Ok(makemkv) => makemkv,
                Err(activity) => {
                    self.set_status(|status| {
                        status.activity = activity;
                        status.drive = None;
                    });
                    self.idle(options.blocked_interval).await;
                    continue;
                }
            };

            let drives = tokio::select! {
                () = shutdown.cancelled() => return,
                drives = makemkv.list_drives() => drives,
            };
            if self.lock().status.paused {
                // Paused while MakeMKV was listing drives.
                continue;
            }
            match drives {
                Ok(drives) => {
                    self.on_drives(host, &makemkv, &settings, &drives).await;
                    self.idle(options.poll_interval).await;
                }
                Err(error) => {
                    let activity = match error {
                        makemkv::Error::EvaluationExpired => Activity::Blocked {
                            blocker: Blocker::MakemkvExpired,
                        },
                        makemkv::Error::VersionTooOld => Activity::Blocked {
                            blocker: Blocker::MakemkvTooOld,
                        },
                        makemkv::Error::NotFound(_) => Activity::Blocked {
                            blocker: Blocker::MakemkvMissing,
                        },
                        other => Activity::Trouble {
                            message: other.to_string(),
                        },
                    };
                    self.set_status(|status| {
                        status.activity = activity;
                        status.drive = None;
                    });
                    self.idle(options.blocked_interval).await;
                }
            }
        }
    }

    async fn on_drives<H: Host>(
        &self,
        host: &H,
        makemkv: &MakeMkv,
        settings: &Settings,
        drives: &[Drive],
    ) {
        let first_look = {
            let mut shared = self.lock();
            !std::mem::replace(&mut shared.seen_drive, true)
        };
        let Some(drive) = pick_drive(drives) else {
            {
                let mut shared = self.lock();
                shared.handled = None;
                shared.device = None;
            }
            self.set_status(|status| {
                status.activity = Activity::NoDrive;
                status.drive = None;
            });
            return;
        };
        let info = DriveInfo {
            name: drive.drive_name.clone(),
            state: drive.state,
            disc_label: drive.disc_name.clone(),
        };
        if drive.device.is_some() {
            self.lock().device.clone_from(&drive.device);
        }

        let activity = match drive.state {
            DriveState::Inserted => {
                let handled = self.lock().handled.clone();
                if handled.as_deref() != Some(drive.disc_name.as_str()) {
                    self.process_disc(host, makemkv, settings, drive, info)
                        .await;
                    return;
                }
                // Keep pointing at the job that was just finished, if any.
                match self.lock().status.activity.clone() {
                    current @ Activity::DiscFinished { .. } => current,
                    _ => Activity::DiscFinished { job_id: None },
                }
            }
            DriveState::Loading => Activity::DiscLoading,
            DriveState::EmptyOpen => Activity::WaitingForDisc { tray_open: true },
            DriveState::EmptyClosed => {
                // On launch with an empty drive, open the tray as an invitation.
                // Only then: a tray shut empty later was shut on purpose.
                let invite = first_look && settings.open_tray_when_idle;
                let tray_open = invite && host.eject(drive.device.as_deref()).await.is_ok();
                Activity::WaitingForDisc { tray_open }
            }
            DriveState::NoDrive | DriveState::Unknown => Activity::Trouble {
                message: "The drive reported a state that is not understood.".to_owned(),
            },
        };
        if drive.state != DriveState::Inserted {
            self.lock().handled = None;
        }
        self.set_status(|status| {
            status.activity = activity;
            status.drive = Some(info);
        });
    }

    /// Take one disc through the whole pipeline. Returns once the disc has
    /// been ripped (or not) and, when wanted, ejected.
    async fn process_disc<H: Host>(
        &self,
        host: &H,
        makemkv: &MakeMkv,
        settings: &Settings,
        drive: &Drive,
        info: DriveInfo,
    ) {
        let now = unix_now();
        let cancel = self.inner.shutdown.child_token();
        let job = {
            let mut shared = self.lock();
            let id = new_job_id(&shared.jobs, &drive.disc_name, now);
            let staging = settings.staging_dir.join(&id);
            let job = Job::new(id, drive.disc_name.clone(), staging, now);
            shared.jobs.insert(0, job.clone());
            shared.rip_cancel = Some(cancel.clone());
            job
        };
        let id = job.id.clone();
        self.persist();
        self.emit(Event::Job(Box::new(job)));
        self.set_status(|status| {
            status.activity = Activity::Working { job_id: id.clone() };
            status.drive = Some(info.clone());
        });

        let result = self
            .rip_disc(host, makemkv, settings, drive, &id, &cancel)
            .await;
        self.lock().rip_cancel = None;

        if self.inner.shutdown.is_cancelled() {
            // The app is closing. Leave the tray alone; the disc is ripped
            // afresh next time.
            self.end_without_files(&id, JobState::Interrupted, None);
            return;
        }

        let mut notice = None;
        match result {
            Ok(Decision::File) => {
                self.update_job(&id, |job| job.state = JobState::Moving);
                self.inner.filing.notify_one();
            }
            Ok(Decision::Review(reason)) => {
                self.update_job(&id, |job| {
                    job.state = JobState::NeedsReview;
                    job.review = Some(reason);
                });
                notice = self.job(&id).map(|job| Notice {
                    kind: NoticeKind::NeedsReview,
                    title: format!("Needs review: {}", job.display_name()),
                    body: "It is ripped and waiting for you to say what it is.".to_owned(),
                    job_id: Some(id.clone()),
                });
            }
            Err(Stop::Cancelled) => self.end_without_files(&id, JobState::Cancelled, None),
            Err(Stop::Failed(message)) => {
                self.end_without_files(&id, JobState::Failed, Some(message.clone()));
                notice = self.job(&id).map(|job| Notice {
                    kind: NoticeKind::Failed,
                    title: format!("Could not rip {}", job.display_name()),
                    body: message,
                    job_id: Some(id.clone()),
                });
            }
        }

        let ejected = settings.auto_eject && self.eject(host, drive.device.as_deref()).await;
        self.lock().handled = (!ejected).then(|| drive.disc_name.clone());
        self.set_status(|status| {
            if ejected {
                status.activity = Activity::WaitingForDisc { tray_open: true };
                status.drive = Some(DriveInfo {
                    state: DriveState::EmptyOpen,
                    disc_label: String::new(),
                    ..info
                });
            } else {
                status.activity = Activity::DiscFinished {
                    job_id: Some(id.clone()),
                };
            }
        });
        if let Some(notice) = notice {
            self.emit(Event::Notice(notice));
        }
    }

    /// Scan, identify, rip and verify. Leaves the job in `Ripping` with its
    /// files recorded; the caller sets the final state.
    async fn rip_disc<H: Host>(
        &self,
        host: &H,
        makemkv: &MakeMkv,
        settings: &Settings,
        drive: &Drive,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<Decision, Stop> {
        let source = Source::Disc(drive.index);

        // Scan.
        let mut meter = Meter::new(self, id, Stage::Scan, 1);
        let scan = makemkv
            .scan(&source, cancel, |event| meter.event(event))
            .await?;
        if scan.titles.is_empty() {
            return Err(Stop::Failed(format!(
                "MakeMKV found nothing on this disc that runs for at least {} seconds.",
                scan.min_length_secs
            )));
        }

        // Decide what to rip, and look the film up while the disc is still spinning up.
        let classification = classify(&title_facts(&scan));
        let plan = plan_rip(&scan, &classification).map_err(Stop::Failed)?;
        let label = best_label(scan.labels());
        let titles: Vec<&Title> = plan
            .title_ids
            .iter()
            .filter_map(|id| scan.titles.iter().find(|t| t.id == *id))
            .collect();
        self.update_job(id, |job| {
            job.state = JobState::Identifying;
            job.disc_name.clone_from(&scan.name);
            job.kind = Some(plan.kind);
            job.main_title = plan.main;
            job.titles = titles
                .iter()
                .map(|t| RippedTitle {
                    title_id: t.id,
                    duration_secs: t.duration_secs,
                    size_bytes: t.size_bytes,
                    file: None,
                })
                .collect();
        });

        let mut review = plan.review;
        // Only a confident match is trusted to say what the original language is.
        let mut original_language: Option<String> = None;
        if let Some(main) = titles.iter().find(|t| Some(t.id) == plan.main) {
            let evidence = MovieEvidence {
                label: &label,
                duration_secs: main.duration_secs,
                frame_rate: main.frame_rate(),
            };
            let found = match host.metadata(settings) {
                Ok(meta) => tokio::select! {
                    () = cancel.cancelled() => return Err(Stop::Cancelled),
                    found = identify_movie(&meta, &evidence) => found,
                },
                Err(error) => Err(error),
            };
            match found {
                Ok(found) => {
                    let verdict = review.or_else(|| lookup_verdict(&found, &label));
                    if verdict.is_none() {
                        original_language = found
                            .best()
                            .and_then(|best| best.movie.original_language.clone());
                    }
                    self.update_job(id, |job| {
                        if verdict.is_none() {
                            job.choice = found.best().map(|best| MovieChoice {
                                tmdb_id: best.movie.id,
                                title: best.movie.title.clone(),
                                year: best.movie.year,
                                poster_path: best.movie.poster_path.clone(),
                            });
                        }
                        job.candidates = found.candidates;
                    });
                    review = verdict;
                }
                // Ripping never waits on the network: rip now, ask later.
                Err(_) => review = review.or(Some(ReviewReason::LookupFailed)),
            }
        }

        // Rip. One `makemkvcon` run per title, or a single run when every
        // title on the disc is wanted (each run spends a minute reopening it).
        self.update_job(id, |job| job.state = JobState::Ripping);
        let staging = settings.staging_dir.join(id);
        let preferred = [settings.language.clone()];
        let rule = selection_rule(
            settings.tracks,
            SelectionContext {
                preferred: &preferred,
                original: original_language.as_deref(),
            },
            titles.iter().flat_map(|t| t.streams.iter()),
        );
        let whole_disc = titles.len() > 1 && titles.len() == scan.titles.len();
        let runs: Vec<TitleSelection> = if whole_disc {
            vec![TitleSelection::All]
        } else {
            titles.iter().map(|t| TitleSelection::One(t.id)).collect()
        };
        let mut meter = Meter::new(self, id, Stage::Rip, runs.len() as u32);
        let mut known: HashSet<PathBuf> = HashSet::new();
        for (run, selection) in runs.iter().enumerate() {
            meter.start_run(run as u32);
            let summary = makemkv
                .rip(
                    &source,
                    *selection,
                    &staging,
                    Some(&rule),
                    cancel,
                    |event| {
                        meter.event(event);
                    },
                )
                .await?;
            let fresh: Vec<PathBuf> = summary
                .files
                .iter()
                .filter(|f| !known.contains(*f))
                .cloned()
                .collect();
            known.extend(summary.files);

            let wanted: Vec<&Title> = match selection {
                TitleSelection::All => titles.clone(),
                TitleSelection::One(title_id) => titles
                    .iter()
                    .filter(|t| t.id == *title_id)
                    .copied()
                    .collect(),
            };
            for (position, title) in wanted.iter().enumerate() {
                let file = locate_output(&staging, title, &fresh, position, wanted.len())
                    .ok_or_else(|| {
                        Stop::Failed(format!(
                            "MakeMKV reported success but title {} was not written.",
                            title.id
                        ))
                    })?;
                let size = verify_rip(title, &file).await?;
                self.update_job(id, |job| {
                    if let Some(ripped) = job.titles.iter_mut().find(|t| t.title_id == title.id) {
                        ripped.file = Some(file);
                        ripped.size_bytes = Some(size);
                    }
                });
            }
        }

        Ok(review.map_or(Decision::File, Decision::Review))
    }

    /// Mark a job as over with nothing to show for it, removing partial files.
    fn end_without_files(&self, id: &str, state: JobState, error: Option<String>) {
        self.update_job(id, |job| {
            remove_job_files(job);
            for title in &mut job.titles {
                title.file = None;
            }
            job.state = state;
            job.error = error;
            job.finished_at = Some(unix_now());
        });
    }

    /// Open the tray, asking again if the drive is still busy. True on success.
    async fn eject<H: Host>(&self, host: &H, device: Option<&str>) -> bool {
        for attempt in 1..=EJECT_ATTEMPTS {
            if host.eject(device).await.is_ok() {
                return true;
            }
            if attempt < EJECT_ATTEMPTS {
                tokio::time::sleep(self.inner.options.eject_retry).await;
            }
        }
        false
    }

    // ---- filing queue ----------------------------------------------------

    async fn filing_loop(&self) {
        let shutdown = &self.inner.shutdown;
        loop {
            self.promote_waiting().await;
            while let Some(id) = self.next_to_file() {
                if shutdown.is_cancelled() {
                    return;
                }
                self.file_job(&id).await;
            }
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = self.inner.filing.notified() => {}
                () = tokio::time::sleep(self.inner.options.library_retry) => {}
            }
        }
    }

    /// Oldest job that is queued for the move.
    fn next_to_file(&self) -> Option<String> {
        self.lock()
            .jobs
            .iter()
            .rev()
            .find(|job| job.state == JobState::Moving)
            .map(|job| job.id.clone())
    }

    /// Queue jobs that were waiting for the library, if it is back.
    async fn promote_waiting(&self) {
        let waiting: Vec<String> = self
            .lock()
            .jobs
            .iter()
            .filter(|job| job.state == JobState::WaitingForLibrary)
            .map(|job| job.id.clone())
            .collect();
        if waiting.is_empty() {
            return;
        }
        // A dead network share can take a long time to answer.
        let root = self.settings().movies_dir;
        let available = tokio::task::spawn_blocking(move || check_library_root(&root).is_ok())
            .await
            .unwrap_or(false);
        if available {
            for id in waiting {
                self.update_job(&id, |job| {
                    if job.state == JobState::WaitingForLibrary {
                        job.state = JobState::Moving;
                    }
                });
            }
        }
    }

    /// Move one job's film into the library. Always leaves the job in a state
    /// other than `Moving`.
    async fn file_job(&self, id: &str) {
        let Some(job) = self.job(id) else {
            return;
        };
        let (Some(choice), Some(source)) = (job.choice.clone(), job.main_file().cloned()) else {
            self.update_job(id, |job| {
                job.state = JobState::Failed;
                job.error = Some("There is no ripped file or no chosen film to file.".to_owned());
                job.finished_at = Some(unix_now());
            });
            return;
        };
        let root = self.settings().movies_dir;
        let extension = source
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mkv")
            .to_owned();
        let target = MovieName {
            title: &choice.title,
            year: choice.year,
            tmdb_id: choice.tmdb_id,
        }
        .file_path(&root, None, &extension);

        let moved = tokio::task::spawn_blocking({
            let engine = self.clone();
            let id = id.to_owned();
            let (source, root, target) = (source.clone(), root.clone(), target.clone());
            move || {
                let mut meter = Meter::new(&engine, &id, Stage::Move, 1);
                move_into_library(&source, &root, &target, &mut |done, total| {
                    meter.copied(done, total);
                })
            }
        })
        .await
        .unwrap_or_else(|panic| Err(MoveError::Io(std::io::Error::other(panic))));

        let name = job.display_name();
        let folder = root.file_name().map_or_else(
            || root.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        let mut notice = None;
        match moved {
            Ok(outcome) => {
                let duplicate = outcome == MoveOutcome::AlreadyThere;
                if duplicate {
                    // The library already holds this exact file; the copy in
                    // staging is spare.
                    let _ = fs::remove_file(&source);
                }
                let _ = fs::remove_dir(&job.staging_dir);
                self.update_job(id, |job| {
                    job.state = JobState::Done;
                    job.target = Some(target);
                    job.finished_at = Some(unix_now());
                    job.note = duplicate
                        .then(|| "An identical file was already in the library.".to_owned());
                    for title in &mut job.titles {
                        title.file = None;
                    }
                });
                notice = Some(Notice {
                    kind: NoticeKind::Done,
                    title: format!("Filed: {name}"),
                    body: format!("Saved in {folder}."),
                    job_id: Some(id.to_owned()),
                });
            }
            Err(MoveError::LibraryUnavailable(_)) => {
                let first_time = job.state != JobState::WaitingForLibrary && job.note.is_none();
                self.update_job(id, |job| {
                    job.state = JobState::WaitingForLibrary;
                    job.note = Some(format!("Waiting for {}", root.display()));
                });
                if first_time {
                    notice = Some(Notice {
                        kind: NoticeKind::WaitingForLibrary,
                        title: format!("{folder} is not available"),
                        body: format!(
                            "{name} is ripped and will be filed when the folder is back."
                        ),
                        job_id: Some(id.to_owned()),
                    });
                }
            }
            Err(MoveError::Conflict(existing)) => {
                self.update_job(id, |job| {
                    job.state = JobState::NeedsReview;
                    job.review = Some(ReviewReason::Conflict);
                    job.target = Some(existing);
                });
                notice = Some(Notice {
                    kind: NoticeKind::NeedsReview,
                    title: format!("Needs review: {name}"),
                    body: "A different file is already in the library under that name.".to_owned(),
                    job_id: Some(id.to_owned()),
                });
            }
            Err(error) => {
                let message = error.to_string();
                self.update_job(id, |job| {
                    job.state = JobState::Failed;
                    job.error = Some(message.clone());
                    job.finished_at = Some(unix_now());
                });
                notice = Some(Notice {
                    kind: NoticeKind::Failed,
                    title: format!("Could not file {name}"),
                    body: message,
                    job_id: Some(id.to_owned()),
                });
            }
        }
        if let Some(notice) = notice {
            self.emit(Event::Notice(notice));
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
    /// Overall phases seen in this run; a rip's last one writes the files.
    phases: u32,
    saving: bool,
    saving_since: Option<Instant>,
    task: String,
    last_sent: Option<Instant>,
}

impl<'a> Meter<'a> {
    fn new(engine: &'a Engine, job_id: &'a str, stage: Stage, runs: u32) -> Self {
        Self {
            engine,
            job_id,
            stage,
            runs: runs.max(1),
            run: 0,
            phases: 0,
            saving: false,
            saving_since: None,
            task: String::new(),
            last_sent: None,
        }
    }

    fn start_run(&mut self, run: u32) {
        self.run = run;
        self.phases = 0;
        self.saving = false;
    }

    fn event(&mut self, event: ProgressEvent) {
        match event {
            ProgressEvent::TotalTask { code, name } => {
                self.phases += 1;
                // The code is the reliable sign. Should MakeMKV ever change
                // it, fall back on position: find drives, open disc, save.
                self.saving =
                    self.stage == Stage::Rip && (code == codes::SAVING_TO_MKV || self.phases >= 3);
                if self.saving {
                    self.saving_since.get_or_insert_with(Instant::now);
                }
                self.task = name;
                self.send(None);
            }
            ProgressEvent::CurrentTask(name) => {
                if !self.saving {
                    self.task = name;
                }
            }
            ProgressEvent::Progress { total, .. } => {
                if self.last_sent.is_some_and(|t| t.elapsed() < PROGRESS_GAP) {
                    return;
                }
                // Only the saving phase measures the rip itself; the phases
                // before it each run 0 to 100% in a few seconds.
                let fraction = self
                    .saving
                    .then(|| (self.run as f32 + total) / self.runs as f32);
                self.send(fraction);
            }
            ProgressEvent::Message(_) => {}
        }
    }

    /// Progress of a copy into the library.
    fn copied(&mut self, done: u64, total: u64) {
        if total == 0 || self.last_sent.is_some_and(|t| t.elapsed() < PROGRESS_GAP) {
            return;
        }
        self.saving_since.get_or_insert_with(Instant::now);
        self.send(Some(done as f32 / total as f32));
    }

    fn send(&mut self, fraction: Option<f32>) {
        self.last_sent = Some(Instant::now());
        let eta_secs = match (fraction, self.saving_since) {
            (Some(fraction), Some(since)) => eta(since.elapsed(), fraction),
            _ => None,
        };
        self.engine.emit(Event::Progress(Progress {
            job_id: self.job_id.to_owned(),
            stage: self.stage,
            task: self.task.clone(),
            fraction,
            title_index: self.run + 1,
            title_count: self.runs,
            eta_secs,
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

/// The file MakeMKV wrote for `title`: the name the scan promised if it is
/// there, otherwise matched by position among the files this run produced.
fn locate_output(
    staging: &Path,
    title: &Title,
    fresh: &[PathBuf],
    position: usize,
    wanted: usize,
) -> Option<PathBuf> {
    if let Some(name) = &title.output_file {
        let expected = staging.join(name);
        if fresh.contains(&expected) {
            return Some(expected);
        }
    }
    (fresh.len() == wanted)
        .then(|| fresh.get(position).cloned())
        .flatten()
}

/// Check a ripped file is whole: readable, and as long as the disc said.
/// Returns its size.
async fn verify_rip(title: &Title, file: &Path) -> Result<u64, Stop> {
    let path = file.to_owned();
    let (size, info) =
        tokio::task::spawn_blocking(move || (fs::metadata(&path).map(|m| m.len()), probe(&path)))
            .await
            .map_err(|e| Stop::Failed(e.to_string()))?;
    let size = size.map_err(|e| Stop::Failed(format!("The ripped file cannot be read: {e}")))?;
    let info = info.map_err(|e| Stop::Failed(format!("The ripped file is damaged: {e}")))?;
    let Some(actual) = info.duration_secs else {
        return Err(Stop::Failed(
            "The ripped file is incomplete: it has no running time.".to_owned(),
        ));
    };
    if let Some(expected) = title.duration_secs {
        let tolerance = (f64::from(expected) * DURATION_TOLERANCE).max(2.0);
        if (f64::from(actual) - f64::from(expected)).abs() > tolerance {
            return Err(Stop::Failed(format!(
                "The ripped file runs for {} but the disc said {}, so the rip is incomplete.",
                clock(actual),
                clock(expected)
            )));
        }
    }
    Ok(size)
}

fn clock(secs: u32) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// The drive to watch: one with a disc if there is one, else the first.
fn pick_drive(drives: &[Drive]) -> Option<&Drive> {
    drives
        .iter()
        .find(|d| d.state == DriveState::Inserted)
        .or_else(|| drives.iter().find(|d| d.state == DriveState::Loading))
        .or_else(|| drives.first())
}

fn find_job<'a>(jobs: &'a mut [Job], id: &str) -> Result<&'a mut Job, CommandError> {
    jobs.iter_mut()
        .find(|job| job.id == id)
        .ok_or(CommandError::UnknownJob)
}

/// Jobs caught mid-disc by a crash or quit cannot be resumed: MakeMKV has no
/// way to continue a file. Their partial files are removed.
fn recover(jobs: &mut [Job], now: u64) -> bool {
    let mut changed = false;
    for job in jobs.iter_mut().filter(|job| job.state.uses_drive()) {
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

/// Delete a job's files from staging: the files directly inside its own
/// folder, then the folder if that leaves it empty. Never recursive, and only
/// ever a folder named after the job.
fn remove_job_files(job: &Job) {
    let dir = &job.staging_dir;
    if dir.file_name().and_then(|n| n.to_str()) != Some(job.id.as_str()) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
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
    use crate::classify::DropReason;
    use crate::makemkv::model::ScanBuilder;
    use crate::makemkv::robot::parse_line;

    fn scan_of(durations: &[&str]) -> DiscScan {
        let mut builder = ScanBuilder::default();
        for (id, duration) in durations.iter().enumerate() {
            builder.push(&parse_line(&format!(r#"TINFO:{id},9,0,"{duration}""#)));
            builder.push(&parse_line(&format!(
                r#"TINFO:{id},11,0,"{}""#,
                1_000_000 * (id + 1)
            )));
        }
        builder.finish(120)
    }

    fn plan_for(durations: &[&str]) -> Result<RipPlan, String> {
        let scan = scan_of(durations);
        plan_rip(&scan, &classify(&title_facts(&scan)))
    }

    #[test]
    fn a_film_with_extras_rips_only_the_film() {
        let plan = plan_for(&["2:11:49", "0:02:16", "0:02:44"]).unwrap();
        assert_eq!(
            plan,
            RipPlan {
                kind: JobKind::Movie,
                title_ids: vec![0],
                main: Some(0),
                review: None,
            }
        );
    }

    #[test]
    fn two_cuts_are_both_ripped_and_reviewed() {
        let plan = plan_for(&["1:58:00", "2:05:00", "0:03:00"]).unwrap();
        assert_eq!(plan.kind, JobKind::Movie);
        assert_eq!(plan.title_ids, vec![1, 0], "longest first");
        assert_eq!(plan.main, Some(1));
        assert_eq!(plan.review, Some(ReviewReason::SeveralFeatures));
    }

    #[test]
    fn episodes_are_ripped_and_reviewed() {
        let plan = plan_for(&["0:43:10", "0:42:50", "0:44:02", "0:43:31"]).unwrap();
        assert_eq!(plan.kind, JobKind::Tv);
        assert_eq!(plan.title_ids, vec![0, 1, 2, 3]);
        assert_eq!(plan.main, None);
        assert_eq!(plan.review, Some(ReviewReason::Tv));
    }

    #[test]
    fn an_unclear_disc_is_ripped_whole_unless_it_is_huge() {
        let plan = plan_for(&["0:50:00", "0:31:00"]).unwrap();
        assert_eq!(plan.kind, JobKind::Unknown);
        assert_eq!(plan.title_ids, vec![0, 1]);
        assert_eq!(plan.review, Some(ReviewReason::UnknownKind));

        // Seven feature-length decoys: refuse rather than fill the disk.
        let decoys = [
            "1:58:01", "1:58:07", "1:58:13", "1:58:19", "1:58:25", "1:58:31", "1:58:37",
        ];
        let scan = scan_of(&decoys);
        let classification = classify(&title_facts(&scan));
        assert_eq!(classification.kind, DiscKind::Unknown);
        assert!(
            !classification
                .dropped
                .iter()
                .any(|(_, why)| *why == DropReason::Duplicate)
        );
        let refusal = plan_rip(&scan, &classification).unwrap_err();
        assert!(refusal.contains("7 titles"), "{refusal}");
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

        let mut ripping = Job::new("5-disc".into(), "DISC".into(), job_dir.clone(), 5);
        ripping.state = JobState::Ripping;
        let mut waiting = Job::new("4-disc".into(), "DISC".into(), staging.join("4-disc"), 4);
        waiting.state = JobState::NeedsReview;
        let mut jobs = vec![ripping, waiting];

        assert!(recover(&mut jobs, 9));

        assert_eq!(jobs[0].state, JobState::Interrupted);
        assert_eq!(jobs[0].finished_at, Some(9));
        assert!(!job_dir.exists());
        assert_eq!(jobs[1].state, JobState::NeedsReview, "left as it was");
        assert!(bystander.exists());
        assert!(!recover(&mut jobs, 10), "nothing left to recover");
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

    #[cfg(unix)]
    mod with_a_fake_makemkv {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicU32, Ordering};

        use super::*;
        use crate::identify::testing::Fake;

        const DRIVES_INSERTED: &str =
            include_str!("../../tests/fixtures/makemkv/drives-disc-inserted.txt");
        const DRIVES_TRAY_OPEN: &str =
            include_str!("../../tests/fixtures/makemkv/drives-tray-open.txt");
        const SCAN: &str = include_str!("../../tests/fixtures/makemkv/scan-dvd-video.txt");
        const RIP: &str = include_str!("../../tests/fixtures/makemkv/rip-one-title.txt");
        const TINY_MKV: &[u8] = include_bytes!("../../tests/fixtures/media/tiny.mkv");

        /// Stands in for `makemkvcon`: replays captured output and "rips" by
        /// copying a prepared file under the name the scan promised.
        const SCRIPT: &str = r#"#!/bin/sh
dir="$(dirname "$0")"
mode=""
for arg in "$@"; do
  case "$arg" in info|mkv) mode="$arg" ;; esac
  last="$arg"
done
if [ "$mode" = "info" ]; then
  case "$last" in
    disc:9999) cat "$dir/drives.txt" ;;
    *) cat "$dir/scan.txt" ;;
  esac
else
  cp "$dir/film.mkv" "$last/The Fisher King-A5_t00.mkv"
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
            ejects: Arc<AtomicU32>,
        }

        impl Host for FakeHost {
            type Meta = Fake;

            fn metadata(&self, _settings: &Settings) -> Result<Fake, MetadataError> {
                Ok(Fake::new(&self.films))
            }

            async fn eject(&self, _device: Option<&str>) -> Result<(), EjectError> {
                self.ejects.fetch_add(1, Ordering::SeqCst);
                fs::write(self.tools.join("drives.txt"), DRIVES_TRAY_OPEN).unwrap();
                Ok(())
            }
        }

        struct Bench {
            _dir: TempDir,
            engine: Engine,
            movies: PathBuf,
            staging: PathBuf,
            ejects: Arc<AtomicU32>,
            events: broadcast::Receiver<Event>,
        }

        impl Bench {
            /// A disc is in the drive and the app is set up. `mark_library`
            /// decides whether the films folder is usable yet.
            fn start(films: &[(u64, &'static str, u32, Option<u32>)], mark_library: bool) -> Self {
                let dir = TempDir::new().unwrap();
                let tools = dir.path().join("tools");
                let movies = dir.path().join("Movies");
                let staging = dir.path().join("Staging");
                fs::create_dir_all(&tools).unwrap();
                fs::create_dir_all(&movies).unwrap();
                if mark_library {
                    mark_library_root(&movies).unwrap();
                }

                let script = tools.join("makemkvcon");
                fs::write(&script, SCRIPT).unwrap();
                fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
                fs::write(tools.join("drives.txt"), DRIVES_INSERTED).unwrap();
                fs::write(tools.join("scan.txt"), SCAN).unwrap();
                fs::write(tools.join("rip.txt"), RIP).unwrap();
                // The scan fixture's feature runs 2:11:49.
                fs::write(tools.join("film.mkv"), mkv_claiming(7909)).unwrap();

                let paths = AppPaths::in_dir(&dir.path().join("config"));
                Settings {
                    movies_dir: movies.clone(),
                    staging_dir: staging.clone(),
                    tmdb_credential: Some("test-key".into()),
                    makemkvcon_path: Some(script),
                    open_tray_when_idle: false,
                    setup_done: true,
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
                    },
                );
                let (_, events) = engine.subscribe();
                let ejects = Arc::new(AtomicU32::new(0));
                tokio::spawn({
                    let engine = engine.clone();
                    let host = FakeHost {
                        tools,
                        films: films.to_vec(),
                        ejects: ejects.clone(),
                    };
                    async move { engine.run(host).await }
                });
                Self {
                    _dir: dir,
                    engine,
                    movies,
                    staging,
                    ejects,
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
                let mut kinds = Vec::new();
                while let Ok(event) = self.events.try_recv() {
                    if let Event::Notice(notice) = event {
                        kinds.push(notice.kind);
                    }
                }
                kinds
            }
        }

        const FISHER_KING: (u64, &str, u32, Option<u32>) =
            (177, "The Fisher King", 1991, Some(138));
        const FILED_AS: &str =
            "The Fisher King (1991) [tmdbid-177]/The Fisher King (1991) [tmdbid-177].mkv";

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
                    ..Options::default()
                },
            );
            let ejects = Arc::new(AtomicU32::new(0));
            tokio::spawn({
                let engine = engine.clone();
                let host = FakeHost {
                    tools: bench._dir.path().join("tools"),
                    films: Vec::new(),
                    ejects: ejects.clone(),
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
