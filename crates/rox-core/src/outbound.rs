//! Telling other software what happened: a Jellyfin or Plex server, so new
//! files show up at once, and a webhook, so a phone or home-automation
//! system hears when a disc is done. Each is off until the user sets it up.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::jobs::Notice;
use crate::settings::Settings;

/// Requests that do not answer within this are given up on.
const TIMEOUT: Duration = Duration::from_secs(15);
/// How long each of a Plex server's addresses gets to answer while looking
/// for one that works. Most of a server's addresses are unreachable from
/// any one place, so this is kept short.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
/// Where Plex accounts sign in and list their servers.
const PLEX_TV: &str = "https://plex.tv";
/// The name Plex shows for this app in the account's list of devices.
const PLEX_PRODUCT: &str = "RoxTheRipper";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OutboundError {
    #[error("the address must start with http:// or https://")]
    BadAddress,
    #[error("could not reach {0}")]
    Network(String),
    #[error("the server refused the key")]
    Unauthorized,
    #[error("the sign-in was not finished in time")]
    SignInExpired,
    #[error("the answer was not what was expected: {0}")]
    BadAnswer(String),
    #[error("the server answered with HTTP {0}")]
    Http(u16),
}

fn client() -> Result<reqwest::Client, OutboundError> {
    client_with(TIMEOUT)
}

fn client_with(timeout: Duration) -> Result<reqwest::Client, OutboundError> {
    reqwest::Client::builder()
        .user_agent(concat!("rox-the-ripper/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .build()
        .map_err(|e| OutboundError::Network(e.to_string()))
}

fn network(error: reqwest::Error) -> OutboundError {
    OutboundError::Network(error.without_url().to_string())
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
                    "MediaBrowser Client=\"RoxTheRipper\", Token=\"{}\"",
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

/// A Plex Media Server, reached with the access token that signing in with
/// Plex gives for it.
#[derive(Clone)]
pub struct Plex {
    http: reqwest::Client,
    base_url: String,
    token: String,
}

impl Plex {
    /// `None` when no server is set up in the settings.
    pub fn from_settings(url: Option<&str>, token: Option<&str>) -> Option<Self> {
        Self::new(url?, token?).ok()
    }

    pub fn new(url: &str, token: &str) -> Result<Self, OutboundError> {
        Self::with_timeout(url, token, TIMEOUT)
    }

    fn with_timeout(url: &str, token: &str, timeout: Duration) -> Result<Self, OutboundError> {
        let token = token.trim();
        if token.is_empty() {
            return Err(OutboundError::Unauthorized);
        }
        Ok(Self {
            http: client_with(timeout)?,
            base_url: clean_address(url)?,
            token: token.to_owned(),
        })
    }

    async fn get(&self, path: &str) -> Result<reqwest::Response, OutboundError> {
        let response = self
            .http
            .get(format!("{}{path}", self.base_url))
            .header("X-Plex-Token", &self.token)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(network)?;
        status(&response)?;
        Ok(response)
    }

    /// Check the address and token work. Returns the server's name.
    pub async fn check(&self) -> Result<String, OutboundError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(rename = "MediaContainer")]
            container: Container,
        }
        #[derive(Deserialize)]
        struct Container {
            #[serde(rename = "friendlyName", default)]
            friendly_name: String,
        }
        let answer: Answer = self.get("/").await?.json().await.map_err(network)?;
        Ok(answer.container.friendly_name)
    }

    /// Ask the server to look through all its libraries for new files.
    ///
    /// Every library is scanned rather than the new paths, for the same
    /// reason as with Jellyfin: the server often sees the folders under
    /// other names. Plex's scan only reads folders that changed.
    pub async fn refresh_libraries(&self) -> Result<(), OutboundError> {
        self.get("/library/sections/all/refresh").await.map(|_| ())
    }
}

/// A sign-in with Plex that has been started: `code` goes to the browser,
/// and `id` is asked about until the user has finished there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlexPin {
    pub id: u64,
    pub code: String,
}

/// One of the account's own Plex servers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlexServer {
    pub name: String,
    /// The token for this server, which differs from the account's.
    pub token: String,
    /// Addresses it may answer on, the likeliest first. Which of them work
    /// depends on where this computer is; see [`PlexServer::reachable`].
    pub addresses: Vec<String>,
}

impl PlexServer {
    /// The first of the server's addresses that answers and accepts its
    /// token, with the name the server gives itself.
    pub async fn reachable(&self) -> Option<(String, String)> {
        for address in &self.addresses {
            let Ok(server) = Plex::with_timeout(address, &self.token, PROBE_TIMEOUT) else {
                continue;
            };
            if let Ok(name) = server.check().await {
                return Some((address.clone(), name));
            }
        }
        None
    }
}

