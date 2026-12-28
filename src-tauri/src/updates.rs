//! Newer versions of the app: looking for one on GitHub now and then, and
//! installing it when a person asks.
//!
//! Each release carries `latest.json`, which names its download for every
//! platform with a signature made by the release workflow's private key
//! (see `scripts/release/updater-manifest.sh`). The app holds the public
//! half and installs nothing whose signature does not match it.
//!
//! Nothing is downloaded until the person asks. Then the update is fetched,
//! the drive stops taking new discs, and once nothing is being ripped or
//! filed the update is installed and the app opens again as the new version.

use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use semver::Version;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::App;

/// The repository releases are published from.
const REPO: &str = "garbit/rox-the-ripper";

/// The public half of the key release downloads are signed with. Empty in a
/// checkout made before the key existed: such a build can say an update is
/// out, but not install it.
const PUBLIC_KEY: &str = include_str!("../updater-key.pub");

/// The first look, a little after opening, so it does not slow starting up.
pub const FIRST_CHECK_AFTER: Duration = Duration::from_secs(30);
/// How often to look again while the app stays open.
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often to see whether a rip has finished, while an update waits for it.
const IDLE_POLL: Duration = Duration::from_secs(5);
/// How long GitHub has to answer.
const TIMEOUT: Duration = Duration::from_secs(30);

/// This build's version. A release build carries the full version of its
/// tag (`0.2.0-rc.1`); the bundle itself only ever says `0.2.0`, so without
/// this a release candidate could never be told from the release.
pub fn current_version() -> &'static str {
    match option_env!("ROX_RELEASE_VERSION") {
        Some(version) if !version.trim().is_empty() => version,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

/// Where updating has got to, as the window shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UpdateStatus {
    /// Up to date, as far as is known.
    Idle {
        /// When GitHub was last asked, in seconds since 1970.
        checked_at: Option<u64>,
    },
    Checking,
    /// A newer version is out; nothing downloaded yet.
    Available {
        version: String,
        /// The release's page, with what changed.
        notes_url: String,
        /// False when this build cannot install it itself (no key to check
        /// it with); the person can still download it from the page.
        can_install: bool,
    },
    Downloading {
        version: String,
        downloaded: u64,
        total: Option<u64>,
    },
    /// Downloaded, and waiting for what is under way: a disc being ripped
    /// or filed, a folder being organised, or both.
    Waiting {
        version: String,
        /// A disc is being ripped or filed.
        disc: bool,
        /// Organise is moving files into the library.
        organising: bool,
    },
    /// Being installed; the app opens again once it is.
    Installing {
        version: String,
    },
    Failed {
        message: String,
        /// The version that could not be fetched or installed, if it got
        /// that far.
        version: Option<String>,
        notes_url: Option<String>,
    },
}

/// Updating's state, kept in [`App`].
pub struct Updates {
    status: Mutex<UpdateStatus>,
    /// The update found by the last check, ready to download.
    found: Mutex<Option<Found>>,
    /// Windows told about each change.
    listeners: Mutex<Vec<Channel<UpdateStatus>>>,
    /// Set to give up waiting for a rip to finish.
    cancel: std::sync::atomic::AtomicBool,
    /// One check or install at a time.
    working: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
struct Found {
    update: Update,
    notes_url: String,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            status: Mutex::new(UpdateStatus::Idle { checked_at: None }),
            found: Mutex::new(None),
            listeners: Mutex::new(Vec::new()),
            cancel: std::sync::atomic::AtomicBool::new(false),
            working: tokio::sync::Mutex::new(()),
        }
    }
}

impl Updates {
    pub fn status(&self) -> UpdateStatus {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(UpdateStatus::Idle { checked_at: None })
    }

    /// Tell `channel` about every change from now on; returns the state now.
    pub fn subscribe(&self, channel: Channel<UpdateStatus>) -> UpdateStatus {
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.push(channel);
        }
        self.status()
    }

    fn set(&self, status: UpdateStatus) {
        if let Ok(mut now) = self.status.lock() {
            *now = status.clone();
        }
        if let Ok(mut listeners) = self.listeners.lock() {
            // A window that was reloaded has gone; its channel fails.
            listeners.retain(|channel| channel.send(status.clone()).is_ok());
        }
    }

    /// An update is being installed, and the app is about to restart.
    pub fn installing(&self) -> bool {
        matches!(self.status(), UpdateStatus::Installing { .. })
    }

    fn busy_installing(&self) -> bool {
        matches!(
            self.status(),
            UpdateStatus::Downloading { .. }
                | UpdateStatus::Waiting { .. }
                | UpdateStatus::Installing { .. }
        )
    }
}

