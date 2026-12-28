//! Searching TMDB the way a person types: with typos.
//!
//! TMDB's search finds nothing for "borne identiy". It does match the start
//! of a word, so when a search typed by a person comes back empty, each word
//! is searched for on its own, then a letter shorter at a time ("identi"),
//! to get in front of the typo. What comes back is kept only if it is close
//! to what was typed, by the same rules as the library's own search
//! (`src/lib/fuzzy.ts`, which also ranks and loosens further for the
//! search-as-you-type box), and the first search that finds something close
//! ends it.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use serde::Serialize;

use super::MetadataError;
use super::tmdb::{Metadata, MovieSummary};

/// Most searches made for one typed query, so a long query cannot set off
/// a burst of requests.
const MAX_EXTRA_SEARCHES: usize = 8;

/// Words that say nothing about which film it is.
const STOP_WORDS: &[&str] = &[
    "the", "and", "of", "a", "an", "in", "on", "to", "for", "with",
];

/// Lower case, accents off, punctuation as spaces: `Spider-Man: Homecoming`
/// → `spider man homecoming`.
pub fn normalise(text: &str) -> String {
    let plain = deunicode::deunicode(text)
        .to_lowercase()
        .replace(['\'', '’'], "");
    plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Typos allowed in a word of this length: none in short words, where one
/// changes the word.
fn allowance(length: usize) -> usize {
    match length {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    }
}

/// Letters to add, remove or change, with two neighbours swapped counting
/// as one.
fn distance(a: &str, b: &str) -> usize {
    strsim::osa_distance(a, b)
}

/// Like [`distance`], but `b` need only start with what `a` becomes: "born"
/// is one letter from "bourne" ("bourn"), so a word still being typed is
/// measured fairly.
fn prefix_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut before: Vec<usize> = Vec::new();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut value = (previous[j] + 1)
                .min(row[j - 1] + 1)
                .min(previous[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                value = value.min(before[j - 2] + 1);
            }
            row.push(value);
        }
        before = previous;
        previous = row;
    }
    previous.into_iter().min().unwrap_or(0)
}

/// How far one typed word is from the nearest word of the title, if close
/// enough. The last word typed may be unfinished, so it is measured against
/// the start of each word.
fn word_distance(typed: &str, words: &[&str], unfinished: bool) -> Option<usize> {
    let max = allowance(typed.chars().count());
    words
        .iter()
        .filter_map(|word| {
            if word.starts_with(typed) {
                return Some(0);
            }
            let d = if unfinished {
                prefix_distance(typed, word)
            } else {
                distance(typed, word)
            };
            (d <= max).then_some(d)
        })
        .min()
}

/// How well a normalised `query` fits `title`: 0 for the words as typed,
/// more for each typo, `None` for no match.
pub fn fuzzy_score(query: &str, title: &str) -> Option<usize> {
    if query.is_empty() {
        return Some(0);
    }
    let text = normalise(title);
    if text.contains(query) {
        return Some(0);
    }
    let squashed_query = query.replace(' ', "");
    let squashed_text = text.replace(' ', "");
    if squashed_query.len() > 3 && squashed_text.contains(&squashed_query) {
        return Some(0);
    }
    let typed: Vec<&str> = query.split(' ').collect();
    let words: Vec<&str> = text.split(' ').collect();
    let mut total = 0;
    for (index, word) in typed.iter().enumerate() {
        match word_distance(word, &words, index == typed.len() - 1) {
            Some(d) => total += d,
            None => {
                // One long word with typos across a join: "spidermen".
                let length = squashed_query.chars().count();
                if typed.len() == 1 && length > 6 {
                    let d = prefix_distance(&squashed_query, &squashed_text);
                    if d <= allowance(length) {
                        return Some(d);
                    }
                }
                return None;
            }
        }
    }
    Some(total)
}

