//! TheDiscDB (<https://thediscdb.com>): community records of what each title
//! on a disc is, found by a fingerprint of the disc's files.
//!
//! The fingerprint ("content hash") needs no decryption and no MakeMKV: it is
//! an MD5 of the sizes of the disc's video files, read from the mounted disc.
//! A record says which title is the film, which are episodes (with season and
//! episode numbers) and which are featurettes, trailers and so on. It is
//! community data, so callers check it against TMDB before trusting it.

use std::future::Future;
use std::io;
use std::path::Path;
use std::time::Duration;

use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::makemkv::model::parse_duration;
use crate::makemkv::{DiscScan, Title};

/// Seconds a title's length may differ from the record's and still be the
/// same title: MakeMKV versions round lengths differently.
const DURATION_SLACK_SECS: u32 = 3;

/// Fingerprint of the disc mounted at `root`, as TheDiscDB computes it, or
/// `None` if it holds neither a DVD's `VIDEO_TS` nor a Blu-ray's
/// `BDMV/STREAM` folder.
///
/// The recipe (from TheDiscDB's Optical Disc Manifest specification): take
/// the DVD's `.VOB`, `.IFO` and `.BUP` files, or the Blu-ray's `.m2ts`
/// streams; sort them by bare file name, byte by byte; MD5 each size as an
/// 8-byte little-endian number, one after another; write it in upper-case hex.
pub fn content_hash(root: &Path) -> io::Result<Option<String>> {
    let (dir, extensions): (_, &[&str]) = if let Some(dir) = child_dir(root, &["VIDEO_TS"]) {
        (dir, &["VOB", "IFO", "BUP"])
    } else if let Some(dir) = child_dir(root, &["BDMV", "STREAM"]) {
        (dir, &["M2TS"])
    } else {
        return Ok(None);
    };
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let wanted = Path::new(&name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| extensions.iter().any(|x| e.eq_ignore_ascii_case(x)));
        let metadata = entry.metadata()?;
        if wanted && metadata.is_file() {
            files.push((name, metadata.len()));
        }
    }
    Ok((!files.is_empty()).then(|| hash_sizes(files)))
}

/// The hash of a list of `(file name, size)` pairs, in any order.
fn hash_sizes(mut files: Vec<(String, u64)>) -> String {
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut md5 = Md5::new();
    for (_, size) in &files {
        md5.update(size.to_le_bytes());
    }
    md5.finalize()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

/// `root/a/b`, matching each folder name without regard to case.
fn child_dir(root: &Path, names: &[&str]) -> Option<std::path::PathBuf> {
    let mut dir = root.to_path_buf();
    for name in names {
        dir = std::fs::read_dir(&dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(name))
            })?;
    }
    Some(dir)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscDbError {
    #[error("could not reach TheDiscDB: {0}")]
    Network(String),
    #[error("TheDiscDB returned HTTP {0}")]
    Http(u16),
    #[error("could not read TheDiscDB's reply: {0}")]
    Decode(String),
}

/// A source of disc records. Implemented by [`DiscDb`]; faked in tests.
pub trait DiscDatabase: Send + Sync {
    /// The record for a disc fingerprint, or `None` if there is none.
    fn lookup(
        &self,
        content_hash: &str,
    ) -> impl Future<Output = Result<Option<DiscRecord>, DiscDbError>> + Send;
}

/// No database: every disc is unknown. Used when the lookup is turned off.
impl<D: DiscDatabase> DiscDatabase for Option<D> {
    async fn lookup(&self, content_hash: &str) -> Result<Option<DiscRecord>, DiscDbError> {
        match self {
            Some(db) => db.lookup(content_hash).await,
            None => Ok(None),
        }
    }
}

/// TheDiscDB's anonymous, read-only lookup by fingerprint.
#[derive(Clone)]
pub struct DiscDb {
    http: reqwest::Client,
    base_url: String,
}

impl DiscDb {
    pub const DEFAULT_BASE_URL: &'static str = "https://thediscdb.com";
    /// Where people add a disc that is missing.
    pub const CONTRIBUTE_URL: &'static str = "https://thediscdb.com/contribute";

    pub fn new() -> Result<Self, DiscDbError> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("rox-the-ripper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| DiscDbError::Network(e.to_string()))?;
        Ok(Self {
            http,
            base_url: Self::DEFAULT_BASE_URL.to_owned(),
        })
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }
}