/// Look for a newer version. `asked`: a person pressed "Check for updates",
/// so a failure is shown; otherwise it is only logged, and the last answer
/// stays on screen.
pub async fn check(app: &AppHandle, asked: bool) {
    let state = app.state::<App>();
    let updates = &state.updates;
    let Ok(_one) = updates.working.try_lock() else {
        return;
    };
    if updates.busy_installing() {
        return;
    }
    let before = updates.status();
    updates.set(UpdateStatus::Checking);
    let prereleases = state.engine.settings().prerelease_updates;
    match find(app, prereleases).await {
        Ok(Some(found)) => {
            let version = found.update.version.clone();
            let notes_url = found.notes_url.clone();
            if let Ok(mut slot) = updates.found.lock() {
                *slot = Some(found);
            }
            updates.set(UpdateStatus::Available {
                version,
                notes_url,
                can_install: !PUBLIC_KEY.trim().is_empty(),
            });
        }
        Ok(None) => {
            if let Ok(mut slot) = updates.found.lock() {
                *slot = None;
            }
            updates.set(UpdateStatus::Idle {
                checked_at: Some(unix_now()),
            });
        }
        Err(error) => {
            eprintln!("rox: could not check for updates: {error}");
            // Offline for a while, say: what was known still holds, above
            // all an update already found, which is still there to install.
            let known = matches!(
                before,
                UpdateStatus::Available { .. }
                    | UpdateStatus::Failed {
                        version: Some(_),
                        ..
                    }
            );
            updates.set(if asked && !known {
                UpdateStatus::Failed {
                    message: format!("Could not check for updates: {error}"),
                    version: None,
                    notes_url: None,
                }
            } else {
                before
            });
        }
    }
}

/// Download the update the last check found, wait for the drive to be
/// free, install it and open the new version.
pub async fn install(app: &AppHandle) {
    let state = app.state::<App>();
    let updates = &state.updates;
    let Ok(_one) = updates.working.try_lock() else {
        return;
    };
    let Some(Found { update, notes_url }) = updates.found.lock().ok().and_then(|f| f.clone())
    else {
        return;
    };
    let version = update.version.clone();
    let failed = |message: String| UpdateStatus::Failed {
        message,
        version: Some(version.clone()),
        notes_url: Some(notes_url.clone()),
    };
    if PUBLIC_KEY.trim().is_empty() {
        updates.set(failed(
            "This copy of RoxTheRipper cannot install updates itself. Download the new version from its release page."
                .to_owned(),
        ));
        return;
    }
    updates
        .cancel
        .store(false, std::sync::atomic::Ordering::SeqCst);

    updates.set(UpdateStatus::Downloading {
        version: version.clone(),
        downloaded: 0,
        total: None,
    });
    let mut downloaded: u64 = 0;
    let mut shown: u64 = 0;
    let bytes = update
        .download(
            |chunk, total| {
                downloaded += chunk as u64;
                // Every megabyte or so is plenty for a progress bar.
                if downloaded - shown >= 1 << 20 || total == Some(downloaded) {
                    shown = downloaded;
                    updates.set(UpdateStatus::Downloading {
                        version: version.clone(),
                        downloaded,
                        total,
                    });
                }
            },
            || {},
        )
        .await;
    let bytes = match bytes {
        Ok(bytes) => bytes,
        Err(error) => {
            updates.set(failed(format!(
                "Could not download version {version}: {error}"
            )));
            return;
        }
    };

    // Installing quits the app, which would stop a rip or a move part-way.
    // Take no new disc from now on, even with the drive free: installing
    // takes a while (on Linux it waits for a password), and the restart
    // would cut short a disc put in meanwhile. Then wait for what is under way.
    let was_paused = state.engine.snapshot().status.paused;
    state.engine.set_paused(true);
    let busy = || {
        waiting_for(
            // Paused filing waits for a person: it carries on after the
            // restart, where it was.
            state.engine.is_busy() || state.engine.is_filing_unheld(),
            state.is_organising(),
        )
    };
    let mut shown = busy();
    if let Some((disc, organising)) = shown {
        updates.set(UpdateStatus::Waiting {
            version: version.clone(),
            disc,
            organising,
        });
        while let Some(now) = busy() {
            // Say what it is waiting for as that changes: a rip that ends
            // while a folder is still being organised.
            if shown != Some(now) {
                shown = Some(now);
                updates.set(UpdateStatus::Waiting {
                    version: version.clone(),
                    disc: now.0,
                    organising: now.1,
                });
            }
            if updates.cancel.load(std::sync::atomic::Ordering::SeqCst) {
                if !was_paused {
                    state.engine.set_paused(false);
                }
                updates.set(UpdateStatus::Available {
                    version: version.clone(),
                    notes_url: notes_url.clone(),
                    can_install: true,
                });
                return;
            }
            tokio::time::sleep(IDLE_POLL).await;
        }
    }

    updates.set(UpdateStatus::Installing {
        version: version.clone(),
    });
    let installing = update.clone();
    let installed = tauri::async_runtime::spawn_blocking(move || installing.install(bytes)).await;
    match installed {
        // Windows never gets here: its installer takes over and the app has
        // already quit (see `on_before_exit` in `find`).
        Ok(Ok(())) => app.request_restart(),
        Ok(Err(error)) => {
            if !was_paused {
                state.engine.set_paused(false);
            }
            updates.set(failed(format!(
                "Could not install version {version}: {error}"
            )));
        }
        Err(error) => {
            if !was_paused {
                state.engine.set_paused(false);
            }
            updates.set(failed(format!(
                "Could not install version {version}: {error}"
            )));
        }
    }
}

