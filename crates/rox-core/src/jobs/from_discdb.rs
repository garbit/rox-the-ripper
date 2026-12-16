//! Decide what to rip and where it goes from a disc's TheDiscDB record.
//!
//! A record is community data, so it is only acted on once TMDB agrees with
//! it: the film or series it names must exist under that TMDB id with a
//! matching title, the film must run about as long as the disc's main title,
//! and episodes must exist with names that agree. A record that does not
//! check out is set aside, and the disc is identified as if there were none.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::classify::DiscKind;
use crate::identify::discdb::{
    DiscDatabase, DiscRecord, ItemKind, MatchedTitle, MediaKind, RecordItem,
};
use crate::identify::movie::{runtime_delta_mins, title_similarity};
use crate::identify::{
    EpisodeAssignment, Metadata, MetadataError, MovieCandidate, MovieIdentification,
    SeriesCandidate, TvIdentification, TvMetadata,
};
use crate::library::{ExtraKind, MovieName, SeriesName};
use crate::makemkv::{DiscScan, Title};
use crate::settings::Settings;

use super::pipeline::Library;

/// How alike the record's name and TMDB's must be.
const SAME_NAME: f32 = 0.6;
/// A film's running time on TMDB may differ from the disc's main title by
/// this much. An edition may run longer; one title must agree.
const RUNTIME_SLACK_MINS: f32 = 5.0;
/// How alike an episode's name on the record and on TMDB must be.
const SAME_EPISODE_NAME: f32 = 0.5;
/// An episode's length may differ from TMDB's running time by this much,
/// or by this fraction, whichever is more.
const EPISODE_SLACK_MINS: f32 = 3.0;
const EPISODE_SLACK_FRACTION: f32 = 0.12;
/// A description this close to the film's own title is just the film.
const JUST_THE_TITLE: f32 = 0.9;

/// Words that mark a description as naming a cut of the film rather than
/// another film.
const EDITION_WORDS: &[&str] = &[
    "cut",
    "edition",
    "version",
    "unrated",
    "extended",
    "theatrical",
    "director",
    "directors",
    "uncut",
    "special",
    "remastered",
    "widescreen",
    "fullscreen",
    "angle",
];

/// Words that say nothing about which film a trailer is for.
const TRAILER_WORDS: &[&str] = &[
    "trailer",
    "trailers",
    "teaser",
    "theatrical",
    "original",
    "official",
    "international",
    "domestic",
    "us",
    "uk",
    "red",
    "band",
    "the",
];

/// Everything decided about a disc from its record.
#[derive(Debug, Clone, PartialEq)]
pub struct DbPlan {
    pub kind: DiscKind,
    pub identification: Option<MovieIdentification>,
    pub tv: Option<TvIdentification>,
    pub library: Library,
    /// The film (and its other editions) or the episodes, with where each goes.
    pub main: Vec<(u32, PathBuf)>,
    /// Bonus features, when the settings ask for them.
    pub extras: Vec<(u32, PathBuf)>,
    pub original_language: Option<String>,
}

/// Why a record was found but not acted on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum DiscDbSkip {
    /// The record's film or episodes are not on this disc at the lengths it
    /// gives: a different pressing, or MakeMKV sees the disc differently.
    TitlesDiffer,
    /// The record does not say which title is the film or the episodes.
    NothingDescribed,
    /// The record gives no TMDB id to check it against.
    NoTmdbId,
    /// The record is neither a film nor a series.
    NotFilmOrSeries,
    /// TMDB does not agree with the record.
    TmdbDisagrees,
    /// The disc holds several different films.
    SeveralFilms,
    /// The disc holds episodes from more than one season.
    SeveralSeasons,
    /// TheDiscDB or TMDB could not be asked.
    LookupFailed { detail: String },
}

/// What TheDiscDB said about a disc, kept with its job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscDbFinding {
    pub content_hash: String,
    /// `None` when TheDiscDB has no record of the disc.
    pub record: Option<RecordSummary>,
    /// True when the record decided how the disc was filed.
    pub used: bool,
    pub skipped: Option<DiscDbSkip>,
}

