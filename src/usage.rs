use chrono::{DateTime, TimeZone, Utc};
use serde_json::Value;
use std::time::Duration;

use crate::backoff::{parse_retry_after, Backoff};
use crate::config::Config;

#[derive(Debug, Clone)]
pub struct WindowUsage {
    /// Percent used, 0–100.
    pub utilization: f64,
    pub resets_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub five_hour: Option<WindowUsage>,
    pub seven_day: Option<WindowUsage>,
    /// Which data source produced this snapshot ("claude-code" or "claude.ai").
    #[allow(dead_code)]
    pub source: &'static str,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FetchError {
    /// HTTP 429; no source will be called again before `retry_at`.
    RateLimited {
        retry_at: DateTime<Utc>,
    },
    Other(String),
}

/// Why a single source failed.
#[derive(Debug)]
struct SourceError {
    message: String,
    rate_limited: bool,
    retry_after_secs: Option<i64>,
}

impl From<String> for SourceError {
    fn from(message: String) -> Self {
        Self {
            message,
            rate_limited: false,
            retry_after_secs: None,
        }
    }
}

impl From<&str> for SourceError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// Fetches usage and remembers which sources are rate-limited, so that
/// neither polling nor "refresh now" calls them before their wait is over.
pub struct Fetcher {
    cfg: Config,
    oauth: Backoff,
    web: Backoff,
}

impl Fetcher {
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            oauth: Backoff::default(),
            web: Backoff::default(),
        }
    }

    /// Claude Code OAuth credentials first, then the claude.ai cookie
    /// fallback if one is configured.
    pub fn fetch(&mut self) -> Result<Snapshot, FetchError> {
        let cfg = &self.cfg;
        let oauth_err = match guarded(&mut self.oauth, cfg, fetch_oauth) {
            Ok(s) => return Ok(s),
            Err(e) => e,
        };
        let has_cookie = cfg
            .session_cookie
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if !has_cookie {
            return Err(oauth_err);
        }
        guarded(&mut self.web, cfg, fetch_web).map_err(|web_err| combine(oauth_err, web_err))
    }

    /// How long to wait before the next poll, given the last result.
    pub fn next_wait(&self, last: &Result<Snapshot, FetchError>) -> Duration {
        let poll = Duration::from_secs(self.cfg.poll_interval_secs.max(60));
        match last {
            // One extra second so that the wait is over when we wake up.
            Err(FetchError::RateLimited { retry_at }) => (*retry_at - Utc::now())
                .to_std()
                .unwrap_or_default()
                .saturating_add(Duration::from_secs(1)),
            _ => poll,
        }
    }
}

/// Calls a source unless it is still rate-limited, and updates its backoff.
fn guarded(
    backoff: &mut Backoff,
    cfg: &Config,
    call: impl FnOnce(&Config) -> Result<Snapshot, SourceError>,
) -> Result<Snapshot, FetchError> {
    if let Some(retry_at) = backoff.blocked_until(Utc::now()) {
        return Err(FetchError::RateLimited { retry_at });
    }
    match call(cfg) {
        Ok(s) => {
            backoff.clear();
            Ok(s)
        }
        Err(e) if e.rate_limited => Err(FetchError::RateLimited {
            retry_at: backoff.limited(Utc::now(), e.retry_after_secs, cfg.poll_interval_secs),
        }),
        // Not a 429, but not a success either: keep the hit count.
        Err(e) => Err(FetchError::Other(e.message)),
    }
}

