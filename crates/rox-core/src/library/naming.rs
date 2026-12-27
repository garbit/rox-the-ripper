//! Build library paths, in the layout the user's media server reads.
//!
//! For Jellyfin:
//!
//! ```text
//! Movies/Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv
//! Shows/Friends (1994) [tmdbid-1668]/Season 02/Friends (1994) S02E03.mkv
//! ```
//!
//! For Plex the id tag is `{tmdb-634}`, a second cut of a film is an
//! edition (`… {tmdb-634} {edition-Extended Cut}.mkv`), and the folders for
//! bonus features have Plex's names (`Featurettes`, `Other`). Episode files
//! are named the same for both.
//!
//! Names are made safe for Windows on every system, because that is also what
//! network shares and external drives formatted elsewhere require.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_COMPONENT_CHARS: usize = 180;

const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Plex shows at most this much of an edition's name.
const MAX_EDITION_CHARS: usize = 32;

/// The media server the library is laid out for. Each reads its own form of
/// id tag, film versions and bonus-feature folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaServer {
    #[default]
    Jellyfin,
    Plex,
}

impl MediaServer {
    /// The name people know it by.
    pub fn label(self) -> &'static str {
        match self {
            Self::Jellyfin => "Jellyfin",
            Self::Plex => "Plex",
        }
    }

    /// `[tmdbid-634]` for Jellyfin, `{tmdb-634}` for Plex.
    fn id_tag(self, tmdb_id: u64) -> String {
        match self {
            Self::Jellyfin => format!("[tmdbid-{tmdb_id}]"),
            Self::Plex => format!("{{tmdb-{tmdb_id}}}"),
        }
    }
}

/// A film as it should appear in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieName<'a> {
    pub title: &'a str,
    pub year: Option<u32>,
    pub tmdb_id: u64,
    pub server: MediaServer,
}

/// A series as it should appear in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesName<'a> {
    pub title: &'a str,
    pub year: Option<u32>,
    pub tmdb_id: u64,
    pub server: MediaServer,
}

/// Make one path component safe on Windows, macOS and Linux.
pub fn sanitize_component(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ':' => {
                // "Mission: Impossible" -> "Mission - Impossible"; "2:22" -> "2-22"
                if chars.peek() == Some(&' ') {
                    out.push_str(" -");
                } else {
                    out.push('-');
                }
            }
            '/' | '\\' | '|' => out.push('-'),
            '"' => out.push('\''),
            '?' | '*' | '<' | '>' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }

    let collapsed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut cleaned: String = collapsed.chars().take(MAX_COMPONENT_CHARS).collect();
    while cleaned.ends_with(['.', ' ']) {
        cleaned.pop();
    }
    // A leading dot hides a file or folder (".hack//SIGN", ".45"), and
    // media servers skip hidden ones.
    let cleaned = cleaned
        .trim_start()
        .trim_start_matches('.')
        .trim_start()
        .to_owned();

    if cleaned.is_empty() {
        return "Untitled".to_owned();
    }
    let stem = cleaned.split('.').next().unwrap_or_default().to_lowercase();
    if RESERVED.contains(&stem.as_str()) {
        return format!("{cleaned}_");
    }
    cleaned
}

fn base_name(title: &str, year: Option<u32>) -> String {
    let title = sanitize_component(title);
    match year {
        Some(year) => format!("{title} ({year})"),
        None => title,
    }
}

fn clean_extension(extension: &str) -> String {
    let ext: String = extension
        .trim_start_matches('.')
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase();
    if ext.is_empty() {
        "mkv".to_owned()
    } else {
        ext
    }
}

/// The folder to file into, by name. Normally `name`, the one this app
/// would make. When the library has no such folder but already has one for
/// the same TMDB id under another name (made for the other media server,
/// or by other software), that one is used, so a film or series is never
/// split over two folders and what is already filed is found.
fn folder_in(library_root: &Path, name: String, tmdb_id: u64) -> String {
    if library_root.join(&name).is_dir() {
        return name;
    }
    super::shows::folder_with_id(library_root, tmdb_id)
        .and_then(|folder| Some(folder.file_name()?.to_str()?.to_owned()))
        .unwrap_or(name)
}

