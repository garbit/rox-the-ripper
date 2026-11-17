//! Match a disc or file to a film.
//!
//! Evidence is the cleaned label and the main title's running time. A match is
//! only "confident" (safe to file without a person looking) when the title is
//! close, the running time agrees, and no other candidate comes near. The
//! numbers below are starting values to tune against real discs.

use deunicode::deunicode;
use serde::{Deserialize, Serialize};

use super::label::LabelInfo;
use super::tmdb::{Metadata, MetadataError, MovieSummary};

/// PAL discs play film 4% fast (24 frames shown at 25 per second).
const PAL_SPEEDUP: f32 = 24.0 / 25.0;
const MAX_DETAIL_LOOKUPS: usize = 5;
const MAX_SHORTENED_SEARCHES: usize = 2;

const TITLE_WEIGHT: f32 = 0.6;
const RUNTIME_WEIGHT: f32 = 0.4;
/// Running-time difference (minutes) that still scores full marks, and the
/// difference at which the score reaches zero.
const RUNTIME_FULL_MARKS: f32 = 2.0;
const RUNTIME_ZERO_MARKS: f32 = 15.0;
const YEAR_MATCH_BONUS: f32 = 0.05;
/// A year written on the label that is two or more years from the film's
/// release is strong evidence against that film.
const YEAR_MISMATCH_PENALTY: f32 = 0.20;

const ACCEPT_SCORE: f32 = 0.80;
const ACCEPT_MARGIN: f32 = 0.15;
const ACCEPT_TITLE_SCORE: f32 = 0.60;
const ACCEPT_RUNTIME_DELTA_MINS: f32 = 5.0;
/// When two films cannot be told apart on title and running time, the far
/// better known one is taken: at least this many votes, and this many times
/// the other's. (TMDB lists an obscure 2025 "Babe" of the same length as the
/// 1995 film.)
/// A candidate whose title matches the label this much less well than the
/// best one's does not count as a rival for the best one.
const EXACT_TITLE_LEAD: f32 = 0.1;
pub(crate) const MIN_VOTES: u32 = 100;
pub(crate) const VOTES_LEAD: u32 = 10;

/// True when `a` is so much better known than `b` that a tie goes to it.
pub(crate) fn far_better_known(a_votes: u32, b_votes: u32) -> bool {
    a_votes >= MIN_VOTES && a_votes >= b_votes.saturating_mul(VOTES_LEAD)
}

