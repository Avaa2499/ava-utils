//! Due dates: a date, or a date with a time of day, as VTODO properties write them.

use cards::ContentLine;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Date {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Date> {
        let ok = (0..=9999).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month);
        ok.then_some(Date { year, month, day })
    }

    /// Days since 1970-01-01.
    pub fn days(self) -> i64 {
        days_from_civil(self.year, self.month, self.day)
    }

    pub fn from_days(days: i64) -> Date {
        let (year, month, day) = civil_from_days(days);
        Date { year, month, day }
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
    pub fn plus_seconds(&self, secs: i64) -> Moment {
        let total = self.wall_seconds() + secs;
        let date = Date::from_days(total.div_euclid(86_400));
        let time = self.time.map(|_| {
            let s = total.rem_euclid(86_400);
            Time {
                hour: (s / 3600) as u8,
                minute: (s / 60 % 60) as u8,
                second: (s % 60) as u8,
            }
        });
        Moment {
            date,
            time,
            zone: self.zone.clone(),
        }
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
                num(&dpart[..4])? as i32,
                num(&dpart[4..6])? as u8,
                num(&dpart[6..8])? as u8,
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
                num(&tpart[..2])? as u8,
                num(&tpart[2..4])? as u8,
                num(&tpart[4..6])? as u8,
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

    /// The current moment in UTC.
    pub fn now_utc() -> Moment {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let midnight = Time {
            hour: 0,
            minute: 0,
            second: 0,
        };
        Moment::at(Date::from_days(0), midnight, Zone::Utc).plus_seconds(secs)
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
    use cards::parse_line;
    #[test]
    fn moments_parse_and_write() {
        for (line, back) in [
            ("DTSTART;VALUE=DATE:20260229", None),
            ("DTSTART:20261203T101500Z", None),
            ("DTSTART:20261203T101500", None),
            (
                "DTSTART;TZID=Europe/Paris:20261203T101500",
                Some("DTSTART;TZID=\"Europe/Paris\":20261203T101500"),
            ),
        ] {
            let cl = parse_line(line).unwrap();
            if line.contains("20260229") {
                assert!(Moment::from_line(&cl).is_err(), "2026 is not a leap year");
                continue;
            }
            let m = Moment::from_line(&cl).unwrap();
            assert_eq!(m.to_line("DTSTART"), back.unwrap_or(line));
        }
        for bad in [
            "DTSTART:2026",
            "DTSTART:20261301",
            "DTSTART:20261203T256000",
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
        assert_eq!(
            Date::from_days(d.days() + 1),
            Date::new(2024, 2, 29).unwrap()
        );
        assert_eq!(Date::new(1970, 1, 1).unwrap().days(), 0);
        let m = Moment::at(d, Time::new(23, 30, 0).unwrap(), Zone::Utc).plus_seconds(3600);
        assert_eq!(m.date, Date::new(2024, 2, 29).unwrap());
        assert_eq!(m.time, Time::new(0, 30, 0));
    }
}
