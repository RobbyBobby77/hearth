use crate::collections::{self, CollectionRevision, CollectionSearch};
use crate::error::{NexusError, message_from_body};
use crate::nxm::NxmKey;
use crate::oauth::{self, OAuthTokens};
use crate::types::{DownloadLink, FileInfo, GameInfo, Md5Match, ModInfo, RateLimits, User};
use crate::updates::{ModFiles, RecentUpdate, UpdatePeriod};
use reqwest::StatusCode;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Production Nexus Mods REST API, version 1.
pub const NEXUS_API_BASE: &str = "https://api.nexusmods.com/v1";

/// Async client for the Nexus Mods API.
///
/// REST calls use version 1 (`/v1`). Collection calls use GraphQL at
/// `/v2/graphql` on the same host. An API key is sent as `apikey`. An OAuth
/// login is sent as `Authorization: Bearer`, never both. Also sends
/// `Application-Name`, `Application-Version`, and `User-Agent: Hearth/<version>`.
/// It never identifies itself as Vortex. A 401 on an OAuth client refreshes
/// the access token once and retries the request. Rate-limit headers on REST
/// and GraphQL responses update [`NexusClient::rate_limits`].
#[derive(Clone)]
pub struct NexusClient {
    http: reqwest::Client,
    base: String,
    limits: Arc<tokio::sync::Mutex<RateLimits>>,
    auth: Auth,
}

#[derive(Clone)]
enum Auth {
    ApiKey,
    OAuth(Arc<OAuthSession>),
}

type TokenSink = Arc<dyn Fn(OAuthTokens) + Send + Sync>;

struct OAuthSession {
    client_id: String,
    issuer: String,
    tokens: tokio::sync::Mutex<Option<OAuthTokens>>,
    refresh_lock: tokio::sync::Mutex<()>,
    dead: AtomicBool,
    sink: Mutex<Option<TokenSink>>,
    token_http: reqwest::Client,
}

