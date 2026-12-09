//! Timestamps and ages for inbox items: RFC 3339 parsing into unix seconds
//! and whole-day ages measured against an injected "now", using only std.

/// Seconds in a civil day; ages count whole days of this length.
const SECS_PER_DAY: i64 = 86_400;

/// How recently an item was updated, which picks its meta line colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// Updated today or one day ago.
    Fresh,
    /// Updated two to fourteen days ago.
    Recent,
    /// Updated fifteen or more days ago.
    Stale,
}

/// Parse an RFC 3339 timestamp such as `2026-12-09T06:21:52Z`,
/// `2026-12-09T06:21:52.123Z`, or `2026-12-09T08:21:52+02:00` into unix
/// seconds. Returns `None` for anything that is not a valid RFC 3339
/// date-time.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    let _ = text;
    todo!()
}

/// Whole days from `updated_unix` to `now_unix`, rounded down. A timestamp
/// in the future (clock skew) counts as zero days.
pub fn age_days(updated_unix: i64, now_unix: i64) -> i64 {
    let _ = (updated_unix, now_unix, SECS_PER_DAY);
    todo!()
}

/// The human label for an age in whole days: `today`, `1 day ago`, or
/// `N days ago`.
pub fn age_label(days: i64) -> String {
    let _ = days;
    todo!()
}

/// The freshness tier for an age in whole days.
pub fn freshness(days: i64) -> Freshness {
    let _ = days;
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_utc_timestamp_as_github_sends_it() {
        assert_eq!(parse_rfc3339("2026-12-09T06:21:52Z"), Some(1_796_797_312));
        assert_eq!(parse_rfc3339("2026-12-09T12:00:00Z"), Some(1_796_817_600));
    }

    #[test]
    fn parses_the_epoch_dates_before_it_and_leap_days() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("1969-12-31T23:59:59Z"), Some(-1));
        assert_eq!(parse_rfc3339("2000-02-29T23:59:59Z"), Some(951_868_799));
    }

    #[test]
    fn fractional_seconds_are_accepted_and_truncated() {
        assert_eq!(
            parse_rfc3339("2026-12-09T06:21:52.987654Z"),
            Some(1_796_797_312)
        );
        assert_eq!(parse_rfc3339("2026-12-09T06:21:52.5Z"), Some(1_796_797_312));
    }

    #[test]
    fn offsets_are_converted_to_utc() {
        assert_eq!(
            parse_rfc3339("2026-12-09T08:21:52+02:00"),
            Some(1_796_797_312)
        );
        assert_eq!(
            parse_rfc3339("2026-12-09T00:51:52-05:30"),
            Some(1_796_797_312)
        );
        assert_eq!(
            parse_rfc3339("2026-12-09T06:21:52+00:00"),
            Some(1_796_797_312)
        );
    }

    #[test]
    fn lowercase_separators_are_accepted() {
        assert_eq!(parse_rfc3339("2026-12-09t06:21:52z"), Some(1_796_797_312));
    }

    #[test]
    fn invalid_timestamps_are_rejected_without_panicking() {
        for text in [
            "",
            "yesterday",
            "2026-12-09",
            "2026-12-09T06:21:52",
            "2026-12-09T06:21:52Zjunk",
            "2026-12-09T06:21Z",
            "2026-13-01T00:00:00Z",
            "2026-00-01T00:00:00Z",
            "2026-02-29T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2026-12-00T00:00:00Z",
            "2026-12-09T24:00:00Z",
            "2026-12-09T06:60:00Z",
            "2026-12-09T06:21:61Z",
            "2026-12-09T06:21:52.Z",
            "2026-12-09T06:21:52+24:00",
            "2026-12-09T06:21:52+02:60",
            "2026-12-09T06:21:52+0200",
            "2026-12-09T06:21:52+02",
            "+026-12-09T06:21:52Z",
            "２０２６-12-09T06:21:52Z",
            "2026-12-09T06:21:5２Z",
        ] {
            assert_eq!(parse_rfc3339(text), None, "{text:?} should be rejected");
        }
    }

    #[test]
    fn age_counts_whole_days_at_the_boundaries() {
        let now = 1_796_817_600;
        assert_eq!(age_days(now, now), 0);
        assert_eq!(age_days(now - (SECS_PER_DAY - 1), now), 0);
        assert_eq!(age_days(now - SECS_PER_DAY, now), 1);
        assert_eq!(age_days(now - 2 * SECS_PER_DAY + 1, now), 1);
        assert_eq!(age_days(now - 14 * SECS_PER_DAY, now), 14);
        assert_eq!(age_days(now - 15 * SECS_PER_DAY, now), 15);
    }

    #[test]
    fn a_future_timestamp_counts_as_today() {
        let now = 1_796_817_600;
        assert_eq!(age_days(now + 3 * SECS_PER_DAY, now), 0);
    }

    #[test]
    fn extreme_timestamps_do_not_overflow() {
        assert_eq!(age_days(i64::MAX, i64::MIN), 0);
        assert!(age_days(i64::MIN, i64::MAX) > 0);
    }

    #[test]
    fn age_labels_read_naturally() {
        assert_eq!(age_label(0), "today");
        assert_eq!(age_label(1), "1 day ago");
        assert_eq!(age_label(2), "2 days ago");
        assert_eq!(age_label(15), "15 days ago");
    }

    #[test]
    fn freshness_tiers_split_at_one_and_fourteen_days() {
        assert_eq!(freshness(0), Freshness::Fresh);
        assert_eq!(freshness(1), Freshness::Fresh);
        assert_eq!(freshness(2), Freshness::Recent);
        assert_eq!(freshness(14), Freshness::Recent);
        assert_eq!(freshness(15), Freshness::Stale);
    }
}
