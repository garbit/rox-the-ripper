//! The desktop shell: a window, and the commands it can send.
//!
//! All behaviour lives in `rox-core`. This crate starts the engine, forwards
//! its events to the window, and turns each command from the window into one
//! call on the engine.

mod updates;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rox_core::identify::forgiving::{FoundFilm, forgiving_search, search_films};
use rox_core::identify::opensubtitles::Allowance;
use rox_core::identify::{
    ListedFit, MetadataError, NumberedTitle, Season, SeriesSummary, TvMetadata, check_numbering,
};
use rox_core::jobs::{
    AppPaths, Engine, EpisodeAnswer, Event, FiledEpisode, Host, IfFiled, IfFilmFiled, InTheWay,
    JoinOffer, LibrariesReached, LookedUpAgain, MovieChoice, Notice, NoticeKind, OnTheBox, Options,
    Preflight, ShowsSuggestion, Snapshot, SystemHost, ignore_dvd_autoplay, preflight,
};
use rox_core::legal;
use rox_core::library::catalogue::{
    self, Catalogue, DetailsCache, SeasonGaps, fetch_details, missing_details, scan_catalogue,
    shows_gaps,
};
use rox_core::library::refile::{self, RefileReport};
use rox_core::library::{Journal, MovieName, SeriesName};
use rox_core::makemkv::install::{self, InstallStep};
use rox_core::media::probe;
use rox_core::organise::{
    Applied, ApplyReport, Correction, Libraries, OrganisePlan, Proposal, ProposalStatus,
    apply_plan, correct, plan_folder_with, undo_last_and_refresh,
};
use rox_core::outbound::{self, Jellyfin, Plex, PlexAccount, send_webhook};
use rox_core::platform::{DiscLabel, EjectError, OpticalDrive};
use rox_core::settings::Settings;
use rox_core::source::scan_folder_with;
use serde::Serialize;
use tauri::async_runtime::JoinHandle;
use tauri::ipc::Channel;
use tauri::menu::{Menu, MenuItem, MenuItemKind};
use tauri::{AppHandle, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::broadcast::error::RecvError;

/// Development: keep settings and the job list in this folder, not the user's.
const ENV_CONFIG_DIR: &str = "ROX_CONFIG_DIR";
/// Development: MakeMKV's own settings file, or `none` to leave it alone.
const ENV_MAKEMKV_SETTINGS: &str = "ROX_MAKEMKV_SETTINGS_FILE";
/// Development: when set, never open the real drive tray.
const ENV_NO_TRAY: &str = "ROX_NO_TRAY";

/// How long to wait at exit for a running `makemkvcon` to be stopped.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

/// The real world, except that the tray can be disconnected for development
/// so a trial run never ejects a disc somebody else is ripping.
#[derive(Clone, Copy)]
struct AppHost {
    tray: bool,
}

impl Host for AppHost {
    type Meta = <SystemHost as Host>::Meta;
    type Discs = <SystemHost as Host>::Discs;

    fn metadata(&self, settings: &Settings) -> Result<Self::Meta, MetadataError> {
        SystemHost.metadata(settings)
    }

    fn discdb(&self, settings: &Settings) -> Option<Self::Discs> {
        SystemHost.discdb(settings)
    }

    async fn eject(&self, device: Option<&str>) -> Result<(), EjectError> {
        if self.tray {
            SystemHost.eject(device).await
        } else {
            Ok(())
        }
    }

    async fn optical_view(&self) -> Option<String> {
        SystemHost.optical_view().await
    }

    // Without these the engine cannot follow the system's own records of
    // the drives, and every disc waits for a MakeMKV drive listing.
    async fn optical_drives(&self) -> Option<Vec<OpticalDrive>> {
        SystemHost.optical_drives().await
    }

    async fn disc_label(&self, device: &str) -> DiscLabel {
        SystemHost.disc_label(device).await
    }

    fn disc_present(&self, device: &str) -> Option<bool> {
        SystemHost.disc_present(device)
    }

    async fn screen_locked(&self) -> bool {
        SystemHost.screen_locked().await
    }
}

struct App {
    engine: Engine,
    host: AppHost,
    /// The folder preview last shown, kept so "file these" acts on exactly
    /// what was on screen.
    plan: Mutex<Option<OrganisePlan>>,
    /// Set to stop a folder being read for a preview.
    organise_stop: Arc<AtomicBool>,
    /// Organise moves (and undos) under way, which quitting and updating
    /// wait for like a rip.
    organising: Organising,
    /// The engine's loops, joined at exit.
    running: Mutex<Option<JoinHandle<()>>>,
    /// The "a disc is being ripped" question is on screen.
    asking_to_quit: AtomicBool,
    /// Where the acceptance of the legal notice is recorded.
    legal_path: PathBuf,
    /// The library as last read for the window, so filling in posters does
    /// not read (and probe) every video again for each batch.
    catalogue: Mutex<Option<Catalogue>>,
    /// Library ids TMDB has nothing under, not asked about again this session.
    unfindable: Mutex<std::collections::BTreeSet<String>>,
    /// One poster fill at a time: each reads, adds to and saves the cache.
    filling: tokio::sync::Mutex<()>,
    /// One read of the library at a time: reads piling up on a network
    /// share slow each other, and a rip that is waiting on the share.
    reading: tokio::sync::Mutex<()>,
    /// How many reads of the library have begun.
    reads_begun: AtomicU64,
    /// Newer versions of the app, and installing one.
    updates: updates::Updates,
    /// Seasons' episode listings fetched for Needs review this session, by
    /// series, season and language, so renumbering a disc asks TMDB once.
    seasons: Mutex<HashMap<(u64, u32, String), Season>>,
}

/// A kind of move of files in or out of the library that is not a rip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LibraryMove {
    /// Organise moving a folder's files into the library.
    Organise,
    /// Undoing an Organise, moving files back to where they were.
    Undo,
    /// "Wrong film? Change it": a film or show renamed in the library.
    Refile,
}

impl LibraryMove {
    /// In the order quitting asks about them when more than one is under way.
    const ALL: [LibraryMove; 3] = [
        LibraryMove::Organise,
        LibraryMove::Undo,
        LibraryMove::Refile,
    ];
}

/// Counts the library moves under way, of each kind. Each holds an
/// [`OrganisingNow`] for as long as it moves files, so the count falls even
/// if it panics.
#[derive(Clone, Default)]
struct Organising(Arc<[AtomicUsize; 3]>);

impl Organising {
    fn start(&self, kind: LibraryMove) -> OrganisingNow {
        self.0[kind as usize].fetch_add(1, Ordering::SeqCst);
        OrganisingNow(self.0.clone(), kind)
    }

    /// The move under way, if any; the first of [`LibraryMove::ALL`] when
    /// there are several.
    fn under_way(&self) -> Option<LibraryMove> {
        LibraryMove::ALL
            .into_iter()
            .find(|kind| self.0[*kind as usize].load(Ordering::SeqCst) > 0)
    }

    /// Whether files are being moved by Organise, put back by undoing it,
    /// or renamed by changing a film or show.
    fn is_running(&self) -> bool {
        self.under_way().is_some()
    }
}

/// One library move under way; dropping it says it has finished.
struct OrganisingNow(Arc<[AtomicUsize; 3]>, LibraryMove);

impl Drop for OrganisingNow {
    fn drop(&mut self) {
        self.0[self.1 as usize].fetch_sub(1, Ordering::SeqCst);
    }
}

impl App {
    /// Whether an Organise move, undoing one, or changing a film or show
    /// is moving files now.
    fn is_organising(&self) -> bool {
        self.organising.is_running()
    }

    /// What to ask before quitting now, if anything: every route to quit
    /// (the app's own Quit, the Dock, the app switcher, logging out) asks this.
    fn quit_question(&self) -> Option<(&'static str, &'static str, &'static str)> {
        quit_question(
            self.engine.is_busy(),
            // A paused rip waits for a person, and carries on where it was
            // after a restart.
            self.engine.is_filing_unheld(),
            self.organising.under_way(),
        )
    }
}

impl App {
    /// Details still to look up, or due to be looked up again, leaving out
    /// ids TMDB does not know.
    fn missing(&self, catalogue: &Catalogue, cache: &DetailsCache) -> Vec<String> {
        let unfindable = self
            .unfindable
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        missing_details(catalogue, cache, updates::unix_now())
            .into_iter()
            .filter(|key| !unfindable.contains(key))
            .collect()
    }
}

impl App {
    /// Start the engine's loops (drive watching, ripping), once. Only after
    /// the legal notice has been accepted.
    fn start_engine(&self) {
        let Ok(mut slot) = self.running.lock() else {
            return;
        };
        if slot.is_none() {
            let engine = self.engine.clone();
            let host = self.host;
            *slot = Some(tauri::async_runtime::spawn(async move {
                engine.run(host).await
            }));
        }
    }
}

