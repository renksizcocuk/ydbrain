//! Local wall-clock time as the vault writes it. The engine never reads the clock itself: the shells pass the current
//! local time in, so every write is reproducible in tests.

/// A local date and time, to the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalTime {
    /// Calendar year.
    pub year: i32,
    /// Month, 1 to 12.
    pub month: u8,
    /// Day of the month, 1 to 31.
    pub day: u8,
    /// Hour, 0 to 23.
    pub hour: u8,
    /// Minute, 0 to 59.
    pub minute: u8,
    /// Second, 0 to 59.
    pub second: u8,
}

impl LocalTime {
    /// A local time from its parts.
    pub const fn new(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Self {
        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    /// `YYYY-MM-DDTHH:MM:SS`, the timestamp written into records.
    pub fn stamp(&self) -> String {
        format!(
            "{}T{:02}:{:02}:{:02}",
            self.date(),
            self.hour,
            self.minute,
            self.second
        )
    }

    /// `YYYY-MM-DD`.
    pub fn date(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `HH:MM`, used in log headings.
    pub fn hour_minute(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// Reads a stored local stamp: `YYYY-MM-DD` (its midnight) or `YYYY-MM-DDTHH:MM[:SS]`.
    pub fn parse(text: &str) -> Option<Self> {
        let number = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| s.parse::<u16>().ok())
                .flatten()
        };
        let (date, time) = text
            .split_once('T')
            .map_or((text, None), |(d, t)| (d, Some(t)));
        let mut d = date.split('-');
        let (y, m, day) = (d.next()?, d.next()?, d.next()?);
        if d.next().is_some() || y.len() != 4 || m.len() != 2 || day.len() != 2 {
            return None;
        }
        let (mut hour, mut minute, mut second) = (0, 0, 0);
        if let Some(t) = time {
            let parts: Vec<&str> = t.split(':').collect();
            if !(2..=3).contains(&parts.len()) || parts.iter().any(|p| p.len() != 2) {
                return None;
            }
            hour = u8::try_from(number(parts[0])?).ok()?;
            minute = u8::try_from(number(parts[1])?).ok()?;
            second = parts
                .get(2)
                .map_or(Some(0), |p| number(p).and_then(|n| u8::try_from(n).ok()))?;
        }
        Some(Self::new(
            i32::from(number(y)?),
            u8::try_from(number(m)?).ok()?,
            u8::try_from(number(day)?).ok()?,
            hour,
            minute,
            second,
        ))
    }

    /// Seconds since 1970-01-01 00:00 on the same wall clock (no time zone involved), for differences.
    pub fn wall_seconds(&self) -> i64 {
        let days = days_from_civil(
            i64::from(self.year),
            i64::from(self.month),
            i64::from(self.day),
        );
        days * SECONDS_PER_DAY
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }
}

/// Seconds in a day.
pub const SECONDS_PER_DAY: i64 = 86_400;

/// Days from 1970-01-01 to a proleptic Gregorian date (month 1 to 12; out-of-range days roll over).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// A file time in ISO 8601 UTC with milliseconds (`2026-12-11T10:00:00.123Z`).
pub fn iso_utc(time: std::time::SystemTime) -> String {
    let millis = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    };
    let (secs, ms) = (millis.div_euclid(1000), millis.rem_euclid(1000));
    let (days, rest) = (
        secs.div_euclid(SECONDS_PER_DAY),
        secs.rem_euclid(SECONDS_PER_DAY),
    );
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{ms:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::LocalTime;

    #[test]
    fn formats_with_padding() {
        let t = LocalTime::new(2026, 3, 4, 5, 6, 7);
        assert_eq!(t.stamp(), "2026-03-04T05:06:07");
        assert_eq!(t.date(), "2026-03-04");
        assert_eq!(t.hour_minute(), "05:06");
    }

    #[test]
    fn parses_stamps_and_days() {
        assert_eq!(
            LocalTime::parse("2026-03-04T05:06:07"),
            Some(LocalTime::new(2026, 3, 4, 5, 6, 7))
        );
        assert_eq!(
            LocalTime::parse("2026-03-04T05:06"),
            Some(LocalTime::new(2026, 3, 4, 5, 6, 0))
        );
        assert_eq!(
            LocalTime::parse("2026-03-04"),
            Some(LocalTime::new(2026, 3, 4, 0, 0, 0))
        );
        assert_eq!(LocalTime::parse("2026-3-04"), None);
        assert_eq!(LocalTime::parse("soon"), None);
    }

    #[test]
    fn wall_seconds_count_days() {
        let a = LocalTime::new(2024, 2, 28, 0, 0, 0).wall_seconds();
        let b = LocalTime::new(2024, 3, 1, 0, 0, 0).wall_seconds();
        assert_eq!(b - a, 2 * super::SECONDS_PER_DAY);
        assert_eq!(LocalTime::new(1970, 1, 1, 0, 0, 1).wall_seconds(), 1);
    }

    #[test]
    fn iso_utc_match_the_golden_files() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_765_447_200_123);
        assert_eq!(super::iso_utc(t), "2025-12-11T10:00:00.123Z");
    }
}
