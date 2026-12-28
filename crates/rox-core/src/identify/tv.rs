//! Match a disc of TV episodes to a series, a season and episode numbers.
//!
//! Evidence is the cleaned label (`FRIENDS_S2_D1` → "friends", season 2,
//! disc 1), the episode titles in disc order with their lengths, and the last
//! episode already filed for that series and season.
//!
//! This is the least certain kind of identification, so every reason for
//! doubt is reported and a mapping is only "confident" when there is none. An
//! uncertain result still carries its best guess, for a person to correct.

use serde::{Deserialize, Serialize};

use super::label::LabelInfo;
use super::movie::{far_better_known, runtime_delta_mins, title_similarity};
use super::tmdb::{Episode, MetadataError, Season, SeriesSummary, TvMetadata};

const MAX_SHORTENED_SEARCHES: usize = 2;
const ACCEPT_TITLE_SCORE: f32 = 0.80;
const ACCEPT_MARGIN: f32 = 0.15;
const YEAR_MATCH_BONUS: f32 = 0.05;
const YEAR_MISMATCH_PENALTY: f32 = 0.20;
/// A title may differ from the listed running time by this many minutes, or
/// by this fraction of it, whichever is larger.
const RUNTIME_SLACK_MINS: f32 = 3.0;
const RUNTIME_SLACK_FRACTION: f32 = 0.12;
/// How many same-named series are tested against the evidence.
const MAX_CONTENDERS: usize = 4;
/// When several same-named series fit, the best must be this many times more
/// popular than the next to be chosen without a person.
const POPULARITY_LEAD: f64 = 4.0;

/// One episode-length title on the disc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpisodeTitle {
    pub id: u32,
    pub duration_secs: u32,
    /// Runs about twice the usual length, so probably holds two episodes.
    pub double: bool,
}

pub struct TvEvidence<'a> {
    pub label: &'a LabelInfo,
    /// Episode titles in disc order.
    pub titles: &'a [EpisodeTitle],
    pub frame_rate: Option<f64>,
    /// The last episode already filed for a series id and season, if any.
    /// This is how disc 2 of a season knows where disc 1 stopped.
    pub last_filed: &'a (dyn Fn(u64, u32) -> Option<u32> + Sync),
    /// The numbered discs of earlier rips that were filed whole, when a
    /// record of them is kept. A later disc carries on from the library
    /// only when the disc before it is among them, ending on the library's
    /// last episode. `None` keeps no record, and trusts the library.
    pub filed_whole: Option<&'a [WholeDisc]>,
}

/// A numbered TV disc whose rip was filed whole: which disc of which season
/// of which series it was, and the last episode it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WholeDisc {
    pub series_id: u64,
    pub season: u32,
    pub number: u32,
    pub last: u32,
}

/// True when disc `number` of a series' season may carry on from `last`,
/// the season's last episode in the library: the disc before it was filed
/// whole, and that episode is its last. Otherwise a disc between them may
/// never have been ripped.
pub fn carries_on_from_library(
    filed_whole: &[WholeDisc],
    series_id: u64,
    season: u32,
    number: u32,
    last: u32,
) -> bool {
    number > 1
        && filed_whole.iter().any(|disc| {
            disc.series_id == series_id
                && disc.season == season
                && disc.number == number - 1
                && disc.last == last
        })
}

impl TvEvidence<'_> {
    /// True when the record of earlier rips, if one is kept, lets disc
    /// `number` carry on from `last` in the library.
    fn may_follow(&self, series_id: u64, season: u32, number: u32, last: u32) -> bool {
        self.filed_whole
            .is_none_or(|whole| carries_on_from_library(whole, series_id, season, number, last))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesCandidate {
    pub series: SeriesSummary,
    pub title_score: f32,
}

/// Where one title would be filed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeAssignment {
    pub title_id: u32,
    pub episode: u32,
    /// Set when the title holds several consecutive episodes.
    pub last_episode: Option<u32>,
    pub episode_name: Option<String>,
    /// Difference between the title's length and the listed running time.
    pub runtime_delta_mins: Option<f32>,
}

/// A reason the mapping cannot be trusted without a person looking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TvDoubt {
    /// The label names no series, or none was found.
    NoSeries,
    /// More than one series fits the name.
    SeriesUnclear,
    /// The label does not say which season, and the series has several.
    SeasonUnknown,
    /// Not disc 1, and the previous disc of this season has not been filed.
    StartUnknown,
    /// More episodes on the disc than remain in the season.
    PastEndOfSeason,
    /// A title's length does not fit the episode it would be filed as.
    RuntimeMismatch,
    /// No running times are listed, so the mapping could not be checked.
    RuntimesUnknown,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TvIdentification {
    /// Series candidates, best first.
    pub candidates: Vec<SeriesCandidate>,
    pub season: Option<u32>,
    /// Best-guess mapping, one entry per title, in disc order.
    pub assignments: Vec<EpisodeAssignment>,
    /// Empty when the mapping can be filed as it stands.
    pub doubts: Vec<TvDoubt>,
}

impl TvIdentification {
    pub fn series(&self) -> Option<&SeriesSummary> {
        self.candidates.first().map(|c| &c.series)
    }

    /// True when the mapping can be filed without review.
    pub fn confident(&self) -> bool {
        self.doubts.is_empty() && !self.assignments.is_empty() && self.season.is_some()
    }

    fn doubt(&mut self, doubt: TvDoubt) {
        if !self.doubts.contains(&doubt) {
            self.doubts.push(doubt);
        }
    }
}

pub async fn identify_tv(
    meta: &impl TvMetadata,
    evidence: &TvEvidence<'_>,
) -> Result<TvIdentification, MetadataError> {
    let plain = choose(meta, evidence.label, &Kind::Disc(evidence)).await?;
    if plain.confident() {
        return Ok(plain);
    }
    // `BLACK_ADDER_II` is series 2 of "Blackadder": try the label's last word
    // as a season number, and keep that reading only if it settles the disc.
    if let Some(label) = evidence.label.trailing_season() {
        let hinted = TvEvidence {
            label: &label,
            titles: evidence.titles,
            frame_rate: evidence.frame_rate,
            last_filed: evidence.last_filed,
            filed_whole: evidence.filed_whole,
        };
        let found = choose(meta, &label, &Kind::Disc(&hinted)).await?;
        if found.confident() {
            return Ok(found);
        }
    }
    Ok(plain)
}

