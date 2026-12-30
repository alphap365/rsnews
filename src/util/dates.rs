//! Date parsing for news feeds.
//!
//! Calendar arithmetic, validation, formatting and "now" delegate to the
//! pure-Rust `jiff` crate. What stays here is the format layer jiff does
//! not cover: RFC 822/2822 named months, month-first/asctime variants,
//! zone abbreviations (`IST`, `PST`, …), relative labels ("3 hours ago"),
//! and loose substring extraction ("Updated: 2026-08-01 09:30").
//! Unknown formats return `None` rather than a wrong date — the pipeline
//! treats a missing date as "unknown", never as "now".

use std::cmp::Ordering;
use std::str::FromStr;

use jiff::{Timestamp, ZonedDateTime};
use jiff::tz::{Offset, TimeZone};

/// An instant plus the UTC offset it was written with, backed by jiff.
#[derive(Clone, Debug, PartialEq)]
pub struct DateTime {
    inner: ZonedDateTime,
}

impl DateTime {
    pub fn from_unix(unix: i64) -> Self {
        // Out-of-jiff-range instants (e.g. millisecond timestamps misread
        // as seconds) degrade to the epoch, which the plausibility gate
        // rejects — same outcome as the old hand-rolled overflow-prone math.
        let ts = Timestamp::from_second(unix).unwrap_or(Timestamp::UNIX_EPOCH);
        DateTime { inner: ts.to_zoned_datetime(TimeZone::UTC) }
    }

    /// Wrap a jiff zoned datetime (e.g. from feed-rs) without losing its offset.
    pub fn from_zoned(zoned: &ZonedDateTime) -> Self {
        DateTime { inner: zoned.clone() }
    }

    fn from_timestamp(ts: Timestamp, offset_secs: i32) -> Option<Self> {
        let offset = Offset::from_seconds(offset_secs).ok()?;
        Some(DateTime { inner: ts.to_zoned_datetime(TimeZone::fixed(offset)) })
    }

    /// Same instant, with the offset normalised to UTC.
    pub fn to_utc(self) -> Self {
        DateTime { inner: self.inner.timestamp().to_zoned_datetime(TimeZone::UTC) }
    }

    /// Seconds since 1970-01-01T00:00:00Z.
    pub fn unix(&self) -> i64 {
        self.inner.timestamp().as_second()
    }

    /// Offset east of UTC in seconds, as written.
    pub fn offset_seconds(&self) -> i32 {
        self.inner.offset().seconds()
    }

    pub fn year(&self) -> i32 {
        self.inner.timestamp().to_zoned_datetime(TimeZone::UTC).date().year() as i32
    }

    pub fn to_iso_utc(&self) -> String {
        let utc = self.inner.timestamp().to_zoned_datetime(TimeZone::UTC);
        format_components(&utc, 0, true)
    }

    pub fn to_iso_offset(&self) -> String {
        // Always numeric (`+00:00`, never `Z`) — historical output shape.
        format_components(&self.inner, self.offset_seconds(), false)
    }
}

impl PartialOrd for DateTime {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DateTime {
    fn cmp(&self, other: &Self) -> Ordering {
        self.unix().cmp(&other.unix()).then_with(|| self.offset_seconds().cmp(&other.offset_seconds()))
    }
}

impl Eq for DateTime {}

fn format_components(zoned: &ZonedDateTime, offset_secs: i32, z_for_zero: bool) -> String {
    let date = zoned.date();
    let time = zoned.time();
    let base = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        date.year(),
        date.month(),
        date.day(),
        time.hour(),
        time.minute(),
        time.second()
    );
    if z_for_zero && zoned.offset().seconds() == 0 && offset_secs == 0 {
        format!("{base}Z")
    } else {
        let sign = if offset_secs < 0 { '-' } else { '+' };
        let off = offset_secs.abs();
        format!("{base}{sign}{:02}:{:02}", off / 3600, (off % 3600) / 60)
    }
}

pub fn now_unix() -> i64 {
    Timestamp::now().as_second()
}

