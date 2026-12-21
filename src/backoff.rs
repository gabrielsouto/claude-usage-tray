use chrono::{DateTime, Duration, Utc};

/// First wait after a 429; doubles on each further 429 in a row.
const FIRST_SECS: i64 = 5 * 60;
const MAX_SECS: i64 = 30 * 60;
/// Longest `Retry-After` we follow.
const MAX_RETRY_AFTER_SECS: i64 = 60 * 60;

/// Holds one data source back after it answers HTTP 429.
///
/// The usage endpoint can stay rate-limited for a long time and often sends
/// no usable `Retry-After`, so polling at the normal pace never lets it recover.
#[derive(Default)]
pub struct Backoff {
    hits: u32,
    until: Option<DateTime<Utc>>,
}

impl Backoff {
    /// When the source may be called again; `None` if it may be called now.
    pub fn blocked_until(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.until.filter(|&u| u > now)
    }

    /// Records a 429 and returns when to try again: never sooner than the
    /// regular poll interval.
    pub fn limited(
        &mut self,
        now: DateTime<Utc>,
        retry_after_secs: Option<i64>,
        poll_secs: u64,
    ) -> DateTime<Utc> {
        let step = (FIRST_SECS << self.hits.min(8)).min(MAX_SECS);
        let asked = retry_after_secs.unwrap_or(0).min(MAX_RETRY_AFTER_SECS);
        // A day is far beyond any sensible interval; it keeps the sum in range.
        let poll = poll_secs.min(86_400) as i64;
        self.hits = self.hits.saturating_add(1);
        let until = now + Duration::seconds(step.max(asked).max(poll));
        self.until = Some(until);
        until
    }

    /// The source answered something other than 429.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// `Retry-After` is either a number of seconds or an HTTP date.
pub fn parse_retry_after(v: &str, now: DateTime<Utc>) -> Option<i64> {
    let v = v.trim();
    if let Ok(secs) = v.parse::<i64>() {
        return (secs >= 0).then_some(secs);
    }
    let at = DateTime::parse_from_rfc2822(v).ok()?;
    Some((at.with_timezone(&Utc) - now).num_seconds().max(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 21, 20, 0, 0).unwrap()
    }

    #[test]
    fn doubles_up_to_the_cap_and_clears() {
        let mut b = Backoff::default();
        let mins: Vec<i64> = (0..5)
            .map(|_| (b.limited(now(), None, 180) - now()).num_minutes())
            .collect();
        assert_eq!(mins, [5, 10, 20, 30, 30]);
        b.clear();
        assert!(b.blocked_until(now()).is_none());
        assert_eq!((b.limited(now(), None, 180) - now()).num_minutes(), 5);
    }

    #[test]
    fn blocks_only_until_the_deadline() {
        let mut b = Backoff::default();
        let until = b.limited(now(), None, 180);
        assert_eq!(b.blocked_until(now()), Some(until));
        assert!(b.blocked_until(until).is_none());
    }

    #[test]
    fn retry_after_and_poll_interval_can_only_lengthen_the_wait() {
        let wait = |ra, poll| (Backoff::default().limited(now(), ra, poll) - now()).num_seconds();
        assert_eq!(wait(Some(0), 180), 300); // seen in practice
        assert_eq!(wait(Some(1200), 180), 1200);
        assert_eq!(wait(Some(i64::MAX), 180), 3600);
        assert_eq!(wait(None, 900), 900);
        assert_eq!(wait(None, u64::MAX), 86_400);
    }

    #[test]
    fn parses_retry_after_forms() {
        assert_eq!(parse_retry_after(" 120 ", now()), Some(120));
        assert_eq!(
            parse_retry_after("Mon, 21 Dec 2026 20:10:00 GMT", now()),
            Some(600)
        );
        assert_eq!(parse_retry_after("-5", now()), None);
        assert_eq!(parse_retry_after("soon", now()), None);
    }
}
