//! Copy, move, trash and permanently delete regular files.
use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod files;
mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Copy {
        files: Vec<PathBuf>,
        destination: PathBuf,
        conflict: Conflict,
    },
    Move {
        files: Vec<PathBuf>,
        destination: PathBuf,
        conflict: Conflict,
    },
    Trash {
        files: Vec<PathBuf>,
    },
    Delete {
        files: Vec<PathBuf>,
        confirmed: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Conflict {
    Skip,
    KeepBoth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Copy,
    Move,
    Trash,
    Delete,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub action: Action,
    pub source: PathBuf,
    pub destination: Option<PathBuf>,
    pub time_ms: u64,
    pub bytes: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub operations: Vec<Operation>,
    pub skipped: Vec<Skipped>,
    pub stopped: bool,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting(&'static str, String),
    EmptyFiles,
    ConfirmationRequired,
    JobMismatch,
    Stopped,
    AllSkipped(Vec<Skipped>),
    Record(serde_json::Error),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting(name, value) => write!(f, "invalid setting {name} = {value:?}"),
            Self::EmptyFiles => f.write_str("select at least one file"),
            Self::ConfirmationRequired => f.write_str("permanent deletion requires user approval"),
            Self::JobMismatch => f.write_str("job ID already belongs to a different request"),
            Self::Stopped => f.write_str("file-mover stopped"),
            Self::AllSkipped(skipped) => {
                f.write_str("all files were skipped")?;
                for item in skipped {
                    write!(f, "\nSkipped {}: {}", item.path.display(), item.reason)?;
                }
                Ok(())
            }
            Self::Record(error) => write!(f, "file-mover record: {error}"),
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

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Record(error)
    }
}

impl Request {
    fn paths(&self) -> &[PathBuf] {
        match self {
            Self::Copy { files, .. }
            | Self::Move { files, .. }
            | Self::Trash { files }
            | Self::Delete { files, .. } => files,
        }
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting("job_memory_days", days))?;
    let trash = trash_folder(ctx)?;
    let data = ctx.data_dir().canonicalize()?;
    let jobs = data.join("jobs");
    let records = data.join("records");
    fs::create_dir_all(&jobs)?;
    fs::create_dir_all(&records)?;
    files::sync_dir(&data)?;

    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(jobs.join(".lock"))?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {
                if ctx.stopping() {
                    return Err(Error::Stopped);
                }
                thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    jobs::clean(&data, &jobs, &records, &trash, retention, ctx)?;

    if matches!(
        request,
        Request::Delete {
            confirmed: false,
            ..
        }
    ) {
        return Err(Error::ConfirmationRequired);
    }
    if request.paths().is_empty() {
        return Err(Error::EmptyFiles);
    }
    jobs::run(request, &data, &jobs, &records, &trash, ctx)
}

fn trash_folder(ctx: &dyn Ctx<Response>) -> Result<PathBuf, Error> {
    let value = ctx.setting("trash_folder").unwrap_or_else(|| "auto".into());
    if value == "auto" {
        let absolute_env = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        return Ok(absolute_env("XDG_DATA_HOME")
            .or_else(|| absolute_env("HOME").map(|home| home.join(".local/share")))
            .map_or_else(
                || ctx.data_dir().join("trash"),
                |folder| folder.join("Trash"),
            ));
    }
    let path = Path::new(&value);
    if !path.is_absolute() || value.contains('\0') {
        return Err(Error::InvalidSetting("trash_folder", value));
    }
    Ok(path.into())
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn epoch_ms(time: SystemTime) -> io::Result<u64> {
    let elapsed = time.duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
    u64::try_from(elapsed.as_millis()).map_err(io::Error::other)
}