/// Identify a disc some of whose titles (`long`) run longer than the rest
/// and may be episodes or bonus features.
///
/// They are taken as episodes first, so a long pilot or finale is kept. If
/// that does not settle the disc but leaving them out does, they were bonus
/// features: the second value is then true and the mapping has no entry for
/// them.
pub async fn identify_tv_with_long(
    meta: &impl TvMetadata,
    evidence: &TvEvidence<'_>,
    long: &[u32],
) -> Result<(TvIdentification, bool), MetadataError> {
    let all = identify_tv(meta, evidence).await?;
    if all.confident() || long.is_empty() {
        return Ok((all, false));
    }
    let rest: Vec<EpisodeTitle> = evidence
        .titles
        .iter()
        .filter(|t| !long.contains(&t.id))
        .copied()
        .collect();
    if rest.is_empty() {
        return Ok((all, false));
    }
    let without = TvEvidence {
        label: evidence.label,
        titles: &rest,
        frame_rate: evidence.frame_rate,
        last_filed: evidence.last_filed,
        filed_whole: evidence.filed_whole,
    };
    let found = identify_tv(meta, &without).await?;
    if found.confident() {
        Ok((found, true))
    } else {
        Ok((all, false))
    }
}

/// What is known about a single file whose name already states its episode,
/// such as `Friends S02E03.mkv`.
pub struct EpisodeFileEvidence<'a> {
    /// The part of the name before the episode code.
    pub label: &'a LabelInfo,
    pub season: u32,
    pub episode: u32,
    /// The last episode when the file holds several.
    pub last_episode: u32,
    pub duration_secs: Option<u32>,
    pub frame_rate: Option<f64>,
}

/// Match a file whose name states its season and episode to a series.
///
/// The episode numbers are taken as given. The series still has to be found,
/// and the file's length is checked against the listing as a guard against a
/// wrong name. A missing running time is not a doubt here, because nothing is
/// being guessed.
pub async fn identify_episode_file(
    meta: &impl TvMetadata,
    evidence: &EpisodeFileEvidence<'_>,
) -> Result<TvIdentification, MetadataError> {
    choose(meta, evidence.label, &Kind::File(evidence)).await
}

enum Kind<'a> {
    Disc(&'a TvEvidence<'a>),
    File(&'a EpisodeFileEvidence<'a>),
}

/// How one series fares against the evidence.
#[derive(Default)]
struct Evaluation {
    season: Option<u32>,
    assignments: Vec<EpisodeAssignment>,
    doubts: Vec<TvDoubt>,
}

impl Evaluation {
    fn doubt(&mut self, doubt: TvDoubt) {
        if !self.doubts.contains(&doubt) {
            self.doubts.push(doubt);
        }
    }

    /// True when the series has the season and episodes the evidence calls
    /// for, at lengths that match. Not knowing where a disc starts is a doubt
    /// about the disc, not about which series it is.
    fn fits(&self) -> bool {
        !self.assignments.is_empty() && self.doubts.iter().all(|d| *d == TvDoubt::StartUnknown)
    }
}

/// Find the series and build the mapping.
///
/// Many series share a name exactly (TMDB lists several called "Friends"), so
/// a tie on the name is settled by the evidence: the candidate whose season
/// and running times fit is the one. Popularity only decides when more than
/// one fits.
async fn choose(
    meta: &impl TvMetadata,
    label: &LabelInfo,
    kind: &Kind<'_>,
) -> Result<TvIdentification, MetadataError> {
    let mut result = TvIdentification::default();
    if label.generic || label.query.is_empty() {
        result.doubt(TvDoubt::NoSeries);
        return Ok(result);
    }
    result.candidates = find_series(meta, label).await?;
    let Some(best_score) = result.candidates.first().map(|c| c.title_score) else {
        result.doubt(TvDoubt::NoSeries);
        return Ok(result);
    };

    // Candidates whose names match about as well as the best one.
    let contenders = result
        .candidates
        .iter()
        .take(MAX_CONTENDERS)
        .take_while(|c| best_score - c.title_score < ACCEPT_MARGIN)
        .count();
    let mut evaluations = Vec::with_capacity(contenders);
    for candidate in &result.candidates[..contenders] {
        evaluations.push(evaluate(meta, kind, label, candidate.series.id).await?);
    }

    let fitting: Vec<usize> = (0..contenders).filter(|i| evaluations[*i].fits()).collect();
    let (chosen, clear) = match fitting.as_slice() {
        // Nothing fits: offer the best name match, with its doubts.
        [] => (0, contenders == 1),
        [only] => (*only, true),
        [first, second, ..] => {
            let series = |i: usize| &result.candidates[i].series;
            let clear = far_better_known(series(*first).vote_count, series(*second).vote_count)
                || series(*first).popularity >= series(*second).popularity * POPULARITY_LEAD;
            (*first, clear)
        }
    };
    // A less well-named series wins only by elimination: if the best-named
    // one was not ruled out but merely undecided (its season could not be
    // told), it may still be the right one.
    let best_undecided = chosen != 0 && evaluations[0].doubts.contains(&TvDoubt::SeasonUnknown);
    if best_score < ACCEPT_TITLE_SCORE || !clear || best_undecided {
        result.doubt(TvDoubt::SeriesUnclear);
    }

    let evaluation = evaluations.swap_remove(chosen);
    let series = result.candidates.remove(chosen);
    result.candidates.insert(0, series);
    result.season = evaluation.season;
    result.assignments = evaluation.assignments;
    for doubt in evaluation.doubts {
        result.doubt(doubt);
    }
    Ok(result)
}

