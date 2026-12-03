//! Report bursts of filesystem changes from Linux inotify.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(all(test, target_os = "linux"))]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Watch { folders: Vec<PathBuf> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeKind {
    Added,
    Changed,
    Removed,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub path: PathBuf,
    pub kind: ChangeKind,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Changes { changes: Vec<Change> },
    Stopped { skipped: Vec<Skipped> },
}

#[derive(Debug)]
pub enum Error {
    NoFolders,
    InvalidSetting {
        name: &'static str,
        value: String,
    },
    Io(io::Error),
    #[cfg(not(target_os = "linux"))]
    UnsupportedPlatform,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFolders => f.write_str("watch needs at least one folder"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Io(error) => error.fmt(f),
            #[cfg(not(target_os = "linux"))]
            Self::UnsupportedPlatform => f.write_str("file-watcher requires Linux inotify"),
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
    let mut skipped = Vec::new();
    clean_temps(&data, &mut skipped, ctx)?;

    let Request::Watch { folders } = request;
    if folders.is_empty() {
        return Err(Error::NoFolders);
    }
    #[cfg(target_os = "linux")]
    return linux::watch(folders, data, skipped, ctx);
    #[cfg(not(target_os = "linux"))]
    Err(Error::UnsupportedPlatform)
}

fn skip(
    path: PathBuf,
    reason: impl ToString,
    skipped: &mut Vec<Skipped>,
    ctx: &mut dyn Ctx<Response>,
) {
    let reason = reason.to_string();
    ctx.log(
        Level::Yellow,
        &format!("Skipped {}: {reason}", path.display()),
    );
    skipped.push(Skipped { path, reason });
}

fn clean_temps(
    data: &Path,
    skipped: &mut Vec<Skipped>,
    ctx: &mut dyn Ctx<Response>,
) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(data)? {
        ctx.progress();
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                skip(data.into(), error, skipped, ctx);
                continue;
            }
        };
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        if !name.starts_with(b".")
            || !name[1..]
                .windows(5)
                .enumerate()
                .any(|(index, part)| part == b".tmp-" && index > 0 && index + 6 < name.len())
        {
            continue;
        }
        let path = entry.path();
        let remove = || -> io::Result<bool> {
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_file()
                && now
                    .duration_since(metadata.modified()?)
                    .is_ok_and(|age| age > Duration::from_secs(3600))
            {
                fs::remove_file(&path)?;
                return Ok(true);
            }
            Ok(false)
        };
        match remove() {
            Ok(true) => ctx.log(
                Level::Info,
                &format!("Removed old temp file {}", path.display()),
            ),
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => skip(path, error, skipped, ctx),
        }
    }
    Ok(())
}