/// The legal notice and whether it has been accepted, as worded now: an
/// update that keeps the wording does not ask again.
#[derive(Serialize)]
struct LegalStatus {
    accepted: bool,
    /// When this notice was accepted, in seconds since 1970.
    accepted_at: Option<u64>,
    /// The version that was installed when it was accepted, which may be
    /// older than this one: an update that keeps the wording does not ask again.
    accepted_version: Option<String>,
    /// A notice was accepted before, but its wording has changed since.
    notice_changed: bool,
    version: &'static str,
    notice: &'static str,
}

/// The file listing the licences of the open-source components, when this
/// build came with one: `scripts/release/build.sh` puts it among the app's
/// resources, and a development build has none.
#[tauri::command]
fn licences_file(handle: AppHandle) -> Option<PathBuf> {
    handle
        .path()
        .resolve(
            "THIRD-PARTY-LICENSES.txt",
            tauri::path::BaseDirectory::Resource,
        )
        .ok()
        .filter(|path| path.is_file())
}

#[tauri::command]
fn legal_status(app: State<'_, App>) -> LegalStatus {
    let record = legal::current_acceptance(&app.legal_path);
    let accepted = record.is_some();
    if !accepted {
        eprintln!("rox: legal notice shown; waiting for it to be accepted");
    }
    LegalStatus {
        accepted,
        accepted_at: record.as_ref().map(|record| record.accepted_at),
        accepted_version: record.map(|record| record.version),
        notice_changed: !accepted && legal::notice_changed(&app.legal_path),
        version: legal::VERSION,
        notice: legal::NOTICE,
    }
}

/// The user ticked the box and accepted the notice: record it, then start.
#[tauri::command]
fn accept_legal(app: State<'_, App>) -> CommandResult<()> {
    legal::accept(&app.legal_path).map_err(text)?;
    eprintln!("rox: legal notice accepted for version {}", legal::VERSION);
    app.start_engine();
    Ok(())
}

/// The user declined the legal notice. Nothing has started, so just leave.
#[tauri::command]
fn decline_legal(handle: AppHandle, app: State<'_, App>) {
    if !legal::is_accepted(&app.legal_path) {
        handle.exit(0);
    }
}

/// Menu id of the app's own Quit item, which asks first during a rip.
const QUIT: &str = "quit";

/// Quit, unless a disc is being read, a rip is on its way into the library,
/// or files are being moved in or out of it: then ask first. Quitting stops
/// a rip, which has to start again from the disc; it stops a move too, which
/// starts again from the rip.
fn quit_when_sure(app: &AppHandle) {
    let state = app.state::<App>();
    let Some((title, message, stay)) = state.quit_question() else {
        app.exit(0);
        return;
    };
    if state.asking_to_quit.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
    let handle = app.clone();
    app.dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Stop and quit".to_owned(),
            stay.to_owned(),
        ))
        .show(move |stop| {
            handle
                .state::<App>()
                .asking_to_quit
                .store(false, Ordering::SeqCst);
            if stop {
                handle.exit(0);
            }
        });
}

/// What to ask before quitting, as title, message and the button that stays;
/// `None` when nothing is under way and the app can just quit. A rip is the
/// costliest to stop, so it is asked about first.
fn quit_question(
    ripping: bool,
    filing: bool,
    organising: Option<LibraryMove>,
) -> Option<(&'static str, &'static str, &'static str)> {
    if ripping {
        Some((
            "A disc is being ripped",
            "Quitting stops the rip and deletes what has been copied so far. \
             The disc is ripped again from the start next time.",
            "Keep ripping",
        ))
    } else if filing {
        Some((
            "A rip is being filed",
            "It is part-way into the library. Quitting stops that; the rip is kept, \
             and is filed from the start when RoxTheRipper is next opened.",
            "Keep filing",
        ))
    } else {
        organising.map(|kind| match kind {
            LibraryMove::Organise => (
                "A folder is being organised",
                "Files are being moved into the library. Quitting stops that part-way \
                 through a file: the files moved so far stay in the library, and that \
                 file and the rest stay where they were, to organise again.",
                "Keep organising",
            ),
            LibraryMove::Undo => (
                "An organise is being undone",
                "Files are being moved out of the library, back to where they were. \
                 Quitting stops that part-way through a file: the files moved back so \
                 far stay where they were, and that file and the rest stay in the \
                 library, so you can undo again.",
                "Keep undoing",
            ),
            LibraryMove::Refile => (
                "A film or show is being changed",
                "Its files are being renamed in the library. Quitting stops that \
                 part-way through a file: the files renamed so far keep their new \
                 names, and that file and the rest keep their old ones, so you can \
                 change it again.",
                "Keep changing it",
            ),
        })
    }
}

/// The standard menus, with Quit replaced by one that asks during a rip
/// (macOS quits at once from the standard item, with no chance to ask).
fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::default(app)?;
    if let Some(MenuItemKind::Submenu(app_menu)) = menu.items()?.into_iter().next() {
        let mut replaced = false;
        for item in app_menu.items()? {
            if let MenuItemKind::Predefined(predefined) = &item
                && predefined.text()?.starts_with("Quit")
            {
                app_menu.remove(predefined)?;
                replaced = true;
            }
        }
        if replaced {
            let name = &app.package_info().name;
            app_menu.append(&MenuItem::with_id(
                app,
                QUIT,
                format!("Quit {name}"),
                true,
                Some("CmdOrCtrl+Q"),
            )?)?;
        }
    }
    Ok(menu)
}

type CommandResult<T> = Result<T, String>;

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[tauri::command]
fn subscribe(app: State<'_, App>, channel: Channel<Event>) -> Snapshot {
    eprintln!("rox: window connected");
    let (snapshot, mut events) = app.engine.subscribe();
    let engine = app.engine.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let sent = match events.recv().await {
                Ok(event) => channel.send(event).is_ok(),
                // The window fell behind and events were dropped. Send
                // everything again; each event replaces what the window holds.
                Err(RecvError::Lagged(_)) => {
                    let now = engine.snapshot();
                    channel.send(Event::Status(now.status)).is_ok()
                        && now
                            .jobs
                            .into_iter()
                            .all(|job| channel.send(Event::Job(Box::new(job))).is_ok())
                }
                Err(RecvError::Closed) => false,
            };
            if !sent {
                break;
            }
        }
    });
    snapshot
}

/// This build's version, with a release candidate's suffix.
#[tauri::command]
fn app_version() -> &'static str {
    updates::current_version()
}

/// Where updating has got to now, and every change from now on.
#[tauri::command]
fn subscribe_updates(
    app: State<'_, App>,
    channel: Channel<updates::UpdateStatus>,
) -> updates::UpdateStatus {
    app.updates.subscribe(channel)
}

/// Look for a newer version now, because a person asked.
#[tauri::command]
async fn check_for_updates(handle: AppHandle) {
    updates::check(&handle, true).await;
}

/// Download and install the update found, once no disc is being ripped.
/// Returns at once: progress arrives through `subscribe_updates`.
#[tauri::command]
fn install_update(handle: AppHandle) {
    tauri::async_runtime::spawn(async move { updates::install(&handle).await });
}

/// Stop waiting for a rip to finish before updating.
#[tauri::command]
fn cancel_update(handle: AppHandle) {
    updates::cancel(&handle);
}

/// Something went wrong in the window's own code. Put it in the app's log,
/// which is the only place anyone will see it.
#[tauri::command]
fn report_window_error(message: String) {
    let message: String = message.chars().take(2000).collect();
    eprintln!("rox: window error: {message}");
}

#[tauri::command]
fn get_settings(app: State<'_, App>) -> Settings {
    app.engine.settings()
}

/// Change some settings: `patch` holds only the fields to change, merged
/// into the settings as they are now, one change at a time with every other
/// writer of them. The window never sends back a whole
/// copy, which could be stale: the app may have changed a setting itself
/// (MakeMKV's location after installing it), or two quick edits could each
/// undo the other.
#[tauri::command]
fn patch_settings(
    app: State<'_, App>,
    patch: serde_json::Map<String, serde_json::Value>,
) -> CommandResult<Settings> {
    let mut bad = None;
    let saved = app
        .engine
        .change_settings(|settings| {
            let merged = serde_json::to_value(&*settings).map(|mut merged| {
                if let Some(fields) = merged.as_object_mut() {
                    fields.extend(patch);
                }
                merged
            });
            match merged.and_then(serde_json::from_value::<Settings>) {
                Ok(patched) => *settings = patched,
                Err(error) => bad = Some(text(error)),
            }
        })
        .map_err(text);
    // A patch that does not make sense changes nothing (the settings were
    // saved as they were).
    match bad {
        Some(error) => Err(error),
        None => saved,
    }
}

#[tauri::command(rename = "preflight")]
async fn run_preflight(app: State<'_, App>) -> CommandResult<Preflight> {
    let settings = app.engine.settings();
    // Touches the disk and, on macOS, runs `defaults`.
    tauri::async_runtime::spawn_blocking(move || preflight(&settings))
        .await
        .map_err(text)
}

#[tauri::command]
async fn test_tmdb(app: State<'_, App>, credential: String) -> CommandResult<()> {
    // Asked through the engine, so the key saved being refused says so
    // everywhere, and its being accepted looks up again what it was refused
    // for. Another key accepted counts as accepted once it is saved.
    app.engine
        .check_tmdb_key(&app.host, &credential)
        .await
        .map_err(text)
}

