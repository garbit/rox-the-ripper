//! File something already in the library under a different film or series,
//! when it was named wrongly.
//!
//! Everything in the old folder moves to the new name: a film's versions and
//! sidecar files are renamed to start with the new folder's name, episodes
//! are renamed from their codes (with the new series' episode names), and
//! anything else, such as extras folders, keeps its place inside the folder.
//! Nothing is ever overwritten; a file that cannot move is reported and left.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use walkdir::WalkDir;

use super::mover::{MoveOutcome, move_without_replacing};
use super::naming::{MovieName, SeriesName};
use super::shows::find_episode_code;

/// Files the system leaves in folders, which do not keep a folder alive.
const CLUTTER: &[&str] = &[".DS_Store", "Thumbs.db", "desktop.ini"];

/// One file's move.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rename {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Every move needed, worked out before anything is touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefilePlan {
    pub renames: Vec<Rename>,
    /// The folders being emptied.
    pub old_folders: Vec<PathBuf>,
    /// Where everything goes.
    pub new_folder: PathBuf,
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefileReport {
    pub new_folder: PathBuf,
    /// The files that moved.
    pub moved: Vec<Rename>,
    /// Files left where they were, with the reason.
    pub left: Vec<(PathBuf, String)>,
}

/// The moves that file the film folder `folder` as `film`.
pub fn plan_film(movies_root: &Path, folder: &Path, film: &MovieName<'_>) -> RefilePlan {
    let new_folder = movies_root.join(film.folder_name());
    let old_prefix = folder_name(folder);
    let new_prefix = film.folder_name();
    let renames = files_in(folder)
        .into_iter()
        .map(|from| {
            let rel = from.strip_prefix(folder).unwrap_or(&from).to_owned();
            let name = file_name(&from);
            // `Old (1999) [tmdbid-1] - Extended.mkv` → `New (2001) [tmdbid-2] - Extended.mkv`;
            // the same for subtitles and other files named after the film.
            let to = match name.strip_prefix(&old_prefix) {
                Some(rest) if rel.components().count() == 1 => {
                    new_folder.join(format!("{new_prefix}{rest}"))
                }
                _ => new_folder.join(rel),
            };
            Rename { from, to }
        })
        .collect();
    RefilePlan {
        renames,
        old_folders: vec![folder.to_owned()],
        new_folder,
    }
}

/// The moves that file a show's folders as `series`. `episode_name` gives
/// the new series' name for a season and episode, where TMDB has one.
pub fn plan_show(
    shows_root: &Path,
    folders: &[PathBuf],
    series: &SeriesName<'_>,
    episode_name: &dyn Fn(u32, u32) -> Option<String>,
) -> RefilePlan {
    let new_folder = shows_root.join(series.folder_name());
    let mut renames = Vec::new();
    for folder in folders {
        for from in files_in(folder) {
            let rel = from.strip_prefix(folder).unwrap_or(&from).to_owned();
            let name = file_name(&from);
            let code = find_episode_code(&name).filter(|_| in_season_place(&rel));
            let to = match code {
                Some(code) => {
                    let episode = series.episode_path(
                        shows_root,
                        code.season,
                        code.episode,
                        (code.last_episode > code.episode).then_some(code.last_episode),
                        episode_name(code.season, code.episode).as_deref(),
                        "mkv",
                    );
                    // Keep what follows the old name: `.en.srt`, `-thumb.jpg`.
                    let stem = episode
                        .file_stem()
                        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
                    episode.with_file_name(format!("{stem}{}", episode_tail(&name[code.end..])))
                }
                None => new_folder.join(rel),
            };
            renames.push(Rename { from, to });
        }
    }
    RefilePlan {
        renames,
        old_folders: folders.to_vec(),
        new_folder,
    }
}

/// True when a file at `rel` (inside a show's folder) is where episodes
/// live: in the show's folder itself or a season folder, not inside an
/// extras folder, where `Making of S01E01.mkv` is a bonus feature.
fn in_season_place(rel: &Path) -> bool {
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    match parts.as_slice() {
        [_file] => true,
        [folder, _file] => folder.starts_with("season") || folder.starts_with("specials"),
        _ => false,
    }
}