/// The searches to try, in order, when the query as typed finds nothing:
/// each telling word alone, then shorter by a letter at a time down to half
/// its length (and never under four letters, which match too much).
fn looser_queries(query: &str) -> Vec<String> {
    let mut queries = Vec::new();
    let mut seen = HashSet::new();
    for word in query.split(' ') {
        let letters: Vec<char> = word.chars().collect();
        if letters.len() < 4 || STOP_WORDS.contains(&word) {
            continue;
        }
        let shortest = letters.len().div_ceil(2).max(4);
        for length in (shortest..=letters.len()).rev() {
            let start: String = letters[..length].iter().collect();
            if seen.insert(start.clone()) {
                queries.push(start);
            }
        }
    }
    queries
}

/// Search with `search`; if that finds nothing, search more loosely and
/// keep only results whose title (by `titles`) is close to `query`, closest
/// first and then in the order found. `id` tells results apart.
pub async fn forgiving_search<T, Fut>(
    query: &str,
    search: impl Fn(String) -> Fut,
    titles: impl Fn(&T) -> Vec<&str>,
    id: impl Fn(&T) -> u64,
) -> Result<Vec<T>, MetadataError>
where
    Fut: Future<Output = Result<Vec<T>, MetadataError>>,
{
    let query = query.trim();
    let found = search(query.to_owned()).await?;
    let wanted = normalise(query);
    if !found.is_empty() || wanted.is_empty() {
        return Ok(found);
    }

    let mut seen = HashSet::new();
    let mut close: Vec<(usize, T)> = Vec::new();
    for looser in looser_queries(&wanted).into_iter().take(MAX_EXTRA_SEARCHES) {
        for item in search(looser).await? {
            if !seen.insert(id(&item)) {
                continue;
            }
            let score = titles(&item)
                .into_iter()
                .filter_map(|title| fuzzy_score(&wanted, title))
                .min();
            if let Some(score) = score {
                close.push((score, item));
            }
        }
        if !close.is_empty() {
            break;
        }
    }
    // Stable: equally close results keep TMDB's order, most popular first.
    close.sort_by_key(|(score, _)| *score);
    Ok(close.into_iter().map(|(_, item)| item).collect())
}

/// What a person typed into the film search, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilmQuery {
    /// A title, with the year typed after it if there was one: `Alien
    /// 1979`, `Alien (1979)`.
    Title { title: String, year: Option<u32> },
    /// A TMDB film page's address, pasted: the film's TMDB id.
    Tmdb(u64),
}

/// Read what was typed into the film search: a pasted TMDB film page, or
/// a title with perhaps a year after it. A year alone is a title (`1917`).
pub fn read_film_query(typed: &str) -> FilmQuery {
    let typed = typed.trim();
    if let Some((_, after)) = typed.split_once("themoviedb.org/movie/") {
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if let Ok(id) = digits.parse::<u64>() {
            return FilmQuery::Tmdb(id);
        }
    }
    let whole = || FilmQuery::Title {
        title: typed.to_owned(),
        year: None,
    };
    let Some((before, last)) = typed.rsplit_once(char::is_whitespace) else {
        return whole();
    };
    let digits = last.trim_matches(|c| matches!(c, '(' | ')' | '[' | ']'));
    let year = digits
        .parse::<u32>()
        .ok()
        .filter(|year| digits.len() == 4 && (1888..=2100).contains(year));
    let title = before.trim_end_matches([',', '-', ':', ' ']).trim();
    match year {
        Some(year) if !title.is_empty() => FilmQuery::Title {
            title: title.to_owned(),
            year: Some(year),
        },
        _ => whole(),
    }
}

/// A film found by [`search_films`], with its running time when that was
/// looked up.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FoundFilm {
    #[serde(flatten)]
    pub movie: MovieSummary,
    pub runtime_mins: Option<u32>,
}

/// How many of a search's films have their running time looked up: one
/// request each, so only the ones a person is likely to look at.
const WITH_RUNTIMES: usize = 8;