impl DiscDatabase for DiscDb {
    async fn lookup(&self, content_hash: &str) -> Result<Option<DiscRecord>, DiscDbError> {
        // The hash is hex we computed, but never put anything else in a URL.
        if content_hash.is_empty() || !content_hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let response = self
            .http
            .get(format!("{}/api/dischash/{content_hash}", self.base_url))
            .send()
            .await
            .map_err(|e| DiscDbError::Network(e.without_url().to_string()))?;
        match response.status().as_u16() {
            200..=299 => {
                let dto: RecordDto = response
                    .json()
                    .await
                    .map_err(|e| DiscDbError::Decode(e.without_url().to_string()))?;
                Ok(Some(dto.into()))
            }
            404 => Ok(None),
            code => Err(DiscDbError::Http(code)),
        }
    }
}

/// What a record says the disc as a whole holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Movie,
    Series,
    Other,
}

/// What a record says one title is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    MainMovie,
    Episode,
    Extra,
    Featurette,
    DeletedScene,
    Trailer,
    Interview,
    Short,
    Scene,
    Music,
    /// Logos, warnings and anything the record does not name.
    Other,
}

impl ItemKind {
    fn parse(value: &str) -> Self {
        match value {
            "MainMovie" => Self::MainMovie,
            "Episode" => Self::Episode,
            "Extra" => Self::Extra,
            "Featurette" => Self::Featurette,
            "DeletedScene" => Self::DeletedScene,
            "Trailer" => Self::Trailer,
            "Interview" => Self::Interview,
            "Short" => Self::Short,
            "Scene" => Self::Scene,
            "Music" => Self::Music,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordMedia {
    pub title: String,
    pub year: Option<u32>,
    pub kind: MediaKind,
    pub tmdb_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordItem {
    /// The record's name for it: the film, the episode or the featurette.
    pub title: String,
    pub kind: ItemKind,
    pub season: Option<u32>,
    /// First and last episode, the same for a title holding one episode.
    pub episodes: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordTitle {
    /// MakeMKV's title number when the record was made. Varies with MakeMKV
    /// version and settings, so titles are matched on `source_file`.
    pub index: u32,
    /// The DVD title number (`01`) or Blu-ray playlist (`00800.mpls`).
    pub source_file: Option<String>,
    pub duration_secs: Option<u32>,
    pub size_bytes: Option<u64>,
    /// `None` for titles nobody has described.
    pub item: Option<RecordItem>,
}

/// One disc's record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscRecord {
    pub content_hash: String,
    pub media: RecordMedia,
    /// The product the disc came in, such as "Season 1" or "Widescreen DVD".
    pub release: Option<String>,
    /// The disc's name within that product, such as "Disc 2".
    pub disc: Option<String>,
    pub titles: Vec<RecordTitle>,
}

/// A record title matched to a title in MakeMKV's scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchedTitle<'a> {
    pub scan_id: u32,
    pub item: &'a RecordItem,
}

impl DiscRecord {
    /// Pair each described title with the title in `scan` it refers to.
    ///
    /// `None` when a film or episode the record describes cannot be found on
    /// the disc, or not at the length the record gives: the record is then
    /// for a different pressing, or MakeMKV sees the disc differently, and
    /// none of it can be trusted.
    pub fn match_scan<'a>(&'a self, scan: &DiscScan) -> Option<Vec<MatchedTitle<'a>>> {
        let mut used: Vec<u32> = Vec::new();
        let mut matched = Vec::new();
        for title in &self.titles {
            let Some(item) = &title.item else {
                continue;
            };
            let found = scan
                .titles
                .iter()
                .filter(|t| !used.contains(&t.id))
                .find(|t| same_title(title, t));
            match found {
                Some(t) => {
                    used.push(t.id);
                    matched.push(MatchedTitle {
                        scan_id: t.id,
                        item,
                    });
                }
                // A missing logo or trailer does not matter; a missing film does.
                None if matches!(item.kind, ItemKind::MainMovie | ItemKind::Episode) => {
                    return None;
                }
                None => {}
            }
        }
        Some(matched)
    }
}

/// True when a record title and a scanned title are the same: the same
/// source and the same length.
fn same_title(record: &RecordTitle, title: &Title) -> bool {
    let Some(source) = record.source_file.as_deref().map(str::trim) else {
        return false;
    };
    let same_source = match source.parse::<u32>() {
        // A DVD title number: MakeMKV calls it the original title id.
        Ok(number) => title.original_title_id == Some(number),
        Err(_) => title
            .source_file
            .as_deref()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(source)),
    };
    let same_length = match (record.duration_secs, title.duration_secs) {
        (Some(a), Some(b)) => a.abs_diff(b) <= DURATION_SLACK_SECS,
        _ => false,
    };
    same_source && same_length
}

