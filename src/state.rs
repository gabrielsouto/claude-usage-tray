use chrono::{DateTime, Local, Utc};

use crate::config::Config;
use crate::i18n::{tr, Lang};
use crate::pace::{self, Pace};
use crate::usage::{FetchError, Snapshot};

pub struct Output {
    pub tooltip: String,
    /// Percent used for the icon; `None` means error (gray icon).
    pub utilization: Option<f64>,
    /// Weekly pace marker for the icon; `None` without 7d data.
    pub pace: Option<pace::Level>,
    /// (title, body) pairs to show as Windows notifications.
    pub notifications: Vec<(String, String)>,
}

pub struct AppState {
    cfg: Config,
    lang: Lang,
    last_util: Option<f64>,
    /// Last good reading and when it was taken, shown while rate-limited.
    last_snap: Option<(Snapshot, DateTime<Utc>)>,
}

impl AppState {
    pub fn new(cfg: Config) -> Self {
        let lang = cfg.lang();
        Self {
            cfg,
            lang,
            last_util: None,
            last_snap: None,
        }
    }

    pub fn apply(&mut self, res: Result<Snapshot, FetchError>) -> Output {
        match res {
            Err(FetchError::RateLimited { retry_at }) => self.rate_limited(retry_at, Utc::now()),
            Err(FetchError::Other(e)) => {
                self.error(&format!("Claude: {}\n{e}", tr(self.lang, "error")))
            }
            Ok(snap) => {
                let out = self.apply_ok(&snap);
                self.last_snap = Some((snap, Utc::now()));
                out
            }
        }
    }

    fn error(&self, tooltip: &str) -> Output {
        Output {
            tooltip: truncate(tooltip, 126),
            utilization: None,
            pace: None,
            notifications: Vec::new(),
        }
    }