/// A new name for this copy of the app to give Plex: random, so no two
/// copies share one, and kept in the settings from then on.
pub fn new_plex_client_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    // The standard library seeds each `RandomState` from the system's
    // random source, which is all the randomness this needs.
    let part = || {
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    };
    format!("rox-{:016x}{:016x}", part(), part())
}

/// Signing in with Plex, the way Plex asks apps to: the app is given a
/// code, the user approves it on plex.tv in their browser, and the app then
/// collects a token. The password never passes through this app.
#[derive(Clone)]
pub struct PlexAccount {
    http: reqwest::Client,
    base_url: String,
    client_id: String,
}

impl PlexAccount {
    /// `client_id` is this copy of the app's own name for itself, from
    /// [`new_plex_client_id`]; the same one must be used throughout.
    pub fn new(client_id: &str) -> Result<Self, OutboundError> {
        Self::at(PLEX_TV, client_id)
    }

    fn at(base_url: &str, client_id: &str) -> Result<Self, OutboundError> {
        Ok(Self {
            http: client()?,
            base_url: clean_address(base_url)?,
            client_id: client_id.trim().to_owned(),
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base_url))
            .header("Accept", "application/json")
            .header("X-Plex-Product", PLEX_PRODUCT)
            .header("X-Plex-Client-Identifier", &self.client_id)
    }

    /// Start a sign-in.
    pub async fn start(&self) -> Result<PlexPin, OutboundError> {
        let response = self
            .request(reqwest::Method::POST, "/api/v2/pins?strong=true")
            .send()
            .await
            .map_err(network)?;
        status(&response)?;
        response.json().await.map_err(network)
    }

    /// The page to open in the browser for the user to approve the sign-in.
    pub fn sign_in_url(&self, pin: &PlexPin) -> String {
        format!(
            "https://app.plex.tv/auth#?clientID={}&code={}&context%5Bdevice%5D%5Bproduct%5D={PLEX_PRODUCT}",
            self.client_id, pin.code
        )
    }

    /// Ask whether the user has finished signing in. `None` means not yet;
    /// otherwise the account's token.
    pub async fn poll(&self, pin_id: u64) -> Result<Option<String>, OutboundError> {
        #[derive(Deserialize)]
        struct Answer {
            #[serde(rename = "authToken")]
            auth_token: Option<String>,
        }
        let response = self
            .request(reqwest::Method::GET, &format!("/api/v2/pins/{pin_id}"))
            .send()
            .await
            .map_err(network)?;
        // Plex forgets a code that was not used within a few minutes.
        if response.status().as_u16() == 404 {
            return Err(OutboundError::SignInExpired);
        }
        status(&response)?;
        let answer: Answer = response.json().await.map_err(network)?;
        Ok(answer.auth_token.filter(|token| !token.is_empty()))
    }

    /// The Plex servers the account owns. Servers only shared with the
    /// account are left out, as they do not let it start a scan.
    pub async fn servers(&self, account_token: &str) -> Result<Vec<PlexServer>, OutboundError> {
        #[derive(Deserialize)]
        struct Resource {
            #[serde(default)]
            name: String,
            #[serde(default)]
            provides: String,
            #[serde(default)]
            owned: bool,
            #[serde(rename = "accessToken")]
            access_token: Option<String>,
            #[serde(default)]
            connections: Vec<Connection>,
        }
        #[derive(Deserialize)]
        struct Connection {
            #[serde(default)]
            uri: String,
            #[serde(default)]
            address: String,
            #[serde(default)]
            port: u16,
            #[serde(default)]
            local: bool,
            #[serde(default)]
            relay: bool,
        }
        let response = self
            .request(reqwest::Method::GET, "/api/v2/resources?includeHttps=1")
            .header("X-Plex-Token", account_token)
            .send()
            .await
            .map_err(network)?;
        status(&response)?;
        let resources: Vec<Resource> = response
            .json()
            .await
            .map_err(|e| OutboundError::BadAnswer(e.without_url().to_string()))?;
        Ok(resources
            .into_iter()
            .filter(|r| r.owned && r.provides.split(',').any(|p| p.trim() == "server"))
            .filter_map(|r| {
                let token = r.access_token.filter(|t| !t.is_empty())?;
                // On the same network first; Plex's relay, which is slow
                // and limited, last.
                let mut connections = r.connections;
                connections.sort_by_key(|c| (c.relay, !c.local));
                let mut addresses = Vec::new();
                for c in &connections {
                    if !c.uri.is_empty() {
                        addresses.push(c.uri.clone());
                    }
                    // A server that does not insist on secure connections
                    // also answers plainly, which works when its secure
                    // name cannot be looked up (some routers block that).
                    if c.local && !c.address.is_empty() && c.port != 0 {
                        addresses.push(format!("http://{}:{}", c.address, c.port));
                    }
                }
                addresses.dedup();
                Some(PlexServer {
                    name: r.name,
                    token,
                    addresses,
                })
            })
            .collect())
    }
}

