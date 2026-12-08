//! Time as the caller passes it: the crate never reads a clock.

use alloc::string::String;
use core::fmt::{self, Write as _};

/// A point in time, in milliseconds since the Unix epoch (UTC).
///
/// Read from an XSD `dateTime` with a mandatory offset (`Z` or `±hh:mm`); seconds are
/// optional, a fraction is truncated to milliseconds. Written as
/// `YYYY-MM-DDThh:mm:ssZ`, with `.sss` when the milliseconds are not zero.
///
/// ```
/// use dataspace::Timestamp;
/// let t: Timestamp = "2023-12-31T07:00+01:00".parse()?;
/// assert_eq!(t.to_string(), "2023-12-31T06:00:00Z");
/// assert!("2023-12-31T06:00:00".parse::<Timestamp>().is_err()); // no offset
/// # Ok::<(), dataspace::time::TimestampError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(i64);

/// Why a string is not a [`Timestamp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TimestampError {
    /// Not of the form `YYYY-MM-DDThh:mm[:ss[.f]]` followed by an offset.
    Syntax,
    /// No `Z` or `±hh:mm` offset: the instant would be ambiguous.
    MissingOffset,
    /// A field is out of range (month 13, hour 24, …).
    Range,
}

impl fmt::Display for TimestampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Syntax => "not an XSD dateTime",
            Self::MissingOffset => "a dateTime needs an offset (Z or ±hh:mm)",
            Self::Range => "a dateTime field is out of range",
        })
    }
}

impl core::error::Error for TimestampError {}

impl Timestamp {
    /// The instant `millis` milliseconds after 1970-01-01T00:00:00Z.
    pub const fn from_unix_millis(millis: i64) -> Self {
        Self(millis)
    }

    /// Milliseconds since 1970-01-01T00:00:00Z.
    pub const fn unix_millis(self) -> i64 {
        self.0
    }

    /// This instant plus `millis` milliseconds, saturating.
    #[must_use]
    pub const fn plus_millis(self, millis: i64) -> Self {
        Self(self.0.saturating_add(millis))
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn eat(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn digits(&mut self, n: usize) -> Result<i64, TimestampError> {
        let mut value = 0_i64;
        for _ in 0..n {
            match self.peek() {
                Some(d @ b'0'..=b'9') => {
                    value = value * 10 + i64::from(d - b'0');
                    self.at += 1;
                }
                _ => return Err(TimestampError::Syntax),
            }
        }
        Ok(value)
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

const fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl core::str::FromStr for Timestamp {
    type Err = TimestampError;

    fn from_str(raw: &str) -> Result<Self, TimestampError> {
        let mut c = Cursor { bytes: raw.as_bytes(), at: 0 };
        let year = c.digits(4)?;
        let ok = c.eat(b'-');
        let month = c.digits(2)?;
        let ok = ok && c.eat(b'-');
        let day = c.digits(2)?;
        if !(ok && c.eat(b'T')) {
            return Err(TimestampError::Syntax);
        }
        let hour = c.digits(2)?;
        if !c.eat(b':') {
            return Err(TimestampError::Syntax);
        }
        let minute = c.digits(2)?;
        let mut second = 0;
        let mut millis = 0;
        if c.eat(b':') {
            second = c.digits(2)?;
            if c.eat(b'.') {
                let mut scale = 100;
                let mut any = false;
                while let Some(d @ b'0'..=b'9') = c.peek() {
                    millis += i64::from(d - b'0') * scale;
                    scale /= 10;
                    c.at += 1;
                    any = true;
                }
                if !any {
                    return Err(TimestampError::Syntax);
                }
            }
        }
        let offset_minutes = match c.peek() {
            None => return Err(TimestampError::MissingOffset),
            Some(b'Z') => {
                c.at += 1;
                0
            }
            Some(sign @ (b'+' | b'-')) => {
                c.at += 1;
                let h = c.digits(2)?;
                if !c.eat(b':') {
                    return Err(TimestampError::Syntax);
                }
                let m = c.digits(2)?;
                if h > 14 || m > 59 {
                    return Err(TimestampError::Range);
                }
                let total = h * 60 + m;
                if sign == b'-' { -total } else { total }
            }
            Some(_) => return Err(TimestampError::Syntax),
        };
        if c.at != raw.len() {
            return Err(TimestampError::Syntax);
        }
        if !(1..=12).contains(&month)
            || day < 1
            || day > days_in_month(year, month)
            || hour > 23
            || minute > 59
            || second > 59
        {
            return Err(TimestampError::Range);
        }
        let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
            - offset_minutes * 60;
        Ok(Self(seconds * 1000 + millis))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.0.div_euclid(1000);
        let millis = self.0.rem_euclid(1000);
        let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
        let rest = seconds.rem_euclid(86_400);
        let mut out = String::with_capacity(24);
        let _ = write!(
            out,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            rest / 3600,
            rest % 3600 / 60,
            rest % 60
        );
        if millis != 0 {
            let _ = write!(out, ".{millis:03}");
        }
        out.push('Z');
        f.write_str(&out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    fn parse(s: &str) -> Result<Timestamp, TimestampError> {
        s.parse()
    }

    #[test]
    fn reads_the_specification_examples() {
        assert_eq!(parse("1970-01-01T00:00:00Z").unwrap().unix_millis(), 0);
        assert_eq!(parse("2023-01-01T01:00:00Z").unwrap().to_string(), "2023-01-01T01:00:00Z");
        assert_eq!(parse("2023-12-31T06:00Z").unwrap().to_string(), "2023-12-31T06:00:00Z");
    }

    #[test]
    fn applies_offsets_and_keeps_milliseconds() {
        assert_eq!(parse("2024-02-29T23:30:00.1234-01:00").unwrap().to_string(), "2024-03-01T00:30:00.123Z");
        assert_eq!(parse("1969-12-31T23:59:59.999Z").unwrap().unix_millis(), -1);
    }

    #[test]
    fn refuses_what_is_not_an_instant() {
        assert_eq!(parse("2023-01-01T01:00:00"), Err(TimestampError::MissingOffset));
        assert_eq!(parse("2023-02-29T01:00:00Z"), Err(TimestampError::Range));
        assert_eq!(parse("2023-01-01T24:00:00Z"), Err(TimestampError::Range));
        assert_eq!(parse("2023-01-01 01:00:00Z"), Err(TimestampError::Syntax));
        assert_eq!(parse("2023-01-01T01:00:00Zjunk"), Err(TimestampError::Syntax));
        assert_eq!(parse("2023-01-01T01:00:00.Z"), Err(TimestampError::Syntax));
    }

    #[test]
    fn round_trips_across_centuries() {
        for millis in [-62_135_596_800_000_i64, -1, 0, 951_782_400_000, 4_102_444_800_000] {
            let t = Timestamp::from_unix_millis(millis);
            assert_eq!(parse(&t.to_string()), Ok(t));
        }
    }
}