fn combine(oauth: FetchError, web: FetchError) -> FetchError {
    use FetchError::*;
    match (oauth, web) {
        (RateLimited { retry_at: a }, RateLimited { retry_at: b }) => {
            RateLimited { retry_at: a.min(b) }
        }
        (a, b) => {
            let text = |e| match e {
                RateLimited { .. } => "HTTP 429".to_string(),
                Other(m) => m,
            };
            Other(format!("OAuth: {} | Web: {}", text(a), text(b)))
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .build()
}

/// Claude Code's public OAuth client id (same one the CLI uses).
const OAUTH_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

/// Reads Claude Code's credentials file and calls the same endpoint that
/// powers the `/usage` command in Claude Code.
///
/// Claude Code only refreshes its access token when it itself makes a
/// request, so the token on disk is routinely expired between sessions.
/// We therefore keep our own refreshed copy in the app's config dir — we
/// never write to Claude Code's file, to avoid racing with the CLI.
fn fetch_oauth(cfg: &Config) -> Result<Snapshot, SourceError> {
    let path = cfg.credentials_file();
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("credentials ({}): {e}", path.display()))?;
    let creds: Value = serde_json::from_str(&raw).map_err(|e| format!("credentials JSON: {e}"))?;
    let oauth = creds.get("claudeAiOauth").unwrap_or(&creds);
    let file_token = oauth
        .get("accessToken")
        .and_then(Value::as_str)
        .ok_or("accessToken not found in credentials file")?
        .to_string();
    let file_expires = oauth.get("expiresAt").and_then(Value::as_i64).unwrap_or(0);
    let now_ms = Utc::now().timestamp_millis();
    // Treat tokens expiring within a minute as already expired.
    let file_valid = file_expires == 0 || file_expires > now_ms + 60_000;

    // Order of preference: fresh token on disk → our cached refresh → a
    // newly refreshed token.
    let mut candidates: Vec<String> = Vec::new();
    if file_valid {
        candidates.push(file_token.clone());
    }
    if let Some(t) = cached_token() {
        candidates.push(t);
    }
    if !file_valid {
        candidates.push(file_token.clone());
    }

    let mut last_err = SourceError::from("no usable token");
    for token in candidates {
        match call_usage(cfg, &token) {
            Ok(v) => return Ok(snapshot_from(&v, "claude-code")),
            Err(e) => {
                last_err = e;
                if !last_err.message.starts_with("HTTP 401") {
                    return Err(last_err); // network error / 429: refreshing won't help
                }
            }
        }
    }

    // Every token was rejected — refresh. The endpoint rotates refresh
    // tokens, so prefer the one we cached from the last refresh and fall
    // back to Claude Code's file.
    let file_refresh = oauth.get("refreshToken").and_then(Value::as_str);
    let refreshes: Vec<String> = cached_refresh()
        .into_iter()
        .chain(file_refresh.map(str::to_string))
        .collect();
    if refreshes.is_empty() {
        return Err(format!("{}; no refreshToken available", last_err.message).into());
    }
    let mut refresh_err = String::new();
    for r in refreshes {
        match refresh_token(cfg, &r) {
            Ok(fresh) => return call_usage(cfg, &fresh).map(|v| snapshot_from(&v, "claude-code")),
            Err(e) if e.rate_limited => return Err(e),
            Err(e) => refresh_err = e.message,
        }
    }
    Err(format!(
        "token expired and refresh failed ({refresh_err}) — open Claude Code once, or set session_cookie"
    )
    .into())
}

fn call_usage(cfg: &Config, token: &str) -> Result<Value, SourceError> {
    agent()
        .get("https://api.anthropic.com/api/oauth/usage")
        .set("Authorization", &format!("Bearer {token}"))
        .set("anthropic-beta", "oauth-2025-04-20")
        .set("User-Agent", &cfg.claude_user_agent)
        .call()
        .map_err(describe_http)?
        .into_json()
        .map_err(|e| format!("usage JSON: {e}").into())
}

fn token_cache_path() -> std::path::PathBuf {
    Config::dir().join("token-cache.json")
}

fn read_cache() -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(token_cache_path()).ok()?).ok()
}

