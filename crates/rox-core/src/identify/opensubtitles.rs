//! OpenSubtitles (<https://www.opensubtitles.com>): published subtitle files
//! for an episode, used to tell which episode a ripped title is by what is
//! said in it (see [`super::dialogue`]).
//!
//! It needs an API key, which each person makes for themselves, and it
//! allows only a handful of downloads a day. So it is only ever asked when a
//! person asks for it, and every file fetched is kept by the caller.

use std::future::Future;
use std::time::Duration;

use serde::Deserialize;

/// Subtitle files are tens of kilobytes; anything far larger is not one.
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DialogueError {
    #[error("could not reach OpenSubtitles: {0}")]
    Network(String),
    #[error("OpenSubtitles did not accept the API key; check it in Settings")]
    KeyRefused,
    /// The day's downloads are used up. Holds when more are allowed, as
    /// OpenSubtitles words it, when it says.
    #[error("{}", spent(.0.as_deref()))]
    Spent(Option<String>),
    #[error("OpenSubtitles returned HTTP {0}")]
    Http(u16),
    #[error("could not read OpenSubtitles's reply: {0}")]
    Decode(String),
}

fn spent(resets: Option<&str>) -> String {
    let when = match resets {
        Some(resets) => format!("more are allowed in {resets}"),
        None => "more are allowed tomorrow".to_owned(),
    };
    format!(
        "OpenSubtitles's downloads for today are used up; {when}. What was fetched is kept, so trying again carries on from here"
    )
}

/// A source of published episode subtitles. Implemented by
/// [`OpenSubtitles`]; faked in tests.
pub trait DialogueSource: Send + Sync {
    /// A subtitle file (SubRip text) for one episode of a series, by the
    /// series's TMDB id, or `None` if there is none in `language` (a tag
    /// such as `en-GB`).
    fn episode(
        &self,
        series_tmdb: u64,
        season: u32,
        episode: u32,
        language: &str,
    ) -> impl Future<Output = Result<Option<String>, DialogueError>> + Send;
}

/// OpenSubtitles's REST API, with a person's own API key.
#[derive(Clone)]
pub struct OpenSubtitles {
    http: reqwest::Client,
    base_url: String,
    key: String,
}

impl OpenSubtitles {
    pub const DEFAULT_BASE_URL: &'static str = "https://api.opensubtitles.com/api/v1";
    /// Where a person makes an API key.
    pub const KEY_URL: &'static str = "https://www.opensubtitles.com/consumers";

