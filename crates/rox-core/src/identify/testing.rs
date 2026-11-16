//! Canned metadata for tests. Ids other than 634 are made up.

use std::sync::Mutex;

use super::movie::words;
use super::tmdb::{Metadata, MetadataError, MovieDetails, MovieSummary};

pub(crate) struct Fake {
    films: Vec<(MovieSummary, Option<u32>)>,
    /// When true a search matches only if every query word is in the title.
    strict: bool,
    searches: Mutex<Vec<String>>,
}

impl Fake {
    /// Films as `(id, title, year, runtime in minutes)`, most popular first.
    pub(crate) fn new(films: &[(u64, &str, u32, Option<u32>)]) -> Self {
        Self {
            films: films
                .iter()
                .enumerate()
                .map(|(i, (id, title, year, runtime))| {
                    (
                        MovieSummary {
                            id: *id,
                            title: (*title).to_owned(),
                            original_title: None,
                            original_language: Some("en".to_owned()),
                            year: Some(*year),
                            popularity: 100.0 - i as f64,
                            poster_path: None,
                            overview: None,
                        },
                        *runtime,
                    )
                })
                .collect(),
            strict: false,
            searches: Mutex::new(Vec::new()),
        }
    }

    /// Mark one film as made in another language.
    pub(crate) fn with_original_language(mut self, id: u64, language: &str) -> Self {
        for (film, _) in &mut self.films {
            if film.id == id {
                film.original_language = Some(language.to_owned());
            }
        }
        self
    }

    pub(crate) fn strict(mut self) -> Self {
        self.strict = true;
        self
    }

    pub(crate) fn searches(&self) -> Vec<String> {
        self.searches.lock().unwrap().clone()
    }
}

impl Metadata for Fake {
    async fn search_movies(
        &self,
        query: &str,
        _year: Option<u32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        self.searches.lock().unwrap().push(query.to_owned());
        let wanted = words(query);
        Ok(self
            .films
            .iter()
            .filter(|(film, _)| {
                let title = words(&film.title);
                if self.strict {
                    wanted.iter().all(|w| title.contains(w))
                } else {
                    wanted.iter().any(|w| title.contains(w))
                }
            })
            .map(|(film, _)| film.clone())
            .collect())
    }

    async fn movie(&self, id: u64) -> Result<MovieDetails, MetadataError> {
        let (film, runtime) = self
            .films
            .iter()
            .find(|(film, _)| film.id == id)
            .ok_or(MetadataError::Http(404))?;
        Ok(MovieDetails {
            id,
            title: film.title.clone(),
            year: film.year,
            runtime_mins: *runtime,
            imdb_id: None,
        })
    }
}

/// Metadata source whose every call fails.
pub(crate) struct Broken;

impl Metadata for Broken {
    async fn search_movies(
        &self,
        _: &str,
        _: Option<u32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        Err(MetadataError::Unauthorized)
    }

    async fn movie(&self, _: u64) -> Result<MovieDetails, MetadataError> {
        Err(MetadataError::Unauthorized)
    }
}