/// Ask every media server set up in the settings to look for new files.
/// Gives each one asked, by name, with how it went.
pub async fn refresh_media_servers(
    settings: &Settings,
) -> Vec<(&'static str, Result<(), OutboundError>)> {
    let mut asked = Vec::new();
    if let Some(server) = Jellyfin::from_settings(
        settings.jellyfin_url.as_deref(),
        settings.jellyfin_api_key.as_deref(),
    ) {
        asked.push(("Jellyfin", server.refresh_libraries().await));
    }
    if let Some(server) =
        Plex::from_settings(settings.plex_url.as_deref(), settings.plex_token.as_deref())
    {
        asked.push(("Plex", server.refresh_libraries().await));
    }
    asked
}

/// After files in the library have moved, ask every media server set up in
/// `settings` to look again, in the background: nothing waits for them, and
/// a server that cannot be reached is only logged. Gives the task when one
/// was started, which needs a Tokio runtime to be running.
pub fn refresh_media_servers_soon(settings: &Settings) -> Option<tokio::task::JoinHandle<()>> {
    if !has_media_server(settings) {
        return None;
    }
    let runtime = tokio::runtime::Handle::try_current().ok()?;
    let settings = settings.clone();
    Some(runtime.spawn(async move {
        for (server, result) in refresh_media_servers(&settings).await {
            if let Err(error) = result {
                eprintln!("rox: {server}: {error}");
            }
        }
    }))
}

