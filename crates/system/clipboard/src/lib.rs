//! Read and set the desktop clipboard on demand.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::process::ExitStatus;
use std::time::Duration;

mod desktop;
mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Content {
    Text(String),
    Image { media_type: String, bytes: Vec<u8> },
}

impl Content {
    /// Detect and validate an image, preserving its original encoded bytes.
    pub fn image_from_bytes(bytes: Vec<u8>) -> Result<Self, Error> {
        let format = image::guess_format(&bytes).map_err(Error::UnsupportedImageFile)?;
        image::load_from_memory_with_format(&bytes, format).map_err(Error::UnsupportedImageFile)?;
        Ok(Self::Image {
            media_type: format.to_mime_type().into(),
            bytes,
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Read,
    Set(Content),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Read(Content),
    Set,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    InvalidImage,
    UnsupportedImageFile(image::ImageError),
    UnsupportedContent,
    InvalidText(std::string::FromUtf8Error),
    ToolFailed { tool: String, status: ExitStatus },
    InvalidRecord,
    UncertainWrite,
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::InvalidImage => f.write_str("image needs a valid image media type and data"),
            Self::UnsupportedImageFile(error) => write!(f, "not a supported image: {error}"),
            Self::UnsupportedContent => f.write_str("clipboard offers no supported text or image"),
            Self::InvalidText(error) => write!(f, "invalid UTF-8 from clipboard: {error}"),
            Self::ToolFailed { tool, status } => write!(f, "{tool} failed: {status}"),
            Self::InvalidRecord => f.write_str("invalid clipboard job record"),
            Self::UncertainWrite => f.write_str("previous attempt may have set the clipboard"),
            Self::Stopped => f.write_str("clipboard job stopped"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidText(error) => Some(error),
            Self::UnsupportedImageFile(error) => Some(error),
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
    let days = setting(ctx, "job_memory_days", "7");
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting {
            name: "job_memory_days",
            value: days,
        })?;
    let jobs = jobs::Jobs::open(ctx, retention)?;
    let desktop = desktop::Desktop::from_settings(ctx)?;
    let Request::Set(content) = request else {
        drop(jobs);
        return desktop.read(ctx).map(Response::Read);
    };

    let record = jobs.record(ctx.job_id());
    if record.completed()? {
        return Ok(Response::Set);
    }
    let (mut command, bytes) = desktop.write_command(&content)?;
    check_stopping(ctx)?;

    // Clipboard ownership and the job record cannot be committed together.
    // Persist the attempt first so a retry cannot replace a newer selection.
    record.mark(b"pending")?;
    let child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            record.remove()?;
            return Err(error.into());
        }
    };
    desktop::write(child, &command, bytes, ctx)?;
    record.mark(b"done")?;
    ctx.log(Level::Info, "Set the clipboard");
    Ok(Response::Set)
}

fn setting(ctx: &dyn Ctx<Response>, name: &str, default: &str) -> String {
    ctx.setting(name).unwrap_or_else(|| default.into())
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}