/// Check a Jellyfin address and API key. Returns the server's name.
#[tauri::command]
async fn test_jellyfin(url: String, api_key: String) -> CommandResult<String> {
    let server = Jellyfin::new(&url, &api_key).map_err(text)?;
    server.check().await.map_err(text)
}

/// Check a Plex server's address and token. Returns the server's name.
#[tauri::command]
async fn test_plex(url: String, token: String) -> CommandResult<String> {
    let server = Plex::new(&url, &token).map_err(text)?;
    server.check().await.map_err(text)
}

/// A sign-in with Plex that has been started.
#[derive(Serialize)]
struct PlexSignIn {
    /// What to ask `plex_sign_in_result` about.
    pin_id: u64,
    /// The page on plex.tv where the user approves it.
    url: String,
}

/// One of the account's servers, as offered to the user to choose from.
#[derive(Serialize)]
struct PlexChoice {
    name: String,
    /// The address it answered on; `None` when it could not be reached
    /// from this computer.
    url: Option<String>,
    token: String,
}

/// The app's account with Plex's sign-in service, under the name this copy
/// of the app gives itself, which is made and saved the first time.
fn plex_account(app: &App) -> CommandResult<PlexAccount> {
    let usable = |id: &Option<String>| id.clone().filter(|id| !id.trim().is_empty());
    let client_id = match usable(&app.engine.settings().plex_client_id) {
        Some(id) => id,
        None => {
            // Kept if another sign-in saved one first.
            let saved = app
                .engine
                .change_settings(|settings| {
                    if usable(&settings.plex_client_id).is_none() {
                        settings.plex_client_id = Some(outbound::new_plex_client_id());
                    }
                })
                .map_err(text)?;
            usable(&saved.plex_client_id).ok_or("No name for this app with Plex")?
        }
    };
    PlexAccount::new(&client_id).map_err(text)
}

/// Start signing in with Plex. The window opens the page it is given, then
/// asks `plex_sign_in_result` until the user has finished there.
#[tauri::command]
async fn plex_sign_in(app: State<'_, App>) -> CommandResult<PlexSignIn> {
    let account = plex_account(&app)?;
    let pin = account.start().await.map_err(text)?;
    Ok(PlexSignIn {
        pin_id: pin.id,
        url: account.sign_in_url(&pin),
    })
}

/// `None` until the user has approved the sign-in; then the account's own
/// servers, each with the address it answers on from here. The account's
/// token is used for this and not kept: only the chosen server's is saved.
#[tauri::command]
async fn plex_sign_in_result(
    app: State<'_, App>,
    pin_id: u64,
) -> CommandResult<Option<Vec<PlexChoice>>> {
    let account = plex_account(&app)?;
    let Some(token) = account.poll(pin_id).await.map_err(text)? else {
        return Ok(None);
    };
    let mut choices = Vec::new();
    for server in account.servers(&token).await.map_err(text)? {
        let reached = server.reachable().await;
        choices.push(PlexChoice {
            name: reached
                .as_ref()
                .map(|(_, name)| name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or(server.name),
            url: reached.map(|(url, _)| url),
            token: server.token,
        });
    }
    Ok(Some(choices))
}

/// Send a sample notification to a webhook address.
#[tauri::command]
async fn test_webhook(url: String) -> CommandResult<()> {
    let notice = Notice {
        kind: NoticeKind::Done,
        title: "RoxTheRipper test".to_owned(),
        body: "Your webhook works. You'll hear from RoxTheRipper when a disc is done.".to_owned(),
        job_id: None,
    };
    send_webhook(&url, &notice).await.map_err(text)
}

// Commands that touch the library run off the window's thread: a network
// share that is slow to answer (waking from sleep, say) would otherwise
// freeze the window until it does.

#[tauri::command]
async fn use_movies_folder(
    app: State<'_, App>,
    path: PathBuf,
    create: bool,
) -> CommandResult<Settings> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.use_movies_folder(&path, create))
        .await
        .map_err(text)?
        .map_err(text)
}

/// Use the MakeMKV at `path` (MakeMKV.app, or makemkvcon itself), or, with
/// none, whichever copy is found in the usual places.
#[tauri::command]
async fn use_makemkv(app: State<'_, App>, path: Option<PathBuf>) -> CommandResult<Settings> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.use_makemkv(path.as_deref()))
        .await
        .map_err(text)?
        .map_err(text)
}

/// A TV shows folder to offer beside the films folder `path`. Makes nothing.
#[tauri::command]
async fn suggest_shows_folder(
    app: State<'_, App>,
    path: PathBuf,
) -> CommandResult<Option<ShowsSuggestion>> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.suggest_shows_folder(&path))
        .await
        .map_err(text)
}

#[tauri::command]
async fn use_shows_folder(
    app: State<'_, App>,
    path: PathBuf,
    create: bool,
) -> CommandResult<Settings> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.use_shows_folder(&path, create))
        .await
        .map_err(text)?
        .map_err(text)
}

#[tauri::command]
async fn disable_autoplay() -> CommandResult<()> {
    tauri::async_runtime::spawn_blocking(ignore_dvd_autoplay)
        .await
        .map_err(text)?
        .map_err(text)
}

#[tauri::command]
fn set_paused(app: State<'_, App>, paused: bool) {
    app.engine.set_paused(paused);
}

/// Stop the rip of job `job_id`, or every rip.
#[tauri::command]
fn cancel_rip(app: State<'_, App>, job_id: Option<String>) {
    app.engine.cancel_rip(job_id.as_deref());
}

/// Stop the rip of TV disc `job_id`, keeping the episodes already copied.
#[tauri::command]
fn stop_and_keep(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.stop_and_keep(&job_id).map_err(text)
}

/// Open drive number `drive`'s tray, or the one the status is about.
#[tauri::command]
async fn open_tray(app: State<'_, App>, drive: Option<u32>) -> CommandResult<()> {
    app.engine.open_tray(&app.host, drive).await.map_err(text)
}

/// Show `path` in the system's file manager.
///
/// On a Mac this asks Finder through `open -R` rather than the opener
/// plugin: the plugin calls AppKit from a background thread, and when AppKit
/// objected (a film on a network share, 2026-11-19) the whole app was
/// aborted in the middle of a rip.
#[tauri::command]
async fn reveal(path: PathBuf) -> CommandResult<()> {
    #[cfg(target_os = "macos")]
    {
        let shown = path.clone();
        let status = tauri::async_runtime::spawn_blocking(move || {
            std::process::Command::new("/usr/bin/open")
                .arg("-R")
                .arg(&shown)
                .status()
        })
        .await
        .map_err(text)?
        .map_err(text)?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("Finder could not show {}", path.display()))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        tauri::async_runtime::spawn_blocking(move || tauri_plugin_opener::reveal_item_in_dir(path))
            .await
            .map_err(text)?
            .map_err(text)
    }
}

/// Rip the disc in drive number `drive` again, or in every drive.
#[tauri::command]
fn rip_again(app: State<'_, App>, drive: Option<u32>) {
    app.engine.rip_again(drive);
}

#[tauri::command]
fn check_again(app: State<'_, App>) {
    app.engine.check_again();
}

#[tauri::command]
async fn resolve_review(
    app: State<'_, App>,
    job_id: String,
    title_id: u32,
    choice: MovieChoice,
) -> CommandResult<()> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.resolve_review(&job_id, title_id, choice))
        .await
        .map_err(text)?
        .map_err(text)
}

/// File a rip in review as the episodes a person says its titles are.
#[tauri::command]
async fn resolve_review_tv(
    app: State<'_, App>,
    job_id: String,
    series_id: u64,
    season: u32,
    episodes: Vec<EpisodeAnswer>,
    if_filed: Option<IfFiled>,
) -> CommandResult<()> {
    app.engine
        .resolve_review_tv(&app.host, &job_id, series_id, season, &episodes, if_filed)
        .await
        .map_err(text)
}

/// Which of the episodes a rip's titles are said to be the library has
/// already, asked before filing so a person can say what to do with them.
#[tauri::command]
async fn episodes_already_filed(
    app: State<'_, App>,
    series_id: u64,
    season: u32,
    episodes: Vec<EpisodeAnswer>,
) -> CommandResult<Vec<FiledEpisode>> {
    app.engine
        .episodes_already_filed(&app.host, series_id, season, &episodes)
        .await
        .map_err(text)
}

/// Record the season and disc number read off a TV disc; true if a disc
/// waiting in review could be filed with it.
#[tauri::command]
async fn say_what_the_box_says(
    app: State<'_, App>,
    job_id: String,
    said: OnTheBox,
) -> CommandResult<bool> {
    app.engine
        .say_what_the_box_says(&app.host, &job_id, said)
        .await
        .map_err(text)
}

