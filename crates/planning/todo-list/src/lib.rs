//! Store tasks in an iCalendar file.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod calendar;
mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Add {
        title: String,
        due_ms: Option<i64>,
    },
    Change {
        uid: String,
        title: Option<String>,
        due: DueChange,
        done: Option<bool>,
    },
    Tick {
        uid: String,
    },
    Due {
        by_ms: i64,
    },
    All,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum DueChange {
    Keep,
    Set(i64),
    Clear,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub uid: String,
    pub title: String,
    pub due_ms: Option<i64>,
    pub done: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Added {
        task: Task,
        unreadable: Vec<String>,
    },
    Changed {
        task: Task,
        unreadable: Vec<String>,
    },
    Tasks {
        tasks: Vec<Task>,
        unreadable: Vec<String>,
    },
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidTitle,
    InvalidDue(i64),
    NotFound(String),
    InvalidCalendar,
    Conflict(PathBuf),
    Stopped,
    Record(serde_json::Error),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidTitle => {
                f.write_str("task title is blank or contains a control character")
            }
            Self::InvalidDue(ms) => write!(f, "due time {ms} is outside the iCalendar range"),
            Self::NotFound(uid) => write!(f, "task {uid:?} was not found"),
            Self::InvalidCalendar => f.write_str("expected one VCALENDAR container"),
            Self::Conflict(path) => {
                write!(
                    f,
                    "the calendar changed after it was read: {}",
                    path.display()
                )
            }
            Self::Stopped => f.write_str("todo-list stopped"),
            Self::Record(error) => write!(f, "invalid todo-list job record: {error}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Record(error) => Some(error),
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

fn lock(jobs: &Path, ctx: &dyn Ctx<Response>) -> Result<File, Error> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))?;
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) => {
                if ctx.stopping() {
                    return Err(Error::Stopped);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        Err(Error::Stopped)
    } else {
        Ok(())
    }
}

fn validate_title(title: &str) -> Result<(), Error> {
    if title.trim().is_empty()
        || title
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(Error::InvalidTitle);
    }
    Ok(())
}

fn normalize_title(title: String) -> String {
    if title.contains('\r') {
        title.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        title
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let file = ctx.setting("file").unwrap_or_else(|| "todo.ics".into());
    let data = ctx.data_dir().canonicalize()?;
    let jobs = data.join("jobs");
    let path = data.join(&file);
    let parent = path
        .parent()
        .filter(|_| {
            path.file_name().is_some()
                && !file.trim().is_empty()
                && !file.contains('\0')
                && !file.ends_with(['/', '\\'])
                && !jobs::is_temp(
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or_default(),
                )
        })
        .ok_or_else(|| Error::InvalidSetting {
            name: "file",
            value: file.clone(),
        })?;
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value: days,
        })?;

    fs::create_dir_all(&jobs)?;
    fs::create_dir_all(parent)?;
    let parent = parent.canonicalize()?;
    if parent.starts_with(&jobs) || path.is_dir() {
        return Err(Error::InvalidSetting {
            name: "file",
            value: file,
        });
    }
    let name = path.file_name().ok_or(Error::InvalidSetting {
        name: "file",
        value: file,
    })?;
    let path = parent.join(name);
    let _lock = lock(&jobs, ctx)?;
    jobs::recover(&jobs, ctx)?;
    jobs::prune(&data, None, None, ctx)?;
    jobs::prune(&jobs, None, Some(retention), ctx)?;
    if parent != data {
        let prefix = format!(".{}.tmp-", name.to_string_lossy());
        jobs::prune(&parent, Some(&prefix), None, ctx)?;
    }
    check_stop(ctx)?;

    let mutating = !matches!(request, Request::All | Request::Due { .. });
    let key = jobs::key(ctx.job_id());
    if mutating && let Some(reply) = jobs::read(&jobs.join(&key))? {
        return Ok(reply);
    }

    let mut calendar = calendar::Calendar::load(&path, ctx)?;
    let (task, added) = match request {
        Request::All => return Ok(calendar.list(None)),
        Request::Due { by_ms } => return Ok(calendar.list(Some(by_ms))),
        Request::Add { title, due_ms } => {
            validate_title(&title)?;
            (calendar.add(normalize_title(title), due_ms)?, true)
        }
        Request::Change {
            uid,
            title,
            due,
            done,
        } => {
            if let Some(title) = &title {
                validate_title(title)?;
            }
            (
                calendar.change(&uid, title.map(normalize_title), due, done, ctx)?,
                false,
            )
        }
        Request::Tick { uid } => (
            calendar.change(&uid, None, DueChange::Keep, Some(true), ctx)?,
            false,
        ),
    };

    check_stop(ctx)?;
    let unreadable = calendar.unreadable;
    let reply = if added {
        Response::Added { task, unreadable }
    } else {
        Response::Changed { task, unreadable }
    };
    jobs::apply(
        &jobs,
        key,
        &path,
        calendar.source.as_bytes(),
        calendar.identity,
        reply,
        ctx,
    )
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
