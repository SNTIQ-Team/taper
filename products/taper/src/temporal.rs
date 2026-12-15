//! Day and instant arguments read the way the retired FastAPI service read them (pydantic 2
//! lax mode on top of the speedate parser), so that /research accepts, normalises and rejects
//! the same `at` and `known_at` values with the same error type and reason.
use chrono::{DateTime, Datelike, NaiveDate, Timelike};

const TOO_SHORT: &str = "input is too short";
const EXTRA: &str = "unexpected extra characters at the end of the input";

#[derive(Clone, Copy)]
struct Instant {
    date: NaiveDate,
    hour: u32,
    minute: u32,
    second: u32,
    micro: u32,
    offset: Option<i32>,
}
impl Instant {
    fn midnight(&self) -> bool {
        self.hour == 0 && self.minute == 0 && self.second == 0 && self.micro == 0
    }
    /// Python's datetime.isoformat().
    fn iso(&self) -> String {
        let mut out = format!(
            "{}T{:02}:{:02}:{:02}",
            iso_date(self.date),
            self.hour,
            self.minute,
            self.second
        );
        if self.micro != 0 {
            out.push_str(&format!(".{:06}", self.micro));
        }
        if let Some(off) = self.offset {
            let sign = if off < 0 { '-' } else { '+' };
            let off = off.abs();
            out.push_str(&format!("{sign}{:02}:{:02}", off / 3600, off % 3600 / 60));
        }
        out
    }
}
fn iso_date(d: NaiveDate) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}
fn digits(b: &[u8], err: &'static str) -> Result<u32, &'static str> {
    if b.iter().all(u8::is_ascii_digit) {
        Ok(b.iter().fold(0, |n, c| n * 10 + u32::from(c - b'0')))
    } else {
        Err(err)
    }
}
/// speedate's date prefix (YYYY-MM-DD); the caller decides what may follow.
fn date_prefix(b: &[u8]) -> Result<NaiveDate, &'static str> {
    if b.len() < 10 {
        return Err(TOO_SHORT);
    }
    let year = digits(&b[0..4], "invalid character in year")?;
    if b[4] != b'-' {
        return Err("invalid date separator, expected `-`");
    }
    let month = digits(&b[5..7], "invalid character in month")?;
    if b[7] != b'-' {
        return Err("invalid date separator, expected `-`");
    }
    let day = digits(&b[8..10], "invalid character in day")?;
    if !(1..=12).contains(&month) {
        return Err("month value is outside expected range of 1-12");
    }
    NaiveDate::from_ymd_opt(year as i32, month, day).ok_or("day value is outside expected range")
}
fn date_only(b: &[u8]) -> Result<NaiveDate, &'static str> {
    let date = date_prefix(b)?;
    if b.len() > 10 {
        return Err(EXTRA);
    }
    Ok(date)
}
fn instant(b: &[u8]) -> Result<Instant, &'static str> {
    let date = date_prefix(b)?;
    match b.get(10) {
        None => return Err(TOO_SHORT),
        Some(b'T' | b't' | b'_' | b' ') => {}
        Some(_) => return Err("invalid datetime separator, expected `T`, `t`, `_` or space"),
    }
    let t = &b[11..];
    if t.len() < 5 {
        return Err(TOO_SHORT);
    }
    let hour = digits(&t[0..2], "invalid character in hour")?;
    if t[2] != b':' {
        return Err("invalid time separator, expected `:`");
    }
    let minute = digits(&t[3..5], "invalid character in minute")?;
    let mut i = 5;
    let (mut second, mut micro) = (0, 0);
    if t.get(i) == Some(&b':') {
        if t.len() < i + 3 {
            return Err(TOO_SHORT);
        }
        second = digits(&t[i + 1..i + 3], "invalid character in second")?;
        i += 3;
        if matches!(t.get(i), Some(b'.' | b',')) {
            i += 1;
            let start = i;
            while t.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return Err("invalid character in second fraction");
            }
            let frac = &t[start..i.min(start + 6)];
            micro = digits(frac, "invalid character in second fraction")? * 10u32.pow(6 - frac.len() as u32);
        }
    }
    if hour > 23 {
        return Err("hour value is outside expected range of 0-23");
    }
    if minute > 59 {
        return Err("minute value is outside expected range of 0-59");
    }
    if second > 59 {
        return Err("second value is outside expected range of 0-59");
    }
    let offset = match t.get(i) {
        None => None,
        Some(b'Z' | b'z') => {
            i += 1;
            Some(0)
        }
        Some(s @ (b'+' | b'-')) => {
            let sign = if *s == b'-' { -1 } else { 1 };
            let rest = &t[i + 1..];
            let (h, m, used) = if rest.len() >= 5 && rest[2] == b':' {
                (&rest[0..2], &rest[3..5], 5)
            } else if rest.len() >= 4 {
                (&rest[0..2], &rest[2..4], 4)
            } else {
                return Err(TOO_SHORT);
            };
            let h = digits(h, "invalid timezone hour")?;
            let m = digits(m, "invalid timezone minute")?;
            if h >= 24 || m >= 60 {
                return Err("timezone offset must be less than 24 hours");
            }
            i += 1 + used;
            Some(sign * (h as i32 * 3600 + m as i32 * 60))
        }
        Some(_) => return Err(EXTRA),
    };
    if i != t.len() {
        return Err(EXTRA);
    }
    Ok(Instant {
        date,
        hour,
        minute,
        second,
        micro,
        offset,
    })
}
/// A number is a Unix time stamp (seconds, or milliseconds above 2e10), in UTC.
fn timestamp(s: &str) -> Option<Instant> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: i64 = s.parse().ok()?;
    let (secs, micro) = if n > 20_000_000_000 {
        (n / 1000, (n % 1000) as u32 * 1000)
    } else {
        (n, 0)
    };
    let t = DateTime::from_timestamp(secs, 0)?.naive_utc();
    Some(Instant {
        date: t.date(),
        hour: t.hour(),
        minute: t.minute(),
        second: t.second(),
        micro,
        offset: Some(0),
    })
}

