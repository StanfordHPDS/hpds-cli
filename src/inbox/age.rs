//! Timestamps and ages for inbox items: RFC 3339 parsing into unix seconds
//! and whole-day ages measured against an injected "now", using only std.

/// Seconds in a civil day; ages count whole days of this length.
const SECS_PER_DAY: i64 = 86_400;

/// How recently an item was updated, which picks its meta line color.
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
/// seconds. Fractional seconds are dropped. Returns `None` for anything
/// that is not a valid RFC 3339 date-time.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let year = digits(bytes, 0, 4)?;
    literal(bytes, 4, b'-')?;
    let month = digits(bytes, 5, 2)?;
    literal(bytes, 7, b'-')?;
    let day = digits(bytes, 8, 2)?;
    if !matches!(bytes.get(10), Some(b'T' | b't' | b' ')) {
        return None;
    }
    let hour = digits(bytes, 11, 2)?;
    literal(bytes, 13, b':')?;
    let minute = digits(bytes, 14, 2)?;
    literal(bytes, 16, b':')?;
    let second = digits(bytes, 17, 2)?;

    let mut pos = 19;
    if bytes.get(pos) == Some(&b'.') {
        pos += 1;
        let fraction_start = pos;
        while bytes.get(pos).is_some_and(u8::is_ascii_digit) {
            pos += 1;
        }
        if pos == fraction_start {
            return None;
        }
    }

    let offset_secs = match bytes.get(pos)? {
        b'Z' | b'z' => {
            pos += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            let offset_hour = digits(bytes, pos + 1, 2)?;
            literal(bytes, pos + 3, b':')?;
            let offset_minute = digits(bytes, pos + 4, 2)?;
            if offset_hour > 23 || offset_minute > 59 {
                return None;
            }
            pos += 6;
            let magnitude = offset_hour * 3600 + offset_minute * 60;
            if *sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    if pos != bytes.len() {
        return None;
    }

    // RFC 3339 allows a leap second, written as second 60.
    let valid = (1..=12).contains(&month)
        && (1..=days_in_month(year, month)).contains(&day)
        && hour <= 23
        && minute <= 59
        && second <= 60;
    if !valid {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * SECS_PER_DAY + hour * 3600 + minute * 60 + second - offset_secs)
}

/// The `len` ASCII digits starting at byte `start`, as a number.
fn digits(bytes: &[u8], start: usize, len: usize) -> Option<i64> {
    let field = bytes.get(start..start.checked_add(len)?)?;
    field.iter().try_fold(0_i64, |value, byte| {
        byte.is_ascii_digit()
            .then(|| value * 10 + i64::from(byte - b'0'))
    })
}

/// `Some(())` when byte `pos` is `expected`.
fn literal(bytes: &[u8], pos: usize, expected: u8) -> Option<()> {
    (bytes.get(pos) == Some(&expected)).then_some(())
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to the proleptic Gregorian date `year-month-day`
/// (negative before it), after Howard Hinnant's `days_from_civil`. Expects
/// a month in 1..=12 and a day valid for that month.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // Count years from March so the leap day falls at the end of the year.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Whole days from `updated_unix` to `now_unix`, rounded down. A timestamp
/// in the future (clock skew) counts as zero days.
pub fn age_days(updated_unix: i64, now_unix: i64) -> i64 {
    now_unix
        .saturating_sub(updated_unix)
        .div_euclid(SECS_PER_DAY)
        .max(0)
}

/// The human label for an age in whole days: `today`, `1 day ago`, or
/// `N days ago`.
pub fn age_label(days: i64) -> String {
    match days {
        ..=0 => "today".to_string(),
        1 => "1 day ago".to_string(),
        n => format!("{n} days ago"),
    }
}

/// The freshness tier for an age in whole days.
pub fn freshness(days: i64) -> Freshness {
    match days {
        ..=1 => Freshness::Fresh,
        2..=14 => Freshness::Recent,
        _ => Freshness::Stale,
    }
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