/// What installing has to wait for, as (a disc, a folder being organised);
/// `None` when nothing is under way. Installing quits the app, which would
/// cut a rip, a filing or an Organise move short part-way through a file.
fn waiting_for(disc: bool, organising: bool) -> Option<(bool, bool)> {
    (disc || organising).then_some((disc, organising))
}

/// Stop waiting for a rip to finish before updating.
pub fn cancel(app: &AppHandle) {
    app.state::<App>()
        .updates
        .cancel
        .store(true, std::sync::atomic::Ordering::SeqCst);
}

/// The newest release to update to, if there is one newer than this build.
async fn find(app: &AppHandle, prereleases: bool) -> Result<Option<Found>, String> {
    let releases: Vec<Release> = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent("RoxTheRipper")
        .build()
        .map_err(|e| e.to_string())?
        .get(releases_url(app))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let current = Version::parse(current_version()).map_err(|e| e.to_string())?;
    let Some(pick) = newest(&releases, &current, prereleases) else {
        return Ok(None);
    };
    let manifest = pick
        .manifest
        .parse::<tauri::Url>()
        .map_err(|e: <tauri::Url as std::str::FromStr>::Err| e.to_string())?;
    let handle = app.clone();
    let newer_than = current.clone();
    let mut builder = app
        .updater_builder()
        .endpoints(vec![manifest])
        .map_err(|e| e.to_string())?
        .timeout(TIMEOUT)
        // The bundle's own version leaves out a release candidate's suffix.
        .version_comparator(move |_, release| release.version > newer_than)
        // On Windows the installer is started and the app quits at once,
        // without the usual way out: stop the engine first.
        .on_before_exit(move || crate::shut_down(&handle));
    if !PUBLIC_KEY.trim().is_empty() {
        builder = builder.pubkey(PUBLIC_KEY.trim());
    }
    let update = builder
        .build()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    Ok(update.map(|update| Found {
        update,
        notes_url: pick.page,
    }))
}

/// Testing: where the test copy of the app (see `tauri.test.conf.json`) reads
/// its list of releases, to try updating against a local server. A real
/// build always asks GitHub.
const ENV_TEST_RELEASES: &str = "ROX_TEST_RELEASES_URL";

/// Where the list of releases is read from.
fn releases_url(app: &AppHandle) -> String {
    let github = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    if !app.config().identifier.ends_with(".test") {
        return github;
    }
    std::env::var(ENV_TEST_RELEASES).unwrap_or(github)
}

