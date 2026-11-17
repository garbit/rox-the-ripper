//! What the library already holds, read from its folders.
//!
//! Folder and file names follow Jellyfin's layout, which is what this app
//! writes: `Title (Year) [tmdbid-N]/…` for films and
//! `Series (Year) [tmdbid-N]/Season 02/… S02E03.mkv` for episodes. Anything
//! else is still listed, without an id, so it can be organised.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

use super::mover::LIBRARY_MARKER;
use super::shows::find_episode_code;
use crate::media::{is_video_file, probe};

/// Folder names Jellyfin treats as extras rather than the film itself.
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
        let lower = rest.to_lowercase();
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
    // Other provider tags carry no TMDB id; drop them from the title.
    for tag in ["[imdbid-", "[tvdbid-"] {
        while let Some(at) = rest.to_lowercase().find(tag) {
            let end = rest[at..].find(']').map_or(rest.len(), |e| at + e + 1);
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VideoFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub duration_secs: Option<u32>,
    /// Seconds since the Unix epoch the file was last written.
    pub added_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FilmEntry {
    pub folder: PathBuf,
    #[serde(flatten)]
    pub name: NameParts,
    /// The film's files: usually one, more for several versions.
    pub files: Vec<VideoFile>,
    pub extras: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpisodeEntry {
    pub episode: u32,
    pub last_episode: u32,
    pub file: VideoFile,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SeasonEntry {
    pub number: u32,
    pub episodes: Vec<EpisodeEntry>,
    /// Episode numbers between the first and last held that are not there.
    pub gaps: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShowEntry {
    pub folder: PathBuf,
    #[serde(flatten)]
    pub name: NameParts,
    pub seasons: Vec<SeasonEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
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
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !hidden(p))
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
        .map(|e| e.path())
        .filter(|p| p.is_file() && !hidden(p) && is_video_file(p))
        .filter_map(|p| video(&p))
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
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
    Some(VideoFile {
        path: path.to_owned(),
        size_bytes: meta.len(),
        duration_secs: probe(path).ok().and_then(|i| i.duration_secs),
        added_unix: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs()),
    })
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
    // Episodes in season folders, or loose in the series folder.
    let mut candidates = loose_videos(folder);
    for sub in subfolders(folder).unwrap_or_default() {
        candidates.extend(loose_videos(&sub));
    }
    let mut seasons: Vec<SeasonEntry> = Vec::new();
    for file in candidates {
        let Some(code) = find_episode_code(&name_of(&file.path)) else {
            continue;
        };
        let entry = EpisodeEntry {
            episode: code.episode,
            last_episode: code.last_episode,
            file,
        };
        match seasons.iter_mut().find(|s| s.number == code.season) {
            Some(season) => season.episodes.push(entry),
            None => seasons.push(SeasonEntry {
                number: code.season,
                episodes: vec![entry],
                gaps: Vec::new(),
            }),
        }
    }
    if seasons.is_empty() {
        return None;
    }
    for season in &mut seasons {
        season.episodes.sort_by_key(|e| e.episode);
        let held: Vec<u32> = season
            .episodes
            .iter()
            .flat_map(|e| e.episode..=e.last_episode)
            .collect();
        let (first, last) = (held.iter().min().copied(), held.iter().max().copied());
        if let (Some(first), Some(last)) = (first, last) {
            season.gaps = (first..=last).filter(|n| !held.contains(n)).collect();
        }
    }
    seasons.sort_by_key(|s| s.number);
    Some(ShowEntry {
        folder: folder.to_owned(),
        name: parse_name(&name_of(folder)),
        seasons,
    })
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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("json.tmp");
    fs::write(
        &temp,
        serde_json::to_string(cache).map_err(std::io::Error::other)?,
    )?;
    fs::rename(temp, path)
}

/// Keys in the catalogue that the cache has no details for.
pub fn missing_details(catalogue: &Catalogue, cache: &DetailsCache) -> Vec<String> {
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
    let mut keys: Vec<String> = films
        .chain(shows)
        .filter(|k| !cache.contains_key(k))
        .collect();
    keys.dedup();
    keys
}

/// Look up `keys` on TMDB and add what is found to `cache`. Stops at the
/// first failure, keeping what it had, so a dropped connection costs nothing.
pub async fn fetch_details(
    meta: &(impl crate::identify::Metadata + crate::identify::TvMetadata),
    keys: &[String],
    cache: &mut DetailsCache,
) -> Result<usize, crate::identify::MetadataError> {
    let mut added = 0;
    for key in keys {
        let Some((kind, id)) = key.split_once(':') else {
            continue;
        };
        let Ok(id) = id.parse::<u64>() else {
            continue;
        };
        let details = match kind {
            "movie" => {
                let film = meta.movie(id).await?;
                Details {
                    title: film.title,
                    year: film.year,
                    poster_path: film.poster_path,
                    overview: film.overview,
                    runtime_mins: film.runtime_mins,
                    season_sizes: Vec::new(),
                }
            }
            "tv" => {
                let series = meta.series(id).await?;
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
                }
            }
            _ => continue,
        };
        cache.insert(key.clone(), details);
        added += 1;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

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
        let missing = missing_details(&catalogue, &cache);
        assert_eq!(missing, ["movie:949", "tv:100"]);
        assert_eq!(fetch_details(&meta, &missing, &mut cache).await.unwrap(), 2);
        assert_eq!(cache["movie:949"].runtime_mins, Some(170));
        assert_eq!(cache["tv:100"].season_sizes, [(1, 24)]);
        assert!(missing_details(&catalogue, &cache).is_empty());

        let path = dir.path().join("cache.json");
        save_cache(&path, &cache).unwrap();
        assert_eq!(load_cache(&path), cache);
        assert!(load_cache(&dir.path().join("none.json")).is_empty());
    }
}
