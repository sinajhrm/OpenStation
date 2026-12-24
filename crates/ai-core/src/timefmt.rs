//! Times as text, always in UTC: RFC 3339 (`2015-08-30T12:36:00Z`, the
//! form sign-in files and token answers carry their expiry in), HTTP-dates
//! (RFC 9110 §5.6.7, the date form of `Retry-After`), the two date forms a
//! signed AWS request carries, and the day count behind them.
//!
//! A time here is whole seconds since 1970-01-01T00:00:00Z, the same count
//! as [`crate::usage::now`]. Leap seconds are not counted, as in every
//! system clock.

/// Seconds in a day.
const DAY_S: u64 = 86_400;

/// Whether the year has a 29 February (Gregorian calendar).
fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The days of a month; 0 when there is no such month.
fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// The day number of a date: days since 1970-01-01, negative before it
/// (Howard Hinnant's `days_from_civil`, proleptic Gregorian calendar).
/// `None` when there is no such date: a month outside 1..=12 or a day the
/// month does not have.
#[must_use]
pub fn days_from_civil(year: i32, month: u32, day: u32) -> Option<i64> {
    let year = i64::from(year);
    if day == 0 || day > days_in_month(year, month) {
        return None;
    }
    let (m, d) = (i64::from(month), i64::from(day));
    // The year starts in March, so a leap day is the last day of its year.
    let y = if m <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y.rem_euclid(400);
    let day_of_year = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

/// The date of a day number: year, month (1..=12) and day (1..=31) of
/// `days` since 1970-01-01 (Howard Hinnant's `civil_from_days`; the
/// opposite of [`days_from_civil`]).
#[must_use]
pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // `month` is 1..=12 and `day` 1..=31 by construction.
    (year, month as u32, day as u32)
}

/// Year, month, day, hour, minute and second (UTC) of a time.
fn utc_parts(unix_s: u64) -> (i64, u32, u32, u64, u64, u64) {
    let days = i64::try_from(unix_s / DAY_S).unwrap_or(i64::MAX);
    let (year, month, day) = civil_from_days(days);
    let second_of_day = unix_s % DAY_S;
    (
        year,
        month,
        day,
        second_of_day / 3600,
        second_of_day / 60 % 60,
        second_of_day % 60,
    )
}

/// The byte at `at`.
fn byte(text: &[u8], at: usize) -> Option<u8> {
    text.get(at).copied()
}

/// The number written as exactly `count` digits from `at`.
fn digits(text: &[u8], at: usize, count: usize) -> Option<u32> {
    let mut value = 0u32;
    for &c in text.get(at..at.checked_add(count)?)? {
        if !c.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(c - b'0'))?;
    }
    Some(value)
}

/// The time an RFC 3339 date-time names, in seconds since 1970; `None`
/// when the text is not one, names no real date, or lies before 1970.
///
/// Read as RFC 3339 §5.6 writes it: `YYYY-MM-DD`, then `T` (or `t`, or a
/// space), `HH:MM:SS`, an optional fraction of a second (dropped: the
/// answer is whole seconds), and the offset from UTC that the grammar
/// requires: `Z` (or `z`) or `+hh:mm` / `-hh:mm`. A leap second (`:60`, RFC
/// 3339 §5.7) is read as the second after `:59`.
#[must_use]
pub fn parse_rfc3339(text: &str) -> Option<u64> {
    let t = text.as_bytes();
    let year = digits(t, 0, 4)?;
    let month = digits(t, 5, 2)?;
    let day = digits(t, 8, 2)?;
    let hour = digits(t, 11, 2)?;
    let minute = digits(t, 14, 2)?;
    let second = digits(t, 17, 2)?;
    let separators = byte(t, 4)? == b'-'
        && byte(t, 7)? == b'-'
        && matches!(byte(t, 10)?, b'T' | b't' | b' ')
        && byte(t, 13)? == b':'
        && byte(t, 16)? == b':';
    if !separators || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut at = 19;
    if byte(t, at) == Some(b'.') {
        let first = at + 1;
        at = first;
        while byte(t, at).is_some_and(|c| c.is_ascii_digit()) {
            at += 1;
        }
        if at == first {
            return None;
        }
    }
    let offset_s = match byte(t, at)? {
        b'Z' | b'z' if at + 1 == t.len() => 0,
        sign @ (b'+' | b'-') if at + 6 == t.len() && byte(t, at + 3)? == b':' => {
            let hours = digits(t, at + 1, 2)?;
            let minutes = digits(t, at + 4, 2)?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            let ahead_s = i64::from(hours * 3600 + minutes * 60);
            if sign == b'+' { ahead_s } else { -ahead_s }
        }
        _ => return None,
    };
    let days = days_from_civil(i32::try_from(year).ok()?, month, day)?;
    let local_s = days * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    u64::try_from(local_s - offset_s).ok()
}

