// SPDX-License-Identifier: GPL-3.0-or-later
// File: ./src/client/core.rs
/*
File: ./src/client/core.rs

Core networking and high-level CalDAV client APIs.

This file focuses on:
- Constructing the HTTP/CalDAV client
- High-level operations (connect_with_fallback, discover, fetch tasks,
  create/update/delete wrappers that journal + trigger sync)
- Utilities used across the client

Journal processing and low-level sync step implementations (handle_create,
handle_update, handle_delete, handle_move, sync_journal, conflict resolution,
etc.) have been moved into `src/client/sync.rs` to reduce duplication and keep
responsibilities clear.
*/

use crate::cache::Cache;

use crate::client::auth::{Auth, DynamicAuthLayer};
use crate::client::cert::NoVerifier;
use crate::client::middleware::{UserAgentLayer, UserAgentService};
use crate::config::Config;
use crate::context::AppContext;
use crate::journal::{Action, Journal};
use crate::model::{CalendarListEntry, IcsAdapter, Task};
use crate::storage::{LocalCalendarRegistry, LocalStorage};

use http::{Request, StatusCode};
use libdav::caldav::{FindCalendarHomeSet, FindCalendars, GetCalendarResources};
use libdav::dav::{Delete, GetProperty, ListResources, Propfind, PutResource};
use libdav::dav::{WebDavClient, WebDavError};
use libdav::{CalDavClient, PropertyName, names};
use roxmltree::Document;

use anyhow;
use std::net::ToSocketAddrs;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
use futures::stream::{self, StreamExt};
use http::Uri;
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[cfg(not(target_os = "android"))]
use rustls_native_certs;

use tower_layer::Layer;

// Re-exports used elsewhere in the crate
pub const GET_CTAG: PropertyName =
    PropertyName::from_static("http://calendarserver.org/ns/", "getctag");
pub const APPLE_COLOR: PropertyName =
    PropertyName::from_static("http://apple.com/ns/ical/", "calendar-color");

use crate::client::FollowRedirectLayer;
use crate::client::FollowRedirectService;
use crate::client::TimeoutService;
use crate::client::auth::DynamicAuthService;
use tower_http::decompression::DecompressionLayer;

// Backstop timeout for a single logical HTTP request (including all redirect
// hops). Without it a hung server can stall a request forever, which would
// also hold the cross-process sync lock indefinitely.
const HTTP_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

// Concrete HttpsClient type used throughout the crate. This is a TimeoutService
// wrapper around the FollowRedirect -> DynamicAuthService -> UserAgentService ->
// Decompression -> hyper Client stack.
pub(crate) type HttpsClient = TimeoutService<
    FollowRedirectService<
        DynamicAuthService<
            UserAgentService<
                tower_http::decompression::Decompression<
                    Client<
                        hyper_rustls::HttpsConnector<
                            hyper_util::client::legacy::connect::HttpConnector,
                        >,
                        String,
                    >,
                >,
            >,
        >,
    >,
>;

// -----------------------------
// Test hooks (test-only)
// These are provided so unit/integration tests can inject deterministic
// behavior into network/fetch paths. Kept in this module so tests that refer
// to `cfait::client::core::test_hooks::...` keep working.
#[cfg(any(test, feature = "test_hooks"))]
pub mod test_hooks {
    use super::Task;
    use crate::journal::Action;
    use std::sync::{Mutex, OnceLock};

    pub type FetchRemoteHook =
        Box<dyn Fn(&str) -> Result<Option<Task>, String> + Send + Sync + 'static>;
    pub type ForceSyncErrorHook =
        Box<dyn Fn(&Action) -> Option<anyhow::Error> + Send + Sync + 'static>;

    /// Test hook to simulate fetch_remote_task responses in unit tests.
    pub static TEST_FETCH_REMOTE_HOOK: OnceLock<Mutex<Option<FetchRemoteHook>>> = OnceLock::new();

    /// Test hook to force a synthetic sync error for a given Action during tests.
    pub static TEST_FORCE_SYNC_ERROR: OnceLock<Mutex<Option<ForceSyncErrorHook>>> = OnceLock::new();
}

#[cfg(any(test, feature = "test_hooks"))]
pub use test_hooks::{
    FetchRemoteHook, ForceSyncErrorHook, TEST_FETCH_REMOTE_HOOK, TEST_FORCE_SYNC_ERROR,
};

// -----------------------------
// Settings sync: custom WebDAV properties (namespace http://trougnouf.com/ns/cfait/)
// -----------------------------

/// Failure classification for a PROPPATCH of custom properties.
#[derive(Debug)]
pub(crate) enum PropWriteError {
    /// The server rejected the write (4xx). Custom properties are not
    /// supported on this calendar; callers should fall back to object storage.
    Rejected(StatusCode, String),
    /// Transient failure (network error, 5xx). Retry on the next sync cycle.
    Transient(String),
}

/// Outcome of the custom-property support probe.
#[derive(Debug)]
pub(crate) enum ProbeResult {
    Supported,
    Unsupported(String),
    Transient(String),
}

/// Build a D:propertyupdate body with properties in the Cfait namespace.
fn build_propertyupdate_body(sets: &[(String, String)], removes: &[String]) -> String {
    let set_props: Vec<String> = sets
        .iter()
        .map(|(name, value)| format!("<CF:{name}>{}</CF:{name}>", xml_escape(value)))
        .collect();
    let set_block = if set_props.is_empty() {
        String::new()
    } else {
        format!("<D:set><D:prop>{}</D:prop></D:set>", set_props.join(""))
    };
    let remove_props: Vec<String> = removes.iter().map(|name| format!("<CF:{name}/>")).collect();
    let remove_block = if remove_props.is_empty() {
        String::new()
    } else {
        format!(
            "<D:remove><D:prop>{}</D:prop></D:remove>",
            remove_props.join("")
        )
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8" ?>
<D:propertyupdate xmlns:D="DAV:" xmlns:CF="{}">{}{}</D:propertyupdate>"#,
        crate::config::CFAIT_NS,
        set_block,
        remove_block
    )
}

/// Extract the numeric HTTP status from a propstat status line (e.g. "HTTP/1.1 200 OK").
fn propstat_http_code(status_text: &str) -> Option<u16> {
    status_text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
}

pub(crate) fn strip_host(href: &str) -> String {
    if href.starts_with("local://") {
        return href.to_string();
    }
    if let Ok(uri) = href.parse::<Uri>()
        && (uri.scheme().is_some() || uri.authority().is_some())
    {
        let path = uri.path();
        if path.is_empty() {
            return href.to_string();
        }
        return uri
            .path_and_query()
            .map(|pq| pq.as_str().to_string())
            .unwrap_or_else(|| path.to_string());
    }
    href.to_string()
}

/// Returns true when `filename` is a companion event file belonging to the
/// task with the given uid. The match must respect the uid boundary: a plain
/// `starts_with` on the uid prefix would also claim files of tasks whose uid
/// is a prefix of this one (e.g. "abc" vs "abcd"), letting one task's
/// cleanup delete another task's events.
fn is_companion_event_file(uid: &str, filename: &str) -> bool {
    let plain = format!("evt-{}.ics", uid);
    let prefixed = format!("evt-{}-", uid);
    filename == plain || (filename.starts_with(&prefixed) && filename.ends_with(".ics"))
}

/// Calendar directory (with trailing slash) that holds the companion events
/// for `task`. Prefers the calendar href; falls back to the parent of the
/// task href for calendar hrefs without a trailing slash.
fn companion_event_dir(task: &Task) -> String {
    if task.calendar_href.ends_with('/') {
        return task.calendar_href.clone();
    }
    let p = strip_host(&task.href);
    match p.rfind('/') {
        Some(idx) => p[..=idx].to_string(),
        None => task.calendar_href.clone(),
    }
}

// -----------------------------
// Local (LAN) address preference.
//
// `Config::local_url` names an alternate address of the same CalDAV server
// that is only reachable on the local network. When it answers, it is
// preferred over `url`, so devices keep syncing without a VPN tunnel; when it
// does not, `url` is used unchanged. The reachability decision is cached
// briefly so frequent client constructions do not re-probe.

/// How long a reachability decision for `local_url` stays valid.
const LOCAL_URL_PROBE_TTL: std::time::Duration = std::time::Duration::from_secs(60);
/// Upper bound for one TCP connect attempt against `local_url`.
const LOCAL_URL_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

/// Cached `(local_url, probed_at, reachable)` decision.
static LOCAL_URL_PROBE: std::sync::Mutex<Option<(String, std::time::Instant, bool)>> =
    std::sync::Mutex::new(None);

/// Extract `(host, port)` from an http(s) CalDAV URL. IPv6 literals must be
/// bracketed. Returns `None` for anything that is not http(s) or has no host.
fn host_port_of(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let default_port = if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split('/').next()?;
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse().ok())
            .unwrap_or(default_port);
        return Some((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Some((host.to_string(), port.parse().ok()?)),
        None => Some((authority.to_string(), default_port)),
    }
}

/// Try a bounded TCP connect against the host:port of `local_url`.
fn probe_local_url(local_url: &str) -> bool {
    let Some((host, port)) = host_port_of(local_url) else {
        return false;
    };
    let mut cache = LOCAL_URL_PROBE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_url, at, reachable)) = cache.as_ref()
        && cached_url == local_url
        && at.elapsed() < LOCAL_URL_PROBE_TTL
    {
        return *reachable;
    }
    let reachable = (host.as_str(), port)
        .to_socket_addrs()
        .map(|mut addrs| {
            addrs.any(|addr| {
                std::net::TcpStream::connect_timeout(&addr, LOCAL_URL_PROBE_TIMEOUT).is_ok()
            })
        })
        .unwrap_or(false);
    *cache = Some((local_url.to_string(), std::time::Instant::now(), reachable));
    reachable
}

/// Pick the base URL for a new client: `config.local_url` when set and
/// reachable, otherwise `url`. The reachability oracle is injectable for tests.
fn resolve_preferred_url_with(
    config: &Config,
    url: &str,
    reachable: impl Fn(&str) -> bool,
) -> String {
    if config.local_url.is_empty() || config.local_url == url || url.is_empty() {
        return url.to_string();
    }
    if reachable(&config.local_url) {
        log::info!(
            "using local CalDAV address {} (primary: {})",
            config.local_url,
            url
        );
        config.local_url.clone()
    } else {
        url.to_string()
    }
}

fn resolve_preferred_url(config: &Config, url: &str) -> String {
    resolve_preferred_url_with(config, url, probe_local_url)
}

/// Strip any userinfo (credentials) from a URL so it can be shown in
/// messages and logs without leaking secrets.
fn redact_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, format!("/{path}")),
        None => (rest, String::new()),
    };
    match authority.rsplit_once('@') {
        Some((_, host)) => format!("{scheme}://{host}{path}"),
        None => url.to_string(),
    }
}

