//! Dates for the PDF `/CreationDate` / `/ModDate` and XMP metadata.

use std::time::{SystemTime, UNIX_EPOCH};

/// A calendar date and time with a UTC offset, as written into the PDF.
///
/// Out-of-range fields are clamped when written (month 1-12, day 1-31, hour 0-23,
/// minute/second 0-59, year 0-9999).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PdfDateTime {
    /// Year, e.g. 2026.
    pub year: u16,
    /// Month 1-12.
    pub month: u8,
    /// Day of month 1-31.
    pub day: u8,
    /// Hour 0-23.
    pub hour: u8,
    /// Minute 0-59.
    pub minute: u8,
    /// Second 0-59.
    pub second: u8,
    /// Offset of the local time from UTC in minutes (east positive; 0 = UTC).
    pub utc_offset_minutes: i16,
}

impl PdfDateTime {
    /// Midnight UTC of the given day.
    pub fn new(year: u16, month: u8, day: u8) -> Self {
        Self {
            year,
            month,
            day,
            hour: 0,
            minute: 0,
            second: 0,
            utc_offset_minutes: 0,
        }
    }

    /// The same day at `hour:minute:second`.
    pub fn with_time(mut self, hour: u8, minute: u8, second: u8) -> Self {
        self.hour = hour;
        self.minute = minute;
        self.second = second;
        self
    }

    /// The UTC date and time `secs` seconds after 1970-01-01T00:00:00Z (negative = before).
    pub fn from_unix_seconds(secs: i64) -> Self {
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        Self {
            year: year.clamp(0, 9999) as u16,
            month,
            day,
            hour: (rem / 3600) as u8,
            minute: (rem % 3600 / 60) as u8,
            second: (rem % 60) as u8,
            utc_offset_minutes: 0,
        }
    }

