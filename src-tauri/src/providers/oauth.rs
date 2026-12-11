use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{DateTime, Utc};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use url::Url;

use crate::models::{
    Account, AccountStatus, AppError, AppResult, AuthCompletedPayload, OAuthStartResult,
    ProviderType,
};
use crate::providers::keyring_store::{StoredTokens, TokenStore};
use crate::providers::{build_hardened_http_client, sanitize_for_log};
use crate::sync::store::{SyncEventEmitter, SyncStore};
use crate::sync::SyncCoordinator;

pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v2/userinfo";
pub const GOOGLE_SCOPES: &str = "openid email profile https://www.googleapis.com/auth/calendar";

pub const MICROSOFT_AUTH_URL: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
pub const MICROSOFT_TOKEN_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
pub const MICROSOFT_USERINFO_URL: &str = "https://graph.microsoft.com/v1.0/me";
pub const MICROSOFT_SCOPES: &str =
    "openid profile email offline_access User.Read Calendars.ReadWrite";

const CALLBACK_TIMEOUT_SECS: u64 = 180;
const CALLBACK_READ_TIMEOUT_SECS: u64 = 5;
const MAX_CALLBACK_REQUESTS: usize = 16;
const TOKEN_REFRESH_MARGIN_SECS: i64 = 120;

/// OAuth2 client configuration loaded from environment variables.
#[derive(Clone, Default)]
pub struct OAuthConfig {
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    pub microsoft_client_id: Option<String>,
}

impl fmt::Debug for OAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthConfig")
            .field("google_client_id", &self.google_client_id)
            .field(
                "google_client_secret",
                &self.google_client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("microsoft_client_id", &self.microsoft_client_id)
            .finish()
    }
}

impl OAuthConfig {
    /// Reads OAuth client IDs and optional Google client secret from environment variables.
    pub fn from_env() -> Self {
        Self {
            google_client_id: read_non_empty_env("GOOGLE_CLIENT_ID"),
            google_client_secret: read_non_empty_env("GOOGLE_CLIENT_SECRET"),
            microsoft_client_id: read_non_empty_env("MICROSOFT_CLIENT_ID"),
        }
    }

    fn client_id_for(&self, provider: ProviderType) -> AppResult<&str> {
        match provider {
            ProviderType::Google => self.google_client_id.as_deref().ok_or_else(|| {
                AppError::Auth(
                    "GOOGLE_CLIENT_ID is not configured in environment variables".into(),
                )
            }),
            ProviderType::Microsoft => self.microsoft_client_id.as_deref().ok_or_else(|| {
                AppError::Auth(
                    "MICROSOFT_CLIENT_ID is not configured in environment variables".into(),
                )
            }),
            ProviderType::Local => {
                Err(AppError::Validation("Local accounts do not use OAuth".into()))
            }
        }
    }
}

fn read_non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Generates a RFC 7636 PKCE `(code_verifier, code_challenge)` pair using S256.
pub fn generate_pkce_pair() -> (String, String) {
    let mut verifier_bytes = [0u8; 48];
    OsRng.fill_bytes(&mut verifier_bytes);
    let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);

    let digest = Sha256::digest(code_verifier.as_bytes());
    let code_challenge = URL_SAFE_NO_PAD.encode(digest);

    (code_verifier, code_challenge)
}

/// Generates a cryptographically random OAuth2 CSRF `state` token.
pub fn generate_state() -> String {
    let mut state_bytes = [0u8; 24];
    OsRng.fill_bytes(&mut state_bytes);
    URL_SAFE_NO_PAD.encode(state_bytes)
}

