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
        let credential = credential.trim();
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
    poster_path: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    runtime: Option<u32>,
    #[serde(default)]
    imdb_id: Option<String>,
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
    fn empty_results_page_decodes() {
        let page: SearchPage<MovieDto> = serde_json::from_str(r#"{"page": 1}"#).unwrap();
        assert!(page.results.is_empty());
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
}