impl std::fmt::Debug for NexusClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NexusClient")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl NexusClient {
    /// Client for `https://api.nexusmods.com/v1`.
    ///
    /// `app_name` and `app_version` become the `Application-*` headers and the
    /// `Hearth/<version>` user agent. Characters that cannot appear in an HTTP
    /// header are dropped; an empty result falls back to `Hearth` / `0.0.0`.
    ///
    /// # Panics
    ///
    /// Panics if the HTTP client cannot be built (a TLS backend failure) or
    /// the API key is not a legal header value.
    pub fn new(api_key: String, app_name: &str, app_version: &str) -> Self {
        Self::with_base_url(api_key, app_name, app_version, NEXUS_API_BASE)
            .expect("failed to build the Nexus HTTP client")
    }

    /// Same as [`NexusClient::new`] with an explicit API root.
    ///
    /// Tests point this at a local server. The root should end at `/v1`
    /// (no trailing slash required). Collection GraphQL and revision download
    /// links use that host with the `/v1` suffix removed.
    pub fn with_base_url(
        api_key: String,
        app_name: &str,
        app_version: &str,
        base_url: &str,
    ) -> Result<Self, NexusError> {
        let app_name = header_safe(app_name, "Hearth");
        let app_version = header_safe(app_version, "0.0.0");
        let api_key = HeaderValue::from_str(api_key.trim()).map_err(|_| {
            NexusError::Invalid("api key contains characters that cannot go in a header".into())
        })?;
        let mut headers = HeaderMap::new();
        headers.insert(HeaderName::from_static("apikey"), api_key);
        headers.insert(
            HeaderName::from_static("application-name"),
            HeaderValue::from_str(&app_name).expect("sanitized header"),
        );
        headers.insert(
            HeaderName::from_static("application-version"),
            HeaderValue::from_str(&app_version).expect("sanitized header"),
        );
        let http = build_http(&app_version, headers)?;
        Ok(Self {
            http,
            base: base_url.trim_end_matches('/').to_owned(),
            limits: Arc::new(tokio::sync::Mutex::new(RateLimits::default())),
            auth: Auth::ApiKey,
        })
    }

    /// OAuth client. Requests use `Authorization: Bearer` and refresh once on 401.
    ///
    /// `issuer` is the OAuth host (`https://users.nexusmods.com`, or a test
    /// server). `base_url` is the v1 API root, same as [`Self::with_base_url`].
    pub fn with_oauth_base(
        tokens: OAuthTokens,
        client_id: &str,
        app_name: &str,
        app_version: &str,
        base_url: &str,
        issuer: &str,
    ) -> Result<Self, NexusError> {
        let client_id = client_id.trim();
        if client_id.is_empty() {
            return Err(NexusError::Invalid("oauth client id is empty".into()));
        }
        if tokens.access_token.is_empty() || tokens.refresh_token.is_empty() {
            return Err(NexusError::Invalid("oauth token is empty".into()));
        }
        let app_name = header_safe(app_name, "Hearth");
        let app_version = header_safe(app_version, "0.0.0");
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("application-name"),
            HeaderValue::from_str(&app_name).expect("sanitized header"),
        );
        headers.insert(
            HeaderName::from_static("application-version"),
            HeaderValue::from_str(&app_version).expect("sanitized header"),
        );
        let http = build_http(&app_version, headers)?;
        Ok(Self {
            http,
            base: base_url.trim_end_matches('/').to_owned(),
            limits: Arc::new(tokio::sync::Mutex::new(RateLimits::default())),
            auth: Auth::OAuth(Arc::new(OAuthSession {
                client_id: client_id.to_owned(),
                issuer: issuer.trim_end_matches('/').to_owned(),
                tokens: tokio::sync::Mutex::new(Some(tokens)),
                refresh_lock: tokio::sync::Mutex::new(()),
                dead: AtomicBool::new(false),
                sink: Mutex::new(None),
                token_http: oauth::token_client()?,
            })),
        })
    }

    /// Persist refreshed tokens. The callback is not invoked when a refresh
    /// fails or the session is cleared.
    pub fn set_token_sink(&self, sink: impl Fn(OAuthTokens) + Send + Sync + 'static) {
        let Auth::OAuth(session) = &self.auth else {
            return;
        };
        if let Ok(mut slot) = session.sink.lock() {
            *slot = Some(Arc::new(sink));
        }
    }

    /// Tokens currently held in memory. `None` for an API-key client or after
    /// the refresh token was rejected.
    pub async fn oauth_tokens(&self) -> Option<OAuthTokens> {
        let Auth::OAuth(session) = &self.auth else {
            return None;
        };
        session.tokens.lock().await.clone()
    }

    /// The refresh token was rejected, so the app should ask the user to log in.
    pub async fn oauth_needs_login(&self) -> bool {
        let Auth::OAuth(session) = &self.auth else {
            return false;
        };
        session.dead.load(Ordering::Acquire) || session.tokens.lock().await.is_none()
    }

    /// Refresh when the access token expires within five minutes.
    ///
    /// Returns `true` when a new access token was stored. A rejected refresh
    /// token is [`NexusError::SessionExpired`]. A network or server failure
    /// leaves the current tokens in place.
    pub async fn refresh_oauth_if_needed(&self) -> Result<bool, NexusError> {
        let Auth::OAuth(session) = &self.auth else {
            return Ok(false);
        };
        let session = Arc::clone(session);
        if session.dead.load(Ordering::Acquire) {
            return Err(NexusError::SessionExpired);
        }
        let current = session.tokens.lock().await.clone();
        let Some(current) = current else {
            return Err(NexusError::SessionExpired);
        };
        let remaining = current.expires_at.saturating_sub(oauth::unix_now());
        if remaining > oauth::REFRESH_WITHIN_SECS {
            return Ok(false);
        }
        self.refresh_oauth_locked(&session, &current.access_token)
            .await?;
        Ok(true)
    }

    /// Revoke the refresh token at the issuer. Local tokens are left in place
    /// so the caller can clear storage even when revocation fails.
    pub async fn revoke_oauth(&self) -> Result<(), NexusError> {
        let Auth::OAuth(session) = &self.auth else {
            return Ok(());
        };
        let refresh = session
            .tokens
            .lock()
            .await
            .as_ref()
            .map(|tokens| tokens.refresh_token.clone());
        let Some(refresh) = refresh else {
            return Ok(());
        };
        oauth::revoke_token(
            &session.token_http,
            &session.issuer,
            &session.client_id,
            &refresh,
            "refresh_token",
        )
        .await
    }

    async fn refresh_oauth_locked(
        &self,
        session: &OAuthSession,
        used_access: &str,
    ) -> Result<(), NexusError> {
        if session.dead.load(Ordering::Acquire) {
            return Err(NexusError::SessionExpired);
        }
        let _refresh = session.refresh_lock.lock().await;
        if session.dead.load(Ordering::Acquire) {
            return Err(NexusError::SessionExpired);
        }
        let current = session.tokens.lock().await.clone();
        let Some(current) = current else {
            session.dead.store(true, Ordering::Release);
            return Err(NexusError::SessionExpired);
        };
        if current.access_token != used_access {
            return Ok(());
        }
        match oauth::refresh_tokens(
            &session.token_http,
            &session.issuer,
            &session.client_id,
            &current,
        )
        .await
        {
            Ok(updated) => {
                *session.tokens.lock().await = Some(updated.clone());
                if let Ok(slot) = session.sink.lock()
                    && let Some(sink) = slot.as_ref()
                {
                    sink(updated);
                }
                Ok(())
            }
            Err(NexusError::SessionExpired) => {
                *session.tokens.lock().await = None;
                session.dead.store(true, Ordering::Release);
                Err(NexusError::SessionExpired)
            }
            Err(other) => Err(other),
        }
    }

    /// `GET /users/validate.json`.
    pub async fn validate(&self) -> Result<User, NexusError> {
        self.get_json("users/validate.json", &[], false).await
    }

    /// `GET /games/{domain}.json`, including that game's category list.
    pub async fn game(&self, domain: &str) -> Result<GameInfo, NexusError> {
        let path = format!("games/{}.json", encode_segment(domain)?);
        self.get_json(&path, &[], false).await
    }

    /// `GET /games/{domain}/mods/{id}.json`.
    pub async fn mod_info(&self, domain: &str, mod_id: u64) -> Result<ModInfo, NexusError> {
        let path = format!("games/{}/mods/{mod_id}.json", encode_segment(domain)?);
        self.get_json(&path, &[], false).await
    }

    /// `GET /games/{domain}/mods/{id}/files.json`, returning the `files` array.
    pub async fn mod_files(&self, domain: &str, mod_id: u64) -> Result<Vec<FileInfo>, NexusError> {
        Ok(self.mod_files_with_updates(domain, mod_id).await?.files)
    }

    pub async fn mod_files_with_updates(
        &self,
        domain: &str,
        mod_id: u64,
    ) -> Result<ModFiles, NexusError> {
        let path = format!("games/{}/mods/{mod_id}/files.json", encode_segment(domain)?);
        let body: FilesBody = self.get_json(&path, &[], false).await?;
        Ok(match body {
            FilesBody::Wrapped(files) => files,
            FilesBody::Bare(files) => ModFiles {
                files,
                ..Default::default()
            },
        })
    }

    pub async fn recently_updated(
        &self,
        domain: &str,
        period: UpdatePeriod,
    ) -> Result<Vec<RecentUpdate>, NexusError> {
        let path = format!("games/{}/mods/updated.json", encode_segment(domain)?);
        self.get_json(&path, &[("period", period.as_str())], false)
            .await
    }

    /// `GET /games/{domain}/mods/{id}/files/{file_id}/download_link.json`.
    ///
    /// When `key` is set, `key` and `expires` are added to the query. A 403
    /// without a key is [`NexusError::PremiumRequired`].
    pub async fn download_links(
        &self,
        domain: &str,
        mod_id: u64,
        file_id: u64,
        key: Option<&NxmKey>,
    ) -> Result<Vec<DownloadLink>, NexusError> {
        let path = format!(
            "games/{}/mods/{mod_id}/files/{file_id}/download_link.json",
            encode_segment(domain)?
        );
        let mut query: Vec<(&str, String)> = Vec::new();
        let premium_if_forbidden = match key {
            Some(key) => {
                query.push(("key", key.key.clone()));
                if let Some(expires) = key.expires {
                    query.push(("expires", expires.to_string()));
                }
                false
            }
            None => true,
        };
        let query_ref: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
        self.get_json(&path, &query_ref, premium_if_forbidden).await
    }

    /// `GET /games/{domain}/mods/search.json?terms=`.
    ///
    /// Accepts a bare array or an object with `results` or `mods`. Empty terms
    /// are rejected before a request is sent.
    pub async fn search_mods(&self, domain: &str, terms: &str) -> Result<Vec<ModInfo>, NexusError> {
        let terms = terms.trim();
        if terms.is_empty() {
            return Err(NexusError::Invalid("search terms are empty".into()));
        }
        let path = format!("games/{}/mods/search.json", encode_segment(domain)?);
        let query = [("terms", terms)];
        let body: SearchBody = self.get_json(&path, &query, false).await?;
        Ok(match body {
            SearchBody::List(mods) => mods,
            SearchBody::Wrapped { results, mods } => {
                if results.is_empty() {
                    mods
                } else {
                    results
                }
            }
        })
    }

    /// `GET /games/{domain}/mods/md5_search/{md5}.json`.
    pub async fn file_by_md5(&self, domain: &str, md5: &str) -> Result<Vec<Md5Match>, NexusError> {
        let path = format!(
            "games/{}/mods/md5_search/{}.json",
            encode_segment(domain)?,
            encode_segment(md5)?
        );
        let body: Md5Body = self.get_json(&path, &[], false).await?;
        Ok(match body {
            Md5Body::List(matches) => matches,
            Md5Body::One(one) => vec![*one],
        })
    }

    /// GraphQL `collectionRevision` for a collection slug.
    ///
    /// `revision` of `None` asks for the latest revision and omits the
    /// `$revision` variable and argument. `view_adult` is sent as
    /// `viewAdultContent`. Pass [`CollectionRevision::download_link`] to
    /// [`Self::collection_download_links`].
    pub async fn collection_revision(
        &self,
        slug: &str,
        revision: Option<u64>,
        view_adult: bool,
    ) -> Result<CollectionRevision, NexusError> {
        let slug = require_token(slug, "collection slug")?;
        let query = collections::revision_query(revision);
        let value = self
            .graphql(
                &query,
                collections::revision_variables(slug, revision, view_adult),
                "collectionRevision",
            )
            .await?;
        collections::parse_revision(value)
    }

    /// Resolve a collection revision's relative `downloadLink`.
    ///
    /// `GET`s the API origin (`https://api.nexusmods.com`) plus
    /// `download_link_path`, with the same auth headers as v1. The body is
    /// `{ "download_links": [...] }` or `{ "download_link": { ... } }`. An
    /// absolute `http(s)` URL is used as given. Collection archives are
    /// available to free accounts. The mod files inside still need per-file
    /// `nxm://` links.
    pub async fn collection_download_links(
        &self,
        download_link_path: &str,
    ) -> Result<Vec<DownloadLink>, NexusError> {
        let url = collection_download_url(self.api_origin(), download_link_path)?;
        tracing::debug!(%url, "nexus collection download");
        let (status, body) = self.send(self.http.get(&url)).await?;
        if let Some(err) = classify(status, &body, false) {
            tracing::debug!(%status, "nexus collection download failed");
            return Err(err);
        }
        parse_collection_download_links(&body)
    }

    /// GraphQL `collectionsV2` for a future browse page.
    ///
    /// The filter is `gameDomain EQUALS domain`, plus `generalSearch WILDCARD`
    /// when `text` is non-empty, combined with `op: AND`. No sort is sent.
    /// The node client uses `{ field: { direction } }` for a variable typed as
    /// `[CollectionsSearchSort!]`, and that encoding is not confirmed.
    pub async fn search_collections(
        &self,
        domain: &str,
        text: Option<&str>,
        count: u32,
        offset: u32,
    ) -> Result<CollectionSearch, NexusError> {
        let domain = require_token(domain, "game domain")?;
        let value = self
            .graphql(
                collections::search_query(),
                collections::search_variables(domain, text, count, offset),
                "collectionsV2",
            )
            .await?;
        collections::parse_search(value)
    }

    /// Quotas observed from `x-rl-hourly-*` and `x-rl-daily-*` response headers.
    pub async fn rate_limits(&self) -> RateLimits {
        self.limits.lock().await.clone()
    }

    async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        premium_if_forbidden: bool,
    ) -> Result<T, NexusError> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let mut request = self.http.get(&url);
        if !query.is_empty() {
            request = request.query(query);
        }
        tracing::debug!(%path, "nexus request");
        let (status, body) = self.send(request).await?;
        if let Some(err) = classify(status, &body, premium_if_forbidden) {
            tracing::debug!(%path, %status, "nexus request failed");
            return Err(err);
        }
        serde_json::from_str(&body).map_err(|err| NexusError::Decode(err.to_string()))
    }

    fn api_origin(&self) -> &str {
        self.base.strip_suffix("/v1").unwrap_or(self.base.as_str())
    }

    async fn graphql(
        &self,
        query: &str,
        variables: Value,
        field: &str,
    ) -> Result<Value, NexusError> {
        let url = format!("{}/v2/graphql", self.api_origin());
        tracing::debug!(%field, "nexus graphql");
        let (status, body) = self
            .send(self.http.post(&url).json(&json!({
                "query": query,
                "variables": variables,
            })))
            .await?;
        if let Some(err) = classify(status, &body, false) {
            tracing::debug!(%field, %status, "nexus graphql request failed");
            return Err(err);
        }
        collections::graphql_data(&body, field)
    }

    async fn send(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<(StatusCode, String), NexusError> {
        let mut request = request
            .build()
            .map_err(|err| NexusError::Network(err.to_string()))?;
        let stamped = self.stamp_auth(&mut request).await?;
        let retry = request.try_clone();
        let (status, body) = self.execute(request).await?;
        if status != StatusCode::UNAUTHORIZED {
            return Ok((status, body));
        }
        let Auth::OAuth(session) = &self.auth else {
            return Ok((status, body));
        };
        let session = Arc::clone(session);
        let Some(used) = stamped else {
            return Ok((status, body));
        };
        let Some(mut retry) = retry else {
            return Ok((status, body));
        };
        self.refresh_oauth_locked(&session, &used).await?;
        self.stamp_auth(&mut retry).await?;
        let (status, body) = self.execute(retry).await?;
        if status == StatusCode::UNAUTHORIZED {
            session.dead.store(true, Ordering::Release);
            *session.tokens.lock().await = None;
            return Err(NexusError::SessionExpired);
        }
        Ok((status, body))
    }

    /// Bearer token used on this request, when the client is signed in with OAuth.
    async fn stamp_auth(
        &self,
        request: &mut reqwest::Request,
    ) -> Result<Option<String>, NexusError> {
        let Auth::OAuth(session) = &self.auth else {
            return Ok(None);
        };
        if session.dead.load(Ordering::Acquire) {
            return Err(NexusError::SessionExpired);
        }
        let tokens = session.tokens.lock().await;
        let Some(tokens) = tokens.as_ref() else {
            return Err(NexusError::SessionExpired);
        };
        let value =
            HeaderValue::from_str(&format!("Bearer {}", tokens.access_token)).map_err(|_| {
                NexusError::Invalid(
                    "access token contains characters that cannot go in a header".into(),
                )
            })?;
        request
            .headers_mut()
            .insert(reqwest::header::AUTHORIZATION, value);
        request.headers_mut().remove("apikey");
        Ok(Some(tokens.access_token.clone()))
    }

    async fn execute(&self, request: reqwest::Request) -> Result<(StatusCode, String), NexusError> {
        let response = self
            .http
            .execute(request)
            .await
            .map_err(|err| NexusError::Network(err.to_string()))?;
        self.observe_limits(response.headers()).await;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|err| NexusError::Network(err.to_string()))?;
        Ok((status, body))
    }

    async fn observe_limits(&self, headers: &HeaderMap) {
        let mut limits = self.limits.lock().await;
        if let Some(value) = header_u64(headers, "x-rl-hourly-remaining") {
            limits.hourly_remaining = Some(value);
        }
        if let Some(value) = header_u64(headers, "x-rl-hourly-limit") {
            limits.hourly_limit = Some(value);
        }
        if let Some(value) = header_string(headers, "x-rl-hourly-reset") {
            limits.hourly_reset = Some(value);
        }
        if let Some(value) = header_u64(headers, "x-rl-daily-remaining") {
            limits.daily_remaining = Some(value);
        }
        if let Some(value) = header_u64(headers, "x-rl-daily-limit") {
            limits.daily_limit = Some(value);
        }
        if let Some(value) = header_string(headers, "x-rl-daily-reset") {
            limits.daily_reset = Some(value);
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum SearchBody {
    List(Vec<ModInfo>),
    Wrapped {
        #[serde(default)]
        results: Vec<ModInfo>,
        #[serde(default)]
        mods: Vec<ModInfo>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FilesBody {
    Wrapped(ModFiles),
    Bare(Vec<FileInfo>),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Md5Body {
    List(Vec<Md5Match>),
    One(Box<Md5Match>),
}

fn classify(status: StatusCode, body: &str, premium_if_forbidden: bool) -> Option<NexusError> {
    let message = message_from_body(body);
    match status.as_u16() {
        401 => Some(NexusError::Unauthorized),
        403 if premium_if_forbidden || message.to_ascii_lowercase().contains("premium") => {
            Some(NexusError::PremiumRequired)
        }
        403 => Some(NexusError::Forbidden(message)),
        404 => Some(NexusError::NotFound(message)),
        429 => Some(NexusError::RateLimited),
        code if (200..300).contains(&code) => None,
        code => Some(NexusError::Status {
            status: code,
            message,
        }),
    }
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    header_string(headers, name)?.trim().parse().ok()
}

fn header_string(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)?
        .to_str()
        .ok()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn require_token<'a>(value: &'a str, what: &str) -> Result<&'a str, NexusError> {
    let value = value.trim();
    if value.is_empty() || value.contains('/') || value.contains('\\') {
        return Err(NexusError::Invalid(format!(
            "{what} is empty or contains a slash"
        )));
    }
    Ok(value)
}

fn collection_download_url(origin: &str, path: &str) -> Result<String, NexusError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(NexusError::Invalid(
            "collection download link is empty".into(),
        ));
    }
    if let Ok(url) = reqwest::Url::parse(path) {
        return match url.scheme() {
            "http" | "https" => Ok(url.to_string()),
            _ => Err(NexusError::Invalid(
                "collection download link must be an http(s) url or a path starting with /".into(),
            )),
        };
    }
    if path.starts_with('/') && !path.starts_with("//") {
        return Ok(format!("{origin}{path}"));
    }
    Err(NexusError::Invalid(
        "collection download link must start with / or be an http(s) url".into(),
    ))
}

#[derive(Debug, Deserialize)]
struct CollectionDownloadBody {
    #[serde(default)]
    download_links: Option<Vec<DownloadLink>>,
    #[serde(default)]
    download_link: Option<DownloadLink>,
}

fn parse_collection_download_links(body: &str) -> Result<Vec<DownloadLink>, NexusError> {
    let parsed: CollectionDownloadBody =
        serde_json::from_str(body).map_err(|err| NexusError::Decode(err.to_string()))?;
    if let Some(links) = parsed.download_links {
        return Ok(links);
    }
    Ok(parsed.download_link.into_iter().collect())
}

fn encode_segment(value: &str) -> Result<String, NexusError> {
    if value.is_empty() || value.contains('/') || value.contains('\\') {
        return Err(NexusError::Invalid(
            "path segment is empty or contains a slash".into(),
        ));
    }
    Ok(urlencoding::encode(value).into_owned())
}

fn build_http(app_version: &str, headers: HeaderMap) -> Result<reqwest::Client, NexusError> {
    reqwest::Client::builder()
        .user_agent(format!("Hearth/{app_version}"))
        .default_headers(headers)
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|err| NexusError::Network(err.to_string()))
}

fn header_safe(value: &str, fallback: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter(|c| c.is_ascii() && !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed.to_owned()
    }
}
