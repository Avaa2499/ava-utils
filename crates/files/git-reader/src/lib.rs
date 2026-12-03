//! Reads a git repo's commits, branches and uncommitted changes.
//!
//! One door: [`run`]. Each [`Request`] names the repo folder it works on; the answer is
//! a [`Response`]. See README.md for the rules.
//!
//! It reads the repo through `gix` (pure Rust) without running the git program, and
//! never writes to it. Only the repo's own config is read: the user's and the
//! system's git config are ignored, so the answer depends on the repo alone.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use au_core::{Ctx, Level};

/// Seconds since 1970-01-01 00:00:00 UTC.
pub type UnixTime = i64;

/// One question about one repo. `repo` is its working folder, its `.git` folder, or a
/// bare repo; parent folders are not searched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Commits reachable from `start`, newest first (by commit time).
    Commits {
        repo: PathBuf,
        /// A branch, tag or commit id. `None` means the checked-out commit.
        start: Option<String>,
        /// Only commits made at or after this time (commit time).
        since: Option<UnixTime>,
        /// Only commits made before this time (commit time).
        until: Option<UnixTime>,
        /// At most this many commits.
        limit: Option<u64>,
        /// Also list the files each commit changed (slower).
        with_files: bool,
    },
    /// Every local and remote-tracking branch.
    Branches { repo: PathBuf },
    /// Uncommitted changes, staged and in the working folder.
    Changes { repo: PathBuf },
    /// Changes in `since..until` (commit time; `None` means open-ended), reachable
    /// from the checked-out commit, counted per day, per file and for the whole repo.
    Summary {
        repo: PathBuf,
        since: Option<UnixTime>,
        until: Option<UnixTime>,
    },
}

/// The answer to a [`Request`], one variant per request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Commits(Vec<Commit>),
    /// Local ones first, then remote-tracking ones, each sorted by name.
    Branches(Vec<Branch>),
    /// Staged ones first, then ones only in the working folder, each sorted by path.
    Changes(Vec<Change>),
    Summary(Summary),
}

/// Why a request could not be answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The folder is not a git repo, or the repo cannot be opened.
    Open { path: PathBuf, reason: String },
    /// A revision (branch, tag or commit id) could not be found.
    NoSuchRevision { revision: String, reason: String },
    /// The repo has no working folder (it is bare), so it has no uncommitted changes.
    NoWorkingFolder,
    /// The time range ends before it starts.
    BadRange,
    /// A setting has a value this crate does not understand.
    BadSetting { name: String, value: String },
    /// Reading from the repo failed.
    Read { reason: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open { path, reason } => write!(f, "cannot open {}: {reason}", path.display()),
            Self::NoSuchRevision { revision, reason } => {
                write!(f, "no revision {revision}: {reason}")
            }
            Self::NoWorkingFolder => write!(f, "the repo has no working folder"),
            Self::BadRange => write!(f, "the time range ends before it starts"),
            Self::BadSetting { name, value } => write!(f, "bad value for {name}: {value}"),
            Self::Read { reason } => write!(f, "cannot read the repo: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

/// A branch, local or remote-tracking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// Short name, e.g. `main` or `origin/main`.
    pub name: String,
    /// True for remote-tracking branches (`refs/remotes/...`).
    pub remote: bool,
    /// True for the branch that is checked out.
    pub checked_out: bool,
    /// The commit the branch points at, as a hex id.
    pub tip: String,
    /// The branch it pushes to and pulls from, e.g. `origin/main`, if set.
    pub upstream: Option<String>,
    /// Commits on this branch that the upstream does not have (unpushed work).
    pub ahead: Option<u64>,
    /// Commits on the upstream that this branch does not have.
    pub behind: Option<u64>,
}

/// Who made a commit, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub time: UnixTime,
    /// Their time zone, as minutes east of UTC.
    pub offset_minutes: i32,
}

/// One commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// Hex id.
    pub id: String,
    /// Hex ids of the parents (two or more for a merge).
    pub parents: Vec<String>,
    pub author: Signature,
    pub committer: Signature,
    /// First line of the message.
    pub summary: String,
    /// The whole message.
    pub message: String,
    /// The files the commit changed, compared with its first parent. Only filled in
    /// when asked for with `with_files`.
    pub files: Vec<FileChange>,
}

