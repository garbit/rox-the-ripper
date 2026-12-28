//! Decide what to rip and where it goes from a disc's TheDiscDB record.
//!
//! A record is community data, so it is only acted on once TMDB agrees with
//! it: the film or series it names must exist under that TMDB id with a
//! matching title, the film must run about as long as the disc's main title,
//! and episodes must exist with names that agree. A record that does not
//! check out is set aside, and the disc is identified as if there were none.

use std::path::{Path, PathBuf};

use deunicode::deunicode;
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
use crate::library::{ExtraKind, MediaServer, MovieName, SeriesName};
use crate::makemkv::{DiscScan, Title};
use crate::settings::Settings;

use super::model::{DiscItem, DiscItemKind};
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
/// Two cuts this close, in minutes, to being as near TMDB's running time
/// are as good as tied, and so are two cuts this close in length.
const AS_GOOD_AS_TIED_MINS: f32 = 1.0;
const SAME_LENGTH_SECS: u32 = 60;
/// How far a cut's name is numbered to tell it from the others.
const MAX_SAME_NAME: u32 = 20;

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
    /// The film or the episodes, with where each goes. Of a film's cuts
    /// only the one that is the film itself is here.
    pub main: Vec<(u32, PathBuf)>,
    /// What is ripped along with it, as the settings ask: a film's other
    /// cuts, then bonus features.
    pub also: Vec<(u32, PathBuf)>,
    /// What else a film's disc holds that the settings did not ask for:
    /// its other cuts, then its bonus features.
    pub offered: Vec<DiscItem>,
    pub original_language: Option<String>,
    /// For each cut that an earlier version of the app filed as a version
    /// of its own (not under the film's plain name), the cut's title and
    /// the paths it went to for either media server. Empty for one main
    /// title, a missing or repeated label, or a series. See [`filed_before`].
    pub filed_before: Vec<(u32, Vec<PathBuf>)>,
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
    /// TMDB refused the key, so the record could not be checked against it.
    TmdbRefused,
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
    match error {
        MetadataError::Unauthorized => DiscDbSkip::TmdbRefused,
        other => DiscDbSkip::LookupFailed {
            detail: other.to_string(),
        },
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

    // Several main titles must be cuts of the one film, each named
    // differently.
    let years: Vec<u32> = film.year.into_iter().chain(record.media.year).collect();
    let mut labels: Vec<Option<String>> = Vec::new();
    if mains.len() > 1 {
        for main in &mains {
            let label =
                edition_label(&main.item.title, &names, &years).ok_or(DiscDbSkip::SeveralFilms)?;
            if labels.contains(&label) {
                return Err(DiscDbSkip::SeveralFilms);
            }
            labels.push(label);
        }
    } else {
        labels.push(None);
    }

    // One of them is the film: the one called theatrical, failing that the
    // one called nothing but the film's name, failing that the one that
    // runs nearest TMDB's time.
    let secs: Vec<Option<u32>> = mains
        .iter()
        .map(|m| find(scan, m.scan_id).and_then(|t| t.duration_secs))
        .collect();
    let theatrical: Vec<usize> = (0..mains.len())
        .filter(|&i| labels[i].as_deref().is_some_and(says_theatrical))
        .collect();
    let unlabelled: Vec<usize> = (0..mains.len()).filter(|&i| labels[i].is_none()).collect();
    let named_as_the_film = !theatrical.is_empty() || !unlabelled.is_empty();
    let pool = match (theatrical.is_empty(), unlabelled.is_empty()) {
        (false, _) => theatrical,
        (true, false) => unlabelled,
        (true, true) => (0..mains.len()).collect(),
    };
    let nearest: Vec<(Option<f32>, Option<u32>)> =
        pool.iter().map(|&i| (deltas[i], secs[i])).collect();
    let film_index = nearest_cut(&nearest).map_or(pool[0], |nth| pool[nth]);

    let name = MovieName {
        title: &film.title,
        year: film.year,
        tmdb_id: film.id,
        server: settings.media_server,
    };
    // The film is filed under its plain name. Only one picked by its
    // running time from cuts that all carry a name keeps its own.
    let version = labels[film_index].as_deref().filter(|_| !named_as_the_film);
    let film_id = mains[film_index].scan_id;
    let film_target = name.file_path(&settings.movies_dir, version, "mkv");

    // The other cuts, nearest TMDB's time first.
    let mut order: Vec<usize> = (0..mains.len()).filter(|&i| i != film_index).collect();
    order.sort_by(|&a, &b| {
        let key = |i: usize| deltas[i].unwrap_or(f32::MAX);
        key(a).total_cmp(&key(b))
    });
    let cuts: Vec<(u32, Option<String>)> = order
        .iter()
        .map(|&i| (mains[i].scan_id, labels[i].clone()))
        .collect();
    let mut others = name_cuts(
        scan,
        &name,
        &settings.movies_dir,
        (film_id, &film_target),
        &cuts,
    );
    let taken: Vec<u32> = mains.iter().map(|m| m.scan_id).collect();
    let extras = choose_extras(matched, &taken, &names, |kind, extra| {
        name.extra_path(&settings.movies_dir, kind, extra, "mkv")
    });
    others.extend(dedupe_paths(extras).into_iter().filter_map(|extra| {
        let title = find(scan, extra.title_id)?;
        Some(DiscItem::offered(
            title,
            DiscItemKind::Extra,
            extra.name,
            extra.group.map(str::to_owned),
            extra.target,
        ))
    }));
    let (also, offered) = wanted_and_offered(others, settings);

    let summary = film.summary();
    let candidate = MovieCandidate {
        runtime_mins: film.runtime_mins,
        score: 1.0,
        title_score,
        runtime_delta_mins: deltas[film_index].or(closest),
        movie: summary,
    };
    Ok(DbPlan {
        kind: DiscKind::Movie {
            main: film_id,
            alternates: cuts.iter().map(|(id, _)| *id).collect(),
        },
        identification: Some(MovieIdentification {
            candidates: vec![candidate],
            confident: true,
        }),
        tv: None,
        library: Library::Movies,
        main: vec![(film_id, film_target)],
        also,
        offered,
        original_language: film.original_language.clone(),
        filed_before: filed_before(&mains, &names, &name, &settings.movies_dir),
    })
}

