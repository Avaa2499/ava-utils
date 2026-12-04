//! Read text and its line positions with a local OCR engine.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::{Duration, SystemTime};

mod engine;
#[cfg(test)]
mod tests;
mod tsv;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Read { image: Image },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Image {
    File(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub text: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    /// Zero-based page index. Coordinates and dimensions are in image pixels.
    pub page: u64,
    pub left: u64,
    pub top: u64,
    pub width: u64,
    pub height: u64,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting { name: &'static str, value: String },
    Io(io::Error),
    ToolFailed { status: ExitStatus, stderr: String },
    InvalidOutput { row: usize },
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Io(error) => error.fmt(f),
            Self::ToolFailed { status, stderr } => {
                write!(f, "Tesseract failed ({status}): {stderr}")
            }
            Self::InvalidOutput { row } => write!(f, "invalid Tesseract TSV at row {row}"),
            Self::Stopped => f.write_str("OCR stopped"),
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
    clean_old_temps(ctx)?;
    let tool = setting(ctx, "tesseract_path", "tesseract", |value| {
        !value.trim().is_empty() && !value.contains('\0')
    })?;
    let language = setting(ctx, "language", "eng", |value| {
        value.split('+').all(|code| {
            !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    })?;
    let Request::Read { image } = request;
    let output = engine::read(image, &tool, &language, ctx)?;
    tsv::parse(&output, ctx)
}

fn setting(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
    valid: impl FnOnce(&str) -> bool,
) -> Result<String, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    if !valid(&value) {
        return Err(Error::InvalidSetting { name, value });
    }
    Ok(value)
}

fn clean_old_temps(ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    let now = SystemTime::now();
    for entry in fs::read_dir(ctx.data_dir())? {
        if ctx.stopping() {
            return Err(Error::Stopped);
        }
        let entry = entry?;
        let name = entry.file_name();
        let is_temp = name
            .to_str()
            .and_then(|name| name.strip_prefix('.'))
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if is_temp
            && entry.file_type()?.is_file()
            && now
                .duration_since(entry.metadata()?.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3_600))
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(())
}