async fn evaluate(
    meta: &impl TvMetadata,
    kind: &Kind<'_>,
    label: &LabelInfo,
    series_id: u64,
) -> Result<Evaluation, MetadataError> {
    let mut evaluation = Evaluation::default();

    // Season: stated by the file name or label, or the only one the series
    // has, or, for a disc, the only one whose running times fit.
    let stated = match kind {
        Kind::File(file) => Some(file.season),
        Kind::Disc(_) => label.season,
    };
    let season_number = match stated {
        Some(season) => season,
        None => {
            let details = meta.series(series_id).await?;
            let regular: Vec<u32> = details
                .seasons
                .iter()
                .map(|s| s.number)
                .filter(|n| *n > 0)
                .collect();
            match (regular.as_slice(), kind) {
                ([only], _) => *only,
                ([_, _, ..], Kind::Disc(disc)) => {
                    return infer_season(meta, disc, label, series_id, &regular).await;
                }
                _ => {
                    evaluation.doubt(TvDoubt::SeasonUnknown);
                    return Ok(evaluation);
                }
            }
        }
    };
    evaluation.season = Some(season_number);
    let season = fetch_season(meta, series_id, season_number).await?;

    match kind {
        Kind::Disc(disc) => {
            // Disc 1 starts the season; later discs carry on from what is
            // already filed, a numbered one only when the disc before it
            // was filed whole there. Otherwise guess that every disc holds
            // as many episodes as this one.
            let start = if label.disc == Some(1) {
                1
            } else if let Some(last) = (disc.last_filed)(series_id, season_number) {
                match label.disc {
                    Some(n) if n > 1 && !disc.may_follow(series_id, season_number, n, last) => {
                        // A disc between them may never have been ripped.
                        evaluation.doubt(TvDoubt::StartUnknown);
                        (n.saturating_sub(1) * episodes_on(disc) + 1).max(last + 1)
                    }
                    _ => last + 1,
                }
            } else if let (None, Some(only)) = (label.disc, only_fitting_start(&season, disc)) {
                // No disc number, but the running times fit in one place
                // only, as when the disc holds the whole season.
                only
            } else {
                evaluation.doubt(TvDoubt::StartUnknown);
                label
                    .disc
                    .map_or(1, |n| n.saturating_sub(1) * episodes_on(disc) + 1)
            };
            map_disc(&mut evaluation, &season, disc, start);
        }
        Kind::File(file) => {
            assign(
                &mut evaluation,
                &season,
                0,
                file.episode..=file.last_episode,
                file.duration_secs,
                file.frame_rate,
            );
        }
    }
    Ok(evaluation)
}

/// A season's listing. A season the series does not have is a mismatch, not
/// a failure, so it comes back empty.
async fn fetch_season(
    meta: &impl TvMetadata,
    series_id: u64,
    number: u32,
) -> Result<Season, MetadataError> {
    match meta.season(series_id, number).await {
        Ok(season) => Ok(season),
        Err(MetadataError::Http(404)) => Ok(Season {
            number,
            episodes: Vec::new(),
        }),
        Err(other) => Err(other),
    }
}

/// The disc's label names no season and the series has several. Try the disc
/// at every place it could sit in every regular season (specials are left
/// out), and accept a season only when exactly one placement fits every
/// title's running time. Many series have episodes of the same length all
/// the way through, so several placements fitting is common; that stays a
/// question for a person.
async fn infer_season(
    meta: &impl TvMetadata,
    disc: &TvEvidence<'_>,
    label: &LabelInfo,
    series_id: u64,
    seasons: &[u32],
) -> Result<Evaluation, MetadataError> {
    let on_disc = episodes_on(disc);
    let mut fitting: Vec<Evaluation> = Vec::new();
    for &number in seasons {
        let season = fetch_season(meta, series_id, number).await?;
        let listed = season.episodes.len() as u32;
        // A numbered disc whose disc before was not filed whole may start
        // anywhere after the library's last episode, and is a guess.
        let mut unsure = false;
        let starts: Vec<u32> = if label.disc == Some(1) {
            vec![1]
        } else if let Some(last) = (disc.last_filed)(series_id, number) {
            match label.disc {
                Some(n) if n > 1 && !disc.may_follow(series_id, number, n, last) => {
                    unsure = true;
                    (last + 1..=(listed + 1).saturating_sub(on_disc)).collect()
                }
                _ => vec![last + 1],
            }
        } else {
            (1..=(listed + 1).saturating_sub(on_disc)).collect()
        };
        for start in starts {
            let mut placed = Evaluation {
                season: Some(number),
                ..Evaluation::default()
            };
            map_disc(&mut placed, &season, disc, start);
            if placed.doubts.is_empty() && !placed.assignments.is_empty() {
                if unsure {
                    placed.doubt(TvDoubt::StartUnknown);
                }
                fitting.push(placed);
            }
        }
    }
    if fitting.len() == 1 {
        return Ok(fitting.remove(0));
    }
    let mut evaluation = Evaluation::default();
    evaluation.doubt(TvDoubt::SeasonUnknown);
    Ok(evaluation)
}

/// The one episode the disc can start at with every title's length fitting
/// the listing, if there is exactly one.
fn only_fitting_start(season: &Season, disc: &TvEvidence<'_>) -> Option<u32> {
    let listed = season.episodes.len() as u32;
    let mut fits = (1..=(listed + 1).saturating_sub(episodes_on(disc))).filter(|&start| {
        let mut placed = Evaluation::default();
        map_disc(&mut placed, season, disc, start);
        placed.doubts.is_empty() && !placed.assignments.is_empty()
    });
    let first = fits.next()?;
    fits.next().is_none().then_some(first)
}

/// Lay the disc's titles over the season from episode `start` on, checking
/// each title's length against the listing.
fn map_disc(evaluation: &mut Evaluation, season: &Season, disc: &TvEvidence<'_>, start: u32) {
    let mut next = start;
    let mut any_checked = false;
    for title in disc.titles {
        let first = next;
        let last = next + episodes_in(title) - 1;
        next = last + 1;
        any_checked |= assign(
            evaluation,
            season,
            title.id,
            first..=last,
            Some(title.duration_secs),
            disc.frame_rate,
        );
    }
    if !disc.titles.is_empty() && !any_checked {
        evaluation.doubt(TvDoubt::RuntimesUnknown);
    }
}

fn episodes_on(disc: &TvEvidence<'_>) -> u32 {
    disc.titles.iter().map(episodes_in).sum()
}

