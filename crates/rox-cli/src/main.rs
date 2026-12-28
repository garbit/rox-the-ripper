//! `rox-cli`: drive RoxTheRipper's core from a terminal.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use rox_core::classify::{Classification, DiscKind, classify};
use rox_core::fsutil;
use rox_core::identify::discdb::DiscDb;
use rox_core::identify::{
    Metadata, MovieEvidence, MovieIdentification, Tmdb, TvDoubt, TvMetadata, best_label,
    identify_movie,
};
use rox_core::jobs::pipeline::{
    DiscReport, FileProbe, Outcome, Pipeline, PipelineEvent, ReviewReason, SCAN_LOG_FILE, Stage,
    SystemTray,
};
use rox_core::jobs::{DiscDbFinding, DiscDbSkip, DiscItem, DiscItemKind};
use rox_core::legal;
use rox_core::library::{JournalEntry, MediaServer, SeriesName, UndoOutcome};
use rox_core::library::{MovieName, check_library_root, mark_library_root};
use rox_core::makemkv::{
    DiscScan, Drive, DriveState, MakeMkv, ProgressEvent, Source, TitleSelection,
};
use rox_core::organise::{
    Applied, ApplyReport, Libraries, OrganisePlan, Proposal, ProposalStatus, apply_plan,
    plan_folder, undo_last,
};
use rox_core::outbound::{self, PlexAccount};
use rox_core::platform;
use rox_core::settings::Settings;
use rox_core::source::{scan_folder, title_facts};
use tokio_util::sync::CancellationToken;

/// Environment variable holding a TMDB API key or read access token.
const TMDB_ENV: &str = "ROX_TMDB_KEY";

#[derive(Parser)]
#[command(
    name = "rox-cli",
    version,
    about = "Command-line front end for RoxTheRipper"
)]
struct Cli {
    /// Settings file (defaults to the app's standard location).
    #[arg(long, global = true)]
    settings: Option<PathBuf>,

    /// Path to makemkvcon (found automatically when omitted).
    #[arg(long, global = true)]
    makemkvcon: Option<PathBuf>,

    /// Ignore titles shorter than this many seconds.
    #[arg(long, global = true)]
    min_length: Option<u32>,

    /// TMDB API key or read access token (or set ROX_TMDB_KEY).
    #[arg(long, global = true)]
    tmdb_key: Option<String>,

    /// Language for titles, such as en-GB.
    #[arg(long, global = true)]
    language: Option<String>,

    /// Print results as JSON.
    #[arg(long, global = true)]
    json: bool,

    /// Also show MakeMKV's own messages.
    #[arg(long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List optical drives and the discs in them.
    Drives,
    /// Read a disc's titles without ripping.
    Scan {
        /// MakeMKV drive index (see `drives`).
        #[arg(long, default_value_t = 0)]
        disc: u32,
    },
    /// Work out what a disc is and where it would be filed, without ripping.
    Identify {
        /// MakeMKV drive index (see `drives`).
        #[arg(long, default_value_t = 0)]
        disc: u32,
    },
    /// Rip titles from a disc to MKV files.
    Rip {
        /// MakeMKV drive index (see `drives`).
        #[arg(long, default_value_t = 0)]
        disc: u32,
        /// Title id from `scan`, or `all`.
        #[arg(long, default_value = "all")]
        title: String,
        /// Folder to write MKV files into.
        #[arg(long)]
        out: PathBuf,
        /// MakeMKV track selection rule to apply for this rip (advanced).
        #[arg(long, allow_hyphen_values = true)]
        selection_rule: Option<String>,
    },
    /// Do everything for the disc in the drive: identify it, rip it, file it
    /// into the library and open the tray.
    Run {
        /// MakeMKV drive index. Defaults to the first drive holding a disc.
        #[arg(long)]
        disc: Option<u32>,
        /// Keep going: after each disc, wait for the next one to be inserted.
        /// Stop with Ctrl-C.
        #[arg(long)]
        watch: bool,
    },
    /// Show the legal notice, which must be accepted before anything else runs.
    Legal {
        /// Accept the notice for this version, without being asked.
        #[arg(long)]
        accept: bool,
    },
    /// Set up the library folders rips are filed into.
    Library {
        #[command(subcommand)]
        action: LibraryCmd,
    },
    /// Preview how a folder of earlier rips would be filed. Changes nothing
    /// unless --apply is given.
    Organise {
        /// Folder to scan.
        #[arg(required_unless_present = "undo")]
        dir: Option<PathBuf>,
        /// After the preview, move every file marked ready into the library.
        #[arg(long)]
        apply: bool,
        /// Put back the files moved by the most recent --apply.
        #[arg(long, conflicts_with_all = ["apply", "dir"])]
        undo: bool,
    },
    /// File one video as a film or episode you name, for when the app could
    /// not decide by itself. Undo with `organise --undo`.
    File {
        /// The video file.
        path: PathBuf,
        /// TMDB id of the film.
        #[arg(long, conflicts_with = "series", required_unless_present = "series")]
        movie: Option<u64>,
        /// TMDB id of the series; needs --season and --episode.
        #[arg(long, requires_all = ["season", "episode"])]
        series: Option<u64>,
        #[arg(long)]
        season: Option<u32>,
        #[arg(long)]
        episode: Option<u32>,
        /// Last episode, when the file holds several.
        #[arg(long)]
        last_episode: Option<u32>,
    },
    /// Download MakeMKV from makemkv.com, check it, and install it (macOS).
    InstallMakemkv {
        /// Folder to install into (defaults to Applications).
        #[arg(long)]
        to: Option<PathBuf>,
    },
    /// Sign in with Plex and choose the Plex server to tell about new
    /// files. Opens nothing by itself: it prints a page to open in a browser.
    Plex {
        /// Name of the server to use, when the account has more than one.
        #[arg(long)]
        server: Option<String>,
        /// Forget the Plex server instead.
        #[arg(long, conflicts_with = "server")]
        sign_out: bool,
    },
    /// Open the drive tray.
    Eject {
        /// Operating-system device of the drive, if there is more than one.
        #[arg(long)]
        device: Option<String>,
    },
}

#[derive(Subcommand)]
enum LibraryCmd {
    /// Create the library and staging folders, mark them, and remember them.
    Init {
        /// The media server's movies folder.
        #[arg(long)]
        movies: Option<PathBuf>,
        /// The media server's shows folder.
        #[arg(long)]
        shows: Option<PathBuf>,
        /// The media server the library is for, which decides how files are
        /// named: jellyfin or plex. Keeps the current choice when omitted.
        #[arg(long, value_parser = parse_media_server)]
        server: Option<MediaServer>,
        /// Local folder rips are written to before they are filed.
        #[arg(long)]
        staging: Option<PathBuf>,
    },
    /// Show the folders in use and whether they are reachable.
    Show,
}

/// Some of what was asked for was done and some was not: every row is
/// reported, and the program exits with code 2 so scripts can tell.
#[derive(Debug)]
struct Incomplete;

impl std::fmt::Display for Incomplete {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not everything could be done; see above")
    }
}

impl std::error::Error for Incomplete {}