/// The short day names of an HTTP-date (RFC 9110 §5.6.7 `day-name`).
const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// The long day names of the obsolete RFC 850 form (`day-name-l`).
const LONG_DAY_NAMES: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The month names of an HTTP-date (`month`).
const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The month (1..=12) whose name is the three bytes at `at`.
fn month_at(t: &[u8], at: usize) -> Option<u32> {
    let name = t.get(at..at.checked_add(3)?)?;
    MONTH_NAMES
        .iter()
        .position(|m| m.as_bytes() == name)
        .and_then(|i| u32::try_from(i + 1).ok())
}

/// `HH:MM:SS` at `at` (`time-of-day`; a second of 60 is a leap second, as
/// in [`parse_rfc3339`]): seconds into the day.
fn time_of_day_at(t: &[u8], at: usize) -> Option<u32> {
    let (hour, minute, second) = (
        digits(t, at, 2)?,
        digits(t, at + 3, 2)?,
        digits(t, at + 6, 2)?,
    );
    let colons = byte(t, at + 2)? == b':' && byte(t, at + 5)? == b':';
    (colons && hour <= 23 && minute <= 59 && second <= 60)
        .then_some(hour * 3600 + minute * 60 + second)
}

/// Seconds since 1970 of a date and a time of day; `None` before 1970 or
/// for a date that does not exist.
fn unix_of(year: i64, month: u32, day: u32, second_of_day: u32) -> Option<u64> {
    let days = days_from_civil(i32::try_from(year).ok()?, month, day)?;
    u64::try_from(days * 86_400 + i64::from(second_of_day)).ok()
}

/// The time an HTTP-date names (the form of `Retry-After`, RFC 9110
/// §5.6.7), in seconds since 1970; `None` when the text is not one. See
/// [`parse_http_date_at`]; the obsolete two-digit years are read against
/// the clock of this computer.
#[must_use]
pub fn parse_http_date(text: &str) -> Option<u64> {
    parse_http_date_at(text, crate::usage::now())
}

/// The time an HTTP-date names, in seconds since 1970, with `now` (seconds
/// since 1970) for the two-digit years of the obsolete RFC 850 form.
///
/// RFC 9110 §5.6.7: "A recipient that parses a timestamp value in an HTTP
/// field MUST accept all three HTTP-date formats", and "HTTP-date is case
/// sensitive". The three, exactly as its grammar writes them (always GMT):
/// - `IMF-fixdate = day-name "," SP date1 SP time-of-day SP GMT`, as in
///   `Sun, 06 Nov 1994 08:49:37 GMT` (what senders must write);
/// - `rfc850-date = day-name-l "," SP date2 SP time-of-day SP GMT` with
///   `date2 = day "-" month "-" 2DIGIT`: `Sunday, 06-Nov-94 08:49:37 GMT`;
///   a two-digit year that "appears to be more than 50 years in the future"
///   is read as the most recent past year with the same last two digits;
/// - `asctime-date = day-name SP date3 SP time-of-day SP year` with
///   `date3 = month SP ( 2DIGIT / ( SP 1DIGIT ))`: `Sun Nov  6 08:49:37
///   1994`.
///
/// The day name must be one of the grammar's but is not checked against
/// the date.
#[must_use]
pub fn parse_http_date_at(text: &str, now: u64) -> Option<u64> {
    let t = text.as_bytes();
    imf_fixdate(t)
        .or_else(|| rfc850_date(t, now))
        .or_else(|| asctime_date(t))
}

