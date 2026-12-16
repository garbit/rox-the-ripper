//! OpenSubtitles (<https://www.opensubtitles.com>): published subtitle files
//! for an episode, used to tell which episode a ripped title is by what is
//! said in it (see [`super::dialogue`]).
//!
//! It needs an API key, which each person makes for themselves, and it
//! allows only a handful of downloads a day. So it is only ever asked when a
//! person asks for it, and every file fetched is kept by the caller.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Subtitle files are tens of kilobytes; anything far larger is not one.
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DialogueError {
    #[error("could not reach OpenSubtitles: {0}")]
    Network(String),
    #[error("OpenSubtitles did not accept the API key; check it in Settings")]
    KeyRefused,
    #[error(
        "OpenSubtitles only hands out files to a signed-in account; add your OpenSubtitles username and password in Settings"
    )]
    SignInNeeded,
    #[error("OpenSubtitles did not accept the username and password; check them in Settings")]
    SignInRefused,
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

/// How many more files the service will hand over before its daily count
/// starts again, as it last said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allowance {
    pub remaining: u32,
    /// When the count starts again, in seconds since 1970, if it said.
    pub resets_at: Option<u64>,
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

    /// What the service last said is left of the day's downloads; `None`
    /// until it has said.
    fn allowance(&self) -> Option<Allowance> {
        None
    }

    /// Sign in to the service's account, which also tells the allowance.
    /// Fetching a file signs in by itself; this is to check the account.
    fn sign_in(&self) -> impl Future<Output = Result<(), DialogueError>> + Send {
        std::future::ready(Ok(()))
    }
}

/// OpenSubtitles's REST API, with a person's own API key.
#[derive(Clone)]
pub struct OpenSubtitles {
    http: reqwest::Client,
    base_url: String,
    key: String,
    /// The account's username and password, when files are fetched as it.
    account: Option<(String, String)>,
    /// Proof of having signed in, kept for as long as this client lives.
    token: Arc<tokio::sync::Mutex<Option<String>>>,
    /// The allowance as the service last gave it.
    seen: Arc<Mutex<Option<Allowance>>>,
}

/// Which request a reply answers: a refusal means something different for
/// each.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asking {
    Search,
    SignIn,
    File,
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
            account: None,
            token: Arc::default(),
            seen: Arc::default(),
        })
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Fetch files as this OpenSubtitles account. Most keys are given no
    /// files without one.
    #[must_use]
    pub fn with_account(mut self, username: &str, password: &str) -> Self {
        let username = username.trim();
        if !username.is_empty() && !password.is_empty() {
            self.account = Some((username.to_owned(), password.to_owned()));
        }
        self
    }

    /// Proof of having signed in, signing in first if that is still to do.
    /// `None` without an account.
    async fn token(&self) -> Result<Option<String>, DialogueError> {
        let Some((username, password)) = &self.account else {
            return Ok(None);
        };
        let mut token = self.token.lock().await;
        if token.is_none() {
            let signed: SignedInDto = self
                .reply(
                    self.http
                        .post(format!("{}/login", self.base_url))
                        .json(&serde_json::json!({ "username": username, "password": password })),
                    Asking::SignIn,
                )
                .await?;
            *token = Some(signed.token);
        }
        Ok(token.clone())
    }

    async fn reply<T: serde::de::DeserializeOwned>(
        &self,
        request: reqwest::RequestBuilder,
        asking: Asking,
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
            401 | 403 => {
                let told: Option<RefusalDto> = response.json().await.ok();
                let wants_token = told
                    .and_then(|t| t.message)
                    .is_some_and(|m| m.to_lowercase().contains("token"));
                Err(match asking {
                    Asking::SignIn => DialogueError::SignInRefused,
                    Asking::File if wants_token && self.account.is_none() => {
                        DialogueError::SignInNeeded
                    }
                    Asking::File if wants_token => DialogueError::SignInRefused,
                    _ => DialogueError::KeyRefused,
                })
            }
            // "Not acceptable": the day's downloads are spent.
            406 => {
                let told: Option<DownloadDto> = response.json().await.ok();
                self.note(&DownloadDto {
                    remaining: Some(0),
                    ..told.clone().unwrap_or_default()
                });
                Err(DialogueError::Spent(told.and_then(|t| t.reset_time)))
            }
            code => Err(DialogueError::Http(code)),
        }
    }
}

