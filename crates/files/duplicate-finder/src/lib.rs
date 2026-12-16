//! Group file copies without modifying the input files.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, Metadata, TryLockError};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

mod compare;
#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Find { files: Vec<PathBuf> },
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    /// Each group contains one path per distinct file.
    pub groups: Vec<Vec<PathBuf>>,
    /// Paths that name the same file on disk, including the representative path.
    pub hard_links: Vec<Vec<PathBuf>>,
    pub skipped: Vec<SkippedFile>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug)]
pub enum Error {
    NoFiles,
    InvalidSetting { name: &'static str, value: String },
    Stopped,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFiles => f.write_str("give at least one file to compare"),
            Self::InvalidSetting { name, value } => write!(f, "invalid setting {name} = {value:?}"),
            Self::Stopped => f.write_str("duplicate scan stopped"),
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

#[derive(PartialEq, Eq)]
enum Strictness {
    Exact,
    LookAlike,
}

struct Settings {
    strictness: Strictness,
    similarity: u64,
    ffmpeg: String,
    ffprobe: String,
}

impl Settings {
    fn read(ctx: &dyn Ctx<Response>) -> Result<Self, Error> {
        let strictness = read_setting(ctx, "strictness", "exact", |value| match value {
            "exact" => Some(Strictness::Exact),
            "look-alike" => Some(Strictness::LookAlike),
            _ => None,
        })?;
        let similarity = read_setting(ctx, "similarity", "92", |value| {
            value.parse::<u64>().ok().filter(|&number| number <= 100)
        })?;
        let tool = |name| {
            read_setting(ctx, name, name, |value| {
                (!value.is_empty() && !value.contains('\0')).then(|| value.to_owned())
            })
        };
        Ok(Self {
            strictness,
            similarity,
            ffmpeg: tool("ffmpeg")?,
            ffprobe: tool("ffprobe")?,
        })
    }
}

fn read_setting<T>(
    ctx: &dyn Ctx<Response>,
    name: &'static str,
    default: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<T, Error> {
    let value = ctx.setting(name).unwrap_or_else(|| default.into());
    parse(&value).ok_or(Error::InvalidSetting { name, value })
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let data = ctx.data_dir().canonicalize()?;
    let lock = File::open(&data)?;
    loop {
        check_stop(ctx)?;
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(100)),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    clean(&data, ctx)?;

    let settings = Settings::read(ctx)?;
    let Request::Find { files } = request;
    if files.is_empty() {
        return Err(Error::NoFiles);
    }
    let scratch = tempfile::Builder::new()
        .prefix(".scan.tmp-")
        .tempdir_in(data)?;
    let active_scan = File::open(scratch.path())?;
    active_scan.lock()?;
    drop(lock);

    let mut response = Response::default();
    let candidates = collect(files, &mut response, ctx)?;
    response.groups = match settings.strictness {
        Strictness::Exact => compare::exact(candidates, scratch.path(), &mut response, ctx)?,
        Strictness::LookAlike => {
            compare::look_alike(candidates, scratch.path(), &settings, &mut response, ctx)?
        }
    };
    scratch.close()?;
    response.groups.sort();
    response.hard_links.sort();
    response.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(response)
}

fn check_stop(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn clean(folder: &Path, ctx: &mut dyn Ctx<Response>) -> io::Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_temp = name
            .strip_prefix('.')
            .and_then(|name| name.split_once(".tmp-"))
            .is_some_and(|(name, id)| !name.is_empty() && !id.is_empty());
        if !is_temp {
            continue;
        }
        let metadata = match fs::symlink_metadata(entry.path()) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let scratch = metadata.is_dir() && name.starts_with(".scan.tmp-");
        if !(metadata.is_file() || scratch)
            || !now
                .duration_since(metadata.modified()?)
                .is_ok_and(|age| age > Duration::from_secs(3600))
        {
            continue;
        }
        let result = if scratch {
            let scan = match File::open(entry.path()) {
                Ok(scan) => scan,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            match scan.try_lock() {
                Ok(()) => fs::remove_dir_all(entry.path()),
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Error(error)) => return Err(error),
            }
        } else {
            fs::remove_file(entry.path())
        };
        match result {
            Ok(()) => ctx.log(Level::Info, &format!("Removed old temp entry {name:?}")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

struct Candidate {
    path: PathBuf,
    metadata: Metadata,
}

impl Candidate {
    fn read(path: &Path) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::other("expected a regular file"));
        }
        Ok(Self {
            path: path.canonicalize()?,
            metadata,
        })
    }

    fn unchanged(&self) -> io::Result<()> {
        let current = fs::symlink_metadata(&self.path)?;
        if !current.is_file() || version(&current) != version(&self.metadata) {
            return Err(io::Error::other("file changed during scan"));
        }
        Ok(())
    }
}

fn version(metadata: &Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
    (
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.mtime(),
        metadata.mtime_nsec(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    )
}

fn collect(
    paths: Vec<PathBuf>,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<Candidate>, Error> {
    let mut files = BTreeMap::<_, BTreeMap<_, _>>::new();
    for path in paths.into_iter().collect::<BTreeSet<_>>() {
        check_stop(ctx)?;
        ctx.progress();
        match Candidate::read(&path) {
            Ok(candidate) => {
                let metadata = &candidate.metadata;
                files
                    .entry((metadata.dev(), metadata.ino()))
                    .or_default()
                    .insert(candidate.path.clone(), candidate);
            }
            Err(error) => skip(path, error, response, ctx),
        }
    }
    let mut candidates = Vec::new();
    for mut aliases in files.into_values() {
        check_stop(ctx)?;
        if aliases.len() > 1 {
            response.hard_links.push(aliases.keys().cloned().collect());
        }
        if let Some((_, candidate)) = aliases.pop_first() {
            candidates.push(candidate);
        }
    }
    candidates.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(candidates)
}

fn skip(
    path: PathBuf,
    error: impl fmt::Display,
    response: &mut Response,
    ctx: &mut dyn Ctx<Response>,
) {
    let reason = error.to_string();
    ctx.log(
        Level::Yellow,
        &format!("Skipped {}: {reason}", path.display()),
    );
    response.skipped.push(SkippedFile { path, reason });
}