/// Which of a film's cuts is the film: the one that runs nearest TMDB's
/// time. Cuts within a minute of being as near are as good as tied, and of
/// those the shortest is taken: what was shown in cinemas is seldom the
/// longer cut. Each cut is how far it is from TMDB's time, in minutes, and
/// how long it runs, where known.
pub(super) fn nearest_cut(cuts: &[(Option<f32>, Option<u32>)]) -> Option<usize> {
    let far = |delta: Option<f32>| delta.unwrap_or(f32::MAX);
    let least = cuts.iter().map(|(delta, _)| far(*delta)).reduce(f32::min)?;
    cuts.iter()
        .enumerate()
        .filter(|(_, (delta, _))| far(*delta) <= least + AS_GOOD_AS_TIED_MINS)
        .min_by_key(|(_, (_, secs))| secs.unwrap_or(u32::MAX))
        .map(|(index, _)| index)
}

/// What to call a cut that carries no name of its own: how it runs against
/// the film.
pub(super) fn length_label(cut_secs: Option<u32>, film_secs: Option<u32>) -> &'static str {
    match (cut_secs, film_secs) {
        (Some(cut), Some(film)) if cut > film.saturating_add(SAME_LENGTH_SECS) => "Longer Cut",
        (Some(cut), Some(film)) if cut.saturating_add(SAME_LENGTH_SECS) < film => "Shorter Cut",
        _ => "Other Version",
    }
}

