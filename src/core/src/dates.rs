//! Dates for kb_history: a strict parser for the two forms a client may
//! send, and the conversion between a Unix time and the one form the core
//! and the storage adapters use, `YYYY-MM-DDTHH:MM:SSZ` in UTC.
//!
//! The core has no clock. A client names its dates, so "this week" is the
//! client's own word.

/// The first year accepted.
pub const FIRST_YEAR: i64 = 1970;

/// The last year accepted.
pub const LAST_YEAR: i64 = 9999;

/// A start date as the storage takes it: `YYYY-MM-DD` means the start of
/// that day, a full timestamp is kept. `None` for anything else.
pub fn normalise_since(s: &str) -> Option<String> {
    normalise(s, false)
}

/// An end date as the storage takes it: `YYYY-MM-DD` means the last second
/// of that day, a full timestamp is kept. `None` for anything else.
pub fn normalise_until(s: &str) -> Option<String> {
    normalise(s, true)
}

/// Checks `s` and returns the full form. A date without a time takes the
/// start of its day, or its last second when `end_of_day`.
fn normalise(s: &str, end_of_day: bool) -> Option<String> {
    let full = if s.len() == 10 {
        let late = end_of_day && !cfg!(feature = "break_date_end_of_day");
        let time = if late { "T23:59:59Z" } else { "T00:00:00Z" };
        format!("{s}{time}")
    } else {
        s.to_owned()
    };
    // The whole form is checked, so a date-only text is checked as well.
    unix_from_iso(&full)?;
    Some(full)
}

/// The Unix time of `YYYY-MM-DDTHH:MM:SSZ`, strictly. `None` for any other
/// form, an impossible date or a year outside [`FIRST_YEAR`] to
/// [`LAST_YEAR`].
pub fn unix_from_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 20 {
        return None;
    }
    let shape = b"dddd-dd-ddTdd:dd:ddZ";
    for (c, want) in b.iter().zip(shape) {
        let ok = if *want == b'd' {
            c.is_ascii_digit()
        } else {
            c == want
        };
        if !ok && !cfg!(feature = "break_date_shape") {
            return None;
        }
    }
    let n = |from: usize, to: usize| -> i64 {
        b[from..to]
            .iter()
            .fold(0i64, |a, d| a * 10 + i64::from(d - b'0'))
    };
    let (year, month, day) = (n(0, 4), n(5, 7), n(8, 10));
    let (hour, minute, second) = (n(11, 13), n(14, 16), n(17, 19));
    if (!(FIRST_YEAR..=LAST_YEAR).contains(&year)
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59)
        && !cfg!(feature = "break_date_calendar")
    {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day count from 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `YYYY-MM-DDTHH:MM:SSZ` for a Unix time.
pub fn iso_from_unix(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::{iso_from_unix, normalise_since, normalise_until, unix_from_iso};

    #[test]
    fn date_only_since_is_the_start_of_the_day() {
        assert_eq!(
            normalise_since("2026-12-14").as_deref(),
            Some("2026-12-14T00:00:00Z")
        );
    }

    #[test]
    fn date_only_until_is_the_end_of_the_day() {
        assert_eq!(
            normalise_until("2026-12-14").as_deref(),
            Some("2026-12-14T23:59:59Z")
        );
    }

    #[test]
    fn a_full_timestamp_is_kept_by_both() {
        for s in ["2026-12-14T08:15:30Z", "2027-01-15T08:00:00Z"] {
            assert_eq!(normalise_since(s).as_deref(), Some(s));
            assert_eq!(normalise_until(s).as_deref(), Some(s));
        }
    }

    #[test]
    fn impossible_dates_are_refused() {
        for s in [
            "2026-13-01",
            "2026-00-10",
            "2026-12-00",
            "2026-12-32",
            "2026-02-29",
            "2026-04-31",
            "2026-12-14T24:00:00Z",
            "2026-12-14T23:60:00Z",
            "2026-12-14T23:59:60Z",
        ] {
            assert_eq!(normalise_since(s), None, "{s}");
            assert_eq!(normalise_until(s), None, "{s}");
        }
    }

    #[test]
    fn a_leap_day_is_accepted_in_a_leap_year_only() {
        assert!(normalise_since("2028-02-29").is_some());
        assert!(normalise_since("2000-02-29").is_some());
        assert!(normalise_since("2100-02-29").is_none());
        assert!(normalise_since("2027-02-29").is_none());
    }

    #[test]
    fn other_forms_are_refused() {
        for s in [
            "",
            "yesterday",
            "26-12-14",
            "2026-1-4",
            "2026/12/14",
            " 2026-12-14",
            "2026-12-14 ",
            "2026-12-14\n",
            "2026-12-14T08:15:30",
            "2026-12-14T08:15Z",
            "2026-12-14T08:15:30+03:00",
            "2026-12-14T08:15:30.000Z",
            "2026-12-14 08:15:30Z",
            "2026-12-14t08:15:30z",
            "2026-12-14T08:15:30z",
            "1969-12-31",
            "\u{662}\u{660}\u{662}\u{666}-12-14",
            "2026-12-14\u{200b}",
        ] {
            assert_eq!(normalise_since(s), None, "{s:?}");
            assert_eq!(normalise_until(s), None, "{s:?}");
        }
    }

    #[test]
    fn unix_and_text_agree() {
        assert_eq!(unix_from_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_from_iso("2027-01-15T08:00:00Z"), Some(1_800_000_000));
        assert_eq!(iso_from_unix(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_from_unix(1_800_000_000), "2027-01-15T08:00:00Z");
        assert_eq!(unix_from_iso("2028-02-29T23:59:59Z"), Some(1_835_481_599));
        assert_eq!(iso_from_unix(1_835_481_599), "2028-02-29T23:59:59Z");
    }

    #[test]
    fn unix_and_text_round_trip() {
        for secs in [
            0,
            1,
            86_399,
            86_400,
            951_782_400,
            1_800_000_001,
            4_102_444_800,
        ] {
            let text = iso_from_unix(secs);
            assert_eq!(unix_from_iso(&text), Some(secs), "{text}");
        }
    }

    #[test]
    fn text_order_is_time_order() {
        let a = iso_from_unix(1_800_000_000);
        let b = iso_from_unix(1_800_000_001);
        let c = iso_from_unix(1_900_000_000);
        assert!(a < b && b < c);
    }
}