/// The parts of a record worth showing a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordSummary {
    pub title: String,
    pub year: Option<u32>,
    pub release: Option<String>,
    pub disc: Option<String>,
}

impl From<&DiscRecord> for RecordSummary {
    fn from(record: &DiscRecord) -> Self {
        Self {
            title: record.media.title.clone(),
            year: record.media.year,
            release: record.release.clone(),
            disc: record.disc.clone(),
        }
    }
}

/// Ask TheDiscDB about the disc with fingerprint `content_hash`, and work
/// out its filing from the record if TMDB agrees with it. Returns what was
/// found, for the job, and the plan if the record can be acted on.
pub async fn consult<M: Metadata + TvMetadata>(
    discdb: &impl DiscDatabase,
    meta: &M,
    settings: &Settings,
    content_hash: &str,
    scan: &DiscScan,
) -> (Option<DiscDbFinding>, Option<DbPlan>) {
    let finding = |record: Option<RecordSummary>, used: bool, skipped: Option<DiscDbSkip>| {
        Some(DiscDbFinding {
            content_hash: content_hash.to_owned(),
            record,
            used,
            skipped,
        })
    };
    match discdb.lookup(content_hash).await {
        Ok(None) => (finding(None, false, None), None),
        Err(error) => {
            let detail = error.to_string();
            (
                finding(None, false, Some(DiscDbSkip::LookupFailed { detail })),
                None,
            )
        }
        Ok(Some(record)) => {
            let summary = Some(RecordSummary::from(&record));
            match plan(meta, &record, scan, settings).await {
                Ok(plan) => (finding(summary, true, None), Some(plan)),
                Err(skip) => (finding(summary, false, Some(skip)), None),
            }
        }
    }
}

fn lookup_failed(error: MetadataError) -> DiscDbSkip {
    DiscDbSkip::LookupFailed {
        detail: error.to_string(),
    }
}

/// Work out the filing for a disc from its record, or say why the record
/// cannot be used.
pub async fn plan<M: Metadata + TvMetadata>(
    meta: &M,
    record: &DiscRecord,
    scan: &DiscScan,
    settings: &Settings,
) -> Result<DbPlan, DiscDbSkip> {
    let matched = record.match_scan(scan).ok_or(DiscDbSkip::TitlesDiffer)?;
    match record.media.kind {
        MediaKind::Movie => plan_movie(meta, record, &matched, scan, settings).await,
        MediaKind::Series => plan_series(meta, record, &matched, scan, settings).await,
        MediaKind::Other => Err(DiscDbSkip::NotFilmOrSeries),
    }
}

