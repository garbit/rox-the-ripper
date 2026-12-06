//! Read-only scan of a folder of files that were ripped earlier.
//!
//! Sorts what it finds into: already in Jellyfin's layout (left alone), MakeMKV
//! output folders (one disc each), loose video files, and files that cannot be
//! read. Nothing is modified.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use walkdir::WalkDir;

use crate::media::{MediaInfo, ProbeError, is_video_file, probe};

/// Folder names Jellyfin treats as extras inside a film or series folder.
const EXTRAS_FOLDERS: &[&str] = &[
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MediaFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    /// `None` when the container format cannot be read yet; such files can
    /// only be matched by name.
    pub info: Option<MediaInfo>,
    /// The `NN` in a MakeMKV file name such as `title_t03.mkv`.
    pub title_index: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum FolderItem {
    /// Already in Jellyfin's layout. Left alone.
    Organised { path: PathBuf },
    /// A folder of MakeMKV output: the titles of one disc, in title order.
    Disc {
        path: PathBuf,
        files: Vec<MediaFile>,
    },
    /// A video file on its own.
    Loose { file: MediaFile },
    /// A video file that cannot be read, typically an interrupted rip.
    Unreadable { path: PathBuf, reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FolderScan {
    pub root: PathBuf,
    pub items: Vec<FolderItem>,
}

pub fn scan_folder(root: &Path) -> io::Result<FolderScan> {
    scan_folder_with(root, &mut |_, _, _| true).map(|scan| scan.expect("never asked to stop"))
}

/// [`scan_folder`], saying before each video file is opened how many have
/// been read, of how many, and which is next. `each` returns whether to
/// carry on: `Ok(None)` when it said to stop.
pub fn scan_folder_with(
    root: &Path,
    each: &mut dyn FnMut(usize, usize, &Path) -> bool,
) -> io::Result<Option<FolderScan>> {
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not a folder", root.display()),
        ));
    }

    // Group video files by the folder that directly holds them.
    let mut by_folder: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e.path()));
    for entry in walker {
        // One unreadable folder inside is skipped; only an unreadable
        // starting folder stops the scan.
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.depth() > 0 => continue,
            Err(error) => return Err(io::Error::other(error)),
        };
        if entry.file_type().is_file() && is_video_file(entry.path()) {
            let parent = entry.path().parent().unwrap_or(root).to_owned();
            by_folder.entry(parent).or_default().push(entry.into_path());
        }
    }

    let total = by_folder.values().map(Vec::len).sum();
    let mut done = 0;
    let mut items = Vec::new();
    for (folder, files) in by_folder {
        let mut disc_files = Vec::new();
        for path in files {
            if !each(done, total, &path) {
                return Ok(None);
            }
            done += 1;
            if is_organised(&path) {
                items.push(FolderItem::Organised { path });
                continue;
            }
            match read_file(&path) {
                Ok(file) if file.title_index.is_some() => disc_files.push(file),
                Ok(file) => items.push(FolderItem::Loose { file }),
                Err(reason) => items.push(FolderItem::Unreadable { path, reason }),
            }
        }
        if !disc_files.is_empty() {
            disc_files.sort_by_key(|f| f.title_index);
            items.push(FolderItem::Disc {
                path: folder,
                files: disc_files,
            });
        }
    }
    Ok(Some(FolderScan {
        root: root.to_owned(),
        items,
    }))
}

fn read_file(path: &Path) -> Result<MediaFile, String> {
    let size_bytes = path.metadata().map_err(|e| e.to_string())?.len();
    let info = match probe(path) {
        Ok(info) if info.is_complete() => Some(info),
        Ok(_) => {
            return Err("no running time is recorded; the rip was probably interrupted".to_owned());
        }
        Err(ProbeError::Unsupported(_)) => None,
        Err(ProbeError::Unreadable(reason)) => return Err(reason),
    };
    Ok(MediaFile {
        path: path.to_owned(),
        size_bytes,
        info,
        title_index: file_stem(path).and_then(makemkv_title_index),
    })
}

fn is_hidden(path: &Path) -> bool {
    file_name(path).is_some_and(|n| n.starts_with('.'))
}