impl OpenSubtitles {
    fn note(&self, told: &DownloadDto) {
        if let Some(remaining) = told.remaining {
            let allowance = Allowance {
                // It counts below zero once the day's are spent.
                remaining: u32::try_from(remaining).unwrap_or(0),
                resets_at: told.reset_time_utc.as_deref().and_then(utc_secs),
            };
            *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(allowance);
        }
    }
}

/// Seconds since 1970 for a time written `2026-12-16T13:03:16.000Z`.
fn utc_secs(written: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| written.get(range)?.parse::<u64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 {
        return None;
    }
    // Days from 1970 to the date, counting years from March so the leap
    // day falls at the end.
    let year = if month <= 2 { year - 1 } else { year };
    let era_year = year % 400;
    let year_day = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let era_day = era_year * 365 + era_year / 4 - era_year / 100 + year_day;
    let days = (year / 400) * 146_097 + era_day;
    let days = days.checked_sub(719_468)?;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

impl DialogueSource for OpenSubtitles {
    fn allowance(&self) -> Option<Allowance> {
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn sign_in(&self) -> Result<(), DialogueError> {
        let Some(token) = self.token().await? else {
            return Err(DialogueError::SignInNeeded);
        };
        // The account's own page says what is left of the day's downloads.
        let told: Result<AccountDto, _> = self
            .reply(
                self.http
                    .get(format!("{}/infos/user", self.base_url))
                    .bearer_auth(token),
                Asking::Search,
            )
            .await;
        if let Ok(told) = told {
            self.note(&DownloadDto {
                remaining: told.data.remaining_downloads,
                ..DownloadDto::default()
            });
        }
        Ok(())
    }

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
                Asking::Search,
            )
            .await?;
        let Some(file_id) = best_file(&found) else {
            return Ok(None);
        };
        let mut request = self
            .http
            .post(format!("{}/download", self.base_url))
            .json(&serde_json::json!({ "file_id": file_id, "sub_format": "srt" }));
        if let Some(token) = self.token().await? {
            request = request.bearer_auth(token);
        }
        let download: DownloadDto = self.reply(request, Asking::File).await?;
        self.note(&download);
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
struct RefusalDto {
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize)]
struct SignedInDto {
    token: String,
}

#[derive(Debug, Deserialize)]
struct AccountDto {
    data: AccountDataDto,
}

#[derive(Debug, Deserialize)]
struct AccountDataDto {
    #[serde(default)]
    remaining_downloads: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct DownloadDto {
    #[serde(default)]
    link: Option<String>,
    /// Downloads left today after this one.
    #[serde(default)]
    remaining: Option<i64>,
    /// "23 hours and 12 minutes".
    #[serde(default)]
    reset_time: Option<String>,
    #[serde(default)]
    reset_time_utc: Option<String>,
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
    fn the_time_the_count_starts_again_is_read() {
        assert_eq!(utc_secs("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(utc_secs("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(utc_secs("2026-12-16T13:03:16.000Z"), Some(1_797_426_196));
        assert_eq!(utc_secs("tomorrow"), None);
        let told: DownloadDto = serde_json::from_str(
            r#"{"link":"https://example.org/x.srt","requests":3,"remaining":2,
                "reset_time":"23 hours and 57 minutes","reset_time_utc":"2026-12-17T09:00:00.000Z"}"#,
        )
        .unwrap();
        let client = OpenSubtitles::new("key").unwrap();
        assert_eq!(client.allowance(), None);
        client.note(&told);
        assert_eq!(
            client.allowance(),
            Some(Allowance {
                remaining: 2,
                resets_at: Some(1_797_498_000)
            })
        );
    }

    #[test]
    fn a_spent_allowance_says_when_it_comes_back() {
        let told = DialogueError::Spent(Some("3 hours and 12 minutes".to_owned())).to_string();
        assert!(told.contains("in 3 hours and 12 minutes"), "{told}");
        assert!(DialogueError::Spent(None).to_string().contains("tomorrow"));
    }
}