/// Query `path` for the DAV `current-user-principal` property
/// (PROPFIND, Depth 0). Returns the principal path on success.
///
/// "Not here" style answers (207 without the property, 403/404/405/501) are
/// reported as `Ok(None)` so callers can try the next candidate path:
/// servers like Nextcloud deliberately answer 405 to DAV methods on their
/// web root. Transport-level failures are returned as errors.
async fn query_current_user_principal(
    client: &CalDavClient<HttpsClient>,
    path: &str,
) -> anyhow::Result<Option<String>> {
    let result = client
        .request(libdav::dav::FindPropertyHrefs::new(
            path,
            &names::CURRENT_USER_PRINCIPAL,
        ))
        .await;
    match result {
        Ok(response) => Ok(response
            .hrefs
            .into_iter()
            .next()
            .map(|uri| uri.path().to_string())),
        Err(WebDavError::BadStatusCode(status))
            if matches!(status.as_u16(), 403 | 404 | 405 | 501) =>
        {
            log::debug!("PROPFIND current-user-principal on {path} answered {status}");
            Ok(None)
        }
        Err(e) => Err(anyhow::anyhow!(e)),
    }
}

/// Locate the current-user-principal without ever failing on the web root.
///
/// libdav's `find_current_user_principal` queries the base URL and then the
/// server root `/`; servers such as Nextcloud deliberately answer 405 to
/// DAV methods on `/` (to prevent mounting the web UI root), which libdav
/// reports as a hard error. Instead, walk up from the configured base path
/// through its ancestors and finally try `/.well-known/caldav` (RFC 6764;
/// the redirect layer follows e.g. Nextcloud's 301 to `/remote.php/dav/`).
/// Returns the principal path, or `None` when no candidate exposes one.
async fn find_current_user_principal(
    client: &CalDavClient<HttpsClient>,
) -> anyhow::Result<Option<String>> {
    let base_path = client.base_url().path().to_string();
    let mut candidates: Vec<String> = Vec::new();
    let mut p = base_path.trim_end_matches('/').to_string();
    loop {
        candidates.push(if p.is_empty() {
            "/".to_string()
        } else {
            format!("{p}/")
        });
        if p.is_empty() {
            break;
        }
        match p.rfind('/') {
            Some(0) | None => p.clear(),
            Some(i) => p.truncate(i),
        }
    }
    candidates.push("/.well-known/caldav".to_string());

    for path in &candidates {
        if let Some(principal) = query_current_user_principal(client, path).await? {
            return Ok(Some(principal));
        }
    }
    Ok(None)
}

// -----------------------------
// High-level RustyClient - network construction and high-level APIs.
// Lower-level sync steps are implemented in src/client/sync.rs (impl RustyClient there).
#[derive(Clone, Debug)]
pub struct RustyClient {
    pub client: Option<CalDavClient<HttpsClient>>,
    pub ctx: Arc<dyn AppContext>,
}

impl RustyClient {
    // Minimal standalone PEM parser for injecting client certs without large dependency chains
    fn parse_pem(content: &str, tags: &[&str]) -> Vec<Vec<u8>> {
        let mut results = Vec::new();
        let mut in_block = false;
        let mut b64 = String::new();
        let mut current_tag = "";

        for line in content.lines() {
            let l = line.trim();
            if !in_block {
                for tag in tags {
                    let start = format!("-----BEGIN {}-----", tag);
                    if l == start {
                        in_block = true;
                        b64.clear();
                        current_tag = *tag;
                        break;
                    }
                }
            } else {
                let end = format!("-----END {}-----", current_tag);
                if l == end {
                    in_block = false;
                    use base64::Engine;
                    if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&b64) {
                        results.push(decoded);
                    }
                } else {
                    b64.push_str(l);
                }
            }
        }
        results
    }

    /// Build a rustls client-config builder with the appropriate trust
    /// anchors: native roots (webpki-roots on Android), or a no-verify
    /// verifier when `insecure` is set.
    pub(crate) fn root_tls_builder(
        insecure: bool,
    ) -> anyhow::Result<rustls::ConfigBuilder<rustls::ClientConfig, rustls::client::WantsClientCert>>
    {
        let tls_config_builder = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()?;
        let builder_with_roots = if insecure {
            tls_config_builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(NoVerifier))
        } else {
            #[cfg(not(target_os = "android"))]
            {
                static ROOT_STORE: std::sync::OnceLock<rustls::RootCertStore> =
                    std::sync::OnceLock::new();
                let root_store = ROOT_STORE.get_or_init(|| {
                    let mut store = rustls::RootCertStore::empty();
                    let result = rustls_native_certs::load_native_certs();
                    store.add_parsable_certificates(result.certs);
                    store
                });

                if root_store.is_empty() {
                    return Err(anyhow::anyhow!(rust_i18n::t!("error_no_certs").to_string()));
                }
                tls_config_builder.with_root_certificates(root_store.clone())
            }

            #[cfg(target_os = "android")]
            {
                let mut root_store = rustls::RootCertStore::empty();
                root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                tls_config_builder.with_root_certificates(root_store)
            }
        };
        Ok(builder_with_roots)
    }

    /// Construct a new client with username/password (Basic/Digest) auth.
    /// If `url` is empty, this returns an "offline" client
    /// (client == None) which is used for local-only operations.
    pub fn new(
        ctx: Arc<dyn AppContext>,
        url: &str,
        user: &str,
        pass: &str,
        insecure: bool,
        client_type: Option<&str>,
    ) -> anyhow::Result<Self> {
        Self::new_auth(ctx, url, Auth::basic(user, pass), insecure, client_type)
    }

    /// Construct a new client with an explicit auth scheme.
    /// If `url` is empty, this returns an "offline" client
    /// (client == None) which is used for local-only operations.
    pub fn new_auth(
        ctx: Arc<dyn AppContext>,
        url: &str,
        auth: Auth,
        insecure: bool,
        client_type: Option<&str>,
    ) -> anyhow::Result<Self> {
        if url.is_empty() {
            return Ok(Self { client: None, ctx });
        }
        let config = crate::config::Config::load(ctx.as_ref()).unwrap_or_default();
        Self::new_auth_with_config(ctx, url, auth, insecure, client_type, &config)
    }

    /// Construct a new client from a saved config, resolving the auth scheme
    /// (basic / bearer / oidc) from `config.auth_mode`.
    pub fn from_config(
        ctx: Arc<dyn AppContext>,
        config: &Config,
        client_type: Option<&str>,
    ) -> anyhow::Result<Self> {
        if config.url.is_empty() {
            return Ok(Self { client: None, ctx });
        }
        let auth = Self::resolve_auth(config)?;
        Self::new_auth_with_config(
            ctx,
            &config.url,
            auth,
            config.allow_insecure_certs,
            client_type,
            config,
        )
    }

    /// Resolve the auth scheme to use for `config`.
    ///
    /// `basic` uses the username/password; `bearer` uses a stored token or
    /// the output of `password_command`; `oidc` loads the token bundle from
    /// the OS keyring (erroring when the user has not signed in yet).
    fn resolve_auth(config: &Config) -> anyhow::Result<Auth> {
        use crate::config::AuthMode;
        match config.auth_mode {
            AuthMode::Basic => Ok(Auth::basic(&config.username, &config.password)),
            AuthMode::Bearer => {
                let command = config
                    .password_command
                    .clone()
                    .filter(|c| !c.trim().is_empty());
                let token = match &command {
                    Some(cmd) => match Config::run_password_command(cmd) {
                        Ok(t) if !t.trim().is_empty() => t,
                        Ok(_) => config.password.clone(),
                        Err(e) => {
                            log::warn!(
                                "token command failed, falling back to the stored token: {e}"
                            );
                            config.password.clone()
                        }
                    },
                    None => config.password.clone(),
                };
                Ok(Auth::bearer(token, command))
            }
            AuthMode::Oidc => {
                let key = config.oidc_keyring_key();
                let bundle = crate::client::oidc::load_bundle(&key).ok_or_else(|| {
                    anyhow::anyhow!(rust_i18n::t!("error_oidc_not_signed_in").to_string())
                })?;
                Ok(Auth::oidc(Arc::new(
                    crate::client::oidc::TokenManager::new(bundle, Some(key)),
                )))
            }
        }
    }

    /// The actual client construction, shared by [`Self::new_auth`] and
    /// [`Self::from_config`].
    fn new_auth_with_config(
        ctx: Arc<dyn AppContext>,
        url: &str,
        auth: Auth,
        insecure: bool,
        client_type: Option<&str>,
        config: &Config,
    ) -> anyhow::Result<Self> {
        let url = resolve_preferred_url(config, url);
        let uri: Uri = url
            .parse()
            .map_err(|e: http::uri::InvalidUri| anyhow::anyhow!("Invalid URI: {}", e))?;

        let mut client_auth_cert = None;

        if let (Some(cert_path), Some(key_path)) =
            (&config.tls_client_cert_path, &config.tls_client_key_path)
            && !cert_path.is_empty()
            && !key_path.is_empty()
        {
            let cert_content = std::fs::read_to_string(cert_path)
                .map_err(|e| anyhow::anyhow!("Failed to read client cert: {}", e))?;
            let key_content = std::fs::read_to_string(key_path)
                .map_err(|e| anyhow::anyhow!("Failed to read client key: {}", e))?;

            let certs_der = Self::parse_pem(&cert_content, &["CERTIFICATE"]);
            if certs_der.is_empty() {
                return Err(anyhow::anyhow!(
                    "No valid PEM CERTIFICATE found in {}",
                    cert_path
                ));
            }
            let certs: Vec<rustls::pki_types::CertificateDer<'static>> = certs_der
                .into_iter()
                .map(|b| rustls::pki_types::CertificateDer::from(b).into_owned())
                .collect();

            let mut keys_der = Self::parse_pem(&key_content, &["PRIVATE KEY"]);
            let mut key_der = None;

            if !keys_der.is_empty() {
                key_der = Some(rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(keys_der.remove(0)),
                ));
            } else {
                keys_der = Self::parse_pem(&key_content, &["RSA PRIVATE KEY"]);
                if !keys_der.is_empty() {
                    key_der = Some(rustls::pki_types::PrivateKeyDer::Pkcs1(
                        rustls::pki_types::PrivatePkcs1KeyDer::from(keys_der.remove(0)),
                    ));
                } else {
                    keys_der = Self::parse_pem(&key_content, &["EC PRIVATE KEY"]);
                    if !keys_der.is_empty() {
                        key_der = Some(rustls::pki_types::PrivateKeyDer::Sec1(
                            rustls::pki_types::PrivateSec1KeyDer::from(keys_der.remove(0)),
                        ));
                    }
                }
            }

            let key = key_der
                .ok_or_else(|| anyhow::anyhow!("No valid PEM PRIVATE KEY found in {}", key_path))?;
            client_auth_cert = Some((certs, key));
        }

        let builder_with_roots = Self::root_tls_builder(insecure)?;

        let tls_config = if let Some((certs, key)) = client_auth_cert {
            builder_with_roots
                .with_client_auth_cert(certs, key)
                .map_err(|e| anyhow::anyhow!("Failed to set client auth cert: {}", e))?
        } else {
            builder_with_roots.with_no_client_auth()
        };

        let https_connector = HttpsConnectorBuilder::new()
            .with_tls_config(tls_config)
            .https_or_http()
            .enable_http1()
            .build();

        let http_client = Client::builder(TokioExecutor::new()).build(https_connector);
        let decomp_client = DecompressionLayer::new().layer(http_client);

        // Build a deterministic User-Agent string
        let version = env!("CARGO_PKG_VERSION");
        let ua_string = if let Some(ctype) = client_type {
            format!("Cfait/{} ({})", version, ctype)
        } else {
            format!("Cfait/{}", version)
        };

        let ua_client = UserAgentLayer::new(ua_string).layer(decomp_client);
        let auth_client = DynamicAuthLayer::new(auth).layer(ua_client);
        let redirect_client = FollowRedirectLayer::new(10).layer(auth_client);
        let timeout_client = TimeoutService::new(redirect_client, HTTP_REQUEST_TIMEOUT);

        let webdav = WebDavClient::new(uri, timeout_client);
        let caldav = CalDavClient::new(webdav);

        Ok(Self {
            client: Some(caldav),
            ctx,
        })
    }

    /// Attempts to automatically discover the primary calendar for the user.
    /// Returns a path string on success.
    pub async fn discover_calendar(&self) -> anyhow::Result<String> {
        if let Some(client) = &self.client {
            let base_path = client.base_url().path().to_string();
            // Fast heuristic: if any resource in base path ends with .ics treat it as calendar root
            if let Ok(response) = client.request(ListResources::new(&base_path)).await
                && response.resources.iter().any(|r| r.href.ends_with(".ics"))
            {
                return Ok(base_path);
            }
            // Fallback to principal/home-set discovery
            if let Ok(Some(principal)) = find_current_user_principal(client).await
                && let Ok(response) = client.request(FindCalendarHomeSet::new(&principal)).await
                && let Some(home_url) = response.home_sets.first()
                && let Ok(cals_resp) = client.request(FindCalendars::new(home_url.path())).await
                && let Some(first) = cals_resp.calendars.first()
            {
                return Ok(first.href.clone());
            }
            Ok(base_path)
        } else {
            Err(anyhow::anyhow!("Offline"))
        }
    }

    /// The primary entry point for UIs to connect.
    /// This function handles connection, discovery, fallback to cache on error,
    /// and initial data loading.
    pub async fn connect_with_fallback(
        ctx: Arc<dyn AppContext>,
        config: Config,
        client_type: Option<&str>,
    ) -> anyhow::Result<(
        Self,
        Vec<CalendarListEntry>,
        Vec<Task>,
        Option<String>,
        Option<String>,
    )> {
        // Clone config so we can update/save if we detect an auto-corrected root.
        let mut config_for_saving = config.clone();

        let client = Self::from_config(ctx.clone(), &config, client_type)?;

        // Limit timeout to ensure a clean fallback in problematic scenarios.
        // If the queue is massive, we don't want to block the initial load forever.
        let store = Arc::new(tokio::sync::Mutex::new(crate::store::TaskStore::new(
            ctx.clone(),
        )));
        let client_container = Arc::new(tokio::sync::Mutex::new(Some(client.clone())));
        let controller =
            crate::controller::TaskController::new(store, client_container, ctx.clone());
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            controller.sync_and_update_store(),
        )
        .await;

        // Attempt to fetch calendars
        let (calendars, warning) = match client.get_calendars().await {
            Ok(c) => {
                if c.is_empty() {
                    let helpful_msg = rust_i18n::t!("error_no_calendars_found").to_string();
                    (c, Some(helpful_msg))
                } else {
                    let _ = Cache::save_calendars(client.ctx.as_ref(), &c);
                    (c, None)
                }
            }
            Err(e) => {
                let error_msg = e.to_string();
                let base_url = client
                    .client
                    .as_ref()
                    .map(|c| c.base_url().to_string())
                    .unwrap_or_else(|| config.url.clone());
                log::warn!(
                    "calendar discovery against {} failed: {}",
                    redact_url(&base_url),
                    error_msg
                );
                let mut specific_warning = None;
                if error_msg.contains("InvalidCertificate") {
                    return Err(anyhow::anyhow!(
                        "{}",
                        rust_i18n::t!("error_invalid_tls", error = error_msg)
                    ));
                }
                if error_msg.contains("Unauthorized")
                    || error_msg.contains("Forbidden")
                    || error_msg.contains("401")
                    || error_msg.contains("403")
                {
                    specific_warning = Some(rust_i18n::t!("error_auth_failed").to_string());
                } else if error_msg.contains("NotFound") || error_msg.contains("404") {
                    specific_warning = Some(rust_i18n::t!("error_404_not_found").to_string());
                } else if error_msg.contains("Method Not Allowed")
                    || error_msg.contains("405")
                    || error_msg.contains("Not Implemented")
                    || error_msg.contains("501")
                {
                    // The server answered, but rejected the WebDAV method —
                    // typically because the URL does not point at the DAV
                    // endpoint (Nextcloud's web root answers 405 to PROPFIND).
                    specific_warning = Some(
                        rust_i18n::t!("error_405_method_not_allowed", url = redact_url(&base_url))
                            .to_string(),
                    );
                } else if error_msg.contains("Timeout") || error_msg.contains("timed out") {
                    specific_warning = Some(rust_i18n::t!("error_timeout").to_string());
                }

                let cals = Cache::load_calendars(client.ctx.as_ref()).unwrap_or_default();

                let final_warning = specific_warning.unwrap_or_else(|| {
                    rust_i18n::t!("error_offline_fallback", error = error_msg.clone()).to_string()
                });

                (cals, Some(final_warning))
            }
        };

        // Determine active/default calendar href (if configured)
        let mut active_href: Option<String> = None;
        if let Some(def_cal) = &config.default_calendar
            && let Some(found) = calendars
                .iter()
                .find(|c| c.name == *def_cal || c.href == *def_cal)
        {
            active_href = Some(found.href.clone());
        }

        let mut needs_config_save = false;

        if active_href.is_none()
            && warning.is_none()
            && let Ok(href) = client.discover_calendar().await
        {
            active_href = Some(href.clone());
            config_for_saving.default_calendar = Some(href);
            needs_config_save = true;
        }

        if needs_config_save {
            let ctx_clone = client.ctx.clone();
            tokio::spawn(async move {
                if let Err(e) = config_for_saving.save(ctx_clone.as_ref()) {
                    log::warn!("Failed to auto-save config corrections: {}", e);
                }
            });
        }

        // If no warning, fetch tasks for the active calendar (best-effort)
        let tasks = if warning.is_none() {
            if let Some(ref h) = active_href {
                client.get_tasks(h).await.unwrap_or_default()
            } else {
                vec![]
            }
        } else if let Some(ref h) = active_href {
            // Fallback: load tasks from cache + apply journal if present
            let (mut t, _) = Cache::load(client.ctx.as_ref(), h).unwrap_or((vec![], None));
            Journal::apply_to_tasks(client.ctx.as_ref(), &mut t, h);
            t
        } else {
            vec![]
        };

        Ok((client, calendars, tasks, active_href, warning))
    }

    // Helper to encapsulate the core discovery logic (used by get_calendars).
    // Discovery is always principal-based (current-user-principal -> home-set
    // -> depth-1 PROPFIND), which works regardless of the configured URL path.
    async fn perform_calendar_discovery(&self) -> anyhow::Result<Vec<CalendarListEntry>> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;

        let Some(principal) = find_current_user_principal(client).await? else {
            return Err(anyhow::anyhow!(
                rust_i18n::t!("error_no_principal").to_string()
            ));
        };

        let home_set_resp = client.request(FindCalendarHomeSet::new(&principal)).await?;

        let home_url = home_set_resp
            .home_sets
            .first()
            .ok_or_else(|| anyhow::anyhow!(rust_i18n::t!("error_no_home_set").to_string()))?;

        let body = r#"<?xml version="1.0" encoding="utf-8" ?>