/// Record one title as the given episodes and check its length against the
/// listing. Returns whether a length check was possible.
fn assign(
    evaluation: &mut Evaluation,
    season: &Season,
    title_id: u32,
    episodes: std::ops::RangeInclusive<u32>,
    duration_secs: Option<u32>,
    frame_rate: Option<f64>,
) -> bool {
    let (first, last) = (*episodes.start(), *episodes.end());
    let listed: Vec<_> = episodes
        .map(|number| season.episodes.iter().find(|e| e.number == number))
        .collect();
    if listed.iter().any(Option::is_none) {
        evaluation.doubt(TvDoubt::PastEndOfSeason);
    }
    let runtime: Option<u32> = listed.iter().map(|e| e.and_then(|e| e.runtime_mins)).sum();
    let delta = match (duration_secs, runtime) {
        (Some(duration), Some(runtime)) => {
            let delta = runtime_delta_mins(duration, frame_rate, runtime);
            if !within_slack(delta, runtime) {
                evaluation.doubt(TvDoubt::RuntimeMismatch);
            }
            Some(delta)
        }
        _ => None,
    };
    evaluation.assignments.push(EpisodeAssignment {
        title_id,
        episode: first,
        last_episode: (last > first).then_some(last),
        episode_name: listed
            .first()
            .copied()
            .flatten()
            .and_then(|e| e.name.clone()),
        runtime_delta_mins: delta,
    });
    delta.is_some()
}

/// The titles laid over a season from episode `start` on, if every one of
/// them falls on a listed episode whose running time is known and matches.
pub(super) fn place_titles(
    season: &Season,
    titles: &[EpisodeTitle],
    frame_rate: Option<f64>,
    start: u32,
) -> Option<Vec<EpisodeAssignment>> {
    let mut placed = Evaluation::default();
    let mut next = start;
    for title in titles {
        let last = next + episodes_in(title) - 1;
        let checked = assign(
            &mut placed,
            season,
            title.id,
            next..=last,
            Some(title.duration_secs),
            frame_rate,
        );
        if !checked || !placed.doubts.is_empty() {
            return None;
        }
        next = last + 1;
    }
    (!placed.assignments.is_empty()).then_some(placed.assignments)
}

pub(super) fn episodes_in(title: &EpisodeTitle) -> u32 {
    if title.double { 2 } else { 1 }
}

/// True when a title `delta` minutes off a listed running time of `runtime`
/// minutes still fits it.
fn within_slack(delta: f32, runtime: u32) -> bool {
    delta <= RUNTIME_SLACK_MINS.max(runtime as f32 * RUNTIME_SLACK_FRACTION)
}

/// One title as a person has numbered it in Needs review: the episode, or
/// run of episodes, it is said to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberedTitle {
    pub title_id: u32,
    /// None when the rip's length isn't known: then it isn't checked.
    pub duration_secs: Option<u32>,
    pub episode: u32,
    pub last_episode: Option<u32>,
}

/// What a season's listing says of one numbered title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListedFit {
    pub title_id: u32,
    /// The listed names of the episodes it holds, in order, where known.
    pub names: Vec<String>,
    /// Their listed running times added up, when every one is known.
    pub listed_mins: Option<u32>,
    /// Whether the title's length fits that, when it could be checked.
    pub fits: Option<bool>,
    /// Some of its episodes aren't in the season's listing.
    pub past_end: bool,
}

/// A season's listing, laid over the titles as a person numbered them, so
/// the names and length checks follow each change of series, season or
/// number. Checked as the guess is, by [`assign`]'s rule.
pub fn check_numbering(season: &Season, titles: &[NumberedTitle]) -> Vec<ListedFit> {
    titles
        .iter()
        .map(|title| {
            let last = title
                .last_episode
                .unwrap_or(title.episode)
                .max(title.episode);
            let listed: Vec<Option<&Episode>> = (title.episode..=last)
                .map(|number| season.episodes.iter().find(|e| e.number == number))
                .collect();
            let listed_mins: Option<u32> =
                listed.iter().map(|e| e.and_then(|e| e.runtime_mins)).sum();
            ListedFit {
                title_id: title.title_id,
                names: listed
                    .iter()
                    .flatten()
                    .filter_map(|e| e.name.clone())
                    .collect(),
                listed_mins,
                fits: listed_mins
                    .zip(title.duration_secs)
                    .map(|(runtime, duration)| {
                        within_slack(runtime_delta_mins(duration, None, runtime), runtime)
                    }),
                past_end: listed.iter().any(Option::is_none),
            }
        })
        .collect()
}

async fn find_series(
    meta: &impl TvMetadata,
    label: &LabelInfo,
) -> Result<Vec<SeriesCandidate>, MetadataError> {
    let mut found = meta.search_tv(&label.query).await?;
    // Labels are often truncated or carry a stray word; retry without the tail.
    let mut shortened = label.query.as_str();
    for _ in 0..MAX_SHORTENED_SEARCHES {
        if !found.is_empty() {
            break;
        }
        let Some((head, _)) = shortened.rsplit_once(' ') else {
            break;
        };
        shortened = head;
        found = meta.search_tv(shortened).await?;
    }

    let mut candidates: Vec<SeriesCandidate> = found
        .into_iter()
        .map(|series| {
            let mut score = title_similarity(&label.query, &series.name);
            if let Some(original) = &series.original_name {
                score = score.max(title_similarity(&label.query, original));
            }
            // A year on the label separates remakes that share a name.
            if let (Some(hint), Some(year)) = (label.year, series.year) {
                match hint.abs_diff(year) {
                    0 => score += YEAR_MATCH_BONUS,
                    1 => {}
                    _ => score -= YEAR_MISMATCH_PENALTY,
                }
            }
            SeriesCandidate {
                series,
                title_score: score.clamp(0.0, 1.0),
            }
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.title_score
            .total_cmp(&a.title_score)
            .then(b.series.vote_count.cmp(&a.series.vote_count))
            .then(b.series.popularity.total_cmp(&a.series.popularity))
    });
    Ok(candidates)
}

#[cfg(test)]
mod tests {
    use super::super::label::parse_label;
    use super::super::testing::FakeTv;
    use super::*;

    fn titles(minutes: &[f64]) -> Vec<EpisodeTitle> {
        minutes
            .iter()
            .enumerate()
            .map(|(i, m)| EpisodeTitle {
                id: i as u32,
                duration_secs: (m * 60.0) as u32,
                double: false,
            })
            .collect()
    }

