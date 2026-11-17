//! Telling other software what happened: a Jellyfin server, so new files
//! show up at once, and a webhook, so a phone or home-automation system
//! hears when a disc is done. Both are off until the user gives an address.

use std::time::Duration;

use serde::Serialize;

use crate::jobs::Notice;

/// Requests that do not answer within this are given up on.
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutboundError {
    #[error("the address must start with http:// or https://")]
    BadAddress,
    #[error("could not reach {0}")]
    Network(String),
    #[error("the server refused the API key")]
    Unauthorized,
    #[error("the server answered with HTTP {0}")]
    Http(u16),
}

fn client() -> Result<reqwest::Client, OutboundError> {
    reqwest::Client::builder()
        .user_agent(concat!("rox-the-ripper/", env!("CARGO_PKG_VERSION")))
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| OutboundError::Network(e.to_string()))
}

/// The address with surrounding space and any trailing slash removed, if it
/// is a web address at all.
fn clean_address(raw: &str) -> Result<String, OutboundError> {
    let address = raw.trim().trim_end_matches('/');
    let lower = address.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
        .ok_or(OutboundError::BadAddress)?;
    if rest.is_empty() || rest.contains(char::is_whitespace) {
        return Err(OutboundError::BadAddress);
    }
    Ok(address.to_owned())
}

fn status(response: &reqwest::Response) -> Result<(), OutboundError> {
    match response.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err(OutboundError::Unauthorized),
        code => Err(OutboundError::Http(code)),
    }
}

/// A Jellyfin server, reached with an API key from its dashboard
/// (Administration → API Keys).
#[derive(Clone)]
pub struct Jellyfin {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
}

impl Jellyfin {
    /// `None` when no server is set up in the settings.
    pub fn from_settings(url: Option<&str>, api_key: Option<&str>) -> Option<Self> {
        Self::new(url?, api_key?).ok()
    }

    pub fn new(url: &str, api_key: &str) -> Result<Self, OutboundError> {
        let api_key = api_key.trim();
        if api_key.is_empty() {
            return Err(OutboundError::Unauthorized);
        }
        Ok(Self {
            http: client()?,
            base_url: clean_address(url)?,
            api_key: api_key.to_owned(),
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base_url))
            .header(
                "Authorization",
                format!(
                    "MediaBrowser Client=\"Rox the Ripper\", Token=\"{}\"",
                    self.api_key
                ),
            )
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, OutboundError> {
        let response = request
            .send()
            .await
            .map_err(|e| OutboundError::Network(e.without_url().to_string()))?;
        status(&response)?;
        Ok(response)
    }

    /// Check the address and key work. Returns the server's name.
    pub async fn check(&self) -> Result<String, OutboundError> {
        #[derive(serde::Deserialize)]
        struct Info {
            #[serde(rename = "ServerName", default)]
            server_name: String,
        }
        let response = self
            .send(self.request(reqwest::Method::GET, "/System/Info"))
            .await?;
        let info: Info = response
            .json()
            .await
            .map_err(|e| OutboundError::Network(e.without_url().to_string()))?;
        Ok(info.server_name)
    }

    /// Ask the server to look through its libraries for new files.
    ///
    /// The whole library is scanned rather than the new paths, because the
    /// server often sees the folders under other names (a network share is
    /// `/Volumes/Media` here and `/media` on the server). Jellyfin's scan only
    /// reads what changed, so this is cheap.
    pub async fn refresh_libraries(&self) -> Result<(), OutboundError> {
        self.send(self.request(reqwest::Method::POST, "/Library/Refresh"))
            .await
            .map(|_| ())
    }
}

/// What a webhook receives: the notification, with the same text under the
/// names chat services look for, so a Discord or Slack webhook address
/// works as it is.
#[derive(Debug, Serialize)]
struct WebhookMessage<'a> {
    app: &'static str,
    /// `done`, `needs_review`, `failed` or `waiting_for_library`.
    kind: &'a crate::jobs::NoticeKind,
    title: &'a str,
    body: &'a str,
    job_id: Option<&'a str>,
    /// Discord's field.
    content: String,
    /// Slack's field.
    text: String,
}