/// A film's other cuts, each with the name it goes by and where it would be
/// filed as a version of the film. `cuts` gives each one's title and the
/// name the disc's record has for it; one with none is named by its length.
/// A name already taken gets a number, so no two share a file.
pub(super) fn name_cuts(
    scan: &DiscScan,
    name: &MovieName<'_>,
    movies_dir: &Path,
    film: (u32, &Path),
    cuts: &[(u32, Option<String>)],
) -> Vec<DiscItem> {
    let film_secs = find(scan, film.0).and_then(|t| t.duration_secs);
    let mut taken: Vec<PathBuf> = vec![film.1.to_owned()];
    let mut items = Vec::new();
    for (id, label) in cuts {
        let Some(title) = find(scan, *id) else {
            continue;
        };
        let by_length = length_label(title.duration_secs, film_secs);
        let label = label.clone().unwrap_or_else(|| by_length.to_owned());
        // The file name is what must differ: two names can come to the
        // same one once made safe for a file, or cut short for Plex, where
        // a number on the end is cut off with the rest. The name by length
        // is short enough to keep its number.
        let numbered = |label: &str| {
            let label = label.to_owned();
            std::iter::once(label.clone())
                .chain((2..=MAX_SAME_NAME).map(move |n| format!("{label} {n}")))
        };
        let free = numbered(&label)
            .chain(numbered(by_length))
            .map(|named| {
                let target = name.file_path(movies_dir, Some(&named), "mkv");
                (named, target)
            })
            .find(|(_, target)| !taken.contains(target));
        let Some((named, target)) = free else {
            continue;
        };
        taken.push(target.clone());
        items.push(DiscItem::offered(
            title,
            DiscItemKind::Cut,
            named,
            None,
            target,
        ));
    }
    items
}

/// Sort what a film's disc holds besides the film into what the settings
/// ask for from the start, with where each goes, and what is only offered.
pub(super) fn wanted_and_offered(
    items: Vec<DiscItem>,
    settings: &Settings,
) -> (Vec<(u32, PathBuf)>, Vec<DiscItem>) {
    let (wanted, offered): (Vec<DiscItem>, Vec<DiscItem>) =
        items.into_iter().partition(|item| match item.kind {
            DiscItemKind::Cut => settings.other_cuts,
            DiscItemKind::Extra => settings.extras,
        });
    let wanted = wanted
        .into_iter()
        .map(|item| (item.title_id, item.target))
        .collect();
    (wanted, offered)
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
    let also = if settings.extras {
        let taken: Vec<u32> = main.iter().map(|(id, _)| *id).collect();
        let extras = choose_extras(matched, &taken, &names, |kind, extra| {
            name.season_extra_path(&settings.shows_dir, season_number, kind, extra, "mkv")
        });
        dedupe_paths(extras)
            .into_iter()
            .map(|extra| (extra.title_id, extra.target))
            .collect()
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
        also,
        // Only a film's disc is offered piece by piece.
        offered: Vec::new(),
        original_language: series.original_language.clone(),
        filed_before: Vec::new(),
    })
}