    async fn identify_with(
        meta: &FakeTv,
        label: &str,
        titles: &[EpisodeTitle],
        last_filed: &(dyn Fn(u64, u32) -> Option<u32> + Sync),
    ) -> TvIdentification {
        identify_after(meta, label, titles, last_filed, None).await
    }

    async fn identify_after(
        meta: &FakeTv,
        label: &str,
        titles: &[EpisodeTitle],
        last_filed: &(dyn Fn(u64, u32) -> Option<u32> + Sync),
        filed_whole: Option<&[WholeDisc]>,
    ) -> TvIdentification {
        let label = parse_label(label);
        identify_tv(
            meta,
            &TvEvidence {
                label: &label,
                titles,
                frame_rate: Some(25.0),
                last_filed,
                filed_whole,
            },
        )
        .await
        .unwrap()
    }

    async fn identify(meta: &FakeTv, label: &str, minutes: &[f64]) -> TvIdentification {
        identify_with(meta, label, &titles(minutes), &|_, _| None).await
    }

    /// Friends: two seasons of 22-minute episodes. Ids are made up.
    fn friends() -> FakeTv {
        FakeTv::default()
            .series(100, "Friends", 1994)
            .season(100, 1, &[Some(22); 24])
            .season(100, 2, &[Some(22); 24])
            .series(101, "Friends from College", 2017)
            .season(101, 1, &[Some(30); 8])
    }

    fn numbers(id: &TvIdentification) -> Vec<(u32, Option<u32>)> {
        id.assignments
            .iter()
            .map(|a| (a.episode, a.last_episode))
            .collect()
    }

    #[tokio::test]
    async fn disc_one_of_a_named_season_is_confident() {
        // 22-minute episodes at PAL speed run about 21 minutes.
        let id = identify(&friends(), "FRIENDS_S2_D1", &[21.1, 21.3, 20.9, 21.2]).await;
        assert_eq!(id.series().unwrap().id, 100);
        assert_eq!(id.season, Some(2));
        assert_eq!(numbers(&id), [(1, None), (2, None), (3, None), (4, None)]);
        assert_eq!(id.doubts, []);
        assert!(id.confident());
        assert!(id.assignments[0].runtime_delta_mins.unwrap() < 1.0);
    }

    #[tokio::test]
    async fn later_disc_continues_from_what_is_already_filed() {
        let meta = friends();
        let four = titles(&[21.1, 21.3, 20.9, 21.2]);
        let filed = |series: u64, season: u32| (series == 100 && season == 2).then_some(8);
        let id = identify_with(&meta, "FRIENDS_S2_D3", &four, &filed).await;
        assert_eq!(
            numbers(&id),
            [(9, None), (10, None), (11, None), (12, None)]
        );
        assert!(id.confident());
    }

    #[tokio::test]
    async fn a_later_disc_follows_the_library_only_from_the_disc_before_filed_whole() {
        let meta = friends();
        let four = titles(&[21.1, 21.3, 20.9, 21.2]);
        let filed = |series: u64, season: u32| (series == 100 && season == 2).then_some(8);
        let whole = |number, last| WholeDisc {
            series_id: 100,
            season: 2,
            number,
            last,
        };

        // Disc 2, filed whole, ended on episode 8: disc 3 carries on.
        let after_two = [whole(1, 4), whole(2, 8)];
        let id = identify_after(&meta, "FRIENDS_S2_D3", &four, &filed, Some(&after_two)).await;
        assert_eq!(
            numbers(&id),
            [(9, None), (10, None), (11, None), (12, None)]
        );
        assert!(id.confident());

        // Only disc 1 was ripped, holding all 8: disc 2 may be missing, so
        // disc 3 is a guess, and never on episodes already filed.
        for record in [&[whole(1, 8)][..], &[], &[whole(2, 6)]] {
            let id = identify_after(&meta, "FRIENDS_S2_D3", &four, &filed, Some(record)).await;
            assert_eq!(id.doubts, [TvDoubt::StartUnknown], "{record:?}");
            assert!(!id.confident());
            assert!(id.assignments.iter().all(|a| a.episode > 8));
        }

        // Another series' or season's disc 2 is no disc before.
        let elsewhere = [
            WholeDisc {
                series_id: 101,
                ..whole(2, 8)
            },
            WholeDisc {
                season: 1,
                ..whole(2, 8)
            },
        ];
        let id = identify_after(&meta, "FRIENDS_S2_D3", &four, &filed, Some(&elsewhere)).await;
        assert!(!id.confident());

        // Disc 1 still starts the season, whatever is recorded.
        let id = identify_after(&meta, "FRIENDS_S2_D1", &four, &|_, _| None, Some(&[])).await;
        assert_eq!(numbers(&id)[0], (1, None));
        assert!(id.confident());
    }

    #[tokio::test]
    async fn a_disc_numbered_zero_is_not_a_crash() {
        let id = identify(&friends(), "FRIENDS_S2_D0", &[21.1, 21.3]).await;
        assert!(!id.confident());
    }

    #[tokio::test]
    async fn later_disc_without_history_is_a_guess_for_review() {
        let id = identify(&friends(), "FRIENDS_S2_D3", &[21.1, 21.3, 20.9, 21.2]).await;
        // Assumes discs 1 and 2 held four episodes each.
        assert_eq!(
            numbers(&id),
            [(9, None), (10, None), (11, None), (12, None)]
        );
        assert_eq!(id.doubts, [TvDoubt::StartUnknown]);
        assert!(!id.confident());
    }

    #[tokio::test]
    async fn no_season_on_the_label() {
        // Friends has two seasons, so the season cannot be assumed.
        let id = identify(&friends(), "FRIENDS_D1", &[21.1, 21.3]).await;
        assert_eq!(id.series().unwrap().id, 100);
        assert_eq!(id.season, None);
        assert!(id.assignments.is_empty());
        assert_eq!(id.doubts, [TvDoubt::SeasonUnknown]);

        // A single-season series needs no season on the label.
        let meta = FakeTv::default()
            .series(200, "Firefly", 2002)
            .season(200, 1, &[Some(44); 14]);
        let id = identify(&meta, "FIREFLY_DISC_1", &[42.3, 42.1, 42.4]).await;
        assert_eq!(id.season, Some(1));
        assert!(id.confident(), "{:?}", id.doubts);
    }

