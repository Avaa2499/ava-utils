//! Save schedules and emit ticks at their due times.

use au_core::{Ctx, Level};
use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};
use std::{fmt, io};

#[cfg(target_os = "linux")]
mod listener;
mod schedule;
mod store;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Add { schedule: String, missed: Missed },
    List,
    Failed,
    Remove { id: u64 },
    Listen,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Missed {
    #[default]
    Skip,
    Once,
    Every,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: u64,
    pub expression: String,
    pub missed: Missed,
    pub last: Option<RunResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunResult {
    pub due_ms: i64,
    pub passed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub result: ResultKind,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResultKind {
    Added(Schedule),
    Listed(Vec<Schedule>),
    Removed { id: u64 },
    Tick { id: u64, due_ms: i64 },
    Stopped,
}

#[derive(Debug)]
pub enum Error {
    InvalidSchedule(String),
    InvalidSetting { name: &'static str, value: String },
    NotFound(u64),
    OutOfRange,
    Time(jiff::Error),
    State(serde_json::Error),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSchedule(value) => write!(f, "invalid schedule {value:?}"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::NotFound(id) => write!(f, "schedule {id} does not exist"),
            Self::OutOfRange => f.write_str("schedule time or ID is out of range"),
            Self::Time(error) => error.fmt(f),
            Self::State(error) => write!(f, "invalid clock state: {error}"),
            Self::Stopped => f.write_str("clock job stopped"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Time(error) => Some(error),
            Self::State(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<jiff::Error> for Error {
    fn from(error: jiff::Error) -> Self {
        Self::Time(error)
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<i64>()
        .ok()
        .filter(|days| *days >= 0)
        .and_then(|days| days.checked_mul(86_400_000))
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value: days,
        })?;
    let zone = ctx.setting("time_zone").unwrap_or_else(|| "system".into());
    let mut warnings = Vec::new();
    let store = store::Store::new(ctx.data_dir())?;
    let lock = store.lock(ctx)?;
    store.clean_temps(&mut warnings, ctx)?;
    let mut state = store.read()?;
    let now = Timestamp::now();
    let pruned = state.prune(now.as_millisecond(), retention, ctx);
    if pruned {
        store.write(&state)?;
    }

    if matches!(request, Request::Listen) {
        drop(lock);
        #[cfg(target_os = "linux")]
        listener::listen(&store, &zone, &mut warnings, ctx)?;
        #[cfg(not(target_os = "linux"))]
        return Err(
            io::Error::new(io::ErrorKind::Unsupported, "clock listener requires Linux").into(),
        );
        #[cfg(target_os = "linux")]
        return Ok(Response {
            result: ResultKind::Stopped,
            warnings,
        });
    }

    let key = ctx.job_id().to_owned();
    let changes = matches!(request, Request::Add { .. } | Request::Remove { .. });
    if changes && let Some(job) = state.jobs.get(&key) {
        return Ok(job.reply.clone());
    }

    let tz = time_zone(&zone)?;
    let result = match request {
        Request::Add { schedule, missed } => {
            let rule = schedule::Rule::parse(&schedule, now, &tz)?;
            let id = state.next_id.checked_add(1).ok_or(Error::OutOfRange)?;
            let schedule = Schedule {
                id,
                expression: schedule,
                missed,
                last: None,
            };
            let entry = schedule::Entry {
                schedule: schedule.clone(),
                rule,
                zone,
                cursor_ms: now.as_millisecond(),
            };
            entry.next(&tz)?;
            state.next_id = id;
            state.schedules.insert(id, entry);
            ctx.progress();
            ResultKind::Added(schedule)
        }
        Request::Remove { id } => {
            state.schedules.remove(&id).ok_or(Error::NotFound(id))?;
            ctx.progress();
            ResultKind::Removed { id }
        }
        Request::List | Request::Failed => {
            let mut schedules = Vec::new();
            for entry in state.schedules.values() {
                ctx.progress();
                if ctx.stopping() {
                    break;
                }
                if matches!(request, Request::List)
                    || entry.schedule.last.is_some_and(|run| !run.passed)
                {
                    schedules.push(entry.schedule.clone());
                }
            }
            ResultKind::Listed(schedules)
        }
        Request::Listen => {
            return Ok(Response {
                result: ResultKind::Stopped,
                warnings,
            });
        }
    };
    let reply = Response { result, warnings };
    if changes {
        state.jobs.insert(
            key,
            store::Job {
                finished_ms: Timestamp::now().as_millisecond(),
                reply: reply.clone(),
            },
        );
        store.write(&state)?;
        let message = match &reply.result {
            ResultKind::Added(schedule) => format!("Added schedule {}", schedule.id),
            ResultKind::Removed { id } => format!("Removed schedule {id}"),
            _ => String::new(),
        };
        ctx.log(Level::Info, &message);
    }
    Ok(reply)
}

fn time_zone(name: &str) -> Result<TimeZone, Error> {
    if name == "system" {
        Ok(TimeZone::try_system()?)
    } else {
        TimeZone::get(name).map_err(|_| Error::InvalidSetting {
            name: "time_zone",
            value: name.into(),
        })
    }
}

fn warn(message: String, warnings: &mut Vec<String>, ctx: &mut dyn Ctx<Response>) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}