/// A release as GitHub's API lists it, with only what is used here.
#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The release picked from GitHub's list.
#[derive(Debug, PartialEq)]
struct Pick {
    version: Version,
    /// Its `latest.json`.
    manifest: String,
    /// Its page.
    page: String,
}

/// The newest published release newer than `current` that carries an update
/// manifest. Pre-releases only when asked for; either way a release
/// candidate is older than its release, so trying one leads to the release.
fn newest(releases: &[Release], current: &Version, prereleases: bool) -> Option<Pick> {
    releases
        .iter()
        .filter(|r| !r.draft)
        .filter(|r| prereleases || !r.prerelease)
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.trim_start_matches('v')).ok()?;
            let manifest = r.assets.iter().find(|a| a.name == "latest.json")?;
            Some(Pick {
                version,
                manifest: manifest.browser_download_url.clone(),
                page: r.html_url.clone(),
            })
        })
        .filter(|pick| pick.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, prerelease: bool, manifest: bool) -> Release {
        Release {
            tag_name: tag.to_owned(),
            html_url: format!("https://github.com/{REPO}/releases/tag/{tag}"),
            draft: false,
            prerelease,
            assets: manifest
                .then(|| Asset {
                    name: "latest.json".to_owned(),
                    browser_download_url: format!(
                        "https://github.com/{REPO}/releases/download/{tag}/latest.json"
                    ),
                })
                .into_iter()
                .collect(),
        }
    }

    #[test]
    fn installing_waits_for_an_organise_move_as_for_a_disc() {
        assert_eq!(waiting_for(false, false), None);
        assert_eq!(waiting_for(true, false), Some((true, false)));
        assert_eq!(waiting_for(false, true), Some((false, true)));
        assert_eq!(waiting_for(true, true), Some((true, true)));
    }

    #[test]
    fn the_window_is_told_what_the_update_is_waiting_for() {
        let status = UpdateStatus::Waiting {
            version: "0.3.0".to_owned(),
            disc: false,
            organising: true,
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({
                "state": "waiting",
                "version": "0.3.0",
                "disc": false,
                "organising": true,
            })
        );
    }

    fn picked(releases: &[Release], current: &str, prereleases: bool) -> Option<String> {
        newest(releases, &Version::parse(current).unwrap(), prereleases)
            .map(|p| p.version.to_string())
    }

    #[test]
    fn the_newest_release_is_picked() {
        let releases = [
            release("v0.3.0-rc.1", true, true),
            release("v0.2.0", false, true),
            release("v0.1.0", false, true),
        ];
        assert_eq!(picked(&releases, "0.1.0", false).as_deref(), Some("0.2.0"));
        assert_eq!(
            picked(&releases, "0.1.0", true).as_deref(),
            Some("0.3.0-rc.1")
        );
        assert_eq!(picked(&releases, "0.2.0", false), None);
    }

    #[test]
    fn a_release_candidate_is_older_than_its_release() {
        let releases = [
            release("v0.2.0", false, true),
            release("v0.2.0-rc.2", true, true),
        ];
        assert_eq!(
            picked(&releases, "0.2.0-rc.1", true).as_deref(),
            Some("0.2.0")
        );
        assert_eq!(
            picked(&releases, "0.2.0-rc.1", false).as_deref(),
            Some("0.2.0")
        );
        assert_eq!(
            picked(&releases[1..], "0.2.0-rc.1", true).as_deref(),
            Some("0.2.0-rc.2")
        );
    }

    #[test]
    fn drafts_and_releases_without_a_manifest_are_passed_over() {
        let mut draft = release("v0.4.0", false, true);
        draft.draft = true;
        let releases = [
            draft,
            release("v0.3.0", false, false),
            release("v0.2.0", false, true),
        ];
        assert_eq!(picked(&releases, "0.1.0", false).as_deref(), Some("0.2.0"));
    }

    #[test]
    fn tags_that_are_not_versions_are_passed_over() {
        let releases = [
            release("nightly", false, true),
            release("v0.2.0", false, true),
        ];
        assert_eq!(picked(&releases, "0.1.0", false).as_deref(), Some("0.2.0"));
    }
}