<D:propfind xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav" xmlns:IC="http://apple.com/ns/ical/">
  <D:prop>
    <D:resourcetype/>
    <D:displayname/>
    <IC:calendar-color/>
    <C:supported-calendar-component-set/>
    <D:current-user-privilege-set/>
  </D:prop>
</D:propfind>"#;

        let req = http::Request::builder()
            .method("PROPFIND")
            .uri(client.webdav_client.relative_uri(home_url.path())?)
            .header("Content-Type", "application/xml; charset=utf-8")
            .header("Depth", "1")
            .body(body.to_string())?;

        let (parts, body_bytes) = client.webdav_client.request_raw(req).await?;

        if !parts.status.is_success() && parts.status != http::StatusCode::MULTI_STATUS {
            return Err(anyhow::anyhow!(
                "PROPFIND failed with status: {}",
                parts.status
            ));
        }

        let xml_str = std::str::from_utf8(&body_bytes)?;
        let doc = roxmltree::Document::parse(xml_str)?;
        let mut calendars = Vec::new();

        for response in doc
            .descendants()
            .filter(|n| n.tag_name().name().eq_ignore_ascii_case("response"))
        {
            let mut is_calendar = false;
            let mut href = String::new();
            let mut displayname = None;
            let mut color = None;
            let mut comps = Vec::new();
            let mut can_write = false;
            let mut has_privilege_set = false;

            for child in response.children() {
                let name = child.tag_name().name();
                if name.eq_ignore_ascii_case("href") {
                    href = child.text().unwrap_or("").to_string();
                } else if name.eq_ignore_ascii_case("propstat") {
                    let is_200 = child.children().any(|c| {
                        c.tag_name().name().eq_ignore_ascii_case("status")
                            && c.text().map(|s| s.contains("200")).unwrap_or(false)
                    });
                    if !is_200 {
                        continue;
                    }

                    for propstat_child in child.children() {
                        if propstat_child
                            .tag_name()
                            .name()
                            .eq_ignore_ascii_case("prop")
                        {
                            for prop in propstat_child.children() {
                                let prop_name = prop.tag_name().name();
                                if prop_name.eq_ignore_ascii_case("resourcetype") {
                                    for rt_child in prop.children() {
                                        if rt_child
                                            .tag_name()
                                            .name()
                                            .eq_ignore_ascii_case("calendar")
                                        {
                                            is_calendar = true;
                                        }
                                    }
                                } else if prop_name.eq_ignore_ascii_case("displayname") {
                                    displayname = prop.text().map(|s| s.to_string());
                                } else if prop_name.eq_ignore_ascii_case("calendar-color") {
                                    color = prop.text().map(|s| s.to_string());
                                } else if prop_name
                                    .eq_ignore_ascii_case("supported-calendar-component-set")
                                {
                                    for comp in prop.children() {
                                        if comp.tag_name().name().eq_ignore_ascii_case("comp")
                                            && let Some(comp_name) = comp.attribute("name")
                                        {
                                            comps.push(comp_name.to_uppercase());
                                        }
                                    }
                                } else if prop_name
                                    .eq_ignore_ascii_case("current-user-privilege-set")
                                {
                                    has_privilege_set = true;
                                    for priv_node in prop.children() {
                                        if priv_node
                                            .tag_name()
                                            .name()
                                            .eq_ignore_ascii_case("privilege")
                                        {
                                            for priv_child in priv_node.children() {
                                                let priv_name = priv_child.tag_name().name();
                                                if priv_name.eq_ignore_ascii_case("write")
                                                    || priv_name
                                                        .eq_ignore_ascii_case("write-content")
                                                    || priv_name.eq_ignore_ascii_case("bind")
                                                    || priv_name.eq_ignore_ascii_case("all")
                                                {
                                                    can_write = true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if !has_privilege_set {
                can_write = true;
            }

            let supports_vtodo = comps.iter().any(|c| c.eq_ignore_ascii_case("VTODO"));
            let supports_vjournal = comps.iter().any(|c| c.eq_ignore_ascii_case("VJOURNAL"));
            let supports_vevent = comps.iter().any(|c| c.eq_ignore_ascii_case("VEVENT"));

            if is_calendar && can_write && supports_vtodo {
                calendars.push(CalendarListEntry {
                    name: displayname.unwrap_or_else(|| href.clone()),
                    href,
                    color,
                    supports_vjournal: Some(supports_vjournal),
                    supports_vevent: Some(supports_vevent),
                });
            }
        }

        Ok(calendars)
    }

    /// Get calendars (remote + local).
    pub async fn get_calendars(&self) -> anyhow::Result<Vec<CalendarListEntry>> {
        if let Some(_client) = &self.client {
            let mut calendars = self.perform_calendar_discovery().await?;

            // Include local calendars; but only show recovery/trash if they contain tasks
            if let Ok(local_cals) = LocalCalendarRegistry::load(self.ctx.as_ref()) {
                for local_cal in local_cals {
                    if crate::storage::is_system_calendar(&local_cal.href)
                        && LocalStorage::load_for_href(self.ctx.as_ref(), &local_cal.href)
                            .map(|tasks| tasks.is_empty())
                            .unwrap_or(true)
                    {
                        continue;
                    }
                    calendars.push(local_cal);
                }
            }

            Ok(calendars)
        } else {
            // Offline mode: return cached + local calendars
            let mut calendars = Cache::load_calendars(self.ctx.as_ref()).unwrap_or_default();
            if let Ok(local_cals) = LocalCalendarRegistry::load(self.ctx.as_ref()) {
                for local_cal in local_cals {
                    if calendars.iter().any(|c| c.href == local_cal.href) {
                        continue;
                    }
                    if crate::storage::is_system_calendar(&local_cal.href)
                        && LocalStorage::load_for_href(self.ctx.as_ref(), &local_cal.href)
                            .map(|tasks| tasks.is_empty())
                            .unwrap_or(true)
                    {
                        continue;
                    }
                    calendars.push(local_cal);
                }
            }
            Ok(calendars)
        }
    }

    pub async fn get_supported_components(
        &self,
        calendar_href: &str,
    ) -> anyhow::Result<(Vec<String>, bool)> {
        if let Some(_client) = &self.client {
            let privilege_set_prop =
                PropertyName::from_static("DAV:", "current-user-privilege-set");
            let req = Propfind::new(calendar_href)
                .with_properties(&[
                    &names::SUPPORTED_CALENDAR_COMPONENT_SET,
                    &privilege_set_prop,
                ])
                .with_depth(libdav::Depth::Zero);
            let response = self.client.as_ref().unwrap().request(req).await?;
            let xml_str = std::str::from_utf8(&response.body)?;
            let doc = Document::parse(xml_str)?;
            let mut components = Vec::new();
            let mut can_write = false;
            let mut has_privilege_set = false;

            for node in doc.descendants() {
                if node.tag_name().name().eq_ignore_ascii_case("comp")
                    && let Some(name) = node.attribute("name")
                {
                    components.push(name.to_uppercase());
                }
                if node
                    .tag_name()
                    .name()
                    .eq_ignore_ascii_case("current-user-privilege-set")
                {
                    has_privilege_set = true;
                }
                if node.tag_name().name().eq_ignore_ascii_case("write")
                    || node.tag_name().name().eq_ignore_ascii_case("write-content")
                    || node.tag_name().name().eq_ignore_ascii_case("bind")
                    || node.tag_name().name().eq_ignore_ascii_case("all")
                {
                    // DAV:all (RFC 3744 section 3.13) is the aggregate of all
                    // privileges and therefore implies write access.
                    can_write = true;
                }
            }
            if !has_privilege_set {
                can_write = true;
            }
            Ok((components, can_write))
        } else {
            Err(anyhow::anyhow!("Offline"))
        }
    }

    pub async fn get_companion_events(&self, calendar_href: &str) -> anyhow::Result<Vec<String>> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;
        let path = strip_host(calendar_href);

        // Filter strictly by the standard UID property to avoid downloading the entire calendar,
        // while bypassing full-db scans caused by custom X- properties.
        let body = r#"<?xml version="1.0" encoding="utf-8" ?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop>
    <D:getetag/>
  </D:prop>
  <C:filter>
    <C:comp-filter name="VCALENDAR">
      <C:comp-filter name="VEVENT">
        <C:prop-filter name="UID">
          <C:text-match match-type="starts-with" collation="i;ascii-casemap">evt-</C:text-match>
        </C:prop-filter>
      </C:comp-filter>
    </C:comp-filter>
  </C:filter>
</C:calendar-query>"#
            .to_string();

        let base = client.base_url();
        let scheme = base.scheme_str().unwrap_or("https");
        let authority = base.authority().map(|a| a.as_str()).unwrap_or("");

        let clean_path = if path.starts_with('/') {
            path.clone()
        } else {
            format!("/{}", path)
        };
        let absolute_destination = format!("{}://{}{}", scheme, authority, clean_path);

        let req = Request::builder()
            .method("REPORT")
            .uri(absolute_destination)
            .header("Content-Type", "application/xml; charset=utf-8")
            .header("Depth", "1")
            .body(body)
            .map_err(|e| anyhow::anyhow!("Request build failed: {}", e))?;

        let (parts, body_bytes) = client
            .webdav_client
            .request_raw(req)
            .await
            .map_err(|e| anyhow::anyhow!("REPORT failed: {:?}", e))?;

        // Fallback: If the server rejects the REPORT, gracefully scan the directory structure
        if !parts.status.is_success() && parts.status != StatusCode::MULTI_STATUS {
            let list_resp = client.request(ListResources::new(&path)).await?;
            let mut hrefs = Vec::new();
            for res in list_resp.resources {
                let filename = res.href.split('/').next_back().unwrap_or("");
                if filename.starts_with("evt-") && filename.ends_with(".ics") {
                    hrefs.push(res.href);
                }
            }
            return Ok(hrefs);
        }

        let xml_str = std::str::from_utf8(&body_bytes).unwrap_or("");
        let mut hrefs = Vec::new();

        if let Ok(doc) = roxmltree::Document::parse(xml_str) {
            for node in doc.descendants() {
                if node.tag_name().name().eq_ignore_ascii_case("href")
                    && let Some(text) = node.text()
                {
                    hrefs.push(text.to_string());
                }
            }
        }

        Ok(hrefs)
    }

    pub(crate) async fn sync_companion_event(
        &self,
        task: &Task,
        config_enabled: bool,
        delete_on_completion: bool,
        is_delete_intent: bool,
        is_create_intent: bool,
    ) -> bool {
        // Local calendars don't have server-side events, and Journals don't get events.
        // The settings carrier (VEVENT or VTODO) is managed by
        // sync_settings and must never spawn companion events of its own.
        if task.calendar_href.starts_with("local://")
            || task.is_journal
            || task.is_event
            || task.uid == crate::config::SETTINGS_UID
        {
            return false;
        }

        let should_create_events = task.create_event.unwrap_or(config_enabled);
        let base_uid = format!("evt-{}", task.uid);

        let cal_path = companion_event_dir(task);

        let client = match &self.client {
            Some(c) => c,
            None => return false,
        };

        let has_calendar_data =
            task.due.is_some() || task.dtstart.is_some() || !task.sessions.is_empty();
        let keep_completed = !delete_on_completion && task.status.is_done();

        let should_delete = is_delete_intent
            || (delete_on_completion && task.status.is_done())
            || (!has_calendar_data && !keep_completed)
            || !should_create_events;

        // If no companion events were ever created for this task (events
        // disabled in config, no per-task +cal opt-in, and no
        // delete-on-completion), there is nothing to PUT or DELETE. Skipping
        // the blind cleanup probes avoids up to 5 extra HTTP DELETEs per task
        // — the dominant cost when deleting large task trees. The create and
        // update paths already skipped here; extending the same skip to the
        // delete path keeps the behavior consistent. When events *could*
        // exist (config on, per-task +cal, or delete-on-completion) we still
        // run the full cleanup, so orphaned events are never left behind in
        // any configuration that could have created them.
        if !should_create_events && !delete_on_completion && task.create_event.is_none() {
            return true;
        }

        let mut futures: Vec<futures::future::BoxFuture<'_, Result<(), ()>>> = Vec::new();

        let generated_events = if should_delete {
            vec![]
        } else {
            IcsAdapter::to_event_ics(task)
        };

        let mut generated_suffixes = std::collections::HashSet::new();

        // 1. PUT all generated events
        for (suffix, ics_body) in generated_events.iter() {
            generated_suffixes.insert(suffix.clone());
            let event_filename = format!("{}{}.ics", base_uid, suffix);

            let event_path = format!("{}{}", strip_host(&cal_path), event_filename);
            let c = client.clone();
            let body_clone = ics_body.clone();

            futures.push(Box::pin(async move {
                // Use unconditional PUT to prevent 412 fallback double-uploads
                let update_req = PutResource::new(&event_path).update(
                    body_clone,
                    "text/calendar; charset=utf-8",
                    "",
                );
                if c.request(update_req).await.is_err() {
                    Err(())
                } else {
                    Ok(())
                }
            }));
        }

        let results = futures::future::join_all(futures).await;
        let mut success = results.into_iter().all(|r| r.is_ok());

        // 2. DELETE obsolete standard events using fast blind deletes
        if !is_create_intent {
            let mut delete_futures = Vec::new();
            for suffix in ["", "-start", "-due"] {
                if !generated_suffixes.contains(suffix) {
                    let event_filename = format!("{}{}.ics", base_uid, suffix);
                    let event_path = format!("{}{}", strip_host(&cal_path), event_filename);
                    let c = client.clone();
                    delete_futures.push(async move {
                        match c.request(Delete::new(&event_path).force()).await {
                            Ok(_) => Ok(()),
                            Err(WebDavError::BadStatusCode(http::StatusCode::NOT_FOUND)) => Ok(()),
                            Err(_) => Err(()),
                        }
                    });
                }
            }

            let delete_results = futures::future::join_all(delete_futures).await;
            success = success && delete_results.into_iter().all(|r| r.is_ok());

            // 3. Unbounded DELETE for orphaned sessions (stop dynamically after 2 consecutive 404s)
            let mut i = task.sessions.len();
            let mut consecutive_404s = 0;
            while consecutive_404s < 2 {
                let suffix = format!("-session-{}", i);
                if !generated_suffixes.contains(&suffix) {
                    let event_filename = format!("{}{}.ics", base_uid, suffix);
                    let event_path = format!("{}{}", strip_host(&cal_path), event_filename);
                    match client.request(Delete::new(&event_path).force()).await {
                        Ok(_) => {
                            consecutive_404s = 0; // Found and deleted, reset gap counter
                        }
                        Err(WebDavError::BadStatusCode(http::StatusCode::NOT_FOUND)) => {
                            consecutive_404s += 1;
                        }
                        Err(_) => {
                            success = false;
                            break; // Stop on unexpected network errors
                        }
                    }
                } else {
                    consecutive_404s = 0;
                }
                i += 1;
            }
        }

        success
    }

    /// Public wrapper for convenience
    pub async fn sync_task_companion_event(
        &self,
        task: &Task,
        config_enabled: bool,
    ) -> anyhow::Result<bool> {
        let cfg = Config::load(self.ctx.as_ref()).unwrap_or_default();
        let delete_on_completion = cfg.delete_events_on_completion;
        let res = self
            .sync_companion_event(task, config_enabled, delete_on_completion, false, false)
            .await;
        Ok(res)
    }

    pub async fn sync_multiple_companion_events(
        &self,
        tasks: &[Task],
        config_enabled: bool,
        delete_on_completion: bool,
    ) -> anyhow::Result<usize> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;

        let mut by_calendar: HashMap<String, Vec<&Task>> = HashMap::new();
        for task in tasks {
            if !task.calendar_href.starts_with("local://") {
                let cal_path = companion_event_dir(task);
                by_calendar.entry(cal_path).or_default().push(task);
            }
        }

        let mut success_count = 0;

        for (cal_path, cal_tasks) in by_calendar {
            let existing_hrefs = self
                .get_companion_events(&cal_path)
                .await
                .unwrap_or_default();

            let mut all_existing_filenames: std::collections::HashSet<String> = existing_hrefs
                .into_iter()
                .map(|h| h.split('/').next_back().unwrap_or("").to_string())
                .collect();

            let mut futures: Vec<futures::future::BoxFuture<'_, Result<(), ()>>> = Vec::new();

            for task in cal_tasks {
                if task.is_journal {
                    continue;
                }

                let should_create_events = task.create_event.unwrap_or(config_enabled);
                let base_uid = format!("evt-{}", task.uid);

                let has_calendar_data =
                    task.due.is_some() || task.dtstart.is_some() || !task.sessions.is_empty();
                let keep_completed = !delete_on_completion && task.status.is_done();

                let should_delete = (delete_on_completion && task.status.is_done())
                    || (!has_calendar_data && !keep_completed)
                    || !should_create_events;

                if !should_create_events && !delete_on_completion && task.create_event.is_none() {
                    continue;
                }

                // Safely extract just the filenames belonging to THIS task
                let mut task_existing_filenames = std::collections::HashSet::new();
                let mut retain_list = Vec::new();
                for filename in all_existing_filenames.into_iter() {
                    if is_companion_event_file(&task.uid, &filename) {
                        task_existing_filenames.insert(filename);
                    } else {
                        retain_list.push(filename);
                    }
                }
                all_existing_filenames = retain_list.into_iter().collect();

                let generated_events = if should_delete {
                    vec![]
                } else {
                    IcsAdapter::to_event_ics(task)
                };

                for (suffix, ics_body) in generated_events.iter() {
                    let event_filename = format!("{}{}.ics", base_uid, suffix);
                    task_existing_filenames.remove(&event_filename);

                    let event_path = format!("{}{}", strip_host(&cal_path), event_filename);
                    let c = client.clone();
                    let body_clone = ics_body.clone();

                    futures.push(Box::pin(async move {
                        // Use unconditional PUT to prevent 412 fallback double-uploads
                        let update_req = PutResource::new(&event_path).update(
                            body_clone,
                            "text/calendar; charset=utf-8",
                            "",
                        );
                        if c.request(update_req).await.is_err() {
                            Err(())
                        } else {
                            Ok(())
                        }
                    }));
                }

                for obsolete_filename in task_existing_filenames {
                    let event_path = format!("{}{}", strip_host(&cal_path), obsolete_filename);
                    let c = client.clone();
                    futures.push(Box::pin(async move {
                        match c.request(Delete::new(&event_path).force()).await {
                            Ok(_) => Ok(()),
                            Err(_) => Ok(()),
                        }
                    }));
                }
            }

            let mut stream = futures::stream::iter(futures).buffer_unordered(8);
            while let Some(res) = stream.next().await {
                if res.is_ok() {
                    success_count += 1;
                }
            }
        }

        Ok(success_count)
    }

    /// Fast-path for bulk deleting all companion events in a calendar.
    /// Uses a single PROPFIND to locate existing events instead of guessing filenames per-task.
    pub async fn delete_all_companion_events(&self, calendar_href: &str) -> anyhow::Result<usize> {
        if calendar_href.starts_with("local://") {
            return Ok(0);
        }

        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;
        let path = strip_host(calendar_href);

        let hrefs = self.get_companion_events(&path).await?;
        let count = hrefs.len();

        if count == 0 {
            return Ok(0);
        }

        let futures = hrefs.into_iter().map(|href| {
            let c = client.clone();
            async move {
                let _ = c.request(Delete::new(&strip_host(&href)).force()).await;
            }
        });

        let mut stream = stream::iter(futures).buffer_unordered(8);
        while stream.next().await.is_some() {}

        Ok(count)
    }

    async fn get_vtodo_etags(
        &self,
        calendar_href: &str,
    ) -> anyhow::Result<HashMap<String, String>> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;
        let path = strip_host(calendar_href);

        let base = client.base_url();
        let scheme = base.scheme_str().unwrap_or("https");
        let authority = base.authority().map(|a| a.as_str()).unwrap_or("");
        let clean_path = if path.starts_with('/') {
            path.clone()
        } else {
            format!("/{}", path)
        };
        let absolute_destination = format!("{}://{}{}", scheme, authority, clean_path);

        // VTODO is the primary component cfait syncs. It must be queried with a
        // nested comp-filter: a bare VCALENDAR comp-filter (no nested component)
        // returns nothing on some servers such as SOGo.
        //
        // VJOURNALs share the same calendar, but CalDAV filters can't OR
        // component types in a single query, so a separate VJOURNAL query is
        // needed and its results merged. The two queries are independent and
        // run concurrently to avoid an extra round-trip; servers that don't
        // support VJOURNAL simply return an empty result set.
        let vtodo_path = path.clone();
        let vtodo_fut = async {
            match self
                .calendar_query_etags(&absolute_destination, "VTODO")
                .await
            {
                Ok(map) => Ok::<HashMap<String, String>, anyhow::Error>(map),
                Err(_) => {
                    // Server didn't accept the calendar-query REPORT; fall back to
                    // a plain PROPFIND that lists every .ics resource regardless of
                    // component type (excluding companion events).
                    let mut fallback = HashMap::new();
                    let list_resp = client.request(ListResources::new(&vtodo_path)).await?;
                    for res in list_resp.resources {
                        if !res.href.ends_with(".ics") {
                            continue;
                        }
                        let filename = res.href.split('/').next_back().unwrap_or("");
                        if filename.starts_with("evt-") && filename.len() >= 40 {
                            continue;
                        }
                        if let Some(etag) = res.etag {
                            fallback.insert(res.href, etag);
                        }
                    }
                    Ok(fallback)
                }
            }
        };
        let journal_fut = self.calendar_query_etags(&absolute_destination, "VJOURNAL");

        let (vtodo_results, journal_results) = tokio::join!(vtodo_fut, journal_fut);

        let mut results = vtodo_results?;
        if let Ok(journal_etags) = journal_results {
            results.extend(journal_etags);
        }

        Ok(results)
    }

    /// Send a calendar-query REPORT scoped to a single component (VTODO or
    /// VJOURNAL) and return the href-to-etag map. Returns an error when the
    /// server rejects the query, so callers can fall back as appropriate.
    async fn calendar_query_etags(
        &self,
        absolute_destination: &str,
        component: &str,
    ) -> anyhow::Result<HashMap<String, String>> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8" ?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop>
    <D:getetag/>
  </D:prop>
  <C:filter>
    <C:comp-filter name="VCALENDAR">
      <C:comp-filter name="{component}"/>
    </C:comp-filter>
  </C:filter>
</C:calendar-query>"#
        );

        let req = Request::builder()
            .method("REPORT")
            .uri(absolute_destination)
            .header("Content-Type", "application/xml; charset=utf-8")
            .header("Depth", "1")
            .body(body)
            .map_err(|e| anyhow::anyhow!("Request build failed: {}", e))?;

        let (parts, body_bytes) = client
            .webdav_client
            .request_raw(req)
            .await
            .map_err(|e| anyhow::anyhow!("REPORT failed: {:?}", e))?;

        if !parts.status.is_success() && parts.status != StatusCode::MULTI_STATUS {
            return Err(anyhow::anyhow!(
                "calendar-query REPORT for {} returned {}",
                component,
                parts.status
            ));
        }

        let mut results = HashMap::new();
        let xml_str = std::str::from_utf8(&body_bytes).unwrap_or("");
        if let Ok(doc) = roxmltree::Document::parse(xml_str) {
            for response in doc
                .descendants()
                .filter(|n| n.tag_name().name().eq_ignore_ascii_case("response"))
            {
                let mut href = String::new();
                let mut etag = String::new();
                for child in response.descendants() {
                    let name = child.tag_name().name();
                    if name.eq_ignore_ascii_case("href") {
                        if let Some(text) = child.text() {
                            href = text.to_string();
                        }
                    } else if name.eq_ignore_ascii_case("getetag")
                        && let Some(text) = child.text()
                    {
                        etag = text.to_string();
                    }
                }
                if !href.is_empty() && !etag.is_empty() && href.ends_with(".ics") {
                    results.insert(href, etag);
                }
            }
        }
        Ok(results)
    }

    /// Fetch a single remote task by its href.
    ///
    /// Returns:
    /// - `Ok(Some(task))` when the task exists on the server.
    /// - `Ok(None)` when the task is gone (404, or the REPORT returned no resource).
    ///   Callers treat this as a server-side deletion.
    /// - `Err(msg)` on a transient failure (network error, 5xx, parse error). Callers
    ///   should retry later rather than duplicate the task.
    pub(crate) async fn fetch_remote_task(&self, task_href: &str) -> Result<Option<Task>, String> {
        // Test hook injection (tests can override)
        #[cfg(any(test, feature = "test_hooks"))]
        {
            if let Some(h) = TEST_FETCH_REMOTE_HOOK.get()
                && let Some(cb) = &*h.lock().unwrap()
            {
                return cb(task_href);
            }
        }

        let Some(client) = &self.client else {
            return Ok(None);
        };
        let path_href = strip_host(task_href);
        let parent_path = if let Some(idx) = path_href.rfind('/') {
            &path_href[..=idx]
        } else {
            "/"
        };

        let req = GetCalendarResources::new(parent_path).with_hrefs(vec![path_href.clone()]);

        match client.request(req).await {
            Ok(resp) => {
                if let Some(item) = resp.resources.into_iter().next()
                    && let Ok(content) = item.content
                {
                    return IcsAdapter::from_ics(
                        &content.data,
                        content.etag,
                        item.href,
                        parent_path.to_string(),
                    )
                    .map(Some)
                    .map_err(|e| format!("Failed to parse server task: {}", e));
                }
                // REPORT succeeded but returned no resource: the task is gone.
                Ok(None)
            }
            Err(WebDavError::BadStatusCode(StatusCode::NOT_FOUND)) => Ok(None),
            Err(e) => Err(format!("Failed to fetch server task: {:?}", e)),
        }
    }

    async fn fetch_calendar_tasks_internal(
        &self,
        calendar_href: &str,
        apply_journal: bool,
    ) -> anyhow::Result<Vec<Task>> {
        // Local calendar short-circuit
        if calendar_href.starts_with("local://") {
            let mut tasks = LocalStorage::load_for_href(self.ctx.as_ref(), calendar_href)?;
            if apply_journal {
                Journal::apply_to_tasks(self.ctx.as_ref(), &mut tasks, calendar_href);
            }
            return Ok(tasks);
        }

        // Attempt to load cache and compare tokens
        let (mut cached_tasks, cached_token) =
            Cache::load(self.ctx.as_ref(), calendar_href).unwrap_or((vec![], None));

        if let Some(client) = &self.client {
            let path_href = strip_host(calendar_href);

            // Build pending sets from the in-disk journal (if requested)
            let (pending_deletions, pending_active) = if apply_journal {
                let journal = Journal::load(self.ctx.as_ref());
                let mut dels = HashSet::new();
                let mut active = HashSet::new();
                for action in journal.queue {
                    match action {
                        Action::Delete(t) => {
                            if t.calendar_href == calendar_href {
                                dels.insert(t.uid);
                            }
                        }
                        Action::Move(t, _) => {
                            if t.calendar_href == calendar_href {
                                dels.insert(t.uid.clone());
                            }
                            active.insert(t.uid);
                        }
                        Action::Create(t) | Action::Update(t) => {
                            active.insert(t.uid);
                        }
                    }
                }
                (dels, active)
            } else {
                (HashSet::new(), HashSet::new())
            };

            // Fetch remote sync token
            let remote_token = if let Ok(resp) = client
                .request(GetProperty::new(&path_href, &GET_CTAG))
                .await
            {
                resp.value
            } else if let Ok(resp) = client
                .request(GetProperty::new(&path_href, &names::SYNC_TOKEN))
                .await
            {
                resp.value
            } else {
                None
            };

            // Fast-path: if tokens match and there are no unsynced "ghosts"
            let has_ghosts = cached_tasks
                .iter()
                .any(|t| t.etag.is_empty() && !t.href.is_empty());
            if !has_ghosts
                && let (Some(r_tok), Some(c_tok)) = (&remote_token, &cached_token)
                && r_tok == c_tok
            {
                if apply_journal {
                    Journal::apply_to_tasks(self.ctx.as_ref(), &mut cached_tasks, calendar_href);
                }
                return Ok(cached_tasks);
            }

            // Otherwise, enumerate & multiget as needed
            // Use targeted calendar-query to exclude VEVENTs and fetch only VTODO ETags
            let vtodo_etags = self.get_vtodo_etags(&path_href).await?;

            // Cache entries with an empty href are unsynced ghosts: they can
            // never match a server href, so keep them aside instead of keying
            // them (multiple ghosts would collide on the same empty key).
            let mut cache_map: HashMap<String, Task> = HashMap::new();
            let mut unsynced_cached = Vec::new();
            for t in cached_tasks {
                if t.href.is_empty() {
                    unsynced_cached.push(t);
                } else {
                    cache_map.insert(strip_host(&t.href), t);
                }
            }

            let mut final_tasks = Vec::new();
            let mut to_fetch = Vec::new();

            // Helper function to clean ETags by removing W/ prefix and surrounding quotes
            fn clean_etag(e: &str) -> String {
                e.trim_start_matches("W/").trim_matches('"').to_string()
            }
            // Map from stripped href to raw ETag from REPORT response
            let mut href_to_raw_etag: HashMap<String, String> = HashMap::new();

            for (raw_href, raw_etag) in vtodo_etags {
                let res_href_stripped = strip_host(&raw_href);

                let should_skip = if let Some(cached) = cache_map.get(&res_href_stripped) {
                    pending_deletions.contains(&cached.uid)
                } else {
                    false
                };

                if should_skip {
                    cache_map.remove(&res_href_stripped);
                    continue;
                }

                let remote_etag_cleaned = clean_etag(&raw_etag);

                // Store RAW ETag for later use in calendar-multiget
                href_to_raw_etag.insert(res_href_stripped.clone(), raw_etag);

                if let Some(local_task) = cache_map.remove(&res_href_stripped) {
                    let local_etag_cleaned = clean_etag(&local_task.etag);
                    if !remote_etag_cleaned.is_empty() && remote_etag_cleaned == local_etag_cleaned
                    {
                        final_tasks.push(local_task);
                    } else {
                        to_fetch.push(res_href_stripped);
                    }
                } else {
                    to_fetch.push(res_href_stripped);
                }
            }

            // Tasks left in the cache but absent from the server are only kept
            // if they are unsynced (and, with journaling on, pending in it).
            for task in cache_map.into_values().chain(unsynced_cached) {
                let is_unsynced = task.etag.is_empty() || task.href.is_empty();
                if is_unsynced {
                    if apply_journal && !pending_active.contains(&task.uid) {
                        continue;
                    }
                    final_tasks.push(task);
                }
            }

            if !to_fetch.is_empty() {
                // Attempt Fast Path first (Concurrency 4, Chunk 100)
                // If it fails, fallback to Safe Path (Concurrency 1, Chunk 50)
                let mut success = false;
                let fetch_attempts = vec![(4, 100), (1, 50)];

                for (concurrency, chunk_size) in fetch_attempts {
                    let chunks: Vec<Vec<String>> =
                        to_fetch.chunks(chunk_size).map(|c| c.to_vec()).collect();
                    let futures = chunks.into_iter().map(|chunk| {
                        let c = client.clone();
                        let p = path_href.clone();
                        async move {
                            c.request(GetCalendarResources::new(&p).with_hrefs(chunk))
                                .await
                        }
                    });

                    let mut stream = stream::iter(futures).buffer_unordered(concurrency);
                    let mut batch_results = Vec::new();
                    let mut batch_error = false;

                    while let Some(res) = stream.next().await {
                        match res {
                            Ok(fetched_resp) => batch_results.push(fetched_resp),
                            Err(_) => {
                                batch_error = true;
                                break;
                            }
                        }
                    }

                    if !batch_error {
                        for fetched_resp in batch_results {
                            for item in fetched_resp.resources {
                                let item_href_stripped = strip_host(&item.href);
                                if let Ok(content) = item.content {
                                    // Use raw ETag from PROPFIND if available, otherwise fall back to raw content.etag
                                    let etag = href_to_raw_etag
                                        .get(&item_href_stripped)
                                        .cloned()
                                        .unwrap_or_else(|| content.etag.clone());
                                    if let Ok(task) = IcsAdapter::from_ics(
                                        &content.data,
                                        etag,
                                        item.href,
                                        calendar_href.to_string(),
                                    ) {
                                        if apply_journal && pending_deletions.contains(&task.uid) {
                                            continue;
                                        }
                                        final_tasks.push(task);
                                    }
                                }
                            }
                        }
                        success = true;
                        break; // Fast path worked, exit loop
                    }
                    // If batch_error is true, the loop continues to the next (safer) attempt
                }

                if !success {
                    return Err(anyhow::anyhow!("Server failed to process task requests."));
                }
            }

            if apply_journal {
                Journal::apply_to_tasks(self.ctx.as_ref(), &mut final_tasks, calendar_href);
            }
            let _ = Cache::save(self.ctx.as_ref(), calendar_href, &final_tasks, remote_token);
            Ok(final_tasks)
        } else {
            if apply_journal {
                Journal::apply_to_tasks(self.ctx.as_ref(), &mut cached_tasks, calendar_href);
            }
            Ok(cached_tasks)
        }
    }

    // --- High-level public APIs that UIs call ---
    // These functions push to the Journal for remote calendars (or write local storage
    // for local calendars), then trigger `sync_journal()` which is implemented in the
    // dedicated sync module. Keeping the optimistic in-memory store updates should
    // happen at the Store/Controller layer (higher up) — these functions perform the
    // persistence/journaling/network steps.

    pub async fn get_tasks(&self, calendar_href: &str) -> anyhow::Result<Vec<Task>> {
        // A timeout ensures a slow or rate-limited server doesn't hang the UI startup.
        let fetch_res = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.fetch_calendar_tasks_internal(calendar_href, true),
        )
        .await;
        if let Ok(Ok(tasks)) = fetch_res {
            return Ok(tasks);
        }

        // The fetch failed or timed out: fall back to what is already on disk
        // so a slow or failed server (or a corrupted cache file) doesn't break
        // the UI.
        let mut tasks = if calendar_href.starts_with("local://") {
            crate::storage::LocalStorage::load_for_href(self.ctx.as_ref(), calendar_href)?
        } else {
            crate::cache::Cache::load(self.ctx.as_ref(), calendar_href)
                .unwrap_or_default()
                .0
        };
        crate::journal::Journal::apply_to_tasks(self.ctx.as_ref(), &mut tasks, calendar_href);
        Ok(tasks)
    }

    /// Fetch tasks for all calendars concurrently. Failed calendars fall back
    /// to the on-disk cache so a slow or failed server doesn't silently drop
    /// the calendar from the UI.
    pub async fn get_all_tasks(
        &self,
        calendars: &[CalendarListEntry],
    ) -> anyhow::Result<Vec<(String, Vec<Task>)>> {
        Ok(self.get_all_tasks_reported(calendars).await?.0)
    }

    /// Like `get_all_tasks`, but also reports the hrefs whose fetch failed and
    /// fell back to the on-disk cache.
    pub async fn get_all_tasks_reported(
        &self,
        calendars: &[CalendarListEntry],
    ) -> anyhow::Result<(Vec<(String, Vec<Task>)>, Vec<String>)> {
        let hrefs: Vec<String> = calendars.iter().map(|c| c.href.clone()).collect();
        let futures = hrefs.into_iter().map(|href| {
            let client = self.clone();
            async move {
                // A timeout ensures one blackholed server can't hang the whole batch.
                let fetch_res = tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    client.fetch_calendar_tasks_internal(&href, true),
                )
                .await;
                match fetch_res {
                    Ok(Ok(tasks)) => (href, Some(tasks)),
                    Ok(Err(e)) => {
                        log::warn!("Failed to fetch calendar {}: {}", href, e);
                        (href, None)
                    }
                    Err(_) => {
                        log::warn!("Timed out fetching calendar {}", href);
                        (href, None)
                    }
                }
            }
        });

        let mut stream = stream::iter(futures).buffer_unordered(4);
        let mut final_results = Vec::new();
        let mut failed_hrefs = Vec::new();

        while let Some((href, tasks)) = stream.next().await {
            match tasks {
                Some(tasks) => final_results.push((href, tasks)),
                // Fall back to what is already on disk so a slow or failed server
                // doesn't silently drop the calendar from the UI.
                None => {
                    failed_hrefs.push(href.clone());
                    let fallback = if href.starts_with("local://") {
                        crate::storage::LocalStorage::load_for_href(self.ctx.as_ref(), &href)
                    } else {
                        crate::cache::Cache::load(self.ctx.as_ref(), &href).map(|(t, _)| t)
                    };
                    if let Ok(mut tasks) = fallback {
                        crate::journal::Journal::apply_to_tasks(
                            self.ctx.as_ref(),
                            &mut tasks,
                            &href,
                        );
                        final_results.push((href, tasks));
                    }
                }
            }
        }

        Ok((final_results, failed_hrefs))
    }

    // Removed: create_task moved to TaskController.
    // The RustyClient is now a dumb network layer and should not perform high-level
    // create/update/delete/move operations. Use `TaskController::create_task` for
    // CRUD operations which will handle journaling, local storage and background sync.

    // Removed: update_task moved to TaskController.
    // The RustyClient is now a dumb network layer and should not perform high-level
    // create/update/delete/move operations. Use `TaskController::update_task` for
    // CRUD operations which will handle journaling, local storage and background sync.

    // Removed: delete_task moved to TaskController.
    // The RustyClient is now a dumb network layer and should not perform high-level
    // create/update/delete/move operations. Use `TaskController::delete_task` for
    // CRUD operations which will handle journaling, local storage and background sync.

    // Removed: move_task moved to TaskController.
    // The RustyClient is now a dumb network layer and should not perform high-level
    // create/update/delete/move operations. Use `TaskController::move_task` for
    // CRUD operations which will handle journaling, local storage and background sync.

    pub async fn migrate_tasks(
        &self,
        tasks: Vec<Task>,
        target_calendar_href: &str,
    ) -> anyhow::Result<usize> {
        let mut count = 0;
        for task in tasks.into_iter() {
            let is_source_local = task.calendar_href.starts_with("local://");
            let is_target_local = target_calendar_href.starts_with("local://");

            if is_source_local && !is_target_local {
                let _ =
                    LocalStorage::modify_for_href(self.ctx.as_ref(), &task.calendar_href, |all| {
                        all.retain(|t| t.uid != task.uid);
                    });
                let mut new_task = task.clone();
                new_task.calendar_href = target_calendar_href.to_string();
                new_task.href = String::new();
                new_task.etag = String::new();
                Journal::push(self.ctx.as_ref(), Action::Create(new_task))?;
                count += 1;
            } else if !is_source_local && is_target_local {
                let mut new_task = task.clone();
                Journal::push(self.ctx.as_ref(), Action::Delete(task))?;
                new_task.calendar_href = target_calendar_href.to_string();
                new_task.href = String::new();
                new_task.etag = String::new();
                let _ =
                    LocalStorage::modify_for_href(self.ctx.as_ref(), target_calendar_href, |all| {
                        all.push(new_task);
                    });
                count += 1;
            } else if is_source_local && is_target_local {
                let _ =
                    LocalStorage::modify_for_href(self.ctx.as_ref(), &task.calendar_href, |all| {
                        all.retain(|t| t.uid != task.uid);
                    });
                let mut new_task = task.clone();
                new_task.calendar_href = target_calendar_href.to_string();
                let _ =
                    LocalStorage::modify_for_href(self.ctx.as_ref(), target_calendar_href, |all| {
                        all.push(new_task);
                    });
                count += 1;
            } else {
                Journal::push(
                    self.ctx.as_ref(),
                    Action::Move(task, target_calendar_href.to_string()),
                )?;
                count += 1;
            }
        }

        match self.sync_journal().await {
            Ok((_warns, _synced)) => Ok(count),
            Err(e) => Err(anyhow::anyhow!(e)),
        }
    }

    pub(crate) async fn fetch_etag(&self, path: &str) -> Option<String> {
        if let Some(client) = &self.client
            && let Ok(resp) = client
                .request(GetProperty::new(path, &names::GETETAG))
                .await
        {
            return resp.value;
        }
        None
    }

    pub async fn create_calendar(&self, name: &str, color: Option<&str>) -> anyhow::Result<String> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;

        let principal = find_current_user_principal(client)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No principal found"))?;
        let home_set_resp = client
            .request(libdav::caldav::FindCalendarHomeSet::new(&principal))
            .await?;
        let home_url = home_set_resp
            .home_sets
            .first()
            .ok_or_else(|| anyhow::anyhow!("No home set found"))?;

        let new_uuid = uuid::Uuid::new_v4().to_string();
        let home_path = home_url.path();
        let new_path = if home_path.ends_with('/') {
            format!("{}{}/", home_path, new_uuid)
        } else {
            format!("{}/{}/", home_path, new_uuid)
        };

        let mut color_xml = String::new();
        if let Some(c) = color {
            color_xml = format!(
                r#"<IC:calendar-color xmlns:IC="http://apple.com/ns/ical/">{}</IC:calendar-color>"#,
                xml_escape(c)
            );
        }

        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8" ?>
<C:mkcalendar xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:set>
    <D:prop>
      <D:displayname>{}</D:displayname>
      <C:supported-calendar-component-set>
        <C:comp name="VTODO"/>
        <C:comp name="VEVENT"/>
        <C:comp name="VJOURNAL"/>
      </C:supported-calendar-component-set>
      {}
    </D:prop>
  </D:set>
</C:mkcalendar>"#,
            xml_escape(name),
            color_xml
        );

        let req = http::Request::builder()
            .method("MKCALENDAR")
            .uri(client.webdav_client.relative_uri(&new_path)?)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body)?;

        let (parts, body_bytes) = client.webdav_client.request_raw(req).await?;
        if parts.status.is_success() {
            Ok(new_path)
        } else {
            let err_body = String::from_utf8_lossy(&body_bytes);
            Err(anyhow::anyhow!(
                "MKCALENDAR failed: {} - {}",
                parts.status,
                err_body
            ))
        }
    }

    pub async fn update_calendar(
        &self,
        href: &str,
        name: &str,
        color: Option<&str>,
    ) -> anyhow::Result<()> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Offline"))?;

        let color_set = if let Some(c) = color {
            format!(
                r#"<IC:calendar-color xmlns:IC="http://apple.com/ns/ical/">{}</IC:calendar-color>"#,
                xml_escape(c)
            )
        } else {
            String::new()
        };

        let color_remove = if color.is_none() {
            r#"<D:remove>
    <D:prop>
      <IC:calendar-color xmlns:IC="http://apple.com/ns/ical/"/>
    </D:prop>
  </D:remove>"#
        } else {
            ""
        };

        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8" ?>
