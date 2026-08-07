use chrono::{DateTime, Local, Utc};

use crate::config::Config;
use crate::i18n::{tr, Lang};
use crate::usage::Snapshot;

pub struct Output {
    pub tooltip: String,
    /// Percent used for the icon; `None` means error (gray icon).
    pub utilization: Option<f64>,
    /// (title, body) pairs to show as Windows notifications.
    pub notifications: Vec<(String, String)>,
}

pub struct AppState {
    cfg: Config,
    lang: Lang,
    last_util: Option<f64>,
}

impl AppState {
    pub fn new(cfg: Config) -> Self {
        let lang = cfg.lang();
        Self {
            cfg,
            lang,
            last_util: None,
        }
    }

    pub fn apply(&mut self, res: Result<Snapshot, String>) -> Output {
        match res {
            Err(e) => Output {
                tooltip: truncate(&format!("Claude: {}\n{e}", tr(self.lang, "error")), 126),
                utilization: None,
                notifications: Vec::new(),
            },
            Ok(snap) => self.apply_ok(&snap),
        }
    }

    fn apply_ok(&mut self, snap: &Snapshot) -> Output {
        let lang = self.lang;
        let util = snap.five_hour.as_ref().map(|w| w.utilization);
        let mut notifications = Vec::new();

        if let Some(now_u) = util {
            if let Some(prev) = self.last_util {
                // Crossed one or more thresholds upward → notify the highest.
                if let Some(&t) = self
                    .cfg
                    .notify_thresholds
                    .iter()
                    .filter(|&&t| prev < t as f64 && now_u >= t as f64)
                    .max()
                {
                    let _ = t; // highest crossed threshold; body shows the real %
                    notifications.push((
                        tr(lang, "notif_title").to_string(),
                        threshold_text(lang, now_u, snap),
                    ));
                }
                // Usage dropped noticeably → a new 5h window started.
                if self.cfg.notify_on_reset && now_u + 5.0 < prev {
                    notifications.push((
                        tr(lang, "notif_title").to_string(),
                        tr(lang, "reset_body").to_string(),
                    ));
                }
            }
            self.last_util = Some(now_u);
        }

        let mut lines = Vec::new();
        match &snap.five_hour {
            Some(w) => {
                let mut l = format!("5h: {:.0}% {}", w.utilization, tr(lang, "used"));
                if let Some(r) = w.resets_at {
                    l.push_str(&format!(" · {} {}", tr(lang, "resets"), fmt_reset(r)));
                }
                lines.push(l);
            }
            None => lines.push(format!("5h: 0% {}", tr(lang, "used"))),
        }
        if let Some(w) = &snap.seven_day {
            lines.push(format!("7d: {:.0}% {}", w.utilization, tr(lang, "used")));
        }

        Output {
            tooltip: truncate(&lines.join("\n"), 126),
            utilization: util.or(Some(0.0)),
            notifications,
        }
    }
}

fn threshold_text(lang: Lang, util: f64, snap: &Snapshot) -> String {
    let reset = snap
        .five_hour
        .as_ref()
        .and_then(|w| w.resets_at)
        .map(fmt_reset);
    match (lang, reset) {
        (Lang::Pt, Some(r)) => {
            format!("Você já usou {util:.0}% da janela de 5h. Reseta {r}.")
        }
        (Lang::Pt, None) => format!("Você já usou {util:.0}% da janela de 5h."),
        (Lang::En, Some(r)) => {
            format!("You've used {util:.0}% of your 5h window. Resets {r}.")
        }
        (Lang::En, None) => format!("You've used {util:.0}% of your 5h window."),
    }
}

/// "16:00 (2h13)" — local reset time plus time remaining.
pub fn fmt_reset(at: DateTime<Utc>) -> String {
    fmt_reset_from(at, Utc::now())
}

fn fmt_reset_from(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    let mins = (at - now).num_minutes().max(0);
    let left = if mins >= 60 {
        format!("{}h{:02}", mins / 60, mins % 60)
    } else {
        format!("{mins}min")
    };
    format!("{} ({})", local.format("%H:%M"), left)
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::WindowUsage;
    use chrono::TimeZone;

    fn snap(util: f64) -> Result<Snapshot, String> {
        Ok(Snapshot {
            five_hour: Some(WindowUsage {
                utilization: util,
                resets_at: Some(Utc.with_ymd_and_hms(2026, 8, 7, 18, 0, 0).unwrap()),
            }),
            seven_day: Some(WindowUsage {
                utilization: 12.0,
                resets_at: None,
            }),
            source: "test",
        })
    }

    fn state() -> AppState {
        let mut cfg = Config::default();
        cfg.language = "en".into();
        AppState::new(cfg)
    }

    #[test]
    fn no_notification_on_first_sample() {
        let mut st = state();
        let out = st.apply(snap(90.0));
        assert!(out.notifications.is_empty());
        assert_eq!(out.utilization, Some(90.0));
    }

    #[test]
    fn notifies_once_when_crossing_threshold() {
        let mut st = state();
        st.apply(snap(45.0));
        let out = st.apply(snap(55.0));
        assert_eq!(out.notifications.len(), 1);
        assert!(out.notifications[0].1.contains("55%"));
        // No repeat while staying above the threshold.
        let out = st.apply(snap(60.0));
        assert!(out.notifications.is_empty());
    }

    #[test]
    fn crossing_two_thresholds_notifies_once() {
        let mut st = state();
        st.apply(snap(40.0));
        let out = st.apply(snap(85.0));
        assert_eq!(out.notifications.len(), 1);
    }

    #[test]
    fn reset_detected_when_usage_drops() {
        let mut st = state();
        st.apply(snap(85.0));
        let out = st.apply(snap(2.0));
        assert_eq!(out.notifications.len(), 1);
        assert!(out.notifications[0].1.contains("100%"));
    }

    #[test]
    fn error_gives_gray_icon_and_message() {
        let mut st = state();
        let out = st.apply(Err("HTTP 429".into()));
        assert!(out.utilization.is_none());
        assert!(out.tooltip.contains("429"));
    }

    #[test]
    fn tooltip_fits_windows_limit() {
        let mut st = state();
        let out = st.apply(snap(33.0));
        assert!(out.tooltip.chars().count() <= 126);
        assert!(out.tooltip.contains("5h: 33%"));
        assert!(out.tooltip.contains("7d: 12%"));
    }

    #[test]
    fn remaining_time_formats() {
        let now = Utc.with_ymd_and_hms(2026, 8, 7, 15, 47, 0).unwrap();
        let at = Utc.with_ymd_and_hms(2026, 8, 7, 18, 0, 0).unwrap();
        let s = fmt_reset_from(at, now);
        assert!(s.contains("(2h13)"), "was {s}");
        let s = fmt_reset_from(at, Utc.with_ymd_and_hms(2026, 8, 7, 17, 15, 0).unwrap());
        assert!(s.contains("(45min)"), "was {s}");
    }

    #[test]
    fn truncate_respects_limit() {
        let long = "x".repeat(300);
        assert_eq!(truncate(&long, 126).chars().count(), 126);
    }
}