/// What to keep from an episode file's name after its code: the old episode
/// name (` - Pilot`) goes, as the new one replaces it; a Jellyfin suffix
/// (`-thumb`) and every extension (`.en.srt`) stay.
fn episode_tail(after_code: &str) -> String {
    let (middle, extensions) = match after_code.find('.') {
        Some(dot) => after_code.split_at(dot),
        None => (after_code, ""),
    };
    let suffix = if middle.starts_with('-') { middle } else { "" };
    format!("{suffix}{extensions}")
}

/// The seasons a show's folders hold episodes of, so their episode names
/// can be fetched before planning.
pub fn seasons_in(folders: &[PathBuf]) -> Vec<u32> {
    let mut seasons: Vec<u32> = folders
        .iter()
        .flat_map(|folder| files_in(folder))
        .filter_map(|path| find_episode_code(&file_name(&path)).map(|code| code.season))
        .collect();
    seasons.sort_unstable();
    seasons.dedup();
    seasons
}

/// True when `folder` is a folder inside `root`, never `root` itself, so a
/// request from the window cannot move anything outside the library.
///
/// Both are resolved first, so `..` and symbolic links cannot lead out.
pub fn is_inside(root: &Path, folder: &Path) -> bool {
    match (fs::canonicalize(root), fs::canonicalize(folder)) {
        (Ok(root), Ok(folder)) => folder != root && folder.starts_with(&root) && folder.is_dir(),
        _ => false,
    }
}

/// Carry out a plan. Each file is moved without replacing anything; one that
/// cannot be moved is left and reported. Emptied old folders are removed.
pub fn apply(plan: &RefilePlan) -> RefileReport {
    let mut moved = Vec::new();
    let mut left = Vec::new();
    let renames = rename_folder_in_place(plan);
    for rename in &renames {
        if rename.from == rename.to {
            continue;
        }
        match move_without_replacing(&rename.from, &rename.to, &mut |_, _| {}) {
            Ok(MoveOutcome::Renamed | MoveOutcome::Copied) => moved.push(rename.clone()),
            Ok(MoveOutcome::AlreadyThere) => {
                // The same bytes are already at the new name: the old copy goes.
                let _ = fs::remove_file(&rename.from);
                moved.push(rename.clone());
            }
            Err(error) => left.push((rename.from.clone(), error.to_string())),
        }
    }
    for folder in &plan.old_folders {
        if folder != &plan.new_folder {
            remove_emptied(folder);
        }
    }
    RefileReport {
        new_folder: plan.new_folder.clone(),
        moved,
        left,
    }
}

/// When the new folder is the old one under a name differing only in case
/// (on a file system that ignores case), rename the folder itself first:
/// moving files "into" it would leave the old spelling. Returns the
/// renames with their sources under the folder's new name.
fn rename_folder_in_place(plan: &RefilePlan) -> Vec<Rename> {
    let same = |old: &PathBuf| {
        old.as_os_str() != plan.new_folder.as_os_str()
            && plan.new_folder.exists()
            && super::mover::same_file(old, &plan.new_folder).unwrap_or(false)
    };
    let Some(old) = plan.old_folders.iter().find(|old| same(old)) else {
        return plan.renames.clone();
    };
    if fs::rename(old, &plan.new_folder).is_err() {
        return plan.renames.clone();
    }
    plan.renames
        .iter()
        .map(|r| Rename {
            from: r
                .from
                .strip_prefix(old)
                .map_or_else(|_| r.from.clone(), |rel| plan.new_folder.join(rel)),
            to: r.to.clone(),
        })
        .collect()
}

/// Every file below `folder`, except system clutter, in a stable order.
fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = WalkDir::new(folder)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(walkdir::DirEntry::into_path)
        .filter(|p| !CLUTTER.contains(&file_name(p).as_str()))
        .collect();
    files.sort();
    files
}