    /// The current time in UTC (from the system clock).
    pub fn now_utc() -> Self {
        let secs = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX / 2),
            Err(e) => -i64::try_from(e.duration().as_secs()).unwrap_or(0),
        };
        Self::from_unix_seconds(secs)
    }

    /// Parse a W3CDTF date as used by `docProps/core.xml` (`dcterms:created`):
    /// `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, optionally followed by `Thh:mm[:ss[.fff]]` and a
    /// zone (`Z`, `+hh:mm`, `-hh:mm`). Returns `None` for anything else.
    pub fn parse_w3cdtf(s: &str) -> Option<Self> {
        let s = s.trim();
        let (date, time) = match s.split_once(['T', 't']) {
            Some((d, t)) => (d, Some(t)),
            None => (s, None),
        };
        let mut parts = date.split('-');
        let year = parse_fixed(parts.next()?, 4)?;
        let month = parts.next().map(|m| parse_fixed(m, 2)).unwrap_or(Some(1))?;
        let day = parts.next().map(|d| parse_fixed(d, 2)).unwrap_or(Some(1))?;
        if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let mut out = Self::new(year as u16, month as u8, day as u8);
        let Some(time) = time else {
            return Some(out);
        };
        // Split off the zone designator.
        let (clock, zone) = match time.find(['Z', 'z', '+', '-']) {
            Some(i) => (&time[..i], &time[i..]),
            None => (time, ""),
        };
        let mut fields = clock.split(':');
        let hour = parse_fixed(fields.next()?, 2)?;
        let minute = parse_fixed(fields.next()?, 2)?;
        let second = match fields.next() {
            Some(sec) => {
                let whole = sec.split_once('.').map_or(sec, |(w, _)| w);
                parse_fixed(whole, 2)?
            }
            None => 0,
        };
        if fields.next().is_some() || hour > 24 || minute > 59 || second > 60 {
            return None;
        }
        out = out.with_time(hour.min(23) as u8, minute as u8, second.min(59) as u8);
        out.utc_offset_minutes = match zone {
            "" | "Z" | "z" => 0,
            _ => {
                let sign: i16 = if zone.starts_with('-') { -1 } else { 1 };
                let (h, m) = zone[1..].split_once(':').unwrap_or((&zone[1..], "00"));
                let (h, m) = (parse_fixed(h, 2)?, parse_fixed(m, 2)?);
                if h > 23 || m > 59 {
                    return None;
                }
                sign * (h as i16 * 60 + m as i16)
            }
        };
        Some(out)
    }

    /// The krilla representation (fields clamped by krilla).
    pub(crate) fn to_krilla(self) -> krilla::metadata::DateTime {
        let mut date = self;
        let mut offset = date.utc_offset_minutes.clamp(-23 * 60 - 59, 23 * 60 + 59);
        if (-59..0).contains(&offset) {
            // PDF and XMP dates carry the offset's sign on its hour, so "-00:30" cannot be
            // written (it would read as +00:30): write the same instant in UTC instead.
            date = date.to_utc();
            offset = 0;
        }
        krilla::metadata::DateTime::new(date.year)
            .month(date.month)
            .day(date.day)
            .hour(date.hour)
            .minute(date.minute)
            .second(date.second)
            .utc_offset_hour((offset / 60) as i8)
            .utc_offset_minute((offset % 60).unsigned_abs() as u8)
    }

    /// The same instant in UTC (out-of-range fields clamped first).
    fn to_utc(self) -> Self {
        let days = days_from_civil(
            i64::from(self.year.min(9999)),
            self.month.clamp(1, 12),
            self.day.clamp(1, 31),
        );
        let secs = days * 86_400
            + i64::from(self.hour.min(23)) * 3600
            + i64::from(self.minute.min(59)) * 60
            + i64::from(self.second.min(59))
            - i64::from(self.utc_offset_minutes) * 60;
        Self::from_unix_seconds(secs)
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`; a day past the month's end rolls into the next month).
fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    let (month, day) = (i64::from(month), i64::from(day));
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse exactly `digits` ASCII digits.
fn parse_fixed(s: &str, digits: usize) -> Option<u32> {
    if s.len() != digits || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Proleptic Gregorian (year, month, day) for a day count since 1970-01-01
/// (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let z = days.clamp(-1_000_000_000, 1_000_000_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_epoch_and_leap_day() {
        assert_eq!(
            PdfDateTime::from_unix_seconds(0),
            PdfDateTime::new(1970, 1, 1)
        );
        assert_eq!(
            PdfDateTime::from_unix_seconds(951_782_400),
            PdfDateTime::new(2000, 2, 29)
        );
        assert_eq!(
            PdfDateTime::from_unix_seconds(1_792_576_800 + 3_723),
            PdfDateTime::new(2026, 10, 21).with_time(11, 2, 3)
        );
        assert_eq!(
            PdfDateTime::from_unix_seconds(-1),
            PdfDateTime::new(1969, 12, 31).with_time(23, 59, 59)
        );
    }

    #[test]
    fn extreme_unix_values_do_not_panic() {
        let _ = PdfDateTime::from_unix_seconds(i64::MAX);
        let _ = PdfDateTime::from_unix_seconds(i64::MIN);
        let now = PdfDateTime::now_utc();
        assert!(now.year >= 2024);
    }

    #[test]
    fn parses_core_properties_dates() {
        assert_eq!(
            PdfDateTime::parse_w3cdtf("2026-10-21T08:00:00Z"),
            Some(PdfDateTime::new(2026, 10, 21).with_time(8, 0, 0))
        );
        assert_eq!(
            PdfDateTime::parse_w3cdtf(" 2026-10-21T08:30:15.25+02:00 "),
            Some(PdfDateTime {
                utc_offset_minutes: 120,
                ..PdfDateTime::new(2026, 10, 21).with_time(8, 30, 15)
            })
        );
        assert_eq!(
            PdfDateTime::parse_w3cdtf("2026-10-21T08:30-05:30").map(|d| d.utc_offset_minutes),
            Some(-330)
        );
        assert_eq!(
            PdfDateTime::parse_w3cdtf("2026"),
            Some(PdfDateTime::new(2026, 1, 1))
        );
        assert_eq!(
            PdfDateTime::parse_w3cdtf("2026-07"),
            Some(PdfDateTime::new(2026, 7, 1))
        );
    }

    #[test]
    fn rejects_malformed_dates() {
        for bad in [
            "",
            "26-10-21",
            "2026-13-01",
            "2026-00-10",
            "2026-10-32",
            "2026-10-21T",
            "2026-10-21T8:00",
            "2026-10-21T08:61",
            "2026-10-21T08:00+25:00",
            "2026-10-21-01",
            "２０２６-10-21",
            "yesterday",
        ] {
            assert_eq!(PdfDateTime::parse_w3cdtf(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn civil_days_round_trip() {
        for days in [-719_468, -1, 0, 1, 10_957, 11_016, 20_747, 2_932_896] {
            let d = PdfDateTime::from_unix_seconds(days * 86_400);
            assert_eq!(
                days_from_civil(i64::from(d.year), d.month, d.day),
                days,
                "{d:?}"
            );
        }
    }

    #[test]
    fn negative_sub_hour_offsets_are_written_in_utc() {
        // 2026-01-01T00:10:00-00:30 is 00:40 UTC; "-00'30" cannot carry its sign.
        let d = PdfDateTime {
            utc_offset_minutes: -30,
            ..PdfDateTime::new(2026, 1, 1).with_time(0, 10, 0)
        };
        let expected = krilla::metadata::DateTime::new(2026)
            .month(1)
            .day(1)
            .hour(0)
            .minute(40)
            .second(0)
            .utc_offset_hour(0)
            .utc_offset_minute(0);
        assert_eq!(d.to_krilla(), expected);
        // Crossing midnight backwards: 1999-12-31T23:50-00:15 -> 2000-01-01T00:05Z.
        let d = PdfDateTime {
            utc_offset_minutes: -15,
            ..PdfDateTime::new(1999, 12, 31).with_time(23, 50, 0)
        };
        assert_eq!(d.to_utc(), PdfDateTime::new(2000, 1, 1).with_time(0, 5, 0));
        // Garbage fields do not panic.
        let junk = PdfDateTime {
            year: u16::MAX,
            month: 0,
            day: 99,
            hour: 99,
            minute: 99,
            second: 99,
            utc_offset_minutes: -1,
        };
        let _ = junk.to_krilla();
    }

    #[test]
    fn krilla_conversion_keeps_offset_sign() {
        let d = PdfDateTime {
            utc_offset_minutes: -330,
            ..PdfDateTime::new(2026, 10, 21)
        };
        let k = d.to_krilla();
        let expected = krilla::metadata::DateTime::new(2026)
            .month(10)
            .day(21)
            .hour(0)
            .minute(0)
            .second(0)
            .utc_offset_hour(-5)
            .utc_offset_minute(30);
        assert_eq!(k, expected);
    }
}
