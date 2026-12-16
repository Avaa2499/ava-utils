//! List, unpack and pack local archives.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

mod formats;
mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    List { archive: PathBuf },
    Unpack { archive: PathBuf },
    Pack { format: Format, files: Vec<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Zip,
    Tar,
    TarGz,
    SevenZip,
    Zst,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::SevenZip => "7z",
            Self::Zst => "zst",
        }
    }

    fn at(path: &Path) -> Result<Self, Error> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_ascii_lowercase();
        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            return Ok(Self::TarGz);
        }
        name.rsplit_once('.')
            .ok_or_else(|| Error::Format(name.clone()))?
            .1
            .parse()
    }
}

impl FromStr for Format {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Error> {
        match value {
            "zip" => Ok(Self::Zip),
            "tar" => Ok(Self::Tar),
            "tar.gz" => Ok(Self::TarGz),
            "7z" => Ok(Self::SevenZip),
            "zst" => Ok(Self::Zst),
            _ => Err(Error::Format(value.into())),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub kind: EntryKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EntryKind {
    File,
    Directory,
    Other,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Listed {
        entries: Vec<Entry>,
    },
    Unpacked {
        folder: PathBuf,
        skipped: Vec<Skipped>,
    },
    Packed {
        archive: PathBuf,
        skipped: Vec<Skipped>,
    },
}

#[derive(Debug)]
pub enum Error {
    Format(String),
    InvalidSetting(&'static str, String),
    InvalidInput(&'static str),
    UnsafeEntry(String),
    Archive(String),
    LowSpace(u64),
    JobRecord(String),
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format(value) => write!(f, "unsupported archive format: {value:?}"),
            Self::InvalidSetting(name, value) => write!(f, "invalid {name}: {value:?}"),
            Self::InvalidInput(reason) => f.write_str(reason),
            Self::UnsafeEntry(name) => write!(f, "unsafe archive entry: {name:?}"),
            Self::Archive(reason) => write!(f, "archive error: {reason}"),
            Self::LowSpace(min) => write!(f, "less than {min} MiB free, unpack stopped"),
            Self::JobRecord(reason) => write!(f, "compression job record: {reason}"),
            Self::Stopped => f.write_str("compression job stopped"),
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
        .ok_or(Error::InvalidSetting("job_memory_days", days))?;
    let min_free = ctx.setting("min_free_mib").unwrap_or_else(|| "5120".into());
    let min_free_mib = min_free
        .parse::<u64>()
        .map_err(|_| Error::InvalidSetting("min_free_mib", min_free))?;
    let jobs = jobs::Jobs::open(ctx, retention)?;
    match request {
        Request::List { archive } => formats::inspect(&archive, None, min_free_mib, ctx)
            .map(|(entries, _)| Response::Listed { entries }),
        Request::Pack { format, files } => {
            if let Some(reply) = jobs.reply()? {
                return Ok(reply);
            }
            check_stop(ctx)?;
            jobs.pack(format, &files, ctx)
        }
        Request::Unpack { archive } => {
            if let Some(reply) = jobs.reply()? {
                return Ok(reply);
            }
            check_stop(ctx)?;
            jobs.unpack(&archive, min_free_mib, ctx)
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

fn open_file(path: &Path) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    File::open(path)
}

fn skip(path: &Path, reason: impl fmt::Display, ctx: &mut dyn Ctx<Response>) -> Skipped {
    let reason = reason.to_string();
    ctx.log(
        Level::Yellow,
        &format!("Skipped {}: {reason}", path.display()),
    );
    Skipped {
        path: path.into(),
        reason,
    }
}
