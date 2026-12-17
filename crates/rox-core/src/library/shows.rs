//! What the shows library already holds.
//!
//! A disc from the middle of a season carries on from the last episode filed.
//! The library folder itself is the record of that, so it stays right whether
//! earlier episodes were ripped by this app, organised from old files, or put
//! there by hand.

use std::path::{Path, PathBuf};

/// An episode code read from a file name: `S02E03`, or `S02E03-E04`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpisodeCode {
    pub season: u32,
    pub episode: u32,
    /// The last episode when the file holds several.
    pub last_episode: u32,
    /// Byte offset in the name where the code starts.
    pub start: usize,
    /// Byte offset just after the code.
    pub end: usize,
}

/// Find the first `SxxEyy` code in `name`, at a word boundary. A following
/// `-Ezz` or `Ezz` extends it to a range.
pub fn find_episode_code(name: &str) -> Option<EpisodeCode> {
    let bytes = name.as_bytes();
    (0..bytes.len()).find_map(|start| {
        let at_boundary = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        if !at_boundary || !bytes[start].eq_ignore_ascii_case(&b's') {
            return None;
        }
        let (season, after_season) = number_at(bytes, start + 1, 2)?;
        if !bytes.get(after_season)?.eq_ignore_ascii_case(&b'e') {
            return None;
        }
        let (episode, mut end) = number_at(bytes, after_season + 1, 3)?;

        // S02E03-E04, S02E03E04
        let mut last_episode = episode;
        loop {
            let mut next = end;
            if bytes.get(next) == Some(&b'-') {
                next += 1;
            }
            if !bytes
                .get(next)
                .is_some_and(|b| b.eq_ignore_ascii_case(&b'e'))
            {
                break;
            }
            let Some((more, after)) = number_at(bytes, next + 1, 3) else {
                break;
            };
            if more <= last_episode {
                break;
            }
            last_episode = more;
            end = after;
        }
        Some(EpisodeCode {
            season,
            episode,
            last_episode,
            start,
            end,
        })
    })
}

/// Parse 1 to `max_digits` digits at `start`; returns the value and the offset
/// after it. More digits than allowed is not a match.
fn number_at(bytes: &[u8], start: usize, max_digits: usize) -> Option<(u32, usize)> {
    let digits = bytes
        .get(start..)?
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digits == 0 || digits > max_digits {
        return None;
    }
    let text = std::str::from_utf8(&bytes[start..start + digits]).ok()?;
    Some((text.parse().ok()?, start + digits))
}

/// The folder of the series with this TMDB id, if the library has one. Found
/// by its id tag in any of the forms the library reads (`[tmdbid-N]`,
/// `{tmdbid-N}`, `(tmdbid-N)`, `[tmdb-N]`, `{tmdb-N}`), so a renamed or differently
/// titled folder still matches. With several, the first by name.
pub fn series_folder(shows_root: &Path, tmdb_id: u64) -> Option<PathBuf> {
    folder_with_id(shows_root, tmdb_id)
}

/// The folder directly inside `root` whose name carries this TMDB id, for a
/// film or a series, whichever server's form of tag it uses.
pub fn folder_with_id(root: &Path, tmdb_id: u64) -> Option<PathBuf> {
    // Names first, and what each entry is from the listing itself: asking a
    // busy network share about every folder in a library takes minutes.
    let mut found: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| super::catalogue::parse_name(name).tmdb_id == Some(tmdb_id))
        })
        .filter(super::catalogue::is_dir)
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found.into_iter().next()
}

/// The highest episode number already filed for a series and season.
pub fn last_filed_episode(shows_root: &Path, tmdb_id: u64, season: u32) -> Option<u32> {
    let series = series_folder(shows_root, tmdb_id)?;
    let mut last: Option<u32> = None;
    for season_dir in std::fs::read_dir(series).ok()?.flatten() {
        let path = season_dir.path();
        if !path.is_dir() {
            continue;
        }
        // One unreadable folder (a NAS's own `@eaDir`, say) must not hide
        // every episode in the others.
        let Ok(files) = std::fs::read_dir(&path) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let Some(code) = name.to_str().and_then(find_episode_code) else {
                continue;
            };
            // Trust the code in the file name over the folder it sits in.
            if code.season == season {
                last = last.max(Some(code.last_episode));
            }
        }
    }
    last
}

