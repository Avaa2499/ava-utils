//! Report scene starts as offsets from the first video frame.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

#[cfg(test)]
mod tests;
mod tool;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Detect { video: PathBuf },
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub scene_starts_ms: Vec<u64>,
    pub warnings: Vec<String>,
    pub stopped: bool,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting {
        name: &'static str,
        value: String,
    },
    NotAFile(PathBuf),
    Io(io::Error),
    ToolFailed {
        status: std::process::ExitStatus,
        detail: String,
    },
    InvalidOutput(String),
    NoFrames,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::NotAFile(path) => write!(f, "not a regular video file: {}", path.display()),
            Self::Io(error) => error.fmt(f),
            Self::ToolFailed { status, detail } => write!(f, "FFmpeg failed ({status}): {detail}"),
            Self::InvalidOutput(line) => write!(f, "invalid FFmpeg scene data: {line}"),
            Self::NoFrames => f.write_str("FFmpeg found no video frames"),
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
    let mut response = Response::default();
    clean_temps(ctx, &mut response)?;
    let ffmpeg = ctx.setting("ffmpeg").unwrap_or_else(|| "ffmpeg".into());
    if ffmpeg.trim().is_empty() || ffmpeg.contains('\0') {
        return Err(Error::InvalidSetting {
            name: "ffmpeg",
            value: ffmpeg,
        });
    }
    let value = ctx.setting("threshold").unwrap_or_else(|| "0.3".into());
    let threshold = value
        .parse::<f64>()
        .ok()
        .filter(|score| (0.0..=1.0).contains(score))
        .ok_or(Error::InvalidSetting {
            name: "threshold",
            value,
        })?;

    if ctx.stopping() {
        response.stopped = true;
        return Ok(response);
    }

    let Request::Detect { video } = request;
    let video = std::path::absolute(video)?;
    if !fs::metadata(&video)?.is_file() {
        return Err(Error::NotAFile(video));
    }
    tool::detect(&ffmpeg, &video, threshold, ctx, &mut response)?;
    Ok(response)
}

fn clean_temps(ctx: &mut dyn Ctx<Response>, response: &mut Response) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        if ctx.stopping() {
            break;
        }
        ctx.progress();
        let result = entry.and_then(|entry| {
            let name = entry.file_name();
            let is_temp = name.as_encoded_bytes().starts_with(b".")
                && name
                    .as_encoded_bytes()
                    .windows(5)
                    .any(|part| part == b".tmp-");
            if is_temp
                && entry.file_type()?.is_file()
                && now
                    .duration_since(entry.metadata()?.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3_600))
            {
                fs::remove_file(entry.path())?;
                ctx.log(Level::Info, &format!("Removed old temp file {name:?}"));
            }
            Ok(())
        });
        if let Err(error) = result {
            warn(
                ctx,
                response,
                format!("Could not clean temp files: {error}"),
            );
        }
    }
    Ok(())
}

fn warn(ctx: &mut dyn Ctx<Response>, response: &mut Response, message: String) {
    ctx.log(Level::Yellow, &message);
    response.warnings.push(message);
}
