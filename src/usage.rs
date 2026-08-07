use chrono::{DateTime, TimeZone, Utc};
use serde_json::Value;
use std::time::Duration;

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

/// Fetch usage: Claude Code OAuth credentials first, then the claude.ai
/// cookie fallback if one is configured.
pub fn fetch(cfg: &Config) -> Result<Snapshot, String> {
    let oauth_err = match fetch_oauth(cfg) {
        Ok(s) => return Ok(s),
        Err(e) => e,
    };
    let has_cookie = cfg
        .session_cookie
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    if has_cookie {
        match fetch_web(cfg) {
            Ok(s) => Ok(s),
            Err(e) => Err(format!("OAuth: {oauth_err} | Web: {e}")),
        }
    } else {
        Err(oauth_err)
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .build()
}

/// Reads Claude Code's credentials file and calls the same endpoint that
/// powers the `/usage` command in Claude Code.
fn fetch_oauth(cfg: &Config) -> Result<Snapshot, String> {
    let path = cfg.credentials_file();
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("credentials ({}): {e}", path.display()))?;
    let creds: Value =
        serde_json::from_str(&raw).map_err(|e| format!("credentials JSON: {e}"))?;
    let oauth = creds.get("claudeAiOauth").unwrap_or(&creds);
    let token = oauth
        .get("accessToken")
        .and_then(Value::as_str)
        .ok_or("accessToken not found in credentials file")?;
    if let Some(exp_ms) = oauth.get("expiresAt").and_then(Value::as_i64) {
        if Utc::now().timestamp_millis() > exp_ms {
            return Err("Claude Code token expired — open Claude Code once to refresh it".into());
        }
    }
    let resp = agent()
        .get("https://api.anthropic.com/api/oauth/usage")
        .set("Authorization", &format!("Bearer {token}"))
        .set("anthropic-beta", "oauth-2025-04-20")
        .set("User-Agent", &cfg.claude_user_agent)
        .call()
        .map_err(describe_http)?;
    let v: Value = resp.into_json().map_err(|e| format!("usage JSON: {e}"))?;
    Ok(snapshot_from(&v, "claude-code"))
}

/// Fallback: claude.ai internal API using the `sessionKey` cookie.
fn fetch_web(cfg: &Config) -> Result<Snapshot, String> {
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
    let list = orgs.as_array().ok_or("unexpected /organizations response")?;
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

fn describe_http(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(429, _) => {
            "HTTP 429 (rate limited — try a larger poll_interval_secs)".into()
        }
        ureq::Error::Status(401, _) | ureq::Error::Status(403, _) => {
            "HTTP 401/403 (token or cookie invalid/expired)".into()
        }
        ureq::Error::Status(code, _) => format!("HTTP {code}"),
        ureq::Error::Transport(t) => format!("network: {t}"),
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