/// Work out a TV disc's episodes from what is said in them, and file it.
/// Only run when a person asks. Takes a while.
#[tauri::command]
async fn place_by_subtitles(
    app: State<'_, App>,
    job_id: String,
    series_id: Option<u64>,
    season: Option<u32>,
) -> CommandResult<(u32, u32, u32)> {
    app.engine
        .place_by_subtitles(&app.host, &job_id, series_id, season)
        .await
        .map_err(text)
}

/// What is left of today's subtitle downloads, as last heard; nothing when
/// that isn't known.
#[tauri::command]
fn subtitle_allowance(app: State<'_, App>) -> Option<Allowance> {
    app.engine.subtitle_allowance()
}

/// Sign in to the subtitle service to check the account in the settings.
#[tauri::command]
async fn check_subtitle_account(app: State<'_, App>) -> CommandResult<Option<Allowance>> {
    app.engine
        .check_subtitle_account(&app.host)
        .await
        .map_err(text)
}

/// The copy of a film already in the library that a rip of that film is
/// held behind, and the rip, for a person to choose between.
#[tauri::command]
async fn in_the_way(app: State<'_, App>, job_id: String) -> CommandResult<Option<InTheWay>> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.in_the_way(&job_id))
        .await
        .map_err(text)
}

/// Replace the library's copy of a film with this rip of it, or keep both.
#[tauri::command]
fn set_if_filed(
    app: State<'_, App>,
    job_id: String,
    how: Option<IfFilmFiled>,
) -> CommandResult<()> {
    app.engine.set_if_filed(&job_id, how).map_err(text)
}

/// Rip a disc that was passed over because its film is already filed.
#[tauri::command]
fn rip_anyway(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.rip_anyway(&job_id).map_err(text)
}

/// What joining a rip in review onto the film in its way would involve.
#[tauri::command]
async fn join_offer(app: State<'_, App>, job_id: String) -> CommandResult<Option<JoinOffer>> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.join_offer(&job_id))
        .await
        .map_err(text)
}

/// Join a rip in review onto the end of the film already filed under its
/// name. Takes minutes.
#[tauri::command]
async fn join_part(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.join_part(&job_id))
        .await
        .map_err(text)?
        .map_err(text)
}

/// Keep a film rip in staging, named, until its next disc is joined on.
#[tauri::command]
async fn hold_for_next_disc(
    app: State<'_, App>,
    job_id: String,
    title_id: u32,
    choice: MovieChoice,
) -> CommandResult<()> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.hold_for_next_disc(&job_id, title_id, choice)
    })
    .await
    .map_err(text)?
    .map_err(text)
}

/// Whether the tool that joins discs is installed.
#[tauri::command]
fn can_join(app: State<'_, App>) -> bool {
    app.engine.can_join()
}

/// Join a rip in review onto a film waiting in staging for its next disc.
#[tauri::command]
async fn join_held(
    app: State<'_, App>,
    job_id: String,
    title_id: u32,
    held_id: String,
    file_now: bool,
) -> CommandResult<()> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        engine.join_held(&job_id, title_id, &held_id, file_now)
    })
    .await
    .map_err(text)?
    .map_err(text)
}

/// Look a disc in review up again; true if it could now be filed.
#[tauri::command]
async fn identify_again(app: State<'_, App>, job_id: String) -> CommandResult<bool> {
    app.engine
        .identify_again(&app.host, &job_id)
        .await
        .map_err(text)
}

/// Look up again every rip TMDB could not be asked about, filing each that
/// is now certain.
#[tauri::command]
async fn identify_all_again(app: State<'_, App>) -> CommandResult<LookedUpAgain> {
    app.engine.identify_all_again(&app.host).await.map_err(text)
}

#[tauri::command]
fn choose_during_rip(
    app: State<'_, App>,
    job_id: String,
    choice: Option<MovieChoice>,
    keep_for_next_disc: bool,
) -> CommandResult<()> {
    app.engine
        .choose_during_rip(&job_id, choice, keep_for_next_disc)
        .map_err(text)
}

#[tauri::command]
fn doubt_match(app: State<'_, App>, job_id: String, doubted: bool) -> CommandResult<()> {
    app.engine.doubt_match(&job_id, doubted).map_err(text)
}

/// While a film copies: which of the other things on its disc to copy
/// after it, before the tray opens. `title_ids` is the whole set wanted.
#[tauri::command]
fn also_copy(app: State<'_, App>, job_id: String, title_ids: Vec<u32>) -> CommandResult<()> {
    app.engine.also_copy(&job_id, &title_ids).map_err(text)
}

/// Download MakeMKV from makemkv.com, check it against the published hash,
/// and install it. The drive is left alone meanwhile. Returns where
/// `makemkvcon` was installed.
#[tauri::command]
async fn install_makemkv(
    app: State<'_, App>,
    channel: Channel<InstallStep>,
) -> CommandResult<String> {
    if app.engine.is_busy() {
        return Err("A disc is being read. Install once it has finished.".to_owned());
    }
    let was_paused = app.engine.snapshot().status.paused;
    app.engine.set_paused(true);
    let work = std::env::temp_dir().join(format!("rox-makemkv-{}", std::process::id()));
    let applications = install::applications_dir();
    let result = install::install(&applications, &work, &mut |step| {
        let _ = channel.send(step);
    })
    .await;
    let _ = std::fs::remove_dir_all(&work);
    if !was_paused {
        app.engine.set_paused(false);
    }
    let path = result.map_err(text)?;

    // Point the app at the new copy unless it would find it by itself.
    let found = rox_core::platform::find_makemkvcon(None);
    let makemkvcon_path = (found.as_deref() != Some(path.as_path())).then(|| path.clone());
    app.engine
        .change_settings(|settings| settings.makemkvcon_path = makemkvcon_path)
        .map_err(text)?;
    app.engine.check_again();
    Ok(path.display().to_string())
}

#[tauri::command]
async fn register_makemkv(app: State<'_, App>, key: String) -> CommandResult<()> {
    app.engine.register_makemkv(&key).await.map_err(text)
}

#[tauri::command]
async fn discard_job(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    let engine = app.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.discard_job(&job_id))
        .await
        .map_err(text)?
        .map_err(text)
}

/// Connect the libraries' network shares again. Says, for the films and the
/// TV folder each, whether it can be read afterwards.
#[tauri::command]
async fn reconnect_libraries(app: State<'_, App>) -> CommandResult<LibrariesReached> {
    Ok(app.engine.reconnect_libraries().await)
}

#[tauri::command]
fn stop_filing(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.stop_filing(&job_id).map_err(text)
}

#[tauri::command]
fn pause_filing(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.pause_filing(&job_id).map_err(text)
}

#[tauri::command]
fn resume_filing(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.resume_filing(&job_id).map_err(text)
}

/// Let the next rip waiting to be filed go before this one.
#[tauri::command]
fn skip_filing(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.skip_filing(&job_id).map_err(text)
}

/// Put a rip waiting to be filed at the front of the queue.
#[tauri::command]
fn file_next(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.file_next(&job_id).map_err(text)
}

/// Hold all filing into the library, or let it carry on.
#[tauri::command]
fn set_filing_paused(app: State<'_, App>, paused: bool) {
    app.engine.set_filing_paused(paused);
}

#[tauri::command]
fn retry_job(app: State<'_, App>, job_id: String) -> CommandResult<()> {
    app.engine.retry_job(&job_id).map_err(text)
}

#[tauri::command]
async fn search_movies(app: State<'_, App>, query: String) -> CommandResult<Vec<FoundFilm>> {
    let tmdb = app
        .engine
        .tmdb(&app.host, &app.engine.settings())
        .map_err(text)?;
    // Typed by a person: typos, a year after the title or a pasted TMDB
    // link are allowed for.
    search_films(&tmdb, &query).await.map_err(text)
}

#[tauri::command]
async fn search_series(app: State<'_, App>, query: String) -> CommandResult<Vec<SeriesSummary>> {
    let tmdb = app
        .engine
        .tmdb(&app.host, &app.engine.settings())
        .map_err(text)?;
    forgiving_search(
        &query,
        |q| {
            let tmdb = &tmdb;
            async move { tmdb.search_tv(&q).await }
        },
        |series: &SeriesSummary| {
            [Some(series.name.as_str()), series.original_name.as_deref()]
                .into_iter()
                .flatten()
                .collect()
        },
        |series| series.id,
    )
    .await
    .map_err(text)
}

/// What a season's listing says of a TV disc's titles as a person has
/// numbered them in Needs review: each one's episode names and whether its
/// length fits. The listing is fetched once per season.
#[tauri::command]
async fn season_episodes(
    app: State<'_, App>,
    series_id: u64,
    season: u32,
    titles: Vec<NumberedTitle>,
) -> CommandResult<Vec<ListedFit>> {
    let settings = app.engine.settings();
    let key = (series_id, season, settings.language.clone());
    let cached = app.seasons.lock().unwrap().get(&key).cloned();
    let listing = match cached {
        Some(listing) => listing,
        None => {
            let tmdb = app.engine.tmdb(&app.host, &settings).map_err(text)?;
            let listing = match tmdb.season(series_id, season).await {
                // TMDB has no such season: none of its episodes are listed.
                Err(MetadataError::Http(404)) => Season {
                    number: season,
                    episodes: Vec::new(),
                },
                found => found.map_err(text)?,
            };
            app.seasons.lock().unwrap().insert(key, listing.clone());
            listing
        }
    };
    Ok(check_numbering(&listing, &titles))
}