/// Exit codes: 0 done, 1 failed, 2 partly done.
#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) if error.is::<Incomplete>() => std::process::ExitCode::from(2),
        Err(error) => {
            eprintln!("Error: {error:?}");
            if let Some(said) = makemkv_said(&error) {
                eprintln!("\nMore detail: {said}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

/// What MakeMKV said about a failed or stalled copy, which its error's
/// sentence leaves out. (The system's own words, for MakeMKV that would
/// not start, say, are already in the error's chain of causes.)
fn makemkv_said(error: &anyhow::Error) -> Option<String> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<rox_core::makemkv::Error>())
        .and_then(|error| match error {
            rox_core::makemkv::Error::RipFailed { detail, .. }
            | rox_core::makemkv::Error::Stalled(_, detail) => detail.clone(),
            _ => None,
        })
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    let legal_path = legal::acceptance_path(&config_dir(&cli));
    if let Cmd::Legal { accept } = cli.command {
        return legal_command(&legal_path, accept);
    }
    require_legal_acceptance(&legal_path)?;
    let settings = load_settings(&cli)?;
    let cancel = CancellationToken::new();
    tokio::spawn({
        let cancel = cancel.clone();
        async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                cancel.cancel();
            }
        }
    });

    match &cli.command {
        Cmd::Drives => {
            let mut status = Status::new(cli.verbose);
            status.note("Asking MakeMKV for drives (about 10 seconds)");
            let drives = makemkv(&settings)?.list_drives().await;
            status.finish();
            let drives = drives?;
            if cli.json {
                print_json(&drives)?;
            } else {
                print_drives(&drives);
            }
        }
        Cmd::Scan { disc } => {
            let scan = scan_disc(&settings, *disc, &cancel, cli.verbose).await?;
            if cli.json {
                print_json(&scan)?;
            } else {
                print_scan(&scan);
            }
        }
        Cmd::Identify { disc } => {
            let tmdb = tmdb(&settings)?;
            let scan = scan_disc(&settings, *disc, &cancel, cli.verbose).await?;
            identify(&scan, &tmdb, &settings, cli.json).await?;
        }
        Cmd::Rip {
            disc,
            title,
            out,
            selection_rule,
        } => {
            let selection = parse_selection(title)?;
            let started = Instant::now();
            let mut status = Status::new(cli.verbose);
            status.note("Opening the disc (about a minute before ripping starts)");
            let summary = makemkv(&settings)?
                .rip(
                    &Source::Disc(*disc),
                    selection,
                    out,
                    selection_rule.as_deref(),
                    &cancel,
                    |event| {
                        status.event(event);
                    },
                )
                .await;
            status.finish();
            let summary = summary?;
            if cli.json {
                print_json(&serde_json::json!({
                    "saved": summary.saved,
                    "files": summary.files,
                    "secs": started.elapsed().as_secs(),
                }))?;
            } else {
                println!(
                    "Saved {} title(s) in {}:",
                    summary.saved,
                    format_duration(started.elapsed().as_secs() as u32)
                );
                for file in &summary.files {
                    println!("  {}", file.display());
                }
            }
        }
        Cmd::Run { disc, watch: false } => {
            let ripper = Ripper::new(&settings, cli.verbose)?;
            let mut status = Status::new(cli.verbose);
            status.note("Looking for a disc");
            let drive = ripper
                .drive(*disc)
                .await?
                .filter(|d| d.state == DriveState::Inserted)
                .ok_or_else(|| anyhow!("No disc found. Insert one and push the tray shut."))?;
            let report = ripper.process(&drive, &cancel).await?;
            if cli.json {
                print_json(&report)?;
            } else {
                print_report(&report);
            }
            if matches!(report.outcome, Outcome::Filed { .. }) {
                refresh_media_servers(&settings).await;
            }
        }
        Cmd::Run { disc, watch: true } => {
            let ripper = Ripper::new(&settings, cli.verbose)?;
            watch(&ripper, *disc, &cancel, cli.json).await?;
        }
        // Handled before anything else, above.
        Cmd::Legal { .. } => {}
        Cmd::Library { action } => library(&cli, settings, action)?,
        Cmd::Organise { undo: true, .. } => {
            let journals = journal_dir(&cli)?;
            let results = tokio::task::spawn_blocking(move || undo_last(&journals)).await??;
            let incomplete = results.as_ref().is_some_and(|results| {
                results
                    .iter()
                    .any(|(_, outcome)| !matches!(outcome, UndoOutcome::Restored))
            });
            if cli.json {
                print_json(&results)?;
            } else {
                match &results {
                    None => println!("There is nothing to undo."),
                    Some(results) => print_undo(results),
                }
            }
            if incomplete {
                return Err(Incomplete.into());
            }
        }
        Cmd::Organise { dir, apply, .. } => {
            let dir = dir.clone().context("a folder to scan is required")?;
            let tmdb = tmdb(&settings)?;
            let root = dir.clone();
            let scan = tokio::task::spawn_blocking(move || scan_folder(&root))
                .await?
                .with_context(|| format!("could not scan {}", dir.display()))?;
            let libraries = Libraries {
                movies: &settings.movies_dir,
                shows: &settings.shows_dir,
                server: settings.media_server,
            };
            let plan = plan_folder(&scan, &tmdb, libraries).await?;
            if cli.json && !apply {
                print_json(&plan)?;
            } else if !cli.json {
                print_plan(&plan, libraries, *apply);
            }
            if *apply {
                for root in [libraries.movies, libraries.shows] {
                    if check_library_root(root).is_err() {
                        bail!(
                            "The library folder {} is not set up or not reachable. \
                             Run `rox-cli library init` first. Nothing was moved.",
                            root.display()
                        );
                    }
                }
                let journals = journal_dir(&cli)?;
                let (movies, shows) = (settings.movies_dir.clone(), settings.shows_dir.clone());
                let report = tokio::task::spawn_blocking(move || {
                    let libraries = Libraries {
                        movies: &movies,
                        shows: &shows,
                        server: settings.media_server,
                    };
                    apply_plan(&plan, libraries, &journals, &mut |_, _, _| {})
                })
                .await??;
                if cli.json {
                    print_json(&report)?;
                } else {
                    print_applied(&report);
                }
                if report.journal.is_some() {
                    refresh_media_servers(&settings).await;
                }
                if report
                    .files
                    .iter()
                    .any(|f| matches!(f.result, Applied::Failed { .. }))
                {
                    return Err(Incomplete.into());
                }
            }
        }
        Cmd::File {
            path,
            movie,
            series,
            season,
            episode,
            last_episode,
        } => {
            let tmdb = tmdb(&settings)?;
            let source = std::fs::canonicalize(path)
                .with_context(|| format!("could not find {}", path.display()))?;
            let extension = source
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("mkv")
                .to_owned();
            let target = if let Some(id) = movie {
                let film = Metadata::movie(&tmdb, *id).await?;
                MovieName {
                    title: &film.title,
                    year: film.year,
                    tmdb_id: film.id,
                    server: settings.media_server,
                }
                .file_path(&settings.movies_dir, None, &extension)
            } else {
                let id = series.context("give --movie or --series")?;
                let (season, episode) = (
                    season.context("--season is required with --series")?,
                    episode.context("--episode is required with --series")?,
                );
                let show = TvMetadata::series(&tmdb, id).await?;
                // The name is a nicety; a season TMDB cannot list just goes without.
                let episode_name = TvMetadata::season(&tmdb, id, season)
                    .await
                    .ok()
                    .and_then(|s| s.episodes.into_iter().find(|e| e.number == episode))
                    .and_then(|e| e.name);
                SeriesName {
                    title: &show.name,
                    year: show.year,
                    tmdb_id: show.id,
                    server: settings.media_server,
                }
                .episode_path(
                    &settings.shows_dir,
                    season,
                    episode,
                    *last_episode,
                    episode_name.as_deref(),
                    &extension,
                )
            };

            // A one-row plan, so the same safe mover, journal and tidy-up apply.
            let folder = source.parent().unwrap_or(Path::new("/"));
            let plan = OrganisePlan {
                root: folder.parent().unwrap_or(folder).to_owned(),
                proposals: vec![Proposal {
                    source: source.clone(),
                    target: Some(target),
                    status: ProposalStatus::Ready,
                    candidates: Vec::new(),
                    tv: None,
                    note: None,
                }],
            };
            let journals = journal_dir(&cli)?;
            let (movies, shows) = (settings.movies_dir.clone(), settings.shows_dir.clone());
            let report = tokio::task::spawn_blocking(move || {
                let libraries = Libraries {
                    movies: &movies,
                    shows: &shows,
                    server: settings.media_server,
                };
                apply_plan(&plan, libraries, &journals, &mut |_, _, _| {})
            })
            .await??;
            if report.journal.is_some() {
                refresh_media_servers(&settings).await;
            }
            if cli.json {
                print_json(&report)?;
                if report
                    .files
                    .iter()
                    .any(|f| matches!(f.result, Applied::Failed { .. }))
                {
                    return Err(Incomplete.into());
                }
            } else {
                for file in &report.files {
                    match &file.result {
                        Applied::Moved => println!("Filed as:\n  {}", file.target.display()),
                        Applied::AlreadyInLibrary => println!(
                            "An identical file is already at:\n  {}\nNothing was moved.",
                            file.target.display()
                        ),
                        Applied::Failed { reason } => {
                            bail!("Not filed: {reason}. Nothing was moved.");
                        }
                    }
                }
            }
        }
        Cmd::InstallMakemkv { to } => {
            use rox_core::makemkv::install::{self, InstallStep};
            let applications = to.clone().unwrap_or_else(install::applications_dir);
            let work = std::env::temp_dir().join(format!("rox-makemkv-{}", std::process::id()));
            let mut last_tenth = u64::MAX;
            let result = install::install(&applications, &work, &mut |step| match step {
                InstallStep::Downloading {
                    done,
                    total: Some(total),
                } if total > 0 => {
                    let tenth = done * 10 / total;
                    if tenth != last_tenth {
                        last_tenth = tenth;
                        eprintln!("  downloading {}%", tenth * 10);
                    }
                }
                InstallStep::Downloading { .. } => {}
                other => eprintln!("{other:?}"),
            })
            .await;
            let _ = std::fs::remove_dir_all(&work);
            println!("Installed: {}", result?.display());
        }
        Cmd::Plex { server, sign_out } => plex(&cli, server.as_deref(), *sign_out).await?,
        Cmd::Eject { device } => {
            platform::eject(device.as_deref()).await?;
            println!("Tray opened.");
        }
    }
    Ok(())
}

