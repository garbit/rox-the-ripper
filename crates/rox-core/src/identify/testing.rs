//! Canned metadata for tests. Ids other than 634 are made up.

use std::sync::Mutex;

use super::movie::words;
use super::tmdb::{
    Episode, Metadata, MetadataError, MovieDetails, MovieSummary, Season, SeasonSummary,
    SeriesDetails, SeriesSummary, TvMetadata,
};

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
                            vote_count: 0,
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

    /// Set how many votes a film has.
    pub(crate) fn with_votes(mut self, id: u64, votes: u32) -> Self {
        for (film, _) in &mut self.films {
            if film.id == id {
                film.vote_count = votes;
            }
        }
        self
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
            poster_path: film.poster_path.clone(),
            overview: None,
            original_title: film.original_title.clone(),
            original_language: film.original_language.clone(),
            popularity: film.popularity,
            vote_count: film.vote_count,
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

/// Metadata source that cannot be reached: every call fails as a network
/// error would, where [`Broken`] has the key refused.
pub(crate) struct Offline;

fn offline<T>() -> Result<T, MetadataError> {
    Err(MetadataError::Network("no connection".to_owned()))
}

impl Metadata for Offline {
    async fn search_movies(
        &self,
        _: &str,
        _: Option<u32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        offline()
    }

    async fn movie(&self, _: u64) -> Result<MovieDetails, MetadataError> {
        offline()
    }
}

impl TvMetadata for Offline {
    async fn search_tv(&self, _: &str) -> Result<Vec<SeriesSummary>, MetadataError> {
        offline()
    }

    async fn series(&self, _: u64) -> Result<SeriesDetails, MetadataError> {
        offline()
    }

    async fn season(&self, _: u64, _: u32) -> Result<Season, MetadataError> {
        offline()
    }
}

/// Canned TV metadata.
#[derive(Default)]
pub(crate) struct FakeTv {
    series: Vec<SeriesSummary>,
    seasons: Vec<(u64, Season)>,
    /// The last episode aired, by series.
    aired: Vec<(u64, (u32, u32))>,
    strict: bool,
    failing: bool,
    searches: Mutex<Vec<String>>,
}

impl FakeTv {
    /// Add a series; earlier ones are more popular.
    pub(crate) fn series(mut self, id: u64, name: &str, year: u32) -> Self {
        self.series.push(SeriesSummary {
            id,
            name: name.to_owned(),
            original_name: None,
            year: Some(year),
            popularity: 100.0 - self.series.len() as f64,
            vote_count: 0,
            poster_path: None,
            original_language: Some("en".to_owned()),
        });
        self
    }

    /// Add a season whose episodes have the given running times in minutes.
    pub(crate) fn season(mut self, series_id: u64, number: u32, runtimes: &[Option<u32>]) -> Self {
        let episodes = runtimes
            .iter()
            .enumerate()
            .map(|(i, runtime)| Episode {
                number: i as u32 + 1,
                name: Some(format!("Episode {}", i + 1)),
                runtime_mins: *runtime,
            })
            .collect();
        self.seasons.push((series_id, Season { number, episodes }));
        self
    }

    /// Say the last episode of a series shown so far.
    pub(crate) fn aired_to(mut self, series_id: u64, season: u32, episode: u32) -> Self {
        self.aired.push((series_id, (season, episode)));
        self
    }

    /// Set how popular a series is (by default, earlier ones are slightly
    /// more popular than later ones).
    pub(crate) fn popularity(mut self, id: u64, popularity: f64) -> Self {
        for series in &mut self.series {
            if series.id == id {
                series.popularity = popularity;
            }
        }
        self
    }

    /// Set how many votes a series has.
    pub(crate) fn votes(mut self, id: u64, votes: u32) -> Self {
        for series in &mut self.series {
            if series.id == id {
                series.vote_count = votes;
            }
        }
        self
    }

    /// A search matches only if every query word is in the name.
    pub(crate) fn strict(mut self) -> Self {
        self.strict = true;
        self
    }

    /// Every call fails.
    pub(crate) fn failing(mut self) -> Self {
        self.failing = true;
        self
    }

    pub(crate) fn searches(&self) -> Vec<String> {
        self.searches.lock().unwrap().clone()
    }

    fn check(&self) -> Result<(), MetadataError> {
        if self.failing {
            Err(MetadataError::Unauthorized)
        } else {
            Ok(())
        }
    }
}

impl TvMetadata for FakeTv {
    async fn search_tv(&self, query: &str) -> Result<Vec<SeriesSummary>, MetadataError> {
        self.check()?;
        self.searches.lock().unwrap().push(query.to_owned());
        let wanted = words(query);
        Ok(self
            .series
            .iter()
            .filter(|series| {
                let name = words(&series.name);
                // Like TMDB, a name spaced differently still matches:
                // "black adder" finds "Blackadder".
                let (query, whole) = (wanted.concat(), name.concat());
                if self.strict {
                    query == whole || wanted.iter().all(|w| name.contains(w))
                } else {
                    query.contains(&whole) || wanted.iter().any(|w| name.contains(w))
                }
            })
            .cloned()
            .collect())
    }

    async fn series(&self, id: u64) -> Result<SeriesDetails, MetadataError> {
        self.check()?;
        let series = self
            .series
            .iter()
            .find(|s| s.id == id)
            .ok_or(MetadataError::Http(404))?;
        Ok(SeriesDetails {
            id,
            name: series.name.clone(),
            year: series.year,
            seasons: self
                .seasons
                .iter()
                .filter(|(series_id, _)| *series_id == id)
                .map(|(_, season)| SeasonSummary {
                    number: season.number,
                    episode_count: season.episodes.len() as u32,
                })
                .collect(),
            poster_path: None,
            overview: None,
            original_name: series.original_name.clone(),
            original_language: series.original_language.clone(),
            popularity: series.popularity,
            vote_count: series.vote_count,
            last_aired: self
                .aired
                .iter()
                .find(|(series_id, _)| *series_id == id)
                .map(|(_, aired)| *aired),
        })
    }

    async fn season(&self, series_id: u64, season: u32) -> Result<Season, MetadataError> {
        self.check()?;
        self.seasons
            .iter()
            .find(|(id, s)| *id == series_id && s.number == season)
            .map(|(_, s)| s.clone())
            .ok_or(MetadataError::Http(404))
    }
}

impl TvMetadata for Broken {
    async fn search_tv(&self, _: &str) -> Result<Vec<SeriesSummary>, MetadataError> {
        Err(MetadataError::Unauthorized)
    }

    async fn series(&self, _: u64) -> Result<SeriesDetails, MetadataError> {
        Err(MetadataError::Unauthorized)
    }

    async fn season(&self, _: u64, _: u32) -> Result<Season, MetadataError> {
        Err(MetadataError::Unauthorized)
    }
}

/// Film and TV fakes behind one value, as the real client is.
pub(crate) struct FakeBoth {
    pub(crate) films: Fake,
    pub(crate) tv: FakeTv,
}

impl Metadata for FakeBoth {
    async fn search_movies(
        &self,
        query: &str,
        year: Option<u32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        self.films.search_movies(query, year).await
    }

    async fn movie(&self, id: u64) -> Result<MovieDetails, MetadataError> {
        self.films.movie(id).await
    }
}

impl TvMetadata for FakeBoth {
    async fn search_tv(&self, query: &str) -> Result<Vec<SeriesSummary>, MetadataError> {
        self.tv.search_tv(query).await
    }

    async fn series(&self, id: u64) -> Result<SeriesDetails, MetadataError> {
        // Named in full: `FakeTv` also has builder methods called `series` and `season`.
        TvMetadata::series(&self.tv, id).await
    }

    async fn season(&self, series_id: u64, season: u32) -> Result<Season, MetadataError> {
        TvMetadata::season(&self.tv, series_id, season).await
    }
}