<D:propertyupdate xmlns:D="DAV:" xmlns:IC="http://apple.com/ns/ical/">
  <D:set>
    <D:prop>
      <D:displayname>{}</D:displayname>
      {}
    </D:prop>
  </D:set>
  {}
</D:propertyupdate>"#,
            xml_escape(name),
            color_set,
            color_remove
        );

        let req = http::Request::builder()
            .method("PROPPATCH")
            .uri(client.webdav_client.relative_uri(&strip_host(href))?)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body)?;

        let (parts, body_bytes) = client.webdav_client.request_raw(req).await?;
        if parts.status.is_success() || parts.status == http::StatusCode::MULTI_STATUS {
            Ok(())
        } else {
            let err_body = String::from_utf8_lossy(&body_bytes);
            Err(anyhow::anyhow!(
                "PROPPATCH failed: {} - {}",
                parts.status,
                err_body
            ))
        }
    }

    /// PROPPATCH custom properties (Cfait namespace) on a calendar collection.
    pub(crate) async fn proppatch_custom_props(
        &self,
        href: &str,
        sets: &[(String, String)],
        removes: &[String],
    ) -> Result<(), PropWriteError> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| PropWriteError::Transient("Offline".to_string()))?;

        let body = build_propertyupdate_body(sets, removes);

        let req = http::Request::builder()
            .method("PROPPATCH")
            .uri(
                client
                    .webdav_client
                    .relative_uri(&strip_host(href))
                    .map_err(|e| {
                        PropWriteError::Transient(format!("PROPPATCH URI build failed: {}", e))
                    })?,
            )
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body)
            .map_err(|e| {
                PropWriteError::Transient(format!("PROPPATCH request build failed: {}", e))
            })?;

        let (parts, body_bytes) =
            client.webdav_client.request_raw(req).await.map_err(|e| {
                PropWriteError::Transient(format!("PROPPATCH request failed: {:?}", e))
            })?;

        let status = parts.status;
        if status.is_client_error() {
            let err_body = String::from_utf8_lossy(&body_bytes);
            return Err(PropWriteError::Rejected(status, err_body.to_string()));
        }
        if !(status.is_success() || status == StatusCode::MULTI_STATUS) {
            return Err(PropWriteError::Transient(format!(
                "PROPPATCH returned {}",
                status
            )));
        }

        // A 207 can still contain per-property rejections; inspect each propstat.
        let xml_str = String::from_utf8_lossy(&body_bytes);
        if let Ok(doc) = roxmltree::Document::parse(&xml_str) {
            for propstat in doc
                .descendants()
                .filter(|n| n.tag_name().name().eq_ignore_ascii_case("propstat"))
            {
                if let Some(status_node) = propstat
                    .children()
                    .find(|n| n.tag_name().name().eq_ignore_ascii_case("status"))
                    && let Some(text) = status_node.text()
                    && let Some(code) = propstat_http_code(text)
                    && (400..500).contains(&code)
                {
                    let st = StatusCode::from_u16(code).unwrap_or(StatusCode::FORBIDDEN);
                    return Err(PropWriteError::Rejected(st, text.to_string()));
                }
            }
        }
        Ok(())
    }

    /// Remove a single custom property (best-effort).
    pub(crate) async fn remove_property(
        &self,
        href: &str,
        prop: &str,
    ) -> Result<(), PropWriteError> {
        self.proppatch_custom_props(href, &[], &[prop.to_string()])
            .await
    }

    /// PROPFIND custom properties on a calendar collection (depth 0).
    /// Returns `Ok(None)` when the calendar itself is gone (404).
    pub(crate) async fn propfind_custom_props(
        &self,
        href: &str,
        names: &[&str],
    ) -> Result<Option<HashMap<String, String>>, String> {
        let client = self.client.as_ref().ok_or_else(|| "Offline".to_string())?;

        let props_xml: Vec<String> = names.iter().map(|n| format!("<CF:{n}/>")).collect();
        let body = format!(
            r#"<?xml version="1.0" encoding="utf-8" ?>
<D:propfind xmlns:D="DAV:" xmlns:CF="{}"><D:prop>{}</D:prop></D:propfind>"#,
            crate::config::CFAIT_NS,
            props_xml.join("")
        );

        let req = http::Request::builder()
            .method("PROPFIND")
            .uri(
                client
                    .webdav_client
                    .relative_uri(&strip_host(href))
                    .map_err(|e| format!("PROPFIND URI build failed: {}", e))?,
            )
            .header("Content-Type", "application/xml; charset=utf-8")
            .header("Depth", "0")
            .body(body)
            .map_err(|e| format!("PROPFIND request build failed: {}", e))?;

        let (parts, body_bytes) = client
            .webdav_client
            .request_raw(req)
            .await
            .map_err(|e| format!("PROPFIND request failed: {:?}", e))?;

        let status = parts.status;
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !(status.is_success() || status == StatusCode::MULTI_STATUS) {
            return Err(format!("PROPFIND returned {}", status));
        }

        let xml_str = String::from_utf8_lossy(&body_bytes);
        let mut found = HashMap::new();
        if let Ok(doc) = roxmltree::Document::parse(&xml_str) {
            for propstat in doc
                .descendants()
                .filter(|n| n.tag_name().name().eq_ignore_ascii_case("propstat"))
            {
                let code = propstat
                    .children()
                    .find(|n| n.tag_name().name().eq_ignore_ascii_case("status"))
                    .and_then(|s| s.text())
                    .and_then(propstat_http_code);
                if code != Some(200) && code != Some(204) {
                    continue; // property not found (404) or other status
                }
                let prop_node = propstat
                    .children()
                    .find(|n| n.tag_name().name().eq_ignore_ascii_case("prop"));
                if let Some(prop_node) = prop_node {
                    for child in prop_node.children() {
                        let name = child.tag_name().name();
                        if names.iter().any(|n| n.eq_ignore_ascii_case(name))
                            && let Some(text) = child.text()
                        {
                            found.insert(name.to_string(), text.to_string());
                        }
                    }
                }
            }
        }
        Ok(Some(found))
    }

    /// Probe whether the server supports custom-namespaced properties on a
    /// calendar collection (set a random value, read it back, remove it).
    pub(crate) async fn probe_custom_property_support(&self, href: &str) -> ProbeResult {
        let probe_value = uuid::Uuid::new_v4().to_string();

        match self
            .proppatch_custom_props(
                href,
                &[(
                    crate::config::CFAIT_PROBE_PROP.to_string(),
                    probe_value.clone(),
                )],
                &[],
            )
            .await
        {
            Ok(()) => {}
            Err(PropWriteError::Rejected(status, body)) => {
                return ProbeResult::Unsupported(format!(
                    "PROPPATCH rejected ({}): {}",
                    status, body
                ));
            }
            Err(PropWriteError::Transient(e)) => return ProbeResult::Transient(e),
        }

        let readback = self
            .propfind_custom_props(href, &[crate::config::CFAIT_PROBE_PROP])
            .await;

        // Best-effort cleanup of the probe property.
        let _ = self
            .remove_property(href, crate::config::CFAIT_PROBE_PROP)
            .await;

        match readback {
            Ok(Some(props)) => {
                if props
                    .get(crate::config::CFAIT_PROBE_PROP)
                    .map(|v| v == &probe_value)
                    .unwrap_or(false)
                {
                    ProbeResult::Supported
                } else {
                    ProbeResult::Unsupported(
                        "probe property value mismatch on read-back".to_string(),
                    )
                }
            }
            Ok(None) => ProbeResult::Unsupported("calendar not found during probe".to_string()),
            Err(e) => ProbeResult::Transient(e),
        }
    }

    /// Locate the settings carrier object (VEVENT, or the legacy VTODO) in a
    /// calendar and fetch it as a Task. Returns `Ok(None)` when absent.
    pub(crate) async fn fetch_settings_object(
        &self,
        calendar_href: &str,
    ) -> Result<Option<Task>, String> {
        let Some(client) = &self.client else {
            return Ok(None);
        };

        let base = client.base_url();
        let scheme = base.scheme_str().unwrap_or("https");
        let authority = base.authority().map(|a| a.as_str()).unwrap_or("");
        let path = strip_host(calendar_href);
        let clean_path = if path.starts_with('/') {
            path.clone()
        } else {
            format!("/{}", path)
        };
        let absolute_destination = format!("{}://{}{}", scheme, authority, clean_path);

        for component in ["VEVENT", "VTODO"] {
            let body = format!(
                r#"<?xml version="1.0" encoding="utf-8" ?>
<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
  <D:prop><D:getetag/></D:prop>
  <C:filter>
    <C:comp-filter name="VCALENDAR">
      <C:comp-filter name="{component}">
        <C:prop-filter name="UID">
          <C:text-match collation="i;ascii-casemap">{}</C:text-match>
        </C:prop-filter>
      </C:comp-filter>
    </C:comp-filter>
  </C:filter>
</C:calendar-query>"#,
                xml_escape(crate::config::SETTINGS_UID)
            );

            let req = Request::builder()
                .method("REPORT")
                .uri(&absolute_destination)
                .header("Content-Type", "application/xml; charset=utf-8")
                .header("Depth", "1")
                .body(body)
                .map_err(|e| format!("REPORT build failed: {}", e))?;

            let (parts, body_bytes) = client
                .webdav_client
                .request_raw(req)
                .await
                .map_err(|e| format!("REPORT failed: {:?}", e))?;

            if parts.status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !parts.status.is_success() && parts.status != StatusCode::MULTI_STATUS {
                // The server rejected the query (e.g. no prop-filter support);
                // the object cannot be located this way.
                continue;
            }

            let xml_str = String::from_utf8_lossy(&body_bytes);
            let hrefs: Vec<String> = if let Ok(doc) = roxmltree::Document::parse(&xml_str) {
                doc.descendants()
                    .filter(|n| n.tag_name().name().eq_ignore_ascii_case("response"))
                    .filter_map(|response| {
                        response
                            .descendants()
                            .find(|n| n.tag_name().name().eq_ignore_ascii_case("href"))
                            .and_then(|n| n.text())
                            .map(|t| t.to_string())
                    })
                    .filter(|h| h.ends_with(".ics"))
                    .collect()
            } else {
                Vec::new()
            };

            if let Some(href) = hrefs.into_iter().next() {
                let path_href = strip_host(&href);
                let parent_path = if let Some(idx) = path_href.rfind('/') {
                    &path_href[..=idx]
                } else {
                    "/"
                };
                let req =
                    GetCalendarResources::new(parent_path).with_hrefs(vec![path_href.clone()]);
                match client.request(req).await {
                    Ok(resp) => {
                        if let Some(item) = resp.resources.into_iter().next()
                            && let Ok(content) = item.content
                        {
                            return IcsAdapter::from_ics(
                                &content.data,
                                content.etag,
                                item.href,
                                parent_path.to_string(),
                            )
                            .map(Some)
                            .map_err(|e| format!("Failed to parse settings object: {}", e));
                        }
                    }
                    Err(WebDavError::BadStatusCode(StatusCode::NOT_FOUND)) => return Ok(None),
                    Err(e) => return Err(format!("Failed to fetch settings object: {:?}", e)),
                }
            }
        }
        Ok(None)
    }

    // Note: The following methods are implemented in src/client/sync.rs:
    // - handle_create, handle_update, handle_delete, handle_move
    // - sync_journal
    // - attempt_conflict_resolution
    // - execute_move
    //
    // They remain part of the RustyClient impl but are defined in the dedicated
    // sync module to avoid duplication and to keep the synchronization logic
    // consolidated.
}