/// How often to look for a disc while waiting.
const WATCH_INTERVAL: Duration = Duration::from_secs(5);

/// Everything needed to take discs through the pipeline.
struct Ripper<'a> {
    settings: &'a Settings,
    makemkv: MakeMkv,
    tmdb: Tmdb,
    verbose: bool,
}

impl<'a> Ripper<'a> {
    fn new(settings: &'a Settings, verbose: bool) -> Result<Self> {
        let tmdb = tmdb(settings)?;
        let makemkv = makemkv(settings)?;
        // Fail before a long rip, not after it.
        if check_library_root(&settings.movies_dir).is_err() {
            bail!(
                "The movies library folder {} is not set up or not reachable. \
                 Run `rox-cli library init` first (or reconnect the drive it is on).",
                settings.movies_dir.display()
            );
        }
        Ok(Self {
            settings,
            makemkv,
            tmdb,
            verbose,
        })
    }

    /// The drive to use: the one asked for, else the first holding a disc,
    /// else the first drive.
    async fn drive(&self, index: Option<u32>) -> Result<Option<Drive>> {
        let drives = self.makemkv.list_drives().await?;
        Ok(match index {
            Some(index) => drives.into_iter().find(|d| d.index == index),
            None => {
                let loaded = drives.iter().position(|d| d.state == DriveState::Inserted);
                drives.into_iter().nth(loaded.unwrap_or(0))
            }
        })
    }

    /// Run the whole pipeline for the disc in `drive`.
    async fn process(&self, drive: &Drive, cancel: &CancellationToken) -> Result<DiscReport> {
        let mut status = Status::new(self.verbose);
        let job_id = format!(
            "job-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs())
        );
        let discdb = self.settings.discdb.then(|| DiscDb::new().ok()).flatten();
        let pipeline = Pipeline {
            reader: &self.makemkv,
            meta: &self.tmdb,
            tray: &SystemTray,
            probe: &FileProbe,
            discdb: &discdb,
            settings: self.settings,
            held: &[],
            // No record of earlier rips is kept here.
            filed_whole: None,
        };
        let report = pipeline
            .process(drive, &job_id, cancel, &mut |event| match event {
                PipelineEvent::Stage(stage) => status.note(&match stage {
                    Stage::Scanning => "Reading the disc (about a minute)".to_owned(),
                    Stage::Identifying => "Looking it up".to_owned(),
                    Stage::Ripping { title, number, of } => {
                        format!("Ripping title {title} ({number} of {of})")
                    }
                    Stage::RippingAll { wanted, of } => {
                        format!("Ripping all {of} titles in one go, to keep {wanted}")
                    }
                    Stage::Verifying => "Checking the file".to_owned(),
                    Stage::Ejecting => "Opening the tray".to_owned(),
                    Stage::Filing => "Filing into the library".to_owned(),
                }),
                PipelineEvent::Task { name } => status.event(ProgressEvent::CurrentTask(name)),
                PipelineEvent::Progress { current, total } => {
                    status.event(ProgressEvent::Progress { current, total });
                }
                PipelineEvent::NoProgress { after: Some(after) } => status.note(&format!(
                    "  No progress for {} minutes: the drive may be stuck on a scratch",
                    after.as_secs() / 60
                )),
                PipelineEvent::Identified { identification } => {
                    if let Some(best) = identification.best() {
                        status.note(&format!(
                            "{}: {}{}",
                            if identification.confident {
                                "Identified"
                            } else {
                                "Best guess"
                            },
                            best.movie.title,
                            best.movie.year.map_or(String::new(), |y| format!(" ({y})")),
                        ));
                    }
                }
                PipelineEvent::IdentifiedTv { identification } => {
                    if let Some(series) = identification.series() {
                        status.note(&format!(
                            "{}: {}{}{}",
                            if identification.confident() {
                                "Identified"
                            } else {
                                "Best guess"
                            },
                            series.name,
                            series.year.map_or(String::new(), |y| format!(" ({y})")),
                            identification
                                .season
                                .map_or(String::new(), |n| format!(", season {n}")),
                        ));
                    }
                }
                // The disc's name and MakeMKV's phases are not shown here.
                PipelineEvent::Scanned { .. }
                | PipelineEvent::Phase { .. }
                | PipelineEvent::RipPlan { .. }
                | PipelineEvent::TitleCopied { .. }
                | PipelineEvent::ReadError
                | PipelineEvent::NoProgress { after: None } => {}
            })
            .await;
        status.finish();
        Ok(report?)
    }
}

