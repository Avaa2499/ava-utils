//! Convert local documents into new files and retain replies to completed jobs.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod jobs;
#[cfg(test)]
mod tests;
mod tools;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Split {
        input: PathBuf,
        pages: String,
        output: String,
    },
    Join {
        inputs: Vec<PathBuf>,
        output: String,
    },
    Fill {
        input: PathBuf,
        fields: PathBuf,
        output: String,
    },
    ImagesToPdf {
        images: Vec<PathBuf>,
        output: String,
    },
    ConvertEbook {
        input: PathBuf,
        output: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Debug)]
pub enum Error {
    InvalidRequest(&'static str),
    InvalidSetting { name: &'static str, value: String },
    OutputExists(PathBuf),
    Tool { program: String, detail: String },
    Stopped,
    Record(serde_json::Error),
    Conflict(PathBuf),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(message) => f.write_str(message),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::OutputExists(path) => write!(f, "output already exists: {}", path.display()),
            Self::Tool { program, detail } => write!(f, "{program}: {detail}"),
            Self::Stopped => f.write_str("document conversion stopped"),
            Self::Record(error) => write!(f, "document conversion job record: {error}"),
            Self::Conflict(path) => write!(
                f,
                "file changed during document conversion: {}",
                path.display()
            ),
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

fn setting(ctx: &dyn Ctx<Response>, name: &'static str, default: &str) -> Result<String, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.to_owned());
    if value.trim().is_empty() || value.contains('\0') {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(value)
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let folder = setting(ctx, "output_folder", "output")?;
    let programs = tools::Programs::read(ctx)?;
    let days = setting(ctx, "job_memory_days", "7")?;
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value: days,
        })?;

    let data = ctx.data_dir().canonicalize()?;
    let output = data.join(&folder);
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {
                if ctx.stopping() {
                    return Err(Error::Stopped);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    jobs::recover(&jobs, ctx)?;
    let protected = jobs::failed_temps(&jobs)?;
    fs::create_dir_all(&output)?;
    let output = output.canonicalize()?;
    if output.starts_with(&jobs) {
        return Err(Error::InvalidSetting {
            name: "output_folder",
            value: folder,
        });
    }
    for folder in [&data, &jobs, &output] {
        jobs::prune(
            folder,
            Duration::from_secs(3600),
            jobs::is_temp,
            &protected,
            ctx,
        )?;
    }
    jobs::prune(&jobs, retention, jobs::is_reply, &protected, ctx)?;

    let key = jobs::key(ctx.job_id())?;
    if let Some(reply) = jobs::reply(&jobs, &key)? {
        return Ok(reply);
    }

    check_stopping(ctx)?;
    let plan = programs.plan(request, ctx)?;
    let destination = output.join(&plan.output);
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err(Error::OutputExists(destination)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let staged = tools::convert(plan, &data, &output, ctx)?;
    let response = jobs::publish(&jobs, key, staged, destination, ctx)?;
    Ok(response)
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn created(path: &Path, ctx: &mut dyn Ctx<Response>) {
    ctx.progress();
    ctx.log(Level::Info, &format!("Created document {}", path.display()));
}