/// How a file changed in a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileChangeKind {
    Added,
    Modified,
    Removed,
}

/// One file changed by a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    /// Path inside the repo.
    pub path: PathBuf,
    pub kind: FileChangeKind,
    /// Lines added and removed; both 0 for binary files.
    pub lines_added: u64,
    pub lines_removed: u64,
}

/// What kind of uncommitted change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
    Renamed,
    Copied,
    /// For example a file that became a link.
    TypeChanged,
    /// A file git does not track yet.
    Untracked,
    /// A file with merge conflicts.
    Conflict,
}

/// One uncommitted change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Path inside the repo.
    pub path: PathBuf,
    /// The old path, for renames and copies.
    pub from: Option<PathBuf>,
    pub kind: ChangeKind,
    /// True when the change is staged (in the index), false when it is only in the
    /// working folder. A file can appear twice: staged and changed again since.
    pub staged: bool,
}

/// Changes counted over one day, one file, or the whole repo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub commits: u64,
    /// Number of file changes (a file changed in 3 commits counts 3).
    pub files_changed: u64,
    pub lines_added: u64,
    pub lines_removed: u64,
}

/// Changes over a time range, per day, per file and for the whole repo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// The repo folder.
    pub repo: PathBuf,
    /// Per day (`YYYY-MM-DD`, in the committer's own time zone), oldest first.
    pub per_day: Vec<(String, Counts)>,
    /// Per file, by path.
    pub per_file: Vec<(PathBuf, Counts)>,
    /// The whole repo.
    pub total: Counts,
}

/// Answers one request about one repo. It only reads the repo.
pub fn run(request: Request, ctx: &mut dyn Ctx<Response>) -> Result<Response, Error> {
    match request {
        Request::Commits {
            repo,
            start,
            since,
            until,
            limit,
            with_files,
        } => {
            let query = CommitQuery {
                start,
                since,
                until,
                limit,
                with_files,
            };
            Ok(Response::Commits(open(&repo)?.commits(&query, ctx)?))
        }
        Request::Branches { repo } => Ok(Response::Branches(open(&repo)?.branches(ctx)?)),
        Request::Changes { repo } => {
            let untracked = untracked_setting(ctx)?;
            Ok(Response::Changes(open(&repo)?.changes(untracked, ctx)?))
        }
        Request::Summary { repo, since, until } => {
            Ok(Response::Summary(open(&repo)?.summary(since, until, ctx)?))
        }
    }
}

/// How untracked files are listed: setting `untracked`, default `files`.
fn untracked_setting(ctx: &dyn Ctx<Response>) -> Result<gix::status::UntrackedFiles, Error> {
    use gix::status::UntrackedFiles;
    let value = ctx
        .setting("untracked")
        .unwrap_or_else(|| "files".to_string());
    match value.as_str() {
        "files" => Ok(UntrackedFiles::Files),
        "folders" => Ok(UntrackedFiles::Collapsed),
        "none" => Ok(UntrackedFiles::None),
        _ => Err(Error::BadSetting {
            name: "untracked".to_string(),
            value,
        }),
    }
}

/// Which commits to list.
#[derive(Default)]
struct CommitQuery {
    start: Option<String>,
    since: Option<UnixTime>,
    until: Option<UnixTime>,
    limit: Option<u64>,
    with_files: bool,
}

/// An open repo, ready to be asked questions.
struct Repo {
    repo: gix::Repository,
}

fn open(folder: &Path) -> Result<Repo, Error> {
    let options = gix::open::Options::isolated();
    gix::open_opts(folder, options)
        .map(|repo| Repo { repo })
        .map_err(|e| Error::Open {
            path: folder.to_path_buf(),
            reason: e.to_string(),
        })
}

impl Repo {
    /// The repo's working folder, or its git folder when it is bare.
    fn folder(&self) -> &Path {
        self.repo.workdir().unwrap_or_else(|| self.repo.git_dir())
    }