/// The three bytes at the start are a short day name.
fn starts_with_day_name(t: &[u8]) -> bool {
    t.get(0..3)
        .is_some_and(|name| DAY_NAMES.iter().any(|d| d.as_bytes() == name))
}

/// `Sun, 06 Nov 1994 08:49:37 GMT`.
fn imf_fixdate(t: &[u8]) -> Option<u64> {
    if t.len() != 29 || !starts_with_day_name(t) {
        return None;
    }
    let shape = t.get(3..5)? == b", "
        && byte(t, 7)? == b' '
        && byte(t, 11)? == b' '
        && byte(t, 16)? == b' '
        && t.get(25..29)? == b" GMT";
    if !shape {
        return None;
    }
    let day = digits(t, 5, 2)?;
    let month = month_at(t, 8)?;
    let year = digits(t, 12, 4)?;
    unix_of(i64::from(year), month, day, time_of_day_at(t, 17)?)
}

/// `Sunday, 06-Nov-94 08:49:37 GMT`.
fn rfc850_date(t: &[u8], now: u64) -> Option<u64> {
    let name = LONG_DAY_NAMES
        .iter()
        .find(|d| t.starts_with(d.as_bytes()))?
        .len();
    let rest = t.get(name..)?;
    if rest.len() != 24 {
        return None;
    }
    let shape = rest.get(0..2)? == b", "
        && byte(rest, 4)? == b'-'
        && byte(rest, 8)? == b'-'
        && byte(rest, 11)? == b' '
        && rest.get(20..24)? == b" GMT";
    if !shape {
        return None;
    }
    let day = digits(rest, 2, 2)?;
    let month = month_at(rest, 5)?;
    let two = i64::from(digits(rest, 9, 2)?);
    let this_year = civil_from_days(i64::try_from(now / DAY_S).unwrap_or(i64::MAX)).0;
    let mut year = this_year - this_year.rem_euclid(100) + two;
    if year > this_year + 50 {
        year -= 100;
    }
    unix_of(year, month, day, time_of_day_at(rest, 12)?)
}

/// `Sun Nov  6 08:49:37 1994`.
fn asctime_date(t: &[u8]) -> Option<u64> {
    if t.len() != 24 || !starts_with_day_name(t) {
        return None;
    }
    let shape =
        byte(t, 3)? == b' ' && byte(t, 7)? == b' ' && byte(t, 10)? == b' ' && byte(t, 19)? == b' ';
    if !shape {
        return None;
    }
    let month = month_at(t, 4)?;
    let day = if byte(t, 8)? == b' ' {
        digits(t, 9, 1)?
    } else {
        digits(t, 8, 2)?
    };
    let year = digits(t, 20, 4)?;
    unix_of(i64::from(year), month, day, time_of_day_at(t, 11)?)
}