#[cfg(test)]
mod tests {
    use super::host_port_of;
    use super::is_companion_event_file;
    use super::resolve_preferred_url_with;
    use crate::config::Config;

    #[test]
    fn companion_event_file_matches_only_own_uid() {
        assert!(is_companion_event_file("abc", "evt-abc.ics"));
        assert!(is_companion_event_file("abc", "evt-abc-start.ics"));
        assert!(is_companion_event_file("abc", "evt-abc-due.ics"));
        assert!(is_companion_event_file("abc", "evt-abc-session-7.ics"));

        // uid "abc" must not claim files of task "abcd"
        assert!(!is_companion_event_file("abc", "evt-abcd.ics"));
        assert!(!is_companion_event_file("abc", "evt-abcd-session-0.ics"));
        // and "abcd" must not claim files of task "abc"
        assert!(!is_companion_event_file("abcd", "evt-abc.ics"));
        assert!(is_companion_event_file("abcd", "evt-abcd.ics"));

        // non-event files never match
        assert!(!is_companion_event_file("abc", "abc.ics"));
        assert!(!is_companion_event_file("abc", "evt-abc.txt"));
    }

    #[test]
    fn host_port_parses_ipv4_ports_and_scheme_defaults() {
        assert_eq!(
            host_port_of("https://192.168.1.10:5232/"),
            Some(("192.168.1.10".into(), 5232))
        );
        assert_eq!(
            host_port_of("http://raspberrypi.local"),
            Some(("raspberrypi.local".into(), 80))
        );
        assert_eq!(
            host_port_of("https://cloud.example.com/remote.php/dav/"),
            Some(("cloud.example.com".into(), 443))
        );
        assert_eq!(
            host_port_of("https://user:pass@[::1]:8443/dav/"),
            Some(("::1".into(), 8443))
        );
        assert_eq!(host_port_of("local://default"), None);
    }

    #[test]
    fn resolve_prefers_local_url_only_when_reachable() {
        let primary = "https://tailnet.example:5232/";
        let config = Config {
            url: primary.to_string(),
            ..Default::default()
        };

        // no local address configured: primary wins, probe never consulted
        assert_eq!(
            resolve_preferred_url_with(&config, primary, |_| panic!("must not probe")),
            primary
        );

        let config = Config {
            url: primary.to_string(),
            local_url: "https://192.168.1.10:5232/".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_preferred_url_with(&config, primary, |_| true),
            config.local_url
        );
        assert_eq!(
            resolve_preferred_url_with(&config, primary, |_| false),
            primary
        );

        // identical addresses collapse to the primary without probing
        let config = Config {
            local_url: primary.to_string(),
            ..config
        };
        assert_eq!(
            resolve_preferred_url_with(&config, primary, |_| panic!("must not probe")),
            primary
        );
    }
}