/// Builds the provider authorization URL for an OAuth2 PKCE flow.
pub fn build_authorize_url(
    provider: ProviderType,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> AppResult<String> {
    match provider {
        ProviderType::Google => {
            let url = Url::parse_with_params(
                GOOGLE_AUTH_URL,
                &[
                    ("client_id", client_id),
                    ("redirect_uri", redirect_uri),
                    ("response_type", "code"),
                    ("scope", GOOGLE_SCOPES),
                    ("state", state),
                    ("code_challenge", code_challenge),
                    ("code_challenge_method", "S256"),
                    ("access_type", "offline"),
                    ("prompt", "consent"),
                ],
            )
            .map_err(|e| AppError::Auth(format!("Failed to build Google auth URL: {e}")))?;
            Ok(url.into())
        }
        ProviderType::Microsoft => {
            let url = Url::parse_with_params(
                MICROSOFT_AUTH_URL,
                &[
                    ("client_id", client_id),
                    ("redirect_uri", redirect_uri),
                    ("response_type", "code"),
                    ("scope", MICROSOFT_SCOPES),
                    ("state", state),
                    ("code_challenge", code_challenge),
                    ("code_challenge_method", "S256"),
                    ("response_mode", "query"),
                    ("prompt", "select_account"),
                ],
            )
            .map_err(|e| AppError::Auth(format!("Failed to build Microsoft auth URL: {e}")))?;
            Ok(url.into())
        }
        ProviderType::Local => Err(AppError::Validation(
            "Local accounts do not support OAuth".into(),
        )),
    }
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
}

#[derive(Deserialize)]
struct TokenErrorResponse {
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct GoogleUserInfo {
    email: String,
    name: Option<String>,
    picture: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MicrosoftUserInfo {
    id: String,
    mail: Option<String>,
    user_principal_name: Option<String>,
    display_name: Option<String>,
}

/// Manages OAuth2 PKCE loopback flows and transparent access token refreshes.
pub struct OAuthManager {
    config: OAuthConfig,
    http: reqwest::Client,
    refresh_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl fmt::Debug for OAuthManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthManager")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl OAuthManager {
    /// Creates an `OAuthManager` with explicit client configuration.
    pub fn new(config: OAuthConfig) -> Self {
        let http = build_hardened_http_client("https://");
        Self {
            config,
            http,
            refresh_locks: Mutex::new(HashMap::new()),
        }
    }

    /// Creates an `OAuthManager` loading client IDs from environment variables.
    pub fn from_env() -> Self {
        Self::new(OAuthConfig::from_env())
    }

    /// Starts an asynchronous OAuth2 PKCE flow using a loopback HTTP server on `127.0.0.1:0`.
    ///
    /// Opens the system browser and returns `OAuthStartResult` immediately while the
    /// background task awaits the callback, exchanges the code, saves credentials in the
    /// keyring, upserts the account in `store`, and emits `auth-completed`.
    pub async fn start_flow(
        &self,
        provider: ProviderType,
        store: Arc<dyn SyncStore>,
        token_store: Arc<dyn TokenStore>,
        emitter: Arc<dyn SyncEventEmitter>,
        post_auth_sync: Option<Arc<SyncCoordinator>>,
    ) -> AppResult<OAuthStartResult> {
        let client_id = self.config.client_id_for(provider)?.to_string();

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| AppError::Network(format!("Failed to bind OAuth loopback port: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| AppError::Network(format!("Failed to inspect loopback port: {e}")))?
            .port();
        let redirect_uri = format!("http://localhost:{port}");

        let (code_verifier, code_challenge) = generate_pkce_pair();
        let state = generate_state();
        let auth_url =
            build_authorize_url(provider, &client_id, &redirect_uri, &state, &code_challenge)?;

        tauri_plugin_opener::open_url(auth_url.as_str(), None::<&str>).map_err(|e| {
            AppError::Os(format!("Failed to open browser for authentication: {e}"))
        })?;

        let http = self.http.clone();
        let config = self.config.clone();
        let expected_state = state.clone();

        tauri::async_runtime::spawn(async move {
            let outcome = complete_oauth_callback(
                listener,
                provider,
                config,
                http,
                redirect_uri,
                expected_state,
                code_verifier,
                store,
                token_store,
            )
            .await;

            match outcome {
                Ok(account) => {
                    let account_id = account.id.clone();
                    tracing::info!(
                        provider = %provider.as_str(),
                        account_id = %account_id,
                        "OAuth flow completed"
                    );
                    emitter.emit_auth_completed(AuthCompletedPayload {
                        success: true,
                        account: Some(account),
                        provider,
                        error: None,
                    });

                    if let Some(coordinator) = post_auth_sync {
                        if let Err(sync_err) = coordinator.sync_now(Some(account_id.clone())).await
                        {
                            let safe_err = sanitize_for_log(&sync_err.to_string(), 240);
                            tracing::error!(
                                provider = %provider.as_str(),
                                account_id = %account_id,
                                error = %safe_err,
                                "Initial post-OAuth sync failed"
                            );
                        }
                    }
                }
                Err(err) => {
                    let safe_err = sanitize_for_log(&err.to_string(), 240);
                    tracing::error!(
                        provider = %provider.as_str(),
                        error = %safe_err,
                        "OAuth flow failed"
                    );
                    emitter.emit_auth_completed(AuthCompletedPayload {
                        success: false,
                        account: None,
                        provider,
                        error: Some(safe_err),
                    });
                }
            }
        });

        Ok(OAuthStartResult {
            provider,
            auth_url,
            state,
        })
    }

    /// Returns a valid access token, refreshing via `refresh_token` if expiring within 120s.
    pub async fn get_valid_access_token(
        &self,
        provider: ProviderType,
        account_id: &str,
        token_store: &dyn TokenStore,
    ) -> AppResult<String> {
        if provider == ProviderType::Local {
            return Err(AppError::Validation(
                "Local accounts do not have OAuth access tokens".into(),
            ));
        }

        let current = token_store.load_tokens(account_id)?.ok_or_else(|| {
            AppError::Auth(format!("No stored credentials for account {account_id}"))
        })?;

        if !token_needs_refresh(current.expires_at_utc.as_deref()) {
            return Ok(current.access_token);
        }

        let account_lock = self.account_refresh_lock(account_id).await;
        let _guard = account_lock.lock().await;

        // Re-check after acquiring lock in case another task already refreshed it.
        let latest = token_store.load_tokens(account_id)?.ok_or_else(|| {
            AppError::Auth(format!("No stored credentials for account {account_id}"))
        })?;
        if !token_needs_refresh(latest.expires_at_utc.as_deref()) {
            return Ok(latest.access_token);
        }

        let refresh_token = latest.refresh_token.clone().ok_or_else(|| {
            AppError::Auth("Missing refresh token; please sign in again".into())
        })?;

        let refreshed = self
            .refresh_access_token(provider, &refresh_token)
            .await?;
        let merged = StoredTokens {
            access_token: refreshed.access_token.clone(),
            refresh_token: refreshed.refresh_token.or(latest.refresh_token),
            expires_at_utc: refreshed.expires_at_utc,
        };
        token_store.save_tokens(account_id, &merged)?;

        Ok(merged.access_token)
    }

    async fn account_refresh_lock(&self, account_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.refresh_locks.lock().await;
        locks
            .entry(account_id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    async fn refresh_access_token(
        &self,
        provider: ProviderType,
        refresh_token: &str,
    ) -> AppResult<StoredTokens> {
        let client_id = self.config.client_id_for(provider)?;
        let (token_url, mut form) = match provider {
            ProviderType::Google => {
                let mut params = vec![
                    ("client_id", client_id.to_string()),
                    ("refresh_token", refresh_token.to_string()),
                    ("grant_type", "refresh_token".to_string()),
                ];
                if let Some(secret) = self.config.google_client_secret.as_deref() {
                    params.push(("client_secret", secret.to_string()));
                }
                (GOOGLE_TOKEN_URL, params)
            }
            ProviderType::Microsoft => {
                let params = vec![
                    ("client_id", client_id.to_string()),
                    ("refresh_token", refresh_token.to_string()),
                    ("grant_type", "refresh_token".to_string()),
                    ("scope", MICROSOFT_SCOPES.to_string()),
                ];
                (MICROSOFT_TOKEN_URL, params)
            }
            ProviderType::Local => {
                return Err(AppError::Validation(
                    "Local accounts do not support token refresh".into(),
                ));
            }
        };

        // Ensure `form` is consumed cleanly as borrowed slices.
        let form_refs: Vec<(&str, &str)> = form
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();

        let response = self
            .http
            .post(token_url)
            .form(&form_refs)
            .send()
            .await
            .map_err(|e| AppError::Network(format!("Token refresh request failed: {e}")))?;

        let _ = form.drain(..);
        parse_token_response(response).await
    }
}

fn token_needs_refresh(expires_at_utc: Option<&str>) -> bool {
    let Some(raw) = expires_at_utc else {
        return true;
    };
    let Ok(parsed) = DateTime::parse_from_rfc3339(raw) else {
        return true;
    };
    let expires_utc = parsed.with_timezone(&Utc);
    let threshold = Utc::now() + chrono::Duration::seconds(TOKEN_REFRESH_MARGIN_SECS);
    expires_utc <= threshold
}

async fn parse_token_response(response: reqwest::Response) -> AppResult<StoredTokens> {
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| AppError::Network(format!("Failed reading token response: {e}")))?;

    if !status.is_success() {
        let detail = serde_json::from_str::<TokenErrorResponse>(&body)
            .ok()
            .and_then(|err| match (err.error, err.error_description) {
                (Some(e), Some(d)) => Some(format!("{e}: {d}")),
                (Some(e), None) => Some(e),
                (None, Some(d)) => Some(d),
                (None, None) => None,
            })
            .map(|msg| sanitize_for_log(&msg, 240))
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));

        if status.as_u16() == 400 || status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(AppError::Auth(format!(
                "OAuth token request rejected: {detail}"
            )));
        }
        return Err(AppError::Network(format!(
            "OAuth token endpoint error ({}): {detail}",
            status.as_u16()
        )));
    }

    let parsed: TokenEndpointResponse = serde_json::from_str(&body)
        .map_err(|e| AppError::Auth(format!("Malformed token endpoint JSON: {e}")))?;

    let expires_at_utc = parsed
        .expires_in
        .map(|secs| (Utc::now() + chrono::Duration::seconds(secs)).to_rfc3339());

    Ok(StoredTokens {
        access_token: parsed.access_token,
        refresh_token: parsed.refresh_token,
        expires_at_utc,
    })
}

#[allow(clippy::too_many_arguments)]
async fn complete_oauth_callback(
    listener: TcpListener,
    provider: ProviderType,
    config: OAuthConfig,
    http: reqwest::Client,
    redirect_uri: String,
    expected_state: String,
    code_verifier: String,
    store: Arc<dyn SyncStore>,
    token_store: Arc<dyn TokenStore>,
) -> AppResult<Account> {
    let code = tokio::time::timeout(
        Duration::from_secs(CALLBACK_TIMEOUT_SECS),
        accept_callback_code(&listener, &expected_state),
    )
    .await
    .map_err(|_| AppError::Auth("OAuth login timed out after 180 seconds".into()))??;

    // Close the ephemeral loopback listener immediately after capturing the first valid callback.
    drop(listener);

    let tokens = exchange_code_for_tokens(
        &http,
        provider,
        &config,
        &code,
        &redirect_uri,
        &code_verifier,
    )
    .await?;

    let profile = fetch_user_profile(&http, provider, &tokens.access_token).await?;
    let account_id = profile.account_id;

    token_store.save_tokens(&account_id, &tokens)?;

    let existing = store.get_account(&account_id)?;
    let now = Utc::now().to_rfc3339();
    let account = Account {
        id: account_id,
        provider,
        email: profile.email,
        display_name: profile.display_name,
        avatar_url: profile.avatar_url,
        status: AccountStatus::Connected,
        last_sync_at: existing.as_ref().and_then(|a| a.last_sync_at.clone()),
        last_error: None,
        created_at: existing
            .map(|a| a.created_at)
            .unwrap_or_else(|| now),
    };

    store.upsert_account(&account)?;
    Ok(account)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let lhs = a.get(i).copied().unwrap_or(0);
        let rhs = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(lhs ^ rhs);
    }
    diff == 0
}

async fn accept_callback_code(listener: &TcpListener, expected_state: &str) -> AppResult<String> {
    for _attempt in 0..MAX_CALLBACK_REQUESTS {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|e| AppError::Network(format!("OAuth callback accept failed: {e}")))?;

        let mut buf = vec![0u8; 8192];
        let bytes_read = match tokio::time::timeout(
            Duration::from_secs(CALLBACK_READ_TIMEOUT_SECS),
            stream.read(&mut buf),
        )
        .await
        {
            Ok(Ok(n)) => n,
            Ok(Err(e)) => {
                return Err(AppError::Network(format!(
                    "Failed reading OAuth callback: {e}"
                )));
            }
            Err(_) => {
                let _ = write_html_response(
                    &mut stream,
                    400,
                    "Request Timeout",
                    "OAuth callback read timed out.",
                )
                .await;
                continue;
            }
        };
        let raw_request = String::from_utf8_lossy(&buf[..bytes_read]);

        let Some(request_line) = raw_request.lines().next() else {
            let _ = write_html_response(
                &mut stream,
                400,
                "Bad Request",
                "Invalid HTTP request received.",
            )
            .await;
            continue;
        };

        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("/");
        if !method.eq_ignore_ascii_case("GET") {
            let _ = write_html_response(
                &mut stream,
                405,
                "Method Not Allowed",
                "Only GET is allowed for OAuth callback.",
            )
            .await;
            continue;
        }

        let is_callback_path =
            target == "/" || target.starts_with("/?") || target.starts_with("/callback");
        if !is_callback_path {
            let _ = write_html_response(&mut stream, 404, "Not Found", "Not found.").await;
            continue;
        }

        let parsed_url = Url::parse(&format!("http://localhost{target}"))
            .map_err(|e| AppError::Auth(format!("Malformed OAuth callback URL: {e}")))?;

        let params: HashMap<String, String> = parsed_url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        if let Some(err_code) = params.get("error") {
            let desc = params
                .get("error_description")
                .map(String::as_str)
                .unwrap_or(err_code.as_str());
            let _ = write_html_response(
                &mut stream,
                400,
                "Authentication Failed",
                &format!("Authorization error: {}", escape_html(desc)),
            )
            .await;
            return Err(AppError::Auth(format!(
                "OAuth error: {}",
                sanitize_for_log(desc, 200)
            )));
        }

        let state = params.get("state").map(String::as_str).unwrap_or("");
        if !constant_time_eq(state.as_bytes(), expected_state.as_bytes()) {
            let _ = write_html_response(
                &mut stream,
                400,
                "Invalid State",
                "Security check failed (state mismatch). Please try signing in again.",
            )
            .await;
            return Err(AppError::Auth("OAuth state verification failed".into()));
        }

        let Some(code) = params.get("code").filter(|c| !c.is_empty()).cloned() else {
            let _ = write_html_response(
                &mut stream,
                400,
                "Missing Code",
                "Authorization code was not present in the callback.",
            )
            .await;
            return Err(AppError::Auth("Missing OAuth authorization code".into()));
        };

        let _ = write_html_response(
            &mut stream,
            200,
            "Connected to Chronos",
            "Authentication succeeded. You may close this browser tab and return to Chronos.",
        )
        .await;

        return Ok(code);
    }

    Err(AppError::Auth(
        "Exceeded maximum local OAuth callback requests without valid authorization".into(),
    ))
}

async fn write_html_response(
    stream: &mut tokio::net::TcpStream,
    status_code: u16,
    heading: &str,
    message: &str,
) -> std::io::Result<()> {
    let status_text = match status_code {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };

    let body = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{heading}</title>\
        <style>body{{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;\
        display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;\
        background:#f5f5f7;color:#1d1d1f;}}\
        .card{{background:#fff;padding:32px 36px;border-radius:14px;\
        box-shadow:0 8px 30px rgba(0,0,0,0.08);max-width:420px;text-align:center;}}\
        h1{{font-size:20px;margin:0 0 10px;}}p{{font-size:14px;color:#555;margin:0;}}</style>\
        </head><body><div class=\"card\"><h1>{heading}</h1><p>{message}</p></div></body></html>"
    );

    let response = format!(
        "HTTP/1.1 {status_code} {status_text}\r\n\
        Content-Type: text/html; charset=utf-8\r\n\
        Cache-Control: no-store\r\n\
        Pragma: no-cache\r\n\
        X-Content-Type-Options: nosniff\r\n\
        X-Frame-Options: DENY\r\n\
        Referrer-Policy: no-referrer\r\n\
        Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
        Content-Length: {}\r\n\
        Connection: close\r\n\r\n{body}",
        body.len()
    );

    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

async fn exchange_code_for_tokens(
    http: &reqwest::Client,
    provider: ProviderType,
    config: &OAuthConfig,
    code: &str,
    redirect_uri: &str,
    code_verifier: &str,
) -> AppResult<StoredTokens> {
    let client_id = config.client_id_for(provider)?;
    let mut form = match provider {
        ProviderType::Google => {
            let mut params = vec![
                ("code", code.to_string()),
                ("client_id", client_id.to_string()),
                ("redirect_uri", redirect_uri.to_string()),
                ("code_verifier", code_verifier.to_string()),
                ("grant_type", "authorization_code".to_string()),
            ];
            if let Some(secret) = config.google_client_secret.as_deref() {
                params.push(("client_secret", secret.to_string()));
            }
            params
        }
        ProviderType::Microsoft => {
            vec![
                ("code", code.to_string()),
                ("client_id", client_id.to_string()),
                ("redirect_uri", redirect_uri.to_string()),
                ("code_verifier", code_verifier.to_string()),
                ("grant_type", "authorization_code".to_string()),
                ("scope", MICROSOFT_SCOPES.to_string()),
            ]
        }
        ProviderType::Local => {
            return Err(AppError::Validation(
                "Local accounts do not exchange OAuth codes".into(),
            ));
        }
    };
    let token_url = match provider {
        ProviderType::Google => GOOGLE_TOKEN_URL,
        ProviderType::Microsoft => MICROSOFT_TOKEN_URL,
        ProviderType::Local => return Err(AppError::Validation("Local accounts do not use OAuth".into())),
    };

    let form_refs: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let response = http
        .post(token_url)
        .form(&form_refs)
        .send()
        .await
        .map_err(|e| AppError::Network(format!("OAuth code exchange failed: {e}")))?;

    for (_, v) in &mut form {
        v.clear();
    }
    parse_token_response(response).await
}

struct UserProfile {
    account_id: String,
    email: String,
    display_name: String,
    avatar_url: Option<String>,
}

async fn fetch_user_profile(
    http: &reqwest::Client,
    provider: ProviderType,
    access_token: &str,
) -> AppResult<UserProfile> {
    match provider {
        ProviderType::Google => {
            let response = http
                .get(GOOGLE_USERINFO_URL)
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|e| AppError::Network(format!("Google userinfo failed: {e}")))?;
            if !response.status().is_success() {
                return Err(AppError::Auth(format!(
                    "Google userinfo returned HTTP {}",
                    response.status().as_u16()
                )));
            }
            let info: GoogleUserInfo = response
                .json()
                .await
                .map_err(|e| AppError::Auth(format!("Invalid Google userinfo JSON: {e}")))?;
            let email_norm = info.email.trim().to_lowercase();
            Ok(UserProfile {
                account_id: format!("google:{email_norm}"),
                email: info.email,
                display_name: info.name.unwrap_or_else(|| email_norm.clone()),
                avatar_url: info.picture,
            })
        }
        ProviderType::Microsoft => {
            let response = http
                .get(MICROSOFT_USERINFO_URL)
                .bearer_auth(access_token)
                .send()
                .await
                .map_err(|e| AppError::Network(format!("Microsoft Graph /me failed: {e}")))?;
            if !response.status().is_success() {
                return Err(AppError::Auth(format!(
                    "Microsoft Graph /me returned HTTP {}",
                    response.status().as_u16()
                )));
            }
            let info: MicrosoftUserInfo = response
                .json()
                .await
                .map_err(|e| AppError::Auth(format!("Invalid Microsoft /me JSON: {e}")))?;
            let email = info
                .mail
                .filter(|s| !s.trim().is_empty())
                .or(info.user_principal_name)
                .unwrap_or_else(|| format!("{}@outlook.com", info.id));
            let key = if !info.id.trim().is_empty() {
                info.id.trim().to_lowercase()
            } else {
                email.trim().to_lowercase()
            };
            Ok(UserProfile {
                account_id: format!("microsoft:{key}"),
                display_name: info.display_name.unwrap_or_else(|| email.clone()),
                email,
                avatar_url: None,
            })
        }
        ProviderType::Local => Err(AppError::Validation(
            "Local accounts do not have remote profiles".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_pair_follows_rfc7636_s256() {
        let (verifier, challenge) = generate_pkce_pair();
        assert!(verifier.len() >= 43 && verifier.len() <= 128);
        assert!(!verifier.contains('='));
        assert!(!verifier.contains('+'));
        assert!(!verifier.contains('/'));

        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert_eq!(challenge, expected);
        assert_ne!(verifier, challenge);
    }

    #[test]
    fn state_is_unique_and_url_safe() {
        let s1 = generate_state();
        let s2 = generate_state();
        assert_ne!(s1, s2);
        assert!(!s1.is_empty());
        assert!(!s1.contains('='));
    }

    #[test]
    fn microsoft_authorize_url_uses_common_authority_and_required_scopes() {
        let url = build_authorize_url(
            ProviderType::Microsoft,
            "ms-client-123",
            "http://localhost:54321",
            "state-abc",
            "challenge-xyz",
        )
        .expect("build microsoft url");

        assert!(url.starts_with("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?"));
        assert_eq!(
            MICROSOFT_TOKEN_URL,
            "https://login.microsoftonline.com/common/oauth2/v2.0/token"
        );
        let parsed = Url::parse(&url).expect("parse url");
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        assert_eq!(params.get("client_id").map(String::as_str), Some("ms-client-123"));
        assert_eq!(
            params.get("redirect_uri").map(String::as_str),
            Some("http://localhost:54321")
        );
        assert_eq!(params.get("code_challenge_method").map(String::as_str), Some("S256"));
        assert_eq!(params.get("prompt").map(String::as_str), Some("select_account"));
        assert_eq!(
            params.get("scope").map(String::as_str),
            Some("openid profile email offline_access User.Read Calendars.ReadWrite")
        );
    }

    #[test]
    fn google_authorize_url_requests_offline_consent() {
        let url = build_authorize_url(
            ProviderType::Google,
            "goog-client-123",
            "http://localhost:54321",
            "state-abc",
            "challenge-xyz",
        )
        .expect("build google url");

        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        let parsed = Url::parse(&url).expect("parse url");
        let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        assert_eq!(params.get("access_type").map(String::as_str), Some("offline"));
        assert_eq!(params.get("prompt").map(String::as_str), Some("consent"));
        assert_eq!(
            params.get("scope").map(String::as_str),
            Some("openid email profile https://www.googleapis.com/auth/calendar")
        );
    }

    #[test]
    fn token_refresh_margin_triggers_within_120_seconds() {
        assert!(token_needs_refresh(None));
        assert!(token_needs_refresh(Some("invalid-date")));

        let soon = (Utc::now() + chrono::Duration::seconds(60)).to_rfc3339();
        assert!(token_needs_refresh(Some(&soon)));

        let later = (Utc::now() + chrono::Duration::seconds(600)).to_rfc3339();
        assert!(!token_needs_refresh(Some(&later)));
    }

    #[test]
    fn constant_time_eq_compares_bytes_accurately() {
        assert!(constant_time_eq(b"abc-123", b"abc-123"));
        assert!(!constant_time_eq(b"abc-123", b"abc-124"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    #[tokio::test]
    async fn accept_callback_code_rejects_csrf_mismatch_and_non_get_and_accepts_valid_code() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // 1) State mismatch -> Auth error
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let client_task = tokio::spawn(async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect");
            stream
                .write_all(b"GET /?code=abc&state=wrong HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .expect("write");
            let mut resp = Vec::new();
            let _ = stream.read_to_end(&mut resp).await;
            String::from_utf8_lossy(&resp).to_string()
        });
        let err = accept_callback_code(&listener, "expected-state")
            .await
            .expect_err("mismatch must fail");
        assert!(matches!(err, AppError::Auth(_)));
        let resp_str = client_task.await.expect("join");
        assert!(resp_str.contains("400 Bad Request"));
        assert!(resp_str.contains("X-Frame-Options: DENY"));

        // 2) POST ignored (405), then valid GET accepted
        let listener2 = TcpListener::bind("127.0.0.1:0").await.expect("bind2");
        let port2 = listener2.local_addr().expect("addr2").port();
        let client_task2 = tokio::spawn(async move {
            let mut s1 = tokio::net::TcpStream::connect(("127.0.0.1", port2))
                .await
                .expect("connect1");
            s1.write_all(b"POST /?code=bad&state=expected HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .expect("write1");
            let mut r1 = Vec::new();
            let _ = s1.read_to_end(&mut r1).await;

            let mut s2 = tokio::net::TcpStream::connect(("127.0.0.1", port2))
                .await
                .expect("connect2");
            s2.write_all(b"GET /?code=auth-code-99&state=expected HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .expect("write2");
            let mut r2 = Vec::new();
            let _ = s2.read_to_end(&mut r2).await;
            (
                String::from_utf8_lossy(&r1).to_string(),
                String::from_utf8_lossy(&r2).to_string(),
            )
        });
        let code = accept_callback_code(&listener2, "expected")
            .await
            .expect("valid callback succeeds");
        assert_eq!(code, "auth-code-99");
        let (r1, r2) = client_task2.await.expect("join2");
        assert!(r1.contains("405 Method Not Allowed"));
        assert!(r2.contains("200 OK"));
        assert!(r2.contains("Cache-Control: no-store"));
    }
}
