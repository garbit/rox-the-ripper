//! Film and series metadata from TMDB (<https://developer.themoviedb.org>).
//!
//! The [`Metadata`] trait is what the rest of the crate depends on, so
//! identification logic is tested against canned data with no network.

use std::future::Future;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovieSummary {
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    /// Two-letter code of the language the film was made in (`en`, `fr`).
    pub original_language: Option<String>,
    pub year: Option<u32>,
    pub popularity: f64,
    /// How many people have rated it on TMDB: a steadier measure of how
    /// well known a film is than `popularity`, which follows current trends.
    #[serde(default)]
    pub vote_count: u32,
    pub poster_path: Option<String>,
    pub overview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MovieDetails {
    pub id: u64,
    pub title: String,
    pub year: Option<u32>,
    /// Running time in minutes; TMDB reports 0 when unknown, mapped to `None`.
    pub runtime_mins: Option<u32>,
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub original_title: Option<String>,
    /// Two-letter code of the language the film was made in (`en`, `fr`).
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub popularity: f64,
    #[serde(default)]
    pub vote_count: u32,
}

impl MovieDetails {
    /// The same film as a search would have listed it.
    pub fn summary(&self) -> MovieSummary {
        MovieSummary {
            id: self.id,
            title: self.title.clone(),
            original_title: self.original_title.clone(),
            original_language: self.original_language.clone(),
            year: self.year,
            popularity: self.popularity,
            vote_count: self.vote_count,
            poster_path: self.poster_path.clone(),
            overview: self.overview.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MetadataError {
    #[error("no TMDB API key is set")]
    NotConfigured,
    #[error("TMDB rejected the API key")]
    Unauthorized,
    #[error("TMDB is rate-limiting requests; try again shortly")]
    RateLimited,
    #[error("TMDB returned HTTP {0}")]
    Http(u16),
    #[error("could not reach TMDB: {0}")]
    Network(String),
    #[error("could not read TMDB's reply: {0}")]
    Decode(String),
}

/// A source of film metadata.
pub trait Metadata: Send + Sync {
    /// Search films by title. `year` narrows the search when given.
    fn search_movies(
        &self,
        query: &str,
        year: Option<u32>,
    ) -> impl Future<Output = Result<Vec<MovieSummary>, MetadataError>> + Send;

    /// Full details for one film, including its running time.
    fn movie(&self, id: u64) -> impl Future<Output = Result<MovieDetails, MetadataError>> + Send;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesSummary {
    pub id: u64,
    pub name: String,
    pub original_name: Option<String>,
    /// Year the series first aired.
    pub year: Option<u32>,
    pub popularity: f64,
    /// How many people have rated it on TMDB.
    #[serde(default)]
    pub vote_count: u32,
    pub poster_path: Option<String>,
    pub original_language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonSummary {
    /// 0 is the "Specials" season.
    pub number: u32,
    pub episode_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesDetails {
    pub id: u64,
    pub name: String,
    pub year: Option<u32>,
    pub seasons: Vec<SeasonSummary>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub original_name: Option<String>,
    /// Two-letter code of the language the series was made in.
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub popularity: f64,
    #[serde(default)]
    pub vote_count: u32,
    /// The last episode shown so far, as `(season, episode)`: those after it
    /// are listed but haven't aired. None when TMDB doesn't say.
    #[serde(default)]
    pub last_aired: Option<(u32, u32)>,
}

impl SeriesDetails {
    /// The same series as a search would have listed it.
    pub fn summary(&self) -> SeriesSummary {
        SeriesSummary {
            id: self.id,
            name: self.name.clone(),
            original_name: self.original_name.clone(),
            year: self.year,
            popularity: self.popularity,
            vote_count: self.vote_count,
            poster_path: self.poster_path.clone(),
            original_language: self.original_language.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode {
    pub number: u32,
    pub name: Option<String>,
    /// Running time in minutes, when TMDB knows it.
    pub runtime_mins: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Season {
    pub number: u32,
    /// In broadcast order.
    pub episodes: Vec<Episode>,
}

/// A source of TV series metadata.
pub trait TvMetadata: Send + Sync {
    fn search_tv(
        &self,
        query: &str,
    ) -> impl Future<Output = Result<Vec<SeriesSummary>, MetadataError>> + Send;

    /// A series with its list of seasons.
    fn series(&self, id: u64) -> impl Future<Output = Result<SeriesDetails, MetadataError>> + Send;

    /// One season's episodes.
    fn season(
        &self,
        series_id: u64,
        season: u32,
    ) -> impl Future<Output = Result<Season, MetadataError>> + Send;
}

#[derive(Clone)]
enum Credential {
    /// A v4 "API Read Access Token", sent as a bearer token.
    Bearer(String),
    /// A v3 "API Key", sent as a query parameter.
    ApiKey(String),
}

/// TMDB client. Accepts either kind of credential TMDB issues.
#[derive(Clone)]
pub struct Tmdb {
    http: reqwest::Client,
    base_url: String,
    credential: Credential,
    language: String,
}

impl Tmdb {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.themoviedb.org/3";

    /// `credential` is a TMDB v3 API key or v4 read access token. `language`
    /// is an IETF tag such as `en-GB`, used for titles.
    pub fn new(credential: &str, language: &str) -> Result<Self, MetadataError> {
        let credential = clean_credential(credential);
        let credential = credential.as_str();
        if credential.is_empty() {
            return Err(MetadataError::NotConfigured);
        }
        // v4 tokens are JWTs (three dot-separated parts); v3 keys are 32 hex digits.
        let credential = if credential.contains('.') {
            Credential::Bearer(credential.to_owned())
        } else {
            Credential::ApiKey(credential.to_owned())
        };
        let http = reqwest::Client::builder()
            .user_agent(concat!("rox-the-ripper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| MetadataError::Network(e.to_string()))?;
        Ok(Self {
            http,
            base_url: Self::DEFAULT_BASE_URL.to_owned(),
            credential,
            language: language.to_owned(),
        })
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<T, MetadataError> {
        let mut request = self
            .http
            .get(format!("{}{path}", self.base_url))
            .query(&[("language", self.language.as_str())])
            .query(params);
        request = match &self.credential {
            Credential::Bearer(token) => request.bearer_auth(token),
            Credential::ApiKey(key) => request.query(&[("api_key", key.as_str())]),
        };

        let response = request
            .send()
            .await
            // The error text can include the URL; never let the key leak into logs.
            .map_err(|e| MetadataError::Network(e.without_url().to_string()))?;
        match response.status().as_u16() {
            200..=299 => response
                .json()
                .await
                .map_err(|e| MetadataError::Decode(e.without_url().to_string())),
            401 | 403 => Err(MetadataError::Unauthorized),
            429 => Err(MetadataError::RateLimited),
            code => Err(MetadataError::Http(code)),
        }
    }
}

impl Metadata for Tmdb {
    async fn search_movies(
        &self,
        query: &str,
        year: Option<u32>,
    ) -> Result<Vec<MovieSummary>, MetadataError> {
        let mut params = vec![
            ("query", query.to_owned()),
            ("include_adult", "false".to_owned()),
        ];
        if let Some(year) = year {
            params.push(("year", year.to_string()));
        }
        let page: SearchPage<MovieDto> = self.get("/search/movie", &params).await?;
        Ok(page.results.into_iter().map(MovieSummary::from).collect())
    }

    async fn movie(&self, id: u64) -> Result<MovieDetails, MetadataError> {
        let dto: MovieDto = self.get(&format!("/movie/{id}"), &[]).await?;
        Ok(MovieDetails::from(dto))
    }
}

impl TvMetadata for Tmdb {
    async fn search_tv(&self, query: &str) -> Result<Vec<SeriesSummary>, MetadataError> {
        let params = [
            ("query", query.to_owned()),
            ("include_adult", "false".to_owned()),
        ];
        let page: SearchPage<SeriesDto> = self.get("/search/tv", &params).await?;
        Ok(page.results.into_iter().map(SeriesSummary::from).collect())
    }

    async fn series(&self, id: u64) -> Result<SeriesDetails, MetadataError> {
        let dto: SeriesDto = self.get(&format!("/tv/{id}"), &[]).await?;
        Ok(SeriesDetails::from(dto))
    }

    async fn season(&self, series_id: u64, season: u32) -> Result<Season, MetadataError> {
        let dto: SeasonDto = self
            .get(&format!("/tv/{series_id}/season/{season}"), &[])
            .await?;
        Ok(Season {
            number: dto.season_number.unwrap_or(season),
            episodes: dto
                .episodes
                .into_iter()
                .map(|e| Episode {
                    number: e.episode_number,
                    name: non_empty(e.name),
                    runtime_mins: e.runtime.filter(|r| *r > 0),
                })
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize)]
struct SearchPage<T> {
    #[serde(default = "Vec::new")]
    results: Vec<T>,
}

/// TMDB's film object, as returned by both search and details.
#[derive(Debug, Deserialize)]
struct MovieDto {
    id: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default)]
    original_language: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    popularity: f64,
    #[serde(default)]
    vote_count: u32,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    runtime: Option<u32>,
    #[serde(default)]
    imdb_id: Option<String>,
}

/// Tidy a key as pasted: copies from web pages often bring spaces, line
/// breaks, quotes or the "Bearer " prefix from TMDB's examples with them.
pub fn clean_credential(raw: &str) -> String {
    let mut text: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    // `get` rather than slicing: a pasted non-ASCII character must not crash.
    if text.len() > 6
        && text
            .get(..6)
            .is_some_and(|p| p.eq_ignore_ascii_case("bearer"))
    {
        text = text[6..].to_owned();
    }
    for prefix in ["api_key=", "Authorization:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.to_owned();
        }
    }
    text.trim_matches(['"', '\'', '`', '<', '>']).to_owned()
}

/// TMDB's series object, as returned by both search and details.
#[derive(Debug, Deserialize)]
struct SeriesDto {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    original_name: Option<String>,
    #[serde(default)]
    original_language: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    popularity: f64,
    #[serde(default)]
    vote_count: u32,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    seasons: Vec<SeasonSummaryDto>,
    #[serde(default)]
    overview: Option<String>,
    /// Only in a series' details, not in search results.
    #[serde(default)]
    last_episode_to_air: Option<AiredEpisodeDto>,
}

#[derive(Debug, Deserialize)]
struct AiredEpisodeDto {
    season_number: u32,
    episode_number: u32,
}

#[derive(Debug, Deserialize)]
struct SeasonSummaryDto {
    season_number: u32,
    #[serde(default)]
    episode_count: u32,
}

#[derive(Debug, Deserialize)]
struct SeasonDto {
    #[serde(default)]
    season_number: Option<u32>,
    #[serde(default)]
    episodes: Vec<EpisodeDto>,
}

#[derive(Debug, Deserialize)]
struct EpisodeDto {
    episode_number: u32,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    runtime: Option<u32>,
}

impl From<SeriesDto> for SeriesSummary {
    fn from(dto: SeriesDto) -> Self {
        Self {
            id: dto.id,
            year: year_of(dto.first_air_date.as_deref()),
            name: dto.name,
            original_name: non_empty(dto.original_name),
            popularity: dto.popularity,
            vote_count: dto.vote_count,
            poster_path: non_empty(dto.poster_path),
            original_language: non_empty(dto.original_language),
        }
    }
}

impl From<SeriesDto> for SeriesDetails {
    fn from(dto: SeriesDto) -> Self {
        Self {
            id: dto.id,
            year: year_of(dto.first_air_date.as_deref()),
            name: dto.name,
            seasons: dto
                .seasons
                .into_iter()
                .map(|s| SeasonSummary {
                    number: s.season_number,
                    episode_count: s.episode_count,
                })
                .collect(),
            poster_path: non_empty(dto.poster_path),
            overview: non_empty(dto.overview),
            original_name: non_empty(dto.original_name),
            original_language: non_empty(dto.original_language),
            popularity: dto.popularity,
            vote_count: dto.vote_count,
            last_aired: dto
                .last_episode_to_air
                .map(|e| (e.season_number, e.episode_number)),
        }
    }
}

/// Year from a `YYYY-MM-DD` date; TMDB sends an empty string when unknown.
fn year_of(date: Option<&str>) -> Option<u32> {
    date?.get(..4)?.parse().ok().filter(|y| *y > 1800)
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

impl From<MovieDto> for MovieSummary {
    fn from(dto: MovieDto) -> Self {
        Self {
            id: dto.id,
            year: year_of(dto.release_date.as_deref()),
            title: dto.title,
            original_title: non_empty(dto.original_title),
            original_language: non_empty(dto.original_language),
            popularity: dto.popularity,
            vote_count: dto.vote_count,
            poster_path: non_empty(dto.poster_path),
            overview: non_empty(dto.overview),
        }
    }
}

impl From<MovieDto> for MovieDetails {
    fn from(dto: MovieDto) -> Self {
        Self {
            id: dto.id,
            year: year_of(dto.release_date.as_deref()),
            title: dto.title,
            runtime_mins: dto.runtime.filter(|r| *r > 0),
            imdb_id: non_empty(dto.imdb_id),
            poster_path: non_empty(dto.poster_path),
            overview: non_empty(dto.overview),
            original_title: non_empty(dto.original_title),
            original_language: non_empty(dto.original_language),
            popularity: dto.popularity,
            vote_count: dto.vote_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-written to match the field names in TMDB's API reference; not a
    // captured response.
    const SEARCH_JSON: &str = r#"{
        "page": 1,
        "results": [
            {
                "adult": false,
                "id": 634,
                "title": "Bridget Jones's Diary",
                "original_title": "Bridget Jones's Diary",
                "original_language": "en",
                "release_date": "2001-04-13",
                "popularity": 31.5,
                "vote_count": 4321,
                "poster_path": "/poster.jpg",
                "overview": "A chaotic year in the life of a thirty-something.",
                "genre_ids": [35, 10749]
            },
            {
                "id": 9001,
                "title": "Untitled Project",
                "original_title": "",
                "release_date": "",
                "poster_path": null
            }
        ],
        "total_pages": 1,
        "total_results": 2
    }"#;

    #[test]
    fn decodes_search_results() {
        let page: SearchPage<MovieDto> = serde_json::from_str(SEARCH_JSON).unwrap();
        let movies: Vec<MovieSummary> = page.results.into_iter().map(Into::into).collect();
        assert_eq!(movies.len(), 2);
        assert_eq!(movies[0].id, 634);
        assert_eq!(movies[0].title, "Bridget Jones's Diary");
        assert_eq!(movies[0].year, Some(2001));
        assert_eq!(movies[0].original_language.as_deref(), Some("en"));
        assert_eq!(movies[0].vote_count, 4321);
        assert_eq!(movies[1].vote_count, 0);
        assert_eq!(movies[1].original_language, None);
        assert_eq!(movies[0].poster_path.as_deref(), Some("/poster.jpg"));
        // Missing and empty fields become None, not errors.
        assert_eq!(movies[1].year, None);
        assert_eq!(movies[1].original_title, None);
        assert_eq!(movies[1].poster_path, None);
        assert_eq!(movies[1].popularity, 0.0);
    }

    #[test]
    fn decodes_details_and_treats_zero_runtime_as_unknown() {
        let dto: MovieDto = serde_json::from_str(
            r#"{"id": 634, "title": "Bridget Jones's Diary", "release_date": "2001-04-13",
                "runtime": 97, "imdb_id": "tt0243155"}"#,
        )
        .unwrap();
        let details = MovieDetails::from(dto);
        assert_eq!(details.runtime_mins, Some(97));
        assert_eq!(details.imdb_id.as_deref(), Some("tt0243155"));
        assert_eq!(details.year, Some(2001));

        let dto: MovieDto =
            serde_json::from_str(r#"{"id": 1, "title": "X", "runtime": 0}"#).unwrap();
        assert_eq!(MovieDetails::from(dto).runtime_mins, None);
    }

    #[test]
    fn credential_kinds() {
        assert!(matches!(
            Tmdb::new("", "en-GB"),
            Err(MetadataError::NotConfigured)
        ));
        assert!(matches!(
            Tmdb::new("  ", "en-GB"),
            Err(MetadataError::NotConfigured)
        ));
        let v3 = Tmdb::new("0123456789abcdef0123456789abcdef", "en-GB").unwrap();
        assert!(matches!(v3.credential, Credential::ApiKey(_)));
        let v4 = Tmdb::new("aaa.bbb.ccc", "en-GB").unwrap();
        assert!(matches!(v4.credential, Credential::Bearer(_)));
    }

    #[test]
    fn years() {
        assert_eq!(year_of(Some("2001-04-13")), Some(2001));
        assert_eq!(year_of(Some("")), None);
        assert_eq!(year_of(Some("abc")), None);
        assert_eq!(year_of(None), None);
    }

    // Hand-written to match the field names in TMDB's API reference.
    #[test]
    fn decodes_series_search_details_and_season() {
        let page: SearchPage<SeriesDto> = serde_json::from_str(
            r#"{"results": [{"id": 1668, "name": "Friends", "original_name": "Friends",
                "original_language": "en", "first_air_date": "1994-09-22", "popularity": 300.5,
                "poster_path": "/f.jpg"}]}"#,
        )
        .unwrap();
        let series: Vec<SeriesSummary> = page.results.into_iter().map(Into::into).collect();
        assert_eq!(series[0].id, 1668);
        assert_eq!(series[0].name, "Friends");
        assert_eq!(series[0].year, Some(1994));
        assert_eq!(series[0].original_language.as_deref(), Some("en"));

        let dto: SeriesDto = serde_json::from_str(
            r#"{"id": 1668, "name": "Friends", "first_air_date": "1994-09-22",
                "seasons": [{"season_number": 0, "episode_count": 40},
                            {"season_number": 1, "episode_count": 24}],
                "last_episode_to_air": {"id": 85987, "name": "The Last One", "air_date": "2004-05-06",
                                        "episode_number": 18, "season_number": 10}}"#,
        )
        .unwrap();
        let details = SeriesDetails::from(dto);
        assert_eq!(details.last_aired, Some((10, 18)));
        let unaired: SeriesDto =
            serde_json::from_str(r#"{"id": 1, "name": "Soon", "last_episode_to_air": null}"#)
                .unwrap();
        assert_eq!(SeriesDetails::from(unaired).last_aired, None);
        assert_eq!(
            details.seasons,
            [
                SeasonSummary {
                    number: 0,
                    episode_count: 40
                },
                SeasonSummary {
                    number: 1,
                    episode_count: 24
                }
            ]
        );

        let dto: SeasonDto = serde_json::from_str(
            r#"{"season_number": 2, "episodes": [
                {"episode_number": 1, "name": "The One with Ross's New Girlfriend", "runtime": 22},
                {"episode_number": 2, "name": "", "runtime": null},
                {"episode_number": 3, "runtime": 0}]}"#,
        )
        .unwrap();
        assert_eq!(dto.season_number, Some(2));
        assert_eq!(dto.episodes.len(), 3);
        assert_eq!(dto.episodes[0].runtime, Some(22));
        assert_eq!(dto.episodes[1].runtime, None);
    }

    #[test]
    fn pasted_keys_are_tidied() {
        let token = "eyJhbGciOiJIUzI1NiJ9.eyJhdWQiOiJ4In0.abc_DEF-123";
        for pasted in [
            token.to_owned(),
            format!("  {token}\n"),
            format!("Bearer {token}"),
            format!("\"{token}\""),
            "eyJhbGciOiJIUzI1NiJ9.\neyJhdWQiOiJ4In0.\nabc_DEF-123".to_owned(),
        ] {
            assert_eq!(clean_credential(&pasted), token, "{pasted:?}");
        }
        assert_eq!(
            clean_credential("api_key=0123456789abcdef0123456789abcdef"),
            "0123456789abcdef0123456789abcdef"
        );
        assert_eq!(clean_credential("   "), "");
    }

    #[test]
    fn a_pasted_key_with_odd_characters_does_not_crash() {
        assert_eq!(clean_credential("abcdeé123"), "abcdeé123");
    }
}
