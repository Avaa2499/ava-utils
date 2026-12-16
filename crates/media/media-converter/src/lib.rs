//! Convert local media files with FFmpeg and retain replies to completed jobs.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

mod jobs;
mod media;
#[cfg(test)]
mod tests;
mod tool;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Convert {
        input: PathBuf,
        output: String,
        options: ConvertOptions,
    },
    Frame {
        input: PathBuf,
        output: String,
    },
    Extract {
        input: PathBuf,
        prefix: String,
    },
    RemoveRanges {
        input: PathBuf,
        output: String,
        ranges: Vec<TimeRange>,
    },
    Split {
        input: PathBuf,
        output: String,
        points_ms: Vec<u64>,
    },
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ConvertOptions {
    pub size: Option<(u64, u64)>,
    pub clip: Option<TimeRange>,
    pub drop_metadata: bool,
    pub volume_db: Option<f64>,
    pub subtitles: Option<Subtitles>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TimeRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Subtitles {
    BurnIn(PathBuf),
    Track(PathBuf),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub files: Vec<PathBuf>,
    pub skipped: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidRequest(String),
    InvalidProbe(String),
    Tool { name: &'static str, message: String },
    Stopped,
    Conflict(PathBuf),
    InvalidRecord(serde_json::Error),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidRequest(message) => f.write_str(message),
            Self::InvalidProbe(message) => write!(f, "invalid probe result: {message}"),
            Self::Tool { name, message } => write!(f, "{name}: {message}"),
            Self::Stopped => f.write_str("media conversion stopped"),
            Self::Conflict(path) => write!(
                f,
                "file changed or conflicts with the input: {}",
                path.display()
            ),
            Self::InvalidRecord(error) => write!(f, "invalid media-converter job record: {error}"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidRecord(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidRequest(message.into())
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

struct Settings {
    folder: PathBuf,
    ffmpeg: String,
    ffprobe: String,
    retention: Duration,
}

impl Settings {
    fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let read = |name, default: &str| {
            let value = ctx.setting(name).unwrap_or_else(|| default.into());
            if value.is_empty() || value.contains('\0') {
                return Err(Error::InvalidSetting { name, value });
            }
            Ok(value)
        };
        let folder = read("folder", "output")?;
        let ffmpeg = read("ffmpeg", "ffmpeg")?;
        let ffprobe = read("ffprobe", "ffprobe")?;
        let days = read("job_memory_days", "7")?;
        let retention = days
            .parse::<u64>()
            .ok()
            .and_then(|days| days.checked_mul(86_400))
            .map(Duration::from_secs)
            .ok_or(Error::InvalidSetting {
                name: "job_memory_days",
                value: days,
            })?;
        Ok(Self {
            folder: ctx.data_dir().join(folder),
            ffmpeg,
            ffprobe,
            retention,
        })
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let settings = Settings::read(ctx)?;
    let data = ctx.data_dir().canonicalize()?;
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
                check_stop(ctx)?;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }

    jobs::recover(&jobs, ctx)?;
    let protected = jobs::failed_temps(&jobs)?;
    jobs::prune(&jobs, Some(settings.retention), &protected, ctx)?;
    jobs::prune(&data, None, &protected, ctx)?;
    fs::create_dir_all(&settings.folder)?;
    let folder = settings.folder.canonicalize()?;
    if folder.starts_with(&jobs) {
        return Err(Error::InvalidSetting {
            name: "folder",
            value: settings.folder.display().to_string(),
        });
    }
    if folder != data {
        jobs::prune(&folder, None, &protected, ctx)?;
    }

    let key = jobs::key(ctx.job_id());
    if let Some(response) = jobs::read(&jobs.join(&key))? {
        return Ok(response);
    }
    check_stop(ctx)?;

    let input = match &request {
        Request::Convert { input, .. }
        | Request::Frame { input, .. }
        | Request::Extract { input, .. }
        | Request::RemoveRanges { input, .. }
        | Request::Split { input, .. } => local_file(input)?,
    };
    let probe = media::probe(&settings, &input, ctx)?;
    let (outputs, skipped) = media::plan(request, &probe, ctx)?;
    let mut staged = Vec::new();
    for output in outputs {
        check_stop(ctx)?;
        validate_name(&output.name)?;
        let destination = folder.join(&output.name);
        for source in std::iter::once(&input).chain(output.subtitle.iter()) {
            if let Some(existing) = jobs::identity(&destination)?
                && Some(existing) == jobs::identity(source)?
            {
                return Err(Error::Conflict(destination));
            }
            if destination.canonicalize().is_ok_and(|path| path == *source) {
                return Err(Error::Conflict(destination));
            }
        }
        let temp = jobs::Temp::new(&destination, true)?;
        media::convert(&settings, &input, &output, &temp.path, ctx)?;
        let file = File::open(&temp.path)?;
        if file.metadata()?.len() == 0 {
            return Err(Error::Tool {
                name: "ffmpeg",
                message: format!("no media written for {}", output.name),
            });
        }
        file.sync_all()?;
        staged.push((temp, destination));
        ctx.progress();
    }

    check_stop(ctx)?;
    jobs::publish(&jobs, key, staged, skipped, ctx)
}

fn local_file(path: &Path) -> Result<PathBuf, Error> {
    let path = path.canonicalize()?;
    if !path.is_file() {
        return Err(invalid(format!(
            "expected a local file: {}",
            path.display()
        )));
    }
    Ok(path)
}

fn validate_name(name: &str) -> Result<(), Error> {
    if name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\0', '%'])
        || name.len() > 180
        || !matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
    {
        return Err(invalid(format!("invalid output name: {name:?}")));
    }
    Ok(())
}

fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}