/// A day argument: Ok(ISO day) or Err((pydantic error type, reason)).
pub fn day(s: &str) -> Result<String, (&'static str, String)> {
    let inexact = || {
        (
            "date_from_datetime_inexact",
            "Datetimes provided to dates should have zero time - e.g. be exact dates".to_owned(),
        )
    };
    if let Some(t) = timestamp(s) {
        return if t.midnight() { Ok(iso_date(t.date)) } else { Err(inexact()) };
    }
    if let Ok(d) = date_only(s.as_bytes()) {
        return Ok(iso_date(d));
    }
    match instant(s.as_bytes()) {
        Ok(t) if t.midnight() => Ok(iso_date(t.date)),
        Ok(_) => Err(inexact()),
        Err(e) => Err((
            "date_from_datetime_parsing",
            format!("Input should be a valid date or datetime, {e}"),
        )),
    }
}

/// An instant argument: Ok((Python isoformat, has a UTC offset)) or Err((type, reason)).
pub fn moment(s: &str) -> Result<(String, bool), (&'static str, String)> {
    if let Some(t) = timestamp(s) {
        return Ok((t.iso(), true));
    }
    if let Ok(t) = instant(s.as_bytes()) {
        return Ok((t.iso(), t.offset.is_some()));
    }
    match date_only(s.as_bytes()) {
        Ok(date) => Ok((
            Instant {
                date,
                hour: 0,
                minute: 0,
                second: 0,
                micro: 0,
                offset: None,
            }
            .iso(),
            false,
        )),
        Err(e) => Err((
            "datetime_from_date_parsing",
            format!("Input should be a valid datetime or date, {e}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Answers of the deployed FastAPI service (2026-12-02) for the same inputs.
    #[test]
    fn days_like_pydantic() {
        for (input, want) in [
            ("2020-13-01", Err("Input should be a valid date or datetime, month value is outside expected range of 1-12")),
            ("2020-02-30", Err("Input should be a valid date or datetime, day value is outside expected range")),
            ("2020-1-1", Err("Input should be a valid date or datetime, input is too short")),
            ("abc", Err("Input should be a valid date or datetime, input is too short")),
            ("", Err("Input should be a valid date or datetime, input is too short")),
            ("2020/01/01", Err("Input should be a valid date or datetime, invalid date separator, expected `-`")),
            ("2020-01-01x", Err("Input should be a valid date or datetime, invalid datetime separator, expected `T`, `t`, `_` or space")),
            ("2020-01-01Tzz", Err("Input should be a valid date or datetime, input is too short")),
            ("2020-01-01T05:00:00", Err("Datetimes provided to dates should have zero time - e.g. be exact dates")),
            ("20200101", Err("Datetimes provided to dates should have zero time - e.g. be exact dates")),
            ("2020-01-01T00:00:00", Ok("2020-01-01")),
            ("2020-01-01T00:00:00Z", Ok("2020-01-01")),
            ("2020-01-01T00:00:00+01:00", Ok("2020-01-01")),
            ("1577836800", Ok("2020-01-01")),
            ("0999-01-01", Ok("0999-01-01")),
        ] {
            let got = day(input);
            match want {
                Ok(w) => assert_eq!(got.unwrap(), w, "{input}"),
                Err(w) => assert_eq!(got.unwrap_err().1, w, "{input}"),
            }
        }
    }
    #[test]
    fn instants_like_pydantic() {
        for (input, want) in [
            ("abc", Err("Input should be a valid datetime or date, input is too short")),
            ("2026-11-25T25:00:00Z", Err("Input should be a valid datetime or date, unexpected extra characters at the end of the input")),
            ("2026-11-25T00:00:00+01", Err("Input should be a valid datetime or date, unexpected extra characters at the end of the input")),
            ("2026-11-25Tab", Err("Input should be a valid datetime or date, unexpected extra characters at the end of the input")),
            ("2026-11-25", Ok(("2026-11-25T00:00:00", false))),
            ("2026-11-25T00:00:00", Ok(("2026-11-25T00:00:00", false))),
            ("2026-11-25 00:00:00Z", Ok(("2026-11-25T00:00:00+00:00", true))),
            ("2026-11-25T00:00Z", Ok(("2026-11-25T00:00:00+00:00", true))),
            ("2026-11-25T00:00:00.123456789Z", Ok(("2026-11-25T00:00:00.123456+00:00", true))),
            ("2026-11-25T00:00:00+0100", Ok(("2026-11-25T00:00:00+01:00", true))),
            ("1700000000", Ok(("2023-11-14T22:13:20+00:00", true))),
            ("2026-11-25_00:00:00Z", Ok(("2026-11-25T00:00:00+00:00", true))),
            ("2026-11-25T00:00:00.5-03:30", Ok(("2026-11-25T00:00:00.500000-03:30", true))),
        ] {
            let got = moment(input);
            match want {
                Ok((w, aware)) => assert_eq!(got.unwrap(), (w.to_owned(), aware), "{input}"),
                Err(w) => assert_eq!(got.unwrap_err().1, w, "{input}"),
            }
        }
    }
}
