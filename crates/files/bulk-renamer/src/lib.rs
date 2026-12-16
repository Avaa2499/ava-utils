use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::Duration;

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};

mod jobs;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Name {
    pub file: PathBuf,
    pub new_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub from: PathBuf,
    pub to: PathBuf,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    Preview {
        input: Input,
    },
    /// The list shown to the user for confirmation.
    Apply {
        names: Vec<Name>,
    },
    Undo {
        batch_id: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Input {
    Names(Vec<Name>),
    Pattern {
        files: Vec<PathBuf>,
        pattern: String,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub changes: Vec<Change>,
    pub batch_id: Option<String>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting(String),
    InvalidBatch,
    InvalidJobId,
    InvalidName(PathBuf),
    InvalidPattern(String),
    Conflict(PathBuf),
    UnknownBatch(String),
    Stopped,
    Io(io::Error),
    Record(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting(value) => write!(f, "invalid job_memory_days {value:?}"),
            Self::InvalidJobId => write!(f, "job ID must contain 1 to 100 bytes"),
            Self::InvalidBatch => write!(f, "the batch must contain at least one file"),
            Self::InvalidName(path) => write!(f, "invalid file or name {path:?}"),
            Self::InvalidPattern(pattern) => write!(f, "invalid name pattern {pattern:?}"),
            Self::Conflict(path) => write!(f, "file conflict at {path:?}"),
            Self::UnknownBatch(id) => write!(f, "unknown or already undone batch {id:?}"),
            Self::Stopped => write!(f, "rename stopped"),
            Self::Io(error) => error.fmt(f),
            Self::Record(error) => write!(f, "invalid rename record: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Record(error) => Some(error),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Identity(u64, u64);

fn identity(path: &Path) -> Result<Option<Identity>, Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(Identity(meta.dev(), meta.ino()))),
        Ok(_) => Err(Error::Conflict(path.into())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn tick(ctx: &mut dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    ctx.progress();
    Ok(())
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let days = ctx.setting("job_memory_days").unwrap_or_else(|| "7".into());
    let retention = days
        .parse::<u64>()
        .ok()
        .and_then(|days| days.checked_mul(86_400))
        .map(Duration::from_secs)
        .ok_or(Error::InvalidSetting(days))?;

    let data = ctx.data_dir().canonicalize()?;
    let jobs = data.join("jobs");
    let batches = data.join("batches");
    fs::create_dir_all(&jobs)?;
    fs::create_dir_all(&batches)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(jobs.join(".lock"))?;
    loop {
        if ctx.stopping() {
            return Err(Error::Stopped);
        }
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(100)),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }

    let recovered = jobs::recover(&jobs, &batches, ctx)?;
    for folder in [&data, &jobs, &batches] {
        jobs::prune(folder, retention, folder == &jobs, ctx)?;
    }

    let id = ctx.job_id().to_owned();
    if !matches!(request, Request::Preview { .. }) {
        // Hex encoding and the temp suffix must fit in a file name.
        if id.is_empty() || id.len() > 100 {
            return Err(Error::InvalidJobId);
        }
        if let Some((job, response)) = recovered
            && job == id
        {
            return Ok(response);
        }
        if let Some(response) = jobs::read(&jobs.join(jobs::key(&id)))? {
            return Ok(response);
        }
    }

    let (entries, undo) = match request {
        Request::Preview { input } => {
            let names = match input {
                Input::Names(names) => names,
                Input::Pattern { files, pattern } => expand(files, &pattern, ctx)?,
            };
            return Ok(Response {
                changes: plan(names, &data, ctx)?
                    .into_iter()
                    .map(|(change, _)| change)
                    .collect(),
                batch_id: None,
            });
        }
        Request::Apply { names } => {
            if batches.join(jobs::key(&id)).try_exists()? {
                return Err(Error::Conflict(batches.join(jobs::key(&id))));
            }
            (plan(names, &data, ctx)?, None)
        }
        Request::Undo { batch_id } => {
            let batch_path = batches.join(jobs::key(&batch_id));
            let batch: jobs::Batch = jobs::read(&batch_path)?
                .filter(|batch: &jobs::Batch| !batch.undone)
                .ok_or_else(|| Error::UnknownBatch(batch_id.clone()))?;
            let reverse = batch
                .entries
                .into_iter()
                .map(|(change, original)| {
                    let new_name = change
                        .from
                        .file_name()
                        .and_then(|name| name.to_str())
                        .ok_or_else(|| Error::InvalidName(change.from.clone()))?;
                    Ok((
                        Name {
                            file: change.to,
                            new_name: new_name.into(),
                        },
                        original,
                    ))
                })
                .collect::<Result<Vec<_>, Error>>()?;
            let (names, originals): (Vec<_>, Vec<_>) = reverse.into_iter().unzip();
            let entries = plan(names, &data, ctx)?;
            for ((change, current), original) in entries.iter().zip(originals) {
                if *current != original {
                    return Err(Error::Conflict(change.from.clone()));
                }
            }
            (entries, Some(batch_id))
        }
    };

    jobs::apply(&jobs, &batches, id, entries, undo, ctx)
}

fn valid_name(name: &str) -> bool {
    !name.contains(['/', '\0'])
        && matches!(
            Path::new(name).components().next(),
            Some(Component::Normal(_))
        )
}

fn plan(
    names: Vec<Name>,
    data: &Path,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<(Change, Identity)>, Error> {
    if names.is_empty() {
        return Err(Error::InvalidBatch);
    }
    let mut sources = HashSet::new();
    let mut targets = HashSet::new();
    let mut entries = Vec::with_capacity(names.len());
    for Name { file, new_name } in names {
        tick(ctx)?;
        let old_name = file
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| valid_name(name))
            .ok_or_else(|| Error::InvalidName(file.clone()))?;
        if !file.is_absolute() || !valid_name(&new_name) {
            return Err(Error::InvalidName(file));
        }
        let folder = file
            .parent()
            .ok_or_else(|| Error::InvalidName(file.clone()))?
            .canonicalize()?;
        let from = folder.join(old_name);
        let to = folder.join(new_name);
        if folder.starts_with(data.join("jobs"))
            || folder.starts_with(data.join("batches"))
            || !sources.insert(from.clone())
        {
            return Err(Error::Conflict(from));
        }
        if !targets.insert(to.clone()) {
            return Err(Error::Conflict(to));
        }
        let current = identity(&from)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("source missing: {from:?}"))
        })?;
        entries.push((Change { from, to }, current));
    }
    for (change, _) in &entries {
        tick(ctx)?;
        if !sources.contains(&change.to) && identity(&change.to)?.is_some() {
            return Err(Error::Conflict(change.to.clone()));
        }
    }
    Ok(entries)
}

fn expand(
    files: Vec<PathBuf>,
    pattern: &str,
    ctx: &mut dyn Ctx<Response>,
) -> Result<Vec<Name>, Error> {
    files
        .into_iter()
        .enumerate()
        .map(|(index, file)| {
            tick(ctx)?;
            let text = |part: Option<&std::ffi::OsStr>| {
                part.and_then(|value| value.to_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            let name = text(file.file_name());
            let stem = text(file.file_stem());
            let ext = text(file.extension());
            let number = (index + 1).to_string();
            let bad = || Error::InvalidPattern(pattern.into());
            let mut result = String::new();
            let mut rest = pattern;
            while let Some((literal, field)) = rest.split_once('{') {
                let (field, tail) = field.split_once('}').ok_or_else(bad)?;
                if literal.contains('}') {
                    return Err(bad());
                }
                result.push_str(literal);
                result.push_str(match field {
                    "name" => &name,
                    "stem" => &stem,
                    "ext" => &ext,
                    "n" => &number,
                    _ => return Err(bad()),
                });
                rest = tail;
            }
            if rest.contains('}') {
                return Err(bad());
            }
            result.push_str(rest);
            Ok(Name {
                file,
                new_name: result,
            })
        })
        .collect()
}
