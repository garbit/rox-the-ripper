//! Take one disc from "in the drive" to "in the library".
//!
//! scan → classify → identify → rip → verify → eject → file.
//!
//! Ripping never waits for a person. Anything that cannot be filed with
//! confidence is still ripped and left in staging for review, with a
//! `job.json` describing what is known about it.

use std::future::Future;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::classify::{Classification, DiscKind, classify};
use crate::identify::{Metadata, MovieEvidence, MovieIdentification, best_label, identify_movie};
use crate::library::{MoveError, MoveOutcome, MovieName, move_into_library};
use crate::makemkv::{
    self, DiscScan, Drive, MakeMkv, ProgressEvent, RipSummary, SelectionContext, Source, Title,
    TitleSelection, selection_rule,
};
use crate::media::{MediaInfo, ProbeError};
use crate::platform::{self, EjectError};
use crate::settings::Settings;
use crate::source::title_facts;

/// How far a ripped file's length may differ from the scan, as a fraction.
const DURATION_TOLERANCE: f64 = 0.02;
/// When a disc's main content is unclear, rip at most this many of its longest titles.
const MAX_UNCLEAR_TITLES: usize = 3;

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
}

impl DiscReader for MakeMkv {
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
    Verifying,
    Ejecting,
    Filing,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "event")]
pub enum PipelineEvent {
    Stage(Stage),
    /// MakeMKV's name for what it is doing right now.
    Task {
        name: String,
    },
    /// Fractions from 0 to 1 for the current step and the stage as a whole.
    Progress {
        current: f32,
        total: f32,
    },
    /// The disc has been looked up.
    Identified {
        identification: MovieIdentification,
    },
}

