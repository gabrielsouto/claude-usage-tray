use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::i18n::Lang;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// "auto", "pt" or "en".
    pub language: String,
    /// How often to poll the usage API, in seconds (minimum 60; 180 recommended).
    pub poll_interval_secs: u64,
    /// Send a Windows notification when usage crosses these percentages.
    pub notify_thresholds: Vec<u8>,
    /// Notify when a new 5h window starts.
    pub notify_on_reset: bool,
    /// Tray icon turns yellow at this percent used.
    pub icon_yellow_at: u8,
    /// Tray icon turns red at this percent used.
    pub icon_red_at: u8,
    /// Draw a dot in the middle of the ring showing the weekly pace:
    /// green = at or below pace, yellow = above pace but within today's
    /// target, red = past today's target.
    pub icon_pace_dot: bool,
    /// Override the path to Claude Code's credentials file
    /// (default: %USERPROFILE%\.claude\.credentials.json).
    pub credentials_path: Option<String>,
    /// claude.ai `sessionKey` cookie — fallback used when Claude Code
    /// credentials are unavailable. Paste just the value or the full
    /// `Cookie:` header.
    pub session_cookie: Option<String>,
    /// User-Agent sent to the OAuth usage endpoint. Without a
    /// `claude-code/...` UA the endpoint rate-limits aggressively.
    pub claude_user_agent: String,
    /// OAuth token endpoint used to refresh an expired access token.
    /// Configurable because Anthropic has moved it before (it used to be
    /// on console.anthropic.com).
    pub oauth_token_url: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: "auto".into(),
            poll_interval_secs: 180,
            notify_thresholds: vec![50, 80, 95],
            notify_on_reset: true,
            icon_yellow_at: 60,
            icon_red_at: 85,
            icon_pace_dot: true,
            credentials_path: None,
            session_cookie: None,
            claude_user_agent: "claude-code/2.0.0".into(),
            oauth_token_url: "https://platform.claude.com/v1/oauth/token".into(),
        }
    }
}

impl Config {
    pub fn dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("claude-usage-tray")
    }

    pub fn path() -> PathBuf {
        Self::dir().join("config.json")
    }

    /// Loads the config, creating a default file on first run so the user
    /// has something to edit.
    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
            Err(_) => {
                let cfg = Self::default();
                let _ = std::fs::create_dir_all(Self::dir());
                if let Ok(json) = serde_json::to_string_pretty(&cfg) {
                    let _ = std::fs::write(&path, json);
                }
                cfg
            }
        }
    }

    pub fn lang(&self) -> Lang {
        match self.language.as_str() {
            "pt" => Lang::Pt,
            "en" => Lang::En,
            _ => detect_lang(),
        }
    }

    pub fn credentials_file(&self) -> PathBuf {
        if let Some(p) = &self.credentials_path {
            return PathBuf::from(p);
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".claude")
            .join(".credentials.json")
    }
}

#[cfg(windows)]
fn detect_lang() -> Lang {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    const LANG_PORTUGUESE: u16 = 0x16;
    let id = unsafe { GetUserDefaultUILanguage() };
    if (id & 0x3ff) == LANG_PORTUGUESE {
        Lang::Pt
    } else {
        Lang::En
    }
}

#[cfg(not(windows))]
fn detect_lang() -> Lang {
    if std::env::var("LANG").unwrap_or_default().starts_with("pt") {
        Lang::Pt
    } else {
        Lang::En
    }
}