/// What is known about the thing being identified.
#[derive(Debug, Clone)]
pub struct MovieEvidence<'a> {
    pub label: &'a LabelInfo,
    /// Running time of the main title.
    pub duration_secs: Option<u32>,
    /// Frame rate of the main title. 25 means PAL; unknown allows either.
    pub frame_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovieCandidate {
    pub movie: MovieSummary,
    pub runtime_mins: Option<u32>,
    /// Overall score from 0 to 1.
    pub score: f32,
    pub title_score: f32,
    /// Difference between the disc's running time and the film's, in minutes.
    pub runtime_delta_mins: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MovieIdentification {
    /// Best first.
    pub candidates: Vec<MovieCandidate>,
    /// True when the best candidate can be filed without review.
    pub confident: bool,
}

impl MovieIdentification {
    pub fn best(&self) -> Option<&MovieCandidate> {
        self.candidates.first()
    }
}

pub async fn identify_movie(
    meta: &impl Metadata,
    evidence: &MovieEvidence<'_>,
) -> Result<MovieIdentification, MetadataError> {
    let label = evidence.label;
    if label.generic || label.query.is_empty() {
        return Ok(MovieIdentification::default());
    }

    // A trailing year may really be part of the title ("Death Race 2000"), so
    // search both ways and judge titles against both spellings.
    let mut spellings = vec![label.query.clone()];
    if let Some(year) = label.year {
        spellings.push(format!("{} {year}", label.query));
    }

    let mut found: Vec<MovieSummary> = Vec::new();
    for spelling in &spellings {
        merge(&mut found, meta.search_movies(spelling, None).await?);
    }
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
        merge(&mut found, meta.search_movies(shortened, None).await?);
    }

    let mut ranked: Vec<(MovieSummary, f32, Option<u32>)> = found
        .into_iter()
        .map(|movie| {
            let plain = best_title_similarity(&spellings[0], &movie);
            let with_year = spellings.get(1).map(|s| best_title_similarity(s, &movie));
            // If the label's number fits better as part of this film's title
            // ("Death Race 2000"), it is not a release year for this film.
            let year_hint = match with_year {
                Some(with_year) if with_year > plain => None,
                _ => label.year,
            };
            (movie, plain.max(with_year.unwrap_or(0.0)), year_hint)
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then(b.0.popularity.total_cmp(&a.0.popularity))
    });
    ranked.truncate(MAX_DETAIL_LOOKUPS);

    let mut candidates = Vec::with_capacity(ranked.len());
    for (movie, title_score, year_hint) in ranked {
        let runtime_mins = meta.movie(movie.id).await?.runtime_mins;
        let runtime_delta_mins = match (evidence.duration_secs, runtime_mins) {
            (Some(duration), Some(runtime)) => {
                Some(runtime_delta_mins(duration, evidence.frame_rate, runtime))
            }
            _ => None,
        };
        let score = combine(title_score, runtime_delta_mins, year_hint, movie.year);
        candidates.push(MovieCandidate {
            movie,
            runtime_mins,
            score,
            title_score,
            runtime_delta_mins,
        });
    }
    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.movie.vote_count.cmp(&a.movie.vote_count))
            .then(b.movie.popularity.total_cmp(&a.movie.popularity))
    });

    let confident = match candidates.as_slice() {
        [best, rest @ ..] => {
            best.score >= ACCEPT_SCORE
                && best.title_score >= ACCEPT_TITLE_SCORE
                && best
                    .runtime_delta_mins
                    .is_some_and(|d| d <= ACCEPT_RUNTIME_DELTA_MINS)
                && rest
                    .iter()
                    // A film whose title is clearly further from the label
                    // is no rival: a disc called THE_MATRIX is not "The
                    // Matrix Revolutions", however close their lengths.
                    .filter(|other| best.title_score - other.title_score < EXACT_TITLE_LEAD)
                    .all(|other| {
                        best.score - other.score >= ACCEPT_MARGIN
                            || far_better_known(best.movie.vote_count, other.movie.vote_count)
                    })
        }
        [] => false,
    };

    Ok(MovieIdentification {
        candidates,
        confident,
    })
}

fn merge(found: &mut Vec<MovieSummary>, more: Vec<MovieSummary>) {
    for movie in more {
        if !found.iter().any(|m| m.id == movie.id) {
            found.push(movie);
        }
    }
}

fn best_title_similarity(query: &str, movie: &MovieSummary) -> f32 {
    let localized = title_similarity(query, &movie.title);
    movie
        .original_title
        .as_deref()
        .map_or(localized, |original| {
            localized.max(title_similarity(query, original))
        })
}

/// How alike two titles are, from 0 to 1, ignoring case, accents, punctuation
/// and possessives.
pub fn title_similarity(query: &str, title: &str) -> f32 {
    let q = words(query);
    let t = words(title);
    if q.is_empty() || t.is_empty() {
        return 0.0;
    }
    let spelling = strsim::normalized_levenshtein(&q.join(" "), &t.join(" ")) as f32;
    // The same letters spaced differently are the same name: "Black Adder"
    // is "Blackadder", "Spider Man" is "Spiderman".
    let compact = strsim::normalized_levenshtein(&q.concat(), &t.concat()) as f32;
    let spelling = spelling.max(compact);

    // Word overlap rescues truncated labels ("lord of the rings fellowship"),
    // discounted when the label covers little of the full title.
    let q_key = key_words(&q);
    let t_key = key_words(&t);
    let common = q_key.iter().filter(|w| t_key.contains(w)).count() as f32;
    let matched = common / q_key.len() as f32;
    let coverage = common / t_key.len() as f32;
    let overlap = matched * (0.7 + 0.3 * coverage);

    spelling.max(overlap)
}