    fn branches(&self, ctx: &mut dyn Ctx<Response>) -> Result<Vec<Branch>, Error> {
        let head = self.repo.head_name().map_err(read_err)?;
        let platform = self.repo.references().map_err(read_err)?;
        let mut branches = Vec::new();
        for (remote, iter) in [
            (false, platform.local_branches().map_err(read_err)?),
            (true, platform.remote_branches().map_err(read_err)?),
        ] {
            for reference in iter {
                ctx.progress();
                let mut reference = reference.map_err(read_err)?;
                // A remote's `HEAD` is a pointer to one of its branches, not a branch.
                if remote && reference.name().as_bstr().ends_with(b"/HEAD") {
                    continue;
                }
                let full = reference.name().to_owned();
                let Ok(tip) = reference.peel_to_id() else {
                    ctx.log(
                        Level::Info,
                        &format!("skipped {}: it points at nothing", full.as_bstr()),
                    );
                    continue;
                };
                let tip = tip.detach();
                let mut branch = Branch {
                    name: full.shorten().to_string(),
                    remote,
                    checked_out: head.as_ref() == Some(&full),
                    tip: tip.to_string(),
                    upstream: None,
                    ahead: None,
                    behind: None,
                };
                if !remote {
                    self.fill_upstream(&mut branch, full.as_ref(), tip, ctx)?;
                }
                branches.push(branch);
            }
        }
        Ok(branches)
    }

