//! The calendar-specific meaning on top of the shared line format in `cards`:
//! where a calendar ends, a new empty calendar, and iCalendar dates and times.

use cards::{ContentLine, Logical, parse_line};

/// Byte offset of the start of the last `END:VCALENDAR` line, if any.
pub fn calendar_end(lines: &[Logical]) -> Option<usize> {
    lines
        .iter()
        .rev()
        .find(|l| {
            parse_line(l.text.trim()).is_ok_and(|cl| {
                cl.name == "END" && cl.value.trim().eq_ignore_ascii_case("VCALENDAR")
            })
        })
        .map(|l| l.start)
}

/// A new, empty calendar file's text.
pub fn empty_calendar() -> String {
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//ava-utils//EN\r\nEND:VCALENDAR\r\n".to_string()
}

const MIN_YEAR: i32 = 0;
const MAX_YEAR: i32 = 9999;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Date {
    /// Years 0 to 9999, the range an iCalendar date can hold.
    pub fn new(year: i32, month: u8, day: u8) -> Option<Date> {
        let ok = (MIN_YEAR..=MAX_YEAR).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month);
        ok.then_some(Date { year, month, day })
    }

    /// Days since 1970-01-01.
    pub fn days(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    /// The date `days` after 1970-01-01, if it lies in years 0 to 9999.
    pub fn from_days(days: i64) -> Option<Date> {
        let first = days_from_civil(MIN_YEAR, 1, 1);
        let last = days_from_civil(MAX_YEAR, 12, 31);
        if !(first..=last).contains(&days) {
            return None;
        }
        let (year, month, day) = civil_from_days(days);
        Some(Date { year, month, day })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Time {
    /// Seconds up to 60 are allowed (leap second).
    pub fn new(hour: u8, minute: u8, second: u8) -> Option<Time> {
        (hour < 24 && minute < 60 && second <= 60).then_some(Time {
            hour,
            minute,
            second,
        })
    }
}

/// How a time is pinned to the world.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Zone {
    /// Local wall-clock time wherever you are.
    Floating,
    Utc,
    /// A named time zone, e.g. "Europe/Paris".
    Tzid(String),
}

/// A date, or a date with a time of day.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Moment {
    pub date: Date,
    /// None means an all-day date.
    pub time: Option<Time>,
    /// Ignored for all-day dates.
    pub zone: Zone,
}

impl Moment {
    pub fn date(date: Date) -> Moment {
        Moment {
            date,
            time: None,
            zone: Zone::Floating,
        }
    }

    pub fn at(date: Date, time: Time, zone: Zone) -> Moment {
        Moment {
            date,
            time: Some(time),
            zone,
        }
    }

    /// Seconds since 1970-01-01 00:00 on the wall clock. Time zones are NOT converted:
    /// all moments are compared as written.
    pub fn wall_seconds(&self) -> i64 {
        let t = self.time.map_or(0, |t| {
            i64::from(t.hour) * 3600 + i64::from(t.minute) * 60 + i64::from(t.second)
        });
        self.date.days() * 86_400 + t
    }

    /// The same kind of moment moved by `secs` seconds (whole days for all-day dates).
    /// `None` if the result falls outside years 0 to 9999.
    pub fn plus_seconds(&self, secs: i64) -> Option<Moment> {
        let total = self.wall_seconds().checked_add(secs)?;
        let date = Date::from_days(total.div_euclid(86_400))?;
        let time = self.time.map(|_| {
            let s = total.rem_euclid(86_400);
            Time {
                hour: (s / 3600) as u8,
                minute: (s / 60 % 60) as u8,
                second: (s % 60) as u8,
            }
        });
        Some(Moment {
            date,
            time,
            zone: self.zone.clone(),
        })
    }

    /// Reads DTSTART-style properties.
    pub fn from_line(cl: &ContentLine) -> Result<Moment, String> {
        let v = cl.value.trim();
        let bad = || format!("{}: bad date or time {v:?}", cl.name);
        let num = |s: &str| -> Option<u32> {
            if s.bytes().all(|b| b.is_ascii_digit()) {
                s.parse().ok()
            } else {
                None
            }
        };
        let dpart = v.get(..8).ok_or_else(bad)?;
        let date = (|| {
            Date::new(
                num(dpart.get(..4)?)? as i32,
                num(dpart.get(4..6)?)? as u8,
                num(dpart.get(6..8)?)? as u8,
            )
        })()
        .ok_or_else(bad)?;
        if v.len() == 8 {
            return Ok(Moment::date(date));
        }
        let tpart = v.get(8..).ok_or_else(bad)?;
        let tpart = tpart.strip_prefix(['T', 't']).ok_or_else(bad)?;
        let (tpart, utc) = match tpart.strip_suffix(['Z', 'z']) {
            Some(t) => (t, true),
            None => (tpart, false),
        };
        if tpart.len() != 6 {
            return Err(bad());
        }
        let time = (|| {
            Time::new(
                num(tpart.get(..2)?)? as u8,
                num(tpart.get(2..4)?)? as u8,
                num(tpart.get(4..6)?)? as u8,
            )
        })()
        .ok_or_else(bad)?;
        let zone = if utc {
            Zone::Utc
        } else if let Some(tz) = cl.param("TZID") {
            Zone::Tzid(tz.to_string())
        } else {
            Zone::Floating
        };
        Ok(Moment::at(date, time, zone))
    }