/// Why the library can't be renamed in now: a rip is queued to be filed
/// into it. One paused waits for you, not for time, so it says what to do.
fn filing_in_the_way(engine: &Engine) -> Option<&'static str> {
    if !engine.is_filing() {
        None
    } else if engine.is_filing_unheld() {
        Some("A rip is being filed into the library. Try again once it is done.")
    } else {
        Some(
            "A rip waiting to be filed into the library is paused. Resume it on the Rip screen, or stop it, then try again.",
        )
    }
}

/// File a film already in the library as a different film: its folder and
/// everything in it take the new film's name. With `file`, a film loose at
/// the top of the films folder (where `folder` is the films folder itself),
/// it is moved into a folder of its own under the new name instead.
#[tauri::command]
async fn refile_film(
    app: State<'_, App>,
    folder: PathBuf,
    file: Option<PathBuf>,
    choice: MovieChoice,
) -> CommandResult<RefileReport> {
    if let Some(busy) = filing_in_the_way(&app.engine) {
        return Err(busy.into());
    }
    let settings = app.engine.settings();
    match &file {
        Some(file) if !refile::is_loose_in(&settings.movies_dir, file) => {
            return Err("That file is not loose in the films library.".into());
        }
        None if !refile::is_inside(&settings.movies_dir, &folder) => {
            return Err("That folder is not in the films library.".into());
        }
        _ => {}
    }
    let root = settings.movies_dir.clone();
    let server = settings.media_server;
    let film = choice.clone();
    let old = folder.clone();
    let loose = file.clone();
    // Counted like an Organise move, so quitting asks and an update waits.
    let organising = app.organising.start(LibraryMove::Refile);
    if app.updates.installing() {
        return Err(UPDATING_NOW_TO_CHANGE.into());
    }
    let report = tauri::async_runtime::spawn_blocking(move || {
        let _organising = organising;
        let name = MovieName {
            title: &film.title,
            year: film.year,
            tmdb_id: film.tmdb_id,
            server,
        };
        match &loose {
            Some(file) => refile::apply_loose(&refile::plan_loose_film(&root, file, &name)),
            None => refile::apply(&refile::plan_film(&root, &old, &name)),
        }
    })
    .await
    .map_err(text)?;
    // A loose file emptied no folder: the films folder itself stays.
    let emptied = if file.is_some() {
        Vec::new()
    } else {
        vec![folder]
    };
    app.engine.refiled(&report, &emptied, Some(choice), None);
    Ok(report)
}

/// File a show already in the library as a different series. Episodes keep
/// their numbers and take the new series' episode names.
#[tauri::command]
async fn refile_show(
    app: State<'_, App>,
    folders: Vec<PathBuf>,
    series_id: u64,
) -> CommandResult<RefileReport> {
    if let Some(busy) = filing_in_the_way(&app.engine) {
        return Err(busy.into());
    }
    let settings = app.engine.settings();
    if folders.is_empty()
        || !folders
            .iter()
            .all(|f| refile::is_inside(&settings.shows_dir, f))
    {
        return Err("Those folders are not in the shows library.".into());
    }
    let tmdb = app.engine.tmdb(&app.host, &settings).map_err(text)?;
    let series = tmdb.series(series_id).await.map_err(text)?;
    let mut names: Vec<(u32, u32, String)> = Vec::new();
    for season in refile::seasons_in(&folders) {
        // A season TMDB cannot list just goes without names.
        if let Ok(listing) = tmdb.season(series_id, season).await {
            names.extend(
                listing
                    .episodes
                    .into_iter()
                    .filter_map(|e| Some((season, e.number, e.name?))),
            );
        }
    }
    let root = settings.shows_dir.clone();
    let server = settings.media_server;
    let (old, show) = (folders.clone(), series.clone());
    // Counted like an Organise move, so quitting asks and an update waits.
    let organising = app.organising.start(LibraryMove::Refile);
    if app.updates.installing() {
        return Err(UPDATING_NOW_TO_CHANGE.into());
    }
    let report = tauri::async_runtime::spawn_blocking(move || {
        let _organising = organising;
        let name = SeriesName {
            title: &show.name,
            year: show.year,
            tmdb_id: show.id,
            server,
        };
        let lookup = |season: u32, episode: u32| {
            names
                .iter()
                .find(|(s, e, _)| *s == season && *e == episode)
                .map(|(_, _, name)| name.clone())
        };
        refile::apply(&refile::plan_show(&root, &old, &name, &lookup))
    })
    .await
    .map_err(text)?;
    let note = format!(
        "{}{}",
        series.name,
        series.year.map_or(String::new(), |y| format!(" ({y})"))
    );
    app.engine.refiled(&report, &folders, None, Some(note));
    Ok(report)
}

/// How long the window waits for the library to say whether it already has
/// a folder for a film before showing the folder this app would make.
const TARGET_LOOKUP: Duration = Duration::from_secs(3);

/// Where a film would be filed. The window asks so that it shows the path the
/// library code would really use, not its own guess at the naming rules.
/// When the library is too slow to answer, the path it would have without
/// a folder there already.
#[tauri::command]
async fn movie_target(app: State<'_, App>, choice: MovieChoice) -> CommandResult<PathBuf> {
    let settings = app.engine.settings();
    let name = move |look: bool| {
        let name = MovieName {
            title: &choice.title,
            year: choice.year,
            tmdb_id: choice.tmdb_id,
            server: settings.media_server,
        };
        if look {
            name.file_path(&settings.movies_dir, None, "mkv")
        } else {
            name.file_path_as_named(&settings.movies_dir, None, "mkv")
        }
    };
    let fallback = name.clone();
    let lookup = tauri::async_runtime::spawn_blocking(move || name(true));
    match tokio::time::timeout(TARGET_LOOKUP, lookup).await {
        Ok(found) => found.map_err(text),
        Err(_) => Ok(fallback(false)),
    }
}

/// A folder preview, with the library folders its targets are under.
#[derive(Serialize)]
struct PlanView {
    root: PathBuf,
    movies_root: PathBuf,
    shows_root: PathBuf,
    proposals: Vec<ProposalView>,
}

/// A proposal with what the file itself says about it.
#[derive(Serialize)]
struct ProposalView {
    #[serde(flatten)]
    proposal: Proposal,
    size_bytes: Option<u64>,
    duration_secs: Option<u32>,
    /// The title stored inside the file, if any.
    embedded_title: Option<String>,
}

/// Size, length and embedded title of each file in a plan. Only headers are
/// read, so this is quick even for large files.
fn with_facts(proposals: &[Proposal]) -> Vec<ProposalView> {
    proposals
        .iter()
        .map(|proposal| {
            let info = probe(&proposal.source).ok();
            ProposalView {
                size_bytes: std::fs::metadata(&proposal.source).ok().map(|m| m.len()),
                duration_secs: info.as_ref().and_then(|i| i.duration_secs),
                embedded_title: info.and_then(|i| i.title),
                proposal: proposal.clone(),
            }
        })
        .collect()
}

/// How far reading a folder, or filing from it, has got.
#[derive(Clone, Serialize)]
#[serde(rename_all = "snake_case", tag = "stage")]
enum OrganiseStep {
    /// Opening each video file to see what it is.
    Reading {
        done: usize,
        total: usize,
        name: PathBuf,
    },
    /// Asking TMDB about each file or disc folder.
    LookingUp {
        done: usize,
        total: usize,
        name: PathBuf,
    },
    /// Moving file `done + 1` of `total` into the library.
    Moving {
        done: usize,
        total: usize,
        name: PathBuf,
        bytes_done: u64,
        bytes_total: u64,
    },
}

/// Read a folder of earlier rips and work out where each file would go.
/// `None` when it was stopped with `organise_cancel` before it finished.
#[tauri::command]
async fn organise_preview(
    app: State<'_, App>,
    dir: PathBuf,
    channel: Channel<OrganiseStep>,
) -> CommandResult<Option<PlanView>> {
    let settings = app.engine.settings();
    let tmdb = app.engine.tmdb(&app.host, &settings).map_err(text)?;
    let stop = app.organise_stop.clone();
    stop.store(false, Ordering::SeqCst);

    let scan = {
        let (stop, channel) = (stop.clone(), channel.clone());
        tauri::async_runtime::spawn_blocking(move || {
            scan_folder_with(&dir, &mut |done, total, path| {
                let _ = channel.send(OrganiseStep::Reading {
                    done,
                    total,
                    name: path.to_owned(),
                });
                !stop.load(Ordering::SeqCst)
            })
        })
        .await
        .map_err(text)?
        .map_err(text)?
    };
    let Some(scan) = scan else {
        return Ok(None);
    };
    let plan = plan_folder_with(
        &scan,
        &tmdb,
        Libraries {
            movies: &settings.movies_dir,
            shows: &settings.shows_dir,
            server: settings.media_server,
        },
        &|done, total, path| {
            let _ = channel.send(OrganiseStep::LookingUp {
                done,
                total,
                name: path.to_owned(),
            });
            !stop.load(Ordering::SeqCst)
        },
    )
    .await
    .map_err(text)?;
    let Some(plan) = plan else {
        return Ok(None);
    };

    let proposals = plan.proposals.clone();
    let proposals = tauri::async_runtime::spawn_blocking(move || with_facts(&proposals))
        .await
        .map_err(text)?;
    let view = PlanView {
        root: plan.root.clone(),
        movies_root: settings.movies_dir,
        shows_root: settings.shows_dir,
        proposals,
    };
    *app.plan.lock().map_err(text)? = Some(plan);
    Ok(Some(view))
}

