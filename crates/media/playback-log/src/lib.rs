//! Keep player reports and derive playback views from the current history.

use au_core::{Ctx, Level};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod store;
mod views;

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Record(PlayerReport),
    History,
    Unfinished,
    MostSkipped,
    Stats { as_of_ms: Option<u64> },
    Delete { id: Option<u64> },
}

/// The fields reported by the player. A skip is a seek from one position to another.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerReport {
    pub file: String,
    pub action: Action,
    pub position_ms: u64,
    pub time_ms: u64,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Played,
    Paused,
    Skipped { from_ms: u64 },
    Stopped,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub report: PlayerReport,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumePoint {
    pub file: String,
    pub position_ms: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileCount {
    pub file: String,
    pub count: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Week {
    pub iso_year: i32,
    pub iso_week: u32,
    pub played_ms: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct YearlyReview {
    pub year: i32,
    pub plays: u64,
    pub skips: u64,
    pub played_ms: u64,
    pub most_played: Vec<FileCount>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Recorded {
        id: u64,
    },
    History {
        entries: Vec<Entry>,
    },
    Unfinished {
        entries: Vec<ResumePoint>,
    },
    MostSkipped {
        files: Vec<FileCount>,
    },
    Stats {
        most_played: Vec<FileCount>,
        hours_per_week: Vec<Week>,
        yearly_review: YearlyReview,
        on_this_day: Vec<Entry>,
    },
    Deleted {
        count: u64,
    },
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting(String),
    InvalidFile,
    InvalidTime(u64),
    NotFound(u64),
    Stopping,
    Io(io::Error),
    Data(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting(value) => write!(f, "invalid job_memory_days: {value:?}"),
            Self::InvalidFile => f.write_str("the player report needs a file name"),
            Self::InvalidTime(ms) => write!(f, "timestamp is outside the supported range: {ms} ms"),
            Self::NotFound(id) => write!(f, "playback entry {id} does not exist"),
            Self::Stopping => f.write_str("playback log is stopping"),
            Self::Io(error) => error.fmt(f),
            Self::Data(error) => write!(f, "invalid playback log data: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Data(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Data(error)
    }
}

fn date(ms: u64) -> Result<DateTime<Utc>, Error> {
    i64::try_from(ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .ok_or(Error::InvalidTime(ms))
}

fn now_ms() -> Result<u64, Error> {
    let elapsed = UNIX_EPOCH.elapsed().map_err(io::Error::other)?;
    u64::try_from(elapsed.as_millis()).map_err(|error| io::Error::other(error).into())
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopping);
    }
    Ok(())
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting(days))?;
    let store = store::Store::open(ctx.data_dir(), ctx)?;
    store.recover(ctx)?;
    store.prune(retention, ctx)?;
    check_stop(ctx)?;

    let writes = matches!(request, Request::Record(_) | Request::Delete { .. });
    let job = ctx.job_id().to_owned();
    if writes && let Some(reply) = store.reply(&job)? {
        return Ok(reply);
    }
    let mut history = store.read()?;
    for entry in &history.entries {
        check_stop(ctx)?;
        date(entry.report.time_ms)?;
        ctx.progress();
    }

    let reply = match request {
        Request::Record(report) => {
            if report.file.is_empty() || report.file.contains('\0') {
                return Err(Error::InvalidFile);
            }
            date(report.time_ms)?;
            let id = history.next_id;
            history.next_id = id
                .checked_add(1)
                .ok_or_else(|| io::Error::other("entry IDs exhausted"))?;
            history.entries.push(Entry { id, report });
            Response::Recorded { id }
        }
        Request::Delete { id: Some(id) } => {
            let index = history
                .entries
                .iter()
                .position(|entry| entry.id == id)
                .ok_or(Error::NotFound(id))?;
            history.entries.remove(index);
            Response::Deleted { count: 1 }
        }
        Request::Delete { id: None } => {
            let count = history.entries.len() as u64;
            history.entries.clear();
            Response::Deleted { count }
        }
        Request::History => {
            return Ok(Response::History {
                entries: history.entries,
            });
        }
        Request::Unfinished => return views::unfinished(history.entries, ctx),
        Request::MostSkipped => return views::most_skipped(&history.entries, ctx),
        Request::Stats { as_of_ms } => {
            let as_of = match as_of_ms {
                Some(ms) => ms,
                None => now_ms()?,
            };
            return views::stats(history.entries, as_of, ctx);
        }
    };
    check_stop(ctx)?;
    store.commit(&history, job, &reply, ctx)?;
    ctx.progress();
    Ok(reply)
}