/// Process disc after disc until cancelled.
///
/// A disc that fails does not stop the loop: the pipeline has already opened
/// the tray, the error is reported, and the next disc is awaited.
async fn watch(
    ripper: &Ripper<'_>,
    disc: Option<u32>,
    cancel: &CancellationToken,
    json: bool,
) -> Result<()> {
    let mut done = 0u32;
    // The label of a disc already dealt with that is still in the drive
    // (ejecting is off, or the tray would not open). It is not ripped again.
    let mut finished_disc: Option<String> = None;
    let mut waiting_announced = false;

    // Open an empty, closed tray to invite the first disc.
    if ripper.settings.open_tray_when_idle
        && let Some(drive) = ripper.drive(disc).await?
        && drive.state == DriveState::EmptyClosed
    {
        let _ = platform::eject(drive.device.as_deref()).await;
    }

    while !cancel.is_cancelled() {
        let ready = match ripper.drive(disc).await? {
            Some(drive) if drive.state == DriveState::Inserted => {
                (finished_disc.as_deref() != Some(drive.disc_name.as_str())).then_some(drive)
            }
            // No disc, or the drive is opening or loading: ready for a new one.
            Some(drive) => {
                if drive.state != DriveState::Loading {
                    finished_disc = None;
                }
                None
            }
            None => bail!("No optical drive was found."),
        };

        let Some(drive) = ready else {
            if !waiting_announced {
                eprintln!("Waiting for a disc. Insert one and push the tray shut. Ctrl-C stops.");
                waiting_announced = true;
            }
            tokio::select! {
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(WATCH_INTERVAL) => continue,
            }
        };

        waiting_announced = false;
        eprintln!("\nDisc found: {}", drive.disc_name);
        match ripper.process(&drive, cancel).await {
            Ok(report) => {
                done += 1;
                if json {
                    print_json(&report)?;
                } else {
                    print_report(&report);
                }
                if matches!(report.outcome, Outcome::Filed { .. }) {
                    refresh_media_servers(ripper.settings).await;
                }
            }
            Err(_) if cancel.is_cancelled() => break,
            Err(error) => {
                eprintln!("This disc could not be processed: {error:#}");
                if let Some(said) = makemkv_said(&error) {
                    eprintln!("More detail: {said}");
                }
            }
        }
        finished_disc = Some(drive.disc_name);
    }
    eprintln!("\nStopped. {done} disc(s) processed.");
    Ok(())
}

/// Ask the media servers in the settings, if there are any, to look for
/// new files. Says what happened on stderr, so `--json` output stays clean.
async fn refresh_media_servers(settings: &Settings) {
    for (server, result) in outbound::refresh_media_servers(settings).await {
        match result {
            Ok(()) => eprintln!("Asked {server} to look for the new files."),
            Err(error) => {
                eprintln!("Could not ask {server} to look for the new files: {error}");
            }
        }
    }
}

fn print_report(report: &DiscReport) {
    match &report.outcome {
        Outcome::Filed { paths } => {
            println!("Filed:");
            for path in paths {
                println!("  {}", path.display());
            }
        }
        Outcome::AlreadyInLibrary { path } => println!(
            "Already in the library, so this disc was not ripped:\n  {}",
            path.display()
        ),
        Outcome::WaitingForLibrary { pending } => {
            println!("Ripped, but the library folder is not reachable. Waiting to be filed:");
            for filing in pending {
                println!(
                    "  {}\n    will go to: {}",
                    filing.file.display(),
                    filing.target.display()
                );
            }
        }
        Outcome::NeedsReview { reason, files } => {
            let why = match reason {
                ReviewReason::TvUncertain { doubts } => format!(
                    "these are TV episodes, but {}",
                    doubts
                        .iter()
                        .map(|doubt| explain_tv_doubt(*doubt))
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
                ReviewReason::UnclearDisc => {
                    "could not tell what the main content of this disc is".to_owned()
                }
                ReviewReason::NoMatch => "no film matched this disc's name".to_owned(),
                ReviewReason::NotConfident => {
                    "a film was found, but not with enough certainty".to_owned()
                }
                ReviewReason::AlternateVersions => {
                    "the disc has more than one feature-length title".to_owned()
                }
                ReviewReason::LookupFailed { detail } => format!("the lookup failed ({detail})"),
                ReviewReason::KeyRefused => "TMDB refused the key".to_owned(),
                ReviewReason::DestinationExists { path } => {
                    format!("a file is already at {}", path.display())
                }
            };
            println!("Ripped, but needs review: {why}.");
            for file in files {
                println!("  {}", file.display());
            }
            println!("Details: {}", report.job_dir.join("job.json").display());
            if report.discdb.is_none() {
                println!(
                    "TheDiscDB was not asked; it may know this disc. Turn its lookup on with \
                     \"discdb\": true in the settings file (it sends TheDiscDB a fingerprint \
                     of the disc)."
                );
            }
            let log = report.job_dir.join(SCAN_LOG_FILE);
            if report.discdb.as_ref().is_some_and(|found| !found.used) && log.is_file() {
                println!(
                    "To add this disc to TheDiscDB ({}), give it MakeMKV's description:\n  {}",
                    DiscDb::CONTRIBUTE_URL,
                    log.display()
                );
            }
        }
    }
    if !report.also_on_disc.is_empty() {
        println!("Also on the disc, and not copied:");
        for item in &report.also_on_disc {
            println!("  {}", describe_disc_item(item));
        }
        println!("{}", how_to_copy(&report.also_on_disc));
    }
    if let Some(found) = &report.discdb {
        println!("{}", describe_discdb(found));
    }
    for failed in &report.failed_titles {
        println!(
            "Title {} could not be ripped and is missing. {}",
            failed.title,
            failed.in_full()
        );
    }
    if report.read_errors > 0 {
        println!(
            "The drive had trouble reading the disc {} time(s) while copying. Check that the result plays through.",
            report.read_errors
        );
    }
    if let Some(error) = &report.eject_error {
        println!("The tray did not open: {error}");
    }
}

/// One line on something a film's disc holds that was not copied.
fn describe_disc_item(item: &DiscItem) -> String {
    let what = match (item.kind, &item.group) {
        (DiscItemKind::Cut, _) => "another cut of the film".to_owned(),
        (DiscItemKind::Extra, Some(group)) => group.to_lowercase(),
        (DiscItemKind::Extra, None) => "bonus feature".to_owned(),
    };
    let mut line = format!("{}: {what}", item.name);
    if let Some(secs) = item.duration_secs {
        line.push_str(&format!(", {}", format_duration(secs)));
    }
    if let Some(bytes) = item.size_bytes {
        line.push_str(&format!(", {}", format_size(bytes)));
    }
    line
}

/// Which settings would have copied `items` with the film.
fn how_to_copy(items: &[DiscItem]) -> String {
    let has = |kind: DiscItemKind| items.iter().any(|item| item.kind == kind);
    let settings = match (has(DiscItemKind::Cut), has(DiscItemKind::Extra)) {
        (true, true) => {
            "\"other_cuts\": true (for the other cuts) or \"extras\": true (for the bonus features)"
        }
        (true, false) => "\"other_cuts\": true",
        (false, _) => "\"extras\": true",
    };
    format!(
        "To copy them, put {settings} in the settings file and put the disc back in: only \
         what is missing from the library is copied."
    )
}

/// One line on what TheDiscDB said about the disc.
fn describe_discdb(found: &DiscDbFinding) -> String {
    let Some(record) = &found.record else {
        return "TheDiscDB does not know this disc.".to_owned();
    };
    if found.used {
        return format!("Named by TheDiscDB: {}.", record.title);
    }
    let why = match &found.skipped {
        Some(DiscDbSkip::TitlesDiffer) => "its record is for a different pressing".to_owned(),
        Some(DiscDbSkip::TmdbDisagrees) => "TMDB does not agree with its record".to_owned(),
        Some(DiscDbSkip::SeveralFilms) => "its record lists several different films".to_owned(),
        Some(DiscDbSkip::SeveralSeasons) => "its record spans several seasons".to_owned(),
        Some(DiscDbSkip::LookupFailed { detail }) => format!("the lookup failed ({detail})"),
        Some(DiscDbSkip::TmdbRefused) => {
            "TMDB refused your key, so its record couldn't be checked".to_owned()
        }
        Some(DiscDbSkip::NoTmdbId | DiscDbSkip::NothingDescribed | DiscDbSkip::NotFilmOrSeries)
        | None => "its record does not say enough to file it".to_owned(),
    };
    format!("TheDiscDB knows this disc as {}, but {why}.", record.title)
}

fn explain_tv_doubt(doubt: TvDoubt) -> &'static str {
    match doubt {
        TvDoubt::NoSeries => "no series matched the disc's name",
        TvDoubt::SeriesUnclear => "more than one series fits the name",
        TvDoubt::SeasonUnknown => "the disc does not say which season it is",
        TvDoubt::StartUnknown => {
            "it is not the first disc and the earlier episodes are not in the library"
        }
        TvDoubt::PastEndOfSeason => "the season does not have that many episodes",
        TvDoubt::RuntimeMismatch => "an episode's length does not fit",
        TvDoubt::RuntimesUnknown => "no running times are listed to check the order against",
    }
}

