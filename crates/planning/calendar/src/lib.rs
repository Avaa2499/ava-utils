//! Read and append events in a local iCalendar file.

use au_core::{Ctx, Level};
use cards::{Problem, write_atomic};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

mod ical;
mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Between {
        from_ms: i64,
        to_ms: i64,
    },
    Add {
        title: String,
        start_ms: i64,
        end_ms: Option<i64>,
        place: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub uid: Option<String>,
    pub title: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub place: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Events {
        events: Vec<Event>,
        skipped: Vec<Problem>,
    },
    Added(Event),
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidRange,
    InvalidEvent(&'static str),
    InvalidCalendar,
    InvalidJobRecord,
    Conflict(PathBuf),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidRange => f.write_str("the range end must be after its start"),
            Self::InvalidEvent(reason) => write!(f, "invalid event: {reason}"),
            Self::InvalidCalendar => f.write_str("expected one complete VCALENDAR component"),
            Self::InvalidJobRecord => f.write_str("invalid calendar job record"),
            Self::Conflict(path) => {
                write!(
                    f,
                    "the calendar changed after it was read: {}",
                    path.display()
                )
            }
            Self::Stopped => f.write_str("calendar job stopped"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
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

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let data = ctx.data_dir().canonicalize()?;
    let records = data.join("jobs");
    let file = calendar_path(&data, &records, ctx)?;
    let parent = file.parent().ok_or(Error::InvalidCalendar)?;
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

    fs::create_dir_all(&records)?;
    if !fs::symlink_metadata(&records)?.is_dir() {
        return Err(
            io::Error::new(io::ErrorKind::InvalidData, "expected a regular jobs folder").into(),
        );
    }
    let _lock = lock(&records, ctx)?;
    check_stop(ctx)?;
    jobs::recover(&records, ctx)?;

    let hour = Duration::from_secs(3_600);
    prune(&data, hour, is_temp, true, ctx)?;
    prune(&records, hour, is_temp, true, ctx)?;
    if parent != data {
        let prefix = format!(
            ".{}.tmp-",
            file.file_name()
                .ok_or(Error::InvalidCalendar)?
                .to_string_lossy()
        );
        prune(
            parent,
            hour,
            |name| is_temp(name) && (parent.starts_with(&data) || name.starts_with(&prefix)),
            true,
            ctx,
        )?;
    }
    prune(&records, retention, jobs::is_done, false, ctx)?;

    match request {
        Request::Between { from_ms, to_ms } => {
            if from_ms >= to_ms {
                return Err(Error::InvalidRange);
            }
            match read_calendar(&file, ctx) {
                Ok((source, _)) => ical::between(&source, from_ms, to_ms, ctx),
                Err(Error::Io(error)) => {
                    let problem = Problem {
                        line: 0,
                        reason: format!("Cannot read {}: {error}", file.display()),
                    };
                    ctx.log(Level::Yellow, &problem.reason);
                    Ok(Response::Events {
                        events: Vec::new(),
                        skipped: vec![problem],
                    })
                }
                Err(error) => Err(error),
            }
        }
        Request::Add {
            title,
            start_ms,
            end_ms,
            place,
        } => jobs::add(&records, &file, title, start_ms, end_ms, place, ctx),
    }
}

fn calendar_path(data: &Path, jobs: &Path, ctx: &dyn Ctx<Response>) -> Result<PathBuf, Error> {
    let value = ctx.setting("file").unwrap_or_else(|| "calendar.ics".into());
    let path = Path::new(&value);
    let invalid = || Error::InvalidSetting {
        name: "file",
        value: value.clone(),
    };
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid)?;
    if value.contains('\0')
        || is_temp(name)
        || path.components().any(|part| part == Component::ParentDir)
        || data.join(path).starts_with(jobs)
    {
        return Err(invalid());
    }
    let file = data.join(path);
    let parent = file.parent().ok_or_else(invalid)?;
    match parent.canonicalize() {
        Ok(parent) if parent.starts_with(jobs) => Err(invalid()),
        Ok(parent) => Ok(parent.join(name)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(file),
        Err(error) => Err(error.into()),
    }
}

fn lock(records: &Path, ctx: &dyn Ctx<Response>) -> Result<File, Error> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(records.join(".lock"))?;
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
        return Err(Error::Stopped);
    }
    Ok(())
}

fn read_calendar(
    path: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(String, jobs::Identity), Error> {
    let identity = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok((String::new(), jobs::Identity::Missing));
        }
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular calendar file",
            )
            .into());
        }
        Ok(metadata) => jobs::Identity::from(&metadata),
        Err(error) => return Err(error.into()),
    };
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    let mut chunk = [0; 64 * 1024];
    loop {
        check_stop(ctx)?;
        let len = file.read(&mut chunk)?;
        if len == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..len]);
        ctx.progress();
    }
    let source = String::from_utf8(bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok((source, identity))
}

fn is_temp(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|name| name.split_once(".tmp-"))
        .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty())
}

fn prune(
    folder: &Path,
    age: Duration,
    matches: impl Fn(&str) -> bool,
    temp: bool,
    ctx: &mut dyn Ctx<Response>,
) -> Result<(), Error> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let now = SystemTime::now();
    for entry in entries {
        check_stop(ctx)?;
        let entry = entry?;
        ctx.progress();
        let name = entry.file_name();
        if let Some(name) = name.to_str().filter(|name| matches(name))
            && entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|elapsed| elapsed > age)
        {
            fs::remove_file(entry.path())?;
            if temp {
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
        }
    }
    Ok(())
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(path, bytes)?;
    sync_parent(path)
}

fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent folder"))?;
    File::open(parent)?.sync_all()
}