impl MovieName<'_> {
    /// `Title (Year) [tmdbid-N]`, or `Title (Year) {tmdb-N}` for Plex.
    pub fn folder_name(&self) -> String {
        format!(
            "{} {}",
            base_name(self.title, self.year),
            self.server.id_tag(self.tmdb_id)
        )
    }

    /// Path of the film's file below the movies library root. A folder the
    /// library already has for this film is used as it is named.
    ///
    /// `version` distinguishes several files for one film (`Widescreen`,
    /// `Extended`). Jellyfin groups them when each starts with the folder
    /// name and ` - `; Plex lists each as an edition from its
    /// `{edition-…}` tag (with Plex Pass; without, it still keeps them
    /// together as versions of the one film).
    pub fn file_path(
        &self,
        library_root: &Path,
        version: Option<&str>,
        extension: &str,
    ) -> PathBuf {
        let folder = folder_in(library_root, self.folder_name(), self.tmdb_id);
        self.file_in(library_root, folder, version, extension)
    }

    /// The path `file_path` gives when the library has no folder for the
    /// film yet, worked out without looking at the library: for a preview
    /// when the library's disk is too slow to answer.
    pub fn file_path_as_named(
        &self,
        library_root: &Path,
        version: Option<&str>,
        extension: &str,
    ) -> PathBuf {
        self.file_in(library_root, self.folder_name(), version, extension)
    }

    fn file_in(
        &self,
        library_root: &Path,
        folder: String,
        version: Option<&str>,
        extension: &str,
    ) -> PathBuf {
        let ext = clean_extension(extension);
        let version = version
            .map(|v| sanitize_component(&v.replace(['{', '}'], "")))
            .filter(|v| v != "Untitled");
        let file = match (version, self.server) {
            (Some(version), MediaServer::Jellyfin) => format!("{folder} - {version}.{ext}"),
            (Some(version), MediaServer::Plex) => {
                let edition: String = version.chars().take(MAX_EDITION_CHARS).collect();
                format!("{folder} {{edition-{}}}.{ext}", edition.trim_end())
            }
            (None, _) => format!("{folder}.{ext}"),
        };
        library_root.join(&folder).join(file)
    }

    /// Path of a bonus feature in the film's folder for its kind.
    pub fn extra_path(
        &self,
        library_root: &Path,
        kind: ExtraKind,
        name: &str,
        extension: &str,
    ) -> PathBuf {
        library_root
            .join(folder_in(library_root, self.folder_name(), self.tmdb_id))
            .join(kind.folder(self.server))
            .join(extra_file(name, extension))
    }
}