// ---- the reply as TheDiscDB sends it ----------------------------------

#[derive(Debug, Deserialize)]
struct RecordDto {
    #[serde(default)]
    content_hash: String,
    media: MediaDto,
    #[serde(default)]
    release: Option<NamedDto>,
    #[serde(default)]
    disc: Option<NamedDto>,
    #[serde(default)]
    titles: Vec<TitleDto>,
}

#[derive(Debug, Deserialize)]
struct MediaDto {
    #[serde(default)]
    title: String,
    #[serde(default)]
    year: Option<u32>,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    external_ids: Option<ExternalIdsDto>,
}

#[derive(Debug, Deserialize)]
struct ExternalIdsDto {
    #[serde(default)]
    tmdb: Option<String>,
}

#[derive(Debug, Deserialize)]
struct NamedDto {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TitleDto {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    source_file: Option<String>,
    #[serde(default)]
    duration: Option<String>,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    item: Option<ItemDto>,
}

#[derive(Debug, Deserialize)]
struct ItemDto {
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    season: Option<String>,
    #[serde(default)]
    episode: Option<String>,
}

impl From<RecordDto> for DiscRecord {
    fn from(dto: RecordDto) -> Self {
        let kind = match dto.media.kind.as_str() {
            "Movie" => MediaKind::Movie,
            "Series" => MediaKind::Series,
            _ => MediaKind::Other,
        };
        Self {
            content_hash: dto.content_hash,
            media: RecordMedia {
                title: dto.media.title.trim().to_owned(),
                year: dto.media.year,
                kind,
                tmdb_id: dto
                    .media
                    .external_ids
                    .and_then(|ids| ids.tmdb?.trim().parse().ok()),
            },
            release: dto.release.and_then(|r| non_empty(r.title.or(r.name))),
            disc: dto.disc.and_then(|d| non_empty(d.name.or(d.title))),
            titles: dto
                .titles
                .into_iter()
                .map(|t| RecordTitle {
                    index: t.index,
                    source_file: non_empty(t.source_file),
                    duration_secs: t.duration.as_deref().and_then(parse_duration),
                    size_bytes: t.size,
                    item: t.item.map(|item| RecordItem {
                        title: item.title.unwrap_or_default().trim().to_owned(),
                        kind: ItemKind::parse(&item.kind),
                        season: item.season.as_deref().and_then(|s| s.trim().parse().ok()),
                        episodes: item.episode.as_deref().and_then(parse_episodes),
                    }),
                })
                .collect(),
        }
    }
}

/// `12` → (12, 12); `11-12` → (11, 12).
fn parse_episodes(value: &str) -> Option<(u32, u32)> {
    let value = value.trim();
    let (first, last) = match value.split_once('-') {
        Some((first, last)) => (first.trim().parse().ok()?, last.trim().parse().ok()?),
        None => {
            let n = value.parse().ok()?;
            (n, n)
        }
    };
    (last >= first).then_some((first, last))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: &str = include_str!("../../tests/fixtures/discdb/27-dresses.json");
    const SERIES: &str = include_str!("../../tests/fixtures/discdb/24-season-1-disc-1.json");

    fn record(json: &str) -> DiscRecord {
        serde_json::from_str::<RecordDto>(json).unwrap().into()
    }

    #[test]
    fn hash_matches_the_specification_example() {
        // `examples/v1/dvd/basic.json` in TheDiscDB's optical-disc-manifest
        // repository declares this hash for these three files.
        let files = vec![
            ("VTS_01_1.VOB".to_owned(), 1_073_709_056),
            ("VIDEO_TS.IFO".to_owned(), 16_384),
            ("VTS_01_0.IFO".to_owned(), 65_536),
        ];
        assert_eq!(hash_sizes(files), "6EA135E733DB603765376D13F02A2D9D");
    }

    #[test]
    fn hash_reads_only_the_video_files_of_a_mounted_disc() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("VIDEO_TS");
        std::fs::create_dir(&video).unwrap();
        for (name, size) in [("VIDEO_TS.IFO", 16_384), ("VTS_01_0.IFO", 65_536)] {
            std::fs::write(video.join(name), vec![0u8; size]).unwrap();
        }
        // Not hashed: the wrong kind of file, and anything outside VIDEO_TS.
        std::fs::write(video.join("NOTES.TXT"), b"x").unwrap();
        std::fs::write(dir.path().join("VTS_02_0.IFO"), b"x").unwrap();

        let expected = hash_sizes(vec![
            ("VIDEO_TS.IFO".to_owned(), 16_384),
            ("VTS_01_0.IFO".to_owned(), 65_536),
        ]);
        assert_eq!(content_hash(dir.path()).unwrap(), Some(expected));
    }