/// Why a rip was left in staging instead of being filed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum ReviewReason {
    /// TV episodes; mapping them to episode numbers is not built yet.
    TvEpisodes,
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
    /// A different file is already at the destination.
    DestinationExists { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Outcome {
    /// In the library.
    Filed { path: PathBuf },
    /// Ripped and waiting in staging for a person.
    NeedsReview {
        reason: ReviewReason,
        files: Vec<PathBuf>,
    },
    /// Ripped and identified, but the library folder is not reachable.
    WaitingForLibrary { file: PathBuf, target: PathBuf },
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
    /// The track selection rule the rip used.
    pub selection_rule: String,
    pub outcome: Outcome,
    /// Set if the tray would not open; the rip itself is unaffected.
    pub eject_error: Option<String>,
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
    #[error("could not file the rip: {0}")]
    File(#[from] MoveError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

type Events<'a> = &'a mut (dyn FnMut(PipelineEvent) + Send);

pub struct Pipeline<'a, R, M, T, P> {
    pub reader: &'a R,
    pub meta: &'a M,
    pub tray: &'a T,
    pub probe: &'a P,
    pub settings: &'a Settings,
}

impl<R: DiscReader, M: Metadata, T: Tray, P: MediaProbe> Pipeline<'_, R, M, T, P> {
    /// Process the disc in `drive`. `job_id` names the staging folder.
    pub async fn process(
        &self,
        drive: &Drive,
        job_id: &str,
        cancel: &CancellationToken,
        on_event: Events<'_>,
    ) -> Result<DiscReport, PipelineError> {
        on_event(PipelineEvent::Stage(Stage::Scanning));
        let scan = self
            .reader
            .scan(drive.index, cancel, &mut forward(on_event))
            .await
            .map_err(PipelineError::Scan)?;

        let classification = classify(&title_facts(&scan));
        let (titles, mut review) = self.titles_to_rip(&scan, &classification)?;

        on_event(PipelineEvent::Stage(Stage::Identifying));
        let identification = match &classification.kind {
            DiscKind::Movie { main, .. } => {
                match self.identify(&scan, find_title(&scan, *main)).await {
                    Ok(identification) => {
                        on_event(PipelineEvent::Identified {
                            identification: identification.clone(),
                        });
                        Some(identification)
                    }
                    Err(reason) => {
                        review.get_or_insert(reason);
                        None
                    }
                }
            }
            _ => None,
        };
        let confident_match = identification
            .as_ref()
            .filter(|i| i.confident)
            .and_then(MovieIdentification::best);
        if review.is_none() && confident_match.is_none() {
            let found_any = identification
                .as_ref()
                .is_some_and(|i| !i.candidates.is_empty());
            review = Some(if found_any {
                ReviewReason::NotConfident
            } else {
                ReviewReason::NoMatch
            });
        }

        // The original language is only trusted from a confident match; without
        // it the rule keeps all audio.
        let preferred = [self.settings.language.clone()];
        let rule = selection_rule(
            self.settings.tracks,
            SelectionContext {
                preferred: &preferred,
                original: confident_match.and_then(|m| m.movie.original_language.as_deref()),
            },
            titles.iter().flat_map(|t| t.streams.iter()),
        );

        let job_dir = self.settings.staging_dir.join(job_id);
        let ripped = self
            .rip_and_verify(drive, &titles, &job_dir, &rule, cancel, on_event)
            .await;

        // The disc is finished with either way, so free the drive before
        // reporting a failure.
        let eject_error = if self.settings.auto_eject {
            on_event(PipelineEvent::Stage(Stage::Ejecting));
            self.tray
                .eject(drive.device.as_deref())
                .await
                .err()
                .map(|e| e.to_string())
        } else {
            None
        };
        let files = ripped?;

        let outcome = match (review, confident_match) {
            (None, Some(film)) => {
                on_event(PipelineEvent::Stage(Stage::Filing));
                let target = MovieName {
                    title: &film.movie.title,
                    year: film.movie.year,
                    tmdb_id: film.movie.id,
                }
                .file_path(&self.settings.movies_dir, None, "mkv");
                self.file(&files[0], target, on_event).await?
            }
            (Some(reason), _) => Outcome::NeedsReview { reason, files },
            (None, None) => Outcome::NeedsReview {
                reason: ReviewReason::NoMatch,
                files,
            },
        };

        let report = DiscReport {
            job_id: job_id.to_owned(),
            job_dir: job_dir.clone(),
            disc_name: scan.name.clone(),
            volume_name: scan.volume_name.clone(),
            classification,
            identification,
            selection_rule: rule,
            outcome,
            eject_error,
        };
        match &report.outcome {
            Outcome::Filed { .. } => remove_empty_dirs(&job_dir),
            // Leave a record beside the files so nothing known is lost.
            _ => write_record(&job_dir, &report, &scan)?,
        }
        Ok(report)
    }

    /// Which titles to rip, and a reason for review if the disc is not a
    /// straightforward film.
    fn titles_to_rip<'s>(
        &self,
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
            DiscKind::Tv { episodes, .. } => (episodes.clone(), Some(ReviewReason::TvEpisodes)),
            DiscKind::Unknown => {
                let mut by_length: Vec<&Title> = scan.titles.iter().collect();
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

    async fn identify(
        &self,
        scan: &DiscScan,
        main: Option<&Title>,
    ) -> Result<MovieIdentification, ReviewReason> {
        let label = best_label(scan.labels());
        let evidence = MovieEvidence {
            label: &label,
            duration_secs: main.and_then(|t| t.duration_secs),
            frame_rate: main.and_then(Title::frame_rate),
        };
        identify_movie(self.meta, &evidence)
            .await
            .map_err(|e| ReviewReason::LookupFailed {
                detail: e.to_string(),
            })
    }

    async fn rip_and_verify(
        &self,
        drive: &Drive,
        titles: &[&Title],
        job_dir: &Path,
        rule: &str,
        cancel: &CancellationToken,
        on_event: Events<'_>,
    ) -> Result<Vec<PathBuf>, PipelineError> {
        let mut files = Vec::with_capacity(titles.len());
        for (index, title) in titles.iter().enumerate() {
            on_event(PipelineEvent::Stage(Stage::Ripping {
                title: title.id,
                number: index + 1,
                of: titles.len(),
            }));
            // One folder per title, so the file that appears is unambiguous.
            let out_dir = job_dir.join(format!("t{:02}", title.id));
            let summary = self
                .reader
                .rip_title(
                    drive.index,
                    title.id,
                    &out_dir,
                    rule,
                    cancel,
                    &mut forward(on_event),
                )
                .await
                .map_err(|source| PipelineError::Rip {
                    title: title.id,
                    source,
                })?;

            on_event(PipelineEvent::Stage(Stage::Verifying));
            let [file] = summary.files.as_slice() else {
                return Err(PipelineError::Verify {
                    title: title.id,
                    detail: format!("expected one file, found {}", summary.files.len()),
                });
            };
            self.verify(title, file)?;
            files.push(file.clone());
        }
        Ok(files)
    }

    /// Check the ripped file is complete: it must report a running time that
    /// matches the scan.
    fn verify(&self, title: &Title, file: &Path) -> Result<(), PipelineError> {
        let fail = |detail: String| PipelineError::Verify {
            title: title.id,
            detail,
        };
        let info = self.probe.probe(file).map_err(|e| fail(e.to_string()))?;
        let Some(actual) = info.duration_secs else {
            return Err(fail("the file records no running time".to_owned()));
        };
        if let Some(expected) = title.duration_secs {
            let allowed = (f64::from(expected) * DURATION_TOLERANCE).max(2.0);
            if f64::from(actual.abs_diff(expected)) > allowed {
                return Err(fail(format!(
                    "the file runs {actual} seconds but the disc said {expected}"
                )));
            }
        }
        Ok(())
    }

    async fn file(
        &self,
        source: &Path,
        target: PathBuf,
        on_event: Events<'_>,
    ) -> Result<Outcome, PipelineError> {
        let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel::<(u64, u64)>();
        let moving = tokio::task::spawn_blocking({
            let source = source.to_owned();
            let root = self.settings.movies_dir.clone();
            let target = target.clone();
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
            Ok(MoveOutcome::Renamed | MoveOutcome::Copied) => Ok(Outcome::Filed { path: target }),
            Ok(MoveOutcome::AlreadyThere) => {
                // The library already holds these exact bytes.
                std::fs::remove_file(source)?;
                Ok(Outcome::Filed { path: target })
            }
            Err(MoveError::LibraryUnavailable(_)) => Ok(Outcome::WaitingForLibrary {
                file: source.to_owned(),
                target,
            }),
            Err(MoveError::Conflict(path)) => Ok(Outcome::NeedsReview {
                reason: ReviewReason::DestinationExists { path },
                files: vec![source.to_owned()],
            }),
            Err(other) => Err(other.into()),
        }
    }
}

fn find_title(scan: &DiscScan, id: u32) -> Option<&Title> {
    scan.titles.iter().find(|t| t.id == id)
}

/// Adapt MakeMKV's progress events to pipeline events.
fn forward(on_event: Events<'_>) -> impl FnMut(ProgressEvent) + Send {
    move |event| match event {
        ProgressEvent::Progress { current, total } => {
            on_event(PipelineEvent::Progress { current, total });
        }
        ProgressEvent::CurrentTask(name) => on_event(PipelineEvent::Task { name }),
        ProgressEvent::TotalTask { .. } | ProgressEvent::Message(_) => {}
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tempfile::TempDir;

    use super::*;
    use crate::identify::testing::{Broken, Fake};
    use crate::library::{LIBRARY_MARKER, mark_library_root};
    use crate::makemkv::{DriveState, Stream};

    /// A disc reader that returns a canned scan and writes small files.
    struct FakeReader {
        scan: DiscScan,
        fail_title: Option<u32>,
        ripped: Mutex<Vec<(u32, String)>>,
    }

    impl FakeReader {
        fn new(scan: DiscScan) -> Self {
            Self {
                scan,
                fail_title: None,
                ripped: Mutex::new(Vec::new()),
            }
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
            })
        }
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

    struct World {
        _dir: TempDir,
        settings: Settings,
        drive: Drive,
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
        std::fs::create_dir_all(&settings.movies_dir).unwrap();
        mark_library_root(&settings.movies_dir).unwrap();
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
        meta: &impl Metadata,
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
            settings: &world.settings,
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

    async fn run(world: &World, scan: DiscScan) -> Run {
        run_with(world, scan, &films(), |_, _, _| {}).await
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
                path: expected.clone()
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

    #[tokio::test]
    async fn tv_disc_rips_every_episode_for_review() {
        let w = world();
        let run = run(
            &w,
            disc("FRIENDS_S2_D1", "FRIENDS_S2_D1", &[22.0, 21.5, 22.4, 3.0]),
        )
        .await;
        let report = run.result.unwrap();
        let Outcome::NeedsReview { reason, files } = &report.outcome else {
            panic!("unexpected: {:?}", report.outcome);
        };
        assert_eq!(*reason, ReviewReason::TvEpisodes);
        assert_eq!(files.len(), 3);
        assert_eq!(run.reader.ripped_titles(), [0, 1, 2]);
        assert_eq!(report.identification, None);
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
        assert_eq!(run.reader.ripped_titles(), [0, 1]);
        assert!(
            w.settings.movies_dir.read_dir().unwrap().count() == 1,
            "only the marker"
        );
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
        let Outcome::WaitingForLibrary { file, target } = &report.outcome else {
            panic!("unexpected: {:?}", report.outcome);
        };
        assert!(file.exists());
        assert!(!target.exists());
        assert!(report.job_dir.join("job.json").exists());
    }

    #[tokio::test]
    async fn existing_different_file_is_not_replaced() {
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

        let Outcome::NeedsReview { reason, files } = &report.outcome else {
            panic!("unexpected: {:?}", report.outcome);
        };
        assert!(matches!(reason, ReviewReason::DestinationExists { .. }));
        assert!(files[0].exists());
        assert_eq!(
            std::fs::read_to_string(&existing).unwrap(),
            "an earlier rip"
        );
    }

    #[tokio::test]
    async fn failed_rip_still_opens_the_tray() {
        let w = world();
        let run = run_with(&w, bridget(), &films(), |reader, _, _| {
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
    async fn truncated_rip_is_caught_and_not_filed() {
        let w = world();
        let run = run_with(&w, bridget(), &films(), |_, _, probe| {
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
        let run = run_with(&w, bridget(), &films(), |_, tray, _| tray.refuse = true).await;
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
}