/// Returns our cached access token if it is still valid.
fn cached_token() -> Option<String> {
    let v = read_cache()?;
    let exp = v.get("expires_at_ms").and_then(Value::as_i64)?;
    if exp <= Utc::now().timestamp_millis() + 60_000 {
        return None;
    }
    v.get("access_token")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The most recent refresh token we were issued. Refresh tokens rotate,
/// so this one is newer than the copy in Claude Code's file.
fn cached_refresh() -> Option<String> {
    read_cache()?
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Exchanges a refresh token for a new access token and caches it.
///
/// The endpoint must be form-encoded (it can hang on `application/json`)
/// and is slow — 40–60s responses are normal — hence the long timeout.
fn refresh_token(cfg: &Config, refresh: &str) -> Result<String, SourceError> {
    let v: Value = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(120))
        .build()
        .post(&cfg.oauth_token_url)
        .set("User-Agent", &cfg.claude_user_agent)
        .send_form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", OAUTH_CLIENT_ID),
        ])
        .map_err(describe_http)?
        .into_json()
        .map_err(|e| format!("refresh JSON: {e}"))?;
    let access = v
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("refresh response had no access_token")?
        .to_string();
    let ttl = v.get("expires_in").and_then(Value::as_i64).unwrap_or(3600);
    // Keep the rotated refresh token; fall back to the one we just used.
    let new_refresh = v
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or(refresh);
    let _ = std::fs::create_dir_all(Config::dir());
    let _ = std::fs::write(
        token_cache_path(),
        serde_json::json!({
            "access_token": access,
            "refresh_token": new_refresh,
            "expires_at_ms": Utc::now().timestamp_millis() + ttl * 1000,
        })
        .to_string(),
    );
    Ok(access)
}

