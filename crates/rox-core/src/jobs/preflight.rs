//! Setup checks: is everything in place to rip discs and file them?
//!
//! Checking only looks. The one check that writes anything is the staging
//! folder, where a small file is created and removed to prove it is writable.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::fsutil;
use crate::library::LIBRARY_MARKER;
use crate::platform;
use crate::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckId {
    Makemkv,
    Tmdb,
    Movies,
    /// The folder episodes are filed into.
    Shows,
    Staging,
    /// Whether the system opens a player by itself when a DVD goes in.
    Autoplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    /// Works, but something is likely to get in the way.
    Warning,
    /// Someone has to do something.
    Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub id: CheckId,
    pub status: CheckStatus,
    /// What exactly was found, for the user interface to put into words.
    pub code: &'static str,
    pub path: Option<PathBuf>,
    /// True when ripping cannot start until this passes.
    pub required: bool,
    /// For the staging folder: how much room its disk has, when that could
    /// be measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<Room>,
}

/// About as much as a DVD's film takes once ripped: a dual-layer disc holds
/// up to 8.5 GB, and most films come in under this.
pub const DVD_RIP_BYTES: u64 = 8_000_000_000;
/// About as much as a Blu-ray's film takes once ripped.
pub const BLURAY_RIP_BYTES: u64 = 40_000_000_000;

/// The room in the staging folder, and roughly how many discs' films fit.
/// A rip is refused when its film needs more than is free
/// ([`super::pipeline::PipelineError::NoRoom`]), so with no room for a DVD the
/// next DVD is likely to be refused, and with none for a Blu-ray the next
/// Blu-ray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Room {
    pub free_bytes: u64,
    pub dvds: u64,
    pub blurays: u64,
}

impl Room {
    pub fn with_free(free_bytes: u64) -> Self {
        Self {
            free_bytes,
            dvds: free_bytes / DVD_RIP_BYTES,
            blurays: free_bytes / BLURAY_RIP_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Preflight {
    pub checks: Vec<Check>,
    /// True when every required check passes.
    pub ready: bool,
}

pub fn preflight(settings: &Settings) -> Preflight {
    let mut checks = vec![
        makemkv(settings),
        tmdb(settings),
        library(CheckId::Movies, &settings.movies_dir),
        library(CheckId::Shows, &settings.shows_dir),
        staging(settings),
    ];
    checks.extend(autoplay());
    let ready = checks
        .iter()
        .all(|check| !check.required || check.status == CheckStatus::Ok);
    Preflight { checks, ready }
}

fn makemkv(settings: &Settings) -> Check {
    let explicit = settings.makemkvcon_path.as_deref();
    match platform::find_makemkvcon(explicit) {
        Some(path) => Check {
            id: CheckId::Makemkv,
            status: CheckStatus::Ok,
            code: "found",
            path: Some(path),
            required: true,
            room: None,
        },
        None => Check {
            id: CheckId::Makemkv,
            status: CheckStatus::Action,
            code: "not_found",
            path: explicit.map(Path::to_owned),
            required: true,
            room: None,
        },
    }
}

fn tmdb(settings: &Settings) -> Check {
    let set = settings
        .tmdb_credential
        .as_deref()
        .is_some_and(|c| !c.trim().is_empty());
    Check {
        id: CheckId::Tmdb,
        status: if set {
            CheckStatus::Ok
        } else {
            CheckStatus::Action
        },
        code: if set { "set" } else { "not_set" },
        path: None,
        required: true,
        room: None,
    }
}

/// A library folder, for films or for shows: there, and chosen in the app.
fn library(id: CheckId, root: &Path) -> Check {
    let (status, code) = match fsutil::reach(root) {
        // An unplugged drive, a share that is not connected, or one that
        // dropped while still mounted: making the folder would put it on the
        // system disk, or fail.
        fsutil::Reach::NotConnected(_) => (CheckStatus::Action, "not_connected"),
        fsutil::Reach::Absent | fsutil::Reach::NotAFolder => (CheckStatus::Action, "not_found"),
        fsutil::Reach::Folder => library_marked(root),
    };
    Check {
        id,
        status,
        code,
        path: Some(root.to_owned()),
        required: true,
        room: None,
    }
}

/// A library folder that is there: whether it was chosen in the app.
fn library_marked(root: &Path) -> (CheckStatus, &'static str) {
    if !root.join(LIBRARY_MARKER).is_file() {
        // The folder exists but was never chosen in the app. Filing into a
        // folder nobody picked is how files end up on the wrong disk.
        (CheckStatus::Action, "unmarked")
    } else {
        (CheckStatus::Ok, "ready")
    }
}

fn staging(settings: &Settings) -> Check {
    let dir = &settings.staging_dir;
    let (status, code) = if fsutil::missing_volume(dir).is_some() {
        // Its disk is unplugged. Whatever stands in its place, even a
        // folder of the same name, is on the system disk.
        (CheckStatus::Action, "not_found")
    } else if dir.is_dir() {
        if is_writable(dir) {
            (CheckStatus::Ok, "ready")
        } else {
            (CheckStatus::Action, "not_writable")
        }
    } else if dir.exists() {
        (CheckStatus::Action, "not_a_folder")
    } else if dir.ancestors().skip(1).any(Path::is_dir) {
        // Made on the first rip. (A path that is not on a removable disk
        // always reaches a folder that is there.)
        (CheckStatus::Ok, "will_create")
    } else {
        (CheckStatus::Action, "not_found")
    };
    Check {
        id: CheckId::Staging,
        status,
        code,
        path: Some(dir.clone()),
        required: true,
        // Nothing when its disk is unplugged: what would be measured is
        // the system disk.
        room: fsutil::free_for(dir).map(Room::with_free),
    }
}

fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".rox-write-test-{}", std::process::id()));
    let made = fs::write(&probe, b"").is_ok();
    let _ = fs::remove_file(&probe);
    made
}