    /// Blackadder as TMDB lists it (2026-11-17): four series of six
    /// episodes, the first distinctly longer, plus specials of all lengths.
    fn blackadder() -> FakeTv {
        FakeTv::default()
            .series(7246, "Blackadder", 1983)
            .season(
                7246,
                0,
                &[Some(32), Some(43), Some(33), Some(29), Some(16), None],
            )
            .season(7246, 1, &[34, 34, 33, 34, 30, 31].map(Some))
            .season(7246, 2, &[30, 27, 30, 30, 29, 29].map(Some))
            .season(7246, 3, &[29, 29, 30, 27, 30, 30].map(Some))
            .season(7246, 4, &[29, 29, 29, 29, 28, 30].map(Some))
            .series(321969, "Blackadder the Third", 1987)
            .season(321969, 1, &[29, 29, 30, 27, 30, 30].map(Some))
    }

    #[tokio::test]
    async fn a_roman_numeral_on_the_label_is_the_season() {
        // The real BLACK_ADDER_II disc. Series 2, 3 and 4 all run about 30
        // minutes, so only the "II" can say which it is.
        let id = identify(
            &blackadder(),
            "BLACK_ADDER_II",
            &[30.13, 26.72, 30.02, 29.87, 29.17, 29.23],
        )
        .await;
        assert_eq!(id.series().unwrap().id, 7246);
        assert_eq!(id.season, Some(2));
        assert_eq!(numbers(&id).len(), 6);
        assert_eq!(numbers(&id)[0], (1, None));
        assert!(id.confident(), "{:?}", id.doubts);
    }

    #[tokio::test]
    async fn a_numeral_that_does_not_fit_as_a_season_changes_nothing() {
        // "II" read as a season puts 50-minute titles in a 30-minute season:
        // no fit, so the plain reading and its doubts stand.
        let id = identify(&blackadder(), "BLACK_ADDER_II", &[50.0, 50.0]).await;
        assert!(!id.confident());
        assert_ne!(id.season, Some(2));
    }

    #[tokio::test]
    async fn the_season_is_found_from_running_times_when_the_label_has_none() {
        // The real BLACKADDER disc: Series 1, at PAL speed.
        let id = identify(
            &blackadder(),
            "BLACKADDER",
            &[33.47, 33.48, 32.58, 33.78, 30.1, 31.02],
        )
        .await;
        assert_eq!(id.series().unwrap().id, 7246);
        assert_eq!(id.season, Some(1));
        assert_eq!(
            numbers(&id),
            [
                (1, None),
                (2, None),
                (3, None),
                (4, None),
                (5, None),
                (6, None)
            ]
        );
        assert!(id.confident(), "{:?}", id.doubts);
    }

    #[tokio::test]
    async fn running_times_that_fit_several_seasons_stay_a_question() {
        // Series 2, 3 and 4 all run about 29 minutes an episode, and TMDB
        // also lists "Blackadder the Third" on its own. With or without a
        // disc number, nothing may be filed without a person.
        for label in ["BLACKADDER", "BLACKADDER_D1"] {
            let id = identify(&blackadder(), label, &[28.0, 28.1, 27.9, 28.2, 27.5, 28.6]).await;
            assert!(!id.confident(), "{label}: {:?}", id.doubts);
            assert!(
                id.doubts.contains(&TvDoubt::SeriesUnclear),
                "{label}: {:?}",
                id.doubts
            );
        }

        // Without the namesake, the season simply stays unknown.
        let meta = FakeTv::default()
            .series(7246, "Blackadder", 1983)
            .season(7246, 2, &[30, 27, 30, 30, 29, 29].map(Some))
            .season(7246, 3, &[29, 29, 30, 27, 30, 30].map(Some));
        let id = identify(&meta, "BLACKADDER", &[28.0, 28.1, 27.9, 28.2, 27.5, 28.6]).await;
        assert_eq!(id.season, None);
        assert_eq!(id.doubts, [TvDoubt::SeasonUnknown]);
    }

    #[tokio::test]
    async fn double_length_title_takes_two_episodes() {
        let mut three = titles(&[42.2, 21.1, 21.3]);
        three[0].double = true;
        let id = identify_with(&friends(), "FRIENDS_S1_D1", &three, &|_, _| None).await;
        assert_eq!(numbers(&id), [(1, Some(2)), (3, None), (4, None)]);
        assert!(id.confident(), "{:?}", id.doubts);
    }

    #[tokio::test]
    async fn length_that_does_not_fit_is_flagged() {
        // 45-minute titles cannot be 22-minute Friends episodes.
        let id = identify(&friends(), "FRIENDS_S1_D1", &[45.0, 44.0]).await;
        assert_eq!(id.doubts, [TvDoubt::RuntimeMismatch]);
        assert_eq!(
            numbers(&id),
            [(1, None), (2, None)],
            "the guess is still offered"
        );
    }

    #[tokio::test]
    async fn running_off_the_end_of_the_season_is_flagged() {
        let meta = friends();
        let filed = |_: u64, _: u32| Some(22);
        let id = identify_with(&meta, "FRIENDS_S2_D6", &titles(&[21.0, 21.0, 21.0]), &filed).await;
        assert_eq!(numbers(&id), [(23, None), (24, None), (25, None)]);
        assert!(id.doubts.contains(&TvDoubt::PastEndOfSeason));
    }

    #[tokio::test]
    async fn unlisted_running_times_cannot_be_checked() {
        let meta = FakeTv::default()
            .series(300, "Blackadder", 1983)
            .season(300, 2, &[None; 6]);
        let id = identify(&meta, "BLACKADDER_SERIES_2_DISC_1", &[29.0, 29.5, 28.8]).await;
        assert_eq!(id.season, Some(2));
        assert_eq!(numbers(&id), [(1, None), (2, None), (3, None)]);
        assert_eq!(id.doubts, [TvDoubt::RuntimesUnknown]);
    }