/// Search TMDB for a film as a person types it (see [`read_film_query`]):
/// a pasted TMDB film page finds that film; a title is searched forgivingly
/// ([`forgiving_search`]), within the year typed after it if there was one.
/// A year that finds nothing may be part of the title (`Wonder Woman 1984`),
/// so the whole of what was typed is searched then. The first films found
/// come with their running times.
pub async fn search_films<M: Metadata>(
    meta: &M,
    typed: &str,
) -> Result<Vec<FoundFilm>, MetadataError> {
    let movies = match read_film_query(typed) {
        FilmQuery::Tmdb(id) => {
            let film = meta.movie(id).await?;
            return Ok(vec![FoundFilm {
                movie: film.summary(),
                runtime_mins: film.runtime_mins,
            }]);
        }
        FilmQuery::Title {
            title,
            year: Some(year),
        } => match films_titled(meta, &title, Some(year)).await? {
            found if found.is_empty() => films_titled(meta, typed, None).await?,
            found => found,
        },
        FilmQuery::Title { title, year: None } => films_titled(meta, &title, None).await?,
    };
    // A running time that can't be had leaves only that film without one.
    let lengths = join_all(
        movies
            .iter()
            .take(WITH_RUNTIMES)
            .map(|movie| meta.movie(movie.id))
            .collect(),
    )
    .await;
    Ok(movies
        .into_iter()
        .enumerate()
        .map(|(i, movie)| FoundFilm {
            runtime_mins: lengths
                .get(i)
                .and_then(|length| length.as_ref().ok())
                .and_then(|film| film.runtime_mins),
            movie,
        })
        .collect())
}

/// Films by `title`, made in `year` when given, searched forgivingly.
async fn films_titled<M: Metadata>(
    meta: &M,
    title: &str,
    year: Option<u32>,
) -> Result<Vec<MovieSummary>, MetadataError> {
    forgiving_search(
        title,
        |q| async move { meta.search_movies(&q, year).await },
        |movie: &MovieSummary| {
            [Some(movie.title.as_str()), movie.original_title.as_deref()]
                .into_iter()
                .flatten()
                .collect()
        },
        |movie| movie.id,
    )
    .await
}