fn build(y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32, offset: i32) -> Option<DateTime> {
    let civil = jiff::civil::DateTime::new(
        i16::try_from(y).ok()?,
        i8::try_from(m).ok()?,
        i8::try_from(d).ok()?,
        i8::try_from(hh).ok()?,
        i8::try_from(mm).ok()?,
        i8::try_from(ss).ok()?,
        0,
    )
    .ok()?;
    let zoned = civil.to_zoned_datetime(TimeZone::fixed(Offset::from_seconds(offset).ok()?)).ok()?;
    Some(DateTime { inner: zoned })
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn month_from_name(s: &str) -> Option<u32> {
    let key = s.trim_end_matches('.').to_ascii_lowercase();
    Some(match key.as_str() {
        "jan" | "january" => 1,
        "feb" | "february" => 2,
        "mar" | "march" => 3,
        "apr" | "april" => 4,
        "may" => 5,
        "jun" | "june" => 6,
        "jul" | "july" => 7,
        "aug" | "august" => 8,
        "sep" | "sept" | "september" => 9,
        "oct" | "october" => 10,
        "nov" | "november" => 11,
        "dec" | "december" => 12,
        _ => return None,
    })
}

fn parse_clock(s: &str) -> Option<(u32, u32, u32)> {
    let mut parts = s.split(':');
    let hh: u32 = parts.next()?.parse().ok()?;
    let mm: u32 = parts.next()?.parse().ok()?;
    let ss: u32 = match parts.next() {
        Some(sec) => sec.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    if hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    Some((hh, mm, ss))
}

fn parse_offset(s: &str) -> Option<i32> {
    let s = s.trim();
    if s.is_empty() {
        return Some(0);
    }
    let bytes = s.as_bytes();
    if matches!(bytes[0], b'+' | b'-') {
        let sign = if bytes[0] == b'-' { -1 } else { 1 };
        let body = &s[1..];
        let (h, m) = if let Some((h, m)) = body.split_once(':') {
            (h, m)
        } else if body.len() == 4 {
            (&body[..2], &body[2..])
        } else if body.len() <= 2 {
            (body, "0")
        } else {
            return None;
        };
        if !is_digits(h) || !is_digits(m) {
            return None;
        }
        let h: i32 = h.parse().ok()?;
        let m: i32 = m.parse().ok()?;
        if h > 23 || m > 59 {
            return None;
        }
        return Some(sign * (h * 3600 + m * 60));
    }
    let upper = s.to_ascii_uppercase();
    let offset = match upper.as_str() {
        "Z" | "UTC" | "GMT" | "UT" => 0,
        "IST" => 19_800,
        "PKT" => 18_000,
        "NPT" => 20_700,
        "BDT" => 21_600,
        "SLST" => 19_800,
        "SGT" | "HKT" | "PHT" | "AWST" => 28_800,
        "WIB" => 25_200,
        "JST" | "KST" => 32_400,
        "AEST" => 36_000,
        "AEDT" => 39_600,
        "ACST" => 34_200,
        "NZST" => 43_200,
        "NZDT" => 46_800,
        "CET" | "BST" => 3600,
        "CEST" | "EET" => 7200,
        "EEST" | "MSK" => 10_800,
        "EST" => -18_000,
        "EDT" => -14_400,
        "CST" => -21_600,
        "CDT" => -18_000,
        "MST" => -25_200,
        "MDT" => -21_600,
        "PST" => -28_800,
        "PDT" => -25_200,
        _ => return None,
    };
    Some(offset)
}

/// ISO 8601 / RFC 3339: `YYYY-MM-DD[T ]HH:MM[:SS[.frac]][Z|±HH[:]MM]`.
/// Fast path is jiff's parser (fractional seconds, offsets, `Z`); the manual
/// path additionally accepts no-colon offsets (`-0400`) and zone names.
pub fn parse_iso(input: &str) -> Option<DateTime> {
    let s = input.trim();
    if let Ok(ts) = Timestamp::from_str(s) {
        // jiff consumed the offset; recover it for round-tripping when the
        // input carries an explicit ±HH:MM / ±HHMM suffix.
        let offset = explicit_offset_secs(s).unwrap_or(0);
        return DateTime::from_timestamp(ts, offset);
    }
    parse_iso_manual(s)
}

/// Offset seconds spelled out in an ISO string, if any (`+05:30`, `-0400`).
fn explicit_offset_secs(s: &str) -> Option<i32> {
    let bytes = s.as_bytes();
    // Offset sign must follow the time part; date dashes are at fixed
    // positions 4 and 7, so scan from position 10 onward.
    for i in 10..bytes.len() {
        if bytes[i] == b'+' || bytes[i] == b'-' {
            return parse_offset(&s[i..]);
        }
    }
    None
}

fn parse_iso_manual(s: &str) -> Option<DateTime> {
    let b = s.as_bytes();
    if b.len() < 10 {
        return None;
    }
    if !is_digits(&s[0..4]) || b[4] != b'-' || !is_digits(&s[5..7]) || b[7] != b'-' || !is_digits(&s[8..10]) {
        return None;
    }
    let y: i32 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    let rest = &s[10..];
    if rest.is_empty() {
        return build(y, m, d, 0, 0, 0, 0);
    }
    let first = rest.as_bytes()[0];
    if !matches!(first, b'T' | b't' | b' ') {
        return None;
    }
    let mut rest = &rest[1..];
    if rest.len() < 5 || rest.as_bytes()[2] != b':' {
        return None;
    }
    let hh: u32 = rest[0..2].parse().ok()?;
    let mm: u32 = rest[3..5].parse().ok()?;
    rest = &rest[5..];
    let mut ss = 0;
    if let Some(after_colon) = rest.strip_prefix(':') {
        if after_colon.len() < 2 {
            return None;
        }
        ss = after_colon[0..2].parse().ok()?;
        rest = &after_colon[2..];
    }
    if rest.starts_with('.') {
        let digits = rest[1..].bytes().take_while(|b| b.is_ascii_digit()).count();
        rest = &rest[1 + digits..];
    }
    let offset = parse_offset(rest.trim())?;
    build(y, m, d, hh, mm, ss, offset)
}

/// RFC 822/2822, asctime, and month-first variants:
/// `Wed, 02 Oct 2002 13:00:00 GMT`, `Sun Nov  6 08:49:37 1994`,
/// `Oct 2, 2002 1:00 PM EDT`, `2 October 2002`.
pub fn parse_named_date(input: &str) -> Option<DateTime> {
    let mut s = input.trim();
    // Drop a leading weekday: "Wed, " or "Wednesday, ".
    if let Some(comma) = s.find(',') {
        let weekday = &s[..comma];
        if weekday.len() <= 10 && weekday.chars().all(|c| c.is_ascii_alphabetic()) {
            s = s[comma + 1..].trim_start();
        }
    }
    let tokens: Vec<&str> = s
        .split_whitespace()
        .map(|t| t.trim_matches(','))
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.len() < 3 {
        return None;
    }
    let month_idx = tokens.iter().position(|t| month_from_name(t).is_some())?;
    let month = month_from_name(tokens[month_idx])?;

    let (day, year) = if month_idx >= 1
        && is_digits(tokens[month_idx - 1])
        && tokens[month_idx - 1].len() <= 2
    {
        // "02 Oct 2002"
        (
            tokens[month_idx - 1].parse::<u32>().ok()?,
            parse_year(tokens.get(month_idx + 1)?)?,
        )
    } else {
        let day_tok = tokens.get(month_idx + 1)?;
        let day = day_tok.parse::<u32>().ok()?;
        let next = tokens.get(month_idx + 2)?;
        if next.len() == 4 && is_digits(next) {
            // "Oct 2 2002"
            (day, next.parse::<i32>().ok()?)
        } else {
            // asctime: "Nov 6 08:49:37 1994"
            let year_tok = tokens.get(month_idx + 3)?;
            (day, parse_year(year_tok)?)
        }
    };

    let mut hh = 0;
    let mut mm = 0;
    let mut ss = 0;
    let mut offset = 0;
    let mut time_seen = false;
    // Scan every token: date tokens can appear before or after the clock
    // depending on the format, and simple numeric tokens never parse as an
    // offset or a time, so no separate "consumed" cursor is needed.
    for tok in &tokens {
        if !time_seen && tok.contains(':') {
            let (h, m, sec) = parse_clock(tok)?;
            hh = h;
            mm = m;
            ss = sec;
            time_seen = true;
            continue;
        }
        let upper = tok.to_ascii_uppercase();
        if upper == "AM" || upper == "PM" {
            if upper == "PM" && hh < 12 {
                hh += 12;
            } else if upper == "AM" && hh == 12 {
                hh = 0;
            }
            continue;
        }
        if let Some(off) = parse_offset(tok) {
            offset = off;
        }
    }
    build(year, month, day, hh, mm, ss, offset)
}

fn parse_year(tok: &str) -> Option<i32> {
    if tok.len() == 4 && is_digits(tok) {
        tok.parse().ok()
    } else {
        None
    }
}

/// Parse an absolute date from any supported format.
pub fn parse_datetime(input: &str) -> Option<DateTime> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    parse_iso(s)
        .or_else(|| parse_named_date(s))
        .or_else(|| parse_loose(s))
}

/// Also understands relative labels ("3 hours ago", "yesterday").
pub fn parse_datetime_at(input: &str, now_unix: i64) -> Option<DateTime> {
    parse_datetime(input).or_else(|| parse_relative(input, now_unix))
}

/// "5 minutes ago", "2 days ago", "yesterday", "just now", "in 3 hours".
pub fn parse_relative(input: &str, now_unix: i64) -> Option<DateTime> {
    let s = input.trim().to_ascii_lowercase();
    let s = s.trim_start_matches("published").trim_start_matches(':').trim();
    match s {
        "now" | "just now" | "moments ago" => return Some(DateTime::from_unix(now_unix)),
        "yesterday" => return Some(DateTime::from_unix(now_unix - 86_400)),
        "today" => return Some(DateTime::from_unix(now_unix)),
        _ => {}
    }
    let (sign, rest) = if let Some(rest) = s.strip_prefix("in ") {
        (1, rest)
    } else if let Some(rest) = s.strip_suffix(" ago") {
        (-1, rest)
    } else {
        return None;
    };
    let mut parts = rest.split_whitespace();
    let n = parts.next()?.trim_end_matches(',');
    let unit = parts.next()?;
    if !n.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: i64 = n.parse().ok()?;
    let secs = match unit.trim_end_matches('s') {
        "second" | "sec" => 1,
        "minute" | "min" => 60,
        "hour" | "hr" => 3600,
        "day" => 86_400,
        "week" => 7 * 86_400,
        "month" => 30 * 86_400,
        "year" => 365 * 86_400,
        _ => return None,
    };
    Some(DateTime::from_unix(now_unix + sign * n * secs))
}

/// Last resort: find `YYYY-MM-DD` and an optional adjacent time anywhere
/// in the string, which covers `"Updated: 2026-08-01 09:30"`.
fn parse_loose(input: &str) -> Option<DateTime> {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i + 10 <= bytes.len() {
        if bytes[i].is_ascii_digit()
            && bytes[i + 4] == b'-'
            && bytes[i + 7] == b'-'
            && is_digits(&input[i..i + 4])
            && is_digits(&input[i + 5..i + 7])
            && is_digits(&input[i + 8..i + 10])
        {
            let tail = &input[i + 10..];
            let end = if tail.starts_with('T') || tail.starts_with('t') || tail.starts_with(' ') {
                let candidate = &tail[1..];
                let mut len = 0;
                for b in candidate.bytes() {
                    if b.is_ascii_digit() || matches!(b, b':' | b'.' | b'+' | b'-' | b'Z' | b'z') || b == b' ' {
                        len += 1;
                    } else {
                        break;
                    }
                }
                let trimmed = candidate[..len].trim_end();
                i + 10 + 1 + trimmed.len()
            } else {
                i + 10
            };
            if let Some(dt) = parse_iso(&input[i..end]) {
                return Some(dt);
            }
            if let Some(dt) = parse_iso(&input[i..i + 10]) {
                return Some(dt);
            }
        }
        i += 1;
    }
    None
}

/// Plausibility gate from `strategies._valid_date`: reject pre-1995 parses
/// and dates more than two days in the future.
pub fn is_plausible_publish(dt: &DateTime, now_unix: i64) -> bool {
    dt.year() >= 1995 && dt.unix() <= now_unix + 2 * 86_400
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_basic() {
        let dt = parse_iso("2002-10-02T13:00:00Z").unwrap();
        assert_eq!(dt.unix(), 1_033_563_600);
        assert_eq!(dt.to_iso_utc(), "2002-10-02T13:00:00Z");
        assert_eq!(parse_iso("1970-01-01").unwrap().unix(), 0);
        assert_eq!(parse_iso("2024-02-29").unwrap().unix(), 1_709_164_800);
    }

    #[test]
    fn iso_offsets_are_applied() {
        let dt = parse_iso("2026-08-01T12:00:00+05:30").unwrap();
        assert_eq!(dt.to_iso_utc(), "2026-08-01T06:30:00Z");
        assert_eq!(dt.offset_seconds(), 19_800);
        assert_eq!(dt.to_iso_offset(), "2026-08-01T12:00:00+05:30");
        assert_eq!(parse_iso("2026-08-01 12:00:00-0400").unwrap().to_iso_utc(), "2026-08-01T16:00:00Z");
    }

    #[test]
    fn iso_fractional_seconds() {
        let dt = parse_iso("2026-08-01T12:00:00.123456Z").unwrap();
        assert_eq!(dt.to_iso_utc(), "2026-08-01T12:00:00Z");
    }

    #[test]
    fn rejects_invalid_iso() {
        assert!(parse_iso("2026-13-01").is_none());
        assert!(parse_iso("2026-02-30").is_none());
        assert!(parse_iso("2023-02-29").is_none()); // not a leap year (jiff)
        assert!(parse_iso("2026-08-01T25:00:00Z").is_none());
        assert!(parse_iso("not a date").is_none());
    }

    #[test]
    fn rfc822() {
        let dt = parse_named_date("Wed, 02 Oct 2002 13:00:00 GMT").unwrap();
        assert_eq!(dt.unix(), 1_033_563_600);
        let dt = parse_named_date("Wed, 02 Oct 2002 18:30:00 +0530").unwrap();
        assert_eq!(dt.to_iso_utc(), "2002-10-02T13:00:00Z");
    }

    #[test]
    fn asctime_and_month_first() {
        assert_eq!(
            parse_named_date("Sun Nov  6 08:49:37 1994").unwrap().to_iso_utc(),
            "1994-11-06T08:49:37Z"
        );
        assert_eq!(
            parse_named_date("Oct 2, 2002 1:00 PM EDT").unwrap().to_iso_utc(),
            "2002-10-02T17:00:00Z"
        );
        assert_eq!(
            parse_named_date("2 October 2002").unwrap().to_iso_utc(),
            "2002-10-02T00:00:00Z"
        );
    }

    #[test]
    fn loose_substring() {
        assert_eq!(
            parse_datetime("Updated: 2026-08-01 09:30 UTC").unwrap().to_iso_utc(),
            "2026-08-01T09:30:00Z"
        );
    }

    #[test]
    fn relative_labels() {
        let now = 1_700_000_000;
        assert_eq!(parse_relative("3 hours ago", now).unwrap().unix(), now - 10_800);
        assert_eq!(parse_relative("yesterday", now).unwrap().unix(), now - 86_400);
        assert_eq!(parse_relative("just now", now).unwrap().unix(), now);
        assert_eq!(parse_relative("in 2 days", now).unwrap().unix(), now + 172_800);
        assert!(parse_relative("sometime last week", now).is_none());
    }

    #[test]
    fn plausibility_gate() {
        let now = 1_700_000_000;
        assert!(is_plausible_publish(&parse_iso("2023-11-14").unwrap(), now));
        assert!(!is_plausible_publish(&parse_iso("1990-01-01").unwrap(), now));
        assert!(!is_plausible_publish(&parse_iso("2024-01-01").unwrap(), now));
    }

    #[test]
    fn offset_abbreviations_are_known() {
        assert_eq!(parse_offset("IST"), Some(19_800));
        assert_eq!(parse_offset("PST"), Some(-28_800));
        assert_eq!(parse_offset("+05:30"), Some(19_800));
        assert_eq!(parse_offset("garbage"), None);
    }
}