    #[tokio::test]
    async fn same_named_series_are_told_apart_by_what_fits_the_disc() {
        // The more popular one has 22-minute episodes; the disc's run 30.
        let meta = FakeTv::default()
            .series(400, "The Office", 2005)
            .season(400, 1, &[Some(22); 6])
            .series(401, "The Office", 2001)
            .season(401, 1, &[Some(30); 6]);
        let id = identify(&meta, "THE_OFFICE_S1_D1", &[28.8, 28.9]).await;
        assert_eq!(id.series().unwrap().id, 401);
        assert_eq!(id.doubts, []);
        assert_eq!(id.candidates.len(), 2, "the other is still listed");

        // A series with no such season does not fit either.
        let meta = FakeTv::default()
            .series(410, "Friends", 1979)
            .season(410, 1, &[Some(22); 5])
            .series(100, "Friends", 1994)
            .season(100, 1, &[Some(22); 24])
            .season(100, 2, &[Some(22); 24]);
        let id = identify(&meta, "FRIENDS_S2_D1", &[21.1, 21.3]).await;
        assert_eq!(id.series().unwrap().id, 100);
        assert_eq!(id.doubts, []);
    }

    #[tokio::test]
    async fn same_named_series_that_both_fit_need_a_clear_favourite() {
        let twins = || {
            FakeTv::default()
                .series(500, "Doctor Who", 1963)
                .season(500, 1, &[Some(25); 13])
                .series(501, "Doctor Who", 2005)
                .season(501, 1, &[Some(25); 13])
        };
        // Similar popularity: a person has to choose.
        let id = identify(&twins(), "DOCTOR_WHO_S1_D1", &[24.0, 24.1]).await;
        assert_eq!(id.doubts, [TvDoubt::SeriesUnclear]);
        assert_eq!(
            numbers(&id),
            [(1, None), (2, None)],
            "the guess is still offered"
        );

        // One far more popular than the other: taken.
        let meta = twins().popularity(501, 900.0).popularity(500, 20.0);
        let id = identify(&meta, "DOCTOR_WHO_S1_D1", &[24.0, 24.1]).await;
        assert_eq!(id.series().unwrap().id, 501);
        assert_eq!(id.doubts, []);

        // Or far more votes, whatever is trending this week.
        let meta = twins().votes(500, 8000).votes(501, 150);
        let id = identify(&meta, "DOCTOR_WHO_S1_D1", &[24.0, 24.1]).await;
        assert_eq!(id.series().unwrap().id, 500);
        assert_eq!(id.doubts, []);

        // A year on the label settles it regardless of popularity.
        let id = identify(&twins(), "DOCTOR_WHO_1963_S1_D1", &[24.0, 24.1]).await;
        assert_eq!(id.series().unwrap().id, 500);
        assert_eq!(id.doubts, []);
    }

    #[tokio::test]
    async fn same_named_series_where_none_fits_stay_unclear() {
        let meta = FakeTv::default()
            .series(400, "The Office", 2005)
            .season(400, 1, &[Some(22); 6])
            .series(401, "The Office", 2001)
            .season(401, 1, &[Some(30); 6]);
        let id = identify(&meta, "THE_OFFICE_S1_D1", &[58.0, 59.0]).await;
        assert!(id.doubts.contains(&TvDoubt::SeriesUnclear));
        assert!(id.doubts.contains(&TvDoubt::RuntimeMismatch));
    }

    #[tokio::test]
    async fn nothing_to_go_on() {
        let meta = friends();
        let id = identify(&meta, "DVD_VIDEO", &[21.0, 21.0]).await;
        assert_eq!(id.doubts, [TvDoubt::NoSeries]);
        assert!(meta.searches().is_empty());

        let id = identify(&meta, "ZZZZ_S1_D1", &[21.0]).await;
        assert_eq!(id.doubts, [TvDoubt::NoSeries]);
        assert!(id.candidates.is_empty());
        assert!(!id.confident());
    }

    #[tokio::test]
    async fn stray_trailing_word_is_dropped_but_distrusted() {
        let meta = friends().strict();
        let id = identify(&meta, "FRIENDS_XYZZY_S1_D1", &[21.1]).await;
        assert_eq!(meta.searches(), ["friends xyzzy", "friends"]);
        assert_eq!(id.series().unwrap().id, 100);
        assert!(id.doubts.contains(&TvDoubt::SeriesUnclear));
    }

    #[tokio::test]
    async fn metadata_errors_are_passed_on() {
        let label = parse_label("FRIENDS_S1_D1");
        let result = identify_tv(
            &FakeTv::default().failing(),
            &TvEvidence {
                label: &label,
                titles: &titles(&[21.0]),
                frame_rate: None,
                last_filed: &|_, _| None,
                filed_whole: None,
            },
        )
        .await;
        assert_eq!(result, Err(MetadataError::Unauthorized));
    }

