use crate::collections::{self, CollectionRevision, CollectionSearch};
use crate::error::{NexusError, message_from_body};
use crate::nxm::NxmKey;
use crate::oauth::{self, OAuthTokens};
use crate::quota::Quota;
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
///
/// Every copy shares one view of the account's allowance (see
/// [`crate::quota`]): once Nexus says it is spent, no copy sends a request
/// until it comes back, and each fails at once with
/// [`NexusError::RateLimited`] instead. A [`NexusClient::background`] copy
/// also stops before the reserve the user's own requests need.
///
/// Credentials only ever go to the API origin the client was built with: each
/// request is checked before its key or token is attached, and redirects are
/// followed only within that origin. Downloads from Nexus's CDN use a separate
/// client that carries no credentials.
#[derive(Clone)]
pub struct NexusClient {
    http: reqwest::Client,
    base: String,
    /// `base` parsed, for the same-origin check on every request.
    api_url: reqwest::Url,
    quota: Arc<Mutex<Quota>>,
    /// Background work: refused near the end of the allowance.
    background: bool,
    auth: Auth,
    /// Set by [`NexusClient::end_session`] and shared by every copy of this
    /// client, so a background task holding a copy stops too.
    ended: Arc<AtomicBool>,
}

#[derive(Clone)]
enum Auth {
    /// The personal API key, marked sensitive so it never shows in debug output.
    ApiKey(HeaderValue),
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

impl OAuthSession {
    /// Fails when the refresh token was rejected.
    fn check_live(&self) -> Result<(), NexusError> {
        if self.dead.load(Ordering::Acquire) {
            return Err(NexusError::SessionExpired);
        }
        Ok(())
    }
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
        let mut api_key = HeaderValue::from_str(api_key.trim()).map_err(|_| {
            NexusError::Invalid("api key contains characters that cannot go in a header".into())
        })?;
        api_key.set_sensitive(true);
        let api_url = parse_base(base_url)?;
        // The key is attached per request after the origin check, never as a
        // default header that could follow a redirect to another host.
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
            api_url,
            quota: Arc::default(),
            background: false,
            auth: Auth::ApiKey(api_key),
            ended: Arc::new(AtomicBool::new(false)),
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
        let api_url = parse_base(base_url)?;
        let http = build_http(&app_version, headers)?;
        Ok(Self {
            http,
            base: base_url.trim_end_matches('/').to_owned(),
            api_url,
            quota: Arc::default(),
            background: false,
            auth: Auth::OAuth(Arc::new(OAuthSession {
                client_id: client_id.to_owned(),
                issuer: issuer.trim_end_matches('/').to_owned(),
                tokens: tokio::sync::Mutex::new(Some(tokens)),
                refresh_lock: tokio::sync::Mutex::new(()),
                dead: AtomicBool::new(false),
                sink: Mutex::new(None),
                token_http: oauth::token_client()?,
            })),
            ended: Arc::new(AtomicBool::new(false)),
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
        self.check_signed_in()?;
        session.check_live()?;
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
        let tokens = session.tokens.lock().await.clone();
        let Some(tokens) = tokens else {
            return Ok(());
        };
        self.revoke_oauth_tokens(&tokens).await
    }

    /// Revoke `tokens`' refresh token at this client's issuer. Works after
    /// [`Self::end_session`], which hands the tokens back for this.
    pub async fn revoke_oauth_tokens(&self, tokens: &OAuthTokens) -> Result<(), NexusError> {
        let Auth::OAuth(session) = &self.auth else {
            return Ok(());
        };
        oauth::revoke_token(
            &session.token_http,
            &session.issuer,
            &session.client_id,
            &tokens.refresh_token,
            "refresh_token",
        )
        .await
    }

    /// Signs this login out for every copy of the client, API key or OAuth.
    ///
    /// Waits for a token refresh that is already running, so its new tokens
    /// are stored before this returns, never after the caller deletes them.
    /// From then on no copy starts a request or refresh, and a response that
    /// arrives afterwards is discarded. Both fail with
    /// [`NexusError::SignedOut`], not [`NexusError::SessionExpired`], so
    /// nothing asks the user to log in again or touches the account that
    /// replaced this one. Returns OAuth tokens for revocation.
    pub async fn end_session(&self) -> Option<OAuthTokens> {
        let Auth::OAuth(session) = &self.auth else {
            self.ended.store(true, Ordering::Release);
            return None;
        };
        let _refresh = session.refresh_lock.lock().await;
        self.ended.store(true, Ordering::Release);
        if let Ok(mut sink) = session.sink.lock() {
            *sink = None;
        }
        session.tokens.lock().await.take()
    }

    /// True once [`Self::end_session`] ran on any copy of this client.
    pub fn is_signed_out(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// True when the OAuth refresh token was rejected (not when signed out).
    pub fn login_expired(&self) -> bool {
        match &self.auth {
            Auth::OAuth(session) => !self.is_signed_out() && session.dead.load(Ordering::Acquire),
            Auth::ApiKey(_) => false,
        }
    }

    /// True for a personal API key login, false for OAuth.
    pub fn uses_api_key(&self) -> bool {
        matches!(self.auth, Auth::ApiKey(_))
    }

    /// True when both values are copies of the same login.
    pub fn same_session(&self, other: &NexusClient) -> bool {
        Arc::ptr_eq(&self.ended, &other.ended)
    }

    fn check_signed_in(&self) -> Result<(), NexusError> {
        if self.is_signed_out() {
            return Err(NexusError::SignedOut);
        }
        Ok(())
    }

    async fn refresh_oauth_locked(
        &self,
        session: &OAuthSession,
        used_access: &str,
    ) -> Result<(), NexusError> {
        self.check_signed_in()?;
        session.check_live()?;
        let _refresh = session.refresh_lock.lock().await;
        self.check_signed_in()?;
        session.check_live()?;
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
    /// absolute URL is used only when it is on the API origin. Collection archives are
    /// available to free accounts. The mod files inside still need per-file
    /// `nxm://` links.
    pub async fn collection_download_links(
        &self,
        download_link_path: &str,
    ) -> Result<Vec<DownloadLink>, NexusError> {
        let url = collection_download_url(&self.api_url, self.api_origin(), download_link_path)?;
        // The path can carry a signature, so only the operation is logged.
        tracing::debug!("nexus collection download lookup");
        let (status, body) = self.send(self.http.get(&url)).await?;
        if let Some(err) = self.classify(status, &body, false) {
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
        self.quota().limits.clone()
    }

    /// A copy for work the user didn't ask for, such as automatic checks.
    ///
    /// It shares this login and allowance, but its requests fail with
    /// [`NexusError::RateLimited`] (no `retry_at`) once the day's allowance is
    /// down to [`crate::quota::BACKGROUND_RESERVE`], leaving the rest to the
    /// user's own downloads and installs.
    pub fn background(&self) -> NexusClient {
        NexusClient {
            background: true,
            ..self.clone()
        }
    }

    /// The Unix time requests can start again, while Nexus has paused them.
    pub fn paused_until(&self) -> Option<u64> {
        self.quota().paused_until(now())
    }

    /// [`classify`], with the time a 429's pause ends.
    fn classify(&self, status: StatusCode, body: &str, premium_if_forbidden: bool) -> Option<NexusError> {
        match classify(status, body, premium_if_forbidden)? {
            NexusError::RateLimited { .. } => Some(NexusError::RateLimited {
                retry_at: self.paused_until(),
            }),
            other => Some(other),
        }
    }

    fn quota(&self) -> std::sync::MutexGuard<'_, Quota> {
        // Nothing panics while holding it, but a poisoned lock still holds
        // usable numbers.
        self.quota.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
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
        if let Some(err) = self.classify(status, &body, premium_if_forbidden) {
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
        if let Some(err) = self.classify(status, &body, false) {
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
            .map_err(|err| NexusError::Network(err.without_url().to_string()))?;
        // The key or token goes only to the API this client was built for.
        if request.url().origin() != self.api_url.origin() {
            return Err(NexusError::Invalid(format!(
                "refused to send your Nexus Mods login to {}",
                request.url().host_str().unwrap_or("another site")
            )));
        }
        self.quota().admit(self.background, now())?;
        let stamped = self.stamp_auth(&mut request).await?;
        let retry = request.try_clone();
        let (status, body) = self.execute(request).await?;
        // Signed out while this was under way: the answer belongs to a login
        // that no longer exists, so it must not change anything.
        self.check_signed_in()?;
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
        let retried = self.stamp_auth(&mut retry).await?;
        let (status, body) = self.execute(retry).await?;
        self.check_signed_in()?;
        if status == StatusCode::UNAUTHORIZED {
            // Under the refresh lock, so this can't interleave with a refresh
            // or with sign-out draining one.
            let _refresh = session.refresh_lock.lock().await;
            self.check_signed_in()?;
            let mut tokens = session.tokens.lock().await;
            let still_current = tokens
                .as_ref()
                .zip(retried.as_deref())
                .is_some_and(|(now, sent)| now.access_token == sent);
            if !still_current {
                // Another request refreshed the login meanwhile: this 401 was
                // for a token that's already been replaced. The login is fine
                // and nothing should be signed out, so report a plain retryable
                // failure, never Unauthorized (which means "bad API key").
                return Err(NexusError::Status {
                    status: 401,
                    message: "your login was refreshed during this request; try again".into(),
                });
            }
            session.dead.store(true, Ordering::Release);
            *tokens = None;
            return Err(NexusError::SessionExpired);
        }
        Ok((status, body))
    }

    /// Bearer token used on this request, when the client is signed in with OAuth.
    async fn stamp_auth(
        &self,
        request: &mut reqwest::Request,
    ) -> Result<Option<String>, NexusError> {
        self.check_signed_in()?;
        let session = match &self.auth {
            Auth::ApiKey(key) => {
                request
                    .headers_mut()
                    .insert(HeaderName::from_static("apikey"), key.clone());
                return Ok(None);
            }
            Auth::OAuth(session) => session,
        };
        session.check_live()?;
        let tokens = session.tokens.lock().await;
        let Some(tokens) = tokens.as_ref() else {
            return Err(NexusError::SessionExpired);
        };
        let mut value =
            HeaderValue::from_str(&format!("Bearer {}", tokens.access_token)).map_err(|_| {
                NexusError::Invalid(
                    "access token contains characters that cannot go in a header".into(),
                )
            })?;
        value.set_sensitive(true);
        request
            .headers_mut()
            .insert(reqwest::header::AUTHORIZATION, value);
        Ok(Some(tokens.access_token.clone()))
    }

    async fn execute(&self, request: reqwest::Request) -> Result<(StatusCode, String), NexusError> {
        let response = self
            .http
            .execute(request)
            .await
            .map_err(|err| NexusError::Network(err.without_url().to_string()))?;
        let status = response.status();
        self.observe_limits(response.headers(), status);
        let body = response
            .text()
            .await
            .map_err(|err| NexusError::Network(err.without_url().to_string()))?;
        Ok((status, body))
    }

    fn observe_limits(&self, headers: &HeaderMap, status: StatusCode) {
        let mut quota = self.quota();
        let limits = &mut quota.limits;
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
        quota.after_response(status == StatusCode::TOO_MANY_REQUESTS, now());
    }
}

fn now() -> u64 {
    u64::try_from(oauth::unix_now()).unwrap_or_default()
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
        429 => Some(NexusError::RateLimited { retry_at: None }),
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

/// The signed-in request for a revision's download links. A relative path is
/// resolved against the API. An absolute URL is accepted only on the API's own
/// origin, because this request carries the user's key or token.
fn collection_download_url(api: &reqwest::Url, origin: &str, path: &str) -> Result<String, NexusError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(NexusError::Invalid(
            "collection download link is empty".into(),
        ));
    }
    if let Ok(url) = reqwest::Url::parse(path) {
        return if url.origin() == api.origin() {
            Ok(url.to_string())
        } else {
            Err(NexusError::Invalid(
                "collection download link points outside the Nexus Mods API".into(),
            ))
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
        .redirect(same_origin_redirects())
        .build()
        .map_err(|err| NexusError::Network(err.without_url().to_string()))
}

/// Follows up to five redirects, and only within the original origin. A
/// redirect to another host comes back as the 3xx response itself, so the
/// key or token attached to the request never leaves the Nexus API.
fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let same_origin = attempt
            .previous()
            .first()
            .is_some_and(|first| first.origin() == attempt.url().origin());
        if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else if same_origin {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// The API root as a URL, for the same-origin check on every request.
fn parse_base(base_url: &str) -> Result<reqwest::Url, NexusError> {
    let url = reqwest::Url::parse(base_url.trim_end_matches('/'))
        .map_err(|_| NexusError::Invalid("the Nexus Mods API address is not a valid url".into()))?;
    match url.scheme() {
        "https" | "http" => Ok(url),
        _ => Err(NexusError::Invalid(
            "the Nexus Mods API address must be an http(s) url".into(),
        )),
    }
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