/// macOS opens DVD Player when a film goes in unless told not to, and the
/// player then holds the drive. Other systems have no check yet.
fn autoplay() -> Option<Check> {
    let ignored = autoplay_ignored()?;
    Some(Check {
        id: CheckId::Autoplay,
        status: if ignored {
            CheckStatus::Ok
        } else {
            CheckStatus::Warning
        },
        code: if ignored { "ignored" } else { "not_ignored" },
        path: None,
        required: false,
        room: None,
    })
}

#[cfg(target_os = "macos")]
const DIGIHUB: &str = "com.apple.digihub";
#[cfg(target_os = "macos")]
const DVD_APPEARED: &str = "com.apple.digihub.dvd.video.appeared";

#[cfg(target_os = "macos")]
fn autoplay_ignored() -> Option<bool> {
    let output = std::process::Command::new("defaults")
        .args(["read", DIGIHUB, DVD_APPEARED])
        .output()
        .ok()?;
    // An unset key means the system default, which is to open DVD Player.
    Some(output.status.success() && says_ignore(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(not(target_os = "macos"))]
fn autoplay_ignored() -> Option<bool> {
    None
}

/// `defaults` prints the setting as `{ action = 1; }`; action 1 is "Ignore".
#[cfg(any(target_os = "macos", test))]
fn says_ignore(defaults_output: &str) -> bool {
    defaults_output
        .split(';')
        .filter_map(|part| part.split_once('='))
        .any(|(key, value)| key.trim().ends_with("action") && value.trim() == "1")
}

#[derive(Debug, thiserror::Error)]
pub enum AutoplayError {
    #[error("turning off DVD auto-play is not available on this system")]
    Unsupported,
    #[error("could not change the DVD setting: {0}")]
    Failed(String),
}

/// Tell macOS to do nothing when a video DVD is inserted.
///
/// Two steps, both needed: the setting was ignored on macOS 26 until
/// SystemUIServer (the menu bar's right-hand side) was restarted. It comes
/// straight back by itself.
#[cfg(target_os = "macos")]
pub fn ignore_dvd_autoplay() -> Result<(), AutoplayError> {
    use std::process::Command;

    let written = Command::new("defaults")
        .args(["write", DIGIHUB, DVD_APPEARED, "-dict", "action", "1"])
        .output()
        .map_err(|e| AutoplayError::Failed(e.to_string()))?;
    if !written.status.success() {
        return Err(AutoplayError::Failed(
            String::from_utf8_lossy(&written.stderr).trim().to_owned(),
        ));
    }
    // A failure here is not an error: the setting is saved and takes effect
    // at the next login.
    let _ = Command::new("killall").arg("SystemUIServer").output();
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn ignore_dvd_autoplay() -> Result<(), AutoplayError> {
    Err(AutoplayError::Unsupported)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::library::mark_library_root;

    fn check(preflight: &Preflight, id: CheckId) -> &Check {
        preflight.checks.iter().find(|c| c.id == id).unwrap()
    }

    fn settings_in(dir: &Path) -> Settings {
        Settings {
            movies_dir: dir.join("Movies"),
            shows_dir: dir.join("Shows"),
            staging_dir: dir.join("Staging"),
            tmdb_credential: None,
            makemkvcon_path: Some(dir.join("no-such-makemkvcon")),
            ..Settings::default()
        }
    }

    #[test]
    fn a_fresh_install_needs_everything() {
        let dir = TempDir::new().unwrap();
        let result = preflight(&settings_in(dir.path()));

        assert!(!result.ready);
        let makemkv = check(&result, CheckId::Makemkv);
        assert_eq!(
            (makemkv.status, makemkv.code),
            (CheckStatus::Action, "not_found")
        );
        assert_eq!(check(&result, CheckId::Tmdb).code, "not_set");
        assert_eq!(check(&result, CheckId::Movies).code, "not_found");
        assert_eq!(check(&result, CheckId::Shows).code, "not_found");
        // Staging is made on demand, so a missing folder is fine.
        let staging = check(&result, CheckId::Staging);
        assert_eq!(
            (staging.status, staging.code),
            (CheckStatus::Ok, "will_create")
        );
        assert!(
            !dir.path().join("Staging").exists(),
            "checking makes nothing"
        );
    }

    #[test]
    fn ready_when_every_required_check_passes() {
        let dir = TempDir::new().unwrap();
        let mut settings = settings_in(dir.path());
        settings.makemkvcon_path = Some(crate::platform::testing::runnable_makemkvcon(dir.path()));
        settings.tmdb_credential = Some("key".into());
        fs::create_dir_all(&settings.movies_dir).unwrap();
        fs::create_dir_all(&settings.staging_dir).unwrap();

        // A films folder that exists but was never chosen is not enough.
        let result = preflight(&settings);
        assert_eq!(check(&result, CheckId::Movies).code, "unmarked");
        assert!(!result.ready);

        mark_library_root(&settings.movies_dir).unwrap();
        // Nor are films alone: episodes need a chosen folder too.
        let result = preflight(&settings);
        assert_eq!(check(&result, CheckId::Movies).code, "ready");
        assert_eq!(check(&result, CheckId::Shows).code, "not_found");
        assert!(!result.ready);

        fs::create_dir_all(&settings.shows_dir).unwrap();
        mark_library_root(&settings.shows_dir).unwrap();
        let result = preflight(&settings);
        assert_eq!(check(&result, CheckId::Shows).code, "ready");
        assert_eq!(check(&result, CheckId::Staging).code, "ready");
        assert_eq!(check(&result, CheckId::Tmdb).code, "set");
        assert!(result.ready);
        // How much room staging has is measured, and only for staging.
        let room = check(&result, CheckId::Staging).room.expect("measured");
        assert_eq!(room, Room::with_free(room.free_bytes));
        assert!(
            result
                .checks
                .iter()
                .all(|c| c.id == CheckId::Staging || c.room.is_none())
        );
        // The write test cleans up after itself.
        assert_eq!(fs::read_dir(&settings.staging_dir).unwrap().count(), 0);
    }

    #[test]
    fn the_room_in_staging_is_counted_in_discs() {
        let room = Room::with_free(100_000_000_000);
        assert_eq!((room.dvds, room.blurays), (12, 2));
        let room = Room::with_free(DVD_RIP_BYTES - 1);
        assert_eq!((room.dvds, room.blurays), (0, 0));
        assert_eq!(Room::with_free(BLURAY_RIP_BYTES).blurays, 1);
    }

    #[test]
    fn a_blank_key_and_a_file_in_place_of_staging_are_caught() {
        let dir = TempDir::new().unwrap();
        let mut settings = settings_in(dir.path());
        settings.tmdb_credential = Some("   ".into());
        fs::write(&settings.staging_dir, b"not a folder").unwrap();

        let result = preflight(&settings);
        assert_eq!(check(&result, CheckId::Tmdb).code, "not_set");
        assert_eq!(check(&result, CheckId::Staging).code, "not_a_folder");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn folders_on_an_unplugged_disk_are_not_ticked() {
        let dir = TempDir::new().unwrap();
        let mut settings = settings_in(dir.path());
        let gone = Path::new("/Volumes/rox-test-no-such-disk");
        settings.movies_dir = gone.join("Films");
        settings.shows_dir = gone.join("TV");
        settings.staging_dir = gone.join("Staging");

        let result = preflight(&settings);
        for id in [CheckId::Movies, CheckId::Shows] {
            let library = check(&result, id);
            assert_eq!(
                (library.status, library.code),
                (CheckStatus::Action, "not_connected")
            );
        }
        let staging = check(&result, CheckId::Staging);
        assert_eq!(
            (staging.status, staging.code),
            (CheckStatus::Action, "not_found")
        );
        assert!(!result.ready);
    }

    #[test]
    fn reads_the_dvd_setting_as_macos_prints_it() {
        assert!(says_ignore("{\n    action = 1;\n}\n"));
        assert!(!says_ignore("{\n    action = 105;\n}\n"));
        assert!(!says_ignore(
            "{\n    action = 5;\n    otherapp = { path = \"/x\"; };\n}\n"
        ));
        assert!(!says_ignore(""));
    }
}