async fn plan_movie(
    meta: &impl Metadata,
    record: &DiscRecord,
    matched: &[MatchedTitle<'_>],
    scan: &DiscScan,
    settings: &Settings,
) -> Result<DbPlan, DiscDbSkip> {
    let mains: Vec<&MatchedTitle> = matched
        .iter()
        .filter(|m| m.item.kind == ItemKind::MainMovie)
        .collect();
    if mains.is_empty() {
        return Err(DiscDbSkip::NothingDescribed);
    }
    let id = record.media.tmdb_id.ok_or(DiscDbSkip::NoTmdbId)?;
    let film = meta.movie(id).await.map_err(lookup_failed)?;

    let names: Vec<&str> = std::iter::once(film.title.as_str())
        .chain(film.original_title.as_deref())
        .collect();
    let title_score = best_similarity(&record.media.title, &names);
    if title_score < SAME_NAME {
        return Err(DiscDbSkip::TmdbDisagrees);
    }
    // Each main title's difference from TMDB's running time, when known.
    let deltas: Vec<Option<f32>> = mains
        .iter()
        .map(|m| {
            let title = find(scan, m.scan_id)?;
            Some(runtime_delta_mins(
                title.duration_secs?,
                title.frame_rate(),
                film.runtime_mins?,
            ))
        })
        .collect();
    let closest = deltas.iter().flatten().copied().reduce(f32::min);
    if film.runtime_mins.is_some() && closest.is_none_or(|d| d > RUNTIME_SLACK_MINS) {
        return Err(DiscDbSkip::TmdbDisagrees);
    }

    // The title that runs closest to TMDB's time is the film; any others
    // must be cuts of it, each named differently.
    let mut order: Vec<usize> = (0..mains.len()).collect();
    order.sort_by(|&a, &b| {
        let key = |i: usize| deltas[i].unwrap_or(f32::MAX);
        key(a).total_cmp(&key(b))
    });
    let mut labels: Vec<Option<String>> = Vec::new();
    if mains.len() > 1 {
        for &i in &order {
            let label =
                edition_label(&mains[i].item.title, &names).ok_or(DiscDbSkip::SeveralFilms)?;
            if labels.contains(&label) {
                return Err(DiscDbSkip::SeveralFilms);
            }
            labels.push(label);
        }
    } else {
        labels.push(None);
    }

    let name = MovieName {
        title: &film.title,
        year: film.year,
        tmdb_id: film.id,
        server: settings.media_server,
    };
    let main: Vec<(u32, PathBuf)> = order
        .iter()
        .zip(&labels)
        .map(|(&i, label)| {
            (
                mains[i].scan_id,
                name.file_path(&settings.movies_dir, label.as_deref(), "mkv"),
            )
        })
        .collect();
    let extras = if settings.extras {
        let taken: Vec<u32> = main.iter().map(|(id, _)| *id).collect();
        choose_extras(matched, &taken, &names, |kind, extra| {
            name.extra_path(&settings.movies_dir, kind, extra, "mkv")
        })
    } else {
        Vec::new()
    };

    let summary = film.summary();
    let candidate = MovieCandidate {
        runtime_mins: film.runtime_mins,
        score: 1.0,
        title_score,
        runtime_delta_mins: closest,
        movie: summary,
    };
    Ok(DbPlan {
        kind: DiscKind::Movie {
            main: main[0].0,
            alternates: main[1..].iter().map(|(id, _)| *id).collect(),
        },
        identification: Some(MovieIdentification {
            candidates: vec![candidate],
            confident: true,
        }),
        tv: None,
        library: Library::Movies,
        main,
        extras: dedupe_paths(extras),
        original_language: film.original_language.clone(),
    })
}

async fn plan_series(
    meta: &impl TvMetadata,
    record: &DiscRecord,
    matched: &[MatchedTitle<'_>],
    scan: &DiscScan,
    settings: &Settings,
) -> Result<DbPlan, DiscDbSkip> {
    let episodes: Vec<(&MatchedTitle, u32, (u32, u32))> = matched
        .iter()
        .filter(|m| m.item.kind == ItemKind::Episode)
        .map(|m| Some((m, m.item.season?, m.item.episodes?)))
        .collect::<Option<_>>()
        .ok_or(DiscDbSkip::NothingDescribed)?;
    let Some(&(_, season_number, _)) = episodes.first() else {
        return Err(DiscDbSkip::NothingDescribed);
    };
    if episodes.iter().any(|(_, s, _)| *s != season_number) {
        return Err(DiscDbSkip::SeveralSeasons);
    }
    let id = record.media.tmdb_id.ok_or(DiscDbSkip::NoTmdbId)?;
    let series = meta.series(id).await.map_err(lookup_failed)?;
    let names: Vec<&str> = std::iter::once(series.name.as_str())
        .chain(series.original_name.as_deref())
        .collect();
    let title_score = best_similarity(&record.media.title, &names);
    if title_score < SAME_NAME {
        return Err(DiscDbSkip::TmdbDisagrees);
    }
    let season = meta
        .season(id, season_number)
        .await
        .map_err(lookup_failed)?;

    // Every episode must exist. Names are the real test: a compilation disc
    // can be filed under the wrong series with episode numbers that exist.
    let (mut agree, mut disagree, mut runtimes_fit) = (0, 0, true);
    let mut assignments = Vec::with_capacity(episodes.len());
    for (matched, _, (first, last)) in &episodes {
        let listed: Vec<_> = (*first..=*last)
            .map(|n| season.episodes.iter().find(|e| e.number == n))
            .collect::<Option<_>>()
            .ok_or(DiscDbSkip::TmdbDisagrees)?;
        let tmdb_name = listed[0].name.clone();
        if first == last
            && let Some(tmdb_name) = &tmdb_name
            && !matched.item.title.is_empty()
        {
            if title_similarity(&matched.item.title, tmdb_name) >= SAME_EPISODE_NAME {
                agree += 1;
            } else {
                disagree += 1;
            }
        }
        let runtime: Option<u32> = listed.iter().map(|e| e.runtime_mins).sum();
        let delta = match (
            find(scan, matched.scan_id).and_then(|t| t.duration_secs),
            runtime,
        ) {
            (Some(secs), Some(runtime)) => {
                let delta = (secs as f32 / 60.0 - runtime as f32).abs();
                if delta > EPISODE_SLACK_MINS.max(runtime as f32 * EPISODE_SLACK_FRACTION) {
                    runtimes_fit = false;
                }
                Some(delta)
            }
            _ => {
                runtimes_fit = false;
                None
            }
        };
        assignments.push(EpisodeAssignment {
            title_id: matched.scan_id,
            episode: *first,
            last_episode: (last > first).then_some(*last),
            episode_name: tmdb_name,
            runtime_delta_mins: delta,
        });
    }
    // Names decide when there are any to compare; otherwise every running
    // time must fit.
    if disagree > 0 || (agree == 0 && !runtimes_fit) {
        return Err(DiscDbSkip::TmdbDisagrees);
    }

    let name = SeriesName {
        title: &series.name,
        year: series.year,
        tmdb_id: series.id,
        server: settings.media_server,
    };
    let main: Vec<(u32, PathBuf)> = assignments
        .iter()
        .map(|a| {
            (
                a.title_id,
                name.episode_path(
                    &settings.shows_dir,
                    season_number,
                    a.episode,
                    a.last_episode,
                    a.episode_name.as_deref(),
                    "mkv",
                ),
            )
        })
        .collect();
    let extras = if settings.extras {
        let taken: Vec<u32> = main.iter().map(|(id, _)| *id).collect();
        choose_extras(matched, &taken, &names, |kind, extra| {
            name.season_extra_path(&settings.shows_dir, season_number, kind, extra, "mkv")
        })
    } else {
        Vec::new()
    };

    Ok(DbPlan {
        kind: DiscKind::Tv {
            episodes: main.iter().map(|(id, _)| *id).collect(),
            doubles: Vec::new(),
            long: Vec::new(),
        },
        identification: None,
        tv: Some(TvIdentification {
            candidates: vec![SeriesCandidate {
                series: series.summary(),
                title_score,
            }],
            season: Some(season_number),
            assignments,
            doubts: Vec::new(),
        }),
        library: Library::Shows,
        main,
        extras: dedupe_paths(extras),
        original_language: series.original_language.clone(),
    })
}

/// The record's bonus features worth filing, with where each goes.
/// Leaves out logos and warnings, "play all" titles, which only repeat the
/// others, and trailers for other films.
fn choose_extras(
    matched: &[MatchedTitle<'_>],
    taken: &[u32],
    names: &[&str],
    path: impl Fn(ExtraKind, &str) -> PathBuf,
) -> Vec<(u32, PathBuf)> {
    let mut extras = Vec::new();
    for m in matched {
        if taken.contains(&m.scan_id) || plays_all(&m.item.title) {
            continue;
        }
        let Some(kind) = extra_kind(m.item) else {
            continue;
        };
        if kind == ExtraKind::Trailers && !trailer_of(&m.item.title, names) {
            continue;
        }
        let name = if m.item.title.is_empty() {
            format!("Extra {}", extras.len() + 1)
        } else {
            m.item.title.clone()
        };
        extras.push((m.scan_id, path(kind, &name)));
    }
    extras
}

fn extra_kind(item: &RecordItem) -> Option<ExtraKind> {
    Some(match item.kind {
        ItemKind::Featurette => ExtraKind::Featurettes,
        ItemKind::DeletedScene => ExtraKind::DeletedScenes,
        ItemKind::Trailer => ExtraKind::Trailers,
        ItemKind::Interview => ExtraKind::Interviews,
        ItemKind::Short => ExtraKind::Shorts,
        ItemKind::Scene => ExtraKind::Scenes,
        // Bonus episodes on a film's disc, music videos and the rest.
        ItemKind::Extra | ItemKind::Music | ItemKind::Episode => ExtraKind::Extras,
        ItemKind::MainMovie | ItemKind::Other => return None,
    })
}

fn plays_all(description: &str) -> bool {
    let lower = description.to_lowercase();
    lower.contains("play all") || lower.contains("play-all")
}

/// True when a trailer is for this film: it names the film, or names nothing.
fn trailer_of(description: &str, names: &[&str]) -> bool {
    let rest: Vec<String> = plain_words(description)
        .into_iter()
        .filter(|w| !TRAILER_WORDS.contains(&w.as_str()) && !w.chars().all(|c| c.is_ascii_digit()))
        .collect();
    rest.is_empty() || best_similarity(&rest.join(" "), names) >= JUST_THE_TITLE
}

/// The edition a main title's description names: `None` when it is just the
/// film's title, `Some(label)` for a cut of it. Gives up (outer `None`) when
/// the description seems to name a different film.
fn edition_label(description: &str, names: &[&str]) -> Option<Option<String>> {
    let description = description.trim();
    if description.is_empty() || best_similarity(description, names) >= JUST_THE_TITLE {
        return Some(None);
    }
    // "Central Intelligence (Unrated Version)", "Heat - Director's Cut".
    let split = description
        .strip_suffix(')')
        .and_then(|d| d.rsplit_once('('))
        .or_else(|| description.rsplit_once(" - "))
        .or_else(|| description.rsplit_once(": "));
    if let Some((base, label)) = split {
        let label = label.trim().trim_end_matches(')').trim();
        if !label.is_empty() && best_similarity(base.trim(), names) >= SAME_NAME {
            return Some(Some(label.to_owned()));
        }
    }
    // "Theatrical Cut" on its own.
    let words = plain_words(description);
    words
        .iter()
        .any(|w| EDITION_WORDS.contains(&w.as_str()))
        .then(|| Some(description.to_owned()))
}

fn best_similarity(query: &str, names: &[&str]) -> f32 {
    names
        .iter()
        .map(|name| title_similarity(query, name))
        .fold(0.0, f32::max)
}

/// Lower-case words, with punctuation dropped.
fn plain_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Number repeated names (`Interview`, `Interview (2)`) so no two extras
/// share a path.
fn dedupe_paths(extras: Vec<(u32, PathBuf)>) -> Vec<(u32, PathBuf)> {
    let mut seen: Vec<PathBuf> = Vec::new();
    extras
        .into_iter()
        .map(|(id, path)| {
            let mut candidate = path.clone();
            let mut n = 2;
            while seen.contains(&candidate) {
                let stem = path
                    .file_stem()
                    .map_or_else(String::new, |s| s.to_string_lossy().into());
                let ext = path
                    .extension()
                    .map_or_else(String::new, |e| e.to_string_lossy().into());
                candidate = path.with_file_name(format!("{stem} ({n}).{ext}"));
                n += 1;
            }
            seen.push(candidate.clone());
            (id, candidate)
        })
        .collect()
}

fn find(scan: &DiscScan, id: u32) -> Option<&Title> {
    scan.titles.iter().find(|t| t.id == id)
}
