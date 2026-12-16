//! Capture a photo or a timed video from a local Video4Linux2 camera.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod capture;
mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Photo {
        camera: Option<PathBuf>,
    },
    Video {
        camera: Option<PathBuf>,
        length_ms: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub path: PathBuf,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting {
        name: &'static str,
        value: String,
    },
    InvalidCamera(PathBuf),
    InvalidLength(u64),
    InvalidRecord,
    Interrupted,
    Stopped,
    TimedOut,
    EmptyCapture,
    ToolFailed {
        status: std::process::ExitStatus,
        detail: String,
    },
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidCamera(path) => write!(f, "invalid camera device path {path:?}"),
            Self::InvalidLength(ms) => write!(f, "invalid video length {ms} ms"),
            Self::InvalidRecord => f.write_str("invalid camera-capture job record"),
            Self::Interrupted => f.write_str("previous capture was interrupted before publication"),
            Self::Stopped => f.write_str("capture stopped"),
            Self::TimedOut => f.write_str("capture timed out"),
            Self::EmptyCapture => f.write_str("FFmpeg produced an empty capture"),
            Self::ToolFailed { status, detail } => {
                write!(f, "FFmpeg failed ({status})")?;
                if !detail.is_empty() {
                    write!(f, ": {detail}")?;
                }
                Ok(())
            }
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

    let data = ctx.data_dir().canonicalize()?;
    let jobs = data.join("jobs");
    fs::create_dir_all(&jobs)?;
    let lock = File::options()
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
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    jobs::prune(&data, None, ctx)?;
    jobs::prune(&jobs, Some(retention), ctx)?;

    let key = jobs::key(ctx.job_id());
    let record = jobs.join(&key);
    if let Some(response) = jobs::replay(&record, &data)? {
        return Ok(response);
    }

    let ffmpeg = setting(ctx, "ffmpeg", "ffmpeg", |_| true)?;
    let default_camera = setting(ctx, "camera_device", "/dev/video0", |value| {
        Path::new(value).is_absolute()
    })?;
    let timeout = ctx
        .setting("capture_timeout_ms")
        .unwrap_or_else(|| "30000".into());
    let timeout_ms =
        timeout
            .parse::<u64>()
            .ok()
            .filter(|ms| *ms > 0)
            .ok_or(Error::InvalidSetting {
                name: "capture_timeout_ms",
                value: timeout,
            })?;
    let (camera, length_ms, suffix) = match request {
        Request::Photo { camera } => (camera, None, "jpg"),
        Request::Video { camera, length_ms } => {
            // FFmpeg represents a duration in signed microseconds.
            if length_ms == 0 || length_ms > i64::MAX as u64 / 1_000 {
                return Err(Error::InvalidLength(length_ms));
            }
            (camera, Some(length_ms), "mp4")
        }
    };
    let camera = camera.unwrap_or_else(|| default_camera.into());
    if !camera.is_absolute() || camera.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(Error::InvalidCamera(camera));
    }
    if ctx.stopping() {
        return Err(Error::Stopped);
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let ms = u64::try_from(now.as_millis()).map_err(io::Error::other)?;
    let (name, target) = (0u64..)
        .map(|sequence| {
            let name = format!("capture-{key}-{ms}-{sequence}.{suffix}");
            let target = data.join(&name);
            (name, target)
        })
        .find_map(|(name, target)| match fs::symlink_metadata(&target) {
            Ok(_) => None,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Ok((name, target))),
            Err(error) => Some(Err(error)),
        })
        .ok_or_else(|| io::Error::other("no capture name available"))??;

    let output = jobs::Temp::new(&target)?;
    let diagnostics = jobs::Temp::new(&data.join("ffmpeg"))?;
    jobs::store(&record, &name, false)?;
    let launch = capture::start(&ffmpeg, &camera, length_ms, &output, &diagnostics);
    let child = match launch {
        Ok(child) => child,
        Err(error) => {
            // No tool ran. A retry can start this capture.
            fs::remove_file(&record)?;
            File::open(&jobs)?.sync_all()?;
            return Err(error.into());
        }
    };
    let limit = Duration::from_millis(length_ms.unwrap_or(0)) + Duration::from_millis(timeout_ms);
    capture::wait(child, limit, &output, diagnostics, ctx)?;
    output.file.sync_all()?;
    output.publish(&target)?;
    jobs::store(&record, &name, true)?;
    ctx.progress();
    ctx.log(Level::Info, &format!("Captured {}", target.display()));
    Ok(Response { path: target })
}

fn setting(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
    valid: impl FnOnce(&str) -> bool,
) -> Result<String, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    if value.is_empty() || value.contains('\0') || !valid(&value) {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(value)
}