    pub fn new(key: &str) -> Result<Self, DialogueError> {
        let http = reqwest::Client::builder()
            // OpenSubtitles turns away requests without "<app> v<version>".
            .user_agent(concat!("rox-the-ripper v", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| DialogueError::Network(e.to_string()))?;
        Ok(Self {
            http,
            base_url: Self::DEFAULT_BASE_URL.to_owned(),
            key: key.trim().to_owned(),
        })
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    async fn reply<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<T, DialogueError> {
        let response = request
            .header("Api-Key", &self.key)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| DialogueError::Network(e.without_url().to_string()))?;
        match response.status().as_u16() {
            200..=299 => response
                .json()
                .await
                .map_err(|e| DialogueError::Decode(e.without_url().to_string())),
            401 | 403 => Err(DialogueError::KeyRefused),
            // "Not acceptable": the day's downloads are spent.
            406 => {
                let told: Option<DownloadDto> = response.json().await.ok();
                Err(DialogueError::Spent(told.and_then(|t| t.reset_time)))
            }
            code => Err(DialogueError::Http(code)),
        }
    }
}

impl DialogueSource for OpenSubtitles {
    async fn episode(
        &self,
        series_tmdb: u64,
        season: u32,
        episode: u32,
        language: &str,
    ) -> Result<Option<String>, DialogueError> {
        // In alphabetical order, or the request is answered with a redirect.
        let found: SearchDto = self
            .reply(
                self.http
                    .get(format!("{}/subtitles", self.base_url))
                    .query(&[
                        ("episode_number", episode.to_string()),
                        ("languages", short_language(language)),
                        ("order_by", "download_count".to_owned()),
                        ("parent_tmdb_id", series_tmdb.to_string()),
                        ("season_number", season.to_string()),
                    ]),
            )
            .await?;
        let Some(file_id) = best_file(&found) else {
            return Ok(None);
        };
        let download: DownloadDto = self
            .reply(
                self.http
                    .post(format!("{}/download", self.base_url))
                    .json(&serde_json::json!({ "file_id": file_id, "sub_format": "srt" })),
            )
            .await?;
        let Some(link) = download.link else {
            return Err(DialogueError::Decode("no link to the file".to_owned()));
        };
        let network = |e: reqwest::Error| DialogueError::Network(e.without_url().to_string());
        let response = self.http.get(link).send().await.map_err(network)?;
        if !response.status().is_success() {
            return Err(DialogueError::Http(response.status().as_u16()));
        }
        let bytes = response.bytes().await.map_err(network)?;
        if bytes.len() > MAX_FILE_BYTES {
            return Err(DialogueError::Decode("the file is too large".to_owned()));
        }
        // Old files are not always UTF-8; a few odd letters do no harm.
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }
}

/// `en` for `en-GB`: OpenSubtitles names most languages by two letters.
fn short_language(language: &str) -> String {
    let lower = language.trim().to_lowercase();
    match lower.as_str() {
        // The ones it tells apart by country.
        "pt-br" | "pt-pt" | "zh-cn" | "zh-tw" => lower,
        _ => lower
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

/// The most downloaded file a person wrote: a machine's translation shares
/// too few words with what is said on the disc.
fn best_file(found: &SearchDto) -> Option<u64> {
    found
        .data
        .iter()
        .filter(|s| !s.attributes.ai_translated && !s.attributes.machine_translated)
        .filter_map(|s| {
            Some((
                s.attributes.download_count,
                s.attributes.files.first()?.file_id,
            ))
        })
        .max_by_key(|(downloads, _)| *downloads)
        .map(|(_, file_id)| file_id)
}

#[derive(Debug, Deserialize)]
struct SearchDto {
    #[serde(default)]
    data: Vec<SubtitleDto>,
}

#[derive(Debug, Deserialize)]
struct SubtitleDto {
    attributes: AttributesDto,
}

#[derive(Debug, Deserialize)]
struct AttributesDto {
    #[serde(default)]
    download_count: u64,
    #[serde(default)]
    ai_translated: bool,
    #[serde(default)]
    machine_translated: bool,
    #[serde(default)]
    files: Vec<FileDto>,
}

#[derive(Debug, Deserialize)]
struct FileDto {
    file_id: u64,
}

#[derive(Debug, Deserialize)]
struct DownloadDto {
    #[serde(default)]
    link: Option<String>,
    #[serde(default)]
    reset_time: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_downloaded_file_a_person_wrote_is_chosen() {
        let found: SearchDto = serde_json::from_str(
            r#"{"total_count":3,"data":[
                {"id":"1","type":"subtitle","attributes":{"download_count":900,
                    "ai_translated":true,"files":[{"file_id":11,"file_name":"a.srt"}]}},
                {"id":"2","type":"subtitle","attributes":{"download_count":40,
                    "machine_translated":false,"files":[{"file_id":22}]}},
                {"id":"3","type":"subtitle","attributes":{"download_count":700,"files":[]}},
                {"id":"4","type":"subtitle","attributes":{"download_count":310,
                    "files":[{"file_id":44},{"file_id":45}]}}
            ]}"#,
        )
        .unwrap();
        assert_eq!(best_file(&found), Some(44));
        let none: SearchDto = serde_json::from_str(r#"{"data":[]}"#).unwrap();
        assert_eq!(best_file(&none), None);
    }

    #[test]
    fn languages_are_named_as_opensubtitles_names_them() {
        assert_eq!(short_language("en-GB"), "en");
        assert_eq!(short_language("fr"), "fr");
        assert_eq!(short_language("pt-BR"), "pt-br");
    }

    #[test]
    fn a_spent_allowance_says_when_it_comes_back() {
        let told = DialogueError::Spent(Some("3 hours and 12 minutes".to_owned())).to_string();
        assert!(told.contains("in 3 hours and 12 minutes"), "{told}");
        assert!(DialogueError::Spent(None).to_string().contains("tomorrow"));
    }
}