    async fn identify_file(
        meta: &FakeTv,
        name: &str,
        season: u32,
        episode: u32,
        last_episode: u32,
        minutes: Option<f64>,
    ) -> TvIdentification {
        let label = parse_label(name);
        identify_episode_file(
            meta,
            &EpisodeFileEvidence {
                label: &label,
                season,
                episode,
                last_episode,
                duration_secs: minutes.map(|m| (m * 60.0) as u32),
                frame_rate: Some(25.0),
            },
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn named_episode_file_is_taken_at_its_word() {
        let id = identify_file(&friends(), "Friends", 2, 3, 3, Some(21.2)).await;
        assert_eq!(id.series().unwrap().id, 100);
        assert_eq!(id.season, Some(2));
        assert_eq!(numbers(&id), [(3, None)]);
        assert_eq!(id.assignments[0].episode_name.as_deref(), Some("Episode 3"));
        assert!(id.confident(), "{:?}", id.doubts);

        let id = identify_file(&friends(), "Friends", 1, 1, 2, Some(42.3)).await;
        assert_eq!(numbers(&id), [(1, Some(2))]);
        assert!(id.confident(), "{:?}", id.doubts);
    }

    #[tokio::test]
    async fn named_episode_file_checks() {
        // Unknown length, or unlisted running times, do not block an explicit name.
        let id = identify_file(&friends(), "Friends", 2, 3, 3, None).await;
        assert!(id.confident(), "{:?}", id.doubts);
        let unlisted = FakeTv::default()
            .series(300, "Blackadder", 1983)
            .season(300, 2, &[None; 6]);
        let id = identify_file(&unlisted, "Blackadder", 2, 4, 4, Some(29.0)).await;
        assert!(id.confident(), "{:?}", id.doubts);

        // A length that cannot be right does.
        let id = identify_file(&friends(), "Friends", 2, 3, 3, Some(95.0)).await;
        assert_eq!(id.doubts, [TvDoubt::RuntimeMismatch]);
        // So does an episode or season the series does not have.
        let id = identify_file(&friends(), "Friends", 2, 40, 40, Some(21.0)).await;
        assert_eq!(id.doubts, [TvDoubt::PastEndOfSeason]);
        let id = identify_file(&friends(), "Friends", 9, 1, 1, Some(21.0)).await;
        assert_eq!(id.doubts, [TvDoubt::PastEndOfSeason]);
        // And a name that matches nothing.
        let id = identify_file(&friends(), "Zzzz", 1, 1, 1, Some(21.0)).await;
        assert_eq!(id.doubts, [TvDoubt::NoSeries]);
    }

    #[tokio::test]
    async fn a_longer_title_is_an_episode_if_it_fits_and_a_bonus_feature_if_only_the_rest_do() {
        let with_long = |titles: Vec<EpisodeTitle>, long: Vec<u32>, meta: FakeTv| async move {
            let label = parse_label("SHOW_S1_D1");
            let evidence = TvEvidence {
                label: &label,
                titles: &titles,
                frame_rate: Some(25.0),
                last_filed: &|_, _| None,
                filed_whole: None,
            };
            identify_tv_with_long(&meta, &evidence, &long)
                .await
                .unwrap()
        };

        // A 65-minute pilot runs about 62 minutes at PAL speed.
        let pilot = FakeTv::default().series(1, "Show", 2015).season(
            1,
            1,
            &[Some(65), Some(48), Some(46), Some(46)],
        );
        let (found, long_are_extras) = with_long(titles(&[62.2, 45.1, 43.2]), vec![0], pilot).await;
        assert!(found.confident(), "{:?}", found.doubts);
        assert!(!long_are_extras);
        assert_eq!(numbers(&found), [(1, None), (2, None), (3, None)]);

        // An hour-long documentary after three 45-minute episodes.
        let plain = FakeTv::default()
            .series(1, "Show", 2015)
            .season(1, 1, &[Some(45); 6]);
        let (found, long_are_extras) =
            with_long(titles(&[43.0, 43.3, 43.1, 60.0]), vec![3], plain).await;
        assert!(found.confident(), "{:?}", found.doubts);
        assert!(long_are_extras);
        assert_eq!(numbers(&found), [(1, None), (2, None), (3, None)]);
    }

    fn listing(runtimes: &[Option<u32>]) -> Season {
        Season {
            number: 1,
            episodes: runtimes
                .iter()
                .enumerate()
                .map(|(i, runtime)| Episode {
                    number: i as u32 + 1,
                    name: Some(format!("Episode {}", i + 1)),
                    runtime_mins: *runtime,
                })
                .collect(),
        }
    }

    fn numbered(title_id: u32, minutes: f64, episode: u32, last: Option<u32>) -> NumberedTitle {
        NumberedTitle {
            title_id,
            duration_secs: Some((minutes * 60.0) as u32),
            episode,
            last_episode: last,
        }
    }

    #[test]
    fn a_numbering_is_checked_against_the_listing_as_it_stands() {
        let season = listing(&[Some(30), Some(30), Some(45), None]);
        let found = check_numbering(
            &season,
            &[
                // Fits, and at PAL speed too.
                numbered(0, 30.4, 1, None),
                numbered(1, 28.8, 2, None),
                // A 30-minute title said to be the 45-minute episode.
                numbered(2, 30.0, 3, None),
                // No running time listed: named, but not checked.
                numbered(3, 30.0, 4, None),
                // Past the end of the season.
                numbered(4, 30.0, 5, None),
            ],
        );
        assert_eq!(
            found.iter().map(|f| f.fits).collect::<Vec<_>>(),
            [Some(true), Some(true), Some(false), None, None]
        );
        assert_eq!(found[2].names, ["Episode 3"]);
        assert_eq!(found[2].listed_mins, Some(45));
        assert_eq!(found[3].names, ["Episode 4"]);
        assert!(!found[3].past_end);
        assert!(found[4].past_end);
        assert!(found[4].names.is_empty());
    }

    #[test]
    fn a_title_holding_two_episodes_is_checked_against_both() {
        let season = listing(&[Some(30), Some(30), Some(30)]);
        let found = check_numbering(
            &season,
            &[numbered(0, 60.0, 1, Some(2)), numbered(1, 60.0, 3, Some(4))],
        );
        assert_eq!(found[0].names, ["Episode 1", "Episode 2"]);
        assert_eq!(found[0].listed_mins, Some(60));
        assert_eq!(found[0].fits, Some(true));
        // Episode 4 isn't listed.
        assert!(found[1].past_end);
        assert_eq!(found[1].fits, None);
    }

    #[test]
    fn a_title_of_unknown_length_is_named_but_not_checked() {
        let season = listing(&[Some(30)]);
        let untimed = NumberedTitle {
            duration_secs: None,
            ..numbered(0, 0.0, 1, None)
        };
        let found = check_numbering(&season, &[untimed]);
        assert_eq!(found[0].names, ["Episode 1"]);
        assert_eq!(found[0].listed_mins, Some(30));
        assert_eq!(found[0].fits, None);
    }

    #[tokio::test]
    async fn a_numbering_agrees_with_the_guess_on_what_fits() {
        // The guess and the person's numbering use one rule: a length the
        // guess calls a mismatch is one in the form too.
        let meta = friends();
        let found = identify(&meta, "FRIENDS_S1_D1", &[22.0, 40.0]).await;
        assert!(found.doubts.contains(&TvDoubt::RuntimeMismatch));
        let season = listing(&[Some(22); 24]);
        let checked = check_numbering(
            &season,
            &[numbered(0, 22.0, 1, None), numbered(1, 40.0, 2, None)],
        );
        assert_eq!(checked[0].fits, Some(true));
        assert_eq!(checked[1].fits, Some(false));
    }
}