/// True when the settings name a media server to tell about new files.
pub fn has_media_server(settings: &Settings) -> bool {
    let set = |a: &Option<String>, b: &Option<String>| {
        [a, b]
            .iter()
            .all(|v| v.as_deref().is_some_and(|v| !v.trim().is_empty()))
    };
    set(&settings.jellyfin_url, &settings.jellyfin_api_key)
        || set(&settings.plex_url, &settings.plex_token)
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
        app: "RoxTheRipper",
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
pub(crate) mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::jobs::NoticeKind;

    /// Serve one request with `status` and `body`; returns the address and
    /// what the request said.
    pub(crate) async fn serve_once(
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
    async fn plex_is_asked_to_scan_with_the_token() {
        let (address, request) = serve_once(200, "").await;
        let server = Plex::new(&format!("{address}/"), " server-token ").unwrap();
        server.refresh_libraries().await.unwrap();
        let request = request.await.unwrap().to_lowercase();
        assert!(
            request.starts_with("get /library/sections/all/refresh "),
            "{request}"
        );
        assert!(request.contains("x-plex-token: server-token"), "{request}");
    }

    #[tokio::test]
    async fn plex_check_names_the_server_and_a_refused_token_is_reported() {
        let (address, _) = serve_once(
            200,
            r#"{"MediaContainer":{"size":25,"friendlyName":"Attic","version":"1.41"}}"#,
        )
        .await;
        assert_eq!(
            Plex::new(&address, "t").unwrap().check().await.unwrap(),
            "Attic"
        );
        let (address, _) = serve_once(401, "").await;
        assert_eq!(
            Plex::new(&address, "t").unwrap().check().await,
            Err(OutboundError::Unauthorized)
        );
        assert!(Plex::from_settings(Some("http://plex:32400"), Some(" ")).is_none());
        assert!(Plex::from_settings(Some("plex:32400"), Some("t")).is_none());
    }

    #[tokio::test]
    async fn plex_sign_in_starts_with_a_code_for_the_browser() {
        let (address, request) = serve_once(
            201,
            r#"{"id":1234,"code":"abcd1234","product":"RoxTheRipper","trusted":false,"authToken":null}"#,
        )
        .await;
        let account = PlexAccount::at(&address, "rox-test").unwrap();
        let pin = account.start().await.unwrap();
        assert_eq!(
            pin,
            PlexPin {
                id: 1234,
                code: "abcd1234".into()
            }
        );
        let request = request.await.unwrap().to_lowercase();
        assert!(
            request.starts_with("post /api/v2/pins?strong=true "),
            "{request}"
        );
        assert!(
            request.contains("x-plex-client-identifier: rox-test"),
            "{request}"
        );
        assert!(
            request.contains("x-plex-product: roxtheripper"),
            "{request}"
        );
        assert_eq!(
            account.sign_in_url(&pin),
            "https://app.plex.tv/auth#?clientID=rox-test&code=abcd1234&context%5Bdevice%5D%5Bproduct%5D=RoxTheRipper"
        );
    }

    #[tokio::test]
    async fn plex_sign_in_waits_until_the_user_has_approved() {
        let (address, request) = serve_once(200, r#"{"id":7,"authToken":null}"#).await;
        let account = PlexAccount::at(&address, "rox-test").unwrap();
        assert_eq!(account.poll(7).await, Ok(None));
        assert!(request.await.unwrap().starts_with("GET /api/v2/pins/7 "),);

        let (address, _) = serve_once(200, r#"{"id":7,"authToken":"account-token"}"#).await;
        let account = PlexAccount::at(&address, "rox-test").unwrap();
        assert_eq!(account.poll(7).await, Ok(Some("account-token".into())));

        let (address, _) = serve_once(404, r#"{"errors":[{"code":1020}]}"#).await;
        let account = PlexAccount::at(&address, "rox-test").unwrap();
        assert_eq!(account.poll(7).await, Err(OutboundError::SignInExpired));
    }

    #[tokio::test]
    async fn plex_lists_the_accounts_own_servers_nearest_address_first() {
        let body = r#"[
          {"name":"Attic","provides":"server","owned":true,"accessToken":"attic-token",
           "connections":[
             {"protocol":"https","address":"203.0.113.9","port":32400,
              "uri":"https://203-0-113-9.abc.plex.direct:32400","local":false,"relay":false},
             {"protocol":"https","address":"relay.example","port":443,
              "uri":"https://relay.example:443","local":false,"relay":true},
             {"protocol":"https","address":"192.168.1.10","port":32400,
              "uri":"https://192-168-1-10.abc.plex.direct:32400","local":true,"relay":false}]},
          {"name":"A friend's","provides":"server","owned":false,"accessToken":"shared",
           "connections":[]},
          {"name":"Living room TV","provides":"client,player","owned":true,
           "accessToken":"tv","connections":[]}
        ]"#;
        let (address, request) = serve_once(200, body).await;
        let account = PlexAccount::at(&address, "rox-test").unwrap();
        let servers = account.servers("account-token").await.unwrap();
        assert_eq!(
            servers,
            vec![PlexServer {
                name: "Attic".into(),
                token: "attic-token".into(),
                addresses: vec![
                    "https://192-168-1-10.abc.plex.direct:32400".into(),
                    "http://192.168.1.10:32400".into(),
                    "https://203-0-113-9.abc.plex.direct:32400".into(),
                    "https://relay.example:443".into(),
                ],
            }]
        );
        let request = request.await.unwrap().to_lowercase();
        assert!(
            request.starts_with("get /api/v2/resources?includehttps=1 "),
            "{request}"
        );
        assert!(request.contains("x-plex-token: account-token"), "{request}");
    }

    #[tokio::test]
    async fn the_first_plex_address_that_answers_is_the_one_used() {
        let (address, _) = serve_once(200, r#"{"MediaContainer":{"friendlyName":"Attic"}}"#).await;
        let server = PlexServer {
            name: "Attic".into(),
            token: "t".into(),
            // Nothing listens on the first; the second is not an address.
            addresses: vec![
                "http://127.0.0.1:9".into(),
                "nonsense".into(),
                address.clone(),
            ],
        };
        assert_eq!(server.reachable().await, Some((address, "Attic".into())));
        let nowhere = PlexServer {
            addresses: vec!["http://127.0.0.1:9".into()],
            ..server
        };
        assert_eq!(nowhere.reachable().await, None);
    }

    #[test]
    fn plex_client_ids_differ() {
        let (a, b) = (new_plex_client_id(), new_plex_client_id());
        assert_ne!(a, b);
        assert_eq!(a.len(), "rox-".len() + 32);
    }

    #[tokio::test]
    async fn every_server_in_the_settings_is_asked_to_scan() {
        let mut settings = Settings::default();
        assert!(!has_media_server(&settings));
        assert!(refresh_media_servers(&settings).await.is_empty());

        let (jellyfin, jellyfin_request) = serve_once(204, "").await;
        let (plex, plex_request) = serve_once(401, "").await;
        settings.jellyfin_url = Some(jellyfin);
        settings.jellyfin_api_key = Some("k".into());
        settings.plex_url = Some(plex);
        settings.plex_token = Some("t".into());
        assert!(has_media_server(&settings));
        assert_eq!(
            refresh_media_servers(&settings).await,
            vec![
                ("Jellyfin", Ok(())),
                ("Plex", Err(OutboundError::Unauthorized))
            ]
        );
        assert!(
            jellyfin_request
                .await
                .unwrap()
                .starts_with("POST /Library/Refresh ")
        );
        assert!(
            plex_request
                .await
                .unwrap()
                .starts_with("GET /library/sections/all/refresh ")
        );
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
