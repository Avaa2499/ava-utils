use super::{Error, Schedule};
use jiff::{Timestamp, civil::Time, tz::TimeZone};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    pub schedule: Schedule,
    pub rule: Rule,
    pub zone: String,
    // Every occurrence at or before this time has been accounted for.
    pub cursor_ms: i64,
}

#[derive(Serialize, Deserialize)]
pub(super) enum Rule {
    Interval { period_ms: i64 },
    Daily { hour: i8, minute: i8 },
    Once { due_ms: i64 },
}

impl Rule {
    pub fn parse(expression: &str, now: Timestamp, tz: &TimeZone) -> Result<Self, Error> {
        let words: Vec<_> = expression.split_whitespace().collect();
        let invalid = || Error::InvalidSchedule(expression.into());
        let wall_time = |value: &str| -> Result<Time, Error> {
            let (hour, minute) = value.split_once(':').ok_or_else(invalid)?;
            let number = |digits: &str| -> Option<i8> {
                if digits.len() != 2 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                digits.parse().ok()
            };
            Time::new(
                number(hour).ok_or_else(invalid)?,
                number(minute).ok_or_else(invalid)?,
                0,
                0,
            )
            .map_err(|_| invalid())
        };
        match words.as_slice() {
            ["every", "day", "at", time] => {
                let time = wall_time(time)?;
                Ok(Self::Daily {
                    hour: time.hour(),
                    minute: time.minute(),
                })
            }
            ["every", minutes, "minute" | "minutes"] => {
                let period_ms = minutes
                    .parse::<i64>()
                    .ok()
                    .filter(|minutes| *minutes > 0)
                    .and_then(|minutes| minutes.checked_mul(60_000))
                    .ok_or_else(invalid)?;
                Ok(Self::Interval { period_ms })
            }
            ["once", "at", time, "tomorrow"] => {
                let date = now.to_zoned_datetime(tz.clone()).date().tomorrow()?;
                let due_ms = tz
                    .to_ambiguous_timestamp(date.to_datetime(wall_time(time)?))
                    .compatible()?
                    .as_millisecond();
                Ok(Self::Once { due_ms })
            }
            _ => Err(invalid()),
        }
    }
}

impl Entry {
    pub fn next(&self, tz: &TimeZone) -> Result<Option<i64>, Error> {
        match self.rule {
            Rule::Once { due_ms } => Ok((due_ms > self.cursor_ms).then_some(due_ms)),
            Rule::Interval { period_ms } => {
                if period_ms <= 0 {
                    return Err(Error::OutOfRange);
                }
                let due = self
                    .cursor_ms
                    .checked_add(period_ms)
                    .ok_or(Error::OutOfRange)?;
                Timestamp::from_millisecond(due)?;
                Ok(Some(due))
            }
            Rule::Daily { hour, minute } => {
                let cursor = Timestamp::from_millisecond(self.cursor_ms)?;
                let mut date = cursor.to_zoned_datetime(tz.clone()).date();
                let time = Time::new(hour, minute, 0, 0)?;
                loop {
                    let due = tz
                        .to_ambiguous_timestamp(date.to_datetime(time))
                        .compatible()?;
                    if due > cursor {
                        return Ok(Some(due.as_millisecond()));
                    }
                    date = date.tomorrow()?;
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn latest(&self, first: i64, cutoff: i64, tz: &TimeZone) -> Result<i64, Error> {
        match self.rule {
            Rule::Once { .. } => Ok(first),
            Rule::Interval { period_ms } => Ok(cutoff - (cutoff - first) % period_ms),
            Rule::Daily { hour, minute } => {
                let date = Timestamp::from_millisecond(cutoff)?
                    .to_zoned_datetime(tz.clone())
                    .date();
                let time = Time::new(hour, minute, 0, 0)?;
                let due = |date: jiff::civil::Date| {
                    tz.to_ambiguous_timestamp(date.to_datetime(time))
                        .compatible()
                };
                let today = due(date)?.as_millisecond();
                if today <= cutoff {
                    Ok(today.max(first))
                } else {
                    Ok(due(date.yesterday()?)?.as_millisecond().max(first))
                }
            }
        }
    }
}