impl SeriesName<'_> {
    /// `Series (Year) [tmdbid-N]`, or `Series (Year) {tmdb-N}` for Plex.
    pub fn folder_name(&self) -> String {
        format!(
            "{} {}",
            base_name(self.title, self.year),
            self.server.id_tag(self.tmdb_id)
        )
    }

    /// Path of an episode file below the shows library root. A folder the
    /// library already has for this series is used as it is named.
    ///
    /// `last_episode` is set for a file holding several consecutive episodes,
    /// giving `S01E01-E02`. Season 0 is where both servers look for specials.
    ///
    /// `episode_name`, when TMDB gives a real one, follows the code:
    /// `Friends (1994) S02E03 - The One with the Thumb.mkv`. The server reads
    /// the code, and the name is there for people.
    pub fn episode_path(
        &self,
        library_root: &Path,
        season: u32,
        episode: u32,
        last_episode: Option<u32>,
        episode_name: Option<&str>,
        extension: &str,
    ) -> PathBuf {
        let range = match last_episode.filter(|last| *last > episode) {
            Some(last) => format!("E{episode:02}-E{last:02}"),
            None => format!("E{episode:02}"),
        };
        let code = format!("{} S{season:02}{range}", base_name(self.title, self.year));
        let file = match episode_name.and_then(|name| name_part(name, &code)) {
            Some(name) => format!("{code} - {name}.{}", clean_extension(extension)),
            None => format!("{code}.{}", clean_extension(extension)),
        };
        library_root
            .join(folder_in(library_root, self.folder_name(), self.tmdb_id))
            .join(format!("Season {season:02}"))
            .join(file)
    }

    /// Path of a bonus feature that came on a season's disc, in that
    /// season's folder for its kind.
    pub fn season_extra_path(
        &self,
        library_root: &Path,
        season: u32,
        kind: ExtraKind,
        name: &str,
        extension: &str,
    ) -> PathBuf {
        library_root
            .join(folder_in(library_root, self.folder_name(), self.tmdb_id))
            .join(format!("Season {season:02}"))
            .join(kind.folder(self.server))
            .join(extra_file(name, extension))
    }
}

/// The kinds of bonus feature Jellyfin and Plex tell apart, each by its own
/// folder beside the film or inside the season.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtraKind {
    /// Anything without a more specific kind.
    Extras,
    BehindTheScenes,
    DeletedScenes,
    Featurettes,
    Interviews,
    Scenes,
    Shorts,
    Trailers,
}

impl ExtraKind {
    /// The server's name for the folder.
    pub fn folder(self, server: MediaServer) -> &'static str {
        match (server, self) {
            (MediaServer::Jellyfin, Self::Extras) => "extras",
            (MediaServer::Jellyfin, Self::BehindTheScenes) => "behind the scenes",
            (MediaServer::Jellyfin, Self::DeletedScenes) => "deleted scenes",
            (MediaServer::Jellyfin, Self::Featurettes) => "featurettes",
            (MediaServer::Jellyfin, Self::Interviews) => "interviews",
            (MediaServer::Jellyfin, Self::Scenes) => "scenes",
            (MediaServer::Jellyfin, Self::Shorts) => "shorts",
            (MediaServer::Jellyfin, Self::Trailers) => "trailers",
            // Plex has no "extras" folder; "Other" is its catch-all.
            (MediaServer::Plex, Self::Extras) => "Other",
            (MediaServer::Plex, Self::BehindTheScenes) => "Behind The Scenes",
            (MediaServer::Plex, Self::DeletedScenes) => "Deleted Scenes",
            (MediaServer::Plex, Self::Featurettes) => "Featurettes",
            (MediaServer::Plex, Self::Interviews) => "Interviews",
            (MediaServer::Plex, Self::Scenes) => "Scenes",
            (MediaServer::Plex, Self::Shorts) => "Shorts",
            (MediaServer::Plex, Self::Trailers) => "Trailers",
        }
    }
}

/// An episode's name made safe for a file name, and short enough that
/// `<code> - <name>.<ext>` stays within the length every system allows.
/// `None` for TMDB's stand-ins ("Episode 3") and for names with no room.
fn name_part(name: &str, code: &str) -> Option<String> {
    let lower = name.trim().to_lowercase();
    let stand_in = lower
        .strip_prefix("episode")
        .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()));
    if lower.is_empty() || stand_in {
        return None;
    }
    // Room for the code, " - " and a five-character extension.
    let room = MAX_COMPONENT_CHARS.checked_sub(code.chars().count() + 3 + 6)?;
    let name = sanitize_component(name);
    let short: String = name.chars().take(room).collect();
    let short = short.trim_end_matches(['.', ' ']).to_owned();
    (!short.is_empty() && short != "Untitled").then_some(short)
}