/// Fallback: claude.ai internal API using the `sessionKey` cookie.
fn fetch_web(cfg: &Config) -> Result<Snapshot, SourceError> {
    let raw = cfg.session_cookie.clone().unwrap_or_default();
    let raw = raw.trim().to_string();
    let cookie = if raw.contains("sessionKey=") {
        raw
    } else {
        format!("sessionKey={raw}")
    };
    const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                      (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
    let a = agent();
    let orgs: Value = a
        .get("https://claude.ai/api/organizations")
        .set("Cookie", &cookie)
        .set("User-Agent", UA)
        .set("Accept", "application/json")
        .call()
        .map_err(describe_http)?
        .into_json()
        .map_err(|e| format!("orgs JSON: {e}"))?;
    let list = orgs
        .as_array()
        .ok_or("unexpected /organizations response")?;
    let org = list
        .iter()
        .find(|o| {
            o.get("capabilities")
                .and_then(Value::as_array)
                .is_some_and(|c| c.iter().any(|x| x.as_str() == Some("chat")))
        })
        .or_else(|| list.first())
        .ok_or("no organization found")?;
    let uuid = org
        .get("uuid")
        .and_then(Value::as_str)
        .ok_or("organization uuid missing")?;
    let v: Value = a
        .get(&format!("https://claude.ai/api/organizations/{uuid}/usage"))
        .set("Cookie", &cookie)
        .set("User-Agent", UA)
        .set("Accept", "application/json")
        .call()
        .map_err(describe_http)?
        .into_json()
        .map_err(|e| format!("usage JSON: {e}"))?;
    Ok(snapshot_from(&v, "claude.ai"))
}

fn describe_http(e: ureq::Error) -> SourceError {
    match e {
        ureq::Error::Status(429, r) => SourceError {
            message: "HTTP 429".into(),
            rate_limited: true,
            retry_after_secs: r
                .header("retry-after")
                .and_then(|v| parse_retry_after(v, Utc::now())),
        },
        ureq::Error::Status(401, _) | ureq::Error::Status(403, _) => {
            "HTTP 401/403 (token or cookie invalid/expired)".into()
        }
        ureq::Error::Status(code, _) => format!("HTTP {code}").into(),
        ureq::Error::Transport(t) => format!("network: {t}").into(),
    }
}

fn snapshot_from(v: &Value, source: &'static str) -> Snapshot {
    Snapshot {
        five_hour: parse_window(v, &["five_hour", "session"]),
        seven_day: parse_window(v, &["seven_day", "seven_day_overall", "weekly"]),
        source,
    }
}

/// Defensive parser: tries several key names and both string/number
/// timestamps, since these endpoints are not officially documented.
fn parse_window(v: &Value, keys: &[&str]) -> Option<WindowUsage> {
    for key in keys {
        let w = match v.get(*key) {
            Some(w) if w.is_object() => w,
            _ => continue,
        };
        let utilization = match w.get("utilization").and_then(Value::as_f64) {
            Some(u) => u.clamp(0.0, 100.0),
            None => continue,
        };
        let resets_at = w
            .get("resets_at")
            .or_else(|| w.get("resetsAt"))
            .and_then(parse_time);
        return Some(WindowUsage {
            utilization,
            resets_at,
        });
    }
    None
}

fn parse_time(v: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = v.as_str() {
        return DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.with_timezone(&Utc));
    }
    if let Some(n) = v.as_i64() {
        // Accept both seconds and milliseconds since epoch.
        let secs = if n > 100_000_000_000 { n / 1000 } else { n };
        return Utc.timestamp_opt(secs, 0).single();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn limited() -> SourceError {
        let r = ureq::Response::new(429, "Too Many Requests", "").unwrap();
        describe_http(ureq::Error::Status(429, r))
    }

    #[test]
    fn rate_limited_source_is_not_called_again() {
        let cfg = Config::default();
        let mut b = Backoff::default();
        let first = guarded(&mut b, &cfg, |_| Err(limited())).unwrap_err();
        assert!(matches!(first, FetchError::RateLimited { .. }));
        // Same deadline, and no second request (e.g. "refresh now").
        let second = guarded(&mut b, &cfg, |_| panic!("called while blocked")).unwrap_err();
        assert_eq!(first, second);
    }

    #[test]
    fn waits_for_the_rate_limit_then_returns_to_the_poll_interval() {
        let f = Fetcher::new(Config::default());
        let retry_at = Utc::now() + chrono::Duration::minutes(10);
        let wait = f.next_wait(&Err(FetchError::RateLimited { retry_at }));
        assert!((595..=601).contains(&wait.as_secs()), "{wait:?}");
        let wait = f.next_wait(&Err(FetchError::Other("network".into())));
        assert_eq!(wait.as_secs(), 180);
    }

    #[test]
    fn combined_errors() {
        let at = |m| Utc.with_ymd_and_hms(2026, 12, 21, 20, m, 0).unwrap();
        let rl = |m| FetchError::RateLimited { retry_at: at(m) };
        assert_eq!(combine(rl(20), rl(10)), rl(10));
        assert_eq!(
            combine(rl(20), FetchError::Other("HTTP 500".into())),
            FetchError::Other("OAuth: HTTP 429 | Web: HTTP 500".into())
        );
    }

    #[test]
    fn parses_oauth_shape() {
        let v = json!({
            "five_hour": { "utilization": 34, "resets_at": "2026-08-07T18:00:00Z" },
            "seven_day": { "utilization": 12.5, "resets_at": "2026-08-12T00:00:00+00:00" }
        });
        let s = snapshot_from(&v, "test");
        let fh = s.five_hour.unwrap();
        assert_eq!(fh.utilization, 34.0);
        assert!(fh.resets_at.is_some());
        assert_eq!(s.seven_day.unwrap().utilization, 12.5);
    }

    #[test]
    fn parses_alternate_keys_and_epoch() {
        let v = json!({
            "session": { "utilization": 80, "resetsAt": 1_754_580_000i64 },
            "weekly": { "utilization": 5 }
        });
        let s = snapshot_from(&v, "test");
        let fh = s.five_hour.unwrap();
        assert_eq!(fh.utilization, 80.0);
        assert!(fh.resets_at.is_some());
        assert!(s.seven_day.unwrap().resets_at.is_none());
    }

    #[test]
    fn epoch_millis_supported() {
        let t = parse_time(&json!(1_754_580_000_000i64)).unwrap();
        assert_eq!(t, parse_time(&json!(1_754_580_000i64)).unwrap());
    }

    #[test]
    fn missing_windows_are_none() {
        let s = snapshot_from(&json!({ "five_hour": null }), "test");
        assert!(s.five_hour.is_none());
        assert!(s.seven_day.is_none());
    }

    #[test]
    fn utilization_clamped() {
        let v = json!({ "five_hour": { "utilization": 250 } });
        assert_eq!(s_util(&v), 100.0);
        let v = json!({ "five_hour": { "utilization": -3 } });
        assert_eq!(s_util(&v), 0.0);
    }

    fn s_util(v: &Value) -> f64 {
        snapshot_from(v, "test").five_hour.unwrap().utilization
    }
}