/// Stop when `dir` is on a disk or network share that isn't connected, as
/// the app does before making or choosing a folder there.
fn refuse_if_not_connected(dir: &Path) -> Result<()> {
    match fsutil::reach(dir) {
        fsutil::Reach::NotConnected(volume) => bail!(
            "{} is on a disk or network share that isn't connected ({}); connect it and try again. Nothing was made.",
            dir.display(),
            volume.display()
        ),
        _ => Ok(()),
    }
}

fn library(cli: &Cli, mut settings: Settings, action: &LibraryCmd) -> Result<()> {
    match action {
        LibraryCmd::Init {
            movies,
            shows,
            server,
            staging,
        } => {
            if let Some(server) = server {
                settings.media_server = *server;
            }
            if let Some(dir) = movies {
                settings.movies_dir.clone_from(dir);
            }
            if let Some(dir) = shows {
                settings.shows_dir.clone_from(dir);
            }
            if let Some(dir) = staging {
                settings.staging_dir.clone_from(dir);
            }
            // Before anything is made: a folder made on a disk or share that
            // isn't connected would be on the system disk instead.
            for dir in [
                &settings.movies_dir,
                &settings.shows_dir,
                &settings.staging_dir,
            ] {
                refuse_if_not_connected(dir)?;
            }
            for dir in [&settings.movies_dir, &settings.shows_dir] {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("could not create {}", dir.display()))?;
                mark_library_root(dir)?;
            }
            std::fs::create_dir_all(&settings.staging_dir)
                .with_context(|| format!("could not create {}", settings.staging_dir.display()))?;

            let path = cli
                .settings
                .clone()
                .or_else(Settings::default_path)
                .ok_or_else(|| anyhow!("no settings location is available on this system"))?;
            // Keys given on the command line or in the environment are for this
            // run only; do not write them to disk unless they were already there.
            let on_disk = Settings::load(&path)?;
            settings.tmdb_credential = on_disk.tmdb_credential;
            settings.save(&path)?;
            println!("Library folders are ready:");
            print_library(&settings);
            println!("Saved to {}", path.display());
        }
        LibraryCmd::Show => print_library(&settings),
    }
    Ok(())
}

fn parse_media_server(value: &str) -> Result<MediaServer, String> {
    match value.trim().to_lowercase().as_str() {
        "jellyfin" => Ok(MediaServer::Jellyfin),
        "plex" => Ok(MediaServer::Plex),
        other => Err(format!("\"{other}\" is not jellyfin or plex")),
    }
}

/// How long `plex` waits for the sign-in to be approved in the browser.
const PLEX_SIGN_IN_WAIT: Duration = Duration::from_secs(300);