/// Where each of a film's cuts was filed, for either media server, before
/// only one of them was copied as the film. Then a disc with several was
/// filed whole, each cut as a version under the name [`label_before`] gave
/// it, or under the film's plain name when that was none; and not at all
/// from this record when a name was missing or two were the same. Only the
/// cuts that had a version of their own are listed: a plain name is where
/// the film is filed now. These exact paths, and no others, say a cut is
/// filed already: any other version beside the film may be a different
/// disc's cut and is no sign of this one.
fn filed_before(
    mains: &[&MatchedTitle<'_>],
    names: &[&str],
    name: &MovieName<'_>,
    movies_dir: &Path,
) -> Vec<(u32, Vec<PathBuf>)> {
    if mains.len() < 2 {
        return Vec::new();
    }
    let mut labels: Vec<Option<String>> = Vec::new();
    for main in mains {
        match label_before(&main.item.title, names) {
            Some(label) if !labels.contains(&label) => labels.push(label),
            _ => return Vec::new(),
        }
    }
    mains
        .iter()
        .zip(&labels)
        .filter_map(|(main, label)| {
            let label = label.as_deref()?;
            let paths = [MediaServer::Jellyfin, MediaServer::Plex]
                .into_iter()
                .map(|server| {
                    MovieName {
                        server,
                        ..name.clone()
                    }
                    .file_path(movies_dir, Some(label), "mkv")
                })
                .collect();
            Some((main.scan_id, paths))
        })
        .collect()
}

/// The name a cut was filed under as a version before only one cut was
/// copied as the film, as it was worked out then, unchanged: `None` for the
/// film's title alone, and an outer `None` when the description seemed to
/// name a different film. Kept only to find those files; new names come
/// from [`edition_label`].
fn label_before(description: &str, names: &[&str]) -> Option<Option<String>> {
    let description = description.trim();
    if description.is_empty() || best_similarity(description, names) >= JUST_THE_TITLE {
        return Some(None);
    }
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
    let words = plain_words(description);
    words
        .iter()
        .any(|w| EDITION_WORDS.contains(&w.as_str()))
        .then(|| Some(description.to_owned()))
}

/// A bonus feature the record names.
struct NamedExtra {
    title_id: u32,
    name: String,
    /// The kind it is, in words, where the record says more than "extra".
    group: Option<&'static str>,
    target: PathBuf,
}

/// The record's bonus features worth filing, with where each goes.
/// Leaves out logos and warnings, "play all" titles, which only repeat the
/// others, and trailers for other films.
fn choose_extras(
    matched: &[MatchedTitle<'_>],
    taken: &[u32],
    names: &[&str],
    path: impl Fn(ExtraKind, &str) -> PathBuf,
) -> Vec<NamedExtra> {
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
        extras.push(NamedExtra {
            title_id: m.scan_id,
            target: path(kind, &name),
            name,
            group: group_name(m.item.kind),
        });
    }
    extras
}

/// What a person would call a bonus feature of this kind. `None` for the
/// kinds that say no more than that it is one.
fn group_name(kind: ItemKind) -> Option<&'static str> {
    Some(match kind {
        ItemKind::Featurette => "Featurette",
        ItemKind::DeletedScene => "Deleted scene",
        ItemKind::Trailer => "Trailer",
        ItemKind::Interview => "Interview",
        ItemKind::Short => "Short",
        ItemKind::Scene => "Scene",
        ItemKind::Music => "Music",
        ItemKind::Episode => "Episode",
        ItemKind::Extra | ItemKind::MainMovie | ItemKind::Other => return None,
    })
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
/// the description seems to name a different film. `years` are the film's
/// year as TMDB and the record give it.
fn edition_label(description: &str, names: &[&str], years: &[u32]) -> Option<Option<String>> {
    let description = description.trim();
    if description.is_empty() || best_similarity(description, names) >= JUST_THE_TITLE {
        return Some(None);
    }
    // What follows the film's whole title and year, when it begins so.
    let rest = after_the_title(description, names, years);
    // "Alien (1979)": the film's name and year, and nothing more.
    if rest.as_deref() == Some("") {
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
            if years.iter().any(|year| label == year.to_string()) {
                return Some(None);
            }
            // A title with a colon of its own ("2001: A Space Odyssey
            // Special Edition") is split inside the title: what follows the
            // whole title is the label.
            return Some(Some(rest.unwrap_or_else(|| label.to_owned())));
        }
    }
    // "Theatrical Cut" on its own, or "Alien 1979 Theatrical Release".
    let words = plain_words(description);
    words
        .iter()
        .any(|w| EDITION_WORDS.contains(&w.as_str()))
        .then(|| Some(rest.unwrap_or_else(|| description.to_owned())))
}