/// Wait for every one of `futures`, run side by side; their outputs in
/// the same order.
async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (future, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            if output.is_none() {
                match future.as_mut().poll(cx) {
                    Poll::Ready(value) => *output = Some(value),
                    Poll::Pending => waiting = true,
                }
            }
        }
        if waiting {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    fn fits(query: &str, title: &str) -> Option<usize> {
        fuzzy_score(&normalise(query), title)
    }

    #[test]
    fn typos_are_forgiven_in_proportion_to_the_word() {
        assert_eq!(fits("borne identiy", "The Bourne Identity"), Some(2));
        assert_eq!(fits("jarhaed", "Jarhead"), Some(1));
        assert_eq!(fits("saftey last", "Safety Last!"), Some(1));
        assert_eq!(fits("amelie", "Amélie"), Some(0));
        assert_eq!(fits("spiderman", "Spider-Man: Homecoming"), Some(0));
        assert!(fits("spidermn", "Spider-Man: Homecoming").is_some());
        assert_eq!(fits("inter", "Interstellar"), Some(0));
        // Half typed, with the typo already in: "born" for "bourne".
        assert_eq!(fits("born", "The Bourne Identity"), Some(1));
        assert_eq!(fits("borne iden", "The Bourne Identity"), Some(1));
        // A short word must be right: one letter makes another word.
        assert_eq!(fits("hat", "Heat"), None);
        assert_eq!(fits("incepshun", "Inception"), None);
        assert_eq!(fits("zzz", "Jarhead"), None);
    }

    #[test]
    fn looser_searches_shorten_each_telling_word() {
        assert_eq!(
            looser_queries("borne identiy"),
            ["borne", "born", "identiy", "identi", "ident", "iden"]
        );
        assert_eq!(
            looser_queries("the redemtion"),
            ["redemtion", "redemtio", "redemti", "redemt", "redem"]
        );
        assert!(looser_queries("up of the").is_empty());
    }

    #[derive(Debug, Clone, PartialEq)]
    struct Film(u64, &'static str);

    /// A search that, like TMDB, matches only the start of words.
    fn catalogue(query: &str) -> Vec<Film> {
        let films = [
            Film(1, "Identity Thief"),
            Film(2, "The Bourne Identity"),
            Film(3, "Borne"),
            Film(4, "The Bourne Supremacy"),
        ];
        let typed: Vec<String> = normalise(query).split(' ').map(str::to_owned).collect();
        films
            .into_iter()
            .filter(|film| {
                let words = normalise(film.1);
                typed
                    .iter()
                    .all(|t| words.split(' ').any(|w| w.starts_with(t.as_str())))
            })
            .collect()
    }

    async fn run(query: &str) -> (Vec<Film>, Vec<String>) {
        let asked = Mutex::new(Vec::new());
        let found = forgiving_search(
            query,
            |q| {
                asked.lock().unwrap().push(q.clone());
                std::future::ready(Ok(catalogue(&q)))
            },
            |film: &Film| vec![film.1],
            |film| film.0,
        )
        .await
        .unwrap();
        (found, asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_misspelt_title_is_found_by_its_words() {
        let (found, asked) = run("borne identiy").await;
        assert_eq!(found, [Film(2, "The Bourne Identity")]);
        // Stops at the first search that finds it.
        assert_eq!(
            asked,
            ["borne identiy", "borne", "born", "identiy", "identi"]
        );
    }

    #[tokio::test]
    async fn a_search_that_works_is_left_as_tmdb_gave_it() {
        let (found, asked) = run("bourne").await;
        assert_eq!(found.len(), 2);
        assert_eq!(asked, ["bourne"]);
    }

    #[tokio::test]
    async fn nothing_close_is_still_nothing_and_the_searches_are_capped() {
        let (found, asked) = run("zebras crossing tonight").await;
        assert!(found.is_empty());
        assert_eq!(asked.len(), 1 + MAX_EXTRA_SEARCHES);
    }

    #[test]
    fn a_year_typed_after_the_title_and_a_pasted_tmdb_link_are_read() {
        let titled = |title: &str, year: Option<u32>| FilmQuery::Title {
            title: title.to_owned(),
            year,
        };
        assert_eq!(read_film_query("Alien 1979"), titled("Alien", Some(1979)));
        assert_eq!(
            read_film_query(" Alien (1979) "),
            titled("Alien", Some(1979))
        );
        assert_eq!(read_film_query("Alien, 1979"), titled("Alien", Some(1979)));
        assert_eq!(read_film_query("Alien [1979]"), titled("Alien", Some(1979)));
        // A year alone, a number that isn't a year, and a year in the
        // middle are all part of the title.
        assert_eq!(read_film_query("1917"), titled("1917", None));
        assert_eq!(read_film_query("Apollo 13"), titled("Apollo 13", None));
        assert_eq!(
            read_film_query("Ocean's 11111"),
            titled("Ocean's 11111", None)
        );
        assert_eq!(
            read_film_query("2001 A Space Odyssey"),
            titled("2001 A Space Odyssey", None)
        );
        assert_eq!(
            read_film_query("https://www.themoviedb.org/movie/348-alien"),
            FilmQuery::Tmdb(348)
        );
        assert_eq!(
            read_film_query("themoviedb.org/movie/348?language=en-GB"),
            FilmQuery::Tmdb(348)
        );
        // Not a film's page: searched as typed.
        assert_eq!(
            read_film_query("https://www.themoviedb.org/tv/1399"),
            titled("https://www.themoviedb.org/tv/1399", None)
        );
    }

    /// TMDB as far as these searches need it: films matched on every word
    /// typed, within the year asked for, each search noted.
    struct Films {
        films: Vec<(u64, &'static str, u32, Option<u32>)>,
        asked: Mutex<Vec<(String, Option<u32>)>>,
    }

    impl Films {
        fn new(films: &[(u64, &'static str, u32, Option<u32>)]) -> Self {
            Self {
                films: films.to_vec(),
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<(String, Option<u32>)> {
            self.asked.lock().unwrap().clone()
        }

        fn summary(&self, id: u64) -> Option<(MovieSummary, Option<u32>)> {
            let (id, title, year, runtime) = *self.films.iter().find(|f| f.0 == id)?;
            Some((
                MovieSummary {
                    id,
                    title: title.to_owned(),
                    original_title: None,
                    original_language: None,
                    year: Some(year),
                    popularity: 0.0,
                    vote_count: 0,
                    poster_path: None,
                    overview: None,
                },
                runtime,
            ))
        }
    }

    impl Metadata for Films {
        async fn search_movies(
            &self,
            query: &str,
            year: Option<u32>,
        ) -> Result<Vec<MovieSummary>, MetadataError> {
            self.asked.lock().unwrap().push((query.to_owned(), year));
            let typed = normalise(query);
            Ok(self
                .films
                .iter()
                .filter(|f| year.is_none_or(|year| f.2 == year))
                .filter(|f| {
                    let words = normalise(f.1);
                    typed.split(' ').all(|t| words.split(' ').any(|w| w == t))
                })
                .filter_map(|f| self.summary(f.0).map(|(movie, _)| movie))
                .collect())
        }

        async fn movie(&self, id: u64) -> Result<super::super::MovieDetails, MetadataError> {
            let (movie, runtime) = self.summary(id).ok_or(MetadataError::Http(404))?;
            Ok(super::super::MovieDetails {
                id,
                title: movie.title,
                year: movie.year,
                runtime_mins: runtime,
                imdb_id: None,
                poster_path: None,
                overview: None,
                original_title: None,
                original_language: None,
                popularity: 0.0,
                vote_count: 0,
            })
        }
    }

    const ALIENS: &[(u64, &str, u32, Option<u32>)] = &[
        (348, "Alien", 1979, Some(117)),
        (999, "Alien", 2030, None),
        (1984, "Wonder Woman 1984", 2020, Some(151)),
    ];

    #[tokio::test]
    async fn a_film_is_found_within_the_year_typed_after_its_title_with_its_running_time() {
        let tmdb = Films::new(ALIENS);
        let found = search_films(&tmdb, "Alien 1979").await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].movie.id, 348);
        assert_eq!(found[0].runtime_mins, Some(117));
        assert_eq!(tmdb.asked(), [("Alien".to_owned(), Some(1979))]);

        // Without a year both are found, each with what TMDB knows of its
        // length.
        let found = search_films(&tmdb, "alien").await.unwrap();
        let lengths: Vec<_> = found.iter().map(|f| (f.movie.id, f.runtime_mins)).collect();
        assert_eq!(lengths, [(348, Some(117)), (999, None)]);
    }

    #[tokio::test]
    async fn a_year_that_finds_nothing_is_searched_as_part_of_the_title() {
        let tmdb = Films::new(ALIENS);
        let found = search_films(&tmdb, "Wonder Woman 1984").await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].movie.id, 1984);
        assert_eq!(
            tmdb.asked().first(),
            Some(&("Wonder Woman".to_owned(), Some(1984)))
        );
        assert!(
            tmdb.asked()
                .contains(&("Wonder Woman 1984".to_owned(), None))
        );
    }

    #[tokio::test]
    async fn a_pasted_tmdb_link_finds_that_film_without_searching() {
        let tmdb = Films::new(ALIENS);
        let found = search_films(&tmdb, "https://www.themoviedb.org/movie/348-alien")
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].movie.id, found[0].runtime_mins), (348, Some(117)));
        assert!(tmdb.asked().is_empty());
        // As the window gets it: the film's own fields, and its length.
        let json = serde_json::to_value(&found[0]).unwrap();
        assert_eq!(json["title"], "Alien");
        assert_eq!(json["runtime_mins"], 117);
    }
}