/// Every episode filed for a series, as (season, episode) pairs.
pub fn filed_episodes(shows_root: &Path, tmdb_id: u64) -> std::collections::BTreeSet<(u32, u32)> {
    let mut filed = std::collections::BTreeSet::new();
    let Some(series) = series_folder(shows_root, tmdb_id) else {
        return filed;
    };
    let Ok(season_dirs) = std::fs::read_dir(series) else {
        return filed;
    };
    for season_dir in season_dirs.flatten() {
        let Ok(files) = std::fs::read_dir(season_dir.path()) else {
            continue;
        };
        for file in files.flatten() {
            if let Some(code) = file.file_name().to_str().and_then(find_episode_code) {
                filed.extend((code.episode..=code.last_episode).map(|n| (code.season, n)));
            }
        }
    }
    filed
}

/// What is already in the library where `target` would go: the file
/// itself, or for an episode, a file in the same folder holding any of the
/// same episodes under any name (one filed before episode names were
/// added, say, or one file for a two-part episode).
pub fn already_filed(target: &Path) -> Option<std::path::PathBuf> {
    if target.exists() {
        return Some(target.to_owned());
    }
    let wanted = find_episode_code(target.file_name()?.to_str()?)?;
    std::fs::read_dir(target.parent()?)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(find_episode_code)
                    // Any episode in common: a file holding episodes 1 and 2
                    // is in the way of either on its own.
                    .is_some_and(|code| {
                        code.season == wanted.season
                            && code.episode <= wanted.last_episode
                            && wanted.episode <= code.last_episode
                    })
        })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn code(name: &str) -> Option<(u32, u32, u32)> {
        find_episode_code(name).map(|c| (c.season, c.episode, c.last_episode))
    }

    #[test]
    fn episode_codes() {
        assert_eq!(code("Friends (1994) S02E03.mkv"), Some((2, 3, 3)));
        assert_eq!(code("friends.s2e3.dvdrip.mkv"), Some((2, 3, 3)));
        assert_eq!(code("Friends S01E01-E02.mkv"), Some((1, 1, 2)));
        assert_eq!(code("Friends S01E01E02.mkv"), Some((1, 1, 2)));
        assert_eq!(code("Friends S01E01-E02-E03.mkv"), Some((1, 1, 3)));
        assert_eq!(code("Show S12E104"), Some((12, 104, 104)));
        assert_eq!(code("S00E05 Special"), Some((0, 5, 5)));
    }

    #[test]
    fn things_that_are_not_episode_codes() {
        assert_eq!(code("Aliens E01"), None);
        assert_eq!(code("Files01E02"), None, "not at a word boundary");
        assert_eq!(code("S01"), None);
        assert_eq!(code("S123E01"), None, "season too long");
        assert_eq!(code("S01E"), None);
        assert_eq!(code("Sense and Sensibility"), None);
        assert_eq!(code(""), None);
        // A lower following number is a different thing, not a range.
        assert_eq!(code("Show S01E05-E02"), Some((1, 5, 5)));
    }

    #[test]
    fn code_position_gives_the_series_name() {
        let name = "The Office (2001) S01E02.mkv";
        let found = find_episode_code(name).unwrap();
        assert_eq!(name[..found.start].trim(), "The Office (2001)");
    }

    fn touch(root: &Path, relative: &str) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    #[test]
    fn finds_the_last_filed_episode() {
        let dir = TempDir::new().unwrap();
        let shows = dir.path();
        let friends = "Friends (1994) [tmdbid-1668]";
        touch(
            shows,
            &format!("{friends}/Season 01/Friends (1994) S01E01.mkv"),
        );
        touch(
            shows,
            &format!("{friends}/Season 02/Friends (1994) S02E01.mkv"),
        );
        touch(
            shows,
            &format!("{friends}/Season 02/Friends (1994) S02E02.mkv"),
        );
        touch(
            shows,
            &format!("{friends}/Season 02/Friends (1994) S02E07-E08.mkv"),
        );
        touch(shows, &format!("{friends}/Season 02/notes.txt"));
        touch(
            shows,
            "Frasier (1993) [tmdbid-3452]/Season 02/Frasier (1993) S02E20.mkv",
        );

        assert_eq!(last_filed_episode(shows, 1668, 2), Some(8));
        assert_eq!(last_filed_episode(shows, 1668, 1), Some(1));
        assert_eq!(last_filed_episode(shows, 1668, 3), None);
        assert_eq!(last_filed_episode(shows, 3452, 2), Some(20));
        assert_eq!(last_filed_episode(shows, 9999, 1), None);
    }

    #[test]
    fn lists_every_filed_episode() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        touch(
            root,
            "Show (2015) [tmdbid-9]/Season 01/Show (2015) S01E01 - Pilot.mkv",
        );
        touch(
            root,
            "Show (2015) [tmdbid-9]/Season 01/Show (2015) S01E02-E03.mkv",
        );
        touch(
            root,
            "Show (2015) [tmdbid-9]/Season 02/Show (2015) S02E05.mkv",
        );
        touch(root, "Show (2015) [tmdbid-9]/poster.jpg");
        let filed: Vec<(u32, u32)> = filed_episodes(root, 9).into_iter().collect();
        assert_eq!(filed, [(1, 1), (1, 2), (1, 3), (2, 5)]);
        assert!(filed_episodes(root, 10).is_empty());
    }

    #[test]
    fn folder_is_found_by_its_tag_not_its_title() {
        let dir = TempDir::new().unwrap();
        touch(
            dir.path(),
            "Renamed By Hand [TMDBID-1668]/Season 01/x S01E04.mkv",
        );
        // 166 must not match 1668.
        touch(dir.path(), "Other [tmdbid-16680]/Season 01/y S01E09.mkv");
        assert_eq!(last_filed_episode(dir.path(), 1668, 1), Some(4));
        assert_eq!(last_filed_episode(dir.path(), 166, 1), None);
        assert!(series_folder(dir.path(), 16680).is_some());
    }

    #[test]
    fn missing_library_is_simply_empty() {
        assert_eq!(
            last_filed_episode(Path::new("/nonexistent/shows"), 1, 1),
            None
        );
    }

    #[test]
    fn an_episode_filed_under_another_name_counts_as_filed() {
        let dir = tempfile::tempdir().unwrap();
        let season = dir.path().join("Season 01");
        std::fs::create_dir_all(&season).unwrap();
        let old = season.join("Blackadder (1983) S01E02.mkv");
        std::fs::write(&old, b"x").unwrap();

        let named = season.join("Blackadder (1983) S01E02 - Born to Be King.mkv");
        assert_eq!(already_filed(&named), Some(old.clone()));
        assert_eq!(already_filed(&old), Some(old.clone()));
        assert_eq!(
            already_filed(&season.join("Blackadder (1983) S01E03 - The Archbishop.mkv")),
            None
        );
        // A file for two episodes holds one already filed on its own.
        assert_eq!(
            already_filed(&season.join("Blackadder (1983) S01E02-E03.mkv")),
            Some(old.clone())
        );
        // And either half of a two-part file counts as filed.
        let double = season.join("Blackadder (1983) S01E05-E06.mkv");
        std::fs::write(&double, b"x").unwrap();
        for half in ["S01E05 - Witchsmeller Pursuivant", "S01E06"] {
            assert_eq!(
                already_filed(&season.join(format!("Blackadder (1983) {half}.mkv"))),
                Some(double.clone())
            );
        }
        assert_eq!(
            already_filed(&season.join("Blackadder (1983) S01E04.mkv")),
            None
        );
        // A film has no code: only its own path counts.
        assert_eq!(already_filed(&dir.path().join("Heat (1995).mkv")), None);
    }

    #[test]
    fn a_series_folder_is_found_by_any_form_of_its_id() {
        let dir = tempfile::TempDir::new().unwrap();
        let folder = dir.path().join("Friends (1994) {tmdbid-1668}");
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(dir.path().join("Friends (2024) [tmdbid-16680]")).unwrap();
        assert_eq!(series_folder(dir.path(), 1668), Some(folder));
    }

    #[test]
    fn only_a_folder_carries_an_id_and_a_link_to_one_counts() {
        let dir = TempDir::new().unwrap();
        // A stray file named like a film's folder is not that film's folder.
        fs::write(dir.path().join("Heat (1995) {tmdb-949}"), "").unwrap();
        assert_eq!(folder_with_id(dir.path(), 949), None);

        let elsewhere = TempDir::new().unwrap();
        let link = dir.path().join("Ronin (1998) {tmdb-8195}");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
            assert_eq!(folder_with_id(dir.path(), 8195), Some(link));
        }
    }
}