/// Sign in with Plex, choose a server and remember it, or forget it.
async fn plex(cli: &Cli, wanted: Option<&str>, sign_out: bool) -> Result<()> {
    let path = cli
        .settings
        .clone()
        .or_else(Settings::default_path)
        .ok_or_else(|| anyhow!("no settings location is available on this system"))?;
    // Straight from the file: keys given for this run only must not be saved.
    let mut settings = Settings::load(&path)?;
    if sign_out {
        settings.plex_url = None;
        settings.plex_token = None;
        settings.save(&path)?;
        println!("Plex server forgotten.");
        return Ok(());
    }
    let client_id = match settings
        .plex_client_id
        .clone()
        .filter(|id| !id.trim().is_empty())
    {
        Some(id) => id,
        None => {
            let id = outbound::new_plex_client_id();
            settings.plex_client_id = Some(id.clone());
            settings.save(&path)?;
            id
        }
    };
    let account = PlexAccount::new(&client_id)?;
    let pin = account.start().await?;
    println!("Open this page in a browser and sign in to Plex:\n");
    println!("  {}\n", account.sign_in_url(&pin));
    eprintln!("Waiting for you to finish there…");
    let started = std::time::Instant::now();
    let token = loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Some(token) = account.poll(pin.id).await? {
            break token;
        }
        if started.elapsed() > PLEX_SIGN_IN_WAIT {
            bail!("the sign-in was not finished in time; run this again");
        }
    };
    let servers = account.servers(&token).await?;
    let names = || {
        servers
            .iter()
            .map(|s| format!("\"{}\"", s.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let server = match (wanted, servers.as_slice()) {
        (_, []) => bail!("this Plex account has no Plex Media Server of its own"),
        (Some(name), _) => servers
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| anyhow!("no server called \"{name}\"; the account has {}", names()))?,
        (None, [only]) => only,
        (None, _) => bail!(
            "the account has several servers ({}); choose one with --server",
            names()
        ),
    };
    let (url, name) = server.reachable().await.ok_or_else(|| {
        anyhow!(
            "\"{}\" did not answer from this computer; check it is running",
            server.name
        )
    })?;
    settings.plex_url = Some(url.clone());
    settings.plex_token = Some(server.token.clone());
    settings.save(&path)?;
    println!("Connected to {name} at {url}.");
    println!("It will be asked to look for new files after each disc is filed.");
    if settings.media_server != MediaServer::Plex {
        println!(
            "Files are still named for {}. To name them for Plex, run \
             `rox-cli library init --server plex`.",
            settings.media_server.label()
        );
    }
    Ok(())
}

fn print_library(settings: &Settings) {
    println!("  Named for: {}", settings.media_server.label());
    let state = |dir: &Path| {
        if check_library_root(dir).is_ok() {
            "ready"
        } else if dir.is_dir() {
            "exists but is not marked as a library (run `library init`)"
        } else {
            "not reachable"
        }
    };
    println!(
        "  Movies:  {}  [{}]",
        settings.movies_dir.display(),
        state(&settings.movies_dir)
    );
    println!(
        "  Shows:   {}  [{}]",
        settings.shows_dir.display(),
        state(&settings.shows_dir)
    );
    println!(
        "  Staging: {}  [{}]",
        settings.staging_dir.display(),
        if settings.staging_dir.is_dir() {
            "ready"
        } else {
            "not created yet"
        }
    );
}

/// Scan a disc, showing progress while MakeMKV reads it.
async fn scan_disc(
    settings: &Settings,
    disc: u32,
    cancel: &CancellationToken,
    verbose: bool,
) -> Result<DiscScan> {
    let mut status = Status::new(verbose);
    status.note("Reading the disc (about a minute)");
    let scan = makemkv(settings)?
        .scan(&Source::Disc(disc), cancel, |event| status.event(event))
        .await;
    status.finish();
    Ok(scan?)
}

/// Live progress on stderr.
///
/// In a terminal it is one line that updates in place. When output is being
/// captured it is a plain line per step and per 10%, so logs stay readable.
struct Status {
    live: bool,
    verbose: bool,
    task: String,
    last_draw: Instant,
    last_tenth: u32,
    drawn: bool,
}

impl Status {
    fn new(verbose: bool) -> Self {
        Self {
            live: std::io::stderr().is_terminal(),
            verbose,
            task: String::new(),
            last_draw: Instant::now() - Duration::from_secs(1),
            last_tenth: 0,
            drawn: false,
        }
    }

    fn note(&mut self, text: &str) {
        self.clear();
        eprintln!("{text}...");
    }

    fn event(&mut self, event: ProgressEvent) {
        match event {
            ProgressEvent::CurrentTask(name) => {
                if name != self.task {
                    self.task = name;
                    self.last_tenth = 0;
                    if !self.live {
                        eprintln!("  {}", self.task);
                    }
                }
            }
            ProgressEvent::Progress { current, total } => {
                if self.live {
                    if self.last_draw.elapsed() >= Duration::from_millis(200) {
                        self.last_draw = Instant::now();
                        eprint!(
                            "\r\x1b[2K  {:<28} {:5.1}%   overall {:5.1}%",
                            self.task,
                            current * 100.0,
                            total * 100.0
                        );
                        let _ = std::io::stderr().flush();
                        self.drawn = true;
                    }
                } else {
                    let tenth = (current * 10.0) as u32;
                    if tenth > self.last_tenth && tenth < 10 {
                        self.last_tenth = tenth;
                        eprintln!("    {}%", tenth * 10);
                    }
                }
            }
            ProgressEvent::TotalTask { .. }
            | ProgressEvent::ReadError
            | ProgressEvent::NoProgress(_) => {}
            ProgressEvent::Message(message) => {
                if self.verbose {
                    self.clear();
                    eprintln!("  [{}] {}", message.code, message.text);
                }
            }
        }
    }

    fn clear(&mut self) {
        if self.drawn {
            eprint!("\r\x1b[2K");
            let _ = std::io::stderr().flush();
            self.drawn = false;
        }
    }

    fn finish(&mut self) {
        self.clear();
    }
}

/// The folder holding the settings file, where the legal acceptance is kept
/// too. The app uses the same one, so accepting in either counts for both.
fn config_dir(cli: &Cli) -> PathBuf {
    cli.settings
        .clone()
        .or_else(Settings::default_path)
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `rox-cli legal`: print the notice, and record acceptance with `--accept`.
fn legal_command(path: &Path, accept: bool) -> Result<()> {
    println!("{}", legal::NOTICE);
    if accept {
        legal::accept(path).context("Could not record that you accepted the notice")?;
        println!("Accepted for version {}.", legal::VERSION);
    } else if let Some(record) = legal::current_acceptance(path) {
        println!(
            "You have accepted this notice, with version {}.",
            record.version
        );
    } else {
        println!("Not yet accepted. To accept it: rox-cli legal --accept");
    }
    Ok(())
}

/// Nothing runs until the legal notice, as worded now, has been accepted. In a
/// terminal the notice is shown and must be accepted by typing; anywhere
/// else (a script) the command stops and says how to accept.
fn require_legal_acceptance(path: &Path) -> Result<()> {
    if legal::is_accepted(path) {
        return Ok(());
    }
    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    if !interactive {
        bail!(
            "The legal notice has not been accepted, or it has changed since you \
             accepted it. Read it with `rox-cli legal`, then accept it with \
             `rox-cli legal --accept`."
        );
    }
    let mut stderr = std::io::stderr();
    writeln!(stderr, "{}", legal::NOTICE)?;
    writeln!(
        stderr,
        "RoxTheRipper {} needs you to accept the notice above before it runs.",
        legal::VERSION
    )?;
    write!(
        stderr,
        "Type \"I accept\" to confirm you have read and accept it, or anything else to stop: "
    )?;
    stderr.flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if !answer.trim().eq_ignore_ascii_case("i accept") {
        bail!("Not accepted, so nothing was done.");
    }
    legal::accept(path).context("Could not record that you accepted the notice")?;
    writeln!(
        stderr,
        "Accepted. You will be asked again only if the notice changes.\n"
    )?;
    Ok(())
}

/// Settings from the file, with command-line flags and the environment on top.
fn load_settings(cli: &Cli) -> Result<Settings> {
    let mut settings = match cli.settings.clone().or_else(Settings::default_path) {
        Some(path) => Settings::load(&path)?,
        None => Settings::default(),
    };
    if let Some(path) = &cli.makemkvcon {
        settings.makemkvcon_path = Some(path.clone());
    }
    if let Some(secs) = cli.min_length {
        settings.min_length_secs = secs;
    }
    if let Some(language) = &cli.language {
        settings.language.clone_from(language);
    }
    if let Some(key) = cli
        .tmdb_key
        .clone()
        .or_else(|| std::env::var(TMDB_ENV).ok())
    {
        settings.tmdb_credential = Some(key);
    }
    Ok(settings)
}

fn makemkv(settings: &Settings) -> Result<MakeMkv> {
    let explicit = settings.makemkvcon_path.as_deref();
    let exe = platform::find_makemkvcon(explicit).ok_or_else(|| match explicit {
        Some(path) => anyhow!("makemkvcon was not found at {}", path.display()),
        None => anyhow!(
            "MakeMKV was not found. Install it from https://www.makemkv.com/download/ \
             or pass --makemkvcon <path>."
        ),
    })?;
    Ok(MakeMkv::new(exe).with_min_length(settings.min_length_secs))
}

fn tmdb(settings: &Settings) -> Result<Tmdb> {
    let Some(credential) = settings
        .tmdb_credential
        .as_deref()
        .filter(|c| !c.trim().is_empty())
    else {
        bail!(
            "A TMDB API key is needed. Create a free one at \
             https://www.themoviedb.org/settings/api, then pass --tmdb-key <key> \
             or set {TMDB_ENV}."
        );
    };
    Ok(Tmdb::new(credential, &settings.language)?)
}

fn parse_selection(title: &str) -> Result<TitleSelection> {
    if title.eq_ignore_ascii_case("all") {
        return Ok(TitleSelection::All);
    }
    let id = title
        .parse()
        .with_context(|| format!("--title must be a title id or `all`, not `{title}`"))?;
    Ok(TitleSelection::One(id))
}

/// Classify a scanned disc, look it up, and report where it would be filed.
async fn identify(scan: &DiscScan, tmdb: &Tmdb, settings: &Settings, json: bool) -> Result<()> {
    let classification = classify(&title_facts(scan));
    let label = best_label(scan.labels());

    let identification = match &classification.kind {
        DiscKind::Movie { main, .. } => {
            let title = scan.titles.iter().find(|t| t.id == *main);
            let evidence = MovieEvidence {
                label: &label,
                duration_secs: title.and_then(|t| t.duration_secs),
                frame_rate: title.and_then(|t| t.frame_rate()),
            };
            Some(identify_movie(tmdb, &evidence).await?)
        }
        _ => None,
    };
    let target = identification
        .as_ref()
        .and_then(MovieIdentification::best)
        .map(|best| {
            MovieName {
                title: &best.movie.title,
                year: best.movie.year,
                tmdb_id: best.movie.id,
                server: settings.media_server,
            }
            .file_path(&settings.movies_dir, None, "mkv")
        });

    if json {
        return print_json(&serde_json::json!({
            "label": label,
            "classification": classification,
            "identification": identification,
            "target": target,
        }));
    }

    println!(
        "Disc:  {} [{}]",
        scan.name.as_deref().unwrap_or("(unnamed)"),
        scan.volume_name.as_deref().unwrap_or("-")
    );
    print_classification(scan, &classification);
    if label.generic {
        println!("Label: says nothing about the content, so there is nothing to search for.");
    } else {
        println!("Search: \"{}\"", label.query);
    }
    let Some(identification) = identification else {
        println!("Result: needs review (only films are identified so far).");
        return Ok(());
    };
    if identification.candidates.is_empty() {
        println!("Result: no film found; needs review.");
        return Ok(());
    }
    println!("Candidates:");
    for candidate in &identification.candidates {
        println!(
            "  {:.2}  {}{}  tmdb {}  {}  {}",
            candidate.score,
            candidate.movie.title,
            candidate
                .movie
                .year
                .map_or(String::new(), |y| format!(" ({y})")),
            candidate.movie.id,
            candidate
                .runtime_mins
                .map_or("runtime unknown".into(), |m| format!("{m} min")),
            candidate
                .runtime_delta_mins
                .map_or(String::new(), |d| format!("(off by {d:.1} min)")),
        );
    }
    if identification.confident {
        println!("Result: confident match.");
    } else {
        println!("Result: not certain; needs review.");
    }
    if let Some(target) = target {
        println!("Would file as:\n  {}", target.display());
    }
    Ok(())
}

fn print_classification(scan: &DiscScan, classification: &Classification) {
    let length = |id: u32| -> String {
        scan.titles
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.duration_secs)
            .map_or("?".into(), format_duration)
    };
    match &classification.kind {
        DiscKind::Movie { main, alternates } => {
            println!("Kind:  film (title {main}, {})", length(*main));
            for id in alternates {
                println!("       also feature-length: title {id} ({})", length(*id));
            }
        }
        DiscKind::Tv {
            episodes, doubles, ..
        } => {
            println!("Kind:  TV, {} episode title(s)", episodes.len());
            for id in episodes {
                let double = if doubles.contains(id) {
                    "  (double length)"
                } else {
                    ""
                };
                println!("       title {id} ({}){double}", length(*id));
            }
        }
        DiscKind::Unknown => println!("Kind:  unclear"),
    }
    for (id, reason) in &classification.dropped {
        println!(
            "       set aside: title {id} ({}) as {reason:?}",
            length(*id)
        );
    }
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn print_drives(drives: &[Drive]) {
    if drives.is_empty() {
        println!("No optical drives found.");
        return;
    }
    for drive in drives {
        let disc = if drive.disc_name.is_empty() {
            "-"
        } else {
            &drive.disc_name
        };
        println!(
            "disc:{}  {:<12}  {:<24}  {}  {}",
            drive.index,
            format!("{:?}", drive.state),
            disc,
            drive.drive_name,
            drive.device.as_deref().unwrap_or("")
        );
    }
}

fn print_scan(scan: &DiscScan) {
    println!(
        "{}  [{}]  ({} title(s) of at least {}s)",
        scan.name.as_deref().unwrap_or("(unnamed disc)"),
        scan.volume_name.as_deref().unwrap_or("-"),
        scan.titles.len(),
        scan.min_length_secs
    );
    for title in &scan.titles {
        let audio: Vec<&str> = title
            .streams
            .iter()
            .filter(|s| s.kind.as_deref() == Some("Audio"))
            .filter_map(|s| s.lang_code.as_deref())
            .collect();
        println!(
            "  {:>2}  {:>8}  {:>9}  {:>2} ch  {:>6} fps  segs {:<12}  audio {}",
            title.id,
            title.duration_secs.map_or("?".into(), format_duration),
            title.size_bytes.map_or("?".into(), format_size),
            title.chapters.map_or("?".into(), |c| c.to_string()),
            title.frame_rate().map_or("?".into(), |r| r.to_string()),
            title.segments_map.as_deref().unwrap_or("-"),
            if audio.is_empty() {
                "-".to_owned()
            } else {
                audio.join(",")
            },
        );
    }
}

fn print_plan(plan: &OrganisePlan, libraries: Libraries<'_>, applying: bool) {
    const SECTIONS: &[(ProposalStatus, &str)] = &[
        (ProposalStatus::Ready, "READY TO FILE"),
        (ProposalStatus::NeedsChoice, "NEEDS A CHECK"),
        (ProposalStatus::Conflict, "ALREADY IN THE LIBRARY"),
        (ProposalStatus::Unmatched, "NOT IDENTIFIED"),
        (ProposalStatus::Unreadable, "UNREADABLE (never moved)"),
        (ProposalStatus::Skipped, "LEFT IN PLACE"),
    ];
    let relative = |path: &Path, base: &Path| -> String {
        path.strip_prefix(base)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    // Show a destination as "Movies/..." or "Shows/...".
    let destination = |target: &Path| -> String {
        if let Ok(rest) = target.strip_prefix(libraries.movies) {
            format!("Movies/{}", rest.display())
        } else if let Ok(rest) = target.strip_prefix(libraries.shows) {
            format!("Shows/{}", rest.display())
        } else {
            target.display().to_string()
        }
    };

    println!(
        "Scanned {}: {} video file(s)",
        plan.root.display(),
        plan.proposals.len()
    );
    for (status, heading) in SECTIONS {
        let rows: Vec<_> = plan
            .proposals
            .iter()
            .filter(|p| p.status == *status)
            .collect();
        if rows.is_empty() {
            continue;
        }
        println!("\n{heading} ({})", rows.len());
        for proposal in rows {
            println!("  {}", relative(&proposal.source, &plan.root));
            if let Some(target) = &proposal.target {
                let arrow = if *status == ProposalStatus::Ready {
                    "->"
                } else {
                    "best guess:"
                };
                println!("    {arrow} {}", destination(target));
            }
            if let Some(note) = &proposal.note {
                println!("    {note}");
            }
        }
    }
    let organised = plan.count(ProposalStatus::Organised);
    if organised > 0 {
        println!("\nALREADY ORGANISED ({organised}): left alone");
    }
    println!(
        "\nMovies: {}\nShows:  {}",
        libraries.movies.display(),
        libraries.shows.display()
    );
    if !applying {
        println!(
            "This was a preview: nothing was changed. Add --apply to file the rows marked ready."
        );
    }
}

fn print_applied(report: &ApplyReport) {
    let moved = report
        .files
        .iter()
        .filter(|f| f.result == Applied::Moved)
        .count();
    println!("\nFiled {moved} of {} file(s).", report.files.len());
    for file in &report.files {
        match &file.result {
            Applied::Moved => {}
            Applied::AlreadyInLibrary => println!(
                "  already in the library, left where it is: {}",
                file.source.display()
            ),
            Applied::Failed { reason } => {
                println!("  not moved: {}\n    {reason}", file.source.display());
            }
        }
    }
    if report.journal.is_some() {
        println!("To put everything back: rox-cli organise --undo");
    }
}

fn print_undo(results: &[(JournalEntry, UndoOutcome)]) {
    let restored = results
        .iter()
        .filter(|(_, outcome)| *outcome == UndoOutcome::Restored)
        .count();
    println!("Put back {restored} of {} file(s).", results.len());
    for (entry, outcome) in results {
        let why = match outcome {
            UndoOutcome::Restored => continue,
            UndoOutcome::Missing => "is no longer in the library".to_owned(),
            UndoOutcome::Changed => "has changed since it was filed".to_owned(),
            UndoOutcome::Blocked => format!(
                "cannot go back because something is now at {}",
                entry.from.display()
            ),
            UndoOutcome::Failed { reason } => reason.clone(),
        };
        println!("  left alone: {}\n    {why}", entry.to.display());
    }
}

/// Where undo journals are kept: beside the settings file.
fn journal_dir(cli: &Cli) -> Result<PathBuf> {
    let settings_path = cli
        .settings
        .clone()
        .or_else(Settings::default_path)
        .ok_or_else(|| anyhow!("no settings location is available on this system"))?;
    Ok(settings_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("journals"))
}

fn format_duration(secs: u32) -> String {
    format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn format_size(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GB {
        format!("{:.2} GB", bytes / GB)
    } else {
        format!("{:.0} MB", bytes / MB)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_makemkv_said_about_a_stalled_title_is_found_under_the_pipeline_error() {
        let stalled = rox_core::makemkv::Error::Stalled(
            Duration::from_secs(600),
            Some("during \"Saving\"".into()),
        );
        let error = anyhow::Error::new(rox_core::jobs::pipeline::PipelineError::Rip {
            title: 3,
            source: stalled,
        })
        .context("Could not rip the disc");
        assert_eq!(makemkv_said(&error).as_deref(), Some("during \"Saving\""));
        assert_eq!(makemkv_said(&anyhow!("something else")), None);
    }

    /// Where a disk that is not plugged in would be mounted.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn unplugged() -> &'static Path {
        if cfg!(target_os = "macos") {
            Path::new("/Volumes/rox-test-no-such-disk")
        } else {
            Path::new("/media/rox-test-no-such-user/no-such-disk")
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn library_init_makes_nothing_when_a_folder_is_on_a_disk_that_is_not_connected() {
        let dir = std::env::temp_dir().join(format!("rox-cli-init-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let films = unplugged().join("Films");
        let (shows, staging) = (dir.join("Shows"), dir.join("Staging"));
        let cli = Cli::try_parse_from([
            "rox-cli".as_ref(),
            "--settings".as_ref(),
            dir.join("settings.json").as_os_str(),
            "library".as_ref(),
            "init".as_ref(),
            "--movies".as_ref(),
            films.as_os_str(),
            "--shows".as_ref(),
            shows.as_os_str(),
            "--staging".as_ref(),
            staging.as_os_str(),
        ] as [&std::ffi::OsStr; 11])
        .unwrap();
        let Cmd::Library { action } = &cli.command else {
            panic!("not a library command");
        };

        let error = library(&cli, Settings::default(), action).unwrap_err();
        assert!(error.to_string().contains("isn't connected"), "{error}");
        assert!(!unplugged().exists());
        assert!(!shows.exists() && !staging.exists(), "nothing else is made");
        assert!(!dir.join("settings.json").exists(), "nothing is remembered");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn title_selection() {
        assert_eq!(parse_selection("all").unwrap(), TitleSelection::All);
        assert_eq!(parse_selection("ALL").unwrap(), TitleSelection::All);
        assert_eq!(parse_selection("3").unwrap(), TitleSelection::One(3));
        assert!(parse_selection("three").is_err());
    }

    #[test]
    fn formatting() {
        assert_eq!(format_duration(5587), "1:33:07");
        assert_eq!(format_duration(59), "0:00:59");
        assert_eq!(format_size(5 * 1024 * 1024 * 1024), "5.00 GB");
        assert_eq!(format_size(10 * 1024 * 1024), "10 MB");
    }

    #[test]
    fn what_else_a_disc_holds_is_listed_with_how_to_copy_it() {
        let item = |kind, name: &str, group: Option<&str>, secs, bytes| DiscItem {
            title_id: 1,
            kind,
            name: name.to_owned(),
            group: group.map(str::to_owned),
            duration_secs: secs,
            size_bytes: bytes,
            target: PathBuf::from("/m/x.mkv"),
            state: rox_core::jobs::DiscItemState::Offered,
        };
        let cut = item(
            DiscItemKind::Cut,
            "Director's Cut",
            None,
            Some(6949),
            Some(30 * 1024 * 1024 * 1024),
        );
        let scene = item(
            DiscItemKind::Extra,
            "Daniel's Office",
            Some("Deleted scene"),
            Some(180),
            None,
        );
        let unnamed = item(DiscItemKind::Extra, "Extra 1", None, None, None);
        assert_eq!(
            describe_disc_item(&cut),
            "Director's Cut: another cut of the film, 1:55:49, 30.00 GB"
        );
        assert_eq!(
            describe_disc_item(&scene),
            "Daniel's Office: deleted scene, 0:03:00"
        );
        assert_eq!(describe_disc_item(&unnamed), "Extra 1: bonus feature");

        let hint = how_to_copy(&[cut.clone(), scene.clone()]);
        assert!(hint.contains("\"other_cuts\": true") && hint.contains("\"extras\": true"));
        let hint = how_to_copy(&[cut]);
        assert!(hint.contains("\"other_cuts\": true") && !hint.contains("extras"));
        let hint = how_to_copy(&[scene, unnamed]);
        assert!(hint.contains("\"extras\": true") && !hint.contains("other_cuts"));
    }

    #[test]
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }

    #[test]
    fn missing_tmdb_key_explains_how_to_get_one() {
        let settings = Settings {
            tmdb_credential: None,
            ..Settings::default()
        };
        let message = tmdb(&settings).err().unwrap().to_string();
        assert!(message.contains("themoviedb.org"));
        assert!(message.contains(TMDB_ENV));
    }
}