fn file_name(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

fn file_stem(path: &Path) -> Option<&str> {
    path.file_stem()?.to_str()
}

/// True when the file already sits in Jellyfin's layout.
fn is_organised(path: &Path) -> bool {
    let (Some(stem), Some(parent)) = (file_stem(path), path.parent()) else {
        return false;
    };
    let Some(parent_name) = file_name(parent) else {
        return false;
    };

    // Movies/Name (Year) [id]/Name (Year) [id][ - version].ext
    let film_folder = |name: &str| has_year(name) || has_provider_tag(name);
    if film_folder(parent_name) && stem.starts_with(parent_name) {
        return true;
    }
    // Shows/Series/Season 01/... S01E02 ...
    if is_season_folder(parent_name) && has_episode_code(stem) {
        return true;
    }
    // .../Name (Year)/extras/anything
    if EXTRAS_FOLDERS.contains(&parent_name.to_lowercase().as_str()) {
        let grandparent = parent.parent().and_then(file_name).unwrap_or_default();
        return film_folder(grandparent) || is_season_folder(grandparent);
    }
    false
}

/// Contains `(YYYY)`.
fn has_year(name: &str) -> bool {
    name.match_indices('(').any(|(i, _)| {
        let rest = &name[i + 1..];
        rest.len() >= 5
            && rest.as_bytes()[..4].iter().all(u8::is_ascii_digit)
            && rest.as_bytes()[4] == b')'
    })
}

/// Contains a Jellyfin provider tag such as `[tmdbid-634]`.
fn has_provider_tag(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["[tmdbid-", "[imdbid-", "[tvdbid-"]
        .iter()
        .any(|tag| lower.contains(tag))
}

fn is_season_folder(name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower == "specials" {
        return true;
    }
    lower
        .strip_prefix("season")
        .map(str::trim)
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Contains an episode code such as `S02E03` at a word boundary.
pub fn has_episode_code(stem: &str) -> bool {
    let bytes = stem.as_bytes();
    (0..bytes.len()).any(|i| {
        let at_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if !at_boundary || !bytes[i].eq_ignore_ascii_case(&b's') {
            return false;
        }
        let season_digits = digits_at(bytes, i + 1);
        if !(1..=2).contains(&season_digits) {
            return false;
        }
        let e = i + 1 + season_digits;
        bytes.get(e).is_some_and(|b| b.eq_ignore_ascii_case(&b'e'))
            && (1..=3).contains(&digits_at(bytes, e + 1))
    })
}

fn digits_at(bytes: &[u8], start: usize) -> usize {
    bytes.get(start..).map_or(0, |rest| {
        rest.iter().take_while(|b| b.is_ascii_digit()).count()
    })
}

/// The title number in a MakeMKV output name: `title_t03` → 3.
pub fn makemkv_title_index(stem: &str) -> Option<u32> {
    let (_, digits) = stem.rsplit_once("_t")?;
    if (2..=3).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit()) {
        digits.parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/media")
            .join(name)
    }

    /// Copy a fixture video to `relative` under `root`.
    fn place(root: &Path, relative: &str, fixture_name: &str) -> PathBuf {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(fixture(fixture_name), &path).unwrap();
        path
    }

    #[test]
    fn a_scan_says_how_far_it_has_got_and_stops_when_told() {
        let dir = TempDir::new().unwrap();
        place(dir.path(), "a.mkv", "garbage.mkv");
        place(dir.path(), "DISC/title_t00.mkv", "garbage.mkv");
        place(dir.path(), "z.mkv", "garbage.mkv");

        let mut seen = Vec::new();
        let scan = scan_folder_with(dir.path(), &mut |done, total, path| {
            seen.push((done, total, path.to_owned()));
            true
        })
        .unwrap()
        .unwrap();
        assert_eq!(scan, scan_folder(dir.path()).unwrap());
        assert_eq!(
            seen.iter()
                .map(|(done, total, _)| (*done, *total))
                .collect::<Vec<_>>(),
            [(0, 3), (1, 3), (2, 3)]
        );
        assert!(seen.iter().all(|(_, _, path)| path.is_file()));

        // Told to stop before the second file: nothing comes back.
        let mut asked = 0;
        let stopped = scan_folder_with(dir.path(), &mut |done, _, _| {
            asked += 1;
            done < 1
        })
        .unwrap();
        assert_eq!(stopped, None);
        assert_eq!(asked, 2);
    }

    #[test]
    fn name_helpers() {
        assert!(has_year("Heat (1995)"));
        assert!(has_year("Heat (1995) [tmdbid-949]"));
        assert!(!has_year("Heat 1995"));
        assert!(!has_year("Heat (95)"));
        assert!(!has_year("Heat (1995"));

        assert!(has_provider_tag("Heat [tmdbid-949]"));
        assert!(has_provider_tag("Heat [IMDBID-tt0113277]"));
        assert!(!has_provider_tag("Heat [1080p]"));

        assert!(is_season_folder("Season 01"));
        assert!(is_season_folder("season 2"));
        assert!(is_season_folder("Specials"));
        assert!(!is_season_folder("Season"));
        assert!(!is_season_folder("Seasonal"));
        assert!(!is_season_folder("Season One"));

        assert!(has_episode_code("Friends S02E03"));
        assert!(has_episode_code("friends.s2e3.dvdrip"));
        assert!(has_episode_code("S01E101"));
        assert!(!has_episode_code("Aliens E01"));
        assert!(!has_episode_code("Files01E02"));
        assert!(!has_episode_code("S01"));
        assert!(!has_episode_code("S123E01"));

        assert_eq!(makemkv_title_index("title_t00"), Some(0));
        assert_eq!(makemkv_title_index("Bridget Jones's Diary_t03"), Some(3));
        assert_eq!(makemkv_title_index("B1_t12"), Some(12));
        assert_eq!(makemkv_title_index("title_t1"), None);
        assert_eq!(makemkv_title_index("title_tab"), None);
        assert_eq!(makemkv_title_index("plain"), None);
    }

    #[test]
    fn sorts_a_mixed_folder() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();

        // Already organised: film, version, extra, episode.
        let film = place(
            root,
            "Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv",
            "tiny.mkv",
        );
        let extra = place(
            root,
            "Heat (1995) [tmdbid-949]/extras/Making Of.mkv",
            "tiny.mkv",
        );
        let episode = place(
            root,
            "Friends (1994)/Season 02/Friends (1994) S02E03.mkv",
            "tiny.mkv",
        );
        // MakeMKV output for one disc, written out of order.
        let t1 = place(root, "BRIDGET_JONES_DIARY/title_t01.mkv", "tiny.mkv");
        let t0 = place(root, "BRIDGET_JONES_DIARY/title_t00.mkv", "tiny.mkv");
        let broken = place(root, "BRIDGET_JONES_DIARY/title_t02.mkv", "truncated.mkv");
        // Loose files, one in a format we cannot read yet.
        let loose = place(root, "the.thing.1982.mkv", "tiny.mkv");
        let avi = place(root, "old/Jaws.avi", "garbage.mkv");
        // Ignored: not video, and hidden.
        fs::write(root.join("notes.txt"), "hello").unwrap();
        place(root, ".hidden/secret.mkv", "tiny.mkv");
        place(root, "BRIDGET_JONES_DIARY/.title_t09.mkv.part", "tiny.mkv");

        let scan = scan_folder(root).unwrap();

        let organised: Vec<&PathBuf> = scan
            .items
            .iter()
            .filter_map(|i| match i {
                FolderItem::Organised { path } => Some(path),
                _ => None,
            })
            .collect();
        assert_eq!(organised.len(), 3);
        for path in [&film, &extra, &episode] {
            assert!(organised.contains(&path), "{}", path.display());
        }

        let discs: Vec<(&PathBuf, &Vec<MediaFile>)> = scan
            .items
            .iter()
            .filter_map(|i| match i {
                FolderItem::Disc { path, files } => Some((path, files)),
                _ => None,
            })
            .collect();
        assert_eq!(discs.len(), 1);
        assert_eq!(discs[0].0, &root.join("BRIDGET_JONES_DIARY"));
        let disc_paths: Vec<&PathBuf> = discs[0].1.iter().map(|f| &f.path).collect();
        assert_eq!(disc_paths, vec![&t0, &t1], "titles are in title order");
        assert_eq!(discs[0].1[0].info.as_ref().unwrap().duration_secs, Some(3));

        let loose_files: Vec<&MediaFile> = scan
            .items
            .iter()
            .filter_map(|i| match i {
                FolderItem::Loose { file } => Some(file),
                _ => None,
            })
            .collect();
        assert_eq!(loose_files.len(), 2);
        let by_path = |p: &PathBuf| loose_files.iter().find(|f| &f.path == p).unwrap();
        assert!(by_path(&loose).info.is_some());
        assert!(
            by_path(&avi).info.is_none(),
            "unsupported format, kept by name"
        );

        let unreadable: Vec<&PathBuf> = scan
            .items
            .iter()
            .filter_map(|i| match i {
                FolderItem::Unreadable { path, .. } => Some(path),
                _ => None,
            })
            .collect();
        assert_eq!(unreadable, vec![&broken]);

        assert_eq!(scan.items.len(), 3 + 1 + 2 + 1, "nothing else is listed");
    }

    #[test]
    fn scanning_changes_nothing() {
        let dir = TempDir::new().unwrap();
        place(dir.path(), "DISC/title_t00.mkv", "tiny.mkv");
        place(dir.path(), "loose.mkv", "tiny.mkv");
        let listing = |root: &Path| -> Vec<(PathBuf, u64)> {
            WalkDir::new(root)
                .sort_by_file_name()
                .into_iter()
                .map(|e| e.unwrap())
                .map(|e| (e.path().to_owned(), e.metadata().unwrap().len()))
                .collect()
        };
        let before = listing(dir.path());
        scan_folder(dir.path()).unwrap();
        assert_eq!(listing(dir.path()), before);
    }

    #[test]
    fn missing_folder_is_an_error() {
        assert!(scan_folder(Path::new("/nonexistent/rox-folder")).is_err());
    }
}