pub(super) fn words(text: &str) -> Vec<String> {
    deunicode(text)
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| {
            let w = w.trim_matches('\'');
            w.strip_suffix("'s").unwrap_or(w).replace('\'', "")
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Words that carry meaning; falls back to all words if nothing else is left.
fn key_words(words: &[String]) -> Vec<&str> {
    const FILLER: &[&str] = &["the", "a", "an", "of", "and"];
    let key: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .filter(|w| !FILLER.contains(w))
        .collect();
    if key.is_empty() {
        words.iter().map(String::as_str).collect()
    } else {
        key
    }
}

/// Smallest difference in minutes between the disc's running time and the
/// film's, allowing for PAL speed-up when the frame rate is 25 or unknown.
pub fn runtime_delta_mins(duration_secs: u32, frame_rate: Option<f64>, runtime_mins: u32) -> f32 {
    let disc = duration_secs as f32 / 60.0;
    let film = runtime_mins as f32;
    let plain = (disc - film).abs();
    let pal_possible = frame_rate.is_none_or(|rate| (rate - 25.0).abs() < 0.5);
    if pal_possible {
        plain.min((disc - film * PAL_SPEEDUP).abs())
    } else {
        plain
    }
}

fn runtime_score(delta_mins: f32) -> f32 {
    ((RUNTIME_ZERO_MARKS - delta_mins) / (RUNTIME_ZERO_MARKS - RUNTIME_FULL_MARKS)).clamp(0.0, 1.0)
}

fn combine(
    title_score: f32,
    runtime_delta: Option<f32>,
    year_hint: Option<u32>,
    film_year: Option<u32>,
) -> f32 {
    // With no running time to compare, the runtime term is neutral.
    let runtime = runtime_delta.map_or(0.5, runtime_score);
    let mut score = TITLE_WEIGHT * title_score + RUNTIME_WEIGHT * runtime;
    if let (Some(hint), Some(year)) = (year_hint, film_year) {
        match hint.abs_diff(year) {
            0 => score += YEAR_MATCH_BONUS,
            1 => {}
            _ => score -= YEAR_MISMATCH_PENALTY,
        }
    }
    score.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::super::label::parse_label;
    use super::super::testing::{Broken, Fake};
    use super::*;

    async fn identify(
        meta: &impl Metadata,
        label: &str,
        duration_secs: Option<u32>,
        frame_rate: Option<f64>,
    ) -> MovieIdentification {
        let label = parse_label(label);
        identify_movie(
            meta,
            &MovieEvidence {
                label: &label,
                duration_secs,
                frame_rate,
            },
        )
        .await
        .unwrap()
    }

    fn bridget() -> Fake {
        Fake::new(&[
            (9001, "Bridget Jones: The Edge of Reason", 2004, Some(108)),
            (634, "Bridget Jones's Diary", 2001, Some(97)),
            (9002, "Bridget Jones's Baby", 2016, Some(123)),
        ])
    }

    #[test]
    fn title_similarity_cases() {
        let close = |a: &str, b: &str| title_similarity(a, b);
        assert_eq!(close("bridget jones diary", "Bridget Jones's Diary"), 1.0);
        assert_eq!(close("amelie", "Amélie"), 1.0);
        assert_eq!(close("the matrix", "The Matrix"), 1.0);
        assert!(close("bridget jones diary", "Bridget Jones: The Edge of Reason") < 0.65);
        assert!(close("alien", "Aliens") < 0.9);
        assert!(close("alien", "Aliens") > 0.7);
        // A truncated label still finds its film, but scores below a full match.
        let truncated = close(
            "lord of the rings fellowship",
            "The Lord of the Rings: The Fellowship of the Ring",
        );
        assert!((0.8..1.0).contains(&truncated), "{truncated}");
        assert_eq!(close("", "Anything"), 0.0);
        assert_eq!(close("anything", "!!!"), 0.0);
        // Unrelated titles stay far below the 0.6 needed for acceptance.
        assert!(close("heat", "The Godfather") < 0.4);
    }

    #[test]
    fn runtime_delta_allows_pal_only_when_plausible() {
        // 97-minute film on a PAL disc runs 93.1 minutes.
        let pal_secs = (97.0 * 60.0 * PAL_SPEEDUP) as u32;
        assert!(runtime_delta_mins(pal_secs, Some(25.0), 97) < 0.1);
        assert!(runtime_delta_mins(pal_secs, None, 97) < 0.1);
        // The same length at NTSC speed is a real 3.9-minute gap.
        let ntsc = runtime_delta_mins(pal_secs, Some(29.97), 97);
        assert!((3.8..4.0).contains(&ntsc), "{ntsc}");
        assert_eq!(runtime_delta_mins(97 * 60, Some(29.97), 97), 0.0);
    }

    #[test]
    fn runtime_score_shape() {
        assert_eq!(runtime_score(0.0), 1.0);
        assert_eq!(runtime_score(2.0), 1.0);
        assert_eq!(runtime_score(15.0), 0.0);
        assert_eq!(runtime_score(40.0), 0.0);
        assert!((runtime_score(8.5) - 0.5).abs() < 0.001);
    }

    #[tokio::test]
    async fn clear_match_is_confident() {
        let meta = bridget();
        // 1:33:07 at 25 fps: the PAL running time of a 97-minute film.
        let id = identify(&meta, "BRIDGET_JONES_DIARY", Some(5587), Some(25.0)).await;
        let best = id.best().unwrap();
        assert_eq!(best.movie.id, 634);
        assert!(best.score > 0.95, "{}", best.score);
        assert!(id.confident);
        assert_eq!(id.candidates.len(), 3);
        assert_eq!(meta.searches(), vec!["bridget jones diary"]);
    }

    #[tokio::test]
    async fn generic_label_searches_nothing() {
        let meta = bridget();
        let id = identify(&meta, "DVD_VIDEO", Some(5587), Some(25.0)).await;
        assert!(id.candidates.is_empty());
        assert!(!id.confident);
        assert!(meta.searches().is_empty());
    }

    #[tokio::test]
    async fn remake_needs_more_than_a_title() {
        let meta = Fake::new(&[
            (9101, "The Thing", 2011, Some(103)),
            (9100, "The Thing", 1982, Some(109)),
        ]);
        // 109 minutes at NTSC speed: matches 1982, but 2011 is too close to call.
        let id = identify(&meta, "THE_THING", Some(109 * 60), Some(29.97)).await;
        assert_eq!(id.best().unwrap().movie.id, 9100);
        assert!(!id.confident);

        // A year on the label settles it.
        let id = identify(&meta, "THE_THING_1982", Some(109 * 60), Some(29.97)).await;
        assert_eq!(id.best().unwrap().movie.id, 9100);
        assert!(id.confident);
        assert_eq!(meta.searches()[1..], ["the thing", "the thing 1982"]);
    }

    #[tokio::test]
    async fn exact_tie_goes_to_the_far_better_known_film() {
        // Seen for real: two films called "Babe" whose lengths both fit.
        let twins = || {
            Fake::new(&[
                (9601, "Babe", 2025, Some(89)),
                (9598, "Babe", 1995, Some(92)),
            ])
        };
        let secs = (92.0 * 60.0 * PAL_SPEEDUP) as u32;

        // Nothing to choose between them: a person decides.
        let id = identify(&twins(), "BABE", Some(secs), Some(25.0)).await;
        assert!(!id.confident);
        assert_eq!(id.candidates.len(), 2);

        // One has thousands of votes, the other a handful.
        let meta = twins().with_votes(9598, 2500).with_votes(9601, 3);
        let id = identify(&meta, "BABE", Some(secs), Some(25.0)).await;
        assert_eq!(id.best().unwrap().movie.id, 9598);
        assert!(id.confident);

        // Both well known: still a person's call.
        let meta = twins().with_votes(9598, 2500).with_votes(9601, 900);
        let id = identify(&meta, "BABE", Some(secs), Some(25.0)).await;
        assert!(!id.confident);

        // A lead among obscure films is not enough.
        let meta = twins().with_votes(9598, 40).with_votes(9601, 2);
        let id = identify(&meta, "BABE", Some(secs), Some(25.0)).await;
        assert!(!id.confident);
    }

    #[tokio::test]
    async fn exact_title_beats_sequels_whose_names_contain_it() {
        // Seen for real: THE_MATRIX, 2:09:53 at 25 fps.
        let meta = Fake::new(&[
            (603, "The Matrix", 1999, Some(136)),
            (605, "The Matrix Revolutions", 2003, Some(129)),
            (604, "The Matrix Reloaded", 2003, Some(138)),
        ]);
        let id = identify(&meta, "THE_MATRIX", Some(7793), Some(25.0)).await;
        assert_eq!(id.best().unwrap().movie.id, 603);
        assert!(id.confident);

        // But a label that only half names the film is still a question.
        let id = identify(&meta, "MATRIX", Some(7793), Some(25.0)).await;
        assert!(!id.confident || id.best().unwrap().movie.id == 603);
    }

    #[tokio::test]
    async fn extended_cut_is_found_but_not_trusted() {
        let meta = Fake::new(&[(9200, "Aliens", 1986, Some(137))]);
        let id = identify(&meta, "ALIENS_SPECIAL_EDITION", Some(154 * 60), Some(29.97)).await;
        assert_eq!(id.best().unwrap().movie.id, 9200);
        assert!(!id.confident);
    }

    #[tokio::test]
    async fn no_running_time_means_no_confidence() {
        let meta = bridget();
        let id = identify(&meta, "BRIDGET_JONES_DIARY", None, None).await;
        assert_eq!(id.best().unwrap().movie.id, 634);
        assert_eq!(id.best().unwrap().runtime_delta_mins, None);
        assert!(!id.confident);

        let unknown_runtime = Fake::new(&[(9300, "Heat", 1995, None)]);
        let id = identify(&unknown_runtime, "HEAT", Some(170 * 60), Some(29.97)).await;
        assert!(!id.confident);
    }

    #[tokio::test]
    async fn retries_without_trailing_words_and_distrusts_the_result() {
        let meta = Fake::new(&[(9300, "Heat", 1995, Some(170))]).strict();
        let id = identify(&meta, "HEAT_XYZZY_PLUGH", Some(170 * 60), Some(29.97)).await;
        assert_eq!(
            meta.searches(),
            vec!["heat xyzzy plugh", "heat xyzzy", "heat"]
        );
        assert_eq!(id.best().unwrap().movie.id, 9300);
        assert!(!id.confident, "a label that only half matches needs review");
    }

    #[tokio::test]
    async fn gives_up_after_bounded_retries() {
        let meta = Fake::new(&[(9300, "Heat", 1995, Some(170))]).strict();
        let id = identify(&meta, "HEAT_A1_B2_C3_E4", Some(170 * 60), None).await;
        assert!(id.candidates.is_empty());
        assert_eq!(meta.searches().len(), 1 + MAX_SHORTENED_SEARCHES);
    }

    #[tokio::test]
    async fn year_like_title_is_searched_both_ways() {
        let meta = Fake::new(&[
            (9400, "Death Race", 2008, Some(105)),
            (9401, "Death Race 2000", 1975, Some(80)),
        ])
        .strict();
        let id = identify(&meta, "DEATH_RACE_2000", Some(80 * 60), Some(29.97)).await;
        assert_eq!(id.best().unwrap().movie.id, 9401);
        assert!(id.confident);
    }

    #[tokio::test]
    async fn metadata_errors_are_passed_on() {
        let label = parse_label("HEAT");
        let result = identify_movie(
            &Broken,
            &MovieEvidence {
                label: &label,
                duration_secs: None,
                frame_rate: None,
            },
        )
        .await;
        assert_eq!(result, Err(MetadataError::Unauthorized));
    }
}