/// Stop the folder being read for a preview. Nothing has been changed by it.
#[tauri::command]
fn organise_cancel(app: State<'_, App>) {
    app.organise_stop.store(true, Ordering::SeqCst);
}

/// Give one file of the preview a person's own answer: a film or episode
/// chosen from TMDB, a file name, or "leave it". Returns the file's row as it
/// now stands.
#[tauri::command]
async fn organise_correct(
    app: State<'_, App>,
    source: PathBuf,
    correction: Correction,
) -> CommandResult<ProposalView> {
    let settings = app.engine.settings();
    let tmdb = app.engine.tmdb(&app.host, &settings).map_err(text)?;
    let stale = "Read the folder again first: the preview is out of date.";
    // Worked on a copy: the lock cannot be held while TMDB is asked.
    let mut plan = app.plan.lock().map_err(text)?.clone().ok_or(stale)?;
    let row = correct(
        &mut plan,
        &source,
        correction,
        &tmdb,
        Libraries {
            movies: &settings.movies_dir,
            shows: &settings.shows_dir,
            server: settings.media_server,
        },
    )
    .await
    .map_err(text)?;
    {
        // Only this row is written back, so a change made to another row
        // meanwhile stands. The plan may have been applied or replaced while
        // TMDB was asked.
        let mut kept = app.plan.lock().map_err(text)?;
        let slot = kept
            .as_mut()
            .filter(|kept| kept.root == plan.root)
            .and_then(|kept| kept.proposals.iter_mut().find(|p| p.source == source))
            .ok_or(stale)?;
        *slot = row.clone();
    }
    let mut view = tauri::async_runtime::spawn_blocking(move || with_facts(&[row]))
        .await
        .map_err(text)?;
    view.pop()
        .ok_or_else(|| "the file has gone from the preview".into())
}

/// What is in the library, with whatever TMDB details are already cached.
#[derive(Serialize)]
struct CatalogueView {
    #[serde(flatten)]
    catalogue: Catalogue,
    details: DetailsCache,
    /// How many items still have no details, or are due to be refreshed.
    missing: usize,
    /// What each show is missing, by its main folder, judged against the
    /// details there are so far.
    gaps: std::collections::BTreeMap<PathBuf, Vec<SeasonGaps>>,
    /// True when this is the library as last read, not as it is now: the
    /// folders have not been read since.
    behind: bool,
}

/// The TMDB details there are after looking some up, with what follows from
/// them: how many are still to look up, and what each show is missing.
#[derive(Serialize)]
struct DetailsView {
    details: DetailsCache,
    missing: usize,
    gaps: std::collections::BTreeMap<PathBuf, Vec<SeasonGaps>>,
}

impl DetailsView {
    fn of(app: &App, catalogue: Option<&Catalogue>, details: DetailsCache) -> Self {
        let (missing, gaps) = catalogue.map_or_else(Default::default, |catalogue| {
            (
                app.missing(catalogue, &details).len(),
                shows_gaps(catalogue, &details),
            )
        });
        Self {
            details,
            missing,
            gaps,
        }
    }
}

/// Where the library as last read is kept between runs.
fn remembered_catalogue(paths: &AppPaths) -> PathBuf {
    catalogue_cache(paths).with_file_name("library-last-read.json")
}

/// The library as last read, without touching the library folders: from this
/// run if they have been read, else from the last run that read them.
async fn last_read(app: &App) -> Option<Catalogue> {
    let known = app.catalogue.lock().ok().and_then(|c| c.clone());
    // A read that found a folder away (the share still reconnecting, say) is
    // not the library as last read: the last whole read, kept on disk, is.
    if let Some(known) = known.as_ref().filter(|c| c.unavailable.is_empty()) {
        return Some(known.clone());
    }
    let settings = app.engine.settings();
    let path = remembered_catalogue(app.engine.paths());
    let kept = tauri::async_runtime::spawn_blocking(move || {
        catalogue::load_remembered(&path, &settings.movies_dir, &settings.shows_dir)
    })
    .await
    .ok()
    .flatten();
    let Some(kept) = kept else {
        return known;
    };
    if let Ok(mut last) = app.catalogue.lock() {
        last.get_or_insert_with(|| kept.clone());
    }
    Some(kept)
}

/// The library as last read, to show at once while it is read again. Nothing
/// when it has never been read.
#[tauri::command]
async fn library_remembered(app: State<'_, App>) -> CommandResult<Option<CatalogueView>> {
    let Some(catalogue) = last_read(&app).await else {
        return Ok(None);
    };
    let cache_path = catalogue_cache(app.engine.paths());
    let cache = tauri::async_runtime::spawn_blocking(move || catalogue::load_cache(&cache_path))
        .await
        .map_err(text)?;
    let DetailsView {
        details,
        missing,
        gaps,
    } = DetailsView::of(&app, Some(&catalogue), cache);
    Ok(Some(CatalogueView {
        catalogue,
        details,
        missing,
        gaps,
        behind: true,
    }))
}

fn catalogue_cache(paths: &AppPaths) -> PathBuf {
    paths
        .settings
        .parent()
        .unwrap_or(Path::new("."))
        .join("catalogue-cache.json")
}

#[tauri::command]
async fn library_catalogue(app: State<'_, App>) -> CommandResult<CatalogueView> {
    // While a rip is being copied in, a share answers nothing else for
    // minutes, and a read would slow the copy too: the last read stands, and
    // the window asks again once the copy is in.
    if app.engine.is_moving()
        && let Some(view) = library_remembered(app.clone()).await?
    {
        return Ok(view);
    }
    let settings = app.engine.settings();
    let cache_path = catalogue_cache(app.engine.paths());
    let durations_path = cache_path.with_file_name("durations-cache.json");
    let remembered_path = remembered_catalogue(app.engine.paths());
    // A read that began after this one was asked for, and has ended by the
    // time it gets its turn, is as fresh as its own would be.
    let asked_at = app.reads_begun.load(Ordering::SeqCst);
    let _one_at_a_time = app.reading.lock().await;
    let fresh = (app.reads_begun.load(Ordering::SeqCst) > asked_at)
        .then(|| app.catalogue.lock().ok().and_then(|last| last.clone()))
        .flatten();
    if fresh.is_none() {
        app.reads_begun.fetch_add(1, Ordering::SeqCst);
    }
    let (catalogue, cache) = tauri::async_runtime::spawn_blocking(move || {
        if let Some(catalogue) = fresh {
            return (catalogue, catalogue::load_cache(&cache_path));
        }
        // Running times are kept between reads: reading one opens the file,
        // slow over a network share.
        catalogue::load_durations(&durations_path);
        let catalogue = scan_catalogue(&settings.movies_dir, &settings.shows_dir);
        // Saved even when a folder is away: what was read of the others is
        // not read again, and the absent folder's records are kept.
        if let Err(error) = catalogue::save_durations(&durations_path, &catalogue) {
            eprintln!("rox: could not save the library's running times: {error}");
        }
        if catalogue.unavailable.is_empty()
            && let Err(error) = catalogue::save_remembered(
                &remembered_path,
                &settings.movies_dir,
                &settings.shows_dir,
                &catalogue,
            )
        {
            eprintln!("rox: could not keep the library as read: {error}");
        }
        (catalogue, catalogue::load_cache(&cache_path))
    })
    .await
    .map_err(text)?;
    if let Ok(mut last) = app.catalogue.lock() {
        *last = Some(catalogue.clone());
    }
    let DetailsView {
        details,
        missing,
        gaps,
    } = DetailsView::of(&app, Some(&catalogue), cache);
    Ok(CatalogueView {
        catalogue,
        details,
        missing,
        gaps,
        behind: false,
    })
}