    #[test]
    fn a_folder_that_is_not_a_disc_has_no_hash() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(content_hash(dir.path()).unwrap(), None);
    }

    #[test]
    fn decodes_a_film_record() {
        let found = record(FILM);
        assert_eq!(found.content_hash, "B9979DCC94B95869B2B200084393F6AA");
        assert_eq!(found.media.title, "27 Dresses");
        assert_eq!(found.media.kind, MediaKind::Movie);
        assert_eq!(found.media.tmdb_id, Some(6557));
        assert_eq!(found.release.as_deref(), Some("Widescreen DVD"));
        let main = &found.titles[0];
        assert_eq!(main.source_file.as_deref(), Some("01"));
        assert_eq!(main.duration_secs, Some(6627));
        let item = main.item.as_ref().unwrap();
        assert_eq!(item.kind, ItemKind::MainMovie);
        assert_eq!(item.episodes, None);
        let featurette = found.titles[4].item.as_ref().unwrap();
        assert_eq!(featurette.kind, ItemKind::Featurette);
        assert_eq!(featurette.title, "The Wedding Party");
        assert_eq!(
            found.titles[18].item.as_ref().unwrap().kind,
            ItemKind::Other
        );
    }

    #[test]
    fn decodes_a_series_record() {
        let found = record(SERIES);
        assert_eq!(found.media.kind, MediaKind::Series);
        assert_eq!(found.media.tmdb_id, Some(1973));
        assert_eq!(found.disc.as_deref(), Some("Season 1. Disc 1"));
        let first = found.titles[0].item.as_ref().unwrap();
        assert_eq!(first.kind, ItemKind::Episode);
        assert_eq!((first.season, first.episodes), (Some(1), Some((1, 1))));
        // Undescribed titles have no item.
        assert!(found.titles[4].item.is_none());
    }

    #[test]
    fn episode_ranges() {
        assert_eq!(parse_episodes("12"), Some((12, 12)));
        assert_eq!(parse_episodes("11-12"), Some((11, 12)));
        assert_eq!(parse_episodes("12-11"), None);
        assert_eq!(parse_episodes(""), None);
    }

    fn scanned(id: u32, original: u32, secs: u32) -> Title {
        Title {
            id,
            original_title_id: Some(original),
            duration_secs: Some(secs),
            ..Title::default()
        }
    }

    fn scan(titles: Vec<Title>) -> DiscScan {
        DiscScan {
            titles,
            ..DiscScan::default()
        }
    }

    #[test]
    fn titles_are_matched_by_dvd_title_number_and_length() {
        let found = record(SERIES);
        // MakeMKV numbers titles from 0 in its own order; the record's
        // source files are the DVD's own title numbers.
        let disc = scan(vec![
            scanned(0, 2, 2463),
            scanned(1, 1, 2556),
            scanned(2, 3, 2544),
            scanned(3, 4, 2511),
        ]);
        let matched = found.match_scan(&disc).unwrap();
        let pairs: Vec<(u32, Option<(u32, u32)>)> = matched
            .iter()
            .map(|m| (m.scan_id, m.item.episodes))
            .collect();
        assert_eq!(
            pairs,
            vec![
                (1, Some((1, 1))),
                (0, Some((2, 2))),
                (2, Some((3, 3))),
                (3, Some((4, 4)))
            ]
        );
    }

    #[test]
    fn a_missing_episode_makes_the_record_untrustworthy() {
        let found = record(SERIES);
        let disc = scan(vec![
            scanned(0, 1, 2556),
            scanned(1, 2, 2463),
            scanned(2, 3, 2544),
            // Episode 4 is a minute longer than the record says.
            scanned(3, 4, 2571),
        ]);
        assert_eq!(found.match_scan(&disc), None);
    }

    #[test]
    fn missing_logos_and_trailers_do_not_matter() {
        let found = record(FILM);
        // MakeMKV's minimum length leaves out everything short.
        let disc = scan(vec![scanned(0, 1, 6627), scanned(1, 5, 872)]);
        let matched = found.match_scan(&disc).unwrap();
        let kinds: Vec<(u32, ItemKind)> =
            matched.iter().map(|m| (m.scan_id, m.item.kind)).collect();
        assert_eq!(
            kinds,
            vec![(0, ItemKind::MainMovie), (1, ItemKind::Featurette)]
        );
    }
}