/// The time as RFC 3339 text in UTC with whole seconds:
/// `2015-08-30T12:36:00Z` (20 characters up to the year 9999).
#[must_use]
pub fn format_rfc3339(unix_s: u64) -> String {
    let (year, month, day, hour, minute, second) = utc_parts(unix_s);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// The two forms of a time in a signed AWS request (Signature Version 4):
/// the date and time `20150830T123600Z` (the `x-amz-date` header) and the
/// date `20150830` (the credential scope), in that order.
#[must_use]
pub fn amz_date(unix_s: u64) -> (String, String) {
    let (year, month, day, hour, minute, second) = utc_parts(unix_s);
    let date = format!("{year:04}{month:02}{day:02}");
    (format!("{date}T{hour:02}{minute:02}{second:02}Z"), date)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_forms() {
        // The time of the SigV4 test suite, and an SSO cache file's
        // `expiresAt` example.
        assert_eq!(parse_rfc3339("2015-08-30T12:36:00Z"), Some(1_440_938_160));
        assert_eq!(parse_rfc3339("2021-12-25T21:30:00Z"), Some(1_640_467_800));
        // RFC 3339 §5.8: a fraction; an offset ("equal to
        // 1996-12-20T00:39:57Z"); a leap second, in UTC and in an offset;
        // and a time before 1970, which has no count here.
        assert_eq!(parse_rfc3339("1985-04-12T23:20:50.52Z"), Some(482_196_050));
        assert_eq!(
            parse_rfc3339("1996-12-19T16:39:57-08:00"),
            Some(851_042_397)
        );
        assert_eq!(
            parse_rfc3339("1996-12-19T16:39:57-08:00"),
            parse_rfc3339("1996-12-20T00:39:57Z")
        );
        assert_eq!(parse_rfc3339("1990-12-31T23:59:60Z"), Some(662_688_000));
        assert_eq!(
            parse_rfc3339("1990-12-31T15:59:60-08:00"),
            Some(662_688_000)
        );
        assert_eq!(parse_rfc3339("1937-01-01T12:00:27.87+00:20"), None);
        // Offsets on both sides of UTC, with a fraction of any length.
        assert_eq!(
            parse_rfc3339("2015-08-30T14:36:00+02:00"),
            Some(1_440_938_160)
        );
        assert_eq!(
            parse_rfc3339("2015-08-30T18:06:00.123456789+05:30"),
            Some(1_440_938_160)
        );
        assert_eq!(
            parse_rfc3339("2015-08-30T12:36:00.999999Z"),
            Some(1_440_938_160)
        );
        assert_eq!(
            parse_rfc3339("2015-08-30T12:36:00-00:00"),
            Some(1_440_938_160)
        );
        // Lowercase letters and a space in place of the "T" (RFC 3339 §5.6).
        assert_eq!(parse_rfc3339("2015-08-30t12:36:00z"), Some(1_440_938_160));
        assert_eq!(parse_rfc3339("2015-08-30 12:36:00Z"), Some(1_440_938_160));
        // The first second, the one before it, and offsets across it.
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("1969-12-31T23:59:59Z"), None);
        assert_eq!(parse_rfc3339("1970-01-01T01:00:00+02:00"), None);
        assert_eq!(parse_rfc3339("1969-12-31T23:00:00-01:00"), Some(0));
        // Leap days: every fourth year, not 2100, but 2000.
        assert_eq!(parse_rfc3339("2000-02-29T00:00:00Z"), Some(951_782_400));
        assert_eq!(parse_rfc3339("2016-02-29T23:59:59Z"), Some(1_456_790_399));
        assert_eq!(parse_rfc3339("2015-02-29T00:00:00Z"), None);
        assert_eq!(parse_rfc3339("2100-02-29T00:00:00Z"), None);
        // Past 32 bits.
        assert_eq!(parse_rfc3339("2038-01-19T03:14:08Z"), Some(2_147_483_648));
    }

    #[test]
    fn rfc3339_refuses_other_text() {
        // Parts the grammar requires are missing: the time, the offset,
        // the seconds, the digits of a fraction, the colon of an offset.
        let incomplete = [
            "",
            "2015-08-30",
            "2015-08-30T12:36:00",
            "2015-08-30T12:36Z",
            "2015-08-30T12:36:00.Z",
            "2015-08-30T12:36:00+0200",
            "2015-08-30T12:36:00+02",
        ];
        // Text before or after the date-time, or inside it.
        let extra = [
            "2015-08-30T12:36:00Z ",
            " 2015-08-30T12:36:00Z",
            "2015-08-30T12:36:00ZZ",
            "2015-08-30T12:36:00 Z",
            "2015-08-30T12:36:00Z+02:00",
        ];
        // Fields of another width, other separators, signs or digits
        // that are not ASCII where a digit belongs.
        let misshapen = [
            "15-08-30T12:36:00Z",
            "2015-8-30T12:36:00Z",
            "2015/08/30T12:36:00Z",
            "2015-08-30T12.36.00Z",
            "2015-08-30X12:36:00Z",
            "+015-08-30T12:36:00Z",
            "2015-08-30T12:36:-1Z",
            "\u{ff12}015-08-30T12:36:00Z",
        ];
        // No such month, day, hour, minute, second or offset.
        let out_of_range = [
            "2015-13-01T00:00:00Z",
            "2015-00-10T00:00:00Z",
            "2015-04-31T00:00:00Z",
            "2015-08-00T00:00:00Z",
            "2015-08-30T24:00:00Z",
            "2015-08-30T12:60:00Z",
            "2015-08-30T12:36:61Z",
            "2015-08-30T12:36:00+24:00",
            "2015-08-30T12:36:00+02:60",
        ];
        // Other ways to write a time.
        let other_forms = ["Sun, 30 Aug 2015 12:36:00 GMT", "1440938160"];
        let all = incomplete
            .iter()
            .chain(&extra)
            .chain(&misshapen)
            .chain(&out_of_range)
            .chain(&other_forms);
        for bad in all {
            assert_eq!(parse_rfc3339(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn format_rfc3339_writes_the_z_form_and_reads_back() {
        assert_eq!(format_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_rfc3339(1_440_938_160), "2015-08-30T12:36:00Z");
        assert_eq!(format_rfc3339(1_640_467_800), "2021-12-25T21:30:00Z");
        assert_eq!(format_rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(format_rfc3339(4_102_444_799), "2099-12-31T23:59:59Z");
        // Every 9 h 43 min 37 s from 1970 to past 2100: what is written
        // reads back as the same second.
        let mut t = 0u64;
        while t < 4_200_000_000 {
            let text = format_rfc3339(t);
            assert_eq!(text.len(), 20, "{text}");
            assert_eq!(parse_rfc3339(&text), Some(t), "{text}");
            t += 35_017;
        }
    }

    #[test]
    fn http_dates_in_all_three_forms() {
        // RFC 9110 §5.6.7's example in its three forms.
        let now = parse_rfc3339("2026-12-23T10:00:00Z").unwrap();
        let t = 784_111_777;
        assert_eq!(parse_rfc3339("1994-11-06T08:49:37Z"), Some(t));
        assert_eq!(
            parse_http_date_at("Sun, 06 Nov 1994 08:49:37 GMT", now),
            Some(t)
        );
        assert_eq!(
            parse_http_date_at("Sunday, 06-Nov-94 08:49:37 GMT", now),
            Some(t)
        );
        assert_eq!(parse_http_date_at("Sun Nov  6 08:49:37 1994", now), Some(t));
        assert_eq!(
            parse_http_date_at("Sun Nov 16 08:49:37 1994", now),
            Some(t + 10 * 86_400)
        );
        // Every second written as an IMF-fixdate reads back (the day name
        // from the day count: 1970-01-01 was a Thursday).
        let mut s = 0u64;
        while s < 4_200_000_000 {
            let (y, mo, d, h, mi, se) = utc_parts(s);
            let wd = DAY_NAMES[usize::try_from((s / DAY_S + 3) % 7).unwrap()];
            let text = format!(
                "{wd}, {d:02} {} {y:04} {h:02}:{mi:02}:{se:02} GMT",
                MONTH_NAMES[mo as usize - 1]
            );
            assert_eq!(parse_http_date_at(&text, now), Some(s), "{text}");
            s += 35_017;
        }
        // Two-digit years: at most 50 years ahead of now, else a century
        // back.
        assert_eq!(
            parse_http_date_at("Monday, 01-Jan-76 00:00:00 GMT", now),
            parse_rfc3339("2076-01-01T00:00:00Z")
        );
        assert_eq!(
            parse_http_date_at("Friday, 01-Jan-77 00:00:00 GMT", now),
            parse_rfc3339("1977-01-01T00:00:00Z")
        );
        // Not HTTP-dates: other zones, lowercase names (the grammar is case
        // sensitive), missing or extra parts, impossible dates and times,
        // seconds, RFC 3339.
        for bad in [
            "",
            "Sun, 06 Nov 1994 08:49:37 UTC",
            "Sun, 06 Nov 1994 08:49:37 gmt",
            "sun, 06 Nov 1994 08:49:37 GMT",
            "Sun, 06 nov 1994 08:49:37 GMT",
            "Sun, 6 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 08:49 GMT",
            "Sun, 06 Nov 1994 08:49:37 GMT ",
            " Sun, 06 Nov 1994 08:49:37 GMT",
            "Xyz, 06 Nov 1994 08:49:37 GMT",
            "Sun, 31 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 24:00:00 GMT",
            "Sun, 06 Nov 1994 08:60:00 GMT",
            "Sun, 06 Nov 1969 08:49:37 GMT",
            "Sunday, 06-Nov-1994 08:49:37 GMT",
            "Sun Nov 6 08:49:37 1994",
            "Sun Nov  6 08:49:37 1994 GMT",
            "120",
            "1994-11-06T08:49:37Z",
        ] {
            assert_eq!(parse_http_date_at(bad, now), None, "{bad:?}");
        }
    }

    #[test]
    fn amz_date_of_vector_time() {
        // The time of AWS's Signature Version 4 test suite.
        assert_eq!(
            amz_date(1_440_938_160),
            ("20150830T123600Z".to_owned(), "20150830".to_owned())
        );
        assert_eq!(
            amz_date(0),
            ("19700101T000000Z".to_owned(), "19700101".to_owned())
        );
        // The last second of a day and the first of the next.
        assert_eq!(amz_date(951_868_799).0, "20000229T235959Z");
        assert_eq!(amz_date(951_868_800).0, "20000301T000000Z");
    }

    #[test]
    fn days_from_civil_counts_from_1970_and_refuses_dates_that_are_not() {
        assert_eq!(days_from_civil(1970, 1, 1), Some(0));
        assert_eq!(days_from_civil(1969, 12, 31), Some(-1));
        assert_eq!(days_from_civil(2015, 8, 30), Some(16_677));
        assert_eq!(days_from_civil(2000, 3, 1), Some(11_017));
        assert_eq!(days_from_civil(1600, 1, 1), Some(-135_140));
        assert_eq!(days_from_civil(2400, 2, 29), Some(157_113));
        assert_eq!(days_from_civil(2015, 2, 29), None);
        assert_eq!(days_from_civil(1900, 2, 29), None);
        assert_eq!(days_from_civil(2015, 4, 31), None);
        assert_eq!(days_from_civil(2015, 0, 1), None);
        assert_eq!(days_from_civil(2015, 13, 1), None);
        assert_eq!(days_from_civil(2015, 1, 0), None);
        assert_eq!(days_from_civil(2015, 1, 32), None);
        // The ends of the year range count without overflow.
        assert!(days_from_civil(i32::MAX, 12, 31).is_some());
        assert!(days_from_civil(i32::MIN, 1, 1).is_some());
    }

    #[test]
    fn civil_from_days_is_the_opposite_of_days_from_civil() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(16_677), (2015, 8, 30));
        assert_eq!(civil_from_days(157_113), (2400, 2, 29));
        // Day by day over 4 400 years (eleven 400-year cycles, both sides
        // of 1970): each day is the day after the one before, and the
        // count of its date is the day again.
        let mut before = civil_from_days(-800_001);
        for days in -800_000..=800_000_i64 {
            let (year, month, day) = civil_from_days(days);
            let next_day = (year, month, day) == (before.0, before.1, before.2 + 1);
            let next_month = day == 1
                && before.2 == days_in_month(before.0, before.1)
                && ((year, month) == (before.0, before.1 + 1)
                    || (year, month, before.1) == (before.0 + 1, 1, 12));
            assert!(
                next_day || next_month,
                "{before:?} then {year}-{month}-{day}"
            );
            assert_eq!(
                days_from_civil(i32::try_from(year).unwrap(), month, day),
                Some(days)
            );
            before = (year, month, day);
        }
        // The same year and month as the ledger's own date code.
        for days in (0..60_000_u64).step_by(13) {
            let (year, month, _) = civil_from_days(i64::try_from(days).unwrap());
            assert_eq!((year, month), crate::usage::month_of(days));
        }
        // The ends of the range answer without overflow.
        let _ = civil_from_days(i64::MAX);
        let _ = civil_from_days(i64::MIN);
    }
}
