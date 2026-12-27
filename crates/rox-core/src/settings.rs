//! User settings, stored as JSON so the app and the CLI read the same file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fsutil::{Access, write_atomic};
use crate::library::MediaServer;
use crate::makemkv::{DEFAULT_MIN_LENGTH_SECS, TrackPolicy};

const APP_DIR: &str = "rox-the-ripper";
const DEFAULT_FOLDER: &str = "RoxTheRipper";
/// The default folder's name before the app was called RoxTheRipper.
const OLD_DEFAULT_FOLDER: &str = "Rox the Ripper";

/// The default home for the library: the old folder when it is already in
/// use, so a setup that never saved its folders keeps finding its library
/// and its rips in staging; otherwise the current name.
fn default_base(videos: &Path) -> PathBuf {
    let old = videos.join(OLD_DEFAULT_FOLDER);
    let new = videos.join(DEFAULT_FOLDER);
    if old.is_dir() && !new.exists() {
        old
    } else {
        new
    }
}
const FALLBACK_LANGUAGE: &str = "en-US";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The media server the library is for: it decides how folders and
    /// files are named.
    pub media_server: MediaServer,
    /// The server's movies library.
    pub movies_dir: PathBuf,
    /// The server's shows library.
    pub shows_dir: PathBuf,
    /// Where rips are written before they are identified and filed. Should be
    /// on a local disk.
    pub staging_dir: PathBuf,
    /// TMDB v3 API key or v4 read access token.
    pub tmdb_credential: Option<String>,
    /// Language for titles, as an IETF tag such as `en-GB`.
    pub language: String,
    /// Path to `makemkvcon`; found automatically when unset.
    pub makemkvcon_path: Option<PathBuf>,
    pub min_length_secs: u32,
    /// Which audio and subtitle tracks to keep.
    pub tracks: TrackPolicy,
    pub auto_eject: bool,
    pub open_tray_when_idle: bool,
    pub compress: bool,
    /// Rip a film's or season's bonus features too, filed in its extras folders.
    pub extras: bool,
    /// Rip every cut of a film a disc holds, each filed as a version of it.
    /// Off, only the film itself is ripped and its other cuts are offered
    /// while it copies.
    pub other_cuts: bool,
    /// Copy each DVD whole, decrypted, before reading it, and scan and rip
    /// from that copy. MakeMKV then works out the disc's keys once rather
    /// than twice, which saves ten minutes on some discs; but the whole disc
    /// is copied, extras and all, and it needs that much room in staging.
    pub unlock_once: bool,
    /// Look discs up on TheDiscDB by a fingerprint of their files. Off unless
    /// the user turns it on, as it tells TheDiscDB which disc is in the drive.
    pub discdb: bool,
    /// Jellyfin server to ask to look for new files after filing, such as
    /// `http://192.168.1.10:8096`.
    pub jellyfin_url: Option<String>,
    /// API key made in Jellyfin's dashboard (Administration → API Keys).
    pub jellyfin_api_key: Option<String>,
    /// Plex server to ask to look for new files after filing, such as
    /// `http://192.168.1.10:32400`. Set by signing in with Plex.
    pub plex_url: Option<String>,
    /// The Plex server's access token, from signing in with Plex.
    pub plex_token: Option<String>,
    /// How this copy of the app names itself to Plex. Made once, at the
    /// first sign-in, and kept so Plex sees one device rather than many.
    pub plex_client_id: Option<String>,
    /// Address that receives a JSON message whenever a desktop notification
    /// is shown: a disc filed, needing review, or failing.
    pub webhook_url: Option<String>,
    /// The person's own OpenSubtitles API key. With it, a TV disc that
    /// cannot be placed can be worked out from its subtitles, when asked.
    pub opensubtitles_api_key: Option<String>,
    /// The person's OpenSubtitles account, which the service wants before
    /// it hands out files.
    pub opensubtitles_username: Option<String>,
    pub opensubtitles_password: Option<String>,
    /// Set once first-run setup has been finished in the desktop app. Until
    /// then the app does not touch the drive.
    pub setup_done: bool,
    /// Let the desktop app look for a newer version now and then. It only
    /// says so: nothing is downloaded until the person asks.
    pub check_for_updates: bool,
    /// Offer pre-releases (release candidates) as updates too.
    pub prerelease_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let videos = dirs::video_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let base = default_base(&videos);
        Self {
            media_server: MediaServer::default(),
            movies_dir: base.join("Movies"),
            shows_dir: base.join("Shows"),
            staging_dir: base.join("Staging"),
            tmdb_credential: None,
            language: system_language(),
            makemkvcon_path: None,
            min_length_secs: DEFAULT_MIN_LENGTH_SECS,
            tracks: TrackPolicy::default(),
            auto_eject: true,
            open_tray_when_idle: true,
            compress: false,
            extras: false,
            other_cuts: false,
            unlock_once: false,
            discdb: false,
            jellyfin_url: None,
            jellyfin_api_key: None,
            plex_url: None,
            plex_token: None,
            plex_client_id: None,
            webhook_url: None,
            opensubtitles_api_key: None,
            opensubtitles_username: None,
            opensubtitles_password: None,
            setup_done: false,
            check_for_updates: true,
            prerelease_updates: false,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("could not read settings at {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the settings file at {path} is not valid: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not save settings to {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl Settings {
    /// Standard location of the settings file for this user.
    pub fn default_path() -> Option<PathBuf> {
        Some(dirs::config_dir()?.join(APP_DIR).join("settings.json"))
    }

    /// Load settings. A missing file gives the defaults; missing fields are
    /// filled from the defaults, so older files keep working.
    pub fn load(path: &Path) -> Result<Self, SettingsError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => {
                return Err(SettingsError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        serde_json::from_str(&text).map_err(|source| SettingsError::Parse {
            path: path.to_owned(),
            source,
        })
    }

    /// Save settings, replacing the file in one step so a crash cannot leave
    /// it half-written.
    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        let write = || -> io::Result<()> {
            let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
            // It holds API keys: private from the moment it is created.
            write_atomic(path, json.as_bytes(), Access::Private)
        };
        write().map_err(|source| SettingsError::Write {
            path: path.to_owned(),
            source,
        })
    }
}

/// The user's language as an IETF tag such as `en-GB`.
///
/// The operating system is asked first. Environment variables come second:
/// on macOS a terminal often has `LANG=C.UTF-8` while the system is set to
/// British English, and going by the terminal would give American titles.
pub fn system_language() -> String {
    sys_locale::get_locale()
        .as_deref()
        .and_then(language_tag)
        .or_else(|| {
            ["LC_ALL", "LC_MESSAGES", "LANG"]
                .iter()
                .filter_map(|var| std::env::var(var).ok())
                .find_map(|value| language_tag(&value))
        })
        .unwrap_or_else(|| FALLBACK_LANGUAGE.to_owned())
}

/// Convert a locale (`en_GB.UTF-8`, `en-GB`, `zh-Hans-CN`) into a
/// language-region tag (`en-GB`). Locales with no region give `None`.
fn language_tag(locale: &str) -> Option<String> {
    let name = locale.split(['.', '@']).next()?;
    let mut parts = name.split(['_', '-']);
    let language = parts.next()?;
    // The region is the first two-letter upper-case part; a four-letter
    // script such as "Hans" may sit between it and the language.
    let region = parts.find(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_uppercase()))?;
    let valid =
        (2..=3).contains(&language.len()) && language.chars().all(|c| c.is_ascii_lowercase());
    valid.then(|| format!("{language}-{region}"))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn missing_file_gives_defaults() {
        let dir = TempDir::new().unwrap();
        let settings = Settings::load(&dir.path().join("none.json")).unwrap();
        assert_eq!(settings, Settings::default());
        // Which name depends on this computer: see the test below.
        let base = settings.movies_dir.parent().unwrap();
        assert!(base.ends_with(DEFAULT_FOLDER) || base.ends_with(OLD_DEFAULT_FOLDER));
        assert_eq!(settings.shows_dir, base.join("Shows"));
        assert!(!settings.compress);
        assert!(!settings.extras);
        assert!(!settings.other_cuts);
        assert_eq!(settings.min_length_secs, DEFAULT_MIN_LENGTH_SECS);
    }

    #[test]
    fn round_trips_and_creates_its_folder() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("nested/settings.json");
        let settings = Settings {
            movies_dir: "/Volumes/Media/Movies".into(),
            tmdb_credential: Some("secret".into()),
            language: "en-GB".into(),
            compress: true,
            other_cuts: true,
            ..Settings::default()
        };

        settings.save(&path).unwrap();

        assert_eq!(Settings::load(&path).unwrap(), settings);
        let beside = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(beside, 1, "nothing is left from the writing");
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.json");
        Settings::default().save(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn partial_file_is_filled_from_defaults() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"language": "fr-FR", "unknown_future_field": 1}"#).unwrap();
        let settings = Settings::load(&path).unwrap();
        assert_eq!(settings.language, "fr-FR");
        assert_eq!(settings.movies_dir, Settings::default().movies_dir);
    }

    #[test]
    fn invalid_file_is_an_error_not_a_silent_reset() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{not json").unwrap();
        assert!(matches!(
            Settings::load(&path),
            Err(SettingsError::Parse { .. })
        ));
    }

    #[test]
    fn system_language_is_a_language_region_tag() {
        let tag = system_language();
        let (language, region) = tag.split_once('-').expect("language-region");
        assert!((2..=3).contains(&language.len()), "{tag}");
        assert_eq!(region.len(), 2, "{tag}");
    }

    #[test]
    fn locale_to_language_tag() {
        assert_eq!(language_tag("en_GB.UTF-8").as_deref(), Some("en-GB"));
        assert_eq!(language_tag("de_DE").as_deref(), Some("de-DE"));
        assert_eq!(language_tag("sr_RS@latin").as_deref(), Some("sr-RS"));
        assert_eq!(language_tag("en-GB").as_deref(), Some("en-GB"));
        assert_eq!(language_tag("zh-Hans-CN").as_deref(), Some("zh-CN"));
        assert_eq!(language_tag("en"), None);
        assert_eq!(language_tag("C.UTF-8"), None);
        assert_eq!(language_tag("C"), None);
        assert_eq!(language_tag("POSIX"), None);
        assert_eq!(language_tag(""), None);
    }

    #[test]
    fn an_existing_folder_from_before_the_rename_stays_the_default() {
        let dir = tempfile::TempDir::new().unwrap();
        assert_eq!(default_base(dir.path()), dir.path().join("RoxTheRipper"));
        std::fs::create_dir(dir.path().join("Rox the Ripper")).unwrap();
        assert_eq!(default_base(dir.path()), dir.path().join("Rox the Ripper"));
    }
}
