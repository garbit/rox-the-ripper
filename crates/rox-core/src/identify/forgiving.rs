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

use super::MetadataError;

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
}
