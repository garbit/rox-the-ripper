//! What the library already holds, read from its folders.
//!
//! Folder and file names follow Jellyfin's or Plex's layout, which is what
//! this app writes: `Title (Year) [tmdbid-N]/…` (or `{tmdb-N}`) for films and
//! `Series (Year) [tmdbid-N]/Season 02/… S02E03.mkv` for episodes. Anything
//! else is still listed, without an id, so it can be organised.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::mover::LIBRARY_MARKER;
use super::shows::find_episode_code;
use crate::media::{ProbeError, is_video_file, probe};

/// Folder names Jellyfin or Plex treats as extras rather than the film
/// itself, in lower case.
const EXTRAS: &[&str] = &[
    "extras",
    "featurettes",
    "behind the scenes",
    "deleted scenes",
    "interviews",
    "scenes",
    "shorts",
    "trailers",
    "samples",
    "clips",
    "other",
];

/// Title, year and TMDB id read from a name such as
/// `Bridget Jones's Diary (2001) [tmdbid-634]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameParts {
    pub title: String,
    pub year: Option<u32>,
    pub tmdb_id: Option<u64>,
}

pub fn parse_name(name: &str) -> NameParts {
    let mut rest = name.trim().to_owned();
    let mut tmdb_id = None;
    // Provider tags in [], () or {}.
    loop {
        // ASCII-only case folding keeps byte positions the same as in
        // `rest`; full lower-casing changes the length of letters like `İ`,
        // and the id would then be read from the wrong place.
        let lower = rest.to_ascii_lowercase();
        let Some(at) = ["[tmdbid-", "(tmdbid-", "{tmdbid-", "[tmdb-", "{tmdb-"]
            .iter()
            .filter_map(|tag| lower.find(tag).map(|i| (i, tag.len())))
            .min()
        else {
            break;
        };
        let digits: String = rest[at.0 + at.1..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        let end = rest[at.0..]
            .find([']', ')', '}'])
            .map_or(rest.len(), |e| at.0 + e + 1);
        tmdb_id = tmdb_id.or_else(|| digits.parse().ok());
        rest.replace_range(at.0..end, "");
    }
    // Other provider tags, and Plex's edition tag, carry no TMDB id; drop
    // them from the title.
    for tag in [
        "[imdbid-",
        "[tvdbid-",
        "{imdb-",
        "{tvdb-",
        "{imdbid-",
        "{tvdbid-",
        "{edition-",
    ] {
        while let Some(at) = rest.to_ascii_lowercase().find(tag) {
            let end = rest[at..]
                .find([']', '}'])
                .map_or(rest.len(), |e| at + e + 1);
            rest.replace_range(at..end, "");
        }
    }
    let mut year = None;
    let trimmed = rest.trim_end();
    if trimmed.ends_with(')')
        && let Some(open) = trimmed.rfind('(')
    {
        let inside = &trimmed[open + 1..trimmed.len() - 1];
        if inside.len() == 4 && inside.chars().all(|c| c.is_ascii_digit()) {
            year = inside.parse().ok();
            rest.truncate(open);
        }
    }
    NameParts {
        title: rest.trim().trim_end_matches(['-', ' ']).to_owned(),
        year,
        tmdb_id,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub duration_secs: Option<u32>,
    /// Seconds since the Unix epoch the file was last written.
    pub added_unix: u64,
    /// The picture's height in pixels, which says what disc it came from:
    /// 480 or 576 for a DVD, 1080 for a Blu-ray.
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilmEntry {
    pub folder: PathBuf,
    #[serde(flatten)]
    pub name: NameParts,
    /// The film's files: usually one, more for several versions.
    pub files: Vec<VideoFile>,
    pub extras: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeEntry {
    pub episode: u32,
    pub last_episode: u32,
    pub file: VideoFile,
    /// Other files holding the same episode (a second version, or a copy in
    /// another folder of the same show).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<VideoFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeasonEntry {
    pub number: u32,
    pub episodes: Vec<EpisodeEntry>,
    /// Episode numbers between the first and last held that are not there.
    pub gaps: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShowEntry {
    /// The show's main folder: the one carrying its TMDB id, if any does.
    pub folder: PathBuf,
    /// Every folder the show was found in, main one first. More than one
    /// when the same show is spread over several folders.
    pub folders: Vec<PathBuf>,
    #[serde(flatten)]
    pub name: NameParts,
    pub seasons: Vec<SeasonEntry>,
    /// Videos in the show's folders not named as an episode (no `S01E02`
    /// or `1x02`), so not counted in any season.
    pub unrecognised: u32,
    /// The tallest picture among those videos, so a show with nothing named
    /// yet can still be told as from DVD or Blu-ray.
    #[serde(default)]
    pub unrecognised_height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalogue {
    pub films: Vec<FilmEntry>,
    pub shows: Vec<ShowEntry>,
    /// Library folders that could not be read (unplugged drive, missing share).
    pub unavailable: Vec<PathBuf>,
}

/// Read both libraries. Only headers of video files are read, so this is quick.
pub fn scan_catalogue(movies: &Path, shows: &Path) -> Catalogue {
    let mut unavailable = Vec::new();
    let mut films = Vec::new();
    match subfolders(movies) {
        Some(folders) => films.extend(folders.iter().filter_map(|f| film(f))),
        None => unavailable.push(movies.to_owned()),
    }
    let mut series = Vec::new();
    match subfolders(shows) {
        Some(folders) => series.extend(folders.iter().filter_map(|f| show(f))),
        None => unavailable.push(shows.to_owned()),
    }
    let mut series = merge_same_shows(series);
    // Loose video files at the top of the films folder are films too.
    films.extend(loose_videos(movies).into_iter().map(|file| FilmEntry {
        folder: movies.to_owned(),
        name: parse_name(&stem(&file.path)),
        files: vec![file],
        extras: 0,
    }));
    let key = |name: &NameParts| sort_key(&name.title);
    films.sort_by_key(|f| key(&f.name));
    series.sort_by_key(|s| key(&s.name));
    Catalogue {
        films,
        shows: series,
        unavailable,
    }
}

/// Title with a leading article moved out of the way, for sorting.
fn sort_key(title: &str) -> String {
    let lower = title.to_lowercase();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = lower.strip_prefix(article) {
            return rest.to_owned();
        }
    }
    lower
}

fn subfolders(dir: &Path) -> Option<Vec<PathBuf>> {
    let mut folders: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(is_dir)
        .map(|e| e.path())
        .filter(|p| !hidden(p))
        .collect();
    folders.sort();
    Some(folders)
}

fn loose_videos(dir: &Path) -> Vec<VideoFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<VideoFile> = entries
        .flatten()
        .filter(|e| {
            let path = e.path();
            !hidden(&path) && is_video_file(&path) && is_file(e)
        })
        .filter_map(|e| video(&e.path()))
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// Whether a listed entry is a folder, following a link to one. The listing
/// itself says what each entry is, so nothing more is asked of the disk (or
/// of a network share, where each question is a round trip) except for links.
pub(crate) fn is_dir(entry: &fs::DirEntry) -> bool {
    match entry.file_type() {
        Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
        Ok(kind) => kind.is_dir(),
        Err(_) => false,
    }
}

/// Whether a listed entry is a file, following a link to one.
pub(crate) fn is_file(entry: &fs::DirEntry) -> bool {
    match entry.file_type() {
        Ok(kind) if kind.is_symlink() => entry.path().is_file(),
        Ok(kind) => kind.is_file(),
        Err(_) => false,
    }
}

fn hidden(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_none_or(|n| n.starts_with('.') || n == LIBRARY_MARKER)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn video(path: &Path) -> Option<VideoFile> {
    let meta = fs::metadata(path).ok()?;
    let size_bytes = meta.len();
    let added_unix = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let known = facts_of(path, size_bytes, added_unix);
    Some(VideoFile {
        path: path.to_owned(),
        size_bytes,
        duration_secs: known.secs,
        added_unix,
        height: known.height,
    })
}

/// A file's running time, as last read, and the size and modification time
/// it had then: if either has changed, it is read again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct KnownDuration {
    size: u64,
    modified: u64,
    secs: Option<u32>,
    /// The picture's height, read with the running time.
    #[serde(default)]
    height: Option<u32>,
    /// False for a record kept before heights were read: the file is read
    /// once more to learn its height.
    #[serde(default)]
    picture: bool,
}

/// Running times already read, by file. Reading one means opening the file,
/// which on a network share is several round trips; a library of hundreds of
/// files, read again on every visit to the Library page while a film is being
/// copied over the same Wi-Fi, took minutes (2026-11-19).
static DURATIONS: Mutex<BTreeMap<PathBuf, KnownDuration>> = Mutex::new(BTreeMap::new());

fn durations() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, KnownDuration>> {
    DURATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn facts_of(path: &Path, size: u64, modified: u64) -> KnownDuration {
    if let Some(known) = durations().get(path)
        && known.size == size
        && known.modified == modified
        && known.picture
    {
        return *known;
    }
    // What was known of the file as it is now, from before heights were kept.
    let before = durations()
        .get(path)
        .copied()
        .filter(|known| known.size == size && known.modified == modified);
    let known = match (probe(path), before) {
        (Ok(read), _) => KnownDuration {
            size,
            modified,
            secs: read.duration_secs,
            height: read.height,
            picture: true,
        },
        // The file was read once, and this time (a share that did not
        // answer) it was not: what is known stands, and it is tried again.
        (Err(ProbeError::Unreadable(_)), Some(before)) if before.secs.is_some() => before,
        // A kind of file that cannot be read, or one that never could be:
        // not opened again until it changes.
        (Err(_), before) => KnownDuration {
            size,
            modified,
            secs: before.and_then(|known| known.secs),
            height: None,
            picture: true,
        },
    };
    durations().insert(path.to_owned(), known);
    known
}

/// Running times saved by [`save_durations`], added to those already known.
/// A missing or unreadable file just means they are read from the videos.
pub fn load_durations(path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(saved) = serde_json::from_str::<BTreeMap<PathBuf, KnownDuration>>(&text) else {
        return;
    };
    let mut known = durations();
    for (file, duration) in saved {
        known.entry(file).or_insert(duration);
    }
}

/// Save the running times known for the files in `catalogue`. Files no
/// longer in the library are left out, so the record does not grow forever;
/// those under a folder that could not be read this time are kept, since
/// nothing says they have gone.
pub fn save_durations(path: &Path, catalogue: &Catalogue) -> std::io::Result<()> {
    let present: std::collections::BTreeSet<&Path> = catalogue
        .films
        .iter()
        .flat_map(|f| f.files.iter())
        .chain(
            catalogue
                .shows
                .iter()
                .flat_map(|s| s.seasons.iter())
                .flat_map(|s| s.episodes.iter())
                .flat_map(|e| std::iter::once(&e.file).chain(e.copies.iter())),
        )
        .map(|v| v.path.as_path())
        .collect();
    let kept: BTreeMap<PathBuf, KnownDuration> = durations()
        .iter()
        .filter(|(file, _)| {
            present.contains(file.as_path())
                || catalogue
                    .unavailable
                    .iter()
                    .any(|away| file.starts_with(away))
        })
        .map(|(file, d)| (file.clone(), *d))
        .collect();
    let json = serde_json::to_string(&kept).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(path, json.as_bytes(), crate::fsutil::Access::Normal)
}

/// The library as last read, and the folders it was read from.
#[derive(Serialize, Deserialize)]
struct Remembered {
    movies: PathBuf,
    shows: PathBuf,
    catalogue: Catalogue,
}

/// Keep `catalogue` as the last read of these two folders, so the next visit
/// has something to show before the folders answer: a network share busy
/// taking a film can keep a read waiting for minutes (2026-12-18).
pub fn save_remembered(
    path: &Path,
    movies: &Path,
    shows: &Path,
    catalogue: &Catalogue,
) -> std::io::Result<()> {
    let kept = Remembered {
        movies: movies.to_owned(),
        shows: shows.to_owned(),
        catalogue: catalogue.clone(),
    };
    let json = serde_json::to_string(&kept).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(path, json.as_bytes(), crate::fsutil::Access::Normal)
}

/// The last read kept by [`save_remembered`], if it was of these folders.
pub fn load_remembered(path: &Path, movies: &Path, shows: &Path) -> Option<Catalogue> {
    let text = fs::read_to_string(path).ok()?;
    let kept: Remembered = serde_json::from_str(&text).ok()?;
    (kept.movies == movies && kept.shows == shows).then_some(kept.catalogue)
}

fn film(folder: &Path) -> Option<FilmEntry> {
    let files = loose_videos(folder);
    let extras = subfolders(folder)
        .unwrap_or_default()
        .iter()
        .filter(|f| EXTRAS.contains(&name_of(f).to_lowercase().as_str()))
        .map(|f| loose_videos(f).len() as u32)
        .sum();
    (!files.is_empty()).then(|| FilmEntry {
        folder: folder.to_owned(),
        name: parse_name(&name_of(folder)),
        files,
        extras,
    })
}

fn show(folder: &Path) -> Option<ShowEntry> {
    // Episodes loose in the series folder, in season folders, or one level
    // further down (`Season 1/Disc 1/…`).
    let mut candidates = loose_videos(folder);
    for sub in subfolders(folder).unwrap_or_default() {
        candidates.extend(loose_videos(&sub));
        for deeper in subfolders(&sub).unwrap_or_default() {
            candidates.extend(loose_videos(&deeper));
        }
    }
    let mut seasons: Vec<SeasonEntry> = Vec::new();
    let mut unrecognised = 0;
    let mut unrecognised_height = None;
    for file in candidates {
        let name = name_of(&file.path);
        let Some(code) = find_episode_code(&name).or_else(|| find_cross_code(&name)) else {
            unrecognised += 1;
            unrecognised_height = unrecognised_height.max(file.height);
            continue;
        };
        add_episode(
            &mut seasons,
            code.season,
            EpisodeEntry {
                episode: code.episode,
                last_episode: code.last_episode,
                file,
                copies: Vec::new(),
            },
        );
    }
    if seasons.is_empty() && unrecognised == 0 {
        return None;
    }
    let mut entry = ShowEntry {
        folder: folder.to_owned(),
        folders: vec![folder.to_owned()],
        name: parse_name(&name_of(folder)),
        seasons,
        unrecognised,
        unrecognised_height,
    };
    tidy_seasons(&mut entry.seasons);
    Some(entry)
}

/// File an episode under its season. A second file for exactly the same
/// episode (or run of episodes) is kept as a copy, not counted twice.
fn add_episode(seasons: &mut Vec<SeasonEntry>, number: u32, entry: EpisodeEntry) {
    let season = match seasons.iter().position(|s| s.number == number) {
        Some(at) => &mut seasons[at],
        None => {
            seasons.push(SeasonEntry {
                number,
                episodes: Vec::new(),
                gaps: Vec::new(),
            });
            seasons.last_mut().expect("just added")
        }
    };
    match season
        .episodes
        .iter_mut()
        .find(|e| e.episode == entry.episode && e.last_episode == entry.last_episode)
    {
        Some(held) => {
            held.copies.push(entry.file);
            held.copies.extend(entry.copies);
        }
        None => season.episodes.push(entry),
    }
}

/// Sort seasons and episodes and work out the gaps in each season.
fn tidy_seasons(seasons: &mut [SeasonEntry]) {
    for season in seasons.iter_mut() {
        season.episodes.sort_by_key(|e| (e.episode, e.last_episode));
        let held: Vec<u32> = season
            .episodes
            .iter()
            .flat_map(|e| e.episode..=e.last_episode)
            .collect();
        let (first, last) = (held.iter().min().copied(), held.iter().max().copied());
        season.gaps = match (first, last) {
            (Some(first), Some(last)) => (first..=last).filter(|n| !held.contains(n)).collect(),
            _ => Vec::new(),
        };
    }
    seasons.sort_by_key(|s| s.number);
}

/// An episode written the older way, `1x02` (season 1, episode 2), at a
/// word boundary.
fn find_cross_code(name: &str) -> Option<super::shows::EpisodeCode> {
    let bytes = name.as_bytes();
    (0..bytes.len()).find_map(|start| {
        if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
            return None;
        }
        let digits = |from: usize, max: usize| {
            let len = bytes[from..]
                .iter()
                .take(max + 1)
                .take_while(|b| b.is_ascii_digit())
                .count();
            (1..=max).contains(&len).then(|| {
                let value: u32 = name[from..from + len].parse().ok()?;
                Some((value, from + len))
            })?
        };
        let (season, x) = digits(start, 2)?;
        if !bytes.get(x)?.eq_ignore_ascii_case(&b'x') {
            return None;
        }
        let (episode, end) = digits(x + 1, 3)?;
        // Not part of a longer token such as a resolution (`1920x1080`).
        if bytes.get(end).is_some_and(u8::is_ascii_alphanumeric) {
            return None;
        }
        Some(super::shows::EpisodeCode {
            season,
            episode,
            last_episode: episode,
            start,
            end,
        })
    })
}

/// A show's title reduced for matching folders: case, punctuation and a
/// trailing "Season 3" / "Series 3" / "S03" set aside.
fn show_match_key(title: &str) -> String {
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut end = words.len();
    // Only when a title is left over: "Series 7" alone is a title.
    if end >= 3
        && matches!(words[end - 2].as_str(), "season" | "series")
        && words[end - 1].chars().all(|c| c.is_ascii_digit())
    {
        end -= 2;
    } else if end >= 2
        && words[end - 1].len() > 1
        && words[end - 1].starts_with('s')
        && words[end - 1][1..].chars().all(|c| c.is_ascii_digit())
    {
        end -= 1;
    }
    words[..end].join(" ")
}

/// Join folders that hold the same show into one entry: the same TMDB id,
/// or the same title with no year that says otherwise. A folder with no id
/// joins an identified one only when exactly one identified show matches.
fn merge_same_shows(found: Vec<ShowEntry>) -> Vec<ShowEntry> {
    let mut merged: Vec<ShowEntry> = Vec::new();
    // Identified folders first, so unidentified ones can join them.
    let (identified, unidentified): (Vec<_>, Vec<_>) =
        found.into_iter().partition(|s| s.name.tmdb_id.is_some());
    for show in identified.into_iter().chain(unidentified) {
        let key = show_match_key(&show.name.title);
        let years_agree = |a: Option<u32>, b: Option<u32>| a.is_none() || b.is_none() || a == b;
        let matches: Vec<usize> = merged
            .iter()
            .enumerate()
            .filter(|(_, held)| match (held.name.tmdb_id, show.name.tmdb_id) {
                (Some(a), Some(b)) => a == b,
                _ => {
                    !key.is_empty()
                        && show_match_key(&held.name.title) == key
                        && years_agree(held.name.year, show.name.year)
                }
            })
            .map(|(at, _)| at)
            .collect();
        match matches.as_slice() {
            [at] => absorb(&mut merged[*at], show),
            _ => merged.push(show),
        }
    }
    merged
}

/// Add `other`'s folders and episodes to `into`.
fn absorb(into: &mut ShowEntry, other: ShowEntry) {
    into.folders.extend(other.folders);
    into.unrecognised += other.unrecognised;
    into.unrecognised_height = into.unrecognised_height.max(other.unrecognised_height);
    into.name.year = into.name.year.or(other.name.year);
    for season in other.seasons {
        for episode in season.episodes {
            add_episode(&mut into.seasons, season.number, episode);
        }
    }
    tidy_seasons(&mut into.seasons);
}

/// What TMDB says about a film or series, kept so the library opens quickly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Details {
    pub title: String,
    pub year: Option<u32>,
    pub poster_path: Option<String>,
    pub overview: Option<String>,
    /// Films: the listed running time.
    pub runtime_mins: Option<u32>,
    /// Series: episodes per season, as `(season, count)`.
    #[serde(default)]
    pub season_sizes: Vec<(u32, u32)>,
    /// Seconds since the Unix epoch these were fetched; 0 in entries kept
    /// from before this was noted, which are as good as never fetched.
    #[serde(default)]
    pub fetched_unix: u64,
    /// Series: the last episode shown so far, as `(season, episode)`. Those
    /// listed after it haven't aired, so are not missing from the library.
    #[serde(default)]
    pub last_aired: Option<(u32, u32)>,
}

/// How old a show's details may get before they are fetched again: a show
/// still being made gains episodes, and the library counts what is missing
/// against them. Films don't change, so theirs are kept.
pub const SHOW_DETAILS_KEPT_SECS: u64 = 30 * 24 * 60 * 60;

/// A show's details that TMDB listed no seasons in, or no episode shown yet,
/// are asked for again after a day rather than a month: a show announced but
/// not yet on.
const EMPTY_SHOW_DETAILS_KEPT_SECS: u64 = 24 * 60 * 60;

impl Details {
    /// Whether these are a show's details old enough to fetch again at `now`.
    fn stale(&self, key: &str, now: u64) -> bool {
        if !key.starts_with("tv:") {
            return false;
        }
        let kept = if self.season_sizes.is_empty() || self.last_aired.is_none() {
            EMPTY_SHOW_DETAILS_KEPT_SECS
        } else {
            SHOW_DETAILS_KEPT_SECS
        };
        self.fetched_unix == 0 || now.saturating_sub(self.fetched_unix) >= kept
    }
}

/// Details by key: `movie:634`, `tv:1668`.
pub type DetailsCache = std::collections::BTreeMap<String, Details>;

pub fn movie_key(id: u64) -> String {
    format!("movie:{id}")
}

pub fn tv_key(id: u64) -> String {
    format!("tv:{id}")
}

pub fn load_cache(path: &Path) -> DetailsCache {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_cache(path: &Path, cache: &DetailsCache) -> std::io::Result<()> {
    let json = serde_json::to_string(cache).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(path, json.as_bytes(), crate::fsutil::Access::Normal)
}

/// Keys in the catalogue that the cache has no details for, then those whose
/// details are due to be fetched again at `now` (see [`SHOW_DETAILS_KEPT_SECS`]),
/// so what has no poster yet comes first.
pub fn missing_details(catalogue: &Catalogue, cache: &DetailsCache, now: u64) -> Vec<String> {
    let films = catalogue
        .films
        .iter()
        .filter_map(|f| f.name.tmdb_id)
        .map(movie_key);
    let shows = catalogue
        .shows
        .iter()
        .filter_map(|s| s.name.tmdb_id)
        .map(tv_key);
    let mut keys: Vec<String> = films.chain(shows).collect();
    keys.sort();
    keys.dedup();
    let (mut absent, stale): (Vec<String>, Vec<String>) = keys
        .into_iter()
        .filter(|k| cache.get(k).is_none_or(|d| d.stale(k, now)))
        .partition(|k| !cache.contains_key(k));
    absent.extend(stale);
    absent
}

/// Look up `keys` on TMDB and add what is found to `cache`. Stops at the
/// first failure, keeping what it had, so a dropped connection costs nothing.
///
/// Returns how many were added, and the keys TMDB has nothing under (a folder
/// tagged with a wrong id), which the caller should stop asking about. Any
/// other failure (no network, a refused key) ends the batch. Details already
/// in the cache are replaced only by ones fetched, never lost to a failure.
/// What is added is marked as fetched at `now`.
pub async fn fetch_details(
    meta: &(impl crate::identify::Metadata + crate::identify::TvMetadata),
    keys: &[String],
    cache: &mut DetailsCache,
    now: u64,
) -> Result<(usize, Vec<String>), crate::identify::MetadataError> {
    use crate::identify::MetadataError;
    let mut added = 0;
    let mut not_found = Vec::new();
    for key in keys {
        let Some((kind, id)) = key.split_once(':') else {
            continue;
        };
        let Ok(id) = id.parse::<u64>() else {
            continue;
        };
        let details = match kind {
            "movie" => {
                let film = match meta.movie(id).await {
                    Err(MetadataError::Http(404)) => {
                        not_found.push(key.clone());
                        continue;
                    }
                    other => other?,
                };
                Details {
                    title: film.title,
                    year: film.year,
                    poster_path: film.poster_path,
                    overview: film.overview,
                    runtime_mins: film.runtime_mins,
                    season_sizes: Vec::new(),
                    fetched_unix: now,
                    last_aired: None,
                }
            }
            "tv" => {
                let series = match meta.series(id).await {
                    Err(MetadataError::Http(404)) => {
                        not_found.push(key.clone());
                        continue;
                    }
                    other => other?,
                };
                Details {
                    title: series.name,
                    year: series.year,
                    poster_path: series.poster_path,
                    overview: series.overview,
                    runtime_mins: None,
                    season_sizes: series
                        .seasons
                        .iter()
                        .map(|s| (s.number, s.episode_count))
                        .collect(),
                    fetched_unix: now,
                    last_aired: series.last_aired,
                }
            }
            _ => continue,
        };
        cache.insert(key.clone(), details);
        added += 1;
    }
    Ok((added, not_found))
}

/// What one season of a show in the library is missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonGaps {
    pub number: u32,
    /// Whether any of its episodes are in the library.
    pub held: bool,
    /// How many of its episodes have aired, when TMDB's details say.
    pub aired: Option<u32>,
    /// Episodes of a season held that are not in the library: with TMDB's
    /// details, every one up to the last aired; without, those between the
    /// first and last held. Empty for a season not held at all: it is
    /// listed whole as absent.
    pub missing: Vec<u32>,
}

/// How many episodes of each season have aired, from TMDB's details. A
/// season listed after the last episode shown has none; with nothing said
/// of what has aired, or only that a special has, all listed count.
fn aired_sizes(details: &Details) -> BTreeMap<u32, u32> {
    details
        .season_sizes
        .iter()
        .map(|&(season, listed)| {
            let aired = match details.last_aired {
                Some((0, _)) => listed,
                Some((last, _)) if season < last => listed,
                Some((last, episode)) if season == last => episode,
                Some(_) => 0,
                None => listed,
            };
            (season, aired)
        })
        .collect()
}

/// What each numbered season of `show` is missing, judged against TMDB's
/// `details` when there are some: every season held, and every season TMDB
/// lists that has aired. Specials (season 0) are never counted: no one is
/// expected to have them all.
pub fn season_gaps(show: &ShowEntry, details: Option<&Details>) -> Vec<SeasonGaps> {
    let aired = details.map(aired_sizes).unwrap_or_default();
    let mut gaps: Vec<SeasonGaps> = show
        .seasons
        .iter()
        .filter(|season| season.number > 0)
        .map(|season| {
            let aired = aired.get(&season.number).copied();
            let missing = match aired {
                // Every episode up to the last aired, or the last held if
                // TMDB lists fewer, that isn't held.
                Some(aired) => {
                    let held = |n: u32| {
                        season
                            .episodes
                            .iter()
                            .any(|e| (e.episode..=e.last_episode.max(e.episode)).contains(&n))
                    };
                    let last_held = season
                        .episodes
                        .iter()
                        .map(|e| e.last_episode.max(e.episode))
                        .max()
                        .unwrap_or(0);
                    (1..=aired.max(last_held)).filter(|&n| !held(n)).collect()
                }
                // Without TMDB, only what is between episodes held is known.
                None => season.gaps.clone(),
            };
            SeasonGaps {
                number: season.number,
                held: true,
                aired,
                missing,
            }
        })
        .collect();
    for (&number, &count) in &aired {
        if number > 0 && count > 0 && !gaps.iter().any(|g| g.number == number) {
            gaps.push(SeasonGaps {
                number,
                held: false,
                aired: Some(count),
                missing: Vec::new(),
            });
        }
    }
    gaps.sort_by_key(|g| g.number);
    gaps
}

/// [`season_gaps`] for every show in `catalogue`, by the show's main folder.
pub fn shows_gaps(
    catalogue: &Catalogue,
    cache: &DetailsCache,
) -> BTreeMap<PathBuf, Vec<SeasonGaps>> {
    catalogue
        .shows
        .iter()
        .map(|show| {
            let details = show.name.tmdb_id.and_then(|id| cache.get(&tv_key(id)));
            (show.folder.clone(), season_gaps(show, details))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_running_time_is_read_once_until_the_file_changes() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("Film.mkv");
        // Not a real video, so reading it finds no running time.
        fs::write(&file, b"not a video").unwrap();
        assert_eq!(facts_of(&file, 11, 5).secs, None);
        // Remembered as read: a different answer saved for the same size and
        // time is believed without opening the file.
        durations().insert(
            file.clone(),
            KnownDuration {
                size: 11,
                modified: 5,
                secs: Some(60),
                height: Some(576),
                picture: true,
            },
        );
        assert_eq!(facts_of(&file, 11, 5).secs, Some(60));
        assert_eq!(facts_of(&file, 11, 5).height, Some(576));
        // A record from before heights were kept is read again, once.
        let before: KnownDuration =
            serde_json::from_str(r#"{"size":11,"modified":5,"secs":60}"#).unwrap();
        durations().insert(file.clone(), before);
        // This file cannot be read, as one on a share that does not answer
        // cannot: the running time known is kept, and it is tried again.
        assert_eq!(facts_of(&file, 11, 5).secs, Some(60));
        assert!(!durations()[&file].picture);
        // Once it can be, its height is known and it is not opened again.
        let real = dir.path().join("Real.mkv");
        fs::copy(fixture("tiny.mkv"), &real).unwrap();
        durations().insert(real.clone(), before);
        let read = facts_of(&real, 11, 5);
        assert_eq!((read.height, read.picture), (Some(48), true));
        assert!(read.secs.is_some());
        // A kind of file that is never read keeps what it had, and is not
        // tried on every visit.
        let other = dir.path().join("Film.avi");
        fs::write(&other, b"not read").unwrap();
        durations().insert(other.clone(), before);
        let read = facts_of(&other, 11, 5);
        assert_eq!(
            (read.secs, read.height, read.picture),
            (Some(60), None, true)
        );
        // Changed since: read again.
        assert_eq!(facts_of(&file, 12, 5).secs, None);

        // Saved for files still in the library, and loaded back.
        let saved = dir.path().join("durations.json");
        durations().insert(
            file.clone(),
            KnownDuration {
                size: 12,
                modified: 5,
                secs: Some(90),
                height: Some(1080),
                picture: true,
            },
        );
        let video = VideoFile {
            path: file.clone(),
            size_bytes: 12,
            duration_secs: Some(90),
            added_unix: 5,
            height: Some(1080),
        };
        let catalogue = Catalogue {
            films: vec![FilmEntry {
                folder: dir.path().to_owned(),
                name: parse_name("Film"),
                files: vec![video],
                extras: 0,
            }],
            shows: Vec::new(),
            unavailable: Vec::new(),
        };
        save_durations(&saved, &catalogue).unwrap();
        durations().remove(&file);
        load_durations(&saved);
        assert_eq!(facts_of(&file, 12, 5).secs, Some(90));

        // With the folder away, nothing of it is listed, but its records are
        // kept: a read while a drive is unplugged does not forget its films.
        let away = Catalogue {
            films: Vec::new(),
            shows: Vec::new(),
            unavailable: vec![dir.path().to_owned()],
        };
        save_durations(&saved, &away).unwrap();
        durations().remove(&file);
        load_durations(&saved);
        assert_eq!(facts_of(&file, 12, 5).secs, Some(90));
        // Gone from a folder that was read: forgotten.
        let empty = Catalogue {
            unavailable: Vec::new(),
            ..away
        };
        save_durations(&saved, &empty).unwrap();
        assert_eq!(fs::read_to_string(&saved).unwrap(), "{}");
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/media")
            .join(name)
    }

    #[test]
    fn a_show_with_nothing_named_yet_still_says_how_tall_its_picture_is() {
        let dir = TempDir::new().unwrap();
        let (movies, shows) = (dir.path().join("Films"), dir.path().join("Shows"));
        fs::create_dir_all(&movies).unwrap();
        let folder = shows.join("The Lone Ranger Series 4");
        fs::create_dir_all(&folder).unwrap();
        fs::copy(fixture("tiny.mkv"), folder.join("title_t00.mkv")).unwrap();
        fs::copy(fixture("tiny.mkv"), folder.join("title_t01.mkv")).unwrap();

        let read = scan_catalogue(&movies, &shows);
        let show = &read.shows[0];
        assert_eq!((show.unrecognised, show.seasons.len()), (2, 0));
        assert_eq!(show.unrecognised_height, Some(48));
    }

    #[test]
    fn the_last_read_is_kept_for_the_folders_it_was_of() {
        let dir = tempfile::tempdir().unwrap();
        let (movies, shows) = (dir.path().join("Films"), dir.path().join("Shows"));
        touch(
            &movies,
            "Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv",
        );
        touch(&shows, "Lost (2004)/Season 01/Lost S01E01.mkv");
        let read = scan_catalogue(&movies, &shows);
        let kept = dir.path().join("library.json");
        save_remembered(&kept, &movies, &shows, &read).unwrap();

        assert_eq!(load_remembered(&kept, &movies, &shows), Some(read));
        // Another library's folders are not answered with this one's films.
        assert_eq!(load_remembered(&kept, &shows, &movies), None);
        assert_eq!(
            load_remembered(&dir.path().join("none.json"), &movies, &shows),
            None
        );
    }

    #[test]
    fn ids_are_read_from_the_right_place_whatever_the_letters() {
        assert_eq!(parse_name("İstanbul [tmdbid-5]").tmdb_id, Some(5));
        assert_eq!(parse_name("İstanbul [tmdbid-5]").title, "İstanbul");
        assert_eq!(parse_name("Ⱥé [tmdbid-77]").tmdb_id, Some(77));
    }

    #[test]
    fn names() {
        let n = parse_name("Bridget Jones's Diary (2001) [tmdbid-634]");
        assert_eq!(
            (n.title.as_str(), n.year, n.tmdb_id),
            ("Bridget Jones's Diary", Some(2001), Some(634))
        );
        let n = parse_name("Heat (1995)");
        assert_eq!(
            (n.title.as_str(), n.year, n.tmdb_id),
            ("Heat", Some(1995), None)
        );
        let n = parse_name("Friends (1994) {tmdbid-1668} [imdbid-tt0108778]");
        assert_eq!(
            (n.title.as_str(), n.year, n.tmdb_id),
            ("Friends", Some(1994), Some(1668))
        );
        let n = parse_name("Blade Runner (1982) {tmdb-78} {edition-Final Cut}");
        assert_eq!(
            (n.title.as_str(), n.year, n.tmdb_id),
            ("Blade Runner", Some(1982), Some(78))
        );
        let n = parse_name("The Office (2005) {imdb-tt0386676} {tvdb-73244}");
        assert_eq!(
            (n.title.as_str(), n.year, n.tmdb_id),
            ("The Office", Some(2005), None)
        );
        let n = parse_name("Blade Runner 2049");
        assert_eq!((n.title.as_str(), n.year), ("Blade Runner 2049", None));
        let n = parse_name("BRIDGET_JONES_DIARY");
        assert_eq!(
            (n.title.as_str(), n.year, n.tmdb_id),
            ("BRIDGET_JONES_DIARY", None, None)
        );
    }

    fn touch(root: &Path, relative: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"not really a video").unwrap();
    }

    #[test]
    fn reads_both_libraries() {
        let dir = TempDir::new().unwrap();
        let movies = dir.path().join("Movies");
        let shows = dir.path().join("Shows");
        touch(&movies, ".rox-library");
        touch(
            &movies,
            "The Fisher King (1991) [tmdbid-177]/The Fisher King (1991) [tmdbid-177].mkv",
        );
        touch(
            &movies,
            "Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv",
        );
        touch(&movies, "Heat (1995) [tmdbid-949]/extras/Making Of.mkv");
        touch(&movies, "Empty Folder/notes.txt");
        touch(&movies, "Amelie.mkv");
        let f = "Friends (1994) [tmdbid-1668]";
        touch(&shows, &format!("{f}/Season 02/Friends (1994) S02E01.mkv"));
        touch(
            &shows,
            &format!("{f}/Season 02/Friends (1994) S02E02-E03.mkv"),
        );
        touch(&shows, &format!("{f}/Season 02/Friends (1994) S02E06.mkv"));
        touch(&shows, &format!("{f}/Season 01/Friends (1994) S01E01.mkv"));

        let catalogue = scan_catalogue(&movies, &shows);

        let titles: Vec<&str> = catalogue
            .films
            .iter()
            .map(|f| f.name.title.as_str())
            .collect();
        assert_eq!(
            titles,
            ["Amelie", "The Fisher King", "Heat"],
            "sorted ignoring 'The'"
        );
        let heat = &catalogue.films[2];
        assert_eq!(heat.name.tmdb_id, Some(949));
        assert_eq!(heat.files.len(), 1);
        assert_eq!(heat.extras, 1);
        assert_eq!(heat.files[0].size_bytes, 18);

        assert_eq!(catalogue.shows.len(), 1);
        let friends = &catalogue.shows[0];
        assert_eq!(friends.name.tmdb_id, Some(1668));
        let numbers: Vec<u32> = friends.seasons.iter().map(|s| s.number).collect();
        assert_eq!(numbers, [1, 2]);
        let s2 = &friends.seasons[1];
        assert_eq!(s2.episodes.len(), 3);
        assert_eq!(s2.episodes[1].last_episode, 3);
        assert_eq!(s2.gaps, [4, 5]);
        assert!(catalogue.unavailable.is_empty());
    }

    fn season(show: &ShowEntry, number: u32) -> &SeasonEntry {
        show.seasons.iter().find(|s| s.number == number).unwrap()
    }

    #[test]
    fn one_show_spread_over_several_folders_is_listed_once() {
        let dir = TempDir::new().unwrap();
        let shows = dir.path().join("Shows");
        let f = "Friends (1994) [tmdbid-1668]";
        touch(&shows, &format!("{f}/Season 01/Friends (1994) S01E01.mkv"));
        touch(&shows, &format!("{f}/Season 01/Friends (1994) S01E02.mkv"));
        // Ripped before the app: no id, and split by series.
        touch(&shows, "Friends/Series 3/Friends 3x01.mkv");
        touch(&shows, "Friends Series 4/Friends S04E01.mkv");
        // The same episode again, in another folder.
        touch(&shows, "Friends/Series 1/Friends S01E02.mkv");

        let catalogue = scan_catalogue(&dir.path().join("Movies"), &shows);

        assert_eq!(catalogue.shows.len(), 1, "{:#?}", catalogue.shows);
        let friends = &catalogue.shows[0];
        assert_eq!(friends.name.tmdb_id, Some(1668));
        assert_eq!(friends.folder, shows.join(f), "the identified folder leads");
        assert_eq!(friends.folders.len(), 3);
        let numbers: Vec<u32> = friends.seasons.iter().map(|s| s.number).collect();
        assert_eq!(numbers, [1, 3, 4]);
        let s1 = season(friends, 1);
        assert_eq!(s1.episodes.len(), 2, "E02 is counted once");
        assert_eq!(s1.episodes[1].copies.len(), 1, "with its second copy kept");
        assert!(s1.gaps.is_empty());
    }

    #[test]
    fn different_shows_with_one_name_stay_apart() {
        let dir = TempDir::new().unwrap();
        let shows = dir.path().join("Shows");
        touch(
            &shows,
            "Doctor Who (1963) [tmdbid-121]/Season 01/Doctor Who (1963) S01E01.mkv",
        );
        touch(
            &shows,
            "Doctor Who (2005) [tmdbid-57243]/Season 01/Doctor Who (2005) S01E01.mkv",
        );
        // Could be either, so it is left on its own.
        touch(&shows, "Doctor Who/Doctor Who S02E01.mkv");
        // Same title, but the years say they are different shows.
        touch(&shows, "Shameless (2004)/Shameless S01E01.mkv");
        touch(&shows, "Shameless (2011)/Shameless S01E01.mkv");

        let catalogue = scan_catalogue(&dir.path().join("Movies"), &shows);

        assert_eq!(catalogue.shows.len(), 5);
        assert!(catalogue.shows.iter().all(|s| s.folders.len() == 1));
    }

    #[test]
    fn episodes_deeper_down_or_without_a_code_are_not_lost() {
        let dir = TempDir::new().unwrap();
        let shows = dir.path().join("Shows");
        touch(
            &shows,
            "Planet Earth/Season 1/Disc 1/Planet Earth S01E01.mkv",
        );
        touch(&shows, "Planet Earth/Season 1/Disc 1/Bonus.mkv");
        // Nothing named as an episode: still listed, so it can be organised.
        touch(&shows, "Blue Planet/Episode One.mkv");
        touch(&shows, "Blue Planet/Episode Two.mkv");
        // A resolution is not an episode code.
        touch(&shows, "Cosmos/Cosmos 1920x1080.mkv");

        let catalogue = scan_catalogue(&dir.path().join("Movies"), &shows);

        let by_title = |t: &str| catalogue.shows.iter().find(|s| s.name.title == t).unwrap();
        let earth = by_title("Planet Earth");
        assert_eq!(season(earth, 1).episodes.len(), 1);
        assert_eq!(earth.unrecognised, 1);
        let blue = by_title("Blue Planet");
        assert!(blue.seasons.is_empty());
        assert_eq!(blue.unrecognised, 2);
        assert_eq!(by_title("Cosmos").unrecognised, 1);
    }

    #[test]
    fn folder_titles_match_without_their_season_ending() {
        assert_eq!(show_match_key("Friends Series 3"), "friends");
        assert_eq!(show_match_key("Friends - Season 10"), "friends");
        assert_eq!(show_match_key("Friends S03"), "friends");
        assert_eq!(show_match_key("The Office (UK)"), "the office uk");
        assert_eq!(
            show_match_key("Series 7"),
            "series 7",
            "a title that is only the ending stays"
        );
        let code = find_cross_code("Friends 3x07 - The One with the Race Car Bed").unwrap();
        assert_eq!((code.season, code.episode), (3, 7));
        assert!(find_cross_code("Film 1920x1080").is_none());
        assert!(find_cross_code("Box10x5").is_none());
    }

    #[test]
    fn missing_library_is_reported_not_an_error() {
        let catalogue = scan_catalogue(Path::new("/nonexistent/m"), Path::new("/nonexistent/s"));
        assert!(catalogue.films.is_empty());
        assert_eq!(catalogue.unavailable.len(), 2);
    }

    #[tokio::test]
    async fn details_are_fetched_once_and_cached() {
        use crate::identify::testing::{Fake, FakeBoth, FakeTv};

        let dir = TempDir::new().unwrap();
        let movies = dir.path().join("Movies");
        touch(
            &movies,
            "Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv",
        );
        touch(&movies, "Untagged/Untagged.mkv");
        let shows = dir.path().join("Shows");
        touch(
            &shows,
            "Friends (1994) [tmdbid-100]/Season 01/Friends (1994) S01E01.mkv",
        );
        let catalogue = scan_catalogue(&movies, &shows);
        let meta = FakeBoth {
            films: Fake::new(&[(949, "Heat", 1995, Some(170))]),
            tv: FakeTv::default()
                .series(100, "Friends", 1994)
                .season(100, 1, &[Some(22); 24]),
        };

        let mut cache = DetailsCache::new();
        let missing = missing_details(&catalogue, &cache, NOW);
        assert_eq!(missing, ["movie:949", "tv:100"]);
        assert_eq!(
            fetch_details(&meta, &missing, &mut cache, NOW)
                .await
                .unwrap(),
            (2, Vec::new())
        );
        assert_eq!(cache["movie:949"].runtime_mins, Some(170));
        assert_eq!(cache["tv:100"].season_sizes, [(1, 24)]);
        assert_eq!(cache["tv:100"].fetched_unix, NOW);
        assert!(missing_details(&catalogue, &cache, NOW).is_empty());

        let path = dir.path().join("cache.json");
        save_cache(&path, &cache).unwrap();
        assert_eq!(load_cache(&path), cache);
        assert!(load_cache(&dir.path().join("none.json")).is_empty());
    }

    const NOW: u64 = 1_800_000_000;
    const DAY: u64 = 24 * 60 * 60;

    fn shows_and_a_film() -> Catalogue {
        let dir = TempDir::new().unwrap();
        let movies = dir.path().join("Movies");
        touch(
            &movies,
            "Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv",
        );
        let shows = dir.path().join("Shows");
        touch(
            &shows,
            "Friends (1994) [tmdbid-100]/Season 01/Friends (1994) S01E01.mkv",
        );
        touch(
            &shows,
            "Severance (2022) [tmdbid-200]/Season 01/Severance (2022) S01E01.mkv",
        );
        scan_catalogue(&movies, &shows)
    }

    fn details(fetched_unix: u64, season_sizes: &[(u32, u32)]) -> Details {
        Details {
            title: "Something".into(),
            year: None,
            poster_path: None,
            overview: None,
            runtime_mins: None,
            season_sizes: season_sizes.to_vec(),
            fetched_unix,
            last_aired: Some((1, 1)),
        }
    }

    #[test]
    fn a_shows_details_are_fetched_again_after_thirty_days_and_a_films_are_kept() {
        let catalogue = shows_and_a_film();
        let mut cache = DetailsCache::new();
        cache.insert("movie:949".into(), details(NOW - 400 * DAY, &[]));
        cache.insert("tv:100".into(), details(NOW - 29 * DAY, &[(1, 24)]));
        cache.insert("tv:200".into(), details(NOW - 30 * DAY, &[(1, 9)]));
        assert_eq!(missing_details(&catalogue, &cache, NOW), ["tv:200"]);
        assert_eq!(
            missing_details(&catalogue, &cache, NOW + DAY),
            ["tv:100", "tv:200"]
        );
    }

    #[test]
    fn a_shows_details_kept_from_before_with_no_season_sizes_are_fetched_again() {
        let catalogue = shows_and_a_film();
        let mut cache = DetailsCache::new();
        cache.insert("movie:949".into(), details(0, &[]));
        // Kept from before the time was noted: no time, no sizes.
        cache.insert("tv:100".into(), details(0, &[]));
        // TMDB listed no seasons a day ago: asked again, but not sooner.
        cache.insert("tv:200".into(), details(NOW - DAY + 1, &[]));
        assert_eq!(missing_details(&catalogue, &cache, NOW), ["tv:100"]);
        assert_eq!(
            missing_details(&catalogue, &cache, NOW + 1),
            ["tv:100", "tv:200"]
        );
        // An old cache file, with neither field, still loads.
        let old: DetailsCache = serde_json::from_str(
            r#"{"tv:100":{"title":"Friends","year":1994,"poster_path":null,"overview":null,"runtime_mins":null}}"#,
        )
        .unwrap();
        assert_eq!(old["tv:100"].fetched_unix, 0);
        assert!(old["tv:100"].season_sizes.is_empty());
    }

    #[test]
    fn what_has_no_details_comes_before_what_is_being_refreshed() {
        let catalogue = shows_and_a_film();
        let mut cache = DetailsCache::new();
        cache.insert("tv:100".into(), details(1, &[(1, 24)]));
        assert_eq!(
            missing_details(&catalogue, &cache, NOW),
            ["movie:949", "tv:200", "tv:100"]
        );
    }

    #[tokio::test]
    async fn details_refreshed_replace_the_old_ones_and_a_failure_keeps_them() {
        use crate::identify::testing::{Fake, FakeBoth, FakeTv};

        let meta = FakeBoth {
            films: Fake::new(&[]),
            tv: FakeTv::default()
                .series(100, "Friends", 1994)
                .season(100, 1, &[Some(22); 24])
                .season(100, 2, &[Some(22); 3]),
        };
        let mut cache = DetailsCache::new();
        cache.insert("tv:100".into(), details(1, &[(1, 24)]));
        cache.insert("tv:300".into(), details(1, &[(1, 6)]));
        fetch_details(&meta, &["tv:100".into()], &mut cache, NOW)
            .await
            .unwrap();
        assert_eq!(cache["tv:100"].season_sizes, [(1, 24), (2, 3)]);
        assert_eq!(cache["tv:100"].fetched_unix, NOW);
        // TMDB has nothing under 300 now: what was known is kept.
        let (_, gone) = fetch_details(&meta, &["tv:300".into()], &mut cache, NOW)
            .await
            .unwrap();
        assert_eq!(gone, ["tv:300"]);
        assert_eq!(cache["tv:300"].season_sizes, [(1, 6)]);
    }

    /// A show holding the given episodes, by season.
    fn holding(seasons: &[(u32, &[u32])]) -> ShowEntry {
        let mut entries: Vec<SeasonEntry> = seasons
            .iter()
            .map(|&(number, episodes)| SeasonEntry {
                number,
                episodes: episodes
                    .iter()
                    .map(|&episode| EpisodeEntry {
                        episode,
                        last_episode: episode,
                        file: VideoFile {
                            path: PathBuf::from(format!("S{number:02}E{episode:02}.mkv")),
                            size_bytes: 1,
                            duration_secs: None,
                            added_unix: 0,
                            height: None,
                        },
                        copies: Vec::new(),
                    })
                    .collect(),
                gaps: Vec::new(),
            })
            .collect();
        tidy_seasons(&mut entries);
        ShowEntry {
            folder: PathBuf::from("Show (2020) [tmdbid-1]"),
            folders: vec![PathBuf::from("Show (2020) [tmdbid-1]")],
            name: NameParts {
                title: "Show".into(),
                year: Some(2020),
                tmdb_id: Some(1),
            },
            seasons: entries,
            unrecognised: 0,
            unrecognised_height: None,
        }
    }

    fn missing_of(gaps: &[SeasonGaps]) -> Vec<(u32, bool, Option<u32>, Vec<u32>)> {
        gaps.iter()
            .map(|g| (g.number, g.held, g.aired, g.missing.clone()))
            .collect()
    }

    #[test]
    fn episodes_after_the_last_one_held_are_missing_too() {
        let show = holding(&[(1, &[1, 2, 4]), (2, &[2, 3])]);
        let mut known = details(NOW, &[(1, 6), (2, 4)]);
        known.last_aired = Some((2, 4));
        assert_eq!(
            missing_of(&season_gaps(&show, Some(&known))),
            [
                (1, true, Some(6), vec![3, 5, 6]),
                (2, true, Some(4), vec![1, 4]),
            ]
        );
        // Without TMDB, only what lies between the episodes held is known.
        assert_eq!(
            missing_of(&season_gaps(&show, None)),
            [(1, true, None, vec![3]), (2, true, None, vec![])]
        );
    }

    #[test]
    fn episodes_not_aired_yet_and_specials_are_not_missing() {
        let show = holding(&[(0, &[1]), (2, &[1, 2])]);
        let mut known = details(NOW, &[(0, 30), (1, 8), (2, 10), (3, 8)]);
        // Season 2 is on now: episode 5 is the last shown, and season 3 is
        // only announced.
        known.last_aired = Some((2, 5));
        assert_eq!(
            missing_of(&season_gaps(&show, Some(&known))),
            [
                (1, false, Some(8), vec![]),
                (2, true, Some(5), vec![3, 4, 5]),
            ]
        );
    }

    #[test]
    fn with_no_word_of_what_aired_every_listed_episode_counts() {
        let show = holding(&[(1, &[1])]);
        let mut known = details(NOW, &[(1, 3)]);
        known.last_aired = None;
        assert_eq!(
            missing_of(&season_gaps(&show, Some(&known))),
            [(1, true, Some(3), vec![2, 3])]
        );
        // A special shown last says nothing of the numbered seasons.
        known.last_aired = Some((0, 4));
        assert_eq!(
            missing_of(&season_gaps(&show, Some(&known))),
            [(1, true, Some(3), vec![2, 3])]
        );
        // More held than TMDB lists: nothing beyond them is missing.
        let show = holding(&[(1, &[1, 5])]);
        known.last_aired = Some((1, 3));
        assert_eq!(
            missing_of(&season_gaps(&show, Some(&known))),
            [(1, true, Some(3), vec![2, 3, 4])]
        );
    }

    #[tokio::test]
    async fn what_has_aired_comes_with_a_shows_details() {
        use crate::identify::testing::{Fake, FakeBoth, FakeTv};

        let meta = FakeBoth {
            films: Fake::new(&[]),
            tv: FakeTv::default()
                .series(100, "Friends", 1994)
                .season(100, 1, &[Some(22); 24])
                .aired_to(100, 1, 20),
        };
        let mut cache = DetailsCache::new();
        fetch_details(&meta, &["tv:100".into()], &mut cache, NOW)
            .await
            .unwrap();
        assert_eq!(cache["tv:100"].last_aired, Some((1, 20)));
        let mut catalogue = shows_and_a_film();
        catalogue.shows.retain(|s| s.name.tmdb_id == Some(100));
        let gaps = shows_gaps(&catalogue, &cache);
        let friends = &gaps[&catalogue.shows[0].folder];
        assert_eq!(friends[0].missing, (2..=20).collect::<Vec<_>>());
    }
}