/// Look up details for up to `FILL_BATCH` items that have none, save them,
/// and return the whole cache with how many are still missing.
#[tauri::command]
async fn library_fill_details(app: State<'_, App>) -> CommandResult<DetailsView> {
    const FILL_BATCH: usize = 25;
    let _one_at_a_time = app.filling.lock().await;
    let settings = app.engine.settings();
    let cache_path = catalogue_cache(app.engine.paths());
    let known = app.catalogue.lock().ok().and_then(|c| c.clone());
    let (catalogue, mut cache) = {
        let (movies, shows, path) = (
            settings.movies_dir.clone(),
            settings.shows_dir.clone(),
            cache_path.clone(),
        );
        tauri::async_runtime::spawn_blocking(move || {
            (
                known.unwrap_or_else(|| scan_catalogue(&movies, &shows)),
                catalogue::load_cache(&path),
            )
        })
        .await
        .map_err(text)?
    };
    let missing = app.missing(&catalogue, &cache);
    let batch: Vec<String> = missing.iter().take(FILL_BATCH).cloned().collect();
    let tmdb = app.engine.tmdb(&app.host, &settings).map_err(text)?;
    let result = fetch_details(&tmdb, &batch, &mut cache, updates::unix_now()).await;
    catalogue::save_cache(&cache_path, &cache).map_err(text)?;
    let (_, not_found) = result.map_err(text)?;
    if let Ok(mut unfindable) = app.unfindable.lock() {
        unfindable.extend(not_found);
    }
    Ok(DetailsView::of(&app, Some(&catalogue), cache))
}

/// Look up one film's or show's details again now (`movie:634`, `tv:1668`),
/// however recently they were fetched, and return the whole cache with how
/// many are still missing. What was known is kept if the lookup fails.
#[tauri::command]
async fn library_refresh_details(app: State<'_, App>, key: String) -> CommandResult<DetailsView> {
    let _one_at_a_time = app.filling.lock().await;
    let settings = app.engine.settings();
    let cache_path = catalogue_cache(app.engine.paths());
    let path = cache_path.clone();
    let mut cache = tauri::async_runtime::spawn_blocking(move || catalogue::load_cache(&path))
        .await
        .map_err(text)?;
    let tmdb = app.engine.tmdb(&app.host, &settings).map_err(text)?;
    let (_, not_found) = fetch_details(
        &tmdb,
        std::slice::from_ref(&key),
        &mut cache,
        updates::unix_now(),
    )
    .await
    .map_err(text)?;
    if !not_found.is_empty() {
        return Err(
            "TMDB no longer lists this title under its id, so its details can't be refreshed."
                .into(),
        );
    }
    catalogue::save_cache(&cache_path, &cache).map_err(text)?;
    if let Ok(mut unfindable) = app.unfindable.lock() {
        unfindable.remove(&key);
    }
    let known = app.catalogue.lock().ok().and_then(|c| c.clone());
    Ok(DetailsView::of(&app, known.as_ref(), cache))
}

/// Where undo journals are kept: beside the settings file, as `rox-cli` does.
fn journal_dir(paths: &AppPaths) -> PathBuf {
    paths
        .settings
        .parent()
        .unwrap_or(Path::new("."))
        .join("journals")
}

/// What filing a preview's ready files did, and the files still to deal with.
#[derive(Serialize)]
struct ApplyView {
    #[serde(flatten)]
    report: ApplyReport,
    /// The preview's other rows, as they now stand: nothing in the folder
    /// needs reading again to carry on with them.
    remaining: Vec<ProposalView>,
}

/// Why Organise will not move files just now.
const UPDATING_NOW: &str =
    "RoxTheRipper is installing an update. Organise the folder once it has opened again.";

/// Why a film or show will not be changed just now.
const UPDATING_NOW_TO_CHANGE: &str =
    "RoxTheRipper is installing an update. Change it once RoxTheRipper has opened again.";

/// Move every ready file of the preview last shown into the library. The
/// rows that were not moved stay as the preview, so they can be answered
/// and filed in their turn.
#[tauri::command]
async fn organise_apply(
    app: State<'_, App>,
    channel: Channel<OrganiseStep>,
) -> CommandResult<ApplyView> {
    // Counted from before the update is checked, so an update that has
    // not started installing yet waits for this move.
    let organising = app.organising.start(LibraryMove::Organise);
    if app.updates.installing() {
        return Err(UPDATING_NOW.into());
    }
    // Taken while it is carried out, so it cannot be applied twice at once.
    let plan = app
        .plan
        .lock()
        .map_err(text)?
        .take()
        .ok_or("Read the folder again first: the preview is out of date.")?;
    let settings = app.engine.settings();
    let journals = journal_dir(app.engine.paths());
    // Held by the move itself, so it counts until the last file is placed
    // even if the window that asked has gone.
    let (plan, report) = tauri::async_runtime::spawn_blocking(move || {
        let _organising = organising;
        let total = plan
            .proposals
            .iter()
            .filter(|p| p.status == ProposalStatus::Ready && p.target.is_some())
            .count();
        let mut current: Option<PathBuf> = None;
        let mut done = 0;
        let mut told = Instant::now();
        let report = apply_plan(
            &plan,
            Libraries {
                movies: &settings.movies_dir,
                shows: &settings.shows_dir,
                server: settings.media_server,
            },
            &journals,
            &mut |source, bytes_done, bytes_total| {
                let next_file = current.as_deref() != Some(source);
                if next_file {
                    if current.is_some() {
                        done += 1;
                    }
                    current = Some(source.to_owned());
                } else if told.elapsed() < Duration::from_millis(200) {
                    return;
                }
                told = Instant::now();
                let _ = channel.send(OrganiseStep::Moving {
                    done,
                    total,
                    name: source.to_owned(),
                    bytes_done,
                    bytes_total,
                });
            },
        );
        (plan, report)
    })
    .await
    .map_err(text)?;
    let report = report.map_err(text)?;

    // What was not moved is still the preview. A file that could not be
    // moved says why; one with an identical copy already filed is no longer
    // waiting to go.
    let mut left = plan;
    left.proposals.retain_mut(|proposal| {
        let Some(file) = report.files.iter().find(|f| f.source == proposal.source) else {
            return true;
        };
        match &file.result {
            Applied::Moved => false,
            Applied::AlreadyInLibrary => {
                proposal.status = ProposalStatus::Conflict;
                proposal.note = Some(
                    "an identical copy is already in the library, so this one was left here"
                        .to_owned(),
                );
                true
            }
            Applied::Failed { reason } => {
                proposal.note = Some(format!("could not be moved: {reason}"));
                true
            }
        }
    });
    let proposals = left.proposals.clone();
    let remaining = tauri::async_runtime::spawn_blocking(move || with_facts(&proposals))
        .await
        .map_err(text)?;
    *app.plan.lock().map_err(text)? = Some(left);

    // A journal is only written when something moved.
    if report.journal.is_some() {
        outbound::refresh_media_servers_soon(&app.engine.settings());
    }
    Ok(ApplyView { report, remaining })
}

/// The library move under way now, if any: Organise moving files, undoing
/// it, or a film or show being changed. Asked by a window that has just
/// opened, or been reloaded, while one goes on without it.
#[tauri::command]
fn organise_under_way(app: State<'_, App>) -> Option<LibraryMove> {
    app.organising.under_way()
}

/// The most recent organise that can still be undone.
#[derive(Serialize)]
struct LastOrganise {
    /// How many files it moved.
    files: usize,
    created_unix: u64,
    /// The folder they came from.
    root: PathBuf,
}

/// What "undo" would undo, if anything.
#[tauri::command]
async fn organise_last(app: State<'_, App>) -> CommandResult<Option<LastOrganise>> {
    let journals = journal_dir(app.engine.paths());
    let latest = tauri::async_runtime::spawn_blocking(move || Journal::latest(&journals))
        .await
        .map_err(text)?
        .map_err(text)?;
    Ok(latest.map(|journal| LastOrganise {
        files: journal.entries.len(),
        created_unix: journal.created_unix,
        root: journal.scanned_root,
    }))
}

/// What undoing the last organise did.
#[derive(Serialize)]
struct UndoReport {
    restored: usize,
    /// Files that could not be put back, each with the reason.
    left: Vec<(PathBuf, String)>,
}

/// Put the files of the most recent organise back where they came from.
/// `None` when there is nothing to undo.
#[tauri::command]
async fn organise_undo(app: State<'_, App>) -> CommandResult<Option<UndoReport>> {
    use rox_core::library::UndoOutcome;

    let journals = journal_dir(app.engine.paths());
    // Undoing moves files back, so it counts as organising too.
    let organising = app.organising.start(LibraryMove::Undo);
    if app.updates.installing() {
        return Err(UPDATING_NOW.into());
    }
    // The media servers are asked to look again, as after an organise.
    let settings = app.engine.settings();
    let results = tauri::async_runtime::spawn_blocking(move || {
        let _organising = organising;
        undo_last_and_refresh(&journals, &settings)
    })
    .await
    .map_err(text)?
    .map_err(text)?;
    Ok(results.map(|results| {
        let mut report = UndoReport {
            restored: 0,
            left: Vec::new(),
        };
        for (entry, outcome) in results {
            let why = match outcome {
                UndoOutcome::Restored => {
                    report.restored += 1;
                    continue;
                }
                UndoOutcome::Missing => "it is no longer in the library".to_owned(),
                UndoOutcome::Changed => "it has changed since it was filed".to_owned(),
                UndoOutcome::Blocked => "something else is now in its old place".to_owned(),
                UndoOutcome::Failed { reason } => reason,
            };
            report.left.push((entry.to, why));
        }
        report
    }))
}