    /// Writes it as a property line, e.g. `DTSTART;TZID=Europe/Paris:20260101T100000`.
    pub fn to_line(&self, name: &str) -> String {
        let d = self.date;
        let date = format!("{:04}{:02}{:02}", d.year, d.month, d.day);
        match self.time {
            None => format!("{name};VALUE=DATE:{date}"),
            Some(t) => {
                let time = format!("{date}T{:02}{:02}{:02}", t.hour, t.minute, t.second);
                match &self.zone {
                    Zone::Floating => format!("{name}:{time}"),
                    Zone::Utc => format!("{name}:{time}Z"),
                    Zone::Tzid(tz) => format!("{name};TZID=\"{tz}\":{time}"),
                }
            }
        }
    }

    /// Checks that it can be written without breaking the file.
    pub fn check(&self) -> Result<(), String> {
        if let (Some(_), Zone::Tzid(tz)) = (self.time, &self.zone)
            && (tz.is_empty() || tz.contains('"') || tz.chars().any(char::is_control))
        {
            return Err(format!("bad time zone name {tz:?}"));
        }
        Ok(())
    }

    /// The current moment in UTC, or `None` if the clock is outside years 1970 to 9999.
    pub fn now_utc() -> Option<Moment> {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        let midnight = Time {
            hour: 0,
            minute: 0,
            second: 0,
        };
        Moment::at(Date::from_days(0)?, midnight, Zone::Utc).plus_seconds(i64::try_from(secs).ok()?)
    }
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

// Howard Hinnant's civil calendar algorithms.
fn days_from_civil(y: i32, m: u8, d: u8) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u8, u8) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_parse_and_write() {
        for (line, back) in [
            ("DTSTART:20261203T101500Z", None),
            ("DTSTART:20261203T101500", None),
            (
                "DTSTART;TZID=Europe/Paris:20261203T101500",
                Some("DTSTART;TZID=\"Europe/Paris\":20261203T101500"),
            ),
        ] {
            let m = Moment::from_line(&parse_line(line).unwrap()).unwrap();
            assert_eq!(m.to_line("DTSTART"), back.unwrap_or(line));
        }
        for bad in [
            "DTSTART;VALUE=DATE:20260229",
            "DTSTART:2026",
            "DTSTART:20261301",
            "DTSTART:20261203T256000",
            "DTSTART:202é1203",
            "DTSTART:20261203T1é000",
        ] {
            assert!(
                Moment::from_line(&parse_line(bad).unwrap()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn date_arithmetic() {
        let d = Date::new(2024, 2, 28).unwrap();
        assert_eq!(Date::from_days(d.days() + 1), Date::new(2024, 2, 29));
        assert_eq!(Date::new(1970, 1, 1).unwrap().days(), 0);
        let m = Moment::at(d, Time::new(23, 30, 0).unwrap(), Zone::Utc)
            .plus_seconds(3600)
            .unwrap();
        assert_eq!(m.date, Date::new(2024, 2, 29).unwrap());
        assert_eq!(m.time, Time::new(0, 30, 0));
    }

    #[test]
    fn arithmetic_out_of_range_is_none_not_a_panic() {
        let last = Moment::date(Date::new(9999, 12, 31).unwrap());
        assert_eq!(last.plus_seconds(86_400), None);
        assert_eq!(last.plus_seconds(i64::MAX), None);
        let first = Moment::date(Date::new(0, 1, 1).unwrap());
        assert_eq!(first.plus_seconds(-1), None);
        assert_eq!(first.plus_seconds(i64::MIN), None);
        assert_eq!(Date::from_days(i64::MAX), None);
    }

    #[test]
    fn finds_last_calendar_end() {
        let src = "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\nx\r\nend:vcalendar\r\n";
        let lines = cards::unfold(src);
        assert_eq!(calendar_end(&lines), src.rfind("end:"));
        assert_eq!(calendar_end(&cards::unfold("hello\n")), None);
    }
}