/// Send a notification to a webhook address as JSON.
pub async fn send_webhook(url: &str, notice: &Notice) -> Result<(), OutboundError> {
    let url = clean_address(url)?;
    let line = format!("{}: {}", notice.title, notice.body);
    let message = WebhookMessage {
        app: "Rox the Ripper",
        kind: &notice.kind,
        title: &notice.title,
        body: &notice.body,
        job_id: notice.job_id.as_deref(),
        content: line.clone(),
        text: line,
    };
    let response = client()?
        .post(url)
        .json(&message)
        .send()
        .await
        .map_err(|e| OutboundError::Network(e.without_url().to_string()))?;
    status(&response)
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::jobs::NoticeKind;

    /// Serve one request with `status` and `body`; returns the address and
    /// what the request said.
    async fn serve_once(
        status: u16,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            // Read the head, then as much body as it announces.
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        (address, handle)
    }

    fn notice() -> Notice {
        Notice {
            kind: NoticeKind::Done,
            title: "Filed: Heat (1995)".to_owned(),
            body: "Saved in Movies.".to_owned(),
            job_id: Some("job-1".to_owned()),
        }
    }

    #[test]
    fn addresses_are_checked_and_tidied() {
        assert_eq!(
            clean_address(" http://jelly:8096/ ").unwrap(),
            "http://jelly:8096"
        );
        assert_eq!(
            clean_address("HTTPS://x.example/hook").unwrap(),
            "HTTPS://x.example/hook"
        );
        assert_eq!(clean_address("jelly:8096"), Err(OutboundError::BadAddress));
        assert_eq!(clean_address("http://"), Err(OutboundError::BadAddress));
        assert_eq!(clean_address("ftp://x"), Err(OutboundError::BadAddress));
    }

    #[tokio::test]
    async fn jellyfin_is_asked_to_scan_with_the_key() {
        let (address, request) = serve_once(204, "").await;
        let server = Jellyfin::new(&format!("{address}/"), "secret-key").unwrap();
        server.refresh_libraries().await.unwrap();
        let request = request.await.unwrap();
        assert!(request.starts_with("POST /Library/Refresh "), "{request}");
        assert!(request.contains("Token=\"secret-key\""), "{request}");
    }

    #[tokio::test]
    async fn jellyfin_check_names_the_server() {
        let (address, _) =
            serve_once(200, r#"{"ServerName":"Living Room","Version":"10.10.7"}"#).await;
        let server = Jellyfin::new(&address, "k").unwrap();
        assert_eq!(server.check().await.unwrap(), "Living Room");
    }

    #[tokio::test]
    async fn a_refused_key_is_reported_as_such() {
        let (address, _) = serve_once(401, "").await;
        let server = Jellyfin::new(&address, "wrong").unwrap();
        assert_eq!(
            server.refresh_libraries().await,
            Err(OutboundError::Unauthorized)
        );
    }

    #[test]
    fn no_server_without_both_address_and_key() {
        assert!(Jellyfin::from_settings(Some("http://jelly:8096"), None).is_none());
        assert!(Jellyfin::from_settings(None, Some("k")).is_none());
        assert!(Jellyfin::from_settings(Some("http://jelly:8096"), Some("  ")).is_none());
        assert!(Jellyfin::from_settings(Some("http://jelly:8096"), Some("k")).is_some());
    }

    #[tokio::test]
    async fn webhook_gets_the_notice_as_json() {
        let (address, request) = serve_once(200, "").await;
        send_webhook(&format!("{address}/hook"), &notice())
            .await
            .unwrap();
        let request = request.await.unwrap();
        assert!(request.starts_with("POST /hook "), "{request}");
        let body = &request[request.find("\r\n\r\n").unwrap() + 4..];
        let json: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(json["kind"], "done");
        assert_eq!(json["title"], "Filed: Heat (1995)");
        assert_eq!(json["job_id"], "job-1");
        assert_eq!(json["content"], "Filed: Heat (1995): Saved in Movies.");
        assert_eq!(json["text"], json["content"]);
    }

    #[tokio::test]
    async fn a_failing_webhook_says_how() {
        let (address, _) = serve_once(500, "").await;
        assert_eq!(
            send_webhook(&address, &notice()).await,
            Err(OutboundError::Http(500))
        );
    }
}