/// Where settings and jobs live. A test copy of the app (built with
/// `tauri.test.conf.json`) keeps its own, beside the real app's, so it never
/// sees or touches the real rips.
fn app_paths(test_copy: bool) -> AppPaths {
    if let Some(dir) = std::env::var_os(ENV_CONFIG_DIR) {
        return AppPaths::in_dir(Path::new(&dir));
    }
    let standard = AppPaths::standard().unwrap_or_else(|| AppPaths::in_dir(Path::new(".")));
    match standard.settings.parent() {
        Some(dir) if test_copy => {
            let mut name = dir.file_name().unwrap_or_default().to_owned();
            name.push("-test");
            AppPaths::in_dir(&dir.with_file_name(name))
        }
        _ => standard,
    }
}

fn engine_options() -> Options {
    let mut options = Options::default();
    if let Some(value) = std::env::var_os(ENV_MAKEMKV_SETTINGS) {
        options.makemkv_settings_file = (value != "none").then(|| PathBuf::from(value));
    }
    options
}

pub fn run() {
    let context = tauri::generate_context!();
    let test_copy = context.config().identifier.ends_with(".test");
    let engine = Engine::open(app_paths(test_copy), engine_options());
    for warning in engine.warnings() {
        eprintln!("rox: {warning}");
    }
    let host = AppHost {
        tray: std::env::var_os(ENV_NO_TRAY).is_none(),
    };
    let legal_path = legal::acceptance_path(
        engine
            .paths()
            .settings
            .parent()
            .unwrap_or_else(|| Path::new(".")),
    );

    let app = tauri::Builder::default()
        // Two copies would mean two programs fighting over one drive.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(App {
            engine: engine.clone(),
            host,
            plan: Mutex::new(None),
            organise_stop: Arc::default(),
            organising: Organising::default(),
            running: Mutex::new(None),
            asking_to_quit: AtomicBool::new(false),
            legal_path,
            catalogue: Mutex::new(None),
            unfindable: Mutex::default(),
            filling: tokio::sync::Mutex::new(()),
            reading: tokio::sync::Mutex::new(()),
            reads_begun: AtomicU64::new(0),
            updates: updates::Updates::default(),
            seasons: Mutex::default(),
        })
        .menu(menu)
        .on_menu_event(|app, event| {
            if event.id() == QUIT {
                quit_when_sure(app);
            }
        })
        .on_window_event(|window, event| {
            // Closing the window quits the app, so it asks the same question.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                quit_when_sure(window.app_handle());
            }
        })
        .setup(move |app| {
            // Nothing touches a drive until the legal notice, as worded now,
            // has been accepted; until then the window shows only the notice.
            let state = app.state::<App>();
            if legal::is_accepted(&state.legal_path) {
                state.start_engine();
            }
            // Look for a newer version now and then, unless told not to. A
            // development build or the test copy has nothing to update to.
            if !cfg!(debug_assertions) && !test_copy {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(updates::FIRST_CHECK_AFTER).await;
                    loop {
                        if handle.state::<App>().engine.settings().check_for_updates {
                            updates::check(&handle, false).await;
                        }
                        tokio::time::sleep(updates::CHECK_EVERY).await;
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            legal_status,
            licences_file,
            accept_legal,
            decline_legal,
            subscribe,
            report_window_error,
            get_settings,
            patch_settings,
            run_preflight,
            test_tmdb,
            test_jellyfin,
            test_plex,
            plex_sign_in,
            plex_sign_in_result,
            test_webhook,
            use_movies_folder,
            use_shows_folder,
            use_makemkv,
            suggest_shows_folder,
            disable_autoplay,
            set_paused,
            cancel_rip,
            stop_and_keep,
            open_tray,
            reveal,
            rip_again,
            check_again,
            resolve_review,
            resolve_review_tv,
            episodes_already_filed,
            say_what_the_box_says,
            place_by_subtitles,
            subtitle_allowance,
            check_subtitle_account,
            join_offer,
            in_the_way,
            set_if_filed,
            rip_anyway,
            join_part,
            hold_for_next_disc,
            can_join,
            join_held,
            identify_again,
            identify_all_again,
            choose_during_rip,
            doubt_match,
            also_copy,
            install_makemkv,
            register_makemkv,
            discard_job,
            retry_job,
            stop_filing,
            pause_filing,
            resume_filing,
            skip_filing,
            file_next,
            set_filing_paused,
            reconnect_libraries,
            search_movies,
            search_series,
            season_episodes,
            refile_film,
            refile_show,
            movie_target,
            organise_preview,
            organise_apply,
            organise_cancel,
            organise_last,
            organise_under_way,
            organise_correct,
            organise_undo,
            library_catalogue,
            library_remembered,
            library_fill_details,
            library_refresh_details,
            app_version,
            subscribe_updates,
            check_for_updates,
            install_update,
            cancel_update,
        ])
        .build(context)
        .expect("the app could not start");

    app.run(|app, event| {
        if let RunEvent::ExitRequested {
            code: None, api, ..
        } = &event
            && app.state::<App>().quit_question().is_some()
        {
            // Asked to quit by some other route (the Dock, the app switcher,
            // logging out) mid-rip or mid-move: ask first, as Quit does.
            api.prevent_exit();
            quit_when_sure(app);
        }
        if let RunEvent::Exit = event {
            shut_down(app);
        }
    });
}

/// Stop `makemkvcon` with the app: left running, it would keep the drive
/// busy with nothing listening to it.
fn shut_down(app: &AppHandle) {
    let state = app.state::<App>();
    state.engine.shutdown();
    let running = state.running.lock().ok().and_then(|mut slot| slot.take());
    if let Some(running) = running {
        tauri::async_runtime::block_on(async {
            let _ = tokio::time::timeout(SHUTDOWN_GRACE, running).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_under_way_quits_without_asking() {
        assert_eq!(quit_question(false, false, None), None);
    }

    #[test]
    fn an_organise_move_is_asked_about_before_quitting() {
        let (title, message, stay) =
            quit_question(false, false, Some(LibraryMove::Organise)).unwrap();
        assert_eq!(title, "A folder is being organised");
        assert!(message.contains("files moved so far stay in the library"));
        assert_eq!(stay, "Keep organising");
    }

    #[test]
    fn undoing_an_organise_says_files_are_moving_out_of_the_library() {
        let (title, message, stay) = quit_question(false, false, Some(LibraryMove::Undo)).unwrap();
        assert_eq!(title, "An organise is being undone");
        assert!(message.contains("moved out of the library"));
        assert!(!message.contains("moved into the library"));
        assert_eq!(stay, "Keep undoing");
    }

    #[test]
    fn changing_a_film_or_show_is_asked_about_before_quitting() {
        let (title, message, stay) =
            quit_question(false, false, Some(LibraryMove::Refile)).unwrap();
        assert_eq!(title, "A film or show is being changed");
        assert!(message.contains("renamed in the library"));
        assert_eq!(stay, "Keep changing it");
    }

    #[test]
    fn a_rip_or_a_filing_is_asked_about_before_an_organise_move() {
        assert_eq!(
            quit_question(true, false, Some(LibraryMove::Organise))
                .unwrap()
                .0,
            "A disc is being ripped"
        );
        assert_eq!(
            quit_question(false, true, Some(LibraryMove::Undo))
                .unwrap()
                .0,
            "A rip is being filed"
        );
    }

    #[test]
    fn organising_counts_each_move_until_it_ends() {
        let organising = Organising::default();
        assert!(!organising.is_running());
        let first = organising.start(LibraryMove::Organise);
        let second = organising.clone().start(LibraryMove::Organise);
        assert!(organising.is_running());
        drop(first);
        assert!(organising.is_running());
        drop(second);
        assert!(!organising.is_running());
    }

    #[test]
    fn organising_says_which_move_is_under_way() {
        let organising = Organising::default();
        assert_eq!(organising.under_way(), None);
        let refile = organising.start(LibraryMove::Refile);
        assert_eq!(organising.under_way(), Some(LibraryMove::Refile));
        let undo = organising.start(LibraryMove::Undo);
        assert_eq!(organising.under_way(), Some(LibraryMove::Undo));
        drop(undo);
        assert_eq!(organising.under_way(), Some(LibraryMove::Refile));
        drop(refile);
        assert_eq!(organising.under_way(), None);
    }

    #[test]
    fn the_window_is_told_each_move_by_the_name_it_knows() {
        let names: Vec<String> = LibraryMove::ALL
            .iter()
            .map(|kind| serde_json::to_string(kind).unwrap())
            .collect();
        assert_eq!(names, [r#""organise""#, r#""undo""#, r#""refile""#]);
    }

    #[test]
    fn a_move_that_panics_still_stops_counting() {
        let organising = Organising::default();
        let inside = organising.clone();
        let _ = std::thread::spawn(move || {
            let _now = inside.start(LibraryMove::Refile);
            panic!("the move failed");
        })
        .join();
        assert!(!organising.is_running());
    }
}
