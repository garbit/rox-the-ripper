//! Build Jellyfin library paths.
//!
//! ```text
//! Movies/Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv
//! Shows/Friends (1994) [tmdbid-1668]/Season 02/Friends (1994) S02E03.mkv
//! ```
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

/// A film as it should appear in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieName<'a> {
    pub title: &'a str,
    pub year: Option<u32>,
    pub tmdb_id: u64,
}

/// A series as it should appear in the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesName<'a> {
    pub title: &'a str,
    pub year: Option<u32>,
    pub tmdb_id: u64,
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
    // Jellyfin skips hidden ones.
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

impl MovieName<'_> {
    /// `Title (Year) [tmdbid-N]`
    pub fn folder_name(&self) -> String {
        format!(
            "{} [tmdbid-{}]",
            base_name(self.title, self.year),
            self.tmdb_id
        )
    }

    /// Path of the film's file below the movies library root.
    ///
    /// `version` distinguishes several files for one film (`Widescreen`,
    /// `Extended`); Jellyfin groups them when each starts with the folder name.
    pub fn file_path(
        &self,
        library_root: &Path,
        version: Option<&str>,
        extension: &str,
    ) -> PathBuf {
        let folder = self.folder_name();
        let ext = clean_extension(extension);
        let file = match version.map(sanitize_component).filter(|v| v != "Untitled") {
            Some(version) => format!("{folder} - {version}.{ext}"),
            None => format!("{folder}.{ext}"),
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
            .join(self.folder_name())
            .join(kind.folder())
            .join(extra_file(name, extension))
    }
}

impl SeriesName<'_> {
    /// `Series (Year) [tmdbid-N]`
    pub fn folder_name(&self) -> String {
        format!(
            "{} [tmdbid-{}]",
            base_name(self.title, self.year),
            self.tmdb_id
        )
    }

    /// Path of an episode file below the shows library root.
    ///
    /// `last_episode` is set for a file holding several consecutive episodes,
    /// giving `S01E01-E02`. Season 0 is Jellyfin's home for specials.
    ///
    /// `episode_name`, when TMDB gives a real one, follows the code:
    /// `Friends (1994) S02E03 - The One with the Thumb.mkv`. Jellyfin reads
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
            .join(self.folder_name())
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
            .join(self.folder_name())
            .join(format!("Season {season:02}"))
            .join(kind.folder())
            .join(extra_file(name, extension))
    }
}

/// The kinds of bonus feature Jellyfin tells apart, each by its own folder
/// beside the film or inside the season.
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
    /// Jellyfin's name for the folder.
    pub fn folder(self) -> &'static str {
        match self {
            Self::Extras => "extras",
            Self::BehindTheScenes => "behind the scenes",
            Self::DeletedScenes => "deleted scenes",
            Self::Featurettes => "featurettes",
            Self::Interviews => "interviews",
            Self::Scenes => "scenes",
            Self::Shorts => "shorts",
            Self::Trailers => "trailers",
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
    fn movie_without_year_and_with_awkward_title() {
        let movie = MovieName {
            title: "Mission: Impossible",
            year: None,
            tmdb_id: 954,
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