    fn fill_upstream(
        &self,
        branch: &mut Branch,
        name: &gix::refs::FullNameRef,
        tip: gix::ObjectId,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<(), Error> {
        let Some(Ok(upstream)) = self
            .repo
            .branch_remote_tracking_ref_name(name, gix::remote::Direction::Fetch)
        else {
            return Ok(());
        };
        branch.upstream = Some(upstream.shorten().to_string());
        let Some(mut up_ref) = self
            .repo
            .try_find_reference(upstream.as_ref())
            .map_err(read_err)?
        else {
            return Ok(()); // set, but never fetched
        };
        let up_tip = up_ref.peel_to_id().map_err(read_err)?.detach();
        branch.ahead = Some(self.count_only_in(tip, up_tip, ctx)?);
        branch.behind = Some(self.count_only_in(up_tip, tip, ctx)?);
        Ok(())
    }

    fn commits(
        &self,
        query: &CommitQuery,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Vec<Commit>, Error> {
        if let (Some(since), Some(until)) = (query.since, query.until)
            && until < since
        {
            return Err(Error::BadRange);
        }
        let Some(start) = self.start(query.start.as_deref())? else {
            return Ok(Vec::new()); // nothing committed yet
        };
        let sorting = match query.since {
            Some(seconds) => gix::revision::walk::Sorting::ByCommitTimeCutoff {
                order: gix::revision::walk::CommitTimeOrder::NewestFirst,
                seconds,
            },
            None => gix::revision::walk::Sorting::ByCommitTime(
                gix::revision::walk::CommitTimeOrder::NewestFirst,
            ),
        };
        let walk = self
            .repo
            .rev_walk([start])
            .sorting(sorting)
            .all()
            .map_err(read_err)?;
        let mut commits = Vec::new();
        for info in walk {
            if query
                .limit
                .is_some_and(|limit| commits.len() as u64 >= limit)
            {
                break;
            }
            ctx.progress();
            let commit = info.map_err(read_err)?.object().map_err(read_err)?;
            let committer = signature(commit.committer().map_err(read_err)?)?;
            if query.since.is_some_and(|s| committer.time < s)
                || query.until.is_some_and(|u| committer.time >= u)
            {
                continue;
            }
            let message = commit.message_raw().map_err(read_err)?.to_string();
            let summary = commit.message().map_err(read_err)?.summary().to_string();
            commits.push(Commit {
                id: commit.id.to_string(),
                parents: commit.parent_ids().map(|p| p.to_string()).collect(),
                author: signature(commit.author().map_err(read_err)?)?,
                committer,
                summary,
                message,
                files: if query.with_files {
                    self.file_changes(&commit, ctx)?
                } else {
                    Vec::new()
                },
            });
        }
        Ok(commits)
    }

    /// The commit to start from, or `None` when the repo has no commits yet.
    fn start(&self, start: Option<&str>) -> Result<Option<gix::ObjectId>, Error> {
        match start {
            Some(revision) => self
                .repo
                .rev_parse_single(revision)
                .map(|id| Some(id.detach()))
                .map_err(|e| Error::NoSuchRevision {
                    revision: revision.to_string(),
                    reason: e.to_string(),
                }),
            None => {
                let head = self.repo.head().map_err(read_err)?;
                if head.is_unborn() {
                    return Ok(None);
                }
                self.repo
                    .head_id()
                    .map(|id| Some(id.detach()))
                    .map_err(read_err)
            }
        }
    }

    /// The files `commit` changed compared with its first parent.
    fn file_changes(
        &self,
        commit: &gix::Commit<'_>,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Vec<FileChange>, Error> {
        use gix::object::tree::diff::Change as TreeChange;

        let tree = commit.tree().map_err(read_err)?;
        let parent_tree = match commit.parent_ids().next() {
            Some(parent) => match self.repo.try_find_object(parent).map_err(read_err)? {
                Some(object) => object.into_commit().tree().map_err(read_err)?,
                // A shallow clone's oldest commit has a parent that was never fetched,
                // so what it changed cannot be known.
                None => {
                    ctx.log(
                        Level::Info,
                        &format!(
                            "commit {} has no files listed: its parent was not fetched (shallow clone)",
                            commit.id
                        ),
                    );
                    return Ok(Vec::new());
                }
            },
            None => self.repo.empty_tree(),
        };
        let mut cache = self
            .repo
            .diff_resource_cache_for_tree_diff()
            .map_err(read_err)?;
        let mut files = Vec::new();
        parent_tree
            .changes()
            .map_err(read_err)?
            .options(|o| {
                o.track_rewrites(None);
            })
            .for_each_to_obtain_tree(&tree, |change| {
                if change.entry_mode().is_tree() {
                    return Ok(std::ops::ControlFlow::Continue(()));
                }
                ctx.progress();
                let kind = match change {
                    TreeChange::Addition { .. } => FileChangeKind::Added,
                    TreeChange::Deletion { .. } => FileChangeKind::Removed,
                    TreeChange::Modification { .. } | TreeChange::Rewrite { .. } => {
                        FileChangeKind::Modified
                    }
                };
                // Binary files and unreadable blobs count no lines.
                let counts = change
                    .diff(&mut cache)
                    .ok()
                    .and_then(|mut platform| platform.line_counts().ok())
                    .flatten();
                files.push(FileChange {
                    path: repo_path(change.location()),
                    kind,
                    lines_added: counts.map_or(0, |c| u64::from(c.insertions)),
                    lines_removed: counts.map_or(0, |c| u64::from(c.removals)),
                });
                cache.clear_resource_cache_keep_allocation();
                Ok(std::ops::ControlFlow::Continue(()))
            })
            .map_err(read_err)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// Staged changes (index against the checked-out commit) first, then ones only in
    /// the working folder, each sorted by path. Ignored files are left out.
    fn changes(
        &self,
        untracked: gix::status::UntrackedFiles,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Vec<Change>, Error> {
        use gix::diff::index::ChangeRef;
        use gix::status::index_worktree::iter::Summary;

        if self.repo.workdir().is_none() {
            return Err(Error::NoWorkingFolder);
        }
        let iter = self
            .repo
            .status(gix::progress::Discard)
            .map_err(read_err)?
            .untracked_files(untracked)
            .into_iter(Vec::<gix::bstr::BString>::new())
            .map_err(read_err)?;
        let (mut staged, mut unstaged) = (Vec::new(), Vec::new());
        for item in iter {
            ctx.progress();
            match item.map_err(read_err)? {
                gix::status::Item::TreeIndex(change) => {
                    let (kind, from) = match &change {
                        ChangeRef::Addition { .. } => (ChangeKind::Added, None),
                        ChangeRef::Deletion { .. } => (ChangeKind::Removed, None),
                        ChangeRef::Modification { .. } => (ChangeKind::Modified, None),
                        ChangeRef::Rewrite {
                            source_location,
                            copy,
                            ..
                        } => (
                            if *copy {
                                ChangeKind::Copied
                            } else {
                                ChangeKind::Renamed
                            },
                            Some(repo_path(source_location.as_ref())),
                        ),
                    };
                    staged.push(Change {
                        path: repo_path(change.location()),
                        from,
                        kind,
                        staged: true,
                    });
                }
                gix::status::Item::IndexWorktree(item) => {
                    // No summary: only a note that the index's file times are stale.
                    let Some(summary) = item.summary() else {
                        continue;
                    };
                    let kind = match summary {
                        Summary::Added => ChangeKind::Untracked,
                        Summary::IntentToAdd => ChangeKind::Added,
                        Summary::Removed => ChangeKind::Removed,
                        Summary::Modified => ChangeKind::Modified,
                        Summary::TypeChange => ChangeKind::TypeChanged,
                        Summary::Renamed => ChangeKind::Renamed,
                        Summary::Copied => ChangeKind::Copied,
                        Summary::Conflict => ChangeKind::Conflict,
                    };
                    let from = match &item {
                        gix::status::index_worktree::Item::Rewrite { source, .. } => {
                            Some(repo_path(source.rela_path()))
                        }
                        _ => None,
                    };
                    unstaged.push(Change {
                        path: repo_path(item.rela_path()),
                        from,
                        kind,
                        staged: false,
                    });
                }
            }
        }
        staged.sort_by(|a, b| a.path.cmp(&b.path));
        unstaged.sort_by(|a, b| a.path.cmp(&b.path));
        staged.append(&mut unstaged);
        Ok(staged)
    }

    /// Merge commits count as commits but add no file changes, so the work they bring
    /// in is not counted twice.
    fn summary(
        &self,
        since: Option<UnixTime>,
        until: Option<UnixTime>,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<Summary, Error> {
        let query = CommitQuery {
            since,
            until,
            with_files: true,
            ..CommitQuery::default()
        };
        let commits = self.commits(&query, ctx)?;
        let mut per_day: BTreeMap<String, Counts> = BTreeMap::new();
        let mut per_file: BTreeMap<PathBuf, Counts> = BTreeMap::new();
        let mut total = Counts::default();
        for commit in commits {
            let merge = commit.parents.len() > 1;
            let files = if merge { Vec::new() } else { commit.files };
            let day = day_of(commit.committer.time, commit.committer.offset_minutes);
            for counts in [per_day.entry(day).or_default(), &mut total] {
                counts.commits += 1;
                for file in &files {
                    counts.files_changed += 1;
                    counts.lines_added += file.lines_added;
                    counts.lines_removed += file.lines_removed;
                }
            }
            for file in files {
                let counts = per_file.entry(file.path).or_default();
                counts.commits += 1;
                counts.files_changed += 1;
                counts.lines_added += file.lines_added;
                counts.lines_removed += file.lines_removed;
            }
        }
        Ok(Summary {
            repo: self.folder().to_path_buf(),
            per_day: per_day.into_iter().collect(),
            per_file: per_file.into_iter().collect(),
            total,
        })
    }

    /// Commits reachable from `from` but not from `not`.
    fn count_only_in(
        &self,
        from: gix::ObjectId,
        not: gix::ObjectId,
        ctx: &mut dyn Ctx<Response>,
    ) -> Result<u64, Error> {
        let walk = self
            .repo
            .rev_walk([from])
            .with_hidden([not])
            .all()
            .map_err(read_err)?;
        let mut n = 0;
        for info in walk {
            ctx.progress();
            info.map_err(read_err)?;
            n += 1;
        }
        Ok(n)
    }
}

fn signature(sig: gix::actor::SignatureRef<'_>) -> Result<Signature, Error> {
    let time = sig.time().map_err(read_err)?;
    Ok(Signature {
        name: sig.name.to_string(),
        email: sig.email.to_string(),
        time: time.seconds,
        offset_minutes: time.offset / 60,
    })
}

/// The date (`YYYY-MM-DD`) of `time` in a time zone `offset_minutes` east of UTC.
fn day_of(time: UnixTime, offset_minutes: i32) -> String {
    let local = time + i64::from(offset_minutes) * 60;
    // Howard Hinnant's civil-from-days algorithm.
    let z = local.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A path inside the repo, as git stores it, made into a path.
fn repo_path(path: &gix::bstr::BStr) -> PathBuf {
    gix::path::from_bstr(path)
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_else(|_| PathBuf::from(path.to_string()))
}

fn read_err(e: impl fmt::Display) -> Error {
    Error::Read {
        reason: e.to_string(),
    }
}

#[cfg(test)]
mod tests;
