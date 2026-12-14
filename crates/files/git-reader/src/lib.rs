//! Read commits, branches, and worktree changes without modifying a Git repository.

use au_core::{Ctx, Level};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

mod branches;
mod changes;
mod history;
#[cfg(test)]
mod tests;

#[derive(Debug, Serialize, Deserialize)]
/// History ranges include both endpoints. Times are Unix milliseconds.
pub enum Request {
    Commits {
        repo: PathBuf,
        start: Option<String>,
        since: Option<i64>,
        until: Option<i64>,
        limit: Option<u64>,
        files: bool,
    },
    Branches {
        repo: PathBuf,
    },
    Changes {
        repo: PathBuf,
    },
    /// Count committed path changes reachable from HEAD.
    Summary {
        repo: PathBuf,
        since: Option<i64>,
        until: Option<i64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub result: ResultData,
    /// Items that could not be read, or settings that could not be applied safely.
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResultData {
    Commits(Vec<Commit>),
    Branches(Vec<Branch>),
    Changes(Vec<Change>),
    Summary(Summary),
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub author_name: Vec<u8>,
    pub author_email: Vec<u8>,
    pub committed_ms: i64,
    pub message: Vec<u8>,
    /// Repository-relative Git paths, as raw bytes. Absent when not requested
    /// or when the commit's file changes could not be read.
    pub files: Option<Vec<Vec<u8>>>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    pub name: Vec<u8>,
    pub target: String,
    pub kind: BranchKind,
    pub current: bool,
    pub upstream: Option<Vec<u8>>,
    pub ahead_behind: Option<AheadBehind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BranchKind {
    Local,
    RemoteTracking,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AheadBehind {
    pub ahead: u64,
    pub behind: u64,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Change {
    pub path: Vec<u8>,
    pub location: ChangeLocation,
    pub kind: ChangeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ChangeLocation {
    Staged,
    Worktree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    TypeChanged,
    Untracked,
    Conflicted,
    IntentToAdd,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// Each changed path counts once per commit. Merge commits use their first parent.
    pub total: u64,
    /// Keys are local day start times in Unix milliseconds.
    pub by_day: BTreeMap<i64, u64>,
    pub by_file: BTreeMap<Vec<u8>, u64>,
}

#[derive(Debug)]
pub enum Error {
    InvalidSetting(String),
    InvalidTimeRange,
    NoWorktree,
    Stopped,
    Io(io::Error),
    Git(gix::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSetting(value) => write!(f, "invalid untracked setting {value:?}"),
            Self::InvalidTimeRange => f.write_str("since must be at or before until"),
            Self::NoWorktree => f.write_str("changes requires a repository with a working tree"),
            Self::Stopped => f.write_str("git-reader job stopped"),
            Self::Io(error) => error.fmt(f),
            Self::Git(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Git(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<gix::Error> for Error {
    fn from(error: gix::Error) -> Self {
        Self::Git(error)
    }
}

pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    let repo_path = match &request {
        Request::Commits { repo, .. }
        | Request::Branches { repo }
        | Request::Changes { repo }
        | Request::Summary { repo, .. } => repo,
    };
    check_stopping(ctx)?;
    let mut warnings = Vec::new();
    let repo = gix::open::Options::isolated()
        // Submodule status must not run external filters either.
        .configure_related_repository(|_, options| {
            Ok(ControlFlow::Continue(
                options.filter_config_section(|_| false),
            ))
        })
        .open(repo_path);
    clean_temp_files(repo_path, repo.as_ref().ok(), ctx, &mut warnings)?;
    let mut repo = repo?;
    let result = match request {
        Request::Commits {
            start,
            since,
            until,
            limit,
            files,
            ..
        } => ResultData::Commits(history::commits(
            &repo,
            start.as_deref(),
            history::TimeRange::new(since, until)?,
            limit,
            files,
            ctx,
            &mut warnings,
        )?),
        Request::Branches { .. } => {
            ResultData::Branches(branches::read(&repo, ctx, &mut warnings)?)
        }
        Request::Changes { .. } => {
            let untracked = changes::untracked(ctx)?;
            ResultData::Changes(changes::read(&mut repo, untracked, ctx, &mut warnings)?)
        }
        Request::Summary { since, until, .. } => ResultData::Summary(history::summary(
            &repo,
            history::TimeRange::new(since, until)?,
            &jiff::tz::TimeZone::system(),
            ctx,
            &mut warnings,
        )?),
    };
    check_stopping(ctx)?;
    Ok(Response { result, warnings })
}

fn check_stopping(ctx: &dyn Ctx<Response>) -> Result<(), Error> {
    if ctx.stopping() {
        return Err(Error::Stopped);
    }
    Ok(())
}

fn warn(ctx: &mut dyn Ctx<Response>, warnings: &mut Vec<String>, message: String) {
    ctx.log(Level::Yellow, &message);
    warnings.push(message);
}

fn clean_temp_files(
    input: &Path,
    repo: Option<&gix::Repository>,
    ctx: &mut dyn Ctx<Response>,
    warnings: &mut Vec<String>,
) -> Result<(), Error> {
    let folder = ctx.data_dir().canonicalize()?;
    // If the input repo contains the data folder, leave all its files untouched.
    let repo_paths = repo.into_iter().flat_map(|repo| {
        [
            Some(repo.git_dir()),
            Some(repo.common_dir()),
            repo.workdir(),
        ]
        .into_iter()
        .flatten()
    });
    if std::iter::once(input).chain(repo_paths).any(|path| {
        path.canonicalize()
            .is_ok_and(|path| folder.starts_with(path))
    }) {
        warn(
            ctx,
            warnings,
            "Skipped temp cleanup inside the input repository".into(),
        );
        return Ok(());
    }
    let now = SystemTime::now();
    for entry in fs::read_dir(folder)? {
        check_stopping(ctx)?;
        ctx.progress();
        let entry = entry?;
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        let is_temp = bytes.first() == Some(&b'.')
            && bytes.get(1..).is_some_and(|rest| {
                rest.windows(5)
                    .enumerate()
                    .any(|(offset, part)| part == b".tmp-" && offset > 0 && offset + 5 < rest.len())
            });
        if !is_temp || !entry.file_type()?.is_file() {
            continue;
        }
        let modified = entry.metadata()?.modified()?;
        if now
            .duration_since(modified)
            .is_ok_and(|age| age > Duration::from_secs(3600))
        {
            match fs::remove_file(entry.path()) {
                Ok(()) => ctx.log(Level::Info, &format!("Removed old temp file {name:?}")),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => warn(
                    ctx,
                    warnings,
                    format!("Cannot remove temp file {name:?}: {error}"),
                ),
            }
        }
    }
    Ok(())
}