/// Remove `folder` and the folders inside it if nothing but clutter is left.
fn remove_emptied(folder: &Path) {
    let mut dirs: Vec<PathBuf> = WalkDir::new(folder)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_dir())
        .map(walkdir::DirEntry::into_path)
        .collect();
    // Deepest first, so a parent is only tried once its children are gone.
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        if entries
            .iter()
            .all(|p| CLUTTER.contains(&file_name(p).as_str()))
        {
            for clutter in entries {
                let _ = fs::remove_file(clutter);
            }
            let _ = fs::remove_dir(&dir);
        }
    }
}

fn folder_name(path: &Path) -> String {
    file_name(path)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::library::MediaServer;

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    const WRONG: &str = "Aliens (1986) [tmdbid-679]";

    #[test]
    fn a_film_folder_is_renamed_with_its_versions_subtitles_and_extras() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let old = root.join(WRONG);
        write(&old.join(format!("{WRONG}.mkv")), "film");
        write(&old.join(format!("{WRONG} - Director's Cut.mkv")), "cut");
        write(&old.join(format!("{WRONG}.en.srt")), "subs");
        write(&old.join("featurettes/Making Of.mkv"), "extra");
        write(&old.join(".DS_Store"), "");

        let alien = MovieName {
            title: "Alien",
            year: Some(1979),
            tmdb_id: 348,
            server: MediaServer::Jellyfin,
        };
        let plan = plan_film(root, &old, &alien);
        let report = apply(&plan);

        let new = root.join("Alien (1979) [tmdbid-348]");
        assert!(report.left.is_empty(), "{:?}", report.left);
        assert_eq!(report.moved.len(), 4);
        for (name, contents) in [
            ("Alien (1979) [tmdbid-348].mkv", "film"),
            ("Alien (1979) [tmdbid-348] - Director's Cut.mkv", "cut"),
            ("Alien (1979) [tmdbid-348].en.srt", "subs"),
            ("featurettes/Making Of.mkv", "extra"),
        ] {
            assert_eq!(
                fs::read_to_string(new.join(name)).unwrap(),
                contents,
                "{name}"
            );
        }
        assert!(!old.exists(), "the emptied folder is gone");
    }

    #[test]
    fn nothing_already_in_the_library_is_replaced() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let old = root.join(WRONG);
        write(&old.join(format!("{WRONG}.mkv")), "this rip");
        let new = root.join("Alien (1979) [tmdbid-348]");
        write(&new.join("Alien (1979) [tmdbid-348].mkv"), "an earlier rip");

        let alien = MovieName {
            title: "Alien",
            year: Some(1979),
            tmdb_id: 348,
            server: MediaServer::Jellyfin,
        };
        let report = apply(&plan_film(root, &old, &alien));
        assert!(report.moved.is_empty());
        assert_eq!(report.left.len(), 1);
        assert_eq!(
            fs::read_to_string(new.join("Alien (1979) [tmdbid-348].mkv")).unwrap(),
            "an earlier rip"
        );
        assert!(
            old.join(format!("{WRONG}.mkv")).exists(),
            "left where it was"
        );
    }

    #[test]
    fn a_show_is_renamed_episode_by_episode_with_the_new_names() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let old = root.join("Black Books (2000) [tmdbid-1]");
        write(
            &old.join("Season 02/Black Books (2000) S02E01 - Cooking the Books.mkv"),
            "one",
        );
        write(
            &old.join("Season 02/Black Books (2000) S02E02-E03.mkv"),
            "two",
        );
        write(&old.join("extras/Bloopers.mkv"), "extra");

        let series = SeriesName {
            title: "Blackadder",
            year: Some(1983),
            tmdb_id: 7246,
            server: MediaServer::Jellyfin,
        };
        let names = |season: u32, episode: u32| match (season, episode) {
            (2, 1) => Some("Bells".to_owned()),
            _ => None,
        };
        let report = apply(&plan_show(
            root,
            std::slice::from_ref(&old),
            &series,
            &names,
        ));

        let new = root.join("Blackadder (1983) [tmdbid-7246]");
        assert!(report.left.is_empty(), "{:?}", report.left);
        assert_eq!(
            fs::read_to_string(new.join("Season 02/Blackadder (1983) S02E01 - Bells.mkv")).unwrap(),
            "one"
        );
        assert_eq!(
            fs::read_to_string(new.join("Season 02/Blackadder (1983) S02E02-E03.mkv")).unwrap(),
            "two"
        );
        assert_eq!(
            fs::read_to_string(new.join("extras/Bloopers.mkv")).unwrap(),
            "extra"
        );
        assert!(!old.exists());
    }

    #[test]
    fn a_show_keeps_subtitle_languages_suffixes_and_its_extras_in_place() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let old = root.join("Black Books (2000) [tmdbid-1]");
        let season = old.join("Season 01");
        write(
            &season.join("Black Books (2000) S01E01 - Cooking.mkv"),
            "ep",
        );
        write(
            &season.join("Black Books (2000) S01E01 - Cooking.en.srt"),
            "en",
        );
        write(
            &season.join("Black Books (2000) S01E01 - Cooking.fr.srt"),
            "fr",
        );
        write(&season.join("Black Books (2000) S01E01-thumb.jpg"), "thumb");
        write(&season.join("featurettes/Making of S01E01.mkv"), "extra");

        let series = SeriesName {
            title: "Blackadder",
            year: Some(1983),
            tmdb_id: 7246,
            server: MediaServer::Jellyfin,
        };
        let names = |_: u32, _: u32| Some("The Foretelling".to_owned());
        let report = apply(&plan_show(
            root,
            std::slice::from_ref(&old),
            &series,
            &names,
        ));
        assert!(report.left.is_empty(), "{:?}", report.left);

        let new = root.join("Blackadder (1983) [tmdbid-7246]/Season 01");
        for (name, contents) in [
            ("Blackadder (1983) S01E01 - The Foretelling.mkv", "ep"),
            ("Blackadder (1983) S01E01 - The Foretelling.en.srt", "en"),
            ("Blackadder (1983) S01E01 - The Foretelling.fr.srt", "fr"),
            (
                "Blackadder (1983) S01E01 - The Foretelling-thumb.jpg",
                "thumb",
            ),
            ("featurettes/Making of S01E01.mkv", "extra"),
        ] {
            assert_eq!(
                fs::read_to_string(new.join(name)).unwrap(),
                contents,
                "{name}"
            );
        }
    }

    #[test]
    fn a_change_of_case_renames_the_folder_and_keeps_the_film() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let old = root.join("alien (1979) [tmdbid-348]");
        write(&old.join("alien (1979) [tmdbid-348].mkv"), "the only copy");
        let alien = MovieName {
            title: "Alien",
            year: Some(1979),
            tmdb_id: 348,
            server: MediaServer::Jellyfin,
        };
        let report = apply(&plan_film(root, &old, &alien));
        assert!(report.left.is_empty(), "{:?}", report.left);
        let names: Vec<String> = fs::read_dir(root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Alien (1979) [tmdbid-348]"]);
        assert_eq!(
            fs::read_to_string(
                root.join("Alien (1979) [tmdbid-348]/Alien (1979) [tmdbid-348].mkv")
            )
            .unwrap(),
            "the only copy"
        );
    }

    #[test]
    fn only_folders_really_inside_the_library_count() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("Movies");
        let film = root.join("Heat (1995)");
        fs::create_dir_all(&film).unwrap();
        fs::create_dir_all(dir.path().join("Documents")).unwrap();
        assert!(is_inside(&root, &film));
        assert!(!is_inside(&root, &root));
        assert!(!is_inside(&root, &root.join("../Documents")));
        assert!(!is_inside(&root, &root.join("Missing")));
    }

    #[test]
    fn choosing_the_same_film_changes_nothing() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let folder = root.join("Alien (1979) [tmdbid-348]");
        write(&folder.join("Alien (1979) [tmdbid-348].mkv"), "film");
        let alien = MovieName {
            title: "Alien",
            year: Some(1979),
            tmdb_id: 348,
            server: MediaServer::Jellyfin,
        };
        let report = apply(&plan_film(root, &folder, &alien));
        assert!(report.moved.is_empty() && report.left.is_empty());
        assert!(folder.join("Alien (1979) [tmdbid-348].mkv").exists());
    }
}