/// What a description says after the film's whole title and year at its
/// front: "Alien 1979 Theatrical Release" gives "Theatrical Release", and
/// "Alien (1979)" nothing at all. `None` when it does not begin with the
/// title.
fn after_the_title(description: &str, names: &[&str], years: &[u32]) -> Option<String> {
    // Words as they are compared: no case, accents or punctuation. A word
    // that is only punctuation ("&", "-") is passed over on both sides.
    let key = |word: &str| -> String {
        deunicode(word)
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect()
    };
    let words: Vec<&str> = description.split_whitespace().collect();
    let keys: Vec<String> = words.iter().map(|word| key(word)).collect();
    // Where each word that says something is.
    let solid: Vec<usize> = (0..keys.len()).filter(|&i| !keys[i].is_empty()).collect();
    let title_words = names
        .iter()
        .map(|name| {
            name.split_whitespace()
                .map(key)
                .filter(|k| !k.is_empty())
                .collect::<Vec<String>>()
        })
        .filter(|title| {
            !title.is_empty()
                && solid.len() >= title.len()
                && solid[..title.len()]
                    .iter()
                    .map(|&i| &keys[i])
                    .eq(title.iter())
        })
        .map(|title| title.len())
        .max()?;
    let mut skip = solid[title_words - 1] + 1;
    // A dash or colon standing alone between the title, the year and the
    // label is passed over with them.
    let past_marks = |mut at: usize| {
        while keys.get(at).is_some_and(String::is_empty) {
            at += 1;
        }
        at
    };
    let year_at = past_marks(skip);
    if keys
        .get(year_at)
        .is_some_and(|k| years.iter().any(|year| *k == year.to_string()))
    {
        skip = year_at + 1;
    }
    skip = past_marks(skip);
    let rest = words[skip.min(words.len())..].join(" ");
    // "(Director's Cut)" says no more than "Director's Cut".
    let rest = rest.trim();
    let rest = rest
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .or_else(|| rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')))
        .unwrap_or(rest);
    Some(rest.trim().to_owned())
}

/// True for a label that says the cut is the one shown in cinemas.
fn says_theatrical(label: &str) -> bool {
    plain_words(label).iter().any(|word| word == "theatrical")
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
fn dedupe_paths(extras: Vec<NamedExtra>) -> Vec<NamedExtra> {
    let mut seen: Vec<PathBuf> = Vec::new();
    extras
        .into_iter()
        .map(|mut extra| {
            let (path, name) = (extra.target.clone(), extra.name.clone());
            let mut n = 2;
            while seen.contains(&extra.target) {
                let stem = path
                    .file_stem()
                    .map_or_else(String::new, |s| s.to_string_lossy().into());
                let ext = path
                    .extension()
                    .map_or_else(String::new, |e| e.to_string_lossy().into());
                extra.target = path.with_file_name(format!("{stem} ({n}).{ext}"));
                extra.name = format!("{name} ({n})");
                n += 1;
            }
            seen.push(extra.target.clone());
            extra
        })
        .collect()
}

fn find(scan: &DiscScan, id: u32) -> Option<&Title> {
    scan.titles.iter().find(|t| t.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::MediaServer;

    #[test]
    fn a_refused_key_is_told_from_tmdb_being_out_of_reach() {
        assert_eq!(
            lookup_failed(MetadataError::Unauthorized),
            DiscDbSkip::TmdbRefused
        );
        assert!(matches!(
            lookup_failed(MetadataError::Network("down".into())),
            DiscDbSkip::LookupFailed { .. }
        ));
    }

    #[test]
    fn a_cuts_label_loses_the_films_title_and_year() {
        let label = |description: &str| edition_label(description, &["Alien"], &[1979]);
        let cut = |label: &str| Some(Some(label.to_owned()));
        // The whole description names the cut: the film's name and year
        // at its front say nothing more.
        assert_eq!(
            label("Alien 1979 Theatrical Release"),
            cut("Theatrical Release")
        );
        assert_eq!(label("Alien Director's Cut"), cut("Director's Cut"));
        assert_eq!(label("Alien (1979) Director's Cut"), cut("Director's Cut"));
        assert_eq!(
            label("ALIEN, 1979, Extended Edition"),
            cut("Extended Edition")
        );
        assert_eq!(
            label("Alien - 1979 - Special Edition"),
            cut("Special Edition")
        );
        // Marked off from the title by the record itself.
        assert_eq!(label("Alien (Director's Cut)"), cut("Director's Cut"));
        assert_eq!(label("Alien - Theatrical Cut"), cut("Theatrical Cut"));
        assert_eq!(label("Alien: Director's Cut"), cut("Director's Cut"));
        // Already just the label, or not beginning with the title.
        assert_eq!(label("Theatrical Cut"), cut("Theatrical Cut"));
        assert_eq!(
            label("The 2003 Director's Cut"),
            cut("The 2003 Director's Cut")
        );
        // A year that is not the film's is part of the label.
        assert_eq!(
            label("Alien 2003 Director's Cut"),
            cut("2003 Director's Cut")
        );
        // Another film's name is not this film's, however it starts.
        assert_eq!(
            label("Aliens Special Edition"),
            cut("Aliens Special Edition")
        );
        // Just the film.
        assert_eq!(label("Alien"), Some(None));
        assert_eq!(label(""), Some(None));
        // Its name and year say no more than its name.
        assert_eq!(label("Alien (1979)"), Some(None));
        assert_eq!(label("Alien - 1979"), Some(None));
        assert_eq!(label("Alien 1979"), Some(None));
        // Nothing says it is a cut of this film.
        assert_eq!(label("Prometheus"), None);
    }

    #[test]
    fn a_title_is_matched_whatever_its_accents_and_either_of_its_names() {
        let names = ["Amélie", "Le Fabuleux Destin d'Amélie Poulain"];
        let label = |description: &str| edition_label(description, &names, &[2001]);
        assert_eq!(
            label("Amelie Extended Version"),
            Some(Some("Extended Version".to_owned()))
        );
        assert_eq!(
            label("Le Fabuleux Destin d'Amélie Poulain 2001 Uncut"),
            Some(Some("Uncut".to_owned()))
        );
        // Both of TMDB's years and the record's are the film's.
        assert_eq!(
            edition_label("Amélie 2002 Special Edition", &names, &[2001, 2002]),
            Some(Some("Special Edition".to_owned()))
        );
    }

    #[test]
    fn a_title_with_marks_of_its_own_is_taken_off_a_label_whole() {
        let label = |description: &str, title: &str, year: u32| {
            edition_label(description, &[title], &[year]).flatten()
        };
        let cut = |label: &str| Some(label.to_owned());
        assert_eq!(
            label(
                "Fast & Furious 6 Extended Edition",
                "Fast & Furious 6",
                2013
            ),
            cut("Extended Edition")
        );
        assert_eq!(
            label("Mr. & Mrs. Smith Unrated Edition", "Mr. & Mrs. Smith", 2005),
            cut("Unrated Edition")
        );
        // A colon in the title is not where the label begins.
        assert_eq!(
            label(
                "2001: A Space Odyssey Special Edition",
                "2001: A Space Odyssey",
                1968
            ),
            cut("Special Edition")
        );
        assert_eq!(
            label(
                "Léon: The Professional Extended Version",
                "Léon: The Professional",
                1994
            ),
            cut("Extended Version")
        );
        assert_eq!(
            label(
                "Mission: Impossible - Ghost Protocol - Theatrical Cut",
                "Mission: Impossible - Ghost Protocol",
                2011
            ),
            cut("Theatrical Cut")
        );
        // Marked off by the record, after a title with a colon.
        assert_eq!(
            label("Blade Runner: The Final Cut", "Blade Runner", 1982),
            cut("The Final Cut")
        );
    }

    #[test]
    fn theatrical_is_a_word_in_the_label_in_any_case() {
        assert!(says_theatrical("Theatrical Release"));
        assert!(says_theatrical("THEATRICAL"));
        assert!(says_theatrical("Original (theatrical) version"));
        assert!(!says_theatrical("Director's Cut"));
        assert!(!says_theatrical("Theatre Cut"));
    }

    #[test]
    fn the_film_is_the_cut_nearest_tmdbs_time_and_of_near_ties_the_shorter() {
        let cut = |off: f32, secs: u32| (Some(off), Some(secs));
        assert_eq!(nearest_cut(&[]), None);
        assert_eq!(nearest_cut(&[cut(13.0, 6600), cut(0.1, 5586)]), Some(1));
        assert_eq!(nearest_cut(&[cut(0.1, 5586), cut(13.0, 6600)]), Some(0));
        // Within a minute of being as near: the shorter, wherever it is.
        assert_eq!(nearest_cut(&[cut(0.4, 6997), cut(1.2, 6949)]), Some(1));
        assert_eq!(nearest_cut(&[cut(1.2, 6949), cut(0.4, 6997)]), Some(0));
        // Over a minute further off is not a tie.
        assert_eq!(nearest_cut(&[cut(0.4, 6997), cut(1.5, 6930)]), Some(0));
        // The same length: the first.
        assert_eq!(nearest_cut(&[cut(0.0, 5586), cut(0.0, 5586)]), Some(0));
        // A cut of unknown length is as far off as can be.
        assert_eq!(nearest_cut(&[(None, None), cut(4.0, 5586)]), Some(1));
        // TMDB gives no time: the shortest.
        assert_eq!(
            nearest_cut(&[(None, Some(7000)), (None, Some(6000))]),
            Some(1)
        );
    }

    #[test]
    fn an_unnamed_cut_goes_by_its_length_against_the_film() {
        assert_eq!(length_label(Some(6600), Some(5586)), "Longer Cut");
        assert_eq!(length_label(Some(5000), Some(5586)), "Shorter Cut");
        // Within a minute either way.
        assert_eq!(length_label(Some(5646), Some(5586)), "Other Version");
        assert_eq!(length_label(Some(5526), Some(5586)), "Other Version");
        assert_eq!(length_label(Some(5647), Some(5586)), "Longer Cut");
        assert_eq!(length_label(None, Some(5586)), "Other Version");
        assert_eq!(length_label(Some(5586), None), "Other Version");
    }

    fn scan_of(secs: &[u32]) -> DiscScan {
        DiscScan {
            titles: secs
                .iter()
                .enumerate()
                .map(|(id, secs)| Title {
                    id: id as u32,
                    name: None,
                    duration_secs: Some(*secs),
                    size_bytes: Some(1_000_000 * u64::from(*secs)),
                    chapters: None,
                    source_file: None,
                    original_title_id: None,
                    segments_count: None,
                    segments_map: None,
                    output_file: None,
                    streams: Vec::new(),
                })
                .collect(),
            ..DiscScan::default()
        }
    }

    #[test]
    fn cuts_that_would_share_a_name_are_numbered() {
        let scan = scan_of(&[5586, 6600, 6700, 5590, 6800]);
        let name = MovieName {
            title: "Alien",
            year: Some(1979),
            tmdb_id: 348,
            server: MediaServer::Jellyfin,
        };
        let movies = Path::new("/m");
        let film = name.file_path(movies, None, "mkv");
        let cuts = name_cuts(
            &scan,
            &name,
            movies,
            (0, &film),
            &[
                (1, None),
                (2, None),
                (3, None),
                // Named by the record like one named by its length.
                (4, Some("Longer Cut".to_owned())),
                // Not on the disc.
                (9, None),
            ],
        );
        let named: Vec<(u32, &str, String)> = cuts
            .iter()
            .map(|cut| {
                assert_eq!(cut.kind, DiscItemKind::Cut);
                assert_eq!(cut.group, None);
                let file = cut.target.file_name().unwrap().to_string_lossy();
                (cut.title_id, cut.name.as_str(), file.into_owned())
            })
            .collect();
        let folder = "Alien (1979) [tmdbid-348]";
        assert_eq!(
            named,
            [
                (1, "Longer Cut", format!("{folder} - Longer Cut.mkv")),
                (2, "Longer Cut 2", format!("{folder} - Longer Cut 2.mkv")),
                (3, "Other Version", format!("{folder} - Other Version.mkv")),
                (4, "Longer Cut 3", format!("{folder} - Longer Cut 3.mkv")),
            ]
        );
        assert_eq!(cuts[0].duration_secs, Some(6600));
        assert_eq!(cuts[0].size_bytes, Some(6_600_000_000));

        // A name that is nothing once made safe for a file would land on
        // the film itself, so it is numbered too.
        let blank = name_cuts(&scan, &name, movies, (0, &film), &[(1, Some("///".into()))]);
        assert_eq!(blank.len(), 1);
        assert_ne!(blank[0].target, film);

        // Plex cuts an edition's name short: two long names that differ
        // only at the end must not become one file.
        let plex = MovieName {
            server: MediaServer::Plex,
            ..name
        };
        let film = plex.file_path(movies, None, "mkv");
        let long = "The Assembly Cut With All The Deleted Scenes";
        let cuts = name_cuts(
            &scan,
            &plex,
            movies,
            (0, &film),
            &[
                (1, Some(format!("{long} One"))),
                (2, Some(format!("{long} Two"))),
            ],
        );
        let named: Vec<(&str, String)> = cuts
            .iter()
            .map(|cut| {
                let file = cut.target.file_name().unwrap().to_string_lossy();
                (cut.name.as_str(), file.into_owned())
            })
            .collect();
        let folder = "Alien (1979) {tmdb-348}";
        assert_eq!(
            named,
            [
                (
                    "The Assembly Cut With All The Deleted Scenes One",
                    format!("{folder} {{edition-The Assembly Cut With All The De}}.mkv")
                ),
                ("Longer Cut", format!("{folder} {{edition-Longer Cut}}.mkv")),
            ]
        );
    }

    #[test]
    fn what_is_asked_for_is_ripped_with_the_film_and_the_rest_offered() {
        let scan = scan_of(&[5586, 6600, 300]);
        let item = |id: usize, kind: DiscItemKind| {
            DiscItem::offered(
                &scan.titles[id],
                kind,
                format!("Title {id}"),
                None,
                PathBuf::from(format!("/m/{id}.mkv")),
            )
        };
        let both = || vec![item(1, DiscItemKind::Cut), item(2, DiscItemKind::Extra)];
        let split = |other_cuts: bool, extras: bool| {
            let settings = Settings {
                other_cuts,
                extras,
                ..Settings::default()
            };
            let (wanted, offered) = wanted_and_offered(both(), &settings);
            (
                wanted.iter().map(|(id, _)| *id).collect::<Vec<u32>>(),
                offered.iter().map(|i| i.title_id).collect::<Vec<u32>>(),
            )
        };
        assert_eq!(split(false, false), (vec![], vec![1, 2]));
        assert_eq!(split(true, false), (vec![1], vec![2]));
        assert_eq!(split(false, true), (vec![2], vec![1]));
        assert_eq!(split(true, true), (vec![1, 2], vec![]));
    }

    #[test]
    fn cuts_filed_as_versions_are_looked_for_where_they_went_and_nowhere_else() {
        let item = |title: &str| RecordItem {
            title: title.to_owned(),
            kind: ItemKind::MainMovie,
            season: None,
            episodes: None,
        };
        let (theatrical, directors, plain) = (
            item("Alien 1979 Theatrical Release"),
            item("Alien Director's Cut"),
            item("Alien"),
        );
        let name = MovieName {
            title: "Alien",
            year: Some(1979),
            tmdb_id: 348,
            server: MediaServer::Jellyfin,
        };
        let movies = Path::new("/m");
        let filed = |items: &[&RecordItem]| {
            let titles: Vec<MatchedTitle> = (0u32..)
                .zip(items)
                .map(|(scan_id, item)| MatchedTitle { scan_id, item })
                .collect();
            let mains: Vec<&MatchedTitle> = titles.iter().collect();
            filed_before(&mains, &["Alien"], &name, movies)
        };
        // With no folder for the film yet, each server's own is named.
        let paths = |jellyfin: &str, plex: &str| {
            let (j, p) = ("Alien (1979) [tmdbid-348]", "Alien (1979) {tmdb-348}");
            vec![
                PathBuf::from(format!("/m/{j}/{j} - {jellyfin}.mkv")),
                PathBuf::from(format!("/m/{p}/{p} {{edition-{plex}}}.mkv")),
            ]
        };
        // Each cut under the whole description, for either server.
        assert_eq!(
            filed(&[&theatrical, &directors]),
            [
                (
                    0,
                    paths(
                        "Alien 1979 Theatrical Release",
                        "Alien 1979 Theatrical Release"
                    )
                ),
                (1, paths("Alien Director's Cut", "Alien Director's Cut")),
            ]
        );
        // One called by the film's name alone went under its plain name.
        assert_eq!(
            filed(&[&plain, &directors]),
            [(1, paths("Alien Director's Cut", "Alien Director's Cut"))]
        );
        // One cut alone was the film, under its plain name.
        assert!(filed(&[&theatrical]).is_empty());
        // Two cuts that went by the same name, or one that seemed another
        // film, kept the disc from being filed from its record at all.
        assert!(filed(&[&directors, &directors]).is_empty());
        assert!(filed(&[&theatrical, &item("Prometheus")]).is_empty());
    }
}