fn extra_file(name: &str, extension: &str) -> String {
    format!(
        "{}.{}",
        sanitize_component(name),
        clean_extension(extension)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_windows_illegal_characters() {
        assert_eq!(
            sanitize_component("Mission: Impossible"),
            "Mission - Impossible"
        );
        assert_eq!(sanitize_component("2:22"), "2-22");
        assert_eq!(sanitize_component("Face/Off"), "Face-Off");
        assert_eq!(
            sanitize_component("Who Framed Roger Rabbit?"),
            "Who Framed Roger Rabbit"
        );
        assert_eq!(sanitize_component("The \"Burbs\""), "The 'Burbs'");
        assert_eq!(sanitize_component("M*A*S*H"), "MASH");
        assert_eq!(sanitize_component("a<b>c|d\\e"), "abc-d-e");
        assert_eq!(sanitize_component("tab\there\u{0}"), "tabhere");
    }

    #[test]
    fn trims_and_collapses() {
        assert_eq!(sanitize_component("  Heat   "), "Heat");
        assert_eq!(
            sanitize_component("Tomorrow Never Dies..."),
            "Tomorrow Never Dies"
        );
        assert_eq!(sanitize_component("A    B"), "A B");
        assert_eq!(sanitize_component("Dr. Strangelove"), "Dr. Strangelove");
    }

    #[test]
    fn names_never_start_with_a_dot() {
        assert_eq!(sanitize_component(".hack//SIGN"), "hack--SIGN");
        assert_eq!(sanitize_component(". 45"), "45");
        assert_eq!(sanitize_component("..."), "Untitled");
    }

    #[test]
    fn empty_and_reserved_names() {
        assert_eq!(sanitize_component(""), "Untitled");
        assert_eq!(sanitize_component("???"), "Untitled");
        assert_eq!(sanitize_component("CON"), "CON_");
        assert_eq!(sanitize_component("nul"), "nul_");
        assert_eq!(sanitize_component("Aux.Power"), "Aux.Power_");
        assert_eq!(sanitize_component("Conair"), "Conair");
    }

    #[test]
    fn long_names_are_capped() {
        let long = "x".repeat(400);
        assert_eq!(
            sanitize_component(&long).chars().count(),
            MAX_COMPONENT_CHARS
        );
    }

    #[test]
    fn keeps_unicode() {
        assert_eq!(sanitize_component("Amélie"), "Amélie");
        assert_eq!(sanitize_component("千と千尋の神隠し"), "千と千尋の神隠し");
    }

    #[test]
    fn movie_paths() {
        let movie = MovieName {
            title: "Bridget Jones's Diary",
            year: Some(2001),
            tmdb_id: 634,
            server: MediaServer::Jellyfin,
        };
        assert_eq!(
            movie.folder_name(),
            "Bridget Jones's Diary (2001) [tmdbid-634]"
        );
        assert_eq!(
            movie.file_path(Path::new("/lib/Movies"), None, "mkv"),
            Path::new(
                "/lib/Movies/Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv"
            )
        );
        assert_eq!(
            movie.file_path(Path::new("/lib/Movies"), Some("Widescreen"), ".MKV"),
            Path::new(
                "/lib/Movies/Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634] - Widescreen.mkv"
            )
        );
        assert_eq!(
            movie.extra_path(
                Path::new("/lib/Movies"),
                ExtraKind::Extras,
                "Extra 1",
                "mkv"
            ),
            Path::new("/lib/Movies/Bridget Jones's Diary (2001) [tmdbid-634]/extras/Extra 1.mkv")
        );
    }

    #[test]
    fn plex_paths() {
        let movie = MovieName {
            title: "Bridget Jones's Diary",
            year: Some(2001),
            tmdb_id: 634,
            server: MediaServer::Plex,
        };
        let root = Path::new("/lib/Movies");
        assert_eq!(
            movie.file_path(root, None, "mkv"),
            Path::new(
                "/lib/Movies/Bridget Jones's Diary (2001) {tmdb-634}/Bridget Jones's Diary (2001) {tmdb-634}.mkv"
            )
        );
        // A second cut is an edition, with braces of its own taken out and
        // the name kept within what Plex shows.
        assert_eq!(
            movie.file_path(root, Some("Extended {Cut}"), "mkv"),
            Path::new(
                "/lib/Movies/Bridget Jones's Diary (2001) {tmdb-634}/Bridget Jones's Diary (2001) {tmdb-634} {edition-Extended Cut}.mkv"
            )
        );
        let long = movie.file_path(root, Some(&"Very Long Edition Name ".repeat(4)), "mkv");
        assert!(
            long.ends_with(
                "Bridget Jones's Diary (2001) {tmdb-634} {edition-Very Long Edition Name Very Long}.mkv"
            ),
            "{long:?}"
        );
        assert_eq!(
            movie.extra_path(root, ExtraKind::Extras, "Extra 1", "mkv"),
            Path::new("/lib/Movies/Bridget Jones's Diary (2001) {tmdb-634}/Other/Extra 1.mkv")
        );
        assert_eq!(
            movie.extra_path(root, ExtraKind::BehindTheScenes, "Making Of", "mkv"),
            Path::new(
                "/lib/Movies/Bridget Jones's Diary (2001) {tmdb-634}/Behind The Scenes/Making Of.mkv"
            )
        );

        let series = SeriesName {
            title: "Friends",
            year: Some(1994),
            tmdb_id: 1668,
            server: MediaServer::Plex,
        };
        let root = Path::new("/lib/Shows");
        assert_eq!(
            series.episode_path(root, 1, 1, Some(2), Some("Pilot"), "mkv"),
            Path::new(
                "/lib/Shows/Friends (1994) {tmdb-1668}/Season 01/Friends (1994) S01E01-E02 - Pilot.mkv"
            )
        );
        assert_eq!(
            series.season_extra_path(root, 2, ExtraKind::DeletedScenes, "Gag Reel", "mkv"),
            Path::new(
                "/lib/Shows/Friends (1994) {tmdb-1668}/Season 02/Deleted Scenes/Gag Reel.mkv"
            )
        );
    }

    #[test]
    fn a_folder_the_library_already_has_is_used_as_it_is_named() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        // Filed for Jellyfin, then the setting changed to Plex.
        std::fs::create_dir(root.join("Heat (1995) [tmdbid-949]")).unwrap();
        std::fs::create_dir(root.join("Renamed By Hand {tmdb-1668}")).unwrap();
        // Another film whose id merely starts the same way.
        std::fs::create_dir(root.join("Other (2000) [tmdbid-9490]")).unwrap();

        let heat = MovieName {
            title: "Heat",
            year: Some(1995),
            tmdb_id: 949,
            server: MediaServer::Plex,
        };
        assert_eq!(
            heat.file_path(root, None, "mkv"),
            root.join("Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv")
        );
        assert_eq!(
            heat.extra_path(root, ExtraKind::Trailers, "Trailer", "mkv"),
            root.join("Heat (1995) [tmdbid-949]/Trailers/Trailer.mkv")
        );
        // The name this app would give is unchanged; only filing follows
        // what is there.
        assert_eq!(heat.folder_name(), "Heat (1995) {tmdb-949}");
        // Without looking, it is the name this app would give.
        assert_eq!(
            heat.file_path_as_named(root, Some("Extended"), "mkv"),
            root.join("Heat (1995) {tmdb-949}/Heat (1995) {tmdb-949} {edition-Extended}.mkv")
        );
        assert_eq!(
            heat.file_path_as_named(root, Some("Extended"), "mkv"),
            heat.file_path(&root.join("empty"), Some("Extended"), "mkv")
                .strip_prefix(root.join("empty"))
                .map(|p| root.join(p))
                .unwrap()
        );

        let friends = SeriesName {
            title: "Friends",
            year: Some(1994),
            tmdb_id: 1668,
            server: MediaServer::Jellyfin,
        };
        assert_eq!(
            friends.episode_path(root, 2, 3, None, None, "mkv"),
            root.join("Renamed By Hand {tmdb-1668}/Season 02/Friends (1994) S02E03.mkv")
        );

        // With its own folder present, that one wins.
        std::fs::create_dir(root.join("Heat (1995) {tmdb-949}")).unwrap();
        assert_eq!(
            heat.file_path(root, None, "mkv"),
            root.join("Heat (1995) {tmdb-949}/Heat (1995) {tmdb-949}.mkv")
        );
        // A film the library does not have gets a new folder.
        let alien = MovieName {
            title: "Alien",
            year: Some(1979),
            tmdb_id: 348,
            server: MediaServer::Plex,
        };
        assert_eq!(
            alien.file_path(root, None, "mkv"),
            root.join("Alien (1979) {tmdb-348}/Alien (1979) {tmdb-348}.mkv")
        );
    }

    #[test]
    fn movie_without_year_and_with_awkward_title() {
        let movie = MovieName {
            title: "Mission: Impossible",
            year: None,
            tmdb_id: 954,
            server: MediaServer::Jellyfin,
        };
        assert_eq!(
            movie.file_path(Path::new("Movies"), None, "mp4"),
            Path::new(
                "Movies/Mission - Impossible [tmdbid-954]/Mission - Impossible [tmdbid-954].mp4"
            )
        );
    }

    #[test]
    fn episode_paths() {
        let series = SeriesName {
            title: "Friends",
            year: Some(1994),
            tmdb_id: 1668,
            server: MediaServer::Jellyfin,
        };
        let root = Path::new("/lib/Shows");
        assert_eq!(
            series.episode_path(root, 2, 3, None, None, "mkv"),
            Path::new(
                "/lib/Shows/Friends (1994) [tmdbid-1668]/Season 02/Friends (1994) S02E03.mkv"
            )
        );
        assert_eq!(
            series.episode_path(root, 1, 1, Some(2), None, "mkv"),
            Path::new(
                "/lib/Shows/Friends (1994) [tmdbid-1668]/Season 01/Friends (1994) S01E01-E02.mkv"
            )
        );
        assert_eq!(
            series.episode_path(root, 0, 4, Some(4), None, "mkv"),
            Path::new(
                "/lib/Shows/Friends (1994) [tmdbid-1668]/Season 00/Friends (1994) S00E04.mkv"
            )
        );
        assert_eq!(
            series.episode_path(root, 12, 104, None, None, ""),
            Path::new(
                "/lib/Shows/Friends (1994) [tmdbid-1668]/Season 12/Friends (1994) S12E104.mkv"
            )
        );
        assert_eq!(
            series.episode_path(root, 2, 3, None, Some("The One with the Thumb"), "mkv"),
            Path::new(
                "/lib/Shows/Friends (1994) [tmdbid-1668]/Season 02/Friends (1994) S02E03 - The One with the Thumb.mkv"
            )
        );
        // TMDB's stand-in names add nothing; unsafe characters are tidied.
        assert_eq!(
            series.episode_path(root, 2, 3, None, Some("Episode 3"), "mkv"),
            series.episode_path(root, 2, 3, None, None, "mkv"),
        );
        assert!(
            series
                .episode_path(root, 1, 1, None, Some("Who? What: Why"), "mkv")
                .ends_with("Friends (1994) S01E01 - Who What - Why.mkv")
        );
        let long = "A".repeat(400);
        let path = series.episode_path(root, 1, 1, None, Some(&long), "mkv");
        assert!(path.file_name().unwrap().len() <= MAX_COMPONENT_CHARS);
        assert_eq!(
            series.season_extra_path(root, 2, ExtraKind::DeletedScenes, "Gag Reel: Part 1", "mkv"),
            Path::new(
                "/lib/Shows/Friends (1994) [tmdbid-1668]/Season 02/deleted scenes/Gag Reel - Part 1.mkv"
            )
        );
    }
}