    /// A 429 says nothing about the usage itself, so keep showing the last
    /// reading, with its time, for as long as its 5h window lasts.
    fn rate_limited(&self, retry_at: DateTime<Utc>, now: DateTime<Utc>) -> Output {
        let lang = self.lang;
        let retry = format!("{} {}", tr(lang, "next_try"), fmt_time(retry_at));
        let last = self.last_snap.as_ref().and_then(|(snap, taken)| {
            let util = snap.five_hour.as_ref().map_or(0.0, |w| w.utilization);
            let resets = snap.five_hour.as_ref().and_then(|w| w.resets_at);
            // An idle window has no reset time; trust it for an hour.
            let valid_until = resets.unwrap_or(*taken + chrono::Duration::hours(1));
            (valid_until > now).then_some((snap, taken, util, resets))
        });
        let Some((snap, taken, util, resets)) = last else {
            return self.error(&format!("Claude: {}\n{retry}", tr(lang, "rate_limited")));
        };
        let mut lines = vec![format!("5h: {util:.0}% {}", tr(lang, "used"))];
        if let Some(r) = resets {
            lines[0].push_str(&format!(
                " · {} {}",
                tr(lang, "resets"),
                fmt_reset_from(r, now)
            ));
        }
        let mut level = None;
        if let Some(w) = &snap.seven_day {
            if w.resets_at.map_or(true, |r| r > now) {
                level = Some(pace::compute(w.utilization, w.resets_at, now).level());
                lines.push(format!("7d: {:.0}% {}", w.utilization, tr(lang, "used")));
            }
        }
        lines.push(format!(
            "{} {} (HTTP 429)",
            tr(lang, "data_from"),
            fmt_time(*taken)
        ));
        lines.push(retry);
        Output {
            tooltip: truncate(&lines.join("\n"), 126),
            utilization: Some(util),
            pace: level,
            notifications: Vec::new(),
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
        let mut pace_level = None;
        if let Some(w) = &snap.seven_day {
            let p = pace::compute(w.utilization, w.resets_at, Utc::now());
            pace_level = Some(p.level());
            lines.push(format!(
                "7d: {:.0}% {} · {} {:.0}% · {} {:.0}%",
                w.utilization,
                tr(lang, "used"),
                tr(lang, "pace"),
                p.expected,
                tr(lang, "today_target"),
                p.today_target
            ));
            lines.push(pace_line(lang, &p));
        }

        Output {
            tooltip: truncate(&lines.join("\n"), 126),
            utilization: util.or(Some(0.0)),
            pace: pace_level,
            notifications,
        }
    }
}

/// "▼ 3 pts abaixo do ritmo · 13 livres hoje"
fn pace_line(lang: Lang, p: &Pace) -> String {
    let pts = p.diff.abs().round();
    let mut l = if pts < 1.0 {
        format!("● {}", tr(lang, "on_pace"))
    } else if p.diff > 0.0 {
        format!("▲ {pts:.0} pts {}", tr(lang, "above_pace"))
    } else {
        format!("▼ {pts:.0} pts {}", tr(lang, "below_pace"))
    };
    let left = p.today_left.round();
    if left >= 0.0 {
        l.push_str(&format!(" · {left:.0} {}", tr(lang, "free_today")));
    } else {
        l.push_str(&format!(" · {:.0} {}", -left, tr(lang, "over_today")));
    }
    l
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

fn fmt_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%H:%M").to_string()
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

    fn snap(util: f64) -> Result<Snapshot, FetchError> {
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
        let out = st.apply(Err(FetchError::Other("HTTP 500".into())));
        assert!(out.utilization.is_none());
        assert!(out.tooltip.contains("500"));
    }

    #[test]
    fn rate_limit_keeps_last_reading_until_its_window_ends() {
        for lang in ["pt", "en"] {
            let mut st = AppState::new(Config {
                language: lang.into(),
                ..Default::default()
            });
            let now = Utc::now();
            let resets = now + chrono::Duration::hours(3);
            st.apply(Ok(Snapshot {
                five_hour: Some(WindowUsage {
                    utilization: 100.0,
                    resets_at: Some(resets),
                }),
                seven_day: Some(WindowUsage {
                    utilization: 100.0,
                    resets_at: Some(now + chrono::Duration::hours(50)),
                }),
                source: "test",
            }));
            let retry_at = now + chrono::Duration::minutes(5);
            let out = st.rate_limited(retry_at, now);
            assert_eq!(out.utilization, Some(100.0));
            assert!(out.pace.is_some());
            assert!(out.notifications.is_empty());
            assert!(out.tooltip.contains("HTTP 429"), "{}", out.tooltip);
            assert!(
                out.tooltip.ends_with(&fmt_time(retry_at)),
                "{}",
                out.tooltip
            );

            // The 5h window is over: the old percentage no longer holds.
            let out = st.rate_limited(retry_at, resets);
            assert!(out.utilization.is_none());
            assert!(out.tooltip.contains("429"), "{}", out.tooltip);
        }
    }

    #[test]
    fn rate_limit_keeps_an_idle_reading_for_an_hour() {
        let mut st = state();
        st.apply(Ok(Snapshot {
            five_hour: None,
            seven_day: None,
            source: "test",
        }));
        let now = Utc::now();
        assert_eq!(st.rate_limited(now, now).utilization, Some(0.0));
        let later = now + chrono::Duration::minutes(61);
        assert!(st.rate_limited(later, later).utilization.is_none());
    }

    #[test]
    fn rate_limit_without_a_reading_is_gray_and_says_when_it_retries() {
        let retry_at = Utc::now() + chrono::Duration::minutes(5);
        let out = state().apply(Err(FetchError::RateLimited { retry_at }));
        assert!(out.utilization.is_none());
        assert!(
            out.tooltip.ends_with(&fmt_time(retry_at)),
            "{}",
            out.tooltip
        );
    }

    #[test]
    fn tooltip_fits_windows_limit() {
        let mut st = state();
        let out = st.apply(snap(33.0));
        assert!(out.tooltip.chars().count() <= 126);
        assert!(out.tooltip.contains("5h: 33%"));
        assert!(out.tooltip.contains("7d: 12% used · pace "));
        assert!(out.tooltip.contains("pace"), "{}", out.tooltip);
        assert!(out.tooltip.contains("today's target"), "{}", out.tooltip);
        assert!(out.pace.is_some());
    }

    #[test]
    fn busy_tooltip_still_fits() {
        // Long but realistic: 2-digit gaps, 4h59 left, Portuguese.
        let mut st = AppState::new(Config {
            language: "pt".into(),
            ..Default::default()
        });
        let out = st.apply(Ok(Snapshot {
            five_hour: Some(WindowUsage {
                utilization: 100.0,
                resets_at: Some(Utc::now() + chrono::Duration::minutes(299)),
            }),
            seven_day: Some(WindowUsage {
                utilization: 99.0,
                resets_at: Some(Utc::now() + chrono::Duration::hours(150)),
            }),
            source: "test",
        }));
        assert!(!out.tooltip.ends_with('…'), "{}", out.tooltip);
        assert!(out.tooltip.contains("além da meta"), "{}", out.tooltip);
    }

    #[test]
    fn pace_line_wording() {
        let p = |diff, today_left| Pace {
            expected: 47.0,
            diff,
            today_target: 57.0,
            today_left,
            day_ends: Utc::now(),
        };
        assert_eq!(
            pace_line(Lang::Pt, &p(-3.2, 13.1)),
            "▼ 3 pts abaixo do ritmo · 13 livres hoje"
        );
        assert_eq!(
            pace_line(Lang::En, &p(6.0, -2.0)),
            "▲ 6 pts above pace · 2 over target"
        );
        assert_eq!(
            pace_line(Lang::En, &p(0.3, 10.0)),
            "● on pace · 10 left today"
        );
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
